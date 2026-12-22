//! The native reply door driven as the generated bindings drive every async call: through UniFFI's own
//! future, polled until its continuation is told READY, and then completed, or freed unread. Kotlin's
//! bindings free a future without completing it when the coroutine awaiting it was cancelled, and a
//! future freed so drops its answer, already lowered for the foreign side, without anyone lifting it:
//! whatever a call answers is lost on that path. These tests hold that a native reply is never part of
//! what the call answers, so once its future is freed, however it ended, the reply's one owner is the
//! caller's handle and the caller's free is its free; the handled slot's claim is held to the same, by the
//! platform tests that drive a slot attach through the helpers here. They sit here because UniFFI's future
//! calls are `unsafe`, and hand-written `unsafe` lives in this folder alone.

use crate::surface_tests::engine;
use crate::{CancelToken, CraftError, Engine, NativeReply, ProgressListener};
use std::collections::BTreeMap;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;
use uniffi::{Handle, LiftArgsError, RustCallStatus, RustCallStatusCode, RustFuturePoll};

/// How long a test waits for a continuation, or holds the engine, before it fails rather than hangs.
const BOUND: Duration = Duration::from_secs(10);

/// The test waiting for each poll's continuation, by the number the poll was handed.
static WAITING: Mutex<BTreeMap<u64, mpsc::Sender<RustFuturePoll>>> = Mutex::new(BTreeMap::new());

/// The number the next poll is handed.
static NEXT: AtomicU64 = AtomicU64::new(0);

/// The continuation every poll here is handed, as the bindings hand theirs: it passes the future's word
/// on to the test that polled. A test that freed its future no longer listens, which is no error.
extern "C" fn woke(data: u64, poll: RustFuturePoll) {
    if let Some(waiting) = WAITING.lock().expect("the table is not poisoned").remove(&data) {
        waiting.send(poll).ok();
    }
}

/// An exported call that answers nothing, as its scaffolding makes it once its arguments are lifted: UniFFI's
/// future over `call`, which holds its own handles to whatever objects the call was handed.
pub(super) fn future_of(call: impl Future<Output = Result<(), CraftError>> + Send + 'static) -> Handle {
    uniffi::rust_future_new::<_, Result<(), CraftError>, crate::UniFfiTag>(async move { Ok::<_, LiftArgsError>(call.await) }, crate::UniFfiTag)
}

/// The door's call as its exported scaffolding makes it: UniFFI's future over `request_to_native`, holding
/// its own handle to `into` as a call handed one does.
fn native_call(engine: &Arc<Engine>, method: &str, params: &str, into: &Arc<NativeReply>) -> Handle {
    let (engine, method, params, into) = (Arc::clone(engine), method.to_string(), params.to_string(), Arc::clone(into));
    future_of(async move { engine.request_to_native(method, params, into).await })
}

/// Poll `future` once, as the bindings do, and answer where its continuation's word will arrive.
fn poll(future: &Handle) -> mpsc::Receiver<RustFuturePoll> {
    let (told, word) = mpsc::channel();
    let data = NEXT.fetch_add(1, Ordering::Relaxed);
    WAITING.lock().expect("the table is not poisoned").insert(data, told);
    // SAFETY: `future` came from `rust_future_new` for an answer that lowers to `()`, and no test frees
    // a future before its last poll.
    unsafe { uniffi::rust_future_poll::<()>(future.clone(), woke, data) };
    word
}

/// Poll `future` until its continuation is told READY, as the bindings' loop does.
pub(super) fn poll_until_ready(future: &Handle) {
    while poll(future).recv_timeout(BOUND).expect("the continuation is called") == RustFuturePoll::Wake {}
}

/// Take `future`'s answer, as the bindings do once it is READY, and answer its status.
fn complete(future: &Handle) -> RustCallStatus {
    let mut status = RustCallStatus::default();
    // SAFETY: as in `poll`; the future has not been freed.
    unsafe { uniffi::rust_future_complete::<()>(future.clone(), &mut status) };
    status
}

/// Free `future`, as the bindings do once they are done with it, answered or not.
pub(super) fn free(future: Handle) {
    // SAFETY: as in `poll`; each test frees each future once, and touches it no more.
    unsafe { uniffi::rust_future_free::<()>(future) };
}

