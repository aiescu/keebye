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
            utc_offset: utc_offset(unix),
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

/// The local time zone's distance from UTC at this moment.
#[cfg(target_os = "macos")]
fn utc_offset(unix: i64) -> i32 {
    // SAFETY: both pointers are valid for the call, which fills the plain
    // structure or returns null.
    unsafe {
        let mut local: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&unix, &mut local).is_null() {
            return 0;
        }
        local.tm_gmtoff as i32
    }
}

#[cfg(windows)]
fn utc_offset(unix: i64) -> i32 {
    use std::os::raw::c_int;
    // `struct tm` as the UCRT lays it out.
    #[repr(C)]
    struct Tm {
        tm_sec: c_int,
        tm_min: c_int,
        tm_hour: c_int,
        tm_mday: c_int,
        tm_mon: c_int,
        tm_year: c_int,
        tm_wday: c_int,
        tm_yday: c_int,
        tm_isdst: c_int,
    }
    extern "C" {
        fn _localtime64_s(result: *mut Tm, time: *const i64) -> c_int;
        fn _mkgmtime64(time: *mut Tm) -> i64;
    }
    // SAFETY: both structures live through both calls, and all zeros is a valid
    // value of the plain `Tm`.
    unsafe {
        let mut local: Tm = std::mem::zeroed();
        if _localtime64_s(&mut local, &unix) != 0 {
            return 0;
        }
        (_mkgmtime64(&mut local) - unix) as i32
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

    #[test]
    fn the_time_zone_is_a_real_one() {
        let winter = 1_797_811_200;
        let offset = utc_offset(winter);
        assert_eq!(offset % (15 * 60), 0);
        assert!((-12 * 3600..=14 * 3600).contains(&offset));
    }
}
