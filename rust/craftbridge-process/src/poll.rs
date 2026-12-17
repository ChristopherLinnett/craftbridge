use std::time::{Duration, Instant};

/// How often a wait looks again.
pub(crate) const POLL: Duration = Duration::from_millis(20);

/// The instant `within` from now, or none when it lies past every instant the clock can count.
pub(crate) fn deadline(within: Duration) -> Option<Instant> {
    Instant::now().checked_add(within)
}

/// Poll `done` until it holds, and say whether it did before `stuck_after` passed. A `stuck_after` past
/// every instant the clock can count sets no deadline, so the wait lasts until `done` holds.
pub fn poll_until(stuck_after: Duration, mut done: impl FnMut() -> bool) -> bool {
    let deadline = deadline(stuck_after);
    while !done() {
        if deadline.is_some_and(|deadline| Instant::now() > deadline) {
            return false;
        }
        std::thread::sleep(POLL);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A wait too long for the clock to count is no panic: it has no deadline, and ends once its condition
    /// holds.
    #[test]
    fn a_wait_past_what_the_clock_counts_ends_when_its_condition_holds() {
        let mut looks = 0;
        assert!(poll_until(Duration::MAX, || {
            looks += 1;
            looks == 3
        }));
    }
}