/// The reply's bytes, read where they lie, as a foreign caller reads them.
fn bytes_of(reply: &NativeReply) -> Vec<u8> {
    let (address, size) = (reply.address(), reply.size());
    // SAFETY: `address` and `size` are the reply's own, read while the test holds the reply, so its
    // bytes stand there unmoved; the test copies them out before it lets the reply go.
    unsafe { std::slice::from_raw_parts(address as *const u8, usize::try_from(size).expect("a test reply's size fits")) }.to_vec()
}

/// What every call here asks `echo` to answer: text past ASCII, with an escape, so the reply's bytes are
/// the engine's own UTF-8 and not a copy of what was asked.
const ASK: &str = "\"日本語 \\u0001 text\"";

/// A fresh reply, and the future of a call that answers `ASK` into it, polled until the call answered.
fn answered(engine: &Arc<Engine>) -> (Arc<NativeReply>, Handle) {
    let into = NativeReply::new();
    let future = native_call(engine, "echo", ASK, &into);
    poll_until_ready(&future);
    (into, future)
}

/// Hold that `into` holds, byte for byte, what the plain door answers to the same request.
fn holds_the_plain_answer(engine: &Engine, into: &NativeReply) {
    let plain = pollster::block_on(engine.request("echo".into(), ASK.into())).expect("the plain door answers");
    assert_eq!(bytes_of(into), plain.into_bytes(), "the reply is not the plain door's answer");
}

/// Hold that the caller's handle is `into`'s one owner, so the caller's free is the reply's free.
fn is_its_callers_alone(into: &Arc<NativeReply>) {
    assert_eq!(Arc::strong_count(into), 1, "something besides the caller still owns the reply");
}

#[test]
fn a_reply_answered_and_read_through_the_future_is_its_callers_alone() {
    let engine = engine();
    let (into, future) = answered(&engine);
    assert_eq!(complete(&future).code, RustCallStatusCode::Success, "the call answered");
    free(future);
    holds_the_plain_answer(&engine, &into);
    is_its_callers_alone(&into);
}

#[test]
fn a_reply_whose_future_is_freed_unread_after_it_answered_is_its_callers_alone() {
    let engine = engine();
    let (into, future) = answered(&engine);
    free(future);
    holds_the_plain_answer(&engine, &into);
    is_its_callers_alone(&into);
}

/// A listener that holds the export it hears at its first report until `go`'s sender is dropped, and
/// says through `holding` that it holds it: the engine runs one call at a time, so every call made
/// meanwhile waits behind the export.
struct HoldsTheEngine {
    holding: Mutex<Option<mpsc::Sender<()>>>,
    go: Mutex<mpsc::Receiver<()>>,
}

impl ProgressListener for HoldsTheEngine {
    fn progress(&self, _: u64, _: u64, _: Option<f64>) {
        if let Some(holding) = self.holding.lock().expect("not poisoned").take() {
            holding.send(()).ok();
        }
        // Answered at once with an error once `go`'s sender is dropped; the bound only stops a test that
        // failed before it let the engine go.
        self.go.lock().expect("not poisoned").recv_timeout(BOUND).ok();
    }
}

#[test]
fn a_reply_whose_future_is_freed_before_the_engine_answered_holds_nothing_and_is_its_callers_alone() {
    let engine = engine();
    let (holding, held) = mpsc::channel();
    let (go, waiting) = mpsc::channel();
    let listener = Arc::new(HoldsTheEngine { holding: Mutex::new(Some(holding)), go: Mutex::new(waiting) });
    let exporting = Arc::clone(&engine);
    let export = std::thread::spawn(move || pollster::block_on(exporting.request_with_progress("export".into(), "{}".into(), listener, CancelToken::new())));
    held.recv_timeout(BOUND).expect("the export holds the engine");

    let into = NativeReply::new();
    let future = native_call(&engine, "echo", ASK, &into);
    let word = poll(&future);
    assert!(word.try_recv().is_err(), "the call answered while the engine was held");
    free(future);
    drop(go);
    assert!(export.join().expect("the export's thread ends").is_ok(), "the held export answered");
    // The engine runs calls in the order they were made, so once this answers, the freed call has run.
    assert_eq!(pollster::block_on(engine.request("echo".into(), "1".into())), Ok("1".to_string()));
    assert_eq!(into.size(), 0, "a call freed before it answered put its answer into the reply");
    is_its_callers_alone(&into);
}
