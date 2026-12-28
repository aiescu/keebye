//! The voice of the task alerts. It says one line at a time, and none into a
//! microphone that listens: a recording that starts cuts it off, and it says
//! the line again afterwards.

use std::process::Child;

use keebye_core::notice::Spoken;

/// How often to look whether a line has been said, in milliseconds.
const CHECK: u64 = 200;

/// A line that is being said.
pub(super) trait Saying {
    fn over(&mut self) -> bool;
    fn stop(&mut self);
}

impl Saying for Child {
    fn over(&mut self) -> bool {
        !matches!(self.try_wait(), Ok(None))
    }

    fn stop(&mut self) {
        let _ = self.kill();
        let _ = self.wait();
    }
}

pub(super) struct Voice<S = Child> {
    lines: Spoken,
    saying: Option<(String, S)>,
}

impl<S> Default for Voice<S> {
    fn default() -> Self {
        Self {
            lines: Spoken::default(),
            saying: None,
        }
    }
}

impl<S: Saying> Voice<S> {
    pub(super) fn add(&mut self, line: String) {
        self.lines.add(line);
    }

    /// Another account: nothing of the last one is said any more.
    pub(super) fn clear(&mut self) {
        self.lines.clear();
        if let Some((_, mut saying)) = self.saying.take() {
            saying.stop();
        }
    }

    /// Says the next line if it is its turn, with `start`. Returns when to look
    /// again although nothing has happened.
    pub(super) fn look(
        &mut self,
        now: u64,
        held: bool,
        start: impl FnOnce(&str) -> Option<S>,
    ) -> Option<u64> {
        if let Some((line, mut saying)) = self.saying.take_if(|(_, saying)| !saying.over()) {
            if !held {
                self.saying = Some((line, saying));
                return Some(now + CHECK);
            }
            saying.stop();
            self.lines.cut_off(line);
        }
        self.saying = None;
        let Some(line) = self.lines.next(now, held) else {
            return self.lines.again(now);
        };
        self.saying = start(&line).map(|saying| (line, saying));
        Some(now + CHECK)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    /// A voice that needs until `over` is set, and says when it is stopped.
    #[derive(Clone, Default)]
    struct Fake {
        over: Rc<Cell<bool>>,
        stopped: Rc<Cell<bool>>,
    }

    impl Saying for Fake {
        fn over(&mut self) -> bool {
            self.over.get()
        }
        fn stop(&mut self) {
            self.stopped.set(true);
        }
    }

    #[derive(Default)]
    struct Room {
        voice: Voice<Fake>,
        heard: RefCell<Vec<String>>,
        last: Fake,
    }

    impl Room {
        fn look(&mut self, now: u64, held: bool) -> Option<u64> {
            let next = Fake::default();
            let mut started = false;
            let again = self.voice.look(now, held, |line| {
                self.heard.borrow_mut().push(line.to_owned());
                started = true;
                Some(next.clone())
            });
            if started {
                self.last = next;
            }
            again
        }

        fn heard(&self) -> Vec<String> {
            self.heard.borrow().clone()
        }
    }

    #[test]
    fn nothing_is_said_into_a_dictation() {
        let mut room = Room::default();
        room.voice.add("Codex is ready".into());
        room.look(0, true);
        room.look(60_000, true);
        assert!(room.heard().is_empty());
        // And not at once when it ends: the person may go on.
        let again = room.look(61_000, false).expect("it still has to be said");
        assert!(room.heard().is_empty());
        room.look(again, false);
        assert_eq!(room.heard(), ["Codex is ready"]);
    }

    #[test]
    fn a_recording_cuts_a_line_off_and_it_comes_again() {
        let mut room = Room::default();
        room.voice.add("Codex is ready".into());
        room.look(0, false);
        assert_eq!(room.heard(), ["Codex is ready"]);
        room.look(300, true);
        assert!(room.last.stopped.get());
        let again = room.look(5_000, false).unwrap();
        room.look(again, false);
        assert_eq!(room.heard(), ["Codex is ready", "Codex is ready"]);
    }

    #[test]
    fn one_line_after_the_other() {
        let mut room = Room::default();
        room.voice.add("one".into());
        room.voice.add("two".into());
        assert_eq!(room.look(0, false), Some(CHECK));
        assert_eq!(room.look(CHECK, false), Some(2 * CHECK));
        assert_eq!(room.heard(), ["one"]);
        room.last.over.set(true);
        room.look(2 * CHECK, false);
        assert_eq!(room.heard(), ["one", "two"]);
        room.last.over.set(true);
        assert_eq!(room.look(3 * CHECK, false), None);
        // What was said is not repeated by a later recording.
        room.look(4 * CHECK, true);
        room.look(60_000, false);
        room.look(120_000, false);
        assert_eq!(room.heard(), ["one", "two"]);
    }

    #[test]
    fn another_account_hears_nothing_of_the_last_one() {
        let mut room = Room::default();
        room.voice.add("one".into());
        room.voice.add("two".into());
        room.look(0, false);
        room.voice.clear();
        assert!(room.last.stopped.get());
        assert_eq!(room.look(60_000, false), None);
        assert_eq!(room.heard(), ["one"]);
    }
}
