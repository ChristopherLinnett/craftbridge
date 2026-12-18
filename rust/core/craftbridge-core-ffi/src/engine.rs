//! The engine handle an app calls: one exported object over the core's.

use crate::blocking::off_thread;
use crate::cancel::CancelToken;
use crate::crossing::{Crossing, Limits, carry};
use crate::error::CraftError;
use crate::frames::{FrameBytes, PixelFormat};
use crate::native_reply::NativeReply;
use crate::progress::ProgressListener;
use crate::recovery::Recovery;
use crate::tasks::TaskListener;
use craftbridge_core::SurfaceMaker;
use serde_json::Value;
use std::sync::Arc;

pub use craftbridge_core::{Presented, PreviewTurn};

// Exported as the core defines it, as the error is (see `error.rs`).
#[uniffi::remote(Enum)]
pub enum Presented {
    Shown,
    Skipped,
}

// Exported as the core defines it, as the error is (see `error.rs`).
#[uniffi::remote(Enum)]
pub enum PreviewTurn {
    InOrder,
    UnlessBusy,
}

/// A handle to one engine. Every call but `recovery` is `async`, and every call throws [`CraftError`].
/// A call reaches the engine as it is first polled, which the foreign caller does as it makes the call,
/// and awaits the answer the engine thread sends it, so the engine runs calls in the order they were
/// made and no thread blocks for an answer, bar `shut_down`'s wait for the engine thread to stop, which
/// a thread of its own makes.
#[derive(uniffi::Object)]
pub struct Engine {
    core: Arc<craftbridge_core::Engine>,
    /// The most bytes of each kind of value this engine hands over; a field so a test can lower them.
    limits: Limits,
}

impl Engine {
    /// Wrap a started core engine, which an app crate's constructor makes with
    /// `craftbridge_core::Engine::start_in_with`.
    #[must_use]
    pub fn from_core(core: craftbridge_core::Engine) -> Arc<Self> {
        Arc::new(Self { core: Arc::new(core), limits: Limits::BOUNDARY })
    }

    /// Hand the surface the platform modules made to the engine thread to attach (plan §20), to take its
    /// turn as `turn` says: the surface is the platform's own kind, but the call it crosses on is this one,
    /// and it is made there, where the engine's device lives.
    pub(crate) async fn attach_surface(&self, make: SurfaceMaker, turn: PreviewTurn) -> Result<(), CraftError> {
        self.core.send_attach_preview(make, turn)?.answered().await
    }

    /// A request's answer as the JSON text that crosses, refused when the boundary cannot carry it.
    fn carry_answer(&self, answer: Value) -> Result<String, CraftError> {
        let text = answer.to_string();
        let len = text.len();
        carry(Crossing::Answer, text, len, self.limits)
    }
}

#[uniffi::export]
impl Engine {
    /// Run one named request and answer with its result as JSON text.
    pub async fn request(&self, method: String, params: String) -> Result<String, CraftError> {
        let answer = self.core.send_request(&method, parse(&params)?)?;
        self.carry_answer(answer.answered().await?)
    }

    /// Run one named request and answer it into `into`, a [`NativeReply`] the caller made for this call:
    /// the same bytes [`Engine::request`] answers as text, held in native memory `into` owns, so the
    /// reply crosses with no copy on the foreign side's heap. The call itself answers nothing: whatever
    /// the foreign side does with the call's future, the reply is `into`'s, and is given back when the
    /// caller's last handle to `into` goes, as `docs/integration-android.md` states for Android. A reply
    /// the boundary cannot carry is refused as [`Engine::request`] refuses it, before `into` holds it,
    /// and so is an `into` an earlier call already had.
    pub async fn request_to_native(&self, method: String, params: String, into: Arc<NativeReply>) -> Result<(), CraftError> {
        into.take_for_a_call()?;
        let answer = self.core.send_request(&method, parse(&params)?)?;
        into.hold(self.carry_answer(answer.answered().await?)?);
        Ok(())
    }

