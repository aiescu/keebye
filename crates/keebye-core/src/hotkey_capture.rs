//! The shortcut recorder reserves an idle cycle for one focused window.
//! Expiry and release never change the user's dictation-enabled preference.
use crate::admission::Admission;
use std::sync::Mutex;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CaptureOwner {
    Settings,
    Onboarding,
}

struct Capture {
    owner: CaptureOwner,
    id: u32,
    deadline_ms: u64,
}

#[derive(Default)]
struct State {
    last_id: u32,
    active: Option<Capture>,
}

#[derive(Default)]
pub struct CaptureLease(Mutex<State>);

impl CaptureLease {
    pub fn begin(&self, owner: CaptureOwner, now_ms: u64, admission: &Admission) -> Option<u32> {
        let mut state = self.0.lock().unwrap_or_else(|p| p.into_inner());
        let id = state.last_id.checked_add(1)?;
        if state.active.is_some() || !admission.begin_hotkey_capture() {
            return None;
        }
        state.last_id = id;
        state.active = Some(Capture {
            owner,
            id,
            deadline_ms: now_ms.saturating_add(30_000),
        });
        Some(id)
    }

    fn release_if(&self, admission: &Admission, matches: impl FnOnce(&Capture) -> bool) {
        let mut state = self.0.lock().unwrap_or_else(|p| p.into_inner());
        if state.active.as_ref().is_some_and(matches) {
            state.active = None;
            admission.end_hotkey_capture();
        }
    }

    /// A delayed webview release must match this exact reservation, even when
    /// the same window started recording another shortcut in the meantime.
    pub fn end(&self, owner: CaptureOwner, id: u32, admission: &Admission) {
        self.release_if(admission, |v| v.owner == owner && v.id == id);
    }

    /// The OS owns focus and close events, independent of the webview's IPC.
    pub fn blur(&self, owner: CaptureOwner, admission: &Admission) {
        self.release_if(admission, |v| v.owner == owner);
    }

    pub fn expire(&self, now_ms: u64, admission: &Admission) {
        self.release_if(admission, |v| now_ms >= v.deadline_ms);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hotkey::Cmd;
    use CaptureOwner::*;

    #[test]
    fn lease_expires_without_extending_on_repeated_begin_and_can_be_reused() {
        let a = Admission::default();
        a.release();
        let lease = CaptureLease::default();
        let id = lease.begin(Settings, 1000, &a).unwrap();
        assert_eq!(lease.begin(Onboarding, 2000, &a), None);
        lease.expire(30999, &a);
        assert!(!a.admit(Cmd::StartRecording));
        lease.expire(31000, &a);
        assert!(a.gesture_allowed(false));
        let next = lease.begin(Settings, 32000, &a).unwrap();
        assert_ne!(next, id);
        lease.expire(33000, &a);
        lease.end(Settings, id, &a);
        assert!(!a.gesture_allowed(false));
        lease.end(Settings, next, &a);
        lease.end(Settings, next, &a);
        assert!(a.admit(Cmd::StartRecording));
        assert_eq!(lease.begin(Onboarding, 34000, &a), None);
    }

    #[test]
    fn stale_focus_and_release_from_the_other_window_do_not_rearm_dictation() {
        let a = Admission::default();
        a.release();
        let lease = CaptureLease::default();
        let old = lease.begin(Settings, 0, &a).unwrap();
        lease.blur(Settings, &a);
        let fresh = lease.begin(Onboarding, 0, &a).unwrap();
        lease.end(Settings, old, &a);
        lease.end(Settings, fresh, &a);
        lease.blur(Settings, &a);
        assert!(!a.admit(Cmd::StartRecording));
        lease.blur(Onboarding, &a);
        assert!(a.admit(Cmd::StartRecording));
    }

    #[test]
    fn releasing_one_capture_preserves_an_independent_rekey_reservation() {
        let a = Admission::default();
        a.release();
        let lease = CaptureLease::default();
        let id = lease.begin(Onboarding, 0, &a).unwrap();
        let rekey = a.block_starts_for_rekey();
        lease.end(Onboarding, id, &a);
        assert!(!a.gesture_allowed(false));
        drop(rekey);
        assert!(a.gesture_allowed(false));
    }
}
