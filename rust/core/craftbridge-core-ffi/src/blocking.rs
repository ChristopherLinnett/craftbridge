//! Making a call that blocks into one a foreign caller can await without blocking its own thread: what
//! the engine cannot answer on a oneshot, such as stopping, which joins its thread.

use crate::error::CraftError;
use craftbridge_core::engine::guarded;
use std::thread;

/// The thread a call that blocks runs on ([`off_thread`]).
pub(crate) fn call_thread() -> thread::Builder {
    thread::Builder::new().name("craftbridge-call".to_string())
}

/// Run `work`, which blocks until the engine answers, on `thread`, one of its own, and wait for its answer
/// without blocking the caller's: Swift's and Kotlin's futures are polled on the app's own threads,
/// the main thread among them.
///
/// `take` gives `work` what it works on, on the caller's thread and only once the other has started: a thread
/// the system refuses fails the call with nothing taken, so it can be made again. A panic in `work` is the
/// call's `Internal` error, so none crosses the boundary. A caller that stops waiting leaves the call to
/// finish: the engine answers every call it accepted.
pub(crate) async fn off_thread<I, T, F>(thread: thread::Builder, take: impl FnOnce() -> I, work: F) -> Result<T, CraftError>
where
    I: Send + 'static,
    T: Send + 'static,
    F: FnOnce(I) -> Result<T, CraftError> + Send + 'static,
{
    let (give, given) = oneshot::channel();
    let (answer, answered) = oneshot::channel();
    thread
        .spawn(move || {
            // Nothing comes only when `take` panicked, and nobody waits then.
            let Ok(input) = given.recv() else { return };
            let outcome = guarded(|| work(input)).flatten();
            // The receiver is gone when the caller stopped waiting, and nobody wants the answer then.
            let _ = answer.send(outcome);
        })
        .map_err(|error| CraftError::internal(format!("cannot start a thread for the call: {error}")))?;
    // The thread waits for this, so it is there to take it.
    let _ = give.send(take());
    answered.await.unwrap_or_else(|_| Err(CraftError::internal("the call's thread stopped without answering")))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A thread no system starts: its stack is larger than the memory any can address.
    pub(crate) fn refused_thread() -> thread::Builder {
        call_thread().stack_size(1 << 60)
    }

    #[test]
    fn the_work_runs_on_another_thread_than_what_it_takes_and_its_answer_comes_back() {
        let caller = thread::current().id();
        let answer = pollster::block_on(off_thread(
            call_thread(),
            || thread::current().id(),
            move |taken_on| Ok((taken_on == caller, thread::current().id() != caller)),
        ));
        assert_eq!(answer, Ok((true, true)));
    }

    #[test]
    fn a_thread_that_cannot_be_started_fails_the_call_with_nothing_taken() {
        let mut taken = false;
        let answer = pollster::block_on(off_thread(refused_thread(), || taken = true, |()| Ok(())));
        assert!(matches!(&answer, Err(CraftError::Internal { message }) if message.contains("cannot start a thread")), "{answer:?}");
        assert!(!taken, "the call took what no thread was there to work on");
    }

    #[test]
    fn the_works_error_comes_back_as_it_is() {
        let answer = pollster::block_on(off_thread(call_thread(), || (), |()| Err::<(), _>(CraftError::Cancelled)));
        assert_eq!(answer, Err(CraftError::Cancelled));
    }

    #[test]
    fn a_panic_in_the_work_is_internal() {
        let answer = pollster::block_on(off_thread(call_thread(), || (), |()| -> Result<(), CraftError> { panic!("the glue blew up") }));
        assert_eq!(answer, Err(CraftError::internal("the glue blew up")));
    }
}
