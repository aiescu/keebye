//! The visible text of a terminal, kept from its output.
//!
//! Just enough of a terminal to read what an agent shows: where the text
//! stands, not how it looks. It follows xterm.js, which draws the same output
//! on the page, so both agree on what is visible.
//!
//! Left out on purpose:
//! - Colours, styles, cursor shape, mouse and answers to questions of the
//!   program. The page's terminal answers those.
//! - The line drawing character set: `ESC ( 0` is skipped and its letters stay
//!   letters. Agents print box characters directly.
//! - Tab stops other than every eighth column.
//! - Rows are cut, not wrapped anew, when the terminal gets narrower. Agents
//!   draw themselves again after a change of size.
//! - Characters joined into one picture, such as a family, count one by one,
//!   and vowel signs of Indic scripts count as letters.
//!
//! Every sequence that is not known is skipped as a whole. The size, the
//! number of parameters and the length of strings are capped, so no output can
//! make the screen grow.

use std::collections::VecDeque;

const MAX_COLS: u16 = 1000;
const MAX_ROWS: u16 = 500;
/// Rows that scrolled out at the top and come back when the terminal grows.
const MAX_HISTORY: usize = MAX_ROWS as usize;
const MAX_PARAMS: usize = 32;
const MAX_TITLE: usize = 80;
/// Room for the number, the semicolon and the title.
const MAX_OSC: usize = MAX_TITLE + 8;
const TAB: usize = 8;

/// One column of a row: a character with its accents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Cell {
    base: char,
    marks: [char; 2],
    /// Agents write their suggestions like this, and never what a person typed.
    faint: bool,
}

/// Fills unused marks, and the second column of a wide character. The parser
/// never prints it.
const NOTHING: char = '\0';
const BLANK: Cell = cell(' ');
const TAIL: Cell = cell(NOTHING);

const fn cell(base: char) -> Cell {
    Cell {
        base,
        marks: [NOTHING; 2],
        faint: false,
    }
}

type Row = Vec<Cell>;

/// One of the two screens: the normal one, or the one full-screen programs
/// switch to. `rows` is never empty and every row has the same length.
#[derive(Clone, Debug)]
struct Grid {
    rows: Vec<Row>,
    /// May be one past the last column: the next character wraps first.
    x: usize,
    y: usize,
    /// Where the cursor was, and whether it wrote faint text.
    saved: (usize, usize, bool),
    /// First and last row of the part that scrolls.
    top: usize,
    bottom: usize,
}

impl Grid {
    fn new(cols: usize, rows: usize) -> Self {
        Self {
            rows: vec![vec![BLANK; cols]; rows],
            x: 0,
            y: 0,
            saved: (0, 0, false),
            top: 0,
            bottom: rows - 1,
        }
    }

    fn row(&mut self) -> &mut Row {
        &mut self.rows[self.y]
    }

    fn blank_rows(&mut self, rows: std::ops::Range<usize>) {
        for row in &mut self.rows[rows] {
            row.fill(BLANK);
        }
    }

    /// Moves the rows from `first` to the end of the scrolling part up.
    fn shift_up(&mut self, first: usize, by: usize) {
        let end = self.bottom + 1;
        let by = by.min(end - first);
        self.rows[first..end].rotate_left(by);
        self.blank_rows(end - by..end);
    }

    fn shift_down(&mut self, first: usize, by: usize) {
        let end = self.bottom + 1;
        let by = by.min(end - first);
        self.rows[first..end].rotate_right(by);
        self.blank_rows(first..first + by);
    }

    fn in_scrolling_part(&self) -> bool {
        (self.top..=self.bottom).contains(&self.y)
    }
}

/// Where the parser stands. It outlives a call, since output may be cut
/// anywhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Text,
    Escape,
    /// `ESC (` and the like: one more character belongs to it.
    EscapeRest,
    Control,
    /// A control sequence no terminal knows, up to its last character.
    ControlRest,
    Title,
    /// Device control and other strings that end like a title.
    Ignored,
}

/// What a control sequence said before its last character.
#[derive(Clone, Debug, Default)]
struct Sequence {
    params: Vec<u16>,
    /// `?`, `>` and the like in front of the parameters.
    private: Option<char>,
    /// `!`, `$`, a space and the like after them.
    middle: Option<char>,
    /// Digits after a colon only refine a colour.
    detail: bool,
}

impl Sequence {
    fn is_empty(&self) -> bool {
        self.params.is_empty() && self.private.is_none() && self.middle.is_none() && !self.detail
    }

    fn digit(&mut self, digit: u16) {
        if self.detail {
            return;
        }
        if self.params.is_empty() {
            self.params.push(0);
        }
        if let Some(last) = self.params.last_mut() {
            *last = last.saturating_mul(10).saturating_add(digit);
        }
    }

    fn next_param(&mut self) {
        if self.params.is_empty() {
            self.params.push(0);
        }
        self.detail = self.params.len() == MAX_PARAMS;
        if !self.detail {
            self.params.push(0);
        }
    }

    fn param(&self, index: usize) -> usize {
        self.params.get(index).copied().unwrap_or(0).into()
    }

    /// A count or a position: nothing and zero both mean one.
    fn count(&self, index: usize) -> usize {
        self.param(index).max(1)
    }
}

/// The visible text of a terminal. Colours are ignored.
#[derive(Clone, Debug)]
pub struct Screen {
    cols: usize,
    grid: Grid,
    /// The normal screen while a program shows the other one.
    normal: Option<Grid>,
    history: VecDeque<Row>,
    state: State,
    sequence: Sequence,
    osc: String,
    title: String,
    /// The last printed character, for the sequence that repeats it.
    last: Option<char>,
    bracketed_paste: bool,
    autowrap: bool,
    insert: bool,
    /// Rows are counted from the top of the scrolling part.
    origin: bool,
    faint: bool,
    /// The program has written faint text, so it uses that.
    knows_faint: bool,
}

impl Screen {
    pub fn new(cols: u16, rows: u16) -> Self {
        let cols = usize::from(cols.clamp(2, MAX_COLS));
        let rows = usize::from(rows.clamp(1, MAX_ROWS));
        Self {
            cols,
            grid: Grid::new(cols, rows),
            normal: None,
            history: VecDeque::new(),
            state: State::Text,
            sequence: Sequence::default(),
            osc: String::new(),
            title: String::new(),
            last: None,
            bracketed_paste: false,
            autowrap: true,
            insert: false,
            origin: false,
            faint: false,
            knows_faint: false,
        }
    }

