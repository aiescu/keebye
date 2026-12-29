//! Physical custom chords and their platform-independent press ownership.
use crate::hotkey::{Cmd, HotkeyMachine, Trigger};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Modifiers {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub meta: bool,
}
impl Modifiers {
    fn bits(self) -> u8 {
        self.ctrl as u8 | (self.alt as u8) << 1 | (self.shift as u8) << 2 | (self.meta as u8) << 3
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Mac,
    Windows,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyCode(usize);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chord {
    pub code: KeyCode,
    pub modifiers: Modifiers,
}
impl KeyCode {
    pub fn parse(code: &str) -> Option<Self> {
        CODES.iter().position(|(s, _, _)| *s == code).map(Self)
    }
    pub fn name(self) -> &'static str {
        CODES[self.0].0
    }
    pub fn mac_keycode(self) -> u16 {
        CODES[self.0].1
    }
    pub fn windows_scan_code(self) -> u16 {
        CODES[self.0].2
    }
}
impl Chord {
    pub fn validate(self, platform: Platform) -> Result<(), String> {
        let bits = self.modifiers.bits();
        let code = self.code.name();
        if bits & 11 == 0 {
            return Err(
                "Use Ctrl, Alt/Option, or Command with a key; Shift alone is not enough".into(),
            );
        }
        let common = (matches!(bits, 1 | 8)
            && matches!(code, "KeyA" | "KeyC" | "KeyV" | "KeyX" | "KeyZ" | "KeyY"))
            || (matches!(bits, 5 | 12) && code == "KeyZ");
        let reserved = match platform {
            Platform::Mac => {
                (bits == 8 && matches!(code, "KeyQ" | "KeyW" | "KeyH" | "KeyM" | "Space"))
                    || (bits == 12 && code == "KeyQ")
                    || (matches!(bits, 1 | 3) && code == "Space")
            }
            Platform::Windows => {
                self.modifiers.meta
                    || (bits == 2 && matches!(code, "F4" | "Space"))
                    || (bits == 5 && code == "Space")
            }
        };
        if common || reserved {
            return Err("That shortcut is reserved; choose another combination".into());
        }
        Ok(())
    }
    pub fn id(self) -> String {
        let mut parts = vec!["Custom".to_string()];
        let mut keys = Vec::new();
        for (enabled, label) in [
            (self.modifiers.ctrl, "Ctrl"),
            (self.modifiers.alt, "Alt"),
            (self.modifiers.shift, "Shift"),
            (self.modifiers.meta, "Meta"),
        ] {
            if enabled {
                keys.push(label);
            }
        }
        keys.push(self.code.name());
        parts.push(keys.join("+"));
        parts.join(":")
    }
}

// (DOM physical code, macOS virtual keycode, Windows non-extended set-1 scan code).
const CODES: &[(&str, u16, u16)] = &[
    ("KeyA", 0, 30),
    ("KeyB", 11, 48),
    ("KeyC", 8, 46),
    ("KeyD", 2, 32),
    ("KeyE", 14, 18),
    ("KeyF", 3, 33),
    ("KeyG", 5, 34),
    ("KeyH", 4, 35),
    ("KeyI", 34, 23),
    ("KeyJ", 38, 36),
    ("KeyK", 40, 37),
    ("KeyL", 37, 38),
    ("KeyM", 46, 50),
    ("KeyN", 45, 49),
    ("KeyO", 31, 24),
    ("KeyP", 35, 25),
    ("KeyQ", 12, 16),
    ("KeyR", 15, 19),
    ("KeyS", 1, 31),
    ("KeyT", 17, 20),
    ("KeyU", 32, 22),
    ("KeyV", 9, 47),
    ("KeyW", 13, 17),
    ("KeyX", 7, 45),
    ("KeyY", 16, 21),
    ("KeyZ", 6, 44),
    ("Digit0", 29, 11),
    ("Digit1", 18, 2),
    ("Digit2", 19, 3),
    ("Digit3", 20, 4),
    ("Digit4", 21, 5),
    ("Digit5", 23, 6),
    ("Digit6", 22, 7),
    ("Digit7", 26, 8),
    ("Digit8", 28, 9),
    ("Digit9", 25, 10),
    ("F1", 122, 59),
    ("F2", 120, 60),
    ("F3", 99, 61),
    ("F4", 118, 62),
    ("F5", 96, 63),
    ("F6", 97, 64),
    ("F7", 98, 65),
    ("F8", 100, 66),
    ("F9", 101, 67),
    ("F10", 109, 68),
    ("F11", 103, 87),
    ("F12", 111, 88),
    ("Space", 49, 57),
];

#[derive(Clone, Copy, Debug)]
pub struct KeyEvent {
    pub down: bool,
    pub repeat: bool,
    pub modifiers: Modifiers,
    pub alt_graph: bool,
    pub now_ms: u64,
}
/// Who has the current physical press. Decided once, when the key goes down:
/// its repeats and its release go the same way, so no app sees half a press.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Held {
    Up,
    /// The app in front has it.
    Passed,
    /// Keebye has it.
    Owned,
}
/// Notices that Windows has removed the keyboard hook. Windows does that to a
/// hook that answers too late, and it tells nobody. A hook that works is left
/// alone: a fresh one would come before those of other programs, such as a
/// remote desktop that takes the Windows key for itself.
#[derive(Default)]
pub struct HookWatch {
    /// The hook was not called since the last look.
    quiet: bool,
    /// Windows saw a key that the hook was not called for.
    missed: bool,
}
impl HookWatch {
    pub fn called(&mut self) {
        self.quiet = false;
    }
    /// Look whether to put in a fresh hook now. `pressed` says that Windows saw a
    /// modifier key go down since the last look. Never during a press, because the
    /// fresh hook would not know the release. A recording can go on meanwhile if
    /// the key is up. If its press is still Keebye's, the release may be lost, and
    /// the next tap would then discard a tap recording.
    pub fn may_renew(
        &mut self,
        pressed: bool,
        key_down: bool,
        recording: bool,
        held: Held,
    ) -> bool {
        let quiet = std::mem::replace(&mut self.quiet, true);
        self.missed = quiet && (self.missed || pressed);
        self.missed && !key_down && !(recording && held == Held::Owned)
    }
}
/// Called only for the chord's physical terminal key; adapters pass all other keys through.
pub struct ChordMachine {
    chord: Chord,
    machine: HotkeyMachine,
    held: Held,
    refused: bool,
}
impl ChordMachine {
    pub fn new(chord: Chord, already_down: bool) -> Self {
        Self {
            chord,
            machine: HotkeyMachine::for_chord(),
            held: if already_down { Held::Passed } else { Held::Up },
            refused: false,
        }
    }
    /// Hold or tap, from the next gesture on (see [`HotkeyMachine::set_trigger`]).
    /// A chord ends in an ordinary key, so a press of it is never a shortcut
    /// for something else and needs no `other_key`.
    pub fn set_trigger(&mut self, trigger: Trigger) {
        self.machine.set_trigger(trigger);
    }
    pub fn key_event(
        &mut self,
        event: KeyEvent,
        armed: impl Fn(bool) -> bool,
        mut emit: impl FnMut(Cmd) -> bool,
    ) -> bool {
        // External cancellation or failed capture clears toggle state, but an
        // accepted physical press keeps ownership through its eventual release.
        if self.machine.is_active() && !armed(true) {
            self.machine.escape();
        }
        if event.down {
            if self.held != Held::Up {
                return self.held == Held::Owned;
            }
            self.held = Held::Passed;
            if event.repeat || event.alt_graph || event.modifiers != self.chord.modifiers {
                return false;
            }
            if !self.machine.is_active() && !armed(false) {
                self.refused = true;
                return false;
            }
            let cmd = self.machine.key_down(event.now_ms);
            if cmd != Cmd::None && !emit(cmd) {
                self.refused = true;
                self.machine.escape();
                return false;
            }
            self.held = Held::Owned;
            true
        } else {
            let owned = self.held == Held::Owned;
            self.held = Held::Up;
            if !owned {
                return false;
            }
            let cmd = self.machine.key_up(event.now_ms);
            if cmd != Cmd::None {
                emit(cmd);
            }
            true
        }
    }
    /// Whether the last press of the chord could not start a dictation, once.
    /// It is never a shortcut for something else, so there is no need to wait
    /// for the release as [`crate::hotkey::Note::Refused`] does.
    pub fn take_refused(&mut self) -> bool {
        std::mem::take(&mut self.refused)
    }
    pub fn cancel(&mut self, mut emit: impl FnMut(Cmd) -> bool) -> bool {
        let cmd = self.machine.escape();
        if cmd != Cmd::None {
            emit(cmd);
            true
        } else {
            false
        }
    }
    /// The listener was off and can have missed the release. A key that is up
    /// again owns nothing, or its next press would be taken for a repeat.
    pub fn resync(&mut self) {
        self.held = Held::Up;
    }
    /// The key is up and nobody saw it go (see [`HotkeyMachine::missed_up`]).
    pub fn missed_up(&mut self, at_ms: u64, now_ms: u64, mut emit: impl FnMut(Cmd) -> bool) {
        self.resync();
        let cmd = self.machine.missed_up(at_ms, now_ms);
        if cmd != Cmd::None {
            emit(cmd);
        }
    }
    /// The physical key can be up while a tap recording is still active.
    pub fn cap_deadline_ms(&self) -> Option<u64> {
        self.machine.cap_deadline_ms()
    }
    pub fn tick(&mut self, now_ms: u64, mut emit: impl FnMut(Cmd) -> bool) {
        let cmd = self.machine.tick(now_ms);
        if cmd != Cmd::None {
            emit(cmd);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn chord(code: &str, bits: u8) -> Chord {
        Chord {
            code: KeyCode::parse(code).unwrap(),
            modifiers: Modifiers {
                ctrl: bits & 1 != 0,
                alt: bits & 2 != 0,
                shift: bits & 4 != 0,
                meta: bits & 8 != 0,
            },
        }
    }
    fn event(down: bool, now_ms: u64) -> KeyEvent {
        KeyEvent {
            down,
            now_ms,
            repeat: false,
            modifiers: chord("KeyK", 5).modifiers,
            alt_graph: false,
        }
    }
    #[test]
    fn accepted_press_owns_repeats_and_release_after_modifier_release_or_cancel() {
        let mut m = ChordMachine::new(chord("KeyK", 5), false);
        let mut cmds = Vec::new();
        assert!(m.key_event(
            event(true, 0),
            |_| true,
            |c| {
                cmds.push(c);
                true
            }
        ));
        let mut repeat = event(true, 500);
        repeat.repeat = true;
        assert!(m.key_event(repeat, |_| true, |_| panic!("repeat must not emit")));
        let mut up = event(false, 600);
        up.modifiers = Modifiers::default();
        assert!(m.key_event(
            up,
            |_| true,
            |c| {
                cmds.push(c);
                true
            }
        ));
        assert_eq!(cmds, vec![Cmd::StartRecording, Cmd::StopAndInsert]);
        assert!(m.key_event(event(true, 1000), |_| true, |_| true));
        assert!(m.cancel(|c| {
            assert_eq!(c, Cmd::Cancel);
            true
        }));
        assert!(m.key_event(repeat, |_| false, |_| panic!("cancelled repeat")));
        assert!(m.key_event(
            event(false, 1600),
            |_| false,
            |_| panic!("cancelled release")
        ));
    }
    #[test]
    fn a_hook_is_renewed_only_when_it_missed_a_key_and_nothing_depends_on_it() {
        let mut watch = HookWatch::default();
        // The first press can be older than the hook, and nobody typed later.
        assert!(!watch.may_renew(true, false, false, Held::Up));
        assert!(!watch.may_renew(false, false, false, Held::Up));
        // Windows saw a key that the hook was not called for. That is not
        // forgotten while a key is down or a recording waits for its release.
        assert!(!watch.may_renew(true, true, false, Held::Up));
        assert!(!watch.may_renew(false, false, true, Held::Owned));
        // A recording that goes on with the key up needs the next press.
        assert!(watch.may_renew(false, false, true, Held::Up));
        // Without a recording, a missed release is no reason to wait.
        assert!(watch.may_renew(false, false, false, Held::Owned));
        // There was no new hook to be had, so try again.
        assert!(watch.may_renew(false, false, false, Held::Up));
        // It is called after all.
        watch.called();
        assert!(!watch.may_renew(true, false, false, Held::Up));
        assert!(!watch.may_renew(false, false, false, Held::Up));
        assert!(watch.may_renew(true, false, false, Held::Up));
    }
    #[test]
    fn a_missed_release_does_not_swallow_the_next_press() {
        let mut m = ChordMachine::new(chord("KeyK", 5), false);
        let press = |m: &mut ChordMachine, event| {
            let mut sent = Cmd::None;
            let owned = m.key_event(
                event,
                |_| true,
                |cmd| {
                    sent = cmd;
                    true
                },
            );
            (owned, sent)
        };
        assert_eq!(press(&mut m, event(true, 0)), (true, Cmd::StartRecording));
        // macOS paused the listener, and the key came up meanwhile.
        let mut sent = Vec::new();
        m.missed_up(600, 800, |cmd| {
            sent.push(cmd);
            true
        });
        assert_eq!(sent, [Cmd::StopAndInsert]);
        assert_eq!(press(&mut m, event(true, 900)), (true, Cmd::StartRecording));
        assert!(m.cancel(|_| true));
        m.resync();
        // A plain K is ordinary typing.
        let mut letter = event(true, 1500);
        letter.modifiers = Modifiers::default();
        assert_eq!(press(&mut m, letter), (false, Cmd::None));
    }
    #[test]
    fn disarmed_mismatched_altgr_and_rejected_presses_pass_without_latching() {
        for mode in 0..4 {
            let mut m = ChordMachine::new(chord("KeyK", 5), false);
            let mut down = event(true, 0);
            if mode == 1 {
                down.modifiers.alt = true;
            }
            if mode == 2 {
                down.alt_graph = true;
            }
            assert!(!m.key_event(down, |_| mode != 0, |_| mode != 3));
            // The chord itself is never a shortcut for something else, so it
            // is told at once. A press with other modifiers is not the chord.
            assert_eq!(m.take_refused(), mode == 0 || mode == 3, "{mode}");
            assert!(!m.take_refused(), "once");
            let mut repeat = event(true, 1000);
            repeat.repeat = true;
            assert!(!m.key_event(repeat, |_| true, |_| panic!("must wait for release")));
            assert!(!m.key_event(event(false, 1100), |_| true, |_| panic!("unowned up")));
            assert!(m.key_event(event(true, 1200), |_| true, |_| true));
        }
    }
    #[test]
    fn custom_shortcut_deadline_covers_missing_release_and_tap_recording() {
        for trigger in [Trigger::Hold, Trigger::Tap] {
            let mut key = ChordMachine::new(chord("KeyK", 5), false);
            key.set_trigger(trigger);
            assert_eq!(key.cap_deadline_ms(), None);
            assert!(key.key_event(event(true, 900), |_| true, |_| true));
            if trigger == Trigger::Tap {
                assert!(key.key_event(event(false, 950), |_| true, |_| panic!("still recording")));
            }
            assert_eq!(key.cap_deadline_ms(), Some(300_901));
            let mut commands = Vec::new();
            for now in [300_900, 300_901, 300_902] {
                key.tick(now, |cmd| {
                    commands.push(cmd);
                    true
                });
            }
            assert_eq!(commands, [Cmd::StopAndInsert]);
            assert_eq!(key.cap_deadline_ms(), None);
        }
    }

    #[test]
    fn toggle_cap_and_fresh_tap_on_already_held_key_preserve_ownership() {
        let mut m = ChordMachine::new(chord("KeyK", 5), true);
        assert!(!m.key_event(
            event(true, 0),
            |_| true,
            |_| panic!("held during installation")
        ));
        assert!(!m.key_event(event(false, 100), |_| true, |_| true));
        let mut cmds = Vec::new();
        for e in [
            event(true, 1000),
            event(false, 1100),
            event(true, 2000),
            event(false, 2100),
        ] {
            assert!(m.key_event(
                e,
                |_| true,
                |c| {
                    cmds.push(c);
                    true
                }
            ));
        }
        assert_eq!(cmds, vec![Cmd::StartRecording, Cmd::StopAndInsert]);
        assert!(m.key_event(event(true, 3000), |_| true, |_| true));
        m.tick(303001, |c| {
            assert_eq!(c, Cmd::StopAndInsert);
            true
        });
        assert!(m.key_event(event(true, 303002), |_| false, |_| panic!("cap repeat")));
        assert!(m.key_event(event(false, 303003), |_| false, |_| panic!("cap release")));
    }
    #[test]
    fn a_chord_under_the_tap_trigger_starts_on_one_press_and_inserts_on_the_next() {
        let mut m = ChordMachine::new(chord("KeyK", 5), false);
        m.set_trigger(Trigger::Tap);
        let mut cmds = Vec::new();
        // Held for a second: still only a start, and every event is owned.
        for e in [
            event(true, 0),
            event(false, 1000),
            event(true, 5000),
            event(false, 5100),
        ] {
            assert!(m.key_event(
                e,
                |_| true,
                |c| {
                    cmds.push(c);
                    true
                }
            ));
        }
        assert_eq!(cmds, vec![Cmd::StartRecording, Cmd::StopAndInsert]);
    }
    #[test]
    fn validation_blocks_reserved_chords_but_allows_ordinary_custom_choices() {
        for platform in [Platform::Mac, Platform::Windows] {
            for (key, bits) in [
                ("KeyK", 0),
                ("KeyK", 4),
                ("KeyC", 1),
                ("KeyV", 8),
                ("KeyZ", 5),
                ("KeyZ", 12),
            ] {
                assert!(
                    chord(key, bits).validate(platform).is_err(),
                    "{key} {bits} {platform:?}"
                );
            }
            assert!(chord("KeyK", 5).validate(platform).is_ok());
        }
        for (key, bits) in [
            ("KeyQ", 8),
            ("KeyW", 8),
            ("KeyH", 8),
            ("KeyM", 8),
            ("Space", 8),
            ("KeyQ", 12),
            ("Space", 1),
            ("Space", 3),
        ] {
            assert!(chord(key, bits).validate(Platform::Mac).is_err());
        }
        for (key, bits) in [("F4", 2), ("Space", 2), ("KeyK", 8), ("Space", 5)] {
            assert!(chord(key, bits).validate(Platform::Windows).is_err());
        }
        assert_eq!(chord("KeyK", 5).id(), "Custom:Ctrl+Shift+KeyK");
    }
    #[test]
    fn physical_codes_are_allowlisted_and_distinct_on_both_platforms() {
        for bad in [
            "Escape",
            "Tab",
            "Enter",
            "Delete",
            "KeyÄ",
            "a",
            "F13",
            "ControlLeft",
            "Numpad1",
        ] {
            assert!(KeyCode::parse(bad).is_none());
        }
        assert_eq!(KeyCode::parse("KeyK").unwrap().mac_keycode(), 40);
        assert_eq!(KeyCode::parse("KeyK").unwrap().windows_scan_code(), 0x25);
        assert_eq!(KeyCode::parse("Space").unwrap().mac_keycode(), 49);
        for map in [KeyCode::mac_keycode, KeyCode::windows_scan_code] {
            let values: std::collections::HashSet<_> =
                (0..CODES.len()).map(|i| map(KeyCode(i))).collect();
            assert_eq!(values.len(), 49);
        }
    }
}
