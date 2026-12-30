//! The exported calls, driven through the surface Swift and Kotlin see: each throws for a closed
//! engine and a caught panic, and never answers with either as a reply.

use crate::crossing::Limits;
use crate::{
    CancelToken, CraftError, Engine, Folders, FrameBytes, GpuChoice, GpuRefusal, NativeReply, PixelFormat, PreviewHandle, PreviewTurn, ProgressListener,
    Recovery, RecoveryNote, SlotClaim, TaskEvent, TaskListener, craft_error_gpu_refusal,
};
use craftbridge_core::{CraftApp, Presented, Surface};
use serde_json::{Value, json};
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

/// The session behind the engine: it answers what a call names, and blows up when told to. Told to
/// with `drop_panicking`, it panics as the engine ends it; `count` answers, from every kind of call,
/// how many `count` calls it ran before this one, which is the order the engine ran them in; `land`
/// lands its parameters as a task's record at the tick after it, and `miss` tells at that tick that tasks
/// may have been missed. An export given an `output` lists it and writes it.
struct Probe {
    panics_on_drop: bool,
    landing: Option<craftbridge_core::TaskEvent>,
    counted: u64,
    /// Whether the probe takes the device it is offered, as an app that previews does; otherwise it
    /// renders on no GPU and refuses one.
    takes_gpu: bool,
    /// Where an export says it has started, and hears when it may make its first report: what a test
    /// holds an export by, so that a call it makes meanwhile is in the engine's inbox at the first beat.
    held: Option<(Sender<()>, Receiver<()>)>,
}

impl Probe {
    fn new(takes_gpu: bool) -> Self {
        Self { panics_on_drop: false, landing: None, counted: 0, takes_gpu, held: None }
    }
}

/// How long a wait goes on before a test takes it for one with no end: a held export then reports without
/// the test's word, and every other wait fails its test rather than hanging the run. A machine shared by
/// several builds takes many times as long for the same call, so only a wait that hangs meets it.
pub(crate) const HANGS_AFTER: Duration = Duration::from_secs(300);

impl Drop for Probe {
    fn drop(&mut self) {
        if self.panics_on_drop {
            panic!("the session blew up on drop");
        }
    }
}

impl CraftApp for Probe {
    fn request(&mut self, method: &str, params: Value) -> craftbridge_core::Result<Value> {
        match method {
            "echo" => Ok(params),
            "count" => {
                self.counted += 1;
                Ok(Value::from(self.counted - 1))
            }
            "drop_panicking" => {
                self.panics_on_drop = true;
                Ok(Value::Null)
            }
            "panic" => panic!("request blew up"),
            "land" => {
                self.landing = Some(craftbridge_core::TaskEvent::Landed(params.clone()));
                Ok(params)
            }
            "miss" => {
                self.landing = Some(craftbridge_core::TaskEvent::Missed);
                Ok(Value::Null)
            }
            _ => Err(CraftError::not_found(format!("no method {method}"))),
        }
    }

    fn request_with_progress(
        &mut self,
        method: &str,
        params: Value,
        on_progress: &mut dyn FnMut(u64, u64, Option<f64>) -> bool,
        list_outputs: &mut dyn FnMut(&[PathBuf]) -> craftbridge_core::Result<()>,
    ) -> craftbridge_core::Result<Value> {
        if method == "panic" {
            panic!("export blew up");
        }
        if method == "count" {
            return self.request("count", Value::Null);
        }
        if let Some((started, go)) = &self.held {
            let _ = started.send(());
            let _ = go.recv_timeout(HANGS_AFTER);
        }
        if let Some(output) = params.get("output").and_then(Value::as_str) {
            list_outputs(&[PathBuf::from(output)])?;
            std::fs::write(output, b"a movie").map_err(|error| CraftError::io(error.to_string()))?;
        }
        for done in 1..=3_u32 {
            if !on_progress(u64::from(done), 3, Some(f64::from(3 - done))) {
                return Err(CraftError::Cancelled);
            }
        }
        Ok(json!({ "rendered": true }))
    }

    fn frame(&mut self, params: Value, format: PixelFormat) -> craftbridge_core::Result<FrameBytes> {
        if params == json!("panic") {
            panic!("frame blew up");
        }
        if params == json!("count") {
            let ran = self.request("count", Value::Null)?;
            return FrameBytes::new(1, 1, format, vec![u8::try_from(ran.as_u64().unwrap_or(u64::MAX)).unwrap_or(u8::MAX), 0, 0, 255]);
        }
        FrameBytes::new(1, 1, format, vec![10, 20, 30, 255])
    }

    fn present(&mut self, params: Value, surface: &mut Surface) -> craftbridge_core::Result<()> {
        match params.as_str() {
            // Straight red at half alpha: what reaches the surface shows whether it was premultiplied.
            Some("translucent") => shown(surface.present_frame(&FrameBytes::new(1, 1, PixelFormat::Rgba8Straight, vec![255, 0, 0, 128])?)?),
            Some("soft") => {
                let (width, height) = SOFT_FRAME_SIZE;
                shown(surface.present_frame(&FrameBytes::new(width, height, PixelFormat::Rgba8Straight, SOFT_FRAME.concat())?)?)
            }
            _ => shown(surface.present_frame(&FrameBytes::new(1, 1, PixelFormat::Rgba8Straight, vec![255, 0, 0, 255])?)?),
        }
    }

    fn mcp(&mut self, line: &str) -> Option<String> {
        match line {
            "panic" => panic!("mcp blew up"),
            "notification" => None,
            "count" => self.request("count", Value::Null).ok().map(|ran| ran.to_string()),
            _ => Some(format!("reply to {line}")),
        }
    }

    fn tick(&mut self, told: &mut dyn FnMut(craftbridge_core::TaskEvent)) -> bool {
        self.landing.take().into_iter().for_each(told);
        false
    }

    /// The probe takes the CPU note, and a device only when it is told to.
    fn attach_gpu(&mut self, gpu: &craftbridge_core::GpuDevice) -> craftbridge_core::Result<()> {
        match gpu.parts() {
            Some(_) if !self.takes_gpu => Err(CraftError::gpu("the probe renders on no GPU")),
            _ => Ok(()),
        }
    }
}