    /// Whether anything faint was written so far.
    pub fn knows_faint(&self) -> bool {
        self.knows_faint
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        let cols = cols.clamp(2, MAX_COLS).into();
        let rows = rows.clamp(1, MAX_ROWS).into();
        if (cols, rows) == (self.cols, self.grid.rows.len()) {
            return;
        }
        self.cols = cols;
        match &mut self.normal {
            Some(normal) => {
                fit(normal, &mut self.history, self.cols, rows);
                // The other screen has nothing above its first row.
                fit(&mut self.grid, &mut VecDeque::new(), self.cols, rows);
            }
            None => fit(&mut self.grid, &mut self.history, self.cols, rows),
        }
    }

    /// Takes the next piece of output. A piece may end anywhere, also inside
    /// an escape sequence.
    pub fn feed(&mut self, output: &str) {
        for c in output.chars() {
            self.take(c);
        }
    }

    /// The visible rows, trimmed on the right and joined by line breaks.
    pub fn text(&self) -> String {
        self.rows(|_| true)
    }

    /// The same rows with spaces in place of all faint text.
    pub fn bright_text(&self) -> String {
        self.rows(|cell| !cell.faint)
    }

    fn rows(&self, shown: fn(&Cell) -> bool) -> String {
        let mut text = String::new();
        for (i, row) in self.grid.rows.iter().enumerate() {
            if i > 0 {
                text.push('\n');
            }
            let start = text.len();
            let cells = row
                .iter()
                .map(|cell| if shown(cell) { *cell } else { BLANK });
            let chars = cells.flat_map(|c| [c.base, c.marks[0], c.marks[1]]);
            text.extend(chars.filter(|c| *c != NOTHING));
            let end = start + text[start..].trim_end().len();
            text.truncate(end);
        }
        text
    }

    /// The title the program gave its window, or "".
    pub fn title(&self) -> &str {
        &self.title
    }

    /// Whether the program asked for pasted text to be marked as pasted.
    pub fn bracketed_paste(&self) -> bool {
        self.bracketed_paste
    }

    fn take(&mut self, c: char) {
        match c {
            '\x1b' => {
                self.end_title();
                self.state = State::Escape;
            }
            // The one-character spelling of ESC and a letter.
            '\u{80}'..='\u{9f}' => {
                self.end_title();
                self.escape(char::from(c as u8 - 0x40));
            }
            '\x18' | '\x1a' => {
                self.last = None;
                self.state = State::Text;
            }
            _ => match self.state {
                State::Text => self.text_or_control(c),
                State::Escape => self.escape(c),
                State::EscapeRest => self.escape_rest(c),
                State::Control => self.control_sequence(c),
                State::ControlRest => self.control_rest(c),
                State::Title => self.title_part(c),
                State::Ignored => {}
            },
        }
    }

    fn text_or_control(&mut self, c: char) {
        match c {
            '\0'..='\x1f' => self.control(c),
            '\x7f' => {}
            _ => self.print(c),
        }
    }

    fn control(&mut self, c: char) {
        self.last = None;
        match c {
            '\n' | '\x0b' | '\x0c' => {
                self.line_feed();
                self.stay_inside();
            }
            '\r' => self.grid.x = 0,
            '\x08' => {
                self.stay_inside();
                self.grid.x = self.grid.x.saturating_sub(1);
            }
            '\t' => self.tab(1),
            _ => {}
        }
    }

    fn escape(&mut self, c: char) {
        if c != '[' {
            self.last = None;
        }
        self.state = State::Text;
        match c {
            '\0'..='\x1f' => {
                self.control(c);
                self.state = State::Escape;
            }
            '\x7f' => self.state = State::Escape,
            ' '..='/' => self.state = State::EscapeRest,
            '[' => {
                self.sequence = Sequence::default();
                self.state = State::Control;
            }
            ']' => {
                self.osc.clear();
                self.state = State::Title;
            }
            'P' | 'X' | '^' | '_' => self.state = State::Ignored,
            '7' => self.save_cursor(),
            '8' => self.restore_cursor(),
            'D' => self.index(),
            'E' => {
                self.grid.x = 0;
                self.index();
            }
            'M' => self.reverse_index(),
            'c' => self.reset(),
            _ => {}
        }
    }

    fn escape_rest(&mut self, c: char) {
        match c {
            '\0'..='\x1f' => self.control(c),
            ' '..='/' | '\x7f' => {}
            _ => self.state = State::Text,
        }
    }

    fn control_sequence(&mut self, c: char) {
        let sequence = &mut self.sequence;
        match c {
            '\0'..='\x1f' => self.control(c),
            '\x7f' => {}
            '0'..='9' if sequence.middle.is_none() => sequence.digit(c as u16 - '0' as u16),
            ';' if sequence.middle.is_none() => sequence.next_param(),
            ':' if sequence.middle.is_none() => sequence.detail = true,
            '<'..='?' if sequence.is_empty() => sequence.private = Some(c),
            '0'..='?' => self.state = State::ControlRest,
            // Nothing known has two of them.
            ' '..='/' if sequence.middle.is_some() => self.state = State::ControlRest,
            ' '..='/' => sequence.middle = Some(c),
            '@'..='~' => {
                self.state = State::Text;
                self.run(c);
            }
            _ => self.state = State::Text,
        }
    }

    fn control_rest(&mut self, c: char) {
        match c {
            '\0'..='\x1f' => self.control(c),
            '@'..='~' => self.state = State::Text,
            _ => {}
        }
    }

    fn title_part(&mut self, c: char) {
        if c == '\x07' {
            self.end_title();
            self.state = State::Text;
        } else if !is_hidden(c) && self.osc.chars().count() < MAX_OSC {
            self.osc.push(c);
        }
    }

    fn end_title(&mut self) {
        if self.state != State::Title {
            return;
        }
        if let Some(("0" | "2", title)) = self.osc.split_once(';') {
            self.title = title.trim().chars().take(MAX_TITLE).collect();
        }
    }

