//! Windows synthetic Ctrl-V via `enigo` (SendInput).
//!
//! Mirrors the macOS Cmd-V paste: after the transcript is on the clipboard,
//! press Ctrl, click V, release Ctrl so the frontmost app pastes. There is no
//! Accessibility trust gate on Windows, so this never returns
//! [`PasteError::NotTrusted`].

use enigo::{Direction, Enigo, Key, Keyboard, Settings};

use super::PasteError;

/// Synthesize a Ctrl-V keystroke into the focused window.
pub fn press_cmd_v() -> Result<(), PasteError> {
    let mut enigo = Enigo::new(&Settings::default()).map_err(|_| PasteError::EventCreateFailed)?;
    enigo
        .key(Key::Control, Direction::Press)
        .map_err(|_| PasteError::EventCreateFailed)?;
    enigo
        .key(Key::Unicode('v'), Direction::Click)
        .map_err(|_| PasteError::EventCreateFailed)?;
    enigo
        .key(Key::Control, Direction::Release)
        .map_err(|_| PasteError::EventCreateFailed)?;
    Ok(())
}

/// Press and release one bare key (Return or Escape) for a spoken command.
pub fn press_key(key: keebye_core::voice_command::Key) -> Result<(), PasteError> {
    let mut enigo = Enigo::new(&Settings::default()).map_err(|_| PasteError::EventCreateFailed)?;
    let key = match key {
        keebye_core::voice_command::Key::Return => Key::Return,
        keebye_core::voice_command::Key::Escape => Key::Escape,
    };
    enigo
        .key(key, Direction::Click)
        .map_err(|_| PasteError::EventCreateFailed)?;
    Ok(())
}

/// Type `text` directly via `enigo` (SendInput Unicode), no clipboard involved —
/// the Windows counterpart of the macOS Unicode-injection path. Reaches targets
/// that drop a Ctrl-V paste.
pub fn type_text(text: &str) -> Result<(), PasteError> {
    type_while(text, &|| true).map(|_| ())
}

pub(crate) fn type_while(text: &str, ready: &impl Fn() -> bool) -> Result<bool, PasteError> {
    let mut enigo = Enigo::new(&Settings::default()).map_err(|_| PasteError::EventCreateFailed)?;
    if !ready() {
        return Ok(false);
    }
    enigo
        .text(text)
        .map_err(|_| PasteError::EventCreateFailed)?;
    Ok(true)
}