/// The size of the probe's frame for a present of `"soft"`: wider than it is tall, so a target of another
/// aspect shows where `fit` placed it.
pub(crate) const SOFT_FRAME_SIZE: (u32, u32) = (4, 2);

/// The straight RGBA pixels of that frame, row by row: clear ones, soft ones and opaque ones, each its own,
/// so a pixel moved shows. One clear pixel carries colour, which premultiplying clears, so a frame drawn
/// straight shows too.
pub(crate) const SOFT_FRAME: [[u8; 4]; 8] =
    [[200, 100, 50, 0], [90, 60, 30, 102], [12, 34, 56, 255], [255, 255, 255, 51], [0, 200, 100, 153], [0, 0, 0, 0], [250, 5, 5, 255], [40, 80, 160, 204]];

/// The probe's answer for a frame it presented: a skipped frame — a surface that timed out, was
/// covered or has no size — is an error here, so a platform test's `Ok` means a real texture was
/// acquired, drawn and shown.
fn shown(presented: Presented) -> craftbridge_core::Result<()> {
    match presented {
        Presented::Shown => Ok(()),
        Presented::Skipped => Err(CraftError::gpu("the probe's frame was skipped, not shown")),
    }
}

/// An engine on the CPU, whose probe refuses the device it is offered.
pub(crate) fn engine() -> Arc<Engine> {
    started(GpuChoice::CpuOnly, false)
}

/// An engine on the host's device, whose probe takes it: what a preview is attached to.
pub(crate) fn engine_on_a_device() -> Arc<Engine> {
    started(GpuChoice::Preferred, true)
}

/// An engine on the probe, started with the GPU `gpu` asks for, which the probe takes when `takes_gpu`.
fn started(gpu: GpuChoice, takes_gpu: bool) -> Arc<Engine> {
    started_on(Probe::new(takes_gpu), gpu)
}

/// An engine on `probe`, started with the GPU `gpu` asks for.
fn started_on(probe: Probe, gpu: GpuChoice) -> Arc<Engine> {
    Engine::from_core(craftbridge_core::Engine::start(probe, gpu).expect("the engine starts"))
}

/// An engine as [`engine`], or on the host's device as [`engine_on_a_device`] when `on_a_device`, whose every
/// export is held at its start: it says so on the first channel answered, and makes its first report only
/// once the test sends on the second, or [`HANGS_AFTER`] has passed.
pub(crate) fn engine_exporting_held(on_a_device: bool) -> (Arc<Engine>, Receiver<()>, Sender<()>) {
    let ((started, has_started), (let_go, go)) = (std::sync::mpsc::channel(), std::sync::mpsc::channel());
    let mut probe = Probe::new(on_a_device);
    probe.held = Some((started, go));
    (started_on(probe, if on_a_device { GpuChoice::Preferred } else { GpuChoice::CpuOnly }), has_started, let_go)
}

/// An export of `engine`, polled once as the caller that makes it does, answered once the engine is inside it:
/// `engine` holds every export at its start, so every call made meanwhile waits behind this one.
pub(crate) fn export_inside<'a>(engine: &'a Engine, has_started: &Receiver<()>) -> impl Future<Output = Result<String, CraftError>> + Unpin + 'a {
    let export = first_poll(Box::pin(engine.request_with_progress("export".into(), "{}".into(), Arc::new(Heard::default()), CancelToken::new())))
        .expect_err("the export runs until its first report");
    has_started.recv_timeout(HANGS_AFTER).expect("the engine is inside the export");
    export
}

/// What a call that does not wait answers while [`export_inside`]'s export runs, in the core's words.
pub(crate) fn busy_exporting() -> CraftError {
    CraftError::busy("the engine is running `export`, and this call asked not to wait behind it")
}

fn closed_engine() -> Arc<Engine> {
    let engine = engine();
    pollster::block_on(engine.shut_down()).expect("a first shut down succeeds");
    engine
}

/// A listener that keeps what it hears, and one that panics on the first report it hears.
#[derive(Default)]
pub(crate) struct Heard(Mutex<Vec<(u64, u64, Option<f64>)>>);

impl ProgressListener for Heard {
    fn progress(&self, done: u64, total: u64, seconds_left: Option<f64>) {
        self.0.lock().expect("the list is not poisoned").push((done, total, seconds_left));
    }
}

struct Throws;

impl ProgressListener for Throws {
    fn progress(&self, _: u64, _: u64, _: Option<f64>) {
        panic!("the listener threw");
    }
}

const CLOSED: &str = "engine is closed";

/// Poll `call` once, as a foreign caller does when it makes the call: its answer if the engine was
/// already done, or the call, still waiting.
pub(crate) fn first_poll<F: Future + Unpin>(mut call: F) -> Result<F::Output, F> {
    match Pin::new(&mut call).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(answer) => Ok(answer),
        Poll::Pending => Err(call),
    }
}

