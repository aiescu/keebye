//! What a program prints on its way to the page: whole characters, pieces of a
//! bearable size, a bounded copy for a window that opens later, and a pace the
//! window can keep up with.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// How long output is collected before it goes out as one piece.
const PIECE_AFTER: Duration = Duration::from_millis(16);
/// A piece this big goes out at once.
pub(super) const PIECE_BYTES: usize = 64 * 1024;
/// Most bytes of output kept for a window that opens later.
pub(super) const KEPT_BYTES: usize = 256 * 1024;
/// What is left when the kept text is cut, so that it is not cut every time.
const KEPT_AFTER_CUT: usize = KEPT_BYTES / 5 * 4;

/// Turns bytes into text. A character that is split between two reads waits for
/// its other half. Bytes that are no text become U+FFFD.
#[derive(Default)]
pub(super) struct Decoder {
    split: Vec<u8>,
}

impl Decoder {
    pub fn decode(&mut self, bytes: &[u8]) -> String {
        let mut bytes_left = std::mem::take(&mut self.split);
        bytes_left.extend_from_slice(bytes);
        let mut rest: &[u8] = &bytes_left;
        let mut text = String::with_capacity(rest.len());
        while let Err(error) = std::str::from_utf8(rest) {
            let (valid, after) = rest.split_at(error.valid_up_to());
            text.push_str(std::str::from_utf8(valid).unwrap_or_default());
            let Some(invalid) = error.error_len() else {
                self.split = after.to_vec();
                return text;
            };
            text.push(char::REPLACEMENT_CHARACTER);
            rest = &after[invalid..];
        }
        text.push_str(std::str::from_utf8(rest).unwrap_or_default());
        text
    }

    /// Nothing more will come: what still waits is no character.
    pub fn finish(&mut self) -> String {
        String::from_utf8_lossy(&std::mem::take(&mut self.split)).into_owned()
    }
}

/// Collects output into pieces.
#[derive(Default)]
pub(super) struct Piece {
    bytes: Vec<u8>,
    since: Option<Instant>,
}

impl Piece {
    /// Returns whether the piece is big enough to go out now.
    pub fn add(&mut self, bytes: &[u8], now: Instant) -> bool {
        self.since.get_or_insert(now);
        self.bytes.extend_from_slice(bytes);
        self.bytes.len() >= PIECE_BYTES
    }

    /// When the piece has to go out. `None` while it is empty.
    pub fn due(&self) -> Option<Instant> {
        self.since.map(|since| since + PIECE_AFTER)
    }

    pub fn take(&mut self) -> Vec<u8> {
        self.since = None;
        std::mem::take(&mut self.bytes)
    }
}

/// The latest output, and the number of the last event that is part of it.
#[derive(Default)]
pub(super) struct Kept {
    text: String,
    seq: u64,
    /// Terminal modes that were switched in the text that is cut off, such as
    /// the second screen of an editor or marked pastes.
    modes: BTreeMap<u16, bool>,
}

impl Kept {
    pub fn starting_after(seq: u64) -> Self {
        Self {
            seq,
            ..Self::default()
        }
    }

    /// Adds the next event's text and returns its number.
    pub fn push(&mut self, text: &str) -> u64 {
        self.seq += 1;
        self.text.push_str(text);
        if self.text.len() > KEPT_BYTES {
            let cut = cut_at(&self.text, self.text.len() - KEPT_AFTER_CUT);
            remember_modes(&self.text[..cut], &mut self.modes);
            self.text.drain(..cut);
        }
        self.seq
    }

    pub fn seq(&self) -> u64 {
        self.seq
    }

    /// Everything a new window has to draw.
    pub fn replay(&self) -> String {
        let mut replay: String = self
            .modes
            .iter()
            .map(|(mode, on)| format!("\x1b[?{mode}{}", if *on { 'h' } else { 'l' }))
            .collect();
        replay.push_str(&self.text);
        replay
    }
}

