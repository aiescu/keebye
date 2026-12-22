//! The visible text of a terminal, kept from its output.
//!
//! Just enough of a terminal to read what an agent shows: where the text
//! stands, not how it looks. Colours and styles are dropped.

/// The visible text of a terminal. Colours are ignored.
#[derive(Clone, Debug)]
pub struct Screen {
    cols: usize,
    rows: usize,
    output: String,
    title: String,
    bracketed_paste: bool,
}

impl Screen {
    pub fn new(cols: u16, rows: u16) -> Self {
        Self {
            cols: cols.max(1).into(),
            rows: rows.max(1).into(),
            output: String::new(),
            title: String::new(),
            bracketed_paste: false,
        }
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        self.cols = cols.max(1).into();
        self.rows = rows.max(1).into();
    }

    /// Takes the next piece of output. A piece may end anywhere, also inside
    /// an escape sequence.
    pub fn feed(&mut self, output: &str) {
        self.output.push_str(output);
        let keep = self.cols * self.rows * 4;
        if self.output.len() > keep {
            let mut from = self.output.len() - keep;
            while !self.output.is_char_boundary(from) {
                from += 1;
            }
            self.output.drain(..from);
        }
    }

    /// The visible rows, trimmed on the right and joined by line breaks.
    pub fn text(&self) -> String {
        let lines: Vec<&str> = self.output.lines().map(str::trim_end).collect();
        lines[lines.len().saturating_sub(self.rows)..].join("\n")
    }

    /// The title the program gave its window, or "".
    pub fn title(&self) -> &str {
        &self.title
    }

    /// Whether the program asked for pasted text to be marked as pasted.
    pub fn bracketed_paste(&self) -> bool {
        self.bracketed_paste
    }
}
