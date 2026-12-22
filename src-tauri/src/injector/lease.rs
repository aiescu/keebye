//! A second paste must never back up a transient transcript or a concealed
//! draft while the previous paste is waiting to restore the user's clipboard.
//! A lease can move to the delayed restore thread. No OS clipboard handle or
//! Rust mutex is held during the delay, and other apps remain free to copy.

use std::sync::{Condvar, Mutex};
use std::time::Duration;

static ACTIVE: Mutex<bool> = Mutex::new(false);
static FINISHED: Condvar = Condvar::new();

pub(super) struct Lease(());

impl Lease {
    /// Waits for a restore in progress, so that dictating again right away is
    /// not refused. The second half is room for a slow one.
    pub(super) fn acquire() -> Option<Self> {
        Self::within(super::RESTORE_DELAY * 2)
    }

    pub(super) fn within(limit: Duration) -> Option<Self> {
        let active = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
        let (mut active, _) = FINISHED
            .wait_timeout_while(active, limit, |busy| *busy)
            .unwrap_or_else(|e| e.into_inner());
        if *active {
            return None;
        }
        *active = true;
        Some(Self(()))
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        *ACTIVE.lock().unwrap_or_else(|e| e.into_inner()) = false;
        FINISHED.notify_one();
    }
}

/// Tests share the one lease, so they take turns.
#[cfg(test)]
pub(super) fn turn() -> std::sync::MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::new(());
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn only_a_finished_restore_releases_the_next_snapshot() {
        let _turn = turn();
        let lease = Lease::acquire().unwrap();
        let (finish, pending) = mpsc::channel();
        let restore = std::thread::spawn(move || {
            pending.recv().unwrap();
            drop(lease);
        });
        assert!(Lease::within(Duration::ZERO).is_none());
        finish.send(()).unwrap();
        let next = Lease::within(Duration::from_secs(2)).unwrap();
        restore.join().unwrap();
        assert!(Lease::within(Duration::ZERO).is_none());
        drop(next);
        assert!(Lease::within(Duration::ZERO).is_some());
    }

    #[test]
    fn a_slow_restore_does_not_turn_the_next_dictation_away() {
        let _turn = turn();
        let lease = Lease::acquire().unwrap();
        let restore = std::thread::spawn(move || {
            // Putting back a large copy on a busy Mac takes a while.
            std::thread::sleep(crate::injector::RESTORE_DELAY + Duration::from_millis(300));
            drop(lease);
        });
        assert!(Lease::acquire().is_some());
        restore.join().unwrap();
    }
}