/// A place at or after `from` where the text can be cut: after a line, else in
/// front of an escape sequence, else between two characters.
fn cut_at(text: &str, from: usize) -> usize {
    const LOOK_AHEAD: usize = 4096;
    let from = text.ceil_char_boundary(from);
    let end = text.floor_char_boundary(from + LOOK_AHEAD);
    let ahead = &text[from..end];
    let found = ahead.find('\n').map(|at| at + 1);
    from + found.or_else(|| ahead.find('\x1b')).unwrap_or(0)
}

/// Reads `ESC[?1049h` and its like.
fn remember_modes(text: &str, modes: &mut BTreeMap<u16, bool>) {
    /// Holds the picture back while a program draws. Its end may be cut off.
    const DRAWING: u16 = 2026;
    for sequence in text.split("\x1b[?").skip(1) {
        let Some(end) = sequence.find(|c: char| !c.is_ascii_digit() && c != ';') else {
            continue;
        };
        let on = match sequence.as_bytes()[end] {
            b'h' => true,
            b'l' => false,
            _ => continue,
        };
        let numbers = sequence[..end].split(';').filter_map(|n| n.parse().ok());
        modes.extend(numbers.filter(|n| *n != DRAWING).map(|n| (n, on)));
    }
}

/// Windows asks once, at the start, where the cursor is, and prints nothing
/// until it is told. Elsewhere the question comes from a program, and the page
/// answers it.
pub(super) struct CursorQuestion {
    open: bool,
    held: String,
}

impl CursorQuestion {
    const ASKED: &'static str = "\x1b[6n";
    pub const ANSWER: &'static [u8] = b"\x1b[1;1R";

    pub fn new(expected: bool) -> Self {
        Self {
            open: expected,
            held: String::new(),
        }
    }

    /// Takes the question out of the text, also when it arrives in two halves.
    /// The second value says whether it has to be answered now.
    pub fn filter(&mut self, text: String) -> (String, bool) {
        if !self.open {
            return (text, false);
        }
        let mut text = std::mem::take(&mut self.held) + &text;
        if let Some(at) = text.find(Self::ASKED) {
            text.replace_range(at..at + Self::ASKED.len(), "");
            self.open = false;
            return (text, true);
        }
        let half = (1..Self::ASKED.len())
            .rev()
            .find(|n| text.ends_with(&Self::ASKED[..*n]));
        if let Some(half) = half {
            self.held = text.split_off(text.len() - half);
        }
        (text, false)
    }

    /// Text that looked like the start of the question.
    pub fn finish(&mut self) -> String {
        std::mem::take(&mut self.held)
    }
}

/// How many terminals print without a pause right now.
static FLOODS: AtomicUsize = AtomicUsize::new(0);

/// Slows a program that prints without a pause, so that all terminals together
/// stay at about 4 MB a second. Waiting here fills the bounded queue behind it
/// and then the system's own buffer, and that is what stops the program.
#[derive(Default)]
pub(super) struct Pace {
    flooding: bool,
}

impl Pace {
    /// How long to wait after a piece of this size.
    pub fn after(&mut self, bytes: usize) -> Duration {
        let flooding = bytes >= PIECE_BYTES;
        if flooding != self.flooding {
            self.flooding = flooding;
            if flooding {
                FLOODS.fetch_add(1, Ordering::Relaxed);
            } else {
                FLOODS.fetch_sub(1, Ordering::Relaxed);
            }
        }
        if !flooding {
            return Duration::ZERO;
        }
        PIECE_AFTER
            * FLOODS
                .load(Ordering::Relaxed)
                .clamp(1, super::MAX_TERMINALS) as u32
    }
}

