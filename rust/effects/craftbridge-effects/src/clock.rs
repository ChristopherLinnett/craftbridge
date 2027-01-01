//! The time that exports and previews go by: the machine's. A test may have one of its own, since a machine that runs every test
//! at once may hold up any thread of it for seconds, at any step.

#[cfg(test)]
pub(crate) use of_a_test::{Instant, sleep};
#[cfg(not(test))]
pub(crate) use std::{thread::sleep, time::Instant};

/// A time that stands still for as long as any thread that goes by it does something, or is held up at it. As all of them sleep it
/// goes on to when the first wakes. A thread must wait for another by sleeping too, or the time never goes on.
#[cfg(test)]
pub(crate) mod of_a_test {
    use std::cell::RefCell;
    use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
    use std::thread::ScopedJoinHandle;
    use std::time::{self, Duration};

    use crate::exporter::tests::HANGS_AFTER;

    struct Clock {
        begun: time::Instant,
        times: Mutex<Times>,
        goes_on: Condvar,
    }

    #[derive(Default)]
    struct Times {
        now: Duration,
        /// How many threads do something.
        awake: usize,
        /// When each of the others wakes.
        wakes: Vec<Duration>,
    }

    thread_local! {
        /// What this thread goes by, or `None` for the machine's time.
        // On Android clippy takes this for one that is not `const` (`craftbridge-core`, `src/export.rs`).
        #[allow(clippy::missing_const_for_thread_local)]
        static CLOCK: RefCell<Option<Arc<Clock>>> = const { RefCell::new(None) };
    }

    impl Clock {
        fn times(&self) -> MutexGuard<'_, Times> {
            self.times.lock().unwrap_or_else(PoisonError::into_inner)
        }

        /// One of the threads does nothing from now on.
        fn rests(&self, times: &mut Times) {
            times.awake -= 1;
            if times.awake == 0
                && let Some(first) = times.wakes.iter().min()
            {
                // One that was to wake by now and has not yet holds the time.
                times.now = times.now.max(*first);
                self.goes_on.notify_all();
            }
        }

        fn sleep(&self, time: Duration) {
            let mut times = self.times();
            let at = times.now + time;
            times.wakes.push(at);
            self.rests(&mut times);
            let (mut times, waited) = self.goes_on.wait_timeout_while(times, HANGS_AFTER, |times| times.now < at).unwrap_or_else(PoisonError::into_inner);
            let own = times.wakes.iter().position(|wakes| *wakes == at).unwrap();
            times.wakes.swap_remove(own);
            times.awake += 1;
            drop(times);
            assert!(!waited.timed_out(), "a thread that goes by this time waits for another and does not sleep");
        }
    }

    /// A thread that does something until this is dropped.
    struct Awake(Arc<Clock>);

    impl Awake {
        fn by(clock: Arc<Clock>) -> Self {
            clock.times().awake += 1;
            Self(clock)
        }
    }

    impl Drop for Awake {
        fn drop(&mut self) {
            self.0.rests(&mut self.0.times());
        }
    }

    /// What a thread goes by, for another to go by.
    pub(crate) struct Time(Option<Arc<Clock>>);

    /// Goes by another time until this is dropped, and then by this one again.
    pub(crate) struct GoesBy(Option<Arc<Clock>>);

    impl Time {
        /// That of this thread.
        pub(crate) fn here() -> Self {
            Self(CLOCK.with_borrow(Clone::clone))
        }

        /// Has this thread, which the one it is from waits for, go by it.
        pub(crate) fn taken_on(self) -> GoesBy {
            GoesBy(CLOCK.replace(self.0))
        }
    }

    impl Drop for GoesBy {
        fn drop(&mut self) {
            CLOCK.set(self.0.take());
        }
    }

    /// Has the test go by a time of its own until this is dropped.
    pub(crate) fn of_its_own() -> impl Sized {
        let clock = Arc::new(Clock { begun: time::Instant::now(), times: Mutex::default(), goes_on: Condvar::new() });
        (Awake::by(Arc::clone(&clock)), Time(Some(clock)).taken_on())
    }

    /// `does` for another thread, which goes by this one's time and counts from now on.
    pub(crate) fn beside<R>(does: impl FnOnce() -> R) -> impl FnOnce() -> R {
        let time = Time::here();
        let awake = time.0.clone().map(Awake::by);
        move || {
            let _goes = (awake, time.taken_on());
            does()
        }
    }

    /// What `thread` ends with, for which the time goes on.
    pub(crate) fn end_of<R>(thread: ScopedJoinHandle<'_, R>) -> std::thread::Result<R> {
        let clock = Time::here().0;
        clock.iter().for_each(|clock| clock.rests(&mut clock.times()));
        let ended = thread.join();
        clock.iter().for_each(|clock| clock.times().awake += 1);
        ended
    }

    pub(crate) fn sleep(time: Duration) {
        match Time::here().0 {
            Some(clock) => clock.sleep(time),
            None => std::thread::sleep(time),
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
    pub(crate) struct Instant(time::Instant);

    impl std::ops::AddAssign<Duration> for Instant {
        fn add_assign(&mut self, time: Duration) {
            self.0 += time;
        }
    }

    impl Instant {
        pub(crate) fn now() -> Self {
            Self(Time::here().0.map_or_else(time::Instant::now, |clock| clock.begun + clock.times().now))
        }

        pub(crate) fn elapsed(&self) -> Duration {
            Self::now().0.saturating_duration_since(self.0)
        }
    }

    /// One thread is held up for longer than the other sleeps, at its first step and between two.
    #[test]
    fn a_time_stands_still_for_as_long_as_one_of_its_threads_is_held_up() {
        let _time = of_its_own();
        let held_up = || std::thread::sleep(Duration::from_millis(50));
        let begun = Instant::now();
        std::thread::scope(|together| {
            let other = together.spawn(beside(|| {
                held_up();
                let first = begun.elapsed();
                sleep(Duration::from_millis(30));
                held_up();
                [first, begun.elapsed()]
            }));
            let mut at = Vec::new();
            for _ in 0..3 {
                sleep(Duration::from_millis(10));
                at.push(begun.elapsed().as_millis());
            }
            assert_eq!(at, [10, 20, 30]);
            assert_eq!(end_of(other).unwrap(), [0, 30].map(Duration::from_millis));
        });
    }
}
