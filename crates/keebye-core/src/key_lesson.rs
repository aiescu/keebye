//! Setup lets a new user press the dictation key before anything is recorded.
//!
//! While the lesson is on, a press goes the whole way a real one goes (the
//! system hands it to Keebye's listener, hold and tap work as chosen), but it
//! ends here and is only reported. So a key that is heard in the lesson is a
//! key that will dictate. A recording that was already running when the
//! lesson began is never touched: only a press that began in the lesson
//! belongs to it.

use crate::hotkey::Cmd;
use std::sync::atomic::{AtomicU8, Ordering};

const OFF: u8 = 0;
const WAITING: u8 = 1;
const PRESSED: u8 = 2;

/// What the page is told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Press {
    /// Keebye would listen now.
    Began,
    /// Keebye would type now.
    Ended,
}

#[derive(Default)]
pub struct KeyLesson(AtomicU8);

impl KeyLesson {
    pub const fn new() -> Self {
        Self(AtomicU8::new(OFF))
    }

    /// Report presses from now on. A lesson that is already on goes on.
    pub fn begin(&self) {
        self.step(OFF, WAITING);
    }

    pub fn end(&self) {
        self.0.store(OFF, Ordering::SeqCst);
    }

    /// Whether the listener should take the key for the lesson. `active`
    /// says that a press is under way, as the listener asks it.
    pub fn claims(&self, active: bool) -> bool {
        self.0.load(Ordering::SeqCst) == if active { PRESSED } else { WAITING }
    }

    /// Take `cmd` if it belongs to the lesson. `None` leaves it to dictation.
    pub fn take(&self, cmd: Cmd) -> Option<Press> {
        match cmd {
            Cmd::StartRecording => self.step(WAITING, PRESSED).then_some(Press::Began),
            Cmd::StopAndInsert | Cmd::Cancel => self.step(PRESSED, WAITING).then_some(Press::Ended),
            Cmd::None => None,
        }
    }

    fn step(&self, from: u8, to: u8) -> bool {
        self.0
            .compare_exchange(from, to, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_press_in_the_lesson_is_reported_and_never_reaches_dictation() {
        let lesson = KeyLesson::default();
        assert!(!lesson.claims(false));
        assert_eq!(lesson.take(Cmd::StartRecording), None);

        lesson.begin();
        assert!(lesson.claims(false) && !lesson.claims(true));
        for end in [Cmd::StopAndInsert, Cmd::Cancel] {
            assert_eq!(lesson.take(Cmd::StartRecording), Some(Press::Began));
            assert!(lesson.claims(true));
            assert_eq!(lesson.take(Cmd::None), None);
            assert_eq!(lesson.take(end), Some(Press::Ended));
            assert!(lesson.claims(false));
        }
        lesson.end();
        assert!(!lesson.claims(false));
        assert_eq!(lesson.take(Cmd::StartRecording), None);
    }

    #[test]
    fn a_recording_that_was_already_running_keeps_its_stop() {
        let lesson = KeyLesson::default();
        lesson.begin();
        assert!(!lesson.claims(true));
        assert_eq!(lesson.take(Cmd::StopAndInsert), None);
        assert_eq!(lesson.take(Cmd::Cancel), None);
    }

    #[test]
    fn leaving_the_page_with_the_key_down_ends_that_press_too() {
        let lesson = KeyLesson::default();
        lesson.begin();
        assert_eq!(lesson.take(Cmd::StartRecording), Some(Press::Began));
        lesson.end();
        assert!(!lesson.claims(true));
        assert_eq!(lesson.take(Cmd::StopAndInsert), None);
        // Coming back does not adopt the press that is still down.
        lesson.begin();
        assert!(!lesson.claims(true));
        assert_eq!(lesson.take(Cmd::StopAndInsert), None);
        assert_eq!(lesson.take(Cmd::StartRecording), Some(Press::Began));
        // Beginning again during a press leaves the press alone.
        lesson.begin();
        assert!(lesson.claims(true));
    }
}
