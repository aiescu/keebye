//! Producer-side admission: commands rejected while the synchronous worker is
//! busy never enter its queue. Update installation shares the same idle slot.
use crate::hotkey::Cmd;
use std::sync::atomic::{AtomicU8, Ordering};

const LOADING: u8 = 0;
const IDLE: u8 = 1;
const RECORDING: u8 = 2;
const PROCESSING: u8 = 3;
const UPDATING: u8 = 4;
const REKEYING: u8 = 0x80;
const CAPTURING: u8 = 0x40;
const CONFIGURING: u8 = 0x20;
const FLAGS: u8 = REKEYING | CAPTURING | CONFIGURING;
const PHASE: u8 = !FLAGS;

pub struct Admission(AtomicU8);
impl Default for Admission {
    fn default() -> Self {
        Self(AtomicU8::new(LOADING))
    }
}
impl Admission {
    pub fn admit(&self, cmd: Cmd) -> bool {
        let transition = match cmd {
            Cmd::StartRecording => (IDLE, RECORDING),
            Cmd::StopAndInsert | Cmd::Cancel => (RECORDING, PROCESSING),
            Cmd::None => return false,
        };
        self.0
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |state| {
                if state & PHASE != transition.0
                    || (cmd == Cmd::StartRecording && state & FLAGS != 0)
                {
                    None
                } else {
                    Some(transition.1 | (state & FLAGS))
                }
            })
            .is_ok()
    }
    /// True only when this completion released its slot. A failed start must
    /// retain PROCESSING until its already-queued stop is consumed.
    pub fn finished(&self, cmd: Cmd, idle: bool) -> bool {
        if !idle {
            return false;
        }
        let expected = match cmd {
            Cmd::StartRecording => RECORDING,
            Cmd::StopAndInsert | Cmd::Cancel => PROCESSING,
            Cmd::None => return false,
        };
        self.0
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |state| {
                (state & PHASE == expected).then_some(IDLE | (state & FLAGS))
            })
            .is_ok()
    }
    /// Native taps query active gestures separately to discard stale toggles.
    pub fn gesture_allowed(&self, active: bool) -> bool {
        if active {
            self.state() == "recording"
        } else {
            self.state() == "idle"
        }
    }
    /// [`Self::gesture_allowed`] for the Windows hook, which swallows a press
    /// whose start is refused. A busy Keebye keeps its key there: Windows opens
    /// the Start menu or a menu bar for a tap it sees on its own. Choosing a
    /// shortcut in Settings needs the real key, so that press is let through.
    pub fn gesture_claimed(&self, active: bool) -> bool {
        if active {
            self.gesture_allowed(true)
        } else {
            self.0.load(Ordering::Acquire) & CAPTURING == 0
        }
    }
    pub fn release(&self) {
        let _ = self
            .0
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |state| {
                Some(IDLE | (state & FLAGS))
            });
    }
    /// Whether the worker cycle is idle, independently of tap replacement.
    pub fn cycle_idle(&self) -> bool {
        self.0.load(Ordering::Acquire) & PHASE == IDLE
    }
    pub fn state(&self) -> &'static str {
        let state = self.0.load(Ordering::Acquire);
        if state & FLAGS != 0 && state & PHASE == IDLE {
            return "loading";
        }
        match state & PHASE {
            IDLE => "idle",
            RECORDING => "recording",
            PROCESSING => "transcribing",
            UPDATING => "updating",
            _ => "loading",
        }
    }
    /// The single tap controller owns this guard across replacement/rollback.
    /// One atomic word prevents a start CAS from slipping past the inhibition.
    pub fn block_starts_for_rekey(&self) -> RekeyReservation<'_> {
        self.0.fetch_or(REKEYING, Ordering::AcqRel);
        RekeyReservation(self)
    }
    pub fn begin_hotkey_capture(&self) -> bool {
        self.0
            .compare_exchange(IDLE, IDLE | CAPTURING, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }
    pub fn end_hotkey_capture(&self) {
        self.0.fetch_and(!CAPTURING, Ordering::AcqRel);
    }
    /// First-run choices can be saved while the recognizer warms up. Keep
    /// this separate from the worker phase so that neither finishing startup
    /// nor a failed save can admit a key press before both are complete.
    pub fn reserve_settings(&self) -> Option<SettingsReservation<'_>> {
        self.0
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |state| {
                matches!(state, LOADING | IDLE).then_some(state | CONFIGURING)
            })
            .ok()?;
        Some(SettingsReservation(self))
    }
    pub fn reserve_update(&self) -> Option<UpdateReservation<'_>> {
        self.0
            .compare_exchange(IDLE, UPDATING, Ordering::AcqRel, Ordering::Acquire)
            .ok()?;
        Some(UpdateReservation(self))
    }
}
pub struct RekeyReservation<'a>(&'a Admission);
impl Drop for RekeyReservation<'_> {
    fn drop(&mut self) {
        self.0 .0.fetch_and(!REKEYING, Ordering::AcqRel);
    }
}
pub struct SettingsReservation<'a>(&'a Admission);
impl Drop for SettingsReservation<'_> {
    fn drop(&mut self) {
        self.0 .0.fetch_and(!CONFIGURING, Ordering::AcqRel);
    }
}
pub struct UpdateReservation<'a>(&'a Admission);
impl Drop for UpdateReservation<'_> {
    fn drop(&mut self) {
        self.0.release();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn startup_and_settings_can_finish_in_either_order() {
        let a = Admission::default();
        let guard = a.reserve_settings().expect("onboarding during model load");
        assert!(a.reserve_settings().is_none());
        drop(guard);
        assert_eq!(a.state(), "loading");
        assert!(!a.admit(Cmd::StartRecording));

        let guard = a.reserve_settings().unwrap();
        a.release();
        assert!(!a.admit(Cmd::StartRecording));
        assert!(a.reserve_update().is_none());
        assert!(!a.begin_hotkey_capture());
        drop(guard);
        assert!(a.admit(Cmd::StartRecording));
    }

    #[test]
    fn settings_exclude_busy_workers_and_leave_tap_replacement_intact() {
        let a = Admission::default();
        a.release();
        let install = a.reserve_update().unwrap();
        assert!(a.reserve_settings().is_none());
        drop(install);
        assert!(a.begin_hotkey_capture());
        assert!(a.reserve_settings().is_none());
        a.end_hotkey_capture();
        let changes = a.reserve_settings().unwrap();
        let rekey = a.block_starts_for_rekey();
        drop(changes);
        assert!(!a.admit(Cmd::StartRecording));
        assert!(a.reserve_settings().is_none());
        drop(rekey);
        assert!(a.admit(Cmd::StartRecording));
        assert!(a.reserve_settings().is_none());
        assert!(a.admit(Cmd::StopAndInsert));
        assert!(a.reserve_settings().is_none());
    }

    #[test]
    fn capture_reserves_only_idle_and_release_preserves_rekey_and_enabled_admission() {
        let a = Admission::default();
        assert!(!a.begin_hotkey_capture());
        a.release();
        assert!(a.begin_hotkey_capture());
        assert!(!a.admit(Cmd::StartRecording));
        assert!(!a.gesture_allowed(false));
        assert!(a.reserve_update().is_none());
        let rekey = a.block_starts_for_rekey();
        a.end_hotkey_capture();
        assert!(!a.admit(Cmd::StartRecording));
        drop(rekey);
        assert!(a.admit(Cmd::StartRecording));
        assert!(!a.begin_hotkey_capture());
        assert!(a.admit(Cmd::Cancel));
        assert!(!a.begin_hotkey_capture());
    }
    #[test]
    fn a_busy_app_claims_the_windows_key_without_starting_and_shortcut_capture_does_not() {
        let a = Admission::default();
        let refused = |state: &str| {
            assert_eq!(a.state(), state);
            assert!(a.gesture_claimed(false) && !a.gesture_claimed(true));
            assert!(!a.gesture_allowed(false) && !a.admit(Cmd::StartRecording));
        };
        refused("loading");
        a.release();
        assert!(a.gesture_claimed(false) && a.gesture_allowed(false));
        let settings = a.reserve_settings().unwrap();
        refused("loading");
        drop(settings);
        let update = a.reserve_update().unwrap();
        refused("updating");
        drop(update);
        assert!(a.admit(Cmd::StartRecording));
        assert!(a.gesture_claimed(true));
        assert!(a.admit(Cmd::StopAndInsert));
        refused("transcribing");
        a.release();
        assert!(a.begin_hotkey_capture());
        assert!(!a.gesture_claimed(false));
        let _rekey = a.block_starts_for_rekey();
        assert!(!a.gesture_claimed(false));
        a.end_hotkey_capture();
        assert!(a.gesture_claimed(false));
    }
    #[test]
    fn loading_and_processing_reject_gestures_but_accepted_stop_survives() {
        let a = Admission::default();
        assert!(!a.admit(Cmd::StartRecording));
        assert!(!a.admit(Cmd::StopAndInsert));
        a.release();
        assert!(a.admit(Cmd::StartRecording));
        assert!(!a.admit(Cmd::StartRecording));
        assert!(a.admit(Cmd::StopAndInsert));
        assert!(!a.admit(Cmd::StartRecording));
        assert!(!a.admit(Cmd::StopAndInsert));
        a.release();
        assert!(a.admit(Cmd::StartRecording));
        assert!(a.admit(Cmd::Cancel));
    }
    #[test]
    fn completion_reports_its_own_release_when_another_producer_reserves_immediately() {
        let a = Admission::default();
        a.release();
        assert!(a.admit(Cmd::StartRecording));
        assert!(a.admit(Cmd::Cancel));
        assert!(!a.finished(Cmd::StartRecording, true)); // queued cancel owns the slot
        let released = a.finished(Cmd::Cancel, true);
        let next = a.reserve_update().unwrap();
        // The worker is resuming with another reservation already in place.
        assert!(released);
        assert!(!a.cycle_idle());
        drop(next);
        assert!(!a.finished(Cmd::Cancel, true)); // already idle, no release
        assert!(a.admit(Cmd::StartRecording));
        assert!(a.finished(Cmd::StartRecording, true)); // failed before key-up
    }

    #[test]
    fn update_failure_or_panic_releases_idle() {
        let a = Admission::default();
        a.release();
        let _ = std::panic::catch_unwind(|| {
            let _reservation = a.reserve_update().unwrap();
            assert!(!a.admit(Cmd::StartRecording));
            panic!("install failure");
        });
        assert!(a.admit(Cmd::StartRecording));
        assert!(a.reserve_update().is_none());
    }
    #[test]
    fn racing_capture_and_start_have_exactly_one_winner() {
        for _ in 0..100 {
            let a = Admission::default();
            a.release();
            let gate = std::sync::Barrier::new(2);
            std::thread::scope(|s| {
                let start = s.spawn(|| {
                    gate.wait();
                    a.admit(Cmd::StartRecording)
                });
                gate.wait();
                let capture = a.begin_hotkey_capture();
                assert_ne!(start.join().unwrap(), capture);
                if capture {
                    a.end_hotkey_capture();
                } else {
                    assert_eq!(a.state(), "recording");
                }
            });
        }
    }
    #[test]
    fn racing_start_and_install_have_exactly_one_winner() {
        for _ in 0..100 {
            let a = Admission::default();
            a.release();
            let gate = std::sync::Barrier::new(2);
            std::thread::scope(|s| {
                let gate_ref = &gate;
                let a_ref = &a;
                let start = s.spawn(move || {
                    gate_ref.wait();
                    a_ref.admit(Cmd::StartRecording)
                });
                gate.wait();
                let install = a.reserve_update();
                assert_ne!(start.join().unwrap(), install.is_some());
            });
        }
    }
}