impl Drop for Pace {
    fn drop(&mut self) {
        self.after(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_character_split_between_two_reads_arrives_whole() {
        let text = "héllo €𝄞 ┌─┐ 日本";
        let bytes = text.as_bytes();
        for size in 1..=7 {
            let mut decoder = Decoder::default();
            let mut read: String = bytes.chunks(size).map(|c| decoder.decode(c)).collect();
            read += &decoder.finish();
            assert_eq!(read, text, "{size} bytes at a time");
        }
    }

    #[test]
    fn bytes_that_are_no_text_are_marked_and_the_rest_survives() {
        let mut decoder = Decoder::default();
        assert_eq!(decoder.decode(b"a\xffb\xc3"), "a\u{fffd}b");
        assert_eq!(decoder.decode(b"("), "\u{fffd}(");
        assert_eq!(decoder.decode(b"\xe2\x82"), "");
        assert_eq!(decoder.finish(), "\u{fffd}");
        assert_eq!(decoder.finish(), "");
    }

    #[test]
    fn a_piece_goes_out_when_it_is_old_or_big() {
        let start = Instant::now();
        let mut piece = Piece::default();
        assert_eq!(piece.due(), None);
        assert!(!piece.add(b"a", start));
        assert!(!piece.add(b"b", start + PIECE_AFTER / 2));
        assert_eq!(piece.due(), Some(start + PIECE_AFTER));
        assert_eq!(piece.take(), b"ab");
        assert_eq!(piece.due(), None);
        assert!(piece.add(&vec![b'x'; PIECE_BYTES], start));
    }

    #[test]
    fn the_kept_text_is_bounded_and_cut_after_a_line() {
        let mut kept = Kept::starting_after(7);
        let line = "0123456789 ┌─┐\r\n";
        for _ in 0..2 * KEPT_BYTES / line.len() {
            kept.push(line);
            assert!(kept.replay().len() <= KEPT_BYTES);
        }
        assert!(kept.replay().len() > KEPT_BYTES / 2);
        assert!(kept.replay().starts_with(line));
        assert_eq!(kept.seq(), 7 + (2 * KEPT_BYTES / line.len()) as u64);
    }

    #[test]
    fn a_cut_never_lands_inside_a_character_or_a_sequence() {
        let boxes = "─".repeat(KEPT_BYTES);
        let mut kept = Kept::default();
        kept.push(&boxes);
        assert!(kept.replay().chars().all(|c| c == '─'));
        // A program that draws without line breaks.
        let mut kept = Kept::default();
        for n in 0..KEPT_BYTES / 8 {
            kept.push(&format!("\x1b[{};1Hword", n % 40));
        }
        assert!(kept.replay().starts_with("\x1b["));
    }

    #[test]
    fn a_window_that_opens_late_learns_the_modes_that_were_cut_off() {
        let mut kept = Kept::default();
        kept.push("\x1b[?1049h\x1b[?25l\x1b[?2004;1h\x1b[?2026h\x1b[?1l\x1b[?25$p\x1b[?");
        assert!(!kept.replay().starts_with("\x1b[?1h"));
        for _ in 0..KEPT_BYTES / 4 {
            kept.push("row\r\n");
        }
        let replay = kept.replay();
        assert!(replay.starts_with("\x1b[?1l\x1b[?25l\x1b[?1049h\x1b[?2004hrow"));
    }

    #[test]
    fn the_cursor_question_is_answered_once_also_in_two_halves() {
        for split in 0..=CursorQuestion::ASKED.len() {
            let mut question = CursorQuestion::new(true);
            let (first, second) = CursorQuestion::ASKED.split_at(split);
            let (shown, now) = question.filter(format!("a{first}"));
            let (rest, later) = question.filter(format!("{second}b"));
            assert_eq!(shown + &rest, "ab", "split at {split}");
            assert!(now != later, "split at {split}");
            // Later questions belong to the program in the terminal.
            let asked = CursorQuestion::ASKED.to_owned();
            assert_eq!(question.filter(asked.clone()), (asked, false));
        }
    }

    #[test]
    fn text_that_only_looks_like_the_question_is_kept() {
        let mut question = CursorQuestion::new(true);
        assert_eq!(question.filter("a\x1b[".into()), ("a".into(), false));
        assert_eq!(
            question.filter("1mb\x1b".into()),
            ("\x1b[1mb".into(), false)
        );
        assert_eq!(question.finish(), "\x1b");
        let mut nobody_asks = CursorQuestion::new(false);
        assert_eq!(
            nobody_asks.filter("\x1b[6n".into()),
            ("\x1b[6n".into(), false)
        );
    }

    #[test]
    fn only_a_flood_is_slowed() {
        let mut pace = Pace::default();
        assert_eq!(pace.after(100), Duration::ZERO);
        assert!(pace.after(PIECE_BYTES) >= PIECE_AFTER);
        assert_eq!(pace.after(100), Duration::ZERO);
    }
}
