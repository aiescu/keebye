//! Synthetic Cmd-V paste via `CGEventPost`.
//!
//! After [`crate::pasteboard::write_tagged`] stages the transcript, we
//! synthesize a Command-V keystroke so the frontmost app pastes it. The
//! keycode is the *physical* `kVK_ANSI_V` (9), deliberately layout-independent:
//! it is the V-position key regardless of the user's text layout. It only
//! misfires under key-remapping layouts (e.g. Dvorak that moves V), which the
//! clipboard-toast fallback covers.

use std::thread::sleep;
use std::time::Duration;

use core_graphics::event::{CGEvent, CGEventFlags, CGEventTapLocation};
use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};

use super::PasteError;

/// Physical keycode for the V-position key (`kVK_ANSI_V`). Layout-independent.
const KVK_ANSI_V: core_graphics::event::CGKeyCode = 9;
/// Pause between key-down and key-up (and after key-up) so the target app's
/// run loop observes a real keystroke rather than a zero-width flick.
const KEY_EVENT_GAP: Duration = Duration::from_millis(20);

/// Characters per synthesized keyboard event when typing. `CGEventKeyboardSet-
/// UnicodeString` is unreliable past ~20 UTF-16 units, so chunk conservatively.
const TYPE_CHUNK_CHARS: usize = 16;
/// Pause between typed chunks so the target app's run loop keeps up.
const TYPE_EVENT_GAP: Duration = Duration::from_millis(4);

/// Physical keycode of Return (`kVK_Return`).
const KVK_RETURN: core_graphics::event::CGKeyCode = 36;
/// Physical keycode of Escape (`kVK_Escape`).
const KVK_ESCAPE: core_graphics::event::CGKeyCode = 53;

/// Press and release one bare key (no modifiers) for a spoken command.
/// Gated on Accessibility trust like [`press_cmd_v`].
pub fn press_key(key: keebye_core::voice_command::Key) -> Result<(), PasteError> {
    // SAFETY: FFI to a pure predicate with no arguments; always sound.
    if !unsafe { accessibility_sys::AXIsProcessTrusted() } {
        return Err(PasteError::NotTrusted);
    }
    let code = match key {
        keebye_core::voice_command::Key::Return => KVK_RETURN,
        keebye_core::voice_command::Key::Escape => KVK_ESCAPE,
    };
    let source = CGEventSource::new(CGEventSourceStateID::HIDSystemState)
        .map_err(|()| PasteError::EventCreateFailed)?;
    for down in [true, false] {
        let event = CGEvent::new_keyboard_event(source.clone(), code, down)
            .map_err(|()| PasteError::EventCreateFailed)?;
        // A modifier the user still holds (the hotkey) must not turn Return
        // into Option-Return.
        event.set_flags(CGEventFlags::CGEventFlagNull);
        event.post(CGEventTapLocation::HID);
        sleep(KEY_EVENT_GAP);
    }
    Ok(())
}

/// Synthesize a Command-V keystroke to the HID event stream.
///
/// Gated on Accessibility trust. Posts a Command-flagged key-down, waits
/// [`KEY_EVENT_GAP`], posts a Command-flagged key-up, then waits again.
pub fn press_cmd_v() -> Result<(), PasteError> {
    // SAFETY: FFI to a pure predicate with no arguments; always sound.
    if !unsafe { accessibility_sys::AXIsProcessTrusted() } {
        return Err(PasteError::NotTrusted);
    }

    let source = CGEventSource::new(CGEventSourceStateID::HIDSystemState)
        .map_err(|()| PasteError::EventCreateFailed)?;

    let key_down = CGEvent::new_keyboard_event(source.clone(), KVK_ANSI_V, true)
        .map_err(|()| PasteError::EventCreateFailed)?;
    key_down.set_flags(CGEventFlags::CGEventFlagCommand);
    key_down.post(CGEventTapLocation::HID);
    sleep(KEY_EVENT_GAP);

    let key_up = CGEvent::new_keyboard_event(source, KVK_ANSI_V, false)
        .map_err(|()| PasteError::EventCreateFailed)?;
    key_up.set_flags(CGEventFlags::CGEventFlagCommand);
    key_up.post(CGEventTapLocation::HID);
    sleep(KEY_EVENT_GAP);

    Ok(())
}

/// Type `text` as synthesized Unicode keystrokes (no clipboard involved).
///
/// Uses `CGEventKeyboardSetUnicodeString`, which injects the characters
/// **directly** regardless of the active keyboard layout — so it works with
/// non-QWERTY layouts and reaches paste-hostile targets (terminals over
/// SSH/tmux, some remote/hardened apps) where a Cmd-V paste is dropped. Gated on
/// Accessibility trust like [`press_cmd_v`]. Chunked to stay within the
/// per-event Unicode limit.
pub fn type_text(text: &str) -> Result<(), PasteError> {
    // SAFETY: FFI to a pure predicate with no arguments; always sound.
    if !unsafe { accessibility_sys::AXIsProcessTrusted() } {
        return Err(PasteError::NotTrusted);
    }

    let source = CGEventSource::new(CGEventSourceStateID::HIDSystemState)
        .map_err(|()| PasteError::EventCreateFailed)?;

    let chars: Vec<char> = text.chars().collect();
    for chunk in chars.chunks(TYPE_CHUNK_CHARS) {
        let piece: String = chunk.iter().collect();
        // A single key-down event carrying the Unicode string types it once;
        // keycode 0 is a placeholder (the string, not the keycode, is the input).
        let event = CGEvent::new_keyboard_event(source.clone(), 0, true)
            .map_err(|()| PasteError::EventCreateFailed)?;
        event.set_string(&piece);
        event.post(CGEventTapLocation::HID);
        sleep(TYPE_EVENT_GAP);
    }

    Ok(())
}
