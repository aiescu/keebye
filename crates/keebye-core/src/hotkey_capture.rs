//! Settings key-recorder lease. Never changes the persisted dictation-enabled preference.
use crate::admission::Admission;
use std::sync::Mutex;
#[derive(Default)]
pub struct CaptureLease {
    deadline: Mutex<Option<u64>>,
}
impl CaptureLease {
    pub fn begin(&self, now_ms: u64, admission: &Admission) -> bool {
        let mut deadline = self.deadline.lock().unwrap_or_else(|p| p.into_inner());
        if deadline.is_some() {
            return false;
        }
        if !admission.begin_hotkey_capture() {
            return false;
        }
        *deadline = Some(now_ms.saturating_add(30_000));
        true
    }
    pub fn end(&self, admission: &Admission) {
        let mut deadline = self.deadline.lock().unwrap_or_else(|p| p.into_inner());
        *deadline = None;
        admission.end_hotkey_capture();
    }
    pub fn expire(&self, now_ms: u64, admission: &Admission) {
        let mut deadline = self.deadline.lock().unwrap_or_else(|p| p.into_inner());
        if deadline.is_some_and(|d| now_ms >= d) {
            *deadline = None;
            admission.end_hotkey_capture();
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::hotkey::Cmd;
    #[test]
    fn lease_expires_without_extending_on_repeated_begin_and_can_be_reused() {
        let a = Admission::default();
        a.release();
        let lease = CaptureLease::default();
        assert!(lease.begin(1000, &a));
        assert!(!lease.begin(2000, &a));
        lease.expire(30999, &a);
        assert!(!a.admit(Cmd::StartRecording));
        lease.expire(31000, &a);
        assert!(a.gesture_allowed(false));
        assert!(lease.begin(32000, &a));
        lease.expire(33000, &a); // old expiry cannot release the newer lease
        assert!(!a.gesture_allowed(false));
        lease.end(&a);
        lease.end(&a);
        assert!(a.admit(Cmd::StartRecording));
        assert!(!lease.begin(34000, &a));
    }
}