    /// Run one request that reports progress to `listener` and stops when `cancel` is set, and answer
    /// with its result as JSON text. A `cancel` set while the request runs ends it `Cancelled` though
    /// its work had finished, as it ends work it stopped; only a failure it came to of itself stands.
    pub async fn request_with_progress(
        &self,
        method: String,
        params: String,
        listener: Arc<dyn ProgressListener>,
        cancel: Arc<CancelToken>,
    ) -> Result<String, CraftError> {
        let report = move |done, total, seconds_left| listener.progress(done, total, seconds_left);
        let answer = self.core.send_request_with_progress(&method, parse(&params)?, report, &cancel.core())?;
        self.carry_answer(answer.answered().await?)
    }

    /// Render one frame as `format`. The bytes are copied as they cross, and a frame the boundary
    /// cannot carry is refused (see [`crate::MAX_FRAME_BYTES`]).
    pub async fn frame(&self, params: String, format: PixelFormat) -> Result<FrameBytes, CraftError> {
        let answer = self.core.send_frame(parse(&params)?, format)?;
        let frame = answer.answered().await?;
        let len = frame.data.len();
        carry(Crossing::Frame, frame, len, self.limits)
    }

    /// Answer one line of the app's MCP transport with the one line it replies with, or `None` for a
    /// line that needs no reply. A closed engine and a caught panic throw, as `request` does.
    pub async fn mcp(&self, line: String) -> Result<Option<String>, CraftError> {
        let reply = self.core.send_mcp(&line)?.answered().await?;
        let len = reply.as_ref().map_or(0, String::len);
        carry(Crossing::McpLine, reply, len, self.limits)
    }

    /// Give the GPU up for the background: the engine drops its device and the preview surface, so
    /// once this answers nothing is submitted to the GPU until [`Engine::resume_gpu`], and every
    /// render answers on the CPU. It waits its turn as every call does, so one made during an export
    /// answers once the export has ended, which renders on its device until then. Suspending twice is
    /// not an error; a closed engine throws `Internal`.
    pub async fn suspend_gpu(&self) -> Result<(), CraftError> {
        self.core.send_suspend_gpu()?.answered().await
    }

    /// Ask for a device again and hand it to the app, on return to the foreground, answering `None`
    /// once the app holds a device and the CPU note `info.gpu` reports when none came: that is no
    /// failure. An engine that holds a device keeps it. It throws what the app answers when it
    /// cannot take the device, and a closed engine throws `Internal`. The note crosses unchecked, as
    /// an error's text does: no call's parameters make it grow.
    pub async fn resume_gpu(&self) -> Result<Option<String>, CraftError> {
        self.core.send_resume_gpu()?.answered().await
    }

    /// Draw one frame on the preview surface the app attached, and show it: the parameters are the app's
    /// `present` call's, and the frame waits its turn behind a running export as every call does. With no
    /// device it throws the `Gpu` an attach throws, and with a device and nothing attached `Gpu` with `no
    /// surface`; a surface lost or changed mid-preview throws
    /// `Gpu` too — the session is kept either way, and the next `present` draws once the surface answers
    /// again or a new one is attached.
    pub async fn present(&self, params: String) -> Result<(), CraftError> {
        self.present_with_turn(params, PreviewTurn::default()).await
    }

    /// [`Engine::present`], taking its turn behind a long job as `turn` says ([`PreviewTurn`]).
    pub async fn present_with_turn(&self, params: String, turn: PreviewTurn) -> Result<(), CraftError> {
        self.core.send_present(parse(&params)?, turn)?.answered().await
    }

    /// Draw one frame as [`Engine::present`] does, and answer what the surface did with it: `Shown` when the
    /// surface took the frame and queued it for display, `Skipped` when it took none — a surface with no size,
    /// one covered, an acquire that gave up after the engine's second — or when the app drew no frame at all.
    /// The answer is what the surface did: no word from the display itself stands behind `Shown`, and none is
    /// waited for. A caller that counts the frames the surface took counts what this answers. Everything
    /// [`Engine::present`] answers, it answers here too, and a caller that does not ask what became of its frame
    /// keeps the empty answer it has always had.
    pub async fn present_shown(&self, params: String) -> Result<Presented, CraftError> {
        self.present_shown_with_turn(params, PreviewTurn::default()).await
    }

