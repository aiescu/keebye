//! Looks at the terminals that need it, and sleeps while none does.

use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use super::Terminals;

/// The time as the terminals need it.
pub(super) struct Moment {
    pub instant: Instant,
    /// Unix seconds.
    pub unix: i64,
    /// Seconds east of UTC.
    pub utc_offset: i32,
}

impl Moment {
    pub fn now() -> Self {
        let since = SystemTime::now().duration_since(UNIX_EPOCH);
        let unix = since.map_or(0, |since| since.as_secs() as i64);
        Self {
            instant: Instant::now(),
            unix,
            utc_offset: crate::insights::utc_offset(unix),
        }
    }
}

#[derive(Default)]
pub(super) struct Clock {
    woken: Mutex<bool>,
    bell: Condvar,
}

impl Clock {
    pub fn wake(&self) {
        *self.woken.lock().unwrap_or_else(|p| p.into_inner()) = true;
        self.bell.notify_one();
    }

    /// Sleeps until `until` or until something wakes it. Without `until` only
    /// the latter.
    fn sleep(&self, until: Option<Instant>) {
        let mut woken = self.woken.lock().unwrap_or_else(|p| p.into_inner());
        while !*woken {
            let Some(until) = until else {
                woken = self.bell.wait(woken).unwrap_or_else(|p| p.into_inner());
                continue;
            };
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            let waited = self.bell.wait_timeout(woken, left);
            woken = waited.unwrap_or_else(|p| p.into_inner()).0;
        }
        *woken = false;
    }
}

/// Runs until the terminals are gone. `permitted` says whether the account may
/// use autonomous mode.
pub(super) fn run(clock: &Arc<Clock>, terminals: &Weak<Terminals>, permitted: &dyn Fn() -> bool) {
    let mut awake = None;
    while let Some(all) = terminals.upgrade() {
        let now = Moment::now();
        let next = all.look(&now, permitted);
        if !all.need_computer(&now) || !permitted() {
            awake = None;
        } else if awake.is_none() {
            awake = Some(crate::keep_awake::hold());
        }
        drop(all);
        clock.sleep(next);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_clock_with_nothing_to_do_sleeps_until_it_is_woken() {
        let clock = Arc::new(Clock::default());
        let other = clock.clone();
        let waker = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            other.wake();
        });
        let start = Instant::now();
        clock.sleep(None);
        assert!(start.elapsed() >= Duration::from_millis(50));
        waker.join().unwrap();
        // A wake-up during a look is not lost.
        clock.wake();
        clock.sleep(None);
        let start = Instant::now();
        clock.sleep(Some(start + Duration::from_millis(30)));
        assert!(start.elapsed() >= Duration::from_millis(30));
    }
}
