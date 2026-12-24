//! The app's background work between calls (plan §16): the engine ticks the app on its own thread, and a
//! listener hears of each task that lands ([`CraftApp::tick`] holds the contract).

use crate::Result;
use crate::app::CraftApp;
use crate::engine::{dispose, guarded};
use serde_json::Value;

/// What the engine tells a listener of the app's background work, on the engine thread, between two calls.
#[derive(Clone, Debug, PartialEq)]
pub enum TaskEvent {
    /// One task that landed: the app's own record of it, as JSON.
    Landed(Value),
    /// Tasks may have landed that the listener was not told of: the app keeps a record of only its newest
    /// tasks, and as many landed between two ticks as it keeps, or more, so the oldest may have gone before
    /// the tick read them. It comes before the records that were kept, which follow it as ever.
    Missed,
}

/// What the engine tells of the app's background work: each task that landed, and tasks it may have missed.
pub type TaskListener = Box<dyn FnMut(TaskEvent) + Send>;

/// The engine thread's side of the app's background work.
#[derive(Default)]
pub(crate) struct Tasks {
    /// Told of each task that lands; with none, the tasks land all the same.
    listener: Option<TaskListener>,
    /// What the app's last tick answered: while work runs, the engine waits for its next call one beat at a
    /// time, and with none it blocks between calls and ticks nothing.
    pub(crate) running: bool,
}

impl Tasks {
    /// Tell `listener` of each task that lands from now on, in place of the one told so far. The one replaced
    /// is the caller's code, its drop too, so it goes through the disposer, and a panic there is this call's
    /// answer, with `listener` told from now on all the same.
    pub(crate) fn listen(&mut self, listener: Option<TaskListener>) -> Result<()> {
        let replaced = std::mem::replace(&mut self.listener, listener);
        dispose(Ok(()), move || drop(replaced))
    }

