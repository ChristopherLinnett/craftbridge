//! The start of the app's GPU renderer on a thread of its own, beside the engine's (plan §16, §17).
//!
//! A renderer compiles its programs as it is built, which takes a phone seconds, and the engine's one
//! thread answers every call. So the app says what there is to build
//! ([`crate::CraftApp::prepare_gpu`]), it is built here, and the engine takes it between two calls, as
//! every change of its GPU is made ([`crate::gpu_lifecycle`]).

use crate::Result;
use crate::engine::guarded;
use crate::error::CraftError;
use crate::gpu::GpuDevice;
use std::io;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// What an app has to build of its renderer before it can take the engine's device, run away from the
/// engine's thread. It keeps what it built where the app finds it.
pub type GpuBuild = Box<dyn FnOnce() -> Result<()> + Send>;

/// Why every render runs on the CPU while the renderer is built, as `info.gpu` reports it: words of
/// their own, so nobody takes a GPU that is on its way for one that never comes.
pub const GPU_STARTING: &str = "the GPU is starting; renders run on the CPU until it is ready";

/// How long a stop waits for the program being compiled. In the foreground, and as the app leaves it, one ends in a
/// fraction of this. Once the app is in the background iOS slows its compiler: there one program held a suspend for
/// 1.6 s on an iPhone 12 Pro, and every call made after the suspend waits behind it.
const STOP_BOUND: Duration = Duration::from_secs(1);

/// The name of the thread a build runs on, beside the engine's.
const THREAD_NAME: &str = "craftbridge-gpu";

/// A build under way, or ended and not yet taken.
pub(crate) struct GpuStart {
    worker: JoinHandle<()>,
    built: Receiver<Result<()>>,
}

impl GpuStart {
    /// Run `build` on a thread of its own, behind the guard every call of the app runs behind: a panic
    /// is the build's failure and ends nothing else.
    ///
    /// # Errors
    ///
    /// What the system answers when it gives no thread; `build` has not run then.
    pub(crate) fn begin(build: GpuBuild) -> io::Result<Self> {
        let (answer, built) = mpsc::sync_channel(1);
        let worker = thread::Builder::new().name(THREAD_NAME.to_string()).spawn(move || {
            // Nobody hears a build whose GPU was given up meanwhile.
            let _ = answer.send(guarded(build).flatten());
        })?;
        Ok(Self { worker, built })
    }

    /// How the build ended, once it has within `wait`, and nothing while it still runs. Its answer comes
    /// once.
    pub(crate) fn ended(&self, wait: Duration) -> Option<Result<()>> {
        match self.built.recv_timeout(wait) {
            Ok(built) => Some(built),
            Err(RecvTimeoutError::Timeout) => None,
            // Only a thread that died outside its guard ends without an answer.
            Err(RecvTimeoutError::Disconnected) => Some(Err(CraftError::internal("the GPU's start ended without an answer"))),
        }
    }

    /// End the build. The device is destroyed first, and wgpu then refuses each further program at once,
    /// where a build left to run would hold a suspend or a close for as long as the phone takes to compile
    /// the rest. Then its thread is waited for, which has the one program being compiled to end, since
    /// nothing can stop that, and for [`STOP_BOUND`] at the most. Longer than that the program ends on its
    /// thread by itself: it is made on a destroyed device, which takes no work, and nobody takes it.
    pub(crate) fn stop(self, device: &GpuDevice) {
        if let Some((_, device, _)) = device.parts() {
            device.destroy();
        }
        if self.ended(STOP_BOUND).is_some() {
            self.join();
        }
    }

