//! Synthetic Cmd-V paste via `CGEventPostToPid`.
//!
//! After [`crate::pasteboard::write_tagged`] stages the transcript, we
//! synthesize a Command-V keystroke so the target app pastes it. The keycode
//! is the *physical* `kVK_ANSI_V` (9), deliberately layout-independent: it is
//! the V-position key regardless of the user's text layout. An app goes by the
//! letter on that key, though. On a layout that moves V, such as Dvorak, it
//! sees another shortcut and pastes nothing, and no message follows because
//! the keys were sent. "Insert by: Typing" works there. The right key is not
//! looked up, because that system call must run on the main thread and crashes
//! the app elsewhere.

use std::thread::sleep;
use std::time::Duration;

use core_graphics::event::{CGEvent, CGEventFlags};
use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};

use super::{access, PasteError};

/// Physical keycode for the V-position key (`kVK_ANSI_V`). Layout-independent.
const KVK_ANSI_V: core_graphics::event::CGKeyCode = 9;
/// Pause between key-down and key-up (and after key-up) so the target app's
/// run loop observes a real keystroke rather than a zero-width flick.
const KEY_EVENT_GAP: Duration = Duration::from_millis(20);

/// UTF-16 units per synthesized keyboard event when typing. `CGEventKeyboardSet-
/// UnicodeString` is unreliable past ~20 UTF-16 units, so chunk conservatively.
const TYPE_CHUNK_UNITS: usize = 16;
/// Pause between typed chunks so the target app's run loop keeps up.
const TYPE_EVENT_GAP: Duration = Duration::from_millis(4);

/// Physical keycode of Return (`kVK_Return`).
const KVK_RETURN: core_graphics::event::CGKeyCode = 36;
/// Physical keycode of Escape (`kVK_Escape`).
const KVK_ESCAPE: core_graphics::event::CGKeyCode = 53;

/// Direct terminal key for the standalone developer probe. The client
/// uses [`press_key_checked`] with the original recording's recipient.
pub fn press_key(key: keebye_core::voice_command::Key) -> Result<(), PasteError> {
    let pid = crate::terminal::front_pid();
    let sent = press_key_checked(key, || {
        let pid = pid?;
        let _area = crate::focus::terminal_area(pid)?;
        (crate::terminal::front_pid() == Some(pid) && !crate::focus::secure_input_active())
            .then_some(pid)
    })?;
    sent.then_some(()).ok_or(PasteError::EventCreateFailed)
}

/// Prepare both events before the last recipient check. A refusal never
/// falls back to the global event stream, even if an app changes mid-key.
pub(crate) fn press_key_checked(
    key: keebye_core::voice_command::Key,
    recipient: impl FnOnce() -> Option<i32>,
) -> Result<bool, PasteError> {
    let target = access::recipient(None).ok_or(PasteError::NotTrusted)?;
    let code = match key {
        keebye_core::voice_command::Key::Return => KVK_RETURN,
        keebye_core::voice_command::Key::Escape => KVK_ESCAPE,
    };
    let source = CGEventSource::new(CGEventSourceStateID::HIDSystemState)
        .map_err(|()| PasteError::EventCreateFailed)?;
    let make_event = |down| {
        let event = CGEvent::new_keyboard_event(source.clone(), code, down)
            .map_err(|()| PasteError::EventCreateFailed)?;
        // A modifier the user still holds (the hotkey) must not turn Return
        // into Option-Return.
        event.set_flags(CGEventFlags::CGEventFlagNull);
        Ok(event)
    };
    let pair = [make_event(true)?, make_event(false)?];
    Ok(post_pair(
        pair,
        || recipient().filter(|pid| *pid == target),
        |pid, event| {
            event.post_to_pid(pid);
            sleep(KEY_EVENT_GAP);
        },
    ))
}

fn post_pair<T>(
    pair: [T; 2],
    recipient: impl FnOnce() -> Option<i32>,
    mut post: impl FnMut(i32, T),
) -> bool {
    let Some(pid) = recipient().filter(|pid| *pid > 0) else {
        return false;
    };
    for event in pair {
        post(pid, event);
    }
    true
}

/// The process that gets the keys, and the app in front when it was chosen.
/// A floating panel gets keys while another app stays in front.
#[derive(Clone, Copy)]
struct Target {
    pid: i32,
    front: Option<i32>,
}

impl Target {
    fn pin(to: Option<i32>) -> Result<Self, PasteError> {
        let front = access::foreground_pid();
        let pid = access::recipient(to).ok_or(PasteError::NotTrusted)?;
        Ok(Self { pid, front })
    }

    fn current(self) -> Result<Option<i32>, PasteError> {
        self.allows(
            access::foreground_pid(),
            crate::focus::secure_input_active(),
        )
    }

    fn allows(self, front: Option<i32>, secure_input: bool) -> Result<Option<i32>, PasteError> {
        if secure_input {
            return Err(PasteError::SecureInput);
        }
        Ok((front == self.front).then_some(self.pid))
    }
}

