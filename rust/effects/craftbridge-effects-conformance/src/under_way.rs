//! What keeps the background tasks a step leaves under way until the step's reads are recorded.
//!
//! `jobs.list` lists a background task among its `running` ones for as long as the task's work runs, which over a
//! document as small as a scenario's is a few milliseconds: a read made after the call that started the task finds it
//! running, or finished, by the machine's speed. So a step that leaves tasks under way says how many
//! ([`crate::corpus::Step::under_way`]), and each is held at the first expression it evaluates, inside the expression
//! engine the runner puts around the session's, before that engine is asked. A task has said nothing of itself since
//! it began the frame it evaluates the expression for, so what the reads find it saying is the same on every run,
//! whatever the machine's speed. It goes on once the reads are recorded.
//!
//! Only the threads a task works on are held: the thread that makes the step's calls and its reads evaluates
//! expressions too, as `get_property` does, and would wait for itself. One task is told from another by the property
//! whose expression it evaluates, since a task that takes a batch of frames evaluates the same one on several threads
//! at once: each task a step leaves under way evaluates an expression of its own.

use crate::hold::LIMIT;
use effectcraft_engine::keyframe::Value;
use effectcraft_engine::project::{ItemId, Layer, LayerId, Property, Uid};
use effectcraft_engine::render::{EvalCtx, ExprHost};
use std::collections::BTreeSet;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::ThreadId;
use std::time::Duration;

/// The property a task is held at the expression of: its composition, its layer and its own id.
type Place = (ItemId, LayerId, Uid);

/// The tasks of one step, as the threads they work on and the step's own thread share them.
#[derive(Default)]
struct Held {
    /// Whether a task that evaluates an expression waits: until the step's reads are recorded, or a task waits out
    /// the limit.
    holding: bool,
    /// Where each task met so far was held.
    at: BTreeSet<Place>,
    /// A task waited out the limit, so it went on before the step's reads were recorded.
    overdue: bool,
}

/// The hold of one step's background tasks, shared by the step, which waits for them and lets them go, and the
/// expression engine they are held in.
#[derive(Clone)]
pub(crate) struct UnderWay {
    /// How many tasks the step leaves under way.
    tasks: usize,
    /// The thread that makes the step's calls and its reads, which is never held.
    step: ThreadId,
    limit: Duration,
    held: Arc<(Mutex<Held>, Condvar)>,
}

impl UnderWay {
    /// The hold of a step that leaves `tasks` background tasks under way, made on the thread that makes the step's
    /// calls. A step that leaves none has nothing held.
    pub(crate) fn of(tasks: usize) -> Self {
        Self::within(LIMIT, tasks)
    }

    /// [`Self::of`], with no task held, and none waited for, longer than `limit`.
    fn within(limit: Duration, tasks: usize) -> Self {
        let held = Held { holding: tasks > 0, ..Held::default() };
        UnderWay { tasks, step: std::thread::current().id(), limit, held: Arc::new((Mutex::new(held), Condvar::new())) }
    }

    /// `expressions`, with each task that evaluates one held first.
    pub(crate) fn around(&self, expressions: Arc<dyn ExprHost>) -> Arc<dyn ExprHost> {
        Arc::new(Holding { wrapped: expressions, tasks: self.clone() })
    }

    /// Wait until every task the step leaves under way is held, once its calls have answered. A step whose tasks do
    /// not all come to be held fails: the reads would find one running or finished by the machine's speed.
    pub(crate) fn reached(&self) -> Result<(), String> {
        self.counted(&self.wait_while(self.locked(), |held| held.holding && held.at.len() < self.tasks))
    }

    /// Let the tasks go on, once the step's reads are recorded. A step fails when a task had gone on by then, or when
    /// more were under way than it says, one of which may have been met too late for the reads.
    pub(crate) fn release(&self) -> Result<(), String> {
        let mut held = self.locked();
        held.holding = false;
        self.held.1.notify_all();
        if held.overdue {
            return Err(format!("a background task was held for {:?}, and the step's reads were not recorded by then", self.limit));
        }
        self.counted(&held)
    }

    /// Whether as many tasks are held as the step leaves under way.
    fn counted(&self, held: &Held) -> Result<(), String> {
        let met = held.at.len();
        if met == self.tasks {
            return Ok(());
        }
        Err(format!("the step says {} for the background tasks it leaves under way, and {met} evaluated an expression of its own to be held at", self.tasks))
    }

    /// Hold the thread that is about to evaluate the expression at `place`, when it is a task's.
    fn hold(&self, place: Place) {
        if std::thread::current().id() == self.step {
            return;
        }
        let mut held = self.locked();
        if !held.holding {
            return;
        }
        held.at.insert(place);
        self.held.1.notify_all();
        let mut held = self.wait_while(held, |held| held.holding);
        if held.holding {
            (held.holding, held.overdue) = (false, true);
            self.held.1.notify_all();
        }
    }

