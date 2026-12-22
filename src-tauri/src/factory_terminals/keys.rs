//! What goes into a terminal: whether the person is in the middle of typing,
//! and texts that Keebye pastes for them.

use std::time::Instant;

const PASTE: &str = "\x1b[200~";
const PASTE_END: &str = "\x1b[201~";
/// Presses that send the line or throw it away.
const DONE: [char; 4] = ['\r', '\n', '\x03', '\x15'];
const ESCAPE: char = '\x1b';
const BACKSPACE: [char; 2] = ['\x7f', '\x08'];

/// Follows the keys of one terminal. Keebye never sends anything while the
/// person has typed something and not sent it yet.
#[derive(Debug, Default)]
pub(super) struct Typing {
    /// Characters in the line, as far as the keys tell.
    typed: usize,
    /// The first one is a number.
    number: bool,
    pasting: bool,
    /// The last key since Escape. An agent may keep the draft then, or put the
    /// last prompt back, so the keys do not tell any more what is in the line.
    unsure: Option<Instant>,
    /// Something was typed or sent since the last [`Typing::take_news`].
    news: bool,
}

impl Typing {
    /// A number alone is no draft: it answers a question without Return.
    pub fn drafting(&self) -> bool {
        self.unsure.is_some() || self.typed > usize::from(self.number)
    }

    pub fn unsure(&self) -> Option<Instant> {
        self.unsure
    }

    /// Escape changed nothing in the line.
    pub fn kept(&mut self) {
        self.unsure = None;
    }

    /// The line is empty.
    pub fn emptied(&mut self) {
        self.unsure = None;
        self.typed = 0;
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// A prompt went in without the keyboard.
    pub fn sent(&mut self) {
        self.news = true;
    }

    /// Whether there is a draft, or was one since the last call. A line that is
    /// typed and sent between two looks would go unnoticed otherwise.
    pub fn take_news(&mut self) -> bool {
        std::mem::take(&mut self.news) || self.drafting()
    }

    /// `input` is what the page sent for one or more keys. A key that is a
    /// sequence, like an arrow, always comes whole.
    pub fn keys(&mut self, input: &str) {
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
                if length == 1 {
                    self.unsure = Some(Instant::now());
                }
                rest = &rest[length..];
            } else {
                self.key(key);
                rest = &rest[key.len_utf8()..];
            }
        }
        self.unsure = self.unsure.map(|_| Instant::now());
    }

    fn key(&mut self, key: char) {
        if self.pasting {
            // A line break in a pasted text does not send it.
            self.number = false;
            self.typed += 1;
            self.news = true;
        } else if DONE.contains(&key) {
            self.emptied();
        } else if BACKSPACE.contains(&key) {
            self.typed = self.typed.saturating_sub(1);
        } else if !key.is_control() {
            if self.typed == 0 {
                self.number = key.is_ascii_digit();
            }
            self.typed += 1;
            self.news |= self.drafting();
        }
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
        Some(b'O') => bytes.len().min(3),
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

    #[test]
    fn a_line_sent_between_two_looks_is_noticed_once() {
        let mut typing = Typing::default();
        assert!(!typing.take_news());
        typing.keys("go on\r");
        assert!(!typing.drafting());
        assert!(typing.take_news());
        assert!(!typing.take_news());
        // An answer to a question and an arrow are no prompt.
        typing.keys("1\x1b[A\r");
        assert!(!typing.take_news());
        typing.sent();
        assert!(typing.take_news() && !typing.take_news());
    }

    #[test]
    fn keys_that_type_nothing_are_no_draft() {
        for key in [
            "\x1b[A",
            "\x1bOP",
            "\x1b[1;5C",
            "\x1b[I",
            "\x1b[12;40R",
            "\x1b[<0;12;7M",
            "\x1b]11;rgb:0000/0000/0000\x07",
            "\x1b]11;rgb:0000/0000/0000\x1b\\",
            "\x1bP>|xterm\x1b\\",
            "\x1bb",
            "\t",
            "\x0c",
        ] {
            assert!(!drafting(&[key]), "{key:?}");
            assert!(drafting(&["a", key]), "{key:?}");
        }
        // Option and Return starts a new line in the same draft.
        assert!(drafting(&["a", "\x1b\r"]));
        assert!(drafting(&["\x1b[Aabc"]));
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