    /// Carries out a control sequence; `c` is its last character.
    fn run(&mut self, c: char) {
        let last = self.last.take();
        let (one, two) = (self.sequence.count(0), self.sequence.count(1));
        match (self.sequence.private, self.sequence.middle, c) {
            (Some('?'), None, 'h') => self.private_modes(true),
            (Some('?'), None, 'l') => self.private_modes(false),
            (None | Some('?'), None, 'J') => self.erase_display(),
            (None | Some('?'), None, 'K') => self.erase_line(),
            (None, Some('!'), 'p') => self.soft_reset(),
            (None, None, 'A') => self.up(one),
            (None, None, 'B') => self.down(one),
            (None, None, 'C' | 'a') => self.move_to_column(self.column() + one),
            (None, None, 'D') => self.move_to_column(self.column().saturating_sub(one)),
            (None, None, 'E') => {
                self.down(one);
                self.grid.x = 0;
            }
            (None, None, 'F') => {
                self.up(one);
                self.grid.x = 0;
            }
            (None, None, 'G' | '`') => self.move_to_column(one - 1),
            (None, None, 'H' | 'f') => {
                self.move_to_row(one - 1);
                self.move_to_column(two - 1);
            }
            (None, None, 'I') => self.tab(one),
            (None, None, 'Z') => self.tab_back(one),
            (None, None, 'L') => self.insert_or_delete_rows(one, Grid::shift_down),
            (None, None, 'M') => self.insert_or_delete_rows(one, Grid::shift_up),
            (None, None, 'S') => self.grid.shift_up(self.grid.top, one),
            (None, None, 'T') => self.grid.shift_down(self.grid.top, one),
            (None, None, '@') => self.insert_columns(one),
            (None, None, 'P') => self.delete_columns(one),
            (None, None, 'X') => {
                self.stay_inside();
                let from = self.grid.x;
                erase(self.grid.row(), from, from + one);
            }
            (None, None, 'b') => self.repeat(last, one),
            (None, None, 'd') => {
                self.move_to_row(one - 1);
                self.stay_inside();
            }
            // Unlike the other way down, this one leaves the scrolling part.
            (None, None, 'e') => {
                self.stay_inside();
                self.grid.y = (self.grid.y + one).min(self.grid.rows.len() - 1);
            }
            (None, None, 'h' | 'l') if self.sequence.param(0) == 4 => self.insert = c == 'h',
            (None, None, 'm') => self.set_style(),
            (None, None, 'r') => self.set_scrolling_part(),
            (None, None, 's') => self.save_cursor(),
            (None, None, 'u') => self.restore_cursor(),
            _ => {}
        }
    }

    /// Only faint text matters here.
    fn set_style(&mut self) {
        let mut params = self.sequence.params.iter();
        self.faint &= !params.as_slice().is_empty();
        while let Some(param) = params.next() {
            match param {
                0 | 22 => self.faint = false,
                2 => {
                    self.faint = true;
                    self.knows_faint = true;
                }
                // The numbers of a colour follow.
                38 | 48 | 58 => match params.as_slice().first() {
                    Some(5) => drop(params.nth(1)),
                    Some(2) => drop(params.nth(3)),
                    _ => {}
                },
                _ => {}
            }
        }
    }

    fn private_modes(&mut self, on: bool) {
        for mode in std::mem::take(&mut self.sequence.params) {
            match mode {
                6 => {
                    self.origin = on;
                    self.move_to_row(0);
                    self.grid.x = 0;
                }
                7 => self.autowrap = on,
                47 | 1047 => self.show_other_screen(on),
                1048 if on => self.save_cursor(),
                1048 => self.restore_cursor(),
                1049 if on => {
                    self.save_cursor();
                    self.show_other_screen(true);
                }
                1049 => {
                    self.show_other_screen(false);
                    self.restore_cursor();
                }
                2004 => self.bracketed_paste = on,
                _ => {}
            }
        }
    }

    fn show_other_screen(&mut self, on: bool) {
        let (x, y) = (self.grid.x, self.grid.y);
        if on && self.normal.is_none() {
            let other = Grid::new(self.cols, self.grid.rows.len());
            self.normal = Some(std::mem::replace(&mut self.grid, other));
        } else if !on {
            if let Some(normal) = self.normal.take() {
                self.grid = normal;
            }
        }
        (self.grid.x, self.grid.y) = (x, y);
    }

    fn reset(&mut self) {
        let title = std::mem::take(&mut self.title);
        let (cols, rows) = (self.cols as u16, self.grid.rows.len() as u16);
        *self = Self::new(cols, rows);
        self.title = title;
    }

    fn soft_reset(&mut self) {
        self.grid.top = 0;
        self.grid.bottom = self.grid.rows.len() - 1;
        self.grid.saved = (0, 0, false);
        self.faint = false;
        self.autowrap = true;
        self.insert = false;
        self.origin = false;
        self.bracketed_paste = false;
    }

    fn print(&mut self, c: char) {
        let width = width(c);
        if width == 0 {
            return self.add_mark(c);
        }
        let cols = self.cols;
        if self.grid.x + width > cols {
            if self.autowrap {
                let from = self.grid.x;
                erase(self.grid.row(), from, cols);
                self.grid.x = 0;
                self.line_feed();
            } else {
                self.grid.x = cols - 1;
                if width == 2 {
                    return;
                }
            }
        }
        if self.insert {
            self.insert_columns(width);
        }
        let (x, faint) = (self.grid.x, self.faint);
        let row = self.grid.row();
        row[x] = Cell { faint, ..cell(c) };
        if width == 2 {
            row[x + 1] = TAIL;
        }
        mend(row, x);
        mend(row, x + width);
        self.grid.x += width;
        self.last = Some(c);
    }

    /// Puts an accent on the character before the cursor.
    fn add_mark(&mut self, c: char) {
        if is_hidden(c) || self.grid.x == 0 {
            return;
        }
        let mut x = self.grid.x - 1;
        let row = self.grid.row();
        if row[x] == TAIL && x > 0 {
            x -= 1;
        }
        if let Some(free) = row[x].marks.iter_mut().find(|mark| **mark == NOTHING) {
            *free = c;
        }
    }