    fn locked(&self) -> MutexGuard<'_, Held> {
        self.held.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `held` again, once `waits` is false of it or the limit has passed.
    fn wait_while<'a>(&'a self, held: MutexGuard<'a, Held>, waits: impl Fn(&Held) -> bool) -> MutexGuard<'a, Held> {
        self.held.1.wait_timeout_while(held, self.limit, |held| waits(held)).unwrap_or_else(PoisonError::into_inner).0
    }
}

/// An expression engine that evaluates by `wrapped`, once each task that asks it is let go.
struct Holding {
    wrapped: Arc<dyn ExprHost>,
    tasks: UnderWay,
}

impl ExprHost for Holding {
    fn eval(&self, ctx: &EvalCtx, layer: &Layer, prop: &Property, value: &Value) -> Result<Value, String> {
        self.tasks.hold((ctx.comp_id, layer.id, prop.uid));
        self.wrapped.eval(ctx, layer, prop, value)
    }

    fn eval_text_selector(&self, ctx: &EvalCtx, layer: &Layer, prop: &Property, index: usize, total: usize, selector: [f64; 3]) -> Result<[f64; 3], String> {
        self.tasks.hold((ctx.comp_id, layer.id, prop.uid));
        self.wrapped.eval_text_selector(ctx, layer, prop, index, total, selector)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    fn place(comp: u64) -> Place {
        (ItemId(comp), LayerId(2), 3)
    }

    /// Two tasks are held, one of them on two threads at once, which is one task still: the wait for them answers
    /// once both are, and no thread goes on before the release, which each thread reads for itself as it goes on. The
    /// step's own thread is held at neither.
    #[test]
    fn every_task_is_held_from_its_first_expression_until_the_release_and_the_step_s_thread_never_is() {
        let (tasks, released) = (UnderWay::of(2), AtomicBool::new(false));
        std::thread::scope(|scope| {
            let works = [1, 1, 4].map(|comp| {
                let (tasks, released) = (&tasks, &released);
                scope.spawn(move || {
                    tasks.hold(place(comp));
                    released.load(Ordering::SeqCst)
                })
            });
            assert_eq!(tasks.reached(), Ok(()));
            assert_eq!(tasks.locked().at, BTreeSet::from([place(1), place(4)]));
            tasks.hold(place(9));
            released.store(true, Ordering::SeqCst);
            assert_eq!(tasks.release(), Ok(()), "the step's own thread is no task");
            for work in works {
                assert!(work.join().unwrap(), "a task went on before it was let go");
            }
        });
        std::thread::scope(|scope| scope.spawn(|| tasks.hold(place(5))).join().unwrap());
        assert_eq!(tasks.locked().at.len(), 2, "nothing is held once the tasks are let go");
    }

    /// A step that leaves no task under way waits for none, and one of another step's threads is not held by it.
    #[test]
    fn a_step_that_leaves_no_task_under_way_holds_none() {
        let tasks = UnderWay::of(0);
        std::thread::scope(|scope| scope.spawn(|| tasks.hold(place(1))).join().unwrap());
        assert_eq!((tasks.reached(), tasks.release()), (Ok(()), Ok(())));
    }

    /// A step that says it leaves more tasks under way than are held fails once the limit has passed, and one that
    /// says fewer fails as it lets them go, each naming both counts.
    #[test]
    fn a_step_that_miscounts_its_tasks_fails() {
        let said = |tasks: usize, met: usize| {
            format!("the step says {tasks} for the background tasks it leaves under way, and {met} evaluated an expression of its own to be held at")
        };
        assert_eq!(UnderWay::within(Duration::from_millis(50), 1).reached(), Err(said(1, 0)));
        let tasks = UnderWay::of(1);
        std::thread::scope(|scope| {
            scope.spawn(|| tasks.hold(place(1)));
            assert_eq!(tasks.reached(), Ok(()));
            scope.spawn(|| tasks.hold(place(2)));
            drop(tasks.wait_while(tasks.locked(), |held| held.at.len() < 2));
            assert_eq!(tasks.release(), Err(said(1, 2)));
        });
    }

    /// A task no release reaches goes on at the limit, so a call that waits for one held ends, and the step fails.
    #[test]
    fn a_task_held_past_the_limit_goes_on_and_fails_its_step() {
        let tasks = UnderWay::within(Duration::from_millis(50), 1);
        std::thread::scope(|scope| scope.spawn(|| tasks.hold(place(1))).join().unwrap());
        assert_eq!(tasks.release(), Err("a background task was held for 50ms, and the step's reads were not recorded by then".to_string()));
    }
}