    /// Wait for the thread of a build that has ended.
    pub(crate) fn join(self) {
        // The build's panic is its answer, so the thread itself has nothing to say.
        let _ = self.worker.join();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::cancel::CancelToken;
    use crate::engine::{Answer, Engine, PreviewTurn};
    use crate::export::PROGRESS_INTERVAL;
    use crate::gpu::{GpuChoice, GpuFailure, Retirement};
    use crate::gpu_lifecycle::GpuLifecycle;
    use crate::gpu_lifecycle::tests::{Probe, Shared, attached_host, host_adapter, on_texture, rendered};
    use crate::gpu_refusal::GpuRefusal;
    use crate::preview::{Attaching, SurfaceMaker};
    use crate::testing::{Gate, close_begun, eventually, refusal};
    use serde_json::{Value, json};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// A build that takes its app seconds, held until the test opens `end`, and what became of it.
    #[derive(Clone)]
    pub(crate) struct HeldBuild {
        ends: fn() -> Result<()>,
        begun: Arc<Gate>,
        pub(crate) end: Arc<Gate>,
        /// Opened once the build has let go of the device, however it went.
        pub(crate) over: Arc<Gate>,
        /// Whether the build saw its device go before the test ended it, and not only that nobody ended it.
        cut_short: Arc<AtomicBool>,
        /// Whether the build is in one program the platform holds, which its device's end does not cut short.
        in_one_program: bool,
    }

    impl HeldBuild {
        pub(crate) fn ending(ends: fn() -> Result<()>) -> Self {
            Self { ends, begun: Arc::default(), end: Arc::default(), over: Arc::default(), cut_short: Arc::default(), in_one_program: false }
        }

        /// The build on `device`: it asks after the device again and again, as a compositor asks it for one
        /// program after another, until the test ends the build or `notice` has the device's failure, which a
        /// destroyed device reports as it is asked.
        pub(crate) fn on(&self, device: wgpu::Device, notice: GpuFailure) -> GpuBuild {
            let build = self.clone();
            Box::new(move || {
                build.begun.open();
                let gone = || {
                    let _ = device.poll(wgpu::PollType::Poll);
                    notice.ended() && !build.in_one_program
                };
                let ended = eventually(|| build.end.is_open() || gone());
                build.cut_short.store(ended && !build.end.is_open(), Ordering::SeqCst);
                drop(device);
                build.over.open();
                assert!(ended, "nobody ended the build, and its device never went");
                (build.ends)()
            })
        }

        fn is_over(&self) -> bool {
            self.over.is_open()
        }
    }

    /// An engine whose app is still building what it needs to take the host's device, the build held until
    /// the test lets it end as `ends` says.
    fn starting(ends: fn() -> Result<()>) -> (Engine, Arc<Shared>, HeldBuild) {
        starting_with(HeldBuild::ending(ends))
    }

    /// The same with the build `build`.
    fn starting_with(build: HeldBuild) -> (Engine, Arc<Shared>, HeldBuild) {
        let (app, shared) = Probe::new();
        *shared.build.lock().unwrap() = Some(build.clone());
        let engine = Engine::start(app, GpuChoice::Preferred).expect("the engine starts");
        (engine, shared, build)
    }

    /// Hold the next build of `shared`'s app too, until the test lets it end.
    fn hold_the_next(shared: &Shared) -> HeldBuild {
        hold_the_next_ending(shared, || Ok(()))
    }

    /// The same, for a build that ends as `ends` says.
    fn hold_the_next_ending(shared: &Shared, ends: fn() -> Result<()>) -> HeldBuild {
        let build = HeldBuild::ending(ends);
        *shared.build.lock().unwrap() = Some(build.clone());
        build
    }

    /// What the app logs as its engine starts with a build to make: it is prepared for the host's device and
    /// told that the GPU is starting.
    fn while_starting() -> [String; 2] {
        [format!("prepare {}", host_adapter()), format!("attach {GPU_STARTING}")]
    }

    /// What the app logs of a run, `while_starting` and then `after`.
    fn logged(after: impl IntoIterator<Item = String>) -> Vec<String> {
        while_starting().into_iter().chain(after).collect()
    }

    fn words<const N: usize>(words: [&str; N]) -> [String; N] {
        words.map(String::from)
    }

    fn export(engine: &Engine, cancel: &CancelToken) -> Answer<Value> {
        engine.send_request_with_progress("export", json!({}), |_, _, _| {}, cancel).expect("the export is handed over")
    }

    /// Ask `info` behind an export in hand, which only its wait for the GPU can answer: the export is waiting
    /// once this has.
    fn asked_inside_the_wait(engine: &Engine) -> Result<Value> {
        engine.request("info", Value::Null)
    }

    /// The calls made while the app builds are answered, on the CPU, and the app takes the device between two
    /// of them, once it is built: never while one runs, even one the build ends under.
    #[test]
    fn calls_are_answered_on_the_cpu_until_the_gpu_is_taken_between_two_of_them() {
        let (engine, shared, build) = starting(|| Ok(()));
        assert!(build.begun.wait(), "the build runs beside the engine");
        for _ in 0..3 {
            assert_eq!(rendered(&engine), json!("cpu"), "a call does not wait for the build");
        }
        assert!(!build.is_over(), "and the build was still running as they were answered");
        assert_eq!(engine.request("end_build", json!({})), Ok(json!("cpu")), "the call the build ended under stays on the CPU to its end");
        assert!(eventually(|| rendered(&engine) == json!("gpu")), "the engine never took the GPU");
        let events = shared.events();
        let taken = events.iter().position(|event| *event == attached_host()).expect("the app was handed the device");
        assert_eq!(events[..6], logged(words(["call render", "call render", "call render", "call end_build"]))[..]);
        assert!(taken >= 6, "the device came once the call had ended: {events:?}");
        assert_eq!(events.iter().filter(|event| **event == attached_host()).count(), 1, "and once: {events:?}");
    }

    /// A surface needs the device alone, so one attaches while the app builds and shows the frames the CPU
    /// makes, and it is there still once the app has taken the GPU.
    #[test]
    fn a_surface_attaches_and_shows_frames_while_the_gpu_starts_and_stays_once_it_has() {
        let (engine, shared, build) = starting(|| Ok(()));
        let dropped = Arc::new(AtomicBool::new(false));
        engine.attach_preview(on_texture(dropped.clone())).expect("the surface attaches before the GPU has started");
        assert_eq!(engine.present(json!({})), Ok(()));
        assert!(!build.is_over() && !shared.events().contains(&attached_host()), "the frame came before the GPU");
        build.end.open();
        assert!(eventually(|| rendered(&engine) == json!("gpu")), "the engine never took the GPU");
        assert_eq!(engine.present(json!({})), Ok(()));
        assert!(!dropped.load(Ordering::SeqCst), "the surface attached at first is the one still shown on");
    }

    /// An export asked for while the GPU starts begins only once it has, so all of it renders on one
    /// compositor whatever the moment it was asked at. Meanwhile it is an export in hand: `info` is answered, a
    /// call that asked not to wait hears busy, and any other waits behind it.
    #[test]
    fn an_export_waits_for_the_gpu_and_renders_on_it() {
        let (engine, shared, build) = starting(|| Ok(()));
        let exported = export(&engine, &CancelToken::new());
        assert_eq!(asked_inside_the_wait(&engine), Ok(Value::Null));
        let refused = engine.send_request("render", json!({}), PreviewTurn::UnlessBusy).and_then(Answer::wait);
        assert!(matches!(refused, Err(CraftError::Busy { .. })), "{refused:?}");
        let behind = engine.send_request("render", json!({}), PreviewTurn::InOrder).expect("the call is handed over");
        assert_eq!(asked_inside_the_wait(&engine), Ok(Value::Null));
        assert_eq!(shared.events(), logged(words(["call info"])), "the export has not begun, and nothing made behind it has run");
        build.end.open();
        assert_eq!(exported.wait(), Ok(json!("gpu")));
        assert_eq!(behind.wait(), Ok(json!("gpu")));
        let after = [words(["call info"]), [attached_host()], words(["call info"]), words(["call export with progress"]), words(["call render"])];
        assert_eq!(shared.events(), logged(after.into_iter().flatten()), "the export asks `info` anew once it has the GPU, and then begins");
    }

    /// A stop asked while an export waits for the GPU is heard there, the caller's own and a close alike: the
    /// export answers `Cancelled` without having begun, with the build still running.
    #[test]
    fn a_stop_is_heard_while_an_export_waits_for_the_gpu() {
        let (engine, shared, build) = starting(|| Ok(()));
        let cancel = CancelToken::new();
        let exported = export(&engine, &cancel);
        assert_eq!(asked_inside_the_wait(&engine), Ok(Value::Null));
        cancel.cancel();
        assert_eq!(exported.wait(), Err(CraftError::Cancelled));
        assert!(!build.is_over(), "the stop was heard with the build still running");
        assert_eq!(rendered(&engine), json!("cpu"), "and the engine goes on");

        let engine = Arc::new(engine);
        let exported = export(&engine, &CancelToken::new());
        assert_eq!(asked_inside_the_wait(&engine), Ok(Value::Null));
        let closed = close_begun(&engine);
        assert_eq!(exported.wait(), Err(CraftError::Cancelled));
        assert_eq!(closed.join().unwrap(), Ok(()));
        assert!(build.cut_short.load(Ordering::SeqCst), "the close did not wait for the build's own end");
        assert!(!shared.events().contains(&"call export with progress".to_string()), "neither export began: {:?}", shared.events());
    }

    /// An app that leaves for the background while an export waits for the GPU gives the GPU up there and then:
    /// kept waiting behind the export, as one made during an export is, the suspend would let the export begin
    /// on the GPU with the app in the background. So the export renders on the CPU, all of it, and a resume made
    /// after it is not brought forward.
    #[test]
    fn a_suspend_is_answered_while_an_export_waits_and_the_export_renders_on_the_cpu() {
        let (engine, shared, build) = starting(|| Ok(()));
        let exported = export(&engine, &CancelToken::new());
        assert_eq!(engine.suspend_gpu(), Ok(()));
        assert!(build.is_over() && build.cut_short.load(Ordering::SeqCst), "the build ended with the GPU given up");
        assert_eq!(exported.wait(), Ok(json!("cpu")));
        assert_eq!(shared.submissions.load(Ordering::SeqCst), 0, "no GPU work was submitted");
        assert_eq!(shared.events(), logged(words(["call info", "drop_gpu", "call info", "call export with progress"])));
    }

    /// The word that the engine is to use its GPU no more reaches an export that waits for it, which renders on the
    /// CPU, all of it, and ends the build. The next resume starts the GPU again.
    #[test]
    fn a_gpu_retired_while_an_export_waits_for_it_leaves_the_export_on_the_cpu() {
        let (engine, shared, build) = starting(|| Ok(()));
        let exported = export(&engine, &CancelToken::new());
        assert_eq!(asked_inside_the_wait(&engine), Ok(Value::Null));
        engine.retire_gpu();
        assert_eq!(exported.wait(), Ok(json!("cpu")));
        assert!(build.is_over() && build.cut_short.load(Ordering::SeqCst), "the build ended with the GPU given up");
        assert_eq!(shared.submissions.load(Ordering::SeqCst), 0, "no GPU work was submitted");
        assert_eq!(shared.events(), logged(words(["call info", "drop_gpu", "call info", "call export with progress"])));
        hold_the_next(&shared).end.open();
        assert_eq!(engine.resume_gpu(), Ok(None));
        assert!(eventually(|| rendered(&engine) == json!("gpu")), "the engine never took the GPU it asked for again");
    }

    /// A trip to the background and back while an export waits: the suspend and the resume are answered in
    /// their order, and the export waits for the GPU the resume brings.
    #[test]
    fn a_suspend_and_a_resume_while_an_export_waits_leave_it_waiting_for_the_new_gpu() {
        let (engine, shared, first) = starting(|| Ok(()));
        assert!(first.begun.wait(), "the first build runs");
        let exported = {
            // A call in hand keeps the export, the suspend and the resume in the inbox, so one beat takes in all three.
            let held = engine.send_request("hold", json!({}), PreviewTurn::InOrder).expect("the call is handed over");
            let exported = export(&engine, &CancelToken::new());
            let suspended = engine.send_suspend_gpu().expect("the suspend is handed over");
            let second = hold_the_next(&shared);
            let resumed = engine.send_resume_gpu().expect("the resume is handed over");
            shared.hold.open();
            assert_eq!((held.wait(), suspended.wait(), resumed.wait()), (Ok(Value::Null), Ok(()), Ok(None)));
            assert!(first.cut_short.load(Ordering::SeqCst) && !second.is_over(), "the first build is gone and the second runs");
            second.end.open();
            exported
        };
        assert_eq!(exported.wait(), Ok(json!("gpu")));
    }

    /// The GPU given up while it starts, by a suspend, a close or the handle's drop, does not wait for the
    /// build's own end: the device is destroyed under it, the build ends for want of it, and its thread has let
    /// go of the device before the answer, so none uses it afterwards.
    #[test]
    fn giving_the_gpu_up_while_it_starts_ends_the_build_first() {
        let ways: [(&str, fn(Engine) -> Option<Engine>); 3] = [
            ("a suspend", |engine| {
                assert_eq!(engine.suspend_gpu(), Ok(()));
                Some(engine)
            }),
            ("a close", |engine| {
                assert_eq!(engine.close(), Ok(()));
                None
            }),
            ("a drop", |engine| {
                drop(engine);
                None
            }),
        ];
        for (way, give_up) in ways {
            let (engine, shared, build) = starting(|| Ok(()));
            let dropped = Arc::new(AtomicBool::new(false));
            engine.attach_preview(on_texture(dropped.clone())).expect("the surface attaches");
            assert!(build.begun.wait(), "{way}: the build runs");
            let left = give_up(engine);
            assert!(build.is_over(), "{way}: the build's thread still held the device");
            assert!(build.cut_short.load(Ordering::SeqCst), "{way}: the build was waited for to its own end");
            assert!(dropped.load(Ordering::SeqCst), "{way}: the surface goes with the device");
            assert_eq!(shared.events(), logged(words(["drop_gpu"])), "{way}");
            let Some(engine) = left else { continue };
            assert_eq!(rendered(&engine), json!("cpu"));
            let next = hold_the_next(&shared);
            assert_eq!(engine.resume_gpu(), Ok(None), "a resume answers once a device came, with its build still running");
            assert_eq!(rendered(&engine), json!("cpu"));
            assert!(!next.is_over());
            next.end.open();
            assert!(eventually(|| rendered(&engine) == json!("gpu")), "the engine never took the GPU it asked for again");
        }
    }

    /// A program that takes the platform long, as one may while iOS has the app in the background, holds
    /// neither a suspend nor a close until it ends: the engine answers calls on the CPU, takes nothing of that
    /// build once it does end, and starts its GPU again at the next resume.
    #[test]
    fn a_program_the_platform_holds_holds_neither_a_suspend_nor_a_close() {
        let held = || HeldBuild { in_one_program: true, ..HeldBuild::ending(|| Ok(())) };
        let (engine, shared, build) = starting_with(held());
        assert!(build.begun.wait(), "the build runs");
        assert_eq!(engine.suspend_gpu(), Ok(()));
        assert!(!build.is_over(), "the suspend waited for the program to its end");
        assert_eq!(rendered(&engine), json!("cpu"));
        let next = hold_the_next(&shared);
        assert_eq!(engine.resume_gpu(), Ok(None));
        build.end.open();
        assert!(build.over.wait(), "the program's thread ends with it");
        assert_eq!(rendered(&engine), json!("cpu"), "what was built for the GPU given up is not taken");
        next.end.open();
        assert!(eventually(|| rendered(&engine) == json!("gpu")), "the engine never took the GPU it asked for again");

        let (engine, _, build) = starting_with(held());
        assert!(build.begun.wait(), "the build runs");
        assert_eq!(engine.close(), Ok(()));
        assert!(!build.is_over(), "the close waited for the program to its end");
        build.end.open();
        assert!(build.over.wait(), "the program's thread ends with it");
    }

    /// A build that fails, one that panics and an app that refuses the device once it is built each leave the
    /// engine on the CPU as a start with no device does: the app has the reason as its note, the surface goes
    /// with the device, and a later resume asks again.
    #[test]
    fn a_build_that_fails_or_panics_leaves_the_engine_on_the_cpu_with_its_reason() {
        let ends: [(&str, fn() -> Result<()>, &str); 3] = [
            ("a failure", || Err(CraftError::gpu("no such program")), "no such program"),
            ("a panic", || panic!("the compiler panicked"), "the compiler panicked"),
            ("a refusal", || Ok(()), "the app cannot take this device"),
        ];
        for (name, end, why) in ends {
            let (engine, shared, build) = starting(end);
            shared.refuse.store(name == "a refusal", Ordering::SeqCst);
            let dropped = Arc::new(AtomicBool::new(false));
            engine.attach_preview(on_texture(dropped.clone())).expect("the surface attaches");
            build.end.open();
            let note = format!("attach the app could not take the GPU: {why}");
            assert!(eventually(|| rendered(&engine) == json!("cpu") && shared.events().contains(&note)), "{name}: {:?}", shared.events());
            assert!(dropped.load(Ordering::SeqCst), "{name}: the surface went with the device");
            assert_eq!(refusal(engine.present(json!({}))), Some(GpuRefusal::NoDevice), "{name}: the engine holds no device");
            shared.refuse.store(false, Ordering::SeqCst);
            hold_the_next(&shared).end.open();
            assert_eq!(engine.resume_gpu(), Ok(None), "{name}: a later resume asks again");
            assert!(eventually(|| rendered(&engine) == json!("gpu")), "{name}: and the app takes that device");
        }
    }

    /// A resume answers once it has its device, with the build still running. One that fails after that throws nothing: the
    /// engine stays on the CPU, and the app has the reason as its note.
    #[test]
    fn a_build_that_fails_once_its_resume_has_answered_is_told_by_the_apps_note() {
        let (engine, shared, _) = starting(|| Ok(()));
        assert_eq!(engine.suspend_gpu(), Ok(()));
        let build = hold_the_next_ending(&shared, || Err(CraftError::gpu("no such program")));
        assert_eq!(engine.resume_gpu(), Ok(None));
        assert!(!build.is_over(), "the resume did not wait for the build");
        build.end.open();
        let note = "attach the app could not take the GPU: no such program".to_string();
        assert!(eventually(|| rendered(&engine) == json!("cpu") && shared.events().contains(&note)), "{:?}", shared.events());
    }

    /// A device that fails while the app builds for it is dropped before the next call, as any failed device
    /// is, and what was built on it is never taken.
    #[test]
    fn a_device_that_fails_while_the_gpu_starts_is_dropped_before_the_next_call() {
        let (engine, shared, build) = starting(|| Ok(()));
        assert!(build.begun.wait(), "the build runs");
        assert!(shared.notice(0).report("planted device loss".to_string()));
        assert!(build.over.wait(), "the build ends for want of its device");
        assert_eq!(rendered(&engine), json!("cpu"));
        assert_eq!(rendered(&engine), json!("cpu"));
        assert_eq!(shared.events(), logged(words(["drop_gpu", "call render", "call render"])));
    }

    /// Two engines that start at once build beside each other, each on a device and a thread of its own: one
    /// that has its GPU, or is closed, does nothing to the other's start.
    #[test]
    fn two_engines_starting_at_once_each_take_their_own_gpu() {
        let (first, _, first_build) = starting(|| Ok(()));
        let (second, _, second_build) = starting(|| Ok(()));
        assert!(first_build.begun.wait() && second_build.begun.wait(), "both build at once");
        assert_eq!((rendered(&first), rendered(&second)), (json!("cpu"), json!("cpu")));
        first_build.end.open();
        assert!(eventually(|| rendered(&first) == json!("gpu")), "the first never took its GPU");
        assert_eq!(rendered(&second), json!("cpu"));
        assert_eq!(first.close(), Ok(()));
        second_build.end.open();
        assert!(eventually(|| rendered(&second) == json!("gpu")), "the second never took its GPU");
    }

    /// Where the system gives no thread, the app builds what it needs as it takes the device, and the engine's
    /// first call finds the GPU there. A device the app refuses then has ended, whatever the app kept of it.
    #[test]
    fn with_no_thread_to_build_on_the_app_takes_the_device_in_place() {
        let (mut app, shared) = Probe::new();
        let mut lifecycle = GpuLifecycle::start(&mut app, GpuChoice::Preferred, Retirement::default());
        assert_eq!(lifecycle.suspend(&mut app), Ok(()));
        hold_the_next(&shared);
        let answered = lifecycle.attach_beside(&mut app, 0, |_| Err(io::Error::other("no thread to be had")));
        assert_eq!(answered, Ok(None));
        assert!(!lifecycle.starting(), "nothing is left to wait for");
        assert_eq!(shared.events(), [attached_host(), "drop_gpu".into(), format!("prepare {}", host_adapter()), attached_host()]);

        assert_eq!(lifecycle.suspend(&mut app), Ok(()));
        shared.refuse.store(true, Ordering::SeqCst);
        let told = Arc::new(AtomicBool::new(false));
        let (kept, hears) = (shared.clone(), told.clone());
        let refused = lifecycle.attach_beside(&mut app, 0, move |_| {
            kept.last_notice().tell(move |_| hears.store(true, Ordering::SeqCst));
            Err(io::Error::other("no thread to be had"))
        });
        assert_eq!(refused, Err(CraftError::gpu("the app cannot take this device")));
        assert!(told.load(Ordering::SeqCst), "nobody was told that the refused device ended");
    }

    /// The call `last` hands over in the very beat the GPU is ready in keeps the export that waits for it on the CPU.
    fn in_the_beat_the_gpu_is_ready_in(last: impl FnOnce(&Engine) -> Result<Answer<()>>) {
        let (engine, shared, build) = starting(|| Ok(()));
        let exported = export(&engine, &CancelToken::new());
        assert_eq!(asked_inside_the_wait(&engine), Ok(Value::Null));
        // Past the beat's look at the calls, which the answer came from, and well before its end.
        std::thread::sleep(PROGRESS_INTERVAL / 4);
        let answered = last(&engine).expect("the call is handed over");
        build.end.open();
        assert_eq!((answered.wait(), exported.wait()), (Ok(()), Ok(json!("cpu"))));
        assert_eq!(shared.submissions.load(Ordering::SeqCst), 0, "the export submitted GPU work after the call");
    }

    /// A suspend made while an export waits keeps the export off the GPU however late it comes: the app is in the
    /// background by then.
    #[test]
    fn a_suspend_in_the_beat_the_gpu_is_ready_in_keeps_the_waiting_export_on_the_cpu() {
        in_the_beat_the_gpu_is_ready_in(Engine::send_suspend_gpu);
    }

    /// What is asked about a surface behind an export that waits for the GPU is answered meanwhile, past a call of
    /// the document, so an app that suspends only once it has its answer is not held up until the export has ended.
    #[test]
    fn a_suspend_made_once_a_surface_was_asked_after_reaches_a_waiting_export() {
        let (engine, shared, build) = starting(|| Ok(()));
        engine.attach_preview(on_texture(Arc::default())).expect("the surface attaches");
        let exported = export(&engine, &CancelToken::new());
        let behind = engine.send_request("render", json!({}), PreviewTurn::InOrder).expect("the call is handed over");
        assert_eq!(engine.has_preview_surface(), Ok(true));
        assert!(!build.is_over(), "the question waited for the GPU, and the export after it");
        engine.suspend_gpu().expect("the engine suspends");
        assert_eq!((exported.wait(), shared.submissions.load(Ordering::SeqCst)), (Ok(json!("cpu")), 0));
        assert_eq!(behind.wait(), Ok(json!("cpu")));
    }

    /// A trip to the background and back while an export waits leaves the calls about the GPU in the order they were
    /// made: an object attached before it goes with the device given up, and attaches again after it.
    #[test]
    fn an_object_attached_before_a_trip_to_the_background_attaches_again_after_it() {
        let (engine, shared, _build) = starting(|| Ok(()));
        let exported = export(&engine, &CancelToken::new());
        assert_eq!(asked_inside_the_wait(&engine), Ok(Value::Null));
        let attach =
            || engine.send_attach_preview_slot_of(Attaching::of(7, on_texture(Arc::default())), PreviewTurn::InOrder).expect("the call is handed over");
        let before = attach();
        let next = hold_the_next(&shared);
        let (suspended, resumed) = (engine.send_suspend_gpu().expect("handed over"), engine.send_resume_gpu().expect("handed over"));
        let after = attach();
        next.end.open();
        assert_eq!(exported.wait(), Ok(json!("gpu")));
        assert_eq!((before.wait().map(drop), suspended.wait(), resumed.wait()), (Ok(()), Ok(()), Ok(None)));
        assert_eq!(after.wait().map(drop), Ok(()), "the attach before the trip took the object on the new device");
    }

    /// A surface a waiting present is to draw into is not let go of before it, whatever hand-over but a suspend
    /// comes behind the two.
    #[test]
    fn a_detach_waits_behind_a_present_that_waits_for_an_export() {
        let (engine, _shared, build) = starting(|| Ok(()));
        engine.attach_preview(on_texture(Arc::default())).expect("the surface attaches");
        let exported = export(&engine, &CancelToken::new());
        let presented = engine.send_present(json!({}), PreviewTurn::InOrder).expect("the call is handed over");
        let detached = engine.send_detach_preview(PreviewTurn::InOrder).expect("the call is handed over");
        let resumed = engine.send_resume_gpu().expect("the call is handed over");
        assert_eq!(asked_inside_the_wait(&engine), Ok(Value::Null));
        build.end.open();
        assert_eq!((exported.wait(), presented.wait(), detached.wait(), resumed.wait()), (Ok(json!("gpu")), Ok(()), Ok(()), Ok(None)));
    }

    /// A suspend passes a present that waits behind an export, which then finds no device. What comes back after
    /// the suspend waits behind that present, so its frame never lands on a surface attached after it was asked for.
    #[test]
    fn a_suspend_passes_a_present_that_waits_for_an_export_and_a_resume_does_not() {
        let (engine, shared, build) = starting(|| Ok(()));
        engine.attach_preview(on_texture(Arc::default())).expect("the surface attaches");
        let exported = export(&engine, &CancelToken::new());
        assert_eq!(asked_inside_the_wait(&engine), Ok(Value::Null));
        let presented = engine.send_present(json!({}), PreviewTurn::InOrder).expect("the call is handed over");
        hold_the_next(&shared).end.open();
        let (suspended, resumed) = (engine.send_suspend_gpu().expect("handed over"), engine.send_resume_gpu().expect("handed over"));
        let attached = engine.send_attach_preview(on_texture(Arc::default()), PreviewTurn::InOrder).expect("the call is handed over");
        assert_eq!((exported.wait(), shared.submissions.load(Ordering::SeqCst)), (Ok(json!("cpu")), 0));
        assert!(build.cut_short.load(Ordering::SeqCst), "the suspend waited behind the present until the build gave up");
        assert_eq!(refusal(presented.wait()), Some(GpuRefusal::NoDevice), "the present was drawn after the app had left");
        assert_eq!((suspended.wait(), resumed.wait(), attached.wait()), (Ok(()), Ok(None), Ok(())));
    }

    /// A platform's call that makes a surface and loses the device as it does.
    fn losing_the_device() -> SurfaceMaker {
        Box::new(|gpu| {
            gpu.device_failure_notifier().report("the device is lost".to_string());
            on_texture(Arc::default())(gpu)
        })
    }

    /// A call behind one that lost the device finds it gone while an export waits, as between any two calls: a
    /// resume asks for another device, and is never answered by the one about to go.
    #[test]
    fn a_resume_behind_a_lost_device_asks_for_another_while_an_export_waits() {
        let (engine, shared, build) = starting(|| Ok(()));
        assert!(build.begun.wait(), "the first build runs");
        hold_the_next(&shared).end.open();
        let held = engine.send_request("hold", json!({}), PreviewTurn::InOrder).expect("the call is handed over");
        let exported = export(&engine, &CancelToken::new());
        let attached = engine.send_attach_preview(losing_the_device(), PreviewTurn::InOrder).expect("the call is handed over");
        let resumed = engine.send_resume_gpu().expect("the call is handed over");
        // Everything is asked by now, so the export's first look at the calls behind it finds them both.
        shared.hold.open();
        held.wait().expect("the call before them ends");
        assert_eq!((attached.wait(), resumed.wait()), (Ok(()), Ok(None)));
        assert_eq!(exported.wait(), Ok(json!("gpu")), "the resume was answered by the device about to go");
    }

    /// A device lost by a call the export answers last is gone before the export begins: no work of the app starts on
    /// a lost device.
    #[test]
    fn a_device_lost_in_the_beat_the_gpu_is_ready_in_leaves_the_waiting_export_on_the_cpu() {
        in_the_beat_the_gpu_is_ready_in(|engine| engine.send_attach_preview(losing_the_device(), PreviewTurn::InOrder));
    }
}