/// A call of each exported kind that runs `count`, made on `engine` and first polled as the foreign
/// caller does, answering the number of `count` calls the session ran before it.
fn counting(engine: &Arc<Engine>, kind: usize) -> Pin<Box<dyn Future<Output = Result<u64, CraftError>>>> {
    let engine = Arc::clone(engine);
    match kind % 4 {
        0 => Box::pin(async move { engine.request("count".into(), "null".into()).await.map(|text| text.parse().expect("a number")) }),
        1 => Box::pin(async move { engine.mcp("count".into()).await.map(|line| line.expect("a reply").parse().expect("a number")) }),
        2 => Box::pin(async move { engine.frame(r#""count""#.into(), PixelFormat::Rgba8Straight).await.map(|frame| u64::from(frame.data[0])) }),
        _ => Box::pin(async move {
            engine
                .request_with_progress("count".into(), "null".into(), Arc::new(Heard::default()), CancelToken::new())
                .await
                .map(|text| text.parse().expect("a number"))
        }),
    }
}

#[test]
fn calls_run_in_the_order_they_were_made_however_their_answers_are_awaited() {
    let engine = engine();
    // Each call, of every kind, is made and so first polled in turn, then awaited last first: a call
    // that reached the engine only once awaited, or on a thread of its own, would run out of turn.
    let made: Vec<_> = (0..16).map(|n| first_poll(counting(&engine, n))).collect();
    let answers: Vec<_> = made.into_iter().rev().map(|made| made.unwrap_or_else(pollster::block_on)).collect();
    let expected: Vec<_> = (0..16).rev().map(Ok).collect();
    assert_eq!(answers, expected);
}

#[test]
fn a_resume_with_no_device_answers_the_cpu_note_and_one_the_app_cannot_take_throws() {
    let engine = engine();
    assert_eq!(pollster::block_on(engine.suspend_gpu()), Ok(()));
    assert_eq!(pollster::block_on(engine.resume_gpu()), Ok(Some("the app asked for CPU-only rendering".to_string())), "the CPU note crosses as the answer");
    let on_a_device = started(GpuChoice::Preferred, false);
    assert_eq!(pollster::block_on(on_a_device.suspend_gpu()), Ok(()));
    assert_eq!(
        pollster::block_on(on_a_device.resume_gpu()),
        Err(CraftError::gpu("the probe renders on no GPU")),
        "the app's refusal crosses as the thrown error"
    );
    assert_eq!(pollster::block_on(on_a_device.request("echo".into(), "1".into())), Ok("1".to_string()), "the engine answers on");
}

/// `retire_gpu` answers while the engine is inside an export, which is held until the test has heard that answer: a
/// call that took its turn would wait for the export, and the export for it. The engine then holds no device, though
/// no suspend was made, and a resume brings one.
#[test]
fn retiring_the_gpu_answers_during_an_export_and_a_resume_brings_another() {
    let (engine, has_started, let_go) = engine_exporting_held(true);
    let export = export_inside(&engine, &has_started);
    let (answered, hears) = std::sync::mpsc::channel();
    let retiring = engine.clone();
    std::thread::spawn(move || {
        retiring.retire_gpu();
        answered.send(())
    });
    // Half as long as the export is held for, so a call that waits for it is still waiting then.
    assert_eq!(hears.recv_timeout(HANGS_AFTER / 2), Ok(()), "the call waited for the export");
    let_go.send(()).expect("the export waits to be let go");
    assert_eq!(pollster::block_on(export), Ok(r#"{"rendered":true}"#.to_string()), "the export ends as any other");
    let no_device = Err(CraftError::gpu("there is no device to preview on"));
    assert_eq!(pollster::block_on(engine.present("null".into())), no_device, "the engine let go of the device");
    assert_eq!(pollster::block_on(engine.resume_gpu()), Ok(None), "the device is back");
    empty_preview_keeps_the_session(&engine);
}

#[test]
fn a_call_made_after_shut_down_is_refused_however_late_the_engine_thread_stops() {
    // Repeated, since a shut down that reached the engine on a thread of its own lets a call slip in
    // ahead of it only when the two race.
    for _ in 0..25 {
        let engine = engine();
        let stopping = first_poll(Box::pin(engine.shut_down()));
        let later = first_poll(Box::pin(engine.request("echo".into(), "1".into())));
        assert_eq!(later.map_err(|_| "still waiting"), Ok(Err(CraftError::internal(CLOSED))));
        let stopped = stopping.unwrap_or_else(pollster::block_on);
        assert_eq!(stopped, Ok(()));
    }
}

/// §17's empty answer through the boundary: a present with nothing attached on the engine's device
/// throws `Gpu` with `no surface`, detaching nothing is `Ok`, and the engine answers on after both. The
/// same engine, never having attached one, answers its report no — and after the close it is refused as
/// every call is.
#[test]
fn a_present_without_a_surface_throws_the_empty_answer() {
    let engine = engine_on_a_device();
    assert_eq!(pollster::block_on(engine.has_preview_surface()), Ok(false), "an engine that never attached holds nothing");
    empty_preview_keeps_the_session(&engine);
    assert_eq!(pollster::block_on(engine.detach_preview()), Ok(()));
    assert_eq!(pollster::block_on(engine.has_preview_surface()), Ok(false), "detaching nothing holds nothing");
}

/// The boundary's answer with the preview empty: a present says `no surface` and the engine answers
/// every other call the same — however the surface ended (§17). Every platform test ends this way.
pub(crate) fn empty_preview_keeps_the_session(engine: &Engine) {
    let refused = pollster::block_on(engine.present("null".into()));
    assert_eq!(refused, Err(CraftError::gpu("no surface")));
    assert_eq!(refused.err().and_then(craft_error_gpu_refusal), Some(GpuRefusal::NoSurface), "the boundary answers the refusal's reason");
    assert_eq!(pollster::block_on(engine.request("echo".into(), "1".into())), Ok("1".to_string()), "the session kept answering after the surface ended");
}

/// A preview through the GPU's life, on a real surface (§14, §16): `attach` attaches the platform's
/// surface and a present draws and shows on it; the GPU given up for the background drops the surface,
/// so the present is refused for the device it lacks first, and a resume brings back the device and no
/// surface, the empty answer, since only the app's own attach brings one back; then the present draws
/// again. Every platform test of it passes
/// the call that attaches its own surface, and `drew`, which it runs after each present that answered
/// `Ok` to show on the platform's own terms that the frame reached the surface.
pub(crate) fn a_preview_follows_the_gpu(engine: &Engine, mut attach: impl FnMut() -> Result<(), CraftError>, drew: impl Fn()) {
    assert_eq!(pollster::block_on(engine.has_preview_surface()), Ok(false), "nothing is attached before the app attaches");
    assert_eq!(attach(), Ok(()), "the surface attaches on the engine's device");
    assert_eq!(pollster::block_on(engine.has_preview_surface()), Ok(true), "the engine holds the surface it just attached");
    assert_eq!(pollster::block_on(engine.present("null".into())), Ok(()), "a real texture is drawn and shown");
    drew();
    assert_eq!(pollster::block_on(engine.suspend_gpu()), Ok(()));
    assert_eq!(pollster::block_on(engine.has_preview_surface()), Ok(false), "the surface went with the GPU");
    let no_device = Err(CraftError::gpu("there is no device to preview on"));
    assert_eq!(pollster::block_on(engine.present("null".into())), no_device, "the surface went with the GPU, and the GPU first");
    assert_eq!(pollster::block_on(engine.resume_gpu()), Ok(None), "the device is back");
    assert_eq!(pollster::block_on(engine.has_preview_surface()), Ok(false), "a resume alone brings no surface back");
    assert_eq!(pollster::block_on(engine.present("null".into())), Err(CraftError::gpu("no surface")), "a resume alone brings no surface back");
    assert_eq!(attach(), Ok(()), "the app attaches its surface again");
    assert_eq!(pollster::block_on(engine.has_preview_surface()), Ok(true), "the second attach is held as the first was");
    assert_eq!(pollster::block_on(engine.present("null".into())), Ok(()), "and a real texture is drawn and shown again");
    drew();
    assert_eq!(pollster::block_on(engine.detach_preview()), Ok(()));
    assert_eq!(pollster::block_on(engine.has_preview_surface()), Ok(false), "the detach gave the surface up");
    empty_preview_keeps_the_session(engine);
}

/// Draw `params`'s frame into the slot `handle` names, through the export, in its turn.
pub(crate) fn present_into(engine: &Engine, handle: PreviewHandle, params: &str) -> Result<Presented, CraftError> {
    pollster::block_on(engine.present_into(handle, params.into(), PreviewTurn::InOrder))
}

/// Whether the slot `handle` names holds its surface, through the export, in its turn.
pub(crate) fn holds(engine: &Engine, handle: PreviewHandle) -> Result<bool, CraftError> {
    pollster::block_on(engine.holds_preview_slot(handle, PreviewTurn::InOrder))
}

/// A slot a test attached by handle, held by its claim: the slot lives while the test keeps this, and two are
/// equal when they name one slot.
pub(crate) struct Claimed(Arc<SlotClaim>);

impl Claimed {
    /// The handle of the slot.
    pub(crate) fn handle(&self) -> PreviewHandle {
        self.0.preview_handle().expect("an attach filled the claim")
    }
}

impl PartialEq for Claimed {
    fn eq(&self, other: &Self) -> bool {
        self.handle() == other.handle()
    }
}

impl std::fmt::Debug for Claimed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.handle().fmt(f)
    }
}

/// Attach into a new slot with `attach`, handed a fresh claim of the test's own, and answer the slot with its claim.
pub(crate) fn claimed(attach: impl FnOnce(Arc<SlotClaim>) -> Result<(), CraftError>) -> Result<Claimed, CraftError> {
    let claim = SlotClaim::new();
    attach(Arc::clone(&claim))?;
    Ok(Claimed(claim))
}

/// The core's refusal of an attach of an object the slot `handle` names holds already.
pub(crate) fn held_in(handle: PreviewHandle) -> CraftError {
    CraftError::invalid_params(format!("the object is attached already, in handled slot {}", handle.slot))
}

/// The calls that name a handle reach the slot it names, or are refused as calls are: a handle no engine of
/// this process gave out is refused by each, in the core's words, as another engine's, and after a shut
/// down each is refused closed first.
#[test]
fn a_handled_call_naming_another_engine_or_made_after_shut_down_is_refused() {
    let foreign = PreviewHandle { engine: u64::MAX, slot: 0 };
    let another = CraftError::invalid_params("the preview handle names a slot of another engine");
    for (engine, refused) in [(engine(), another), (closed_engine(), CraftError::internal(CLOSED))] {
        assert_eq!(present_into(&engine, foreign, "null"), Err(refused.clone()));
        assert_eq!(pollster::block_on(engine.detach_preview_slot(foreign, PreviewTurn::InOrder)), Err(refused.clone()));
        assert_eq!(holds(&engine, foreign), Err(refused));
    }
}

/// A present's bad JSON is refused as every call's is, before it reaches the engine.
#[test]
fn a_present_with_bad_json_throws_invalid_params_and_the_engine_answers_on() {
    let engine = engine();
    assert!(matches!(pollster::block_on(engine.present("{ not json".into())), Err(CraftError::InvalidParams { .. })));
    assert_eq!(pollster::block_on(engine.request("echo".into(), "1".into())), Ok("1".to_string()));
}

/// Both preview calls are calls like the rest: made after a shut down they throw `Internal` closed,
/// each however late the engine thread stops.
#[test]
fn a_present_or_detach_after_shut_down_is_refused() {
    let engine = closed_engine();
    assert_eq!(pollster::block_on(engine.present("null".into())), Err(CraftError::internal(CLOSED)));
    assert_eq!(pollster::block_on(engine.detach_preview()), Err(CraftError::internal(CLOSED)));
}

#[test]
fn a_request_answers_its_result_as_json_text() {
    let answer = pollster::block_on(engine().request("echo".into(), r#"{"a": [1, 2]}"#.into()));
    assert_eq!(answer.map(|text| serde_json::from_str::<Value>(&text).expect("JSON")), Ok(json!({ "a": [1, 2] })));
}

/// A request that asks not to wait, answered as text or into native memory, throws `Busy` at the next report of
/// an export that runs, and is never run; one that waits, as the calls that name no turn do, answers once the
/// export has ended. Each makes the engine count its calls, so what ran shows in the numbers.
#[test]
fn a_request_that_does_not_wait_is_busy_during_an_export_through_either_door() {
    let (engine, has_started, let_go) = engine_exporting_held(false);
    let export = export_inside(&engine, &has_started);
    let text = |turn| Box::pin(engine.request_with_turn("count".into(), "null".into(), turn));
    let native = |turn, into: &Arc<NativeReply>| Box::pin(engine.request_to_native_with_turn("count".into(), "null".into(), turn, Arc::clone(into)));
    let (refused, answered) = (NativeReply::new(), NativeReply::new());
    let unanswered = "the call waits for the export's next beat";
    let busy_text = first_poll(text(PreviewTurn::UnlessBusy)).expect_err(unanswered);
    let busy_native = first_poll(native(PreviewTurn::UnlessBusy, &refused)).expect_err(unanswered);
    let in_order = first_poll(text(PreviewTurn::InOrder)).expect_err(unanswered);
    let native_in_order = first_poll(native(PreviewTurn::InOrder, &answered)).expect_err(unanswered);
    let_go.send(()).expect("the export hears it may report");
    assert_eq!(pollster::block_on(busy_text), Err(busy_exporting()));
    assert_eq!(pollster::block_on(busy_native), Err(busy_exporting()));
    assert_eq!(refused.size(), 0, "a busy call put a reply into native memory");
    assert!(pollster::block_on(export).is_ok(), "the export ended as it would have");
    assert_eq!(pollster::block_on(in_order), Ok("0".to_string()), "a busy call ran before the call that waited");
    assert_eq!((pollster::block_on(native_in_order), answered.size()), (Ok(()), 1), "the call that waited answered into its reply");
    assert_eq!(pollster::block_on(engine.request("count".into(), "null".into())), Ok("2".to_string()), "a busy call ran after all");
}

#[test]
fn a_request_with_bad_json_throws_invalid_params_and_the_engine_answers_on() {
    let engine = engine();
    let bad = pollster::block_on(engine.request("echo".into(), "{ not json".into()));
    assert!(matches!(bad, Err(CraftError::InvalidParams { .. })), "{bad:?}");
    assert_eq!(pollster::block_on(engine.request("echo".into(), "1".into())), Ok("1".to_string()));
}

#[test]
fn a_request_the_app_fails_throws_the_apps_error() {
    let answer = pollster::block_on(engine().request("missing".into(), "{}".into()));
    assert_eq!(answer, Err(CraftError::not_found("no method missing")));
}

#[test]
fn a_panic_in_request_throws_internal_and_keeps_the_session() {
    let engine = engine();
    assert_eq!(pollster::block_on(engine.request("panic".into(), "{}".into())), Err(CraftError::internal("request blew up")));
    assert_eq!(pollster::block_on(engine.request("echo".into(), "true".into())), Ok("true".to_string()));
}

#[test]
fn a_request_with_progress_reports_to_the_listener_and_answers_its_result() {
    let heard = Arc::new(Heard::default());
    let answer = pollster::block_on(engine().request_with_progress("export".into(), "{}".into(), heard.clone(), CancelToken::new()));
    assert_eq!(answer.map(|text| serde_json::from_str::<Value>(&text).expect("JSON")), Ok(json!({ "rendered": true })));
    let heard = heard.0.lock().expect("the list is not poisoned").clone();
    assert_eq!(heard, [(1, 3, Some(2.0)), (2, 3, Some(1.0)), (3, 3, Some(0.0))]);
}

#[test]
fn a_cancelled_token_throws_cancelled() {
    let cancel = CancelToken::new();
    cancel.cancel();
    assert!(cancel.is_cancelled());
    let answer = pollster::block_on(engine().request_with_progress("export".into(), "{}".into(), Arc::new(Heard::default()), cancel));
    assert_eq!(answer, Err(CraftError::Cancelled));
}

#[test]
fn a_listener_that_throws_does_not_stop_the_export() {
    let answer = pollster::block_on(engine().request_with_progress("export".into(), "{}".into(), Arc::new(Throws), CancelToken::new()));
    assert!(answer.is_ok(), "{answer:?}");
}

/// A listener that calls the engine it listens to with `call`, as an app's progress handler may,
/// through the exported surface, and keeps what each call answered.
struct CallsBack<T> {
    engine: Arc<Engine>,
    call: fn(&Engine) -> T,
    answered: Mutex<Vec<T>>,
}

impl<T: Send> ProgressListener for CallsBack<T> {
    fn progress(&self, _: u64, _: u64, _: Option<f64>) {
        let answer = (self.call)(&self.engine);
        self.answered.lock().expect("the list is not poisoned").push(answer);
    }
}

/// An export of `engine` heard by a listener that makes `call` on it, run on a thread of its own with
/// a bound on its wait: the listener runs on the engine thread, inside the export, so a call that
/// waits for the engine waits for the export, which waits for the listener, and the test fails
/// rather than hangs. Answers the export's answer and what each call the listener made answered.
fn export_heard_by_a_listener_that_calls_back<T: Send + Clone + 'static>(engine: &Arc<Engine>, call: fn(&Engine) -> T) -> (Result<String, CraftError>, Vec<T>) {
    let listener = Arc::new(CallsBack { engine: Arc::clone(engine), call, answered: Mutex::new(Vec::new()) });
    let (answer, answered) = std::sync::mpsc::channel();
    let exporting = Arc::clone(engine);
    let hearing = Arc::clone(&listener);
    std::thread::spawn(move || answer.send(pollster::block_on(exporting.request_with_progress("export".into(), "{}".into(), hearing, CancelToken::new()))));
    let export = answered.recv_timeout(HANGS_AFTER).expect("the export and its listener waited for each other");
    let heard = listener.answered.lock().expect("the list is not poisoned").clone();
    (export, heard)
}

#[test]
fn a_call_from_the_listener_is_refused_at_once_rather_than_waiting_behind_its_export() {
    // A call it makes is refused on the engine thread, where one queued behind the export would wait for it.
    let engine = engine();
    let (export, heard) = export_heard_by_a_listener_that_calls_back(&engine, |engine| pollster::block_on(engine.request("echo".into(), "1".into())));
    assert_eq!(export.map(|text| serde_json::from_str::<Value>(&text).expect("JSON")), Ok(json!({ "rendered": true })));
    let refused = Err(CraftError::internal("engine called from inside one of its own calls"));
    assert_eq!(heard, [refused.clone(), refused.clone(), refused]);
}

#[test]
fn a_shut_down_from_the_listener_answers_at_once_rather_than_waiting_for_its_own_export() {
    // Joining the engine thread from a thread of its own would wait for the export, which waits for the listener.
    let engine = engine();
    let (export, heard) = export_heard_by_a_listener_that_calls_back(&engine, |engine| pollster::block_on(engine.shut_down()));
    assert_eq!(export, Err(CraftError::Cancelled), "the engine stopped the export it was told to end");
    assert!(!heard.is_empty() && heard.iter().all(|answer| answer == &Ok(())), "{heard:?}");
    assert_eq!(pollster::block_on(engine.shut_down()), Ok(()));
}

#[test]
fn a_panic_in_an_export_throws_internal() {
    let answer = pollster::block_on(engine().request_with_progress("panic".into(), "{}".into(), Arc::new(Heard::default()), CancelToken::new()));
    assert_eq!(answer, Err(CraftError::internal("export blew up")));
}

#[test]
fn a_frame_answers_its_bytes_in_the_format_asked() {
    let frame = pollster::block_on(engine().frame("{}".into(), PixelFormat::Rgba8Straight)).expect("a frame");
    assert_eq!(frame, FrameBytes { width: 1, height: 1, format: PixelFormat::Rgba8Straight, data: vec![10, 20, 30, 255] });
}

#[test]
fn an_engine_refuses_values_beyond_what_the_boundary_carries() {
    let limits = engine().limits();
    assert_eq!((limits.frame, limits.answer, limits.mcp_line), (crate::MAX_FRAME_BYTES, crate::MAX_ANSWER_BYTES, crate::MAX_MCP_LINE_BYTES));
}

#[test]
fn a_frame_beyond_the_limit_throws_invalid_params_through_the_exported_call() {
    let engine = engine().with_limits(Limits { frame: 3, ..Limits::BOUNDARY });
    let refused = pollster::block_on(engine.frame("{}".into(), PixelFormat::Rgba8Straight));
    assert_eq!(
        refused,
        Err(CraftError::invalid_params("the frame is 4 bytes, more than the 3 the native boundary carries: ask for a smaller one (maxSide or scale)"))
    );
    let engine = engine.with_limits(Limits { frame: 4, ..Limits::BOUNDARY });
    assert!(pollster::block_on(engine.frame("{}".into(), PixelFormat::Rgba8Straight)).is_ok());
}

#[test]
fn an_answer_beyond_the_limit_throws_invalid_params_from_request_and_from_request_with_progress() {
    // `"abc"` answers as its JSON text, five bytes; an export's `{"rendered":true}` is seventeen.
    let engine = engine().with_limits(Limits { answer: 4, ..Limits::BOUNDARY });
    let refused = pollster::block_on(engine.request("echo".into(), r#""abc""#.into()));
    assert_eq!(refused, Err(CraftError::invalid_params("the answer is 5 bytes, more than the 4 the native boundary carries: ask for less of it")));
    let export = pollster::block_on(engine.request_with_progress("export".into(), "{}".into(), Arc::new(Heard::default()), CancelToken::new()));
    assert_eq!(export, Err(CraftError::invalid_params("the answer is 17 bytes, more than the 4 the native boundary carries: ask for less of it")));
    assert_eq!(pollster::block_on(engine.request("echo".into(), "1".into())), Ok("1".to_string()), "an answer within the limit still crosses");
    let engine = engine.with_limits(Limits { answer: 5, ..Limits::BOUNDARY });
    assert_eq!(pollster::block_on(engine.request("echo".into(), r#""abc""#.into())), Ok(r#""abc""#.to_string()));
    // The limit counts the bytes that cross, not the characters: `"é"` is three characters, four bytes.
    let engine = engine.with_limits(Limits { answer: 3, ..Limits::BOUNDARY });
    assert_eq!(
        pollster::block_on(engine.request("echo".into(), r#""é""#.into())),
        Err(CraftError::invalid_params("the answer is 4 bytes, more than the 3 the native boundary carries: ask for less of it"))
    );
}

#[test]
fn an_mcp_reply_beyond_the_limit_throws_invalid_params_and_a_notification_still_answers_none() {
    // The reply to `ping` is `reply to ping`, thirteen bytes.
    let engine = engine().with_limits(Limits { mcp_line: 12, ..Limits::BOUNDARY });
    assert_eq!(
        pollster::block_on(engine.mcp("ping".into())),
        Err(CraftError::invalid_params("the MCP reply line is 13 bytes, more than the 12 the native boundary carries: ask for less of it"))
    );
    assert_eq!(pollster::block_on(engine.mcp("notification".into())), Ok(None));
    let engine = engine.with_limits(Limits { mcp_line: 13, ..Limits::BOUNDARY });
    assert_eq!(pollster::block_on(engine.mcp("ping".into())), Ok(Some("reply to ping".to_string())));
    // The limit counts the bytes that cross, not the characters: `reply to é` is ten characters, eleven bytes.
    let engine = engine.with_limits(Limits { mcp_line: 10, ..Limits::BOUNDARY });
    assert_eq!(
        pollster::block_on(engine.mcp("é".into())),
        Err(CraftError::invalid_params("the MCP reply line is 11 bytes, more than the 10 the native boundary carries: ask for less of it"))
    );
}

#[test]
fn a_panic_in_frame_throws_internal() {
    let engine = engine();
    assert_eq!(pollster::block_on(engine.frame(r#""panic""#.into(), PixelFormat::Png)), Err(CraftError::internal("frame blew up")));
    assert!(pollster::block_on(engine.frame("{}".into(), PixelFormat::Png)).is_ok());
}

#[test]
fn an_mcp_line_answers_its_reply_or_none() {
    let engine = engine();
    assert_eq!(pollster::block_on(engine.mcp("ping".into())), Ok(Some("reply to ping".to_string())));
    assert_eq!(pollster::block_on(engine.mcp("notification".into())), Ok(None));
}

#[test]
fn a_panic_in_mcp_throws_internal_and_is_no_reply_line() {
    let engine = engine();
    assert_eq!(pollster::block_on(engine.mcp("panic".into())), Err(CraftError::internal("mcp blew up")));
    assert_eq!(pollster::block_on(engine.mcp("ping".into())), Ok(Some("reply to ping".to_string())));
}

#[test]
fn every_call_on_a_closed_engine_throws_internal_and_none_answers_a_reply() {
    let engine = closed_engine();
    let closed = CraftError::internal(CLOSED);
    assert_eq!(pollster::block_on(engine.request("echo".into(), "{}".into())), Err(closed.clone()));
    let progress = pollster::block_on(engine.request_with_progress("export".into(), "{}".into(), Arc::new(Heard::default()), CancelToken::new()));
    assert_eq!(progress, Err(closed.clone()));
    assert_eq!(pollster::block_on(engine.frame("{}".into(), PixelFormat::Png)), Err(closed.clone()));
    assert_eq!(pollster::block_on(engine.mcp("ping".into())), Err(closed.clone()));
    assert_eq!(pollster::block_on(engine.suspend_gpu()), Err(closed.clone()));
    assert_eq!(pollster::block_on(engine.resume_gpu()), Err(closed.clone()));
    // Neither answers nor throws, since an app that leaves may have closed its engine as it left.
    engine.retire_gpu();
    assert_eq!(pollster::block_on(engine.listen_for_tasks(None)), Err(closed));
    assert_eq!(pollster::block_on(engine.shut_down()), Ok(()), "shutting down twice is no error");
}

/// A listener that keeps the events it is told.
#[derive(Default)]
struct Told(Mutex<Vec<TaskEvent>>);

impl TaskListener for Told {
    fn told(&self, event: TaskEvent) {
        self.0.lock().expect("the list is not poisoned").push(event);
    }
}

/// A task that lands reaches the foreign listener as the JSON text of its record, and tasks the app may have
/// missed as `Missed`, and once the call that sets the listener aside has answered, it hears nothing more.
#[test]
fn a_task_that_lands_reaches_the_listener_as_json_text_until_it_is_set_aside() {
    let engine = engine();
    let told = Arc::new(Told::default());
    assert_eq!(pollster::block_on(engine.listen_for_tasks(Some(told.clone()))), Ok(()));
    let tell = |method: &str, record: &str| {
        pollster::block_on(engine.request(method.into(), record.into())).expect("the probe takes it");
        // Answered after the tick that followed the call, so the listener has heard what it will.
        pollster::block_on(engine.request("echo".into(), "1".into())).expect("the engine answers on");
    };
    tell("miss", "{}");
    tell("land", r#"{"id":"task:1","status":"done"}"#);
    assert_eq!(pollster::block_on(engine.listen_for_tasks(None)), Ok(()));
    tell("land", r#"{"id":"task:2","status":"done"}"#);
    let landed = TaskEvent::Landed { record: r#"{"id":"task:1","status":"done"}"#.to_string() };
    assert_eq!(*told.0.lock().expect("the list is not poisoned"), [TaskEvent::Missed, landed]);
}

#[test]
fn folders_become_the_cores_paths() {
    let folders = Folders {
        container: "/app".into(),
        bundle: Some("/bundle".into()),
        config: "/app/config".into(),
        cache: "/app/cache".into(),
        models: "/app/models".into(),
        staged: "/app/staged".into(),
        plugins: None,
        fonts: vec!["/fonts/a".into(), "/fonts/b".into()],
    };
    let core = craftbridge_core::folders::Folders::from(folders);
    assert_eq!(core.container, PathBuf::from("/app"));
    assert_eq!(core.bundle, Some(PathBuf::from("/bundle")));
    assert_eq!(
        (core.config, core.cache, core.models, core.staged),
        (PathBuf::from("/app/config"), PathBuf::from("/app/cache"), PathBuf::from("/app/models"), PathBuf::from("/app/staged"))
    );
    assert_eq!(core.plugins, None);
    assert_eq!(core.fonts, [PathBuf::from("/fonts/a"), PathBuf::from("/fonts/b")]);
}

#[test]
fn a_shut_down_whose_session_panics_ending_throws_internal() {
    let engine = engine();
    pollster::block_on(engine.request("drop_panicking".into(), "{}".into())).expect("the session is told to");
    assert_eq!(pollster::block_on(engine.shut_down()), Err(CraftError::internal("the session blew up on drop")));
    assert_eq!(pollster::block_on(engine.shut_down()), Ok(()), "the second one finds it already stopped");
}

/// The folders of an app whose container is `container`, prepared.
fn folders_in(container: &std::path::Path) -> craftbridge_core::folders::Folders {
    let folders = Folders {
        container: container.display().to_string(),
        bundle: None,
        config: container.join("config").display().to_string(),
        cache: container.join("cache").display().to_string(),
        models: container.join("models").display().to_string(),
        staged: container.join("staged").display().to_string(),
        plugins: None,
        fonts: vec![],
    };
    let core_folders = craftbridge_core::folders::Folders::from(folders);
    core_folders.prepare().expect("the scratch folders prepare");
    core_folders
}

/// An engine on the probe, started in `folders`.
fn engine_in(folders: &craftbridge_core::folders::Folders) -> Arc<Engine> {
    Engine::from_core(craftbridge_core::Engine::start_in(folders, Probe::new(false), GpuChoice::CpuOnly).expect("the engine starts"))
}

/// An engine started in a scratch container whose journal lists `card.mp4`, which an export the system
/// killed was writing, so its start deletes the file and reports it.
fn engine_after_a_killed_export(container: &std::path::Path) -> Arc<Engine> {
    let folders = folders_in(container);
    std::fs::write(container.join("card.mp4"), b"half a movie").expect("the half-written output");
    let journal = folders.config.join(craftbridge_core::JOURNAL_FILE);
    std::fs::write(journal, json!({ "outputs": [{ "path": "card.mp4" }] }).to_string()).expect("the journal a kill left");
    engine_in(&folders)
}

/// A call that finished has its files kept as it answers with a plain token, and with one that holds them
/// kept or deleted as its caller says; the token's end keeps them, as another call of it keeps an earlier's.
#[test]
fn a_finished_calls_files_are_kept_or_taken_back_through_a_token_that_holds_them() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let folders = folders_in(scratch.path());
    let engine = engine_in(&folders);
    let export = |cancel: &Arc<CancelToken>, name: &str| {
        let output = scratch.path().join(name);
        let params = json!({ "output": output }).to_string();
        pollster::block_on(engine.request_with_progress("export".into(), params, Arc::new(Heard::default()), cancel.clone())).expect("the export finishes");
        output
    };
    // What is there of an output, and whether the journal lists anything.
    let left = |output: &std::path::Path| (output.exists(), folders.config.join(craftbridge_core::JOURNAL_FILE).exists());

    let plain = CancelToken::new();
    let card = export(&plain, "plain.mp4");
    assert_eq!(left(&card), (true, false), "a plain call's file is kept as it answers");
    assert_eq!(pollster::block_on(plain.take_back_files()), Ok(()));
    assert_eq!(left(&card), (true, false), "a plain token took back a file it never held");

    let holding = CancelToken::holding_files();
    let card = export(&holding, "kept.mp4");
    assert_eq!(left(&card), (true, true), "a held file is listed until its caller has the answer");
    assert_eq!(pollster::block_on(holding.keep_files()), Ok(()));
    assert_eq!(pollster::block_on(holding.take_back_files()), Ok(()));
    assert_eq!(left(&card), (true, false), "a kept file is no longer the token's");

    let card = export(&holding, "taken.mp4");
    assert_eq!(pollster::block_on(holding.take_back_files()), Ok(()));
    assert_eq!(left(&card), (false, false), "a file taken back is gone");

    let (earlier, card) = (export(&holding, "earlier.mp4"), export(&holding, "dropped.mp4"));
    drop(holding);
    assert_eq!((left(&earlier), left(&card)), ((true, false), (true, false)), "a token let go of keeps what it held");
}

/// A thread the system refuses fails a keep and a take-back with the files still the token's, so either can be
/// asked for again.
#[test]
fn a_token_holds_its_files_until_a_thread_is_there_to_settle_them() {
    type Settles = fn(craftbridge_core::FinishedFiles) -> craftbridge_core::Result<()>;
    let ends: [(Settles, bool); 2] = [(craftbridge_core::FinishedFiles::keep, true), (craftbridge_core::FinishedFiles::take_back, false)];
    for (end, stays) in ends {
        let scratch = tempfile::tempdir().expect("a scratch folder");
        let folders = folders_in(scratch.path());
        let (engine, holding) = (engine_in(&folders), CancelToken::holding_files());
        let output = scratch.path().join("card.mp4");
        pollster::block_on(engine.request_with_progress("export".into(), json!({ "output": output }).to_string(), Arc::new(Heard::default()), holding.clone()))
            .expect("the export finishes");
        let left = || (output.exists(), folders.config.join(craftbridge_core::JOURNAL_FILE).exists());
        let refused = pollster::block_on(holding.settle(crate::blocking::tests::refused_thread(), end));
        assert!(matches!(&refused, Err(CraftError::Internal { message }) if message.contains("cannot start a thread")), "{refused:?}");
        assert_eq!(left(), (true, true), "the files are no longer held, for a thread that never ran");
        assert_eq!(pollster::block_on(holding.settle(crate::blocking::call_thread(), end)), Ok(()));
        assert_eq!(left(), (stays, false), "the files were not settled as asked the second time");
    }
}

/// Puts a folder where the journal of an export under way is, which no user of the disk can write over.
struct BlocksTheJournal(PathBuf);

impl ProgressListener for BlocksTheJournal {
    fn progress(&self, _: u64, _: u64, _: Option<f64>) {
        let _ = std::fs::remove_file(&self.0);
        let _ = std::fs::create_dir(&self.0);
    }
}

/// A finished file the journal cannot be cleared of is the next start's to delete, so its caller hears that and
/// no success: from the call itself with a plain token, and from the keep with one that holds the file.
#[test]
fn a_finished_file_that_cannot_be_kept_fails_the_call_or_its_tokens_keep() {
    for (cancel, holds) in [(CancelToken::new(), false), (CancelToken::holding_files(), true)] {
        let scratch = tempfile::tempdir().expect("a scratch folder");
        let folders = folders_in(scratch.path());
        let engine = engine_in(&folders);
        let output = scratch.path().join("card.mp4");
        let listener = Arc::new(BlocksTheJournal(folders.config.join(craftbridge_core::JOURNAL_FILE)));
        let answered = pollster::block_on(engine.request_with_progress("export".into(), json!({ "output": output }).to_string(), listener, cancel.clone()));
        assert_eq!(answered.is_ok(), holds, "{answered:?}");
        let kept = if holds { pollster::block_on(cancel.keep_files()) } else { answered.map(drop) };
        assert!(matches!(&kept, Err(CraftError::Io { message }) if message.contains("the next start may delete") && message.contains("card.mp4")), "{kept:?}");
        assert!(output.exists(), "the finished file went");
    }
}

#[test]
fn recovery_reports_what_the_start_cleaned_up_after_a_killed_export_and_answers_the_same_after_shut_down() {
    let scratch = tempfile::tempdir().expect("a scratch folder");
    let engine = engine_after_a_killed_export(scratch.path());
    let report = engine.recovery().expect("every path is Unicode");
    assert_eq!(report.removed.len(), 1, "{report:?}");
    assert!(report.removed.first().is_some_and(|path| path.ends_with("card.mp4")), "{report:?}");
    assert!(!scratch.path().join("card.mp4").exists(), "the half-written output was left");
    assert_eq!((report.untouched, report.refused, report.failed), (vec![], Vec::<RecoveryNote>::new(), Vec::<RecoveryNote>::new()));
    pollster::block_on(engine.shut_down()).expect("shut down");
    assert_eq!(engine.recovery().map(|again| again.removed), Ok(report.removed));
}

#[test]
fn an_engine_started_without_folders_recovers_nothing() {
    assert_eq!(engine().recovery(), Ok(Recovery { removed: vec![], untouched: vec![], refused: vec![], failed: vec![], journal: vec![] }));
}