    fn repeat(&mut self, last: Option<char>, times: usize) {
        let Some(c) = last else { return };
        // More than a screenful changes nothing any more.
        for _ in 0..times.min(self.cols * self.grid.rows.len()) {
            self.print(c);
        }
    }

    fn line_feed(&mut self) {
        let grid = &mut self.grid;
        if grid.y == grid.bottom {
            if grid.top == 0 && self.normal.is_none() {
                remember(&mut self.history, &grid.rows[0]);
            }
            grid.shift_up(grid.top, 1);
        } else if grid.y + 1 < grid.rows.len() {
            grid.y += 1;
        }
    }

    fn index(&mut self) {
        self.stay_inside();
        self.line_feed();
    }

    fn reverse_index(&mut self) {
        self.stay_inside();
        if self.grid.y == self.grid.top {
            self.grid.shift_down(self.grid.top, 1);
        } else {
            self.grid.y = self.grid.y.saturating_sub(1);
        }
    }

    /// Ends the wait for a wrap after the last column.
    fn stay_inside(&mut self) {
        self.grid.x = self.column();
    }

    fn column(&self) -> usize {
        self.grid.x.min(self.cols - 1)
    }

    fn move_to_column(&mut self, x: usize) {
        self.grid.x = x.min(self.cols - 1);
    }

    fn move_to_row(&mut self, y: usize) {
        let grid = &mut self.grid;
        grid.y = if self.origin {
            (grid.top + y).min(grid.bottom)
        } else {
            y.min(grid.rows.len() - 1)
        };
    }

    fn up(&mut self, by: usize) {
        self.stay_inside();
        let grid = &mut self.grid;
        let first = if grid.y >= grid.top { grid.top } else { 0 };
        grid.y = grid.y.saturating_sub(by).max(first);
    }

    fn down(&mut self, by: usize) {
        self.stay_inside();
        let grid = &mut self.grid;
        let last = if grid.y <= grid.bottom {
            grid.bottom
        } else {
            grid.rows.len() - 1
        };
        grid.y = (grid.y + by).min(last);
    }

    fn tab(&mut self, times: usize) {
        if self.grid.x < self.cols {
            self.move_to_column((self.grid.x / TAB + times) * TAB);
        }
    }

    fn tab_back(&mut self, times: usize) {
        if self.grid.x < self.cols {
            self.grid.x = self.grid.x.div_ceil(TAB).saturating_sub(times) * TAB;
        }
    }

    fn save_cursor(&mut self) {
        self.grid.saved = (self.grid.x, self.grid.y, self.faint);
    }

    fn restore_cursor(&mut self) {
        let (x, y, faint) = self.grid.saved;
        self.faint = faint;
        self.move_to_column(x);
        self.grid.y = y.min(self.grid.rows.len() - 1);
    }

    fn set_scrolling_part(&mut self) {
        let rows = self.grid.rows.len();
        let top = self.sequence.count(0);
        let bottom = match self.sequence.param(1) {
            0 => rows,
            bottom => bottom.min(rows),
        };
        if top < bottom {
            self.grid.top = top - 1;
            self.grid.bottom = bottom - 1;
            self.move_to_row(0);
            self.grid.x = 0;
        }
    }

    fn insert_or_delete_rows(&mut self, count: usize, shift: fn(&mut Grid, usize, usize)) {
        self.stay_inside();
        if self.grid.in_scrolling_part() {
            let y = self.grid.y;
            shift(&mut self.grid, y, count);
            self.grid.x = 0;
        }
    }

    fn insert_columns(&mut self, count: usize) {
        self.stay_inside();
        let x = self.grid.x;
        let row = self.grid.row();
        let count = count.min(row.len() - x);
        row[x..].rotate_right(count);
        row[x..x + count].fill(BLANK);
        for at in [x, x + count, row.len()] {
            mend(row, at);
        }
    }

    fn delete_columns(&mut self, count: usize) {
        self.stay_inside();
        let x = self.grid.x;
        let row = self.grid.row();
        let count = count.min(row.len() - x);
        row[x..].rotate_left(count);
        let end = row.len();
        row[end - count..].fill(BLANK);
        mend(row, x);
    }

    fn erase_line(&mut self) {
        let (x, cols) = (self.grid.x, self.cols);
        let row = self.grid.row();
        match self.sequence.param(0) {
            0 => erase(row, x, cols),
            1 => erase(row, 0, x + 1),
            2 => erase(row, 0, cols),
            _ => {}
        }
    }

    fn erase_display(&mut self) {
        let (y, rows) = (self.grid.y, self.grid.rows.len());
        match self.sequence.param(0) {
            0 => self.grid.blank_rows(y + 1..rows),
            1 => self.grid.blank_rows(0..y),
            // Only the normal screen has rows above it.
            3 if self.normal.is_none() => return self.history.clear(),
            2 => self.grid.blank_rows(0..rows),
            _ => return,
        }
        self.erase_line();
    }
}

fn erase(row: &mut Row, from: usize, to: usize) {
    let to = to.min(row.len());
    let from = from.min(to);
    row[from..to].fill(BLANK);
    mend(row, from);
    mend(row, to);
}

/// A wide character that lost one of its two columns is gone.
fn mend(row: &mut Row, at: usize) {
    let wide = at > 0 && width(row[at - 1].base) == 2;
    let tail = row.get(at) == Some(&TAIL);
    if wide && !tail {
        row[at - 1] = BLANK;
    } else if tail && !wide {
        row[at] = BLANK;
    }
}

fn remember(history: &mut VecDeque<Row>, row: &Row) {
    if history.len() == MAX_HISTORY {
        history.pop_front();
    }
    let used = row.iter().rposition(|cell| *cell != BLANK);
    history.push_back(row[..used.map_or(0, |last| last + 1)].to_vec());
}

/// Gives a screen a new size the way xterm.js does: rows go below the cursor
/// first, then at the top, and those at the top come back.
fn fit(grid: &mut Grid, history: &mut VecDeque<Row>, cols: usize, rows: usize) {
    let below = grid.rows.len() - 1 - grid.y;
    let surplus = grid.rows.len().saturating_sub(rows);
    grid.rows.truncate(grid.rows.len() - below.min(surplus));
    while grid.rows.len() > rows {
        remember(history, &grid.rows.remove(0));
        grid.y -= 1;
    }
    if below == 0 {
        while grid.rows.len() < rows {
            let Some(row) = history.pop_back() else { break };
            grid.rows.insert(0, row);
            grid.y += 1;
        }
    }
    grid.rows.resize(rows, Vec::new());
    for row in &mut grid.rows {
        row.resize(cols, BLANK);
        mend(row, cols);
    }
    grid.x = grid.x.min(cols - 1);
    grid.top = 0;
    grid.bottom = rows - 1;
}

