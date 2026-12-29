//! When it is time again for what Keebye does by itself while it runs: looking
//! for an update, and taking old words out of the file.

use std::time::{Duration, SystemTime};

/// Whether `wait` has passed since `last`, by the wall clock. A timer stands
/// still while a computer sleeps, so after two days asleep it would still have
/// most of its day to go. A clock that was set back counts as passed: it would
/// otherwise put the next time off by as much.
pub fn due(last: SystemTime, wait: Duration, now: SystemTime) -> bool {
    now.duration_since(last)
        .map_or(true, |passed| passed >= wait)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: Duration = Duration::from_secs(60 * 60);
    const DAY: Duration = Duration::from_secs(24 * 60 * 60);

    #[test]
    fn it_is_due_once_the_time_has_passed_on_the_wall_clock() {
        let last = SystemTime::UNIX_EPOCH + 20_000 * DAY;
        assert!(!due(last, DAY, last));
        assert!(!due(last, DAY, last + 23 * HOUR));
        assert!(due(last, DAY, last + DAY));
        // The computer slept for two days, or runs for weeks.
        assert!(due(last, DAY, last + 2 * DAY));
        assert!(!due(last, HOUR, last + HOUR / 2));
        assert!(due(last, HOUR, last + HOUR));
    }

    #[test]
    fn a_clock_that_was_set_back_puts_nothing_off() {
        let last = SystemTime::UNIX_EPOCH + 20_000 * DAY;
        assert!(due(last, DAY, last - 300 * DAY));
        assert!(due(last, HOUR, last - HOUR));
    }
}
