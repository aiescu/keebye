//! Windows synthetic Ctrl-V via `enigo` (SendInput).
//!
//! Mirrors the macOS Cmd-V paste: after the transcript is on the clipboard,
//! press Ctrl, click V, release Ctrl so the frontmost app pastes. There is no
//! Accessibility trust gate on Windows, so this never returns
//! [`PasteError::NotTrusted`].

use std::thread::sleep;
use std::time::Instant;

use enigo::{Direction, Enigo, Key, Keyboard, Settings};
use keebye_core::inject_plan::{next_keystroke, wait_for_release, Keystroke};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};

use super::PasteError;

/// Marks the keys that Keebye sends, so that its own keyboard hook can tell them
/// from the ones that a remapping tool sends for the user.
pub(crate) const OWN_KEYS: usize = 0x4B45_4542;

fn marked_input() -> Result<Enigo, PasteError> {
    let settings = Settings {
        windows_dw_extra_info: Some(OWN_KEYS),
        ..Settings::default()
    };
    Enigo::new(&settings).map_err(|_| PasteError::EventCreateFailed)
}

/// Whether Shift, Ctrl, Alt or a Windows key is down. The dictation key does
/// not show here, because the keyboard hook keeps it from Windows. The other
/// keys of a custom shortcut do.
fn modifier_held() -> bool {
    [VK_SHIFT, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN]
        .into_iter()
        // SAFETY: plain state query; the high bit of the result means "down".
        .any(|key| unsafe { GetAsyncKeyState(key.0.into()) } < 0)
}

/// Give the user time to let go of those keys. Call it before anything is on
/// the clipboard. Returns whether it had to wait (see [`wait_for_release`]).
pub(crate) fn wait_for_held_keys() -> bool {
    wait_for_release(modifier_held, Instant::now, sleep)
}

/// Synthesize a Ctrl-V keystroke into the focused window.
pub fn press_cmd_v() -> Result<(), PasteError> {
    let mut enigo = marked_input()?;
    paste_shortcut(modifier_held, |key, direction| {
        enigo
            .key(key, direction)
            .map_err(|_| PasteError::EventCreateFailed)
    })
}

fn paste_shortcut(
    held: impl FnOnce() -> bool,
    mut send: impl FnMut(Key, Direction) -> Result<(), PasteError>,
) -> Result<(), PasteError> {
    // Do not wait here. The window and the clipboard have just been checked.
    if held() {
        return Err(PasteError::HeldKeys);
    }
    send(Key::Control, Direction::Press)?;
    // Unicode('v') goes through the active layout. When that layout cannot
    // produce a Latin v, the OS may receive text instead of the VK_V shortcut.
    let click = send(Key::V, Direction::Click);
    let release = send(Key::Control, Direction::Release);
    click.and(release)
}

/// Press and release one bare key (Return or Escape) for a spoken command.
pub fn press_key(key: keebye_core::voice_command::Key) -> Result<(), PasteError> {
    let mut enigo = marked_input()?;
    let key = match key {
        keebye_core::voice_command::Key::Return => Key::Return,
        keebye_core::voice_command::Key::Escape => Key::Escape,
    };
    enigo
        .key(key, Direction::Click)
        .map_err(|_| PasteError::EventCreateFailed)?;
    Ok(())
}

/// Press a key that no keyboard has, so that an Alt held right now counts as
/// part of a shortcut. AutoHotkey uses the same key for this.
pub(crate) fn press_mask_key() {
    if let Ok(mut enigo) = marked_input() {
        let _ = enigo.key(Key::Other(0xE8), Direction::Click);
    }
}

/// Type `text` directly via `enigo` (SendInput Unicode), no clipboard involved —
/// the Windows counterpart of the macOS Unicode-injection path. Reaches targets
/// that drop a Ctrl-V paste.
pub fn type_text(mut text: &str) -> Result<(), PasteError> {
    type_while(&mut text, &|| true).map(|_| ())
}

/// `text` becomes what is not typed yet. After an error it begins with the
/// step that failed.
pub(crate) fn type_while(text: &mut &str, ready: &impl Fn() -> bool) -> Result<bool, PasteError> {
    let mut enigo = marked_input()?;
    while let Some((step, rest)) = next_keystroke(text) {
        // Enter or Tab can open another window.
        if !ready() {
            return Ok(false);
        }
        if modifier_held() {
            return Err(PasteError::HeldKeys);
        }
        match step {
            Keystroke::Text(text) => enigo.text(text),
            Keystroke::Enter => enigo.key(Key::Return, Direction::Click),
            Keystroke::Tab => enigo.key(Key::Tab, Direction::Click),
        }
        .map_err(|_| PasteError::EventCreateFailed)?;
        *text = rest;
        // The caller has waited before the first step.
        if !rest.is_empty() {
            wait_for_held_keys();
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paste_uses_the_virtual_key_and_always_releases_a_pressed_control() {
        let shortcut = [
            (Key::Control, Direction::Press),
            (Key::V, Direction::Click),
            (Key::Control, Direction::Release),
        ];
        for fail_at in [None, Some(1), Some(2), Some(3)] {
            let mut events = Vec::new();
            let up = || false;
            let result = paste_shortcut(up, |key, direction| {
                events.push((key, direction));
                if Some(events.len()) == fail_at {
                    return Err(PasteError::EventCreateFailed);
                }
                Ok(())
            });
            assert_eq!(result.is_ok(), fail_at.is_none());
            let expected = if fail_at == Some(1) { 1 } else { 3 };
            assert_eq!(events, &shortcut[..expected]);
        }
    }

    #[test]
    fn paste_sends_nothing_while_the_user_holds_a_modifier() {
        let result = paste_shortcut(|| true, |_, _| panic!("Alt+Ctrl+V is not a paste"));
        assert_eq!(result, Err(PasteError::HeldKeys));
    }
}
