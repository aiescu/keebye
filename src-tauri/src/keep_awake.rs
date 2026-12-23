//! Keep the computer from idle sleep while work goes on without a person.
//! The screen may still go dark, and closing the lid still puts it to sleep.
use std::sync::{Arc, Mutex, PoisonError, Weak};

/// The computer stays awake until the last guard is dropped.
pub struct Guard(#[allow(dead_code)] Arc<Awake>);

/// Best effort: when the system refuses, the work goes on and may be
/// interrupted by sleep.
pub fn hold() -> Guard {
    static SHARED: Mutex<Weak<Awake>> = Mutex::new(Weak::new());
    hold_in(&SHARED)
}

/// One helper serves every guard.
fn hold_in(shared: &Mutex<Weak<Awake>>) -> Guard {
    let mut shared = shared.lock().unwrap_or_else(PoisonError::into_inner);
    Guard(shared.upgrade().unwrap_or_else(|| {
        let awake = Arc::new(Awake::start());
        *shared = Arc::downgrade(&awake);
        awake
    }))
}

#[cfg(not(windows))]
struct Awake(Option<std::process::Child>);

#[cfg(not(windows))]
impl Awake {
    /// `-i` leaves the screen alone. `-w` ends the helper with Keebye, even
    /// after a crash.
    fn start() -> Self {
        use std::process::{Command, Stdio};
        Self(
            Command::new("/usr/bin/caffeinate")
                .args(["-i", "-w", &std::process::id().to_string()])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .ok(),
        )
    }
}

#[cfg(not(windows))]
impl Drop for Awake {
    fn drop(&mut self) {
        if let Some(helper) = &mut self.0 {
            let _ = helper.kill();
            let _ = helper.wait();
        }
    }
}

/// Windows ties the request to the thread that made it, so that thread stays
/// until the sender is dropped.
#[cfg(windows)]
struct Awake(#[allow(dead_code)] std::sync::mpsc::Sender<()>);

#[cfg(windows)]
impl Awake {
    fn start() -> Self {
        use windows::Win32::System::Power::{
            SetThreadExecutionState, ES_CONTINUOUS, ES_SYSTEM_REQUIRED,
        };
        let (held, released) = std::sync::mpsc::channel();
        let _ = std::thread::Builder::new()
            .name("keebye-awake".into())
            .spawn(move || {
                // SAFETY: both calls only change this thread's own request.
                unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
                let _ = released.recv();
                unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
            });
        Self(held)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guards_share_one_helper_until_the_last_is_gone() {
        let shared = Mutex::new(Weak::new());
        let first = hold_in(&shared);
        let second = hold_in(&shared);
        assert!(Arc::ptr_eq(&first.0, &second.0));
        drop(first);
        assert!(shared.lock().unwrap().upgrade().is_some());
        drop(second);
        assert!(shared.lock().unwrap().upgrade().is_none());
        let again = hold_in(&shared);
        assert!(shared.lock().unwrap().upgrade().is_some());
        drop(again);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_helper_runs_only_while_it_is_held() {
        let shared = Mutex::new(Weak::new());
        let guard = hold_in(&shared);
        let pid = guard.0 .0.as_ref().expect("caffeinate starts").id() as i32;
        // SAFETY: signal 0 only asks whether the process exists.
        let exists = || unsafe { libc::kill(pid, 0) } == 0;
        assert!(exists());
        drop(guard);
        assert!(!exists());
    }
}