/// Construct both halves before the final clipboard ownership check. Pair
/// them with the same process even if focus changes mid-key. `to` is the
/// process an insertion chose, or `None` for the front app.
pub(crate) fn prepare_paste(to: Option<i32>) -> impl FnOnce() -> Result<(), PasteError> {
    let pair = command_v_pair(to);
    move || {
        let (target, events) = pair?;
        let pid = target.current()?;
        if !post_pair(
            events,
            || pid,
            |pid, event| {
                event.post_to_pid(pid);
                sleep(KEY_EVENT_GAP);
            },
        ) {
            return Err(PasteError::EventCreateFailed);
        }
        Ok(())
    }
}

fn command_v_pair(to: Option<i32>) -> Result<(Target, [CGEvent; 2]), PasteError> {
    let target = Target::pin(to)?;
    let source = CGEventSource::new(CGEventSourceStateID::Private)
        .map_err(|()| PasteError::EventCreateFailed)?;
    let event = |down| {
        let key = CGEvent::new_keyboard_event(source.clone(), KVK_ANSI_V, down)
            .map_err(|()| PasteError::EventCreateFailed)?;
        key.set_flags(CGEventFlags::CGEventFlagCommand);
        Ok(key)
    };
    Ok((target, [event(true)?, event(false)?]))
}

pub fn press_cmd_v() -> Result<(), PasteError> {
    prepare_paste(None)()
}

/// Type `text` as synthesized Unicode keystrokes (no clipboard involved).
///
/// Uses `CGEventKeyboardSetUnicodeString`, which injects the characters
/// **directly** regardless of the active keyboard layout — so it works with
/// non-QWERTY layouts and reaches paste-hostile targets (terminals over
/// SSH/tmux, some remote/hardened apps) where a Cmd-V paste is dropped. Gated on
/// Accessibility trust like [`press_cmd_v`]. Chunked to stay within the
/// per-event Unicode limit.
pub fn type_text(mut text: &str) -> Result<(), PasteError> {
    type_while(&mut text, None, &|| true).map(|_| ())
}

/// Limit by UTF-16 units. One non-BMP character takes two units and must
/// not be split across events.
fn next_chunk(text: &str) -> (&str, &str) {
    let mut units = 0;
    for (offset, ch) in text.char_indices() {
        units += ch.len_utf16();
        if units > TYPE_CHUNK_UNITS {
            return text.split_at(offset);
        }
    }
    (text, "")
}

/// `text` becomes what is not typed yet. After an error it begins with the
/// piece that failed.
pub(crate) fn type_while(
    text: &mut &str,
    to: Option<i32>,
    ready: &impl Fn() -> bool,
) -> Result<bool, PasteError> {
    let target = Target::pin(to)?;
    let source = CGEventSource::new(CGEventSourceStateID::Private)
        .map_err(|()| PasteError::EventCreateFailed)?;
    while !text.is_empty() {
        let (piece, rest) = next_chunk(text);
        // Clear all flags. In particular a still-held Command/Option must
        // never turn Unicode input into a shortcut in the destination.
        let make = |down| {
            let event = CGEvent::new_keyboard_event(source.clone(), 0, down)
                .map_err(|()| PasteError::EventCreateFailed)?;
            event.set_flags(CGEventFlags::CGEventFlagNull);
            event.set_string(piece);
            Ok(event)
        };
        let pair = [make(true)?, make(false)?];
        if !ready() {
            return Ok(false);
        }
        let pid = target.current()?;
        if !post_pair(pair, || pid, |pid, event| event.post_to_pid(pid)) {
            return Ok(false);
        }
        sleep(TYPE_EVENT_GAP);
        *text = rest;
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_preserves_unicode_without_overfilling_an_event() {
        let input = "123456789012345🙂🎤🎤🎤🎤🎤🎤🎤🎤șț🚀 é";
        let mut rest = input;
        let mut output = String::new();
        while !rest.is_empty() {
            let piece;
            (piece, rest) = next_chunk(rest);
            assert!((1..=16).contains(&piece.encode_utf16().count()));
            output.push_str(piece);
        }
        assert_eq!(output, input);
    }

    #[test]
    fn a_floating_panel_gets_keys_until_the_front_app_or_secure_input_changes() {
        let panel = Target {
            pid: 90,
            front: Some(73),
        };
        assert_eq!(panel.allows(Some(73), false), Ok(Some(90)));
        for front in [Some(90), None] {
            assert_eq!(panel.allows(front, false), Ok(None));
        }
        for front in [Some(73), Some(90), None] {
            assert_eq!(panel.allows(front, true), Err(PasteError::SecureInput));
        }
    }

    #[test]
    fn both_edges_stay_with_the_authorized_process() {
        use std::cell::Cell;
        let front = Cell::new(73);
        let mut events = Vec::new();
        assert!(post_pair(
            [true, false],
            || Some(front.get()),
            |pid, down| {
                events.push((pid, down));
                front.set(91);
            }
        ));
        assert_eq!(events, [(73, true), (73, false)]);
        for pid in [None, Some(0), Some(-1)] {
            assert!(!post_pair(
                [true, false],
                || pid,
                |_, _| panic!("unapproved key")
            ));
        }
    }
}
