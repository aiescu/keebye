//! Non-macOS arm: not implemented. Reading a console's foreground process and
//! working directory on Windows needs a different mechanism (see
//! `docs/WINDOWS.md`), so dictation into a terminal is plain dictation there.

use super::Foreground;

pub fn foreground() -> Option<Foreground> {
    None
}