    /// Tick the app behind the never-crash guard (AGENTS.md §3), as a call is run, handing what the app tells
    /// to the listener behind a guard of its own, so a listener that fails misses that event alone. A tick that
    /// panicked says nothing of whether work still runs, so the engine ticks again at the next beat.
    pub(crate) fn tick(&mut self, app: &mut dyn CraftApp) {
        let listener = &mut self.listener;
        self.running = guarded(|| {
            app.tick(&mut |event| {
                if let Some(listener) = listener.as_mut() {
                    let _ = guarded(|| listener(event));
                }
            })
        })
        .unwrap_or(true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CraftError;
    use crate::Result;
    use crate::engine::{Engine, PreviewTurn, lock};
    use crate::gpu::GpuChoice;
    use crate::testing::{DEADLINE, HANDED_IN_PANIC, PanicsAsItGoes, eventually};
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex, mpsc};
    use std::thread;
    use std::time::Duration;

    /// What a test and its app share: the tasks the app runs, each with whether the test has finished it, the
    /// ticks the app has made, and the ticks' starts and ends and the calls, in the order the engine ran them.
    #[derive(Default)]
    struct Shared {
        tasks: Mutex<Vec<(String, bool)>>,
        ticks: AtomicUsize,
        log: Mutex<Vec<String>>,
    }

    impl Shared {
        /// Finish `names` at once, so one tick lands them all.
        fn finish(&self, names: &[&str]) {
            lock(&self.tasks).iter_mut().filter(|(name, _)| names.contains(&name.as_str())).for_each(|(_, done)| *done = true);
        }
    }

    /// An app whose tasks the test starts with a `start` call and ends with [`Shared::finish`]: the next tick
    /// lands a finished task, telling of `{"id": <its name>}`, and panics as it lands one named `panic`.
    struct Ticking(Arc<Shared>);

    impl CraftApp for Ticking {
        fn request(&mut self, method: &str, params: Value) -> Result<Value> {
            lock(&self.0.log).push(format!("call {params}"));
            match method {
                "start" => lock(&self.0.tasks).push((params.as_str().unwrap_or_default().to_string(), false)),
                "ticks" => return Ok(Value::from(self.0.ticks.load(Ordering::SeqCst))),
                _ => {}
            }
            Ok(params)
        }

        fn tick(&mut self, told: &mut dyn FnMut(TaskEvent)) -> bool {
            self.0.ticks.fetch_add(1, Ordering::SeqCst);
            lock(&self.0.log).push("tick".to_string());
            let finished: Vec<_> = {
                let mut tasks = lock(&self.0.tasks);
                let (finished, running) = tasks.drain(..).partition(|(_, done)| *done);
                *tasks = running;
                finished
            };
            // A tick that takes a while, so calls made meanwhile arrive during it.
            thread::sleep(Duration::from_millis(2));
            for (name, _) in finished {
                assert_ne!(name, "panic", "a planted panic in an apply");
                told(TaskEvent::Landed(json!({ "id": name })));
            }
            lock(&self.0.log).push("ticked".to_string());
            !lock(&self.0.tasks).is_empty()
        }
    }

    /// An engine over a [`Ticking`] app, and the channel its listener hands each event it hears to, with the
    /// number of the app's tick begun by then and whether that tick was still running, its end not yet logged.
    fn ticking() -> (Engine, Arc<Shared>, mpsc::Receiver<((usize, bool), TaskEvent)>) {
        let shared = Arc::new(Shared::default());
        let engine = Engine::start(Ticking(shared.clone()), GpuChoice::CpuOnly).unwrap();
        let (told, heard) = mpsc::channel();
        let state = shared.clone();
        let listener = move |event| {
            let running = lock(&state.log).last().is_some_and(|line| line == "tick");
            drop(told.send(((state.ticks.load(Ordering::SeqCst), running), event)));
        };
        engine.listen_for_tasks(Some(Box::new(listener))).unwrap();
        (engine, shared, heard)
    }

    /// Finish `names` and wait until a tick has landed them: the call made after it runs once that tick has
    /// ended.
    fn landed(engine: &Engine, shared: &Shared, names: &[&str]) {
        shared.finish(names);
        assert!(eventually(|| lock(&shared.tasks).is_empty()), "{names:?} never landed");
        engine.request("echo", Value::Null).unwrap();
    }

    /// A task that finishes while no call is made lands at the engine's next beat, and the listener hears it
    /// once; a close while another runs ends the engine as ever, and the listener hears nothing more. The beat
    /// is read in the order of the app's ticks, never timed: each tick counts itself as it begins, before it
    /// looks for finished work, so the tick that lands the task is the last counted when the test reads the
    /// count after finishing it, or the next to begin, and the listener is told while that tick runs. A machine
    /// that stretches every beat slows the test and cannot fail it; an engine that ticks at no beat never lands
    /// the task, and one that tells a landing once its tick has ended is caught.
    #[test]
    fn a_task_lands_within_a_beat_of_finishing_with_no_call_and_is_told_once() {
        let (engine, shared, heard) = ticking();
        engine.request("start", json!("import")).unwrap();
        assert!(eventually(|| shared.ticks.load(Ordering::SeqCst) >= 3), "the engine never ticked on its own");
        shared.finish(&["import"]);
        let finished = shared.ticks.load(Ordering::SeqCst);
        let ((tick, while_it_ran), event) = heard.recv_timeout(DEADLINE).expect("the task that finished was never told");
        assert_eq!(event, TaskEvent::Landed(json!({ "id": "import" })));
        assert!(tick <= finished + 1, "the task finished by tick {finished} and landed at tick {tick}, not the first to begin after");
        assert!(while_it_ran, "the task was told once tick {tick}, which landed it, had ended");
        engine.request("start", json!("long")).unwrap();
        engine.close().unwrap();
        assert_eq!(heard.recv_timeout(DEADLINE), Err(mpsc::RecvTimeoutError::Disconnected), "a task was told twice, or after the close");
    }

    /// With no task running the engine ticks once after each call, to learn that none runs, and then blocks:
    /// over a second of silence it makes no tick.
    #[test]
    fn with_no_task_running_a_second_of_silence_makes_no_tick() {
        let (engine, _shared, _heard) = ticking();
        let before = engine.request("ticks", Value::Null).unwrap();
        thread::sleep(Duration::from_secs(1));
        let after = engine.request("ticks", Value::Null).unwrap();
        assert_eq!(after.as_u64(), before.as_u64().map(|ticks| ticks + 1), "the engine ticked in silence");
    }

    /// Calls made while a task runs and lands are each run, and answered, in the order they were made, and
    /// none between a tick's start and its end.
    #[test]
    fn calls_interleaved_with_a_landing_task_are_never_answered_during_a_tick() {
        let (engine, shared, heard) = ticking();
        engine.request("start", json!("import")).unwrap();
        let answers: Vec<_> = (0..200)
            .map(|n| {
                if n == 100 {
                    shared.finish(&["import"]);
                }
                engine.send_request("echo", json!(n), PreviewTurn::InOrder).unwrap()
            })
            .collect();
        for (n, answer) in answers.into_iter().enumerate() {
            assert_eq!(answer.wait().unwrap(), json!(n), "call {n} was not run in its turn");
        }
        heard.recv_timeout(DEADLINE).expect("the task never landed");
        let log = lock(&shared.log).clone();
        let calls: Vec<_> = log.iter().filter(|line| line.starts_with("call ")).skip(1).cloned().collect();
        assert_eq!(calls, (0..200).map(|n| format!("call {n}")).collect::<Vec<_>>(), "the calls ran out of order");
        for pair in log.windows(2) {
            assert!(pair[0] != "tick" || pair[1] == "ticked", "a call ran during a tick: {pair:?}");
        }
    }

    /// A panic in a tick, as when a task's apply panics, is caught as a call's is: the next call is answered,
    /// and a task that finishes after it still lands and is told.
    #[test]
    fn a_panic_in_a_tick_is_caught_and_the_engine_goes_on() {
        let (engine, shared, heard) = ticking();
        engine.request("start", json!("panic")).unwrap();
        landed(&engine, &shared, &["panic"]);
        engine.request("start", json!("after")).unwrap();
        shared.finish(&["after"]);
        assert_eq!(heard.recv_timeout(DEADLINE).map(|(_, event)| event), Ok(TaskEvent::Landed(json!({ "id": "after" }))));
    }

    /// A listener that panics misses that record alone, and hears the next task one tick lands, and once the
    /// call that sets it aside has answered it hears nothing more, while the tasks still land.
    #[test]
    fn a_listener_that_panics_misses_that_record_alone_and_one_set_aside_hears_none() {
        let (engine, shared, first) = ticking();
        let heard = Arc::new(AtomicUsize::new(0));
        let hearing = heard.clone();
        let panics_first = move |_: TaskEvent| assert!(hearing.fetch_add(1, Ordering::SeqCst) > 0, "a listener that panics");
        engine.listen_for_tasks(Some(Box::new(panics_first))).unwrap();
        engine.request("start", json!("first")).unwrap();
        engine.request("start", json!("second")).unwrap();
        landed(&engine, &shared, &["first", "second"]);
        assert_eq!(heard.load(Ordering::SeqCst), 2, "the listener did not hear the task after its panic");
        engine.listen_for_tasks(None).unwrap();
        engine.request("start", json!("unheard")).unwrap();
        landed(&engine, &shared, &["unheard"]);
        assert_eq!(heard.load(Ordering::SeqCst), 2, "a listener set aside was told");
        assert_eq!(first.try_recv(), Err(mpsc::TryRecvError::Disconnected), "the listener replaced was told");
    }

    /// A listener is the caller's code, and so is its drop, which goes through the disposer: one replaced that
    /// panics as it goes is the call's answer, and the listener set is told all the same; one that panics as the
    /// engine ends is the close's answer.
    #[test]
    fn a_listener_that_panics_as_it_goes_is_let_go_of_through_the_disposer() {
        let (engine, shared, _first) = ticking();
        let replaced = PanicsAsItGoes;
        engine
            .listen_for_tasks(Some(Box::new(move |_| {
                let _ = &replaced;
            })))
            .unwrap();
        let (told, heard) = mpsc::channel();
        let ending = PanicsAsItGoes;
        let replacing = engine.listen_for_tasks(Some(Box::new(move |event| {
            let _ = &ending;
            drop(told.send(event));
        })));
        assert_eq!(replacing, Err(CraftError::internal(HANDED_IN_PANIC)), "the replaced listener's panic is the call's answer");
        engine.request("start", json!("after")).unwrap();
        shared.finish(&["after"]);
        assert_eq!(heard.recv_timeout(DEADLINE), Ok(TaskEvent::Landed(json!({ "id": "after" }))), "the listener set was not told");
        assert_eq!(engine.close(), Err(CraftError::internal(HANDED_IN_PANIC)), "the close's answer");
    }
}