/// Characters without a shape of their own: joiners, direction marks and
/// picture selectors. They would only stand between the words.
fn is_hidden(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{200b}'..='\u{200f}'
                | '\u{202a}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}'
                | '\u{fe00}'..='\u{fe0f}'
                | '\u{feff}'
                | '\u{e0000}'..='\u{e01ef}'
        )
}

/// How many columns a character takes: 0, 1 or 2.
fn width(c: char) -> usize {
    match c {
        ' '..='\u{2ff}' => 1,
        _ if is_hidden(c) => 0,
        // Accents, and the vowel and tone marks of Hebrew, Arabic and Thai.
        '\u{300}'..='\u{36f}'
        | '\u{483}'..='\u{489}'
        | '\u{591}'..='\u{5bd}'
        | '\u{5bf}'
        | '\u{5c1}'..='\u{5c2}'
        | '\u{5c4}'..='\u{5c5}'
        | '\u{610}'..='\u{61a}'
        | '\u{64b}'..='\u{65f}'
        | '\u{670}'
        | '\u{6d6}'..='\u{6dc}'
        | '\u{e31}'
        | '\u{e34}'..='\u{e3a}'
        | '\u{e47}'..='\u{e4e}'
        | '\u{1ab0}'..='\u{1aff}'
        | '\u{1dc0}'..='\u{1dff}'
        | '\u{20d0}'..='\u{20f0}'
        | '\u{302a}'..='\u{302d}'
        | '\u{3099}'..='\u{309a}'
        | '\u{fe20}'..='\u{fe2f}'
        | '\u{1f3fb}'..='\u{1f3ff}' => 0,
        // Korean, Chinese and Japanese.
        '\u{1100}'..='\u{115f}'
        | '\u{2e80}'..='\u{303e}'
        | '\u{3041}'..='\u{a4cf}'
        | '\u{a960}'..='\u{a97f}'
        | '\u{ac00}'..='\u{d7a3}'
        | '\u{f900}'..='\u{faff}'
        | '\u{fe30}'..='\u{fe6f}'
        | '\u{ff01}'..='\u{ff60}'
        | '\u{ffe0}'..='\u{ffe6}'
        | '\u{20000}'..='\u{3fffd}' => 2,
        // Pictures every program draws in two columns.
        '\u{231a}'..='\u{231b}'
        | '\u{23e9}'..='\u{23ec}'
        | '\u{23f0}'
        | '\u{23f3}'
        | '\u{25fd}'..='\u{25fe}'
        | '\u{2614}'..='\u{2615}'
        | '\u{26a1}'
        | '\u{26d4}'
        | '\u{2705}'
        | '\u{270a}'..='\u{270b}'
        | '\u{2728}'
        | '\u{274c}'
        | '\u{274e}'
        | '\u{2753}'..='\u{2755}'
        | '\u{2757}'
        | '\u{2795}'..='\u{2797}'
        | '\u{2b1b}'..='\u{2b1c}'
        | '\u{2b50}'
        | '\u{2b55}'
        | '\u{1f18e}'
        | '\u{1f191}'..='\u{1f19a}'
        | '\u{1f200}'..='\u{1f64f}'
        | '\u{1f680}'..='\u{1f6ff}'
        | '\u{1f7e0}'..='\u{1f7eb}'
        | '\u{1f900}'..='\u{1f9ff}'
        | '\u{1fa70}'..='\u{1faff}' => 2,
        _ => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(cols: u16, rows: u16, output: &str) -> String {
        let mut screen = Screen::new(cols, rows);
        screen.feed(output);
        check(&screen);
        screen.text()
    }

    /// What must hold after any output and any change of size.
    fn check(screen: &Screen) {
        for grid in [Some(&screen.grid), screen.normal.as_ref()]
            .into_iter()
            .flatten()
        {
            let rows = grid.rows.len();
            assert_eq!(rows, screen.grid.rows.len());
            assert!(rows >= 1 && grid.y < rows && grid.x <= screen.cols);
            assert!(grid.top <= grid.bottom && grid.bottom < rows);
            for row in &grid.rows {
                assert_eq!(row.len(), screen.cols);
                for at in 0..=row.len() {
                    let wide = at > 0 && width(row[at - 1].base) == 2;
                    assert_eq!(wide, row.get(at) == Some(&TAIL), "{row:?} at {at}");
                }
            }
        }
        assert!(screen.history.len() <= MAX_HISTORY);
        assert!(screen.sequence.params.len() <= MAX_PARAMS);
        assert!(screen.osc.chars().count() <= MAX_OSC);
        assert!(screen.title.chars().count() <= MAX_TITLE);
    }

    #[test]
    fn text_moves_with_line_breaks_tabs_and_backspace() {
        for (output, text) in [
            ("one\r\ntwo", "one\ntwo\n"),
            ("one\ntwo", "one\n   two\n"),
            ("load 10%\rload 99", "load 99%\n\n"),
            ("abc\x08\x08X", "aXc\n\n"),
            ("\x08a", "a\n\n"),
            ("a\tb", "a       b\n\n"),
            ("a\t\t\tb", "a        b\n\n"),
            ("a\x07\0b\x7fc", "abc\n\n"),
            ("a   \r\n", "a\n\n"),
            ("1\r\n2\r\n3\r\n4", "2\n3\n4"),
        ] {
            assert_eq!(shown(10, 3, output), text, "{output:?}");
        }
    }

    #[test]
    fn a_full_row_wraps_only_when_the_next_character_comes() {
        for (output, text) in [
            ("abcde", "abcde\n\n"),
            ("abcde\r\nf", "abcde\nf\n"),
            ("abcde\rX", "Xbcde\n\n"),
            ("abcdef", "abcde\nf\n"),
            ("abcde\x1b[Kf", "abcde\nf\n"),
            ("abcde\x1b[Df", "abcfe\n\n"),
            ("abcde\x1b[mf", "abcde\nf\n"),
            ("\x1b[?7labcdefg", "abcdg\n\n"),
            ("\x1b[?7labcdefg\x1b[?7hhi", "abcdg\nhi\n"),
            ("\x1b[3;1Habcdef", "\nabcde\nf"),
        ] {
            assert_eq!(shown(5, 3, output), text, "{output:?}");
        }
    }

    #[test]
    fn the_cursor_goes_where_it_is_told() {
        for (output, text) in [
            ("\x1b[2;3Hx", "\n  x\n"),
            ("\x1b[2;3fx", "\n  x\n"),
            ("\x1b[Hx", "x\n\n"),
            ("\x1b[;4Hx", "   x\n\n"),
            ("\x1b[99;99Hx", "\n\n         x"),
            ("\x1b[2dx", "\nx\n"),
            ("ab\x1b[1Gx", "xb\n\n"),
            ("ab\x1b[5`x", "ab  x\n\n"),
            ("abc\x1b[2Dx", "axc\n\n"),
            ("a\x1b[3Cx", "a   x\n\n"),
            ("a\x1b[Bx\x1b[Ay", "a y\n x\n"),
            ("a\x1b[0Bx", "a\n x\n"),
            ("ab\x1b[2Ex\x1b[Fy", "ab\ny\nx"),
            ("\x1b[9Bx\x1b[9Ay", " y\n\nx"),
            ("ab\x1b7\x1b[3;1Hc\x1b8d", "abd\n\nc"),
            ("ab\x1b[s\x1b[3;1Hc\x1b[ud", "abd\n\nc"),
            ("a\x1bDb\x1bEc\x1bMd", "a\n d\nc"),
            ("a\x1b[Ib\x1b[Zc", "a       c\n\n"),
        ] {
            assert_eq!(shown(10, 3, output), text, "{output:?}");
        }
    }

    #[test]
    fn parts_of_the_screen_are_erased_inserted_and_deleted() {
        let full = "abcde\r\nfghij\r\nklmno\x1b[2;3H";
        for (output, text) in [
            ("\x1b[J", "abcde\nfg\n"),
            ("\x1b[1J", "\n   ij\nklmno"),
            ("\x1b[2J", "\n\n"),
            ("\x1b[2Jx", "\n  x\n"),
            ("\x1b[3J", "abcde\nfghij\nklmno"),
            ("\x1b[K", "abcde\nfg\nklmno"),
            ("\x1b[1K", "abcde\n   ij\nklmno"),
            ("\x1b[2K", "abcde\n\nklmno"),
            ("\x1b[?2K", "abcde\n\nklmno"),
            ("\x1b[2X", "abcde\nfg  j\nklmno"),
            ("\x1b[99X", "abcde\nfg\nklmno"),
            ("\x1b[2@", "abcde\nfg  h\nklmno"),
            ("\x1b[2P", "abcde\nfgj\nklmno"),
            ("\x1b[99P", "abcde\nfg\nklmno"),
            ("\x1b[Lx", "abcde\nx\nfghij"),
            ("\x1b[Mx", "abcde\nxlmno\n"),
            ("\x1b[99M", "abcde\n\n"),
            ("\x1b[S", "fghij\nklmno\n"),
            ("\x1b[T", "\nabcde\nfghij"),
            ("\x1b[4hXY\x1b[4l", "abcde\nfgXYh\nklmno"),
            ("-\x1b[2b", "abcde\nfg---\nklmno"),
            ("\x1bcx", "x\n\n"),
        ] {
            assert_eq!(shown(5, 3, &format!("{full}{output}")), text, "{output:?}");
        }
    }

    #[test]
    fn only_the_scrolling_part_scrolls() {
        let full = "a\r\nb\r\nc\r\nd";
        for (output, text) in [
            ("\x1b[2;3r\x1b[3;1H\nx", "a\nc\nx\nd"),
            ("\x1b[2;3r\x1b[2;1H\x1bMx", "a\nx\nb\nd"),
            ("\x1b[2;3r\x1b[4;1H\nx", "a\nb\nc\nx"),
            ("\x1b[2;3r\x1b[4;1H\x1b[Lx", "a\nb\nc\nx"),
            ("\x1b[2;3r\x1b[2;1H\x1b[Mx", "a\nx\n\nd"),
            ("\x1b[2;3r\x1b[S", "a\nc\n\nd"),
            ("\x1b[2;3r\x1b[?6hx\x1b[9;1Hy", "a\nx\ny\nd"),
            ("\x1b[2;3r\x1b[9Bx\x1b[9ey", "a\nb\nx\ndy"),
            ("\x1b[3;2rx", "a\nb\nc\ndx"),
            ("\x1b[2;3r\x1b[r\x1b[4;1H\nx", "b\nc\nd\nx"),
            ("\x1b[2;3r\x1b[!p\x1b[4;1H\nx", "b\nc\nd\nx"),
        ] {
            assert_eq!(shown(5, 4, &format!("{full}{output}")), text, "{output:?}");
        }
    }

    #[test]
    fn a_full_screen_program_leaves_the_text_before_it() {
        for mode in [47, 1047, 1049] {
            let mut screen = Screen::new(10, 2);
            screen.feed(&format!("shell\x1b[?{mode}h"));
            assert_eq!(screen.text(), "\n");
            screen.feed("\x1b[Hvim\r\n~\r\n~");
            assert_eq!(screen.text(), "~\n~");
            screen.feed(&format!("\x1b[?{mode}l"));
            assert_eq!(screen.text(), "shell\n");
            check(&screen);
        }
        assert_eq!(
            shown(10, 2, "$ vi\x1b[?1049h\x1b[2;1H:q\x1b[?1049l!"),
            "$ vi!\n"
        );
    }

    #[test]
    fn unknown_sequences_are_never_printed() {
        for skipped in [
            "\x1b[38;2;1;2;3;48:5:7m",
            "\x1b[>4;2m\x1b[?u\x1b[>1u\x1b[<u\x1b[=5;1u",
            "\x1b[?2026h\x1b[?25l\x1b[6n\x1b[c\x1b[>0q\x1b[2 q\x1b[?1004h",
            "\x1b[12$p\x1b[1;2'z\x1b[!!p\x1b[1?2h\x1b[ 1p",
            "\x1b(0\x1b)B\x1b#8\x1b%G\x1b=\x1b>\x1bN\x1b\\",
            "\x1b]8;id=1;https://example.com\x1b\\\x1b]8;;\x07",
            "\x1b]52;c;aGVsbG8=\x07\x1b]133;A\x1b\\\x1b]10;?\u{9c}",
            "\x1bP1$r0m\x1b\\\x1bPq#0;2~~\u{9c}\x1b_Gf=100;é\x1b\\\x1b^pm\x1b\\\x1bXsos\x1b\\",
            "\x1b[1;2\x18\x1b]0;half\x1a",
            "\u{9b}31m\u{9d}2;t\u{9c}\u{90}q\u{9c}",
            "\x0e\x0f\x05",
        ] {
            assert_eq!(shown(10, 1, &format!("a{skipped}b")), "ab", "{skipped:?}");
        }
        let many = format!("a\x1b[{}mb", "1;".repeat(5000));
        assert_eq!(shown(10, 1, &many), "ab");
        assert_eq!(
            shown(10, 1, &format!("a\x1b[{}Cb", "9".repeat(5000))),
            "a        b"
        );
    }

    #[test]
    fn the_title_is_short_and_clean() {
        let title = |output: &str| {
            let mut screen = Screen::new(20, 2);
            screen.feed(output);
            check(&screen);
            assert_eq!(screen.text(), "\n");
            screen.title().to_owned()
        };
        assert_eq!(title(""), "");
        assert_eq!(title("\x1b]0;✳ Fix the parser\x07"), "✳ Fix the parser");
        assert_eq!(title("\x1b]2;a;b\x1b\\"), "a;b");
        assert_eq!(
            title("\x1b]2;one\x07\x1b]1;icon\x07\x1b]7;file:///\x07"),
            "one"
        );
        assert_eq!(title("\x1b]2;one\x07\x1b]2;\x07"), "");
        assert_eq!(title("\x1b]2;one\x07\x1b]2;two\x18"), "one");
        assert_eq!(title("\x1b]2;a\nb\x01c\u{202e}d\x07"), "abcd");
        assert_eq!(
            title(&format!("\x1b]2;{}\x07", "é".repeat(9000))),
            "é".repeat(80)
        );
    }

    #[test]
    fn pasting_is_marked_only_while_the_program_wants_it() {
        let mut screen = Screen::new(20, 2);
        for (output, on) in [
            ("", false),
            ("\x1b[?2004h", true),
            ("\x1b[?2004$p\x1b[2004l", true),
            ("\x1b[?1;2004l", false),
            ("\x1b[?25;2004;1h", true),
            ("\x1bc", false),
        ] {
            screen.feed(output);
            assert_eq!(screen.bracketed_paste(), on, "{output:?}");
        }
    }

    #[test]
    fn wide_characters_take_two_columns_and_accents_none() {
        for (output, text) in [
            ("日本語", "日本\n語"),
            ("a日本b", "a日本\nb"),
            ("abcd日", "abcd\n日"),
            ("日本\x1b[1;2Hx", " x本\n"),
            ("日本\x1b[1;1Hx", "x 本\n"),
            ("日本\x1b[1;2H\x1b[K", "\n"),
            ("日本\x1b[1;1H\x1b[P", " 本\n"),
            ("日本\x1b[1;1H\x1b[2@", "  日\n"),
            ("e\u{301}a\u{308}\u{304}x", "e\u{301}a\u{308}\u{304}x\n"),
            ("日\u{3099}x\x1b[1;3Hy", "日\u{3099}y\n"),
            ("e\u{301}\u{302}\u{303}\u{304}x", "e\u{301}\u{302}x\n"),
            ("\u{301}x", "x\n"),
            ("✅ ok", "✅ ok\n"),
            ("⚠\u{fe0f} ok", "⚠ ok\n"),
            ("👍🏽x\x1b[1;3Hy", "👍🏽y\n"),
            ("a\u{200b}b\u{feff}c", "abc\n"),
        ] {
            assert_eq!(shown(5, 2, output), text, "{output:?}");
        }
    }

    #[test]
    fn a_new_size_keeps_the_rows_around_the_cursor() {
        let mut screen = Screen::new(10, 4);
        screen.feed("1\r\n2\r\n3\r\n4\r\n5\r\n6");
        assert_eq!(screen.text(), "3\n4\n5\n6");
        screen.resize(10, 2);
        assert_eq!(screen.text(), "5\n6");
        screen.resize(10, 5);
        assert_eq!(screen.text(), "2\n3\n4\n5\n6");
        screen.resize(10, 8);
        assert_eq!(screen.text(), "1\n2\n3\n4\n5\n6\n\n");
        screen.feed("!");
        screen.resize(10, 6);
        assert_eq!(screen.text(), "1\n2\n3\n4\n5\n6!");
        screen.resize(10, 1);
        screen.feed("\x1b[?1049h\x1b[3J\x1b[?1049l");
        screen.resize(10, 2);
        assert_eq!(screen.text(), "5\n6!");
        screen.feed("\x1b[3J");
        screen.resize(10, 3);
        assert_eq!(screen.text(), "5\n6!\n");
        check(&screen);
    }

    #[test]
    fn the_same_size_again_changes_nothing() {
        let mut screen = Screen::new(5, 4);
        screen.feed("a\r\nb\r\nc\r\nd\x1b[3r");
        screen.resize(5, 4);
        screen.feed("\x1b[9T");
        assert_eq!(screen.text(), "a\nb\n\n");
    }

    #[test]
    fn a_new_size_reaches_the_text_behind_a_full_screen_program() {
        let mut screen = Screen::new(10, 3);
        screen.feed("one two\r\n日本語日本\r\nend\x1b[?1049h\x1b[3;10Hx");
        screen.resize(5, 2);
        check(&screen);
        assert_eq!(screen.text(), "\n");
        screen.feed("y\x1b[?1049l");
        assert_eq!(screen.text(), "日本\nend");
        for (cols, rows) in [(0, 0), (1, 1), (u16::MAX, u16::MAX), (2, 1), (80, 24)] {
            screen.resize(cols, rows);
            screen.feed("日x\x1b[999;999Hz\x1b[?1049h日x\n\n\x1b[5;9r");
            check(&screen);
        }
    }

    /// A small generator with a fixed start, so that a failure comes back.
    #[test]
    fn faint_text_can_be_left_out() {
        // What the agents drew in December 2026: a suggestion, and a prompt
        // that was sent.
        for (output, all, bright) in [
            (
                "❯\u{a0}\x1b[2mTry\x1b[7G\"write a test\"\x1b[22m\r\n──",
                "❯\u{a0}Try \"write a test\"\n──",
                "❯\n──",
            ),
            (
                "\x1b[1m\x1b[39;49m›\x1b[22m \x1b[2mAsk Codex\x1b[2;1H\x1b[22m──",
                "› Ask Codex\n──",
                "›\n──",
            ),
            (
                "\x1b[1m\x1b[2m› \x1b[22mReply with only the word ready.",
                "› Reply with only the word ready.\n",
                "  Reply with only the word ready.\n",
            ),
        ] {
            let mut screen = Screen::new(40, 2);
            screen.feed(output);
            assert_eq!(screen.text(), all);
            assert_eq!(screen.bright_text(), bright);
        }
        let bright = |output: &str| {
            let mut screen = Screen::new(40, 1);
            screen.feed(output);
            check(&screen);
            screen.bright_text()
        };
        // A two inside a colour is no style of its own.
        for color in [
            "38;2;2;2;2",
            "48;5;2",
            "58;2;1;2;3",
            "38:2::1:2:3",
            "4:2",
            "39",
        ] {
            assert_eq!(bright(&format!("\x1b[{color}mab")), "ab", "{color}");
            assert_eq!(bright(&format!("\x1b[2;{color}mab")), "", "{color}");
        }
        assert_eq!(bright("\x1b[38;2;9;9;9;2mab"), "");
        for end in ["\x1b[m", "\x1b[0m", "\x1b[22m", "\x1b[!p", "\x1b[1;0m"] {
            assert_eq!(bright(&format!("\x1b[2mab{end}cd")), "  cd", "{end:?}");
        }
        // The cursor takes its style with it.
        assert_eq!(bright("\x1b7\x1b[2mab\x1b8cd"), "cd");
        assert_eq!(bright("a\x1b[?1049h\x1b[2mb\x1b[?1049lc"), "ac");
        // Bright text in place of faint text, and a wide character.
        assert_eq!(bright("\x1b[2mabcd\x1b[22m\r日"), "日");
        assert_eq!(bright("\x1b[2m日本\x1b[22mx"), "  x");
        assert_eq!(bright("\x1b[2mabc\x1b[2K"), "");
    }

    struct Random(u64);

    impl Random {
        fn below(&mut self, limit: usize) -> usize {
            self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mixed = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            ((mixed ^ (mixed >> 27)) >> 16) as usize % limit
        }

        fn output(&mut self) -> String {
            const PIECES: &[&str] = &[
                "\x1b",
                "\x1b[",
                "\x1b]",
                "\x1b]0;",
                "\x1bP",
                "\x1b_",
                "\x1b\\",
                "\x07",
                "\x18",
                "\u{9b}",
                "\u{9c}",
                "\r",
                "\n",
                "\r\n",
                "\t",
                "\x08",
                "\x1b7",
                "\x1b8",
                "\x1bM",
                "\x1bD",
                "\x1bE",
                "\x1bc",
                "\x1b(0",
                "\x1b[?1049h",
                "\x1b[?1049l",
                "\x1b[?47h",
                "\x1b[?47l",
                "\x1b[?6h",
                "\x1b[?6l",
                "\x1b[?7l",
                "\x1b[?7h",
                "\x1b[4h",
                "\x1b[4l",
                "\x1b[!p",
                "\x1b[?2004h",
                "日",
                "本語",
                "é",
                "e\u{301}",
                "\u{302}",
                "👍🏽",
                "\u{200d}",
                "─",
                "❯ ",
                "text",
                "a longer piece of text",
            ];
            let mut output = String::new();
            for _ in 0..self.below(60) {
                match self.below(4) {
                    0 => {
                        let bytes: Vec<u8> =
                            (0..self.below(8)).map(|_| self.below(256) as u8).collect();
                        output.push_str(&String::from_utf8_lossy(&bytes));
                    }
                    1 => {
                        let last = b"ABCDEFGHIJKLMPSTXZ`abdefhlmrsu@"[self.below(31)] as char;
                        let (one, two) = (self.number(), self.number());
                        output.push_str(&format!("\x1b[{one};{two}{last}"));
                    }
                    _ => output.push_str(PIECES[self.below(PIECES.len())]),
                }
            }
            output
        }

        fn number(&mut self) -> usize {
            match self.below(12) {
                0 => 70_000,
                1 => 0,
                _ => self.below(12),
            }
        }

        fn size(&mut self) -> (u16, u16) {
            (self.below(30) as u16, self.below(12) as u16)
        }
    }

    #[test]
    fn any_output_cut_anywhere_gives_the_same_screen() {
        let mut random = Random(7);
        for round in 0..1500 {
            let (cols, rows) = random.size();
            let mut whole = Screen::new(cols, rows);
            let mut pieces = whole.clone();
            for _ in 0..4 {
                let output = random.output();
                whole.feed(&output);
                let mut rest = output.as_str();
                while !rest.is_empty() {
                    let mut at = 1 + random.below(rest.len());
                    while !rest.is_char_boundary(at) {
                        at += 1;
                    }
                    pieces.feed(&rest[..at]);
                    rest = &rest[at..];
                }
                check(&whole);
                assert_eq!(whole.text(), pieces.text(), "round {round}: {output:?}");
                assert_eq!(whole.bright_text(), pieces.bright_text());
                assert_eq!(whole.title(), pieces.title(), "round {round}: {output:?}");
                assert_eq!(whole.state, pieces.state, "round {round}: {output:?}");
                assert_eq!(whole.bracketed_paste(), pieces.bracketed_paste());
                let (cols, rows) = random.size();
                whole.resize(cols, rows);
                pieces.resize(cols, rows);
                check(&whole);
            }
        }
    }
}
