//! What goes into a terminal: whether the person is in the middle of typing,
//! and texts that Keebye pastes for them.

use std::time::Instant;

const PASTE: &str = "\x1b[200~";
const PASTE_END: &str = "\x1b[201~";
const ESCAPE: char = '\x1b';
const BACKSPACE: [char; 2] = ['\x7f', '\x08'];

/// Follows the keys of one terminal. Keebye never sends anything while the
/// person has typed something and not sent it yet. What the screen of an agent
/// shows a moment later has the last word.
#[derive(Debug, Default)]
pub(super) struct Typing {
    /// Characters in the line, as far as the keys tell.
    typed: usize,
    /// The first one is a number.
    number: bool,
    pasting: bool,
    /// It holds more than letters typed one after the other, so counting does
    /// not tell what is left after something is deleted.
    mixed: bool,
    /// Return may not send this line: it can pick a file after `@`, and after a
    /// backslash it starts a new line.
    picks: bool,
    /// Only the screen shows what a key has done. After Escape an agent may
    /// keep the draft, or put the last prompt back.
    unsure: bool,
    /// The last key that can have written something, until the line was free
    /// for a while. Without one, a text in the line is not the person's.
    last_key: Option<Instant>,
    /// Return was pressed after that key, so an empty line was sent.
    returned: bool,
    /// Something was sent since the last [`Typing::take_sent`].
    sent: bool,
}

impl Typing {
    /// A number alone is no draft: it answers a question without Return.
    pub fn drafting(&self) -> bool {
        self.unsure || self.typed > usize::from(self.number)
    }

    pub fn unsure(&self) -> bool {
        self.unsure
    }

    pub fn last_key(&self) -> Option<Instant> {
        self.last_key
    }

    /// The keys tell enough.
    pub fn kept(&mut self) {
        self.unsure = false;
    }

    /// The screen shows a text in the line.
    pub fn shown(&mut self) {
        self.typed = self.typed.max(1);
        self.number = false;
        self.mixed = true;
        self.unsure = false;
        self.returned = false;
    }

    /// The screen shows an empty line.
    pub fn emptied(&mut self) {
        self.sent |= self.returned;
        self.gone();
    }

    /// A key emptied the line.
    fn gone(&mut self) {
        *self = Self {
            sent: self.sent,
            last_key: self.last_key,
            ..Self::default()
        };
    }

    /// It has been empty since long after the last key.
    pub fn forget_keys(&mut self) {
        self.last_key = None;
    }

    /// A key went to a menu, as far as the screen tells.
    pub fn pressed(&mut self) {
        self.last_key = Some(Instant::now());
    }

    fn returned(&mut self) {
        self.sent |= self.drafting();
        self.gone();
    }

    fn look(&mut self) {
        self.unsure = true;
    }

    /// The line is most likely gone, but the screen has the last word.
    fn maybe_emptied(&mut self) {
        self.gone();
        self.look();
    }

    fn maybe_returned(&mut self) {
        let returned = self.drafting();
        self.maybe_emptied();
        self.returned = returned;
    }

    /// Several characters went at once.
    fn deleted(&mut self) {
        if self.drafting() {
            self.look();
        }
    }

    /// An earlier prompt, or something else, may stand in the line now.
    fn recalled(&mut self) {
        self.typed = self.typed.max(1);
        self.number = false;
        self.mixed = true;
        self.look();
    }