    /// [`Engine::present_shown`], taking its turn behind a long job as `turn` says ([`PreviewTurn`]).
    pub async fn present_shown_with_turn(&self, params: String, turn: PreviewTurn) -> Result<Presented, CraftError> {
        self.core.send_present_shown(parse(&params)?, turn)?.answered().await
    }

    /// Give up the preview surface the app attached, if one is: after this the `present` is the same empty
    /// answer it was before the attach, and detaching nothing answers `Ok`. Like every call it waits its
    /// turn, so ending a preview waits behind a running export.
    pub async fn detach_preview(&self) -> Result<(), CraftError> {
        self.detach_preview_with_turn(PreviewTurn::default()).await
    }

    /// [`Engine::detach_preview`], taking its turn behind a long job as `turn` says ([`PreviewTurn`]).
    pub async fn detach_preview_with_turn(&self, turn: PreviewTurn) -> Result<(), CraftError> {
        self.core.send_detach_preview(turn)?.answered().await
    }

    /// Answer whether the engine holds a preview surface: from an `attach` of the app's layer or
    /// window until `detach_preview` gives it up, or the GPU goes with it — suspended for the
    /// background, or lost. A preview call skips its attach only while this answers yes and the
    /// surface held is its own, so one question, asked of the engine that holds the answer, serves
    /// both bindings; neither keeps a copy of the fact of its own.
    pub async fn has_preview_surface(&self) -> Result<bool, CraftError> {
        self.has_preview_surface_with_turn(PreviewTurn::default()).await
    }

    /// [`Engine::has_preview_surface`], taking its turn behind a long job as `turn` says ([`PreviewTurn`]).
    pub async fn has_preview_surface_with_turn(&self, turn: PreviewTurn) -> Result<bool, CraftError> {
        self.core.send_has_preview_surface(turn)?.answered().await
    }

    /// Tell `listener` of each background task that lands from now on, in place of the listener told so far,
    /// as the JSON text of the app's own record of it; `None` tells nobody. It waits its turn as every call
    /// does, so once it answers, the listener it replaced hears nothing more.
    pub async fn listen_for_tasks(&self, listener: Option<Arc<dyn TaskListener>>) -> Result<(), CraftError> {
        let told = listener.map(|listener| -> craftbridge_core::TaskListener { Box::new(move |record: Value| listener.landed(record.to_string())) });
        self.core.send_listen_for_tasks(told)?.answered().await
    }

    /// Stop the engine after the calls it has accepted. Stopping twice is not an error.
    ///
    /// The calls made after this one are refused from the moment it is made, as every call is handed
    /// over as it is made. Waiting for the engine thread to stop joins it, which waits for the call it
    /// is running, so that wait is made on a thread of its own rather than the caller's. A call from
    /// inside one of the engine's own calls, a progress listener's, cannot wait for the engine that is
    /// running it, so it answers at once, as the core's `close` does.
    ///
    /// It is not called `close`: Kotlin's generated class is an `AutoCloseable` whose own `close()`
    /// frees the handle, and a `suspend fun close()` beside it is a conflicting overload that does
    /// not compile.
    pub async fn shut_down(&self) -> Result<(), CraftError> {
        if !self.core.begin_close() {
            return Ok(());
        }
        let core = Arc::clone(&self.core);
        off_thread(move || core.close()).await
    }

    /// What the start did about the files an export killed mid-way left behind: the files it deleted,
    /// left and refused to touch, and what it found in the journal. It never changes, and answers the
    /// same after the engine is closed. It throws `Io` only for a path that is not valid Unicode, which
    /// no text can name.
    pub fn recovery(&self) -> Result<Recovery, CraftError> {
        Recovery::try_from(self.core.recovery())
    }
}

#[cfg(test)]
impl Engine {
    /// The limits this engine refuses beyond.
    pub(crate) fn limits(&self) -> Limits {
        self.limits
    }

    /// This engine, refusing values beyond `limits`.
    pub(crate) fn with_limits(self: Arc<Self>, limits: Limits) -> Arc<Self> {
        Arc::new(Self { core: Arc::clone(&self.core), limits })
    }
}

/// A call's parameters: JSON text, which the core takes as a value.
fn parse(params: &str) -> Result<Value, CraftError> {
    Ok(serde_json::from_str(params)?)
}