    fn new_line(&mut self) {
        self.typed += 1;
        self.mixed = true;
        self.look();
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// A prompt went in without the keyboard.
    pub fn sent(&mut self) {
        self.sent = true;
    }

    /// Whether something was sent since the last call.
    pub fn take_sent(&mut self) -> bool {
        std::mem::take(&mut self.sent)
    }

    /// `input` is what the page sent for one or more keys. A key that is a
    /// sequence, like an arrow, always comes whole.
    pub fn keys(&mut self, input: &str) {
        let mut writes = false;
        let mut rest = input;
        while let Some(key) = rest.chars().next() {
            if let Some(after) = rest.strip_prefix(PASTE) {
                self.pasting = true;
                rest = after;
            } else if let Some(after) = rest.strip_prefix(PASTE_END) {
                self.pasting = false;
                rest = after;
            } else if key == ESCAPE {
                let length = sequence(rest);
                writes |= self.sequence(&rest[1..length]);
                rest = &rest[length..];
            } else {
                self.key(key);
                writes = true;
                rest = &rest[key.len_utf8()..];
            }
        }
        if writes || self.unsure {
            self.pressed();
        }
    }

    fn key(&mut self, key: char) {
        if self.pasting {
            // A line break in a pasted text does not send it.
            self.number = false;
            self.mixed = true;
            self.typed += 1;
            return;
        }
        match key {
            '\r' if self.picks => self.maybe_returned(),
            '\r' => self.returned(),
            '\x03' => self.gone(),
            // Ctrl+J starts a new line in an agent and sends it in a shell.
            '\n' => self.maybe_returned(),
            // Ctrl+U deletes up to the cursor, or one line of several.
            '\x15' if self.mixed => self.maybe_emptied(),
            '\x15' => self.gone(),
            _ if BACKSPACE.contains(&key) => {
                self.typed = self.typed.saturating_sub(1);
                if self.mixed {
                    self.look();
                }
            }
            // Ctrl with A, B, E or F moves the cursor.
            '\x01' | '\x02' | '\x05' | '\x06' => self.mixed |= self.typed > 0,
            // Ctrl with L, O or T changes only what is shown.
            '\x0c' | '\x0f' | '\x14' => {}
            // Ctrl with K or W.
            '\x0b' | '\x17' => self.deleted(),
            // Ctrl with N, P, R or Y brings a text back.
            '\x0e' | '\x10' | '\x12' | '\x19' => self.recalled(),
            // Tab can take over a suggestion, Ctrl+V a picture.
            _ if key.is_control() => self.look(),
            _ => {
                if self.typed == 0 {
                    self.number = key.is_ascii_digit();
                }
                self.typed += 1;
                self.mixed |= !key.is_ascii();
                self.picks = !key.is_whitespace() && (self.picks || matches!(key, '@' | '\\'));
            }
        }
    }

    /// What follows Escape in one key. Returns whether it can change the line.
    fn sequence(&mut self, rest: &str) -> bool {
        let last = rest.chars().next_back();
        match rest.chars().next() {
            None => self.look(),
            Some('[' | 'O') => match last {
                Some('A' | 'B') => self.recalled(),
                Some('C' | 'D' | 'F' | 'H') => self.mixed |= self.typed > 0,
                Some('~') if rest.starts_with("[3") => self.deleted(),
                _ => return false,
            },
            // Answers to a program's questions.
            Some(']' | 'P') => return false,
            // Option with an arrow moves by words.
            Some('b' | 'f') => self.mixed |= self.typed > 0,
            Some('d') => self.deleted(),
            Some(key) if BACKSPACE.contains(&key) => self.deleted(),
            Some('\r' | '\n') => self.new_line(),
            Some(_) => self.look(),
        }
        true
    }
}

/// How many bytes belong to the sequence at the start of `text`. The Escape key
/// alone is one byte.
fn sequence(text: &str) -> usize {
    let bytes = text.as_bytes();
    let ends_at = |from: usize, last: fn(&u8) -> bool| {
        let found = bytes[from..].iter().position(last);
        found.map_or(bytes.len(), |at| from + at + 1)
    };
    match bytes.get(1) {
        None => 1,
        // Arrows, function keys, and answers to a program's questions.
        Some(b'[') => ends_at(2, |b| (0x40..=0x7e).contains(b)),
        Some(b']' | b'P') => ends_at(2, |b| matches!(b, 0x07 | b'\\')),
        // Another letter after it was typed: Option with O came first.
        Some(b'O') => 2 + usize::from(bytes.get(2).is_some_and(u8::is_ascii)),
        // Option with a letter, or Option with Return for a new line.
        Some(_) => 1 + text[1..].chars().next().map_or(0, char::len_utf8),
    }
}

/// A text as it may go into a terminal: no control characters, so it cannot
/// press keys or end its own paste. Line breaks and tabs stay.
fn clean(text: &str) -> String {
    text.replace(PASTE_END, "")
        .replace(PASTE, "")
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .chars()
        .filter(|c| matches!(c, '\n' | '\t') || !c.is_control())
        .collect()
}

/// A cleaned prompt, without empty lines around it.
pub(super) fn prompt(text: &str) -> String {
    clean(text).trim().to_owned()
}

/// The bytes that put a text into the program's input line. A program that does
/// not mark pastes would run every line of it, so there a line break becomes a
/// space. Spaces around the text stay: dictated words need them.
pub(super) fn paste(text: &str, marked: bool) -> Vec<u8> {
    let text = clean(text);
    if marked {
        // Return is what terminals send for a line break in a paste.
        return format!("{PASTE}{}{PASTE_END}", text.replace('\n', "\r")).into_bytes();
    }
    let mut line = String::with_capacity(text.len());
    for (at, part) in text.replace('\t', " ").split('\n').enumerate() {
        if at == 0 {
            line.push_str(part);
            continue;
        }
        line.truncate(line.trim_end().len());
        line.push(' ');
        line.push_str(part.trim_start());
    }
    line.into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drafting(keys: &[&str]) -> bool {
        let mut typing = Typing::default();
        for key in keys {
            typing.keys(key);
        }
        typing.drafting()
    }

    #[test]
    fn a_line_is_a_draft_until_it_is_sent_or_thrown_away() {
        assert!(!drafting(&[]));
        assert!(drafting(&["h"]));
        assert!(drafting(&["é", " "]));
        for done in ["\r", "\x03", "\x15"] {
            assert!(!drafting(&["h", "i", done]), "{done:?}");
            assert!(drafting(&["h", done, "x"]), "{done:?}");
        }
        assert!(!drafting(&["ls\r"]));
        assert!(drafting(&["ls\rcd"]));
        // The answer to a question, and a line that starts with a number.
        assert!(!drafting(&["2"]));
        assert!(drafting(&["2", "0"]));
        assert!(drafting(&["\x1b[200~2\x1b[201~"]));
        // Typed and deleted again.
        assert!(!drafting(&["h", "i", "\x7f", "\x7f", "\x7f"]));
        assert!(drafting(&["h", "i", "\x7f"]));
    }

    #[test]
    fn escape_may_leave_something_in_the_line() {
        // An agent keeps the draft, or puts the last prompt back.
        assert!(drafting(&["h", "i", "\x1b"]));
        assert!(drafting(&["\x1b"]));
        for done in ["\r", "\x03", "\x15"] {
            assert!(!drafting(&["h", "i", "\x1b", done]), "{done:?}");
        }
    }

    /// The keys in the line, and whether it still counts as a draft once the
    /// screen has shown an empty one.
    fn unsure(keys: &[&str]) -> bool {
        let mut typing = Typing::default();
        for key in keys {
            typing.keys(key);
        }
        let unsure = typing.unsure();
        assert!(!unsure || typing.drafting(), "{keys:?}");
        typing.emptied();
        assert!(!typing.drafting(), "{keys:?}");
        unsure
    }

    #[test]
    fn the_screen_tells_what_a_key_left_in_the_line() {
        // An earlier prompt comes back into an empty line.
        for key in ["\x1b[A", "\x1bOA", "\x1b[B", "\x10", "\x0e", "\x12", "\x19"] {
            assert!(unsure(&[key]), "{key:?}");
        }
        // A suggestion or a picture.
        assert!(unsure(&["\t"]) && unsure(&["\x16"]));
        // Return that sends nothing.
        for keys in [
            &["a", "\n"][..],
            &["a", "\x1b\r"],
            &["a", "\\", "\r"],
            &["see @src/ma", "\r"],
        ] {
            assert!(unsure(keys), "{keys:?}");
        }
        assert!(!unsure(&["see @src/main.rs please", "\r"]));
        // More than one character goes at once.
        for key in ["\x17", "\x0b", "\x1b\x7f", "\x1bd", "\x1b[3~", "\x1b[3;5~"] {
            assert!(unsure(&["hello", key]), "{key:?}");
            assert!(!unsure(&[key]), "{key:?}");
        }
        assert!(unsure(&["\x1b[200~one\rtwo\x1b[201~", "\x7f"]));
        assert!(unsure(&["\x1b[200~one\rtwo\x1b[201~", "\x15"]));
        assert!(unsure(&["👍🏽", "\x7f"]));
        // Backspace in the middle of the line, or at its start.
        for key in ["\x1b[D", "\x1bOH", "\x01", "\x1bb"] {
            assert!(!unsure(&["hello", key]), "{key:?}");
            assert!(unsure(&["hello", key, "\x7f"]), "{key:?}");
            assert!(unsure(&["hello", key, "\x15"]), "{key:?}");
        }
    }

    #[test]
    fn a_line_that_was_sent_is_told_from_one_that_was_deleted() {
        let sent = |keys: &[&str]| {
            let mut typing = Typing::default();
            for key in keys {
                typing.keys(key);
            }
            // The screen shows an empty line.
            typing.emptied();
            let sent = typing.take_sent();
            assert!(!typing.take_sent(), "{keys:?}");
            sent
        };
        for keys in [
            &["go on\r"][..],
            &["go", " on", "\r"],
            &["\x1b[200~one\rtwo\x1b[201~", "\r"],
            &["\x1b[A", "\r"],
            &["see @src/main.rs", "\r"],
            &["go on", "\n"],
        ] {
            assert!(sent(keys), "{keys:?}");
        }
        for keys in [
            &["go on"][..],
            &["go", "\x7f", "\x7f"],
            &["go on", "\x15"],
            &["go on", "\x17"],
            &["go on", "\x03"],
            &["go on", "\x1b"],
            // An answer to a question, and nothing at all.
            &["1", "\r"],
            &["\r"],
            &["\n"],
        ] {
            assert!(!sent(keys), "{keys:?}");
        }
        let mut typing = Typing::default();
        typing.sent();
        assert!(typing.take_sent() && !typing.take_sent());
    }

    #[test]
    fn a_text_on_the_screen_is_the_persons_only_after_a_key() {
        let mut typing = Typing::default();
        for report in [
            "\x1b[I",
            "\x1b[12;40R",
            "\x1b[<0;12;7M",
            "\x1b]11;rgb:0/0/0\x07",
        ] {
            typing.keys(report);
            assert!(typing.last_key().is_none(), "{report:?}");
        }
        // Return went to a menu, and the text behind it is still there.
        typing.keys("fix\r");
        assert!(!typing.drafting() && typing.last_key().is_some());
        typing.shown();
        assert!(typing.drafting() && !typing.unsure());
        // What is left after a deletion only the screen can tell.
        typing.keys("\x7f");
        assert!(typing.unsure());
        typing.emptied();
        assert!(!typing.drafting() && typing.last_key().is_some());
        typing.forget_keys();
        assert!(typing.last_key().is_none());
        // A number is a draft as well once it stands in the line.
        typing.keys("3");
        assert!(!typing.drafting());
        typing.shown();
        assert!(typing.drafting());
    }

    #[test]
    fn keys_that_type_nothing_are_no_draft() {
        for key in [
            "\x1bOP",
            "\x1b[1;5C",
            "\x1b[I",
            "\x1b[12;40R",
            "\x1b[<0;12;7M",
            "\x1b]11;rgb:0000/0000/0000\x07",
            "\x1b]11;rgb:0000/0000/0000\x1b\\",
            "\x1bP>|xterm\x1b\\",
            "\x1bb",
            "\x1b[5~",
            "\x1b[Z",
            "\x0c",
        ] {
            assert!(!drafting(&[key]), "{key:?}");
            assert!(drafting(&["a", key]), "{key:?}");
        }
        // Option and Return starts a new line in the same draft.
        assert!(drafting(&["a", "\x1b\r"]));
        assert!(drafting(&["\x1b[Dabc"]));
    }

    #[test]
    fn no_input_ends_in_the_middle_of_a_character() {
        // In vim: leave the text, open a line above and type.
        assert!(drafting(&["\x1bOé"]));
        assert!(drafting(&["abc\x1bO😀"]));
        for text in [
            "\x1bOùé\x1b[é\x1b]ù\x07\x1bPé\x1b\\\x1bé",
            "é\x1b[200~日\x1bO本\x1b[201~\x1b\x1bO😀",
            "\x1b[3é~\x1b[1;é5C\x1b\u{301}O\u{301}",
        ] {
            let starts = || text.char_indices().map(|(at, _)| at);
            for from in starts() {
                for to in starts().filter(|to| *to > from).chain([text.len()]) {
                    drafting(&[&text[from..to]]);
                }
            }
        }
    }

    #[test]
    fn a_pasted_text_is_a_draft_with_all_its_lines() {
        assert!(drafting(&["\x1b[200~one\rtwo\r\x1b[201~"]));
        assert!(drafting(&["\x1b[200~one\r", "two\r", "\x1b[201~"]));
        assert!(!drafting(&["\x1b[200~one\r\x1b[201~", "\r"]));
    }

    #[test]
    fn a_text_cannot_leave_its_paste_or_press_keys() {
        let text = "one\x1b[201~\x03 two\x1b[20\x1b[201~1~\r\nthree\u{9b}A\t!\0\n\n";
        let cleaned = prompt(text);
        assert!(!cleaned.contains(|c: char| c.is_control() && c != '\n' && c != '\t'));
        assert_eq!(cleaned, "one two[201~\nthreeA\t!");
        let sent = String::from_utf8(paste(text, true)).unwrap();
        assert_eq!(sent.matches(PASTE_END).count(), 1);
        assert!(sent.starts_with(PASTE) && sent.ends_with(PASTE_END));
        assert_eq!(prompt(" \n\t\x1b"), "");
    }

    #[test]
    fn without_marked_pastes_a_text_is_one_line() {
        assert_eq!(
            paste("one\n\n  two \r\nthree\t4", false),
            b"one two three 4"
        );
        assert_eq!(paste("one\ntwo", true), b"\x1b[200~one\rtwo\x1b[201~");
    }

    #[test]
    fn dictated_words_keep_the_spaces_around_them() {
        assert_eq!(paste(" and then ", false), b" and then ");
        assert_eq!(paste("a line\n", false), b"a line ");
        assert_eq!(paste(" more ", true), b"\x1b[200~ more \x1b[201~");
    }
}
