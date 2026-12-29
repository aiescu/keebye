//! The hotkey state machine: key events in, recording commands out.
//!
//! Two ways of working the one key, chosen by the `dictation_mode` setting
//! ([`Trigger`]).
//!
//! **Hold** (the default): press starts recording, release inserts. A press
//! shorter than [`HOLD_THRESHOLD`] instead leaves the recording running, and
//! the next press-and-release ends it. A short press during which another key
//! went down was a shortcut, such as Command-C, and its release cancels the
//! recording. A longer hold inserts all the same. If a modified press turns
//! into a keyboard shortcut, cancel the accidental start. A shortcut during a
//! modified toggle must never submit a partially spoken request.
//!
//! **Tap**: one tap starts recording, the next tap inserts. A tap is the key
//! going down and up with nothing else in between. That matters because the
//! hotkey is usually a modifier: while a recording runs, Command-C must copy,
//! not end the dictation. So a second press that turns into a shortcut
//! ([`HotkeyMachine::other_key`], told of every other key and mouse button
//! that goes down) is not a tap and changes nothing. A *first* press that
//! turns into a shortcut was never meant as dictation, and the recording it
//! started is cancelled.
//!
//! The platform taps cannot see everything a modifier is held for (a
//! trackpad gesture, a drag that began earlier, a window that hides its
//! events). So the first press must also be short: held longer than
//! [`TAP_MAX_HOLD`], its release cancels the recording instead of leaving it
//! running with the key up, where nothing but a second tap would end it. The
//! tap that ends a recording may be as long as it likes; ending is what the
//! user is there to do.
//!
//! In both, Escape cancels and [`MAX_UTTERANCE`] ends a recording that was
//! left running.
//!
//! A change of trigger takes effect at the next press from idle. A recording
//! in flight ends by the rules it started under, so switching the setting
//! can neither strand it nor end it early.
//!
//! The machine knows nothing about time sources or platforms; the two
//! platform taps feed it and forward what it returns.

use std::time::Duration;

pub const HOLD_THRESHOLD: Duration = Duration::from_millis(400);
/// The longest the first press of a tap recording may be held and still be a
/// tap. A deliberate tap on a key lasts 50 to 250 ms and a slow one stays
/// under half a second; a modifier held for a shortcut the taps cannot see,
/// or held while deciding, is longer. 600 ms sits between the two, so a slow
/// tap still starts and an unseen chord does not leave the microphone open.
pub const TAP_MAX_HOLD: Duration = Duration::from_millis(600);
/// The longest recording: five minutes. The capture buffer holds that plus
/// the pre-roll and the tail (`ring::DEFAULT_CAPACITY`), so a recording that
/// reaches the cap is inserted whole, not thrown away.
pub const MAX_UTTERANCE: Duration = Duration::from_secs(300);

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Cmd {
    StartRecording,
    StopAndInsert,
    Cancel,
    None,
}

/// Something the machine noticed that is not a command but that whoever
/// keeps the recording wants to know ([`HotkeyMachine::take_note`]).
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Note {
    /// The hotkey was used as a modifier: another key or a mouse button went
    /// down while it was held. Under either trigger. A recording made around
    /// a shortcut is not a failed dictation, and says nothing when it ends
    /// with no words.
    Chord,
    /// Under the tap trigger, the hotkey went down during a recording: the
    /// press that ends it, unless a [`Note::Chord`] follows. The audio from
    /// here on is a key click, not speech.
    StopPress,
    /// The key was worked as if to dictate, but the press was not Keebye's to
    /// take ([`HotkeyMachine::pass`]) or its start was refused. Told on the
    /// release, when it is certain that it was no shortcut of another app.
    Refused,
}

/// How the hotkey is worked (the `dictation_mode` setting).
#[derive(Debug, PartialEq, Eq, Clone, Copy, Default)]
pub enum Trigger {
    /// Hold to talk, release to insert.
    #[default]
    Hold,
    /// Tap to start, tap again to insert.
    Tap,
}

impl Trigger {
    /// The trigger for a `dictation_mode` value. Anything but `"tap"` is
    /// hold, so an unknown value keeps the behavior people already know.
    pub fn parse(setting: &str) -> Self {
        if setting == "tap" {
            Trigger::Tap
        } else {
            Trigger::Hold
        }
    }
}

#[derive(Debug, PartialEq, Clone, Copy)]
enum Mode {
    Idle,
    // Hold trigger.
    PressedUndecided {
        modified: bool,
        /// Another key went down during this press.
        chorded: bool,
    },
    Toggled {
        modified: bool,
    },
    ToggleEnding {
        modified: bool,
        ending_modified: bool,
    },
    // Tap trigger.
    /// The tap that started the recording is still down.
    TapStarting,
    /// Recording, key up.
    TapOn,
    /// Recording, key down again: a tap ends it, a shortcut does not.
    TapEnding,
}

pub struct HotkeyMachine {
    mode: Mode,
    pressed_at_ms: u64,
    started_at_ms: u64,
    /// The trigger the gesture in flight started under.
    trigger: Trigger,
    /// The trigger the next gesture will start under.
    wanted: Trigger,
    /// What the last event gave to tell, until it is taken.
    note: Option<Note>,
    /// Whether [`TAP_MAX_HOLD`] applies (see [`HotkeyMachine::for_chord`]).
    tap_limit: bool,
    /// When the key went down in a press that is not Keebye's, as long as
    /// nothing else was pressed with it.
    passed_at_ms: Option<u64>,
}

impl Default for HotkeyMachine {
    fn default() -> Self {
        Self::new()
    }
}

impl HotkeyMachine {
    pub fn new() -> Self {
        HotkeyMachine {
            mode: Mode::Idle,
            pressed_at_ms: 0,
            started_at_ms: 0,
            trigger: Trigger::Hold,
            wanted: Trigger::Hold,
            note: None,
            tap_limit: true,
            passed_at_ms: None,
        }
    }

    /// A machine for a hotkey that is a whole chord ending in an ordinary
    /// key (`custom_hotkey`). Such a press is never a modifier held for
    /// something else, so its first tap may be as long as it likes.
    pub fn for_chord() -> Self {
        HotkeyMachine {
            tap_limit: false,
            ..Self::new()
        }
    }

    /// What the event just fed in gave to tell besides its command, once.
    /// The platform taps ask after every key and mouse event.
    pub fn take_note(&mut self) -> Option<Note> {
        self.note.take()
    }

    /// Choose how the key is worked from the next gesture on. A gesture in
    /// flight keeps the trigger it started with.
    pub fn set_trigger(&mut self, trigger: Trigger) {
        self.wanted = trigger;
    }

    /// True while a recording gesture is in progress (held or toggled on).
    pub fn is_active(&self) -> bool {
        self.mode != Mode::Idle
    }

    /// True while the hotkey itself is down inside a gesture. Another key or
    /// a mouse button going down now means the hotkey is being used as a
    /// modifier, under either trigger.
    pub fn is_held(&self) -> bool {
        matches!(
            self.mode,
            Mode::PressedUndecided { .. }
                | Mode::ToggleEnding { .. }
                | Mode::TapStarting
                | Mode::TapEnding
        )
    }

    /// The key went down between gestures and the app in front has it, since
    /// Keebye cannot dictate now. `modified` as in [`Self::preset_down`].
    pub fn pass(&mut self, now_ms: u64, modified: bool) {
        self.passed_at_ms = (!modified).then_some(now_ms);
    }

    /// The release of such a press. [`Self::key_up`] sees to it as well, for a
    /// start that was refused.
    pub fn passed_up(&mut self, now_ms: u64) {
        let Some(pressed) = self.passed_at_ms.take() else {
            return;
        };
        let held = now_ms.saturating_sub(pressed);
        let meant = match self.wanted {
            Trigger::Hold => held >= HOLD_THRESHOLD.as_millis() as u64,
            Trigger::Tap => held <= TAP_MAX_HOLD.as_millis() as u64,
        };
        if meant {
            self.note = Some(Note::Refused);
        }
    }

    /// The start that the last press asked for was refused.
    pub fn refuse(&mut self) {
        self.mode = Mode::Idle;
        self.passed_at_ms = Some(self.pressed_at_ms);
    }

    pub fn key_down(&mut self, now_ms: u64) -> Cmd {
        self.preset_down(now_ms, false)
    }

    /// Begin a preset press without waiting for a chord timeout. Only
    /// modifiers held before this press count, even if the key repeats.
    pub fn preset_down(&mut self, now_ms: u64, modified: bool) -> Cmd {
        match self.mode {
            Mode::Idle => {
                self.trigger = self.wanted;
                self.mode = match self.trigger {
                    Trigger::Hold => Mode::PressedUndecided {
                        modified,
                        chorded: false,
                    },
                    Trigger::Tap => Mode::TapStarting,
                };
                self.pressed_at_ms = now_ms;
                self.started_at_ms = now_ms;
                self.passed_at_ms = None;
                Cmd::StartRecording
            }
            Mode::Toggled { modified: started } => {
                self.mode = Mode::ToggleEnding {
                    modified: started,
                    ending_modified: modified,
                };
                Cmd::None
            }
            Mode::TapOn => {
                self.mode = Mode::TapEnding;
                self.note = Some(Note::StopPress);
                Cmd::None
            }
            // Already down: a repeat, or a press whose release was missed.
            Mode::PressedUndecided { .. }
            | Mode::ToggleEnding { .. }
            | Mode::TapStarting
            | Mode::TapEnding => Cmd::None,
        }
    }

    pub fn key_up(&mut self, now_ms: u64) -> Cmd {
        self.passed_up(now_ms);
        match self.mode {
            Mode::PressedUndecided { modified, chorded } => {
                if now_ms.saturating_sub(self.pressed_at_ms) >= HOLD_THRESHOLD.as_millis() as u64 {
                    self.mode = Mode::Idle;
                    Cmd::StopAndInsert
                } else if chorded {
                    // A quick shortcut, not a quick tap.
                    self.mode = Mode::Idle;
                    Cmd::Cancel
                } else {
                    self.mode = Mode::Toggled { modified };
                    Cmd::None
                }
            }
            // Held too long to be a tap: a chord nobody told us about. Its
            // recording is cancelled, not left running with the key up.
            Mode::TapStarting
                if self.tap_limit
                    && now_ms.saturating_sub(self.pressed_at_ms)
                        > TAP_MAX_HOLD.as_millis() as u64 =>
            {
                self.mode = Mode::Idle;
                Cmd::Cancel
            }
            // The first tap is complete; the recording goes on with the key up.
            Mode::TapStarting => {
                self.mode = Mode::TapOn;
                Cmd::None
            }
            Mode::TapEnding | Mode::ToggleEnding { .. } => {
                self.mode = Mode::Idle;
                Cmd::StopAndInsert
            }
            _ => Cmd::None,
        }
    }

    /// The key is up and nobody saw it go. `at_ms` is when that seems to have
    /// been, which cannot be before the press. A press under way ends as at a
    /// release. Only a first tap is never cancelled for its length: that is a
    /// guess here, and the person may be speaking.
    pub fn missed_up(&mut self, at_ms: u64, now_ms: u64) -> Cmd {
        if self.mode == Mode::TapStarting {
            self.mode = Mode::TapOn;
            Cmd::None
        } else if self.is_held() {
            self.key_up(if at_ms < self.pressed_at_ms {
                now_ms
            } else {
                at_ms
            })
        } else {
            Cmd::None
        }
    }

    /// Another key, button or wheel event turned the press into a shortcut.
    /// For taps and modified holds, cancel an accidental start or leave the
    /// current recording running. A plain hold goes on, since it may yet be a
    /// long one, but a quick release now cancels it.
    pub fn other_key(&mut self) -> Cmd {
        self.passed_at_ms = None;
        if self.is_held() {
            self.note = Some(Note::Chord);
        }
        match self.mode {
            Mode::TapStarting | Mode::PressedUndecided { modified: true, .. } => {
                self.mode = Mode::Idle;
                Cmd::Cancel
            }
            Mode::PressedUndecided { modified, .. } => {
                self.mode = Mode::PressedUndecided {
                    modified,
                    chorded: true,
                };
                Cmd::None
            }
            Mode::ToggleEnding {
                modified,
                ending_modified,
            } if modified || ending_modified => {
                self.mode = Mode::Toggled { modified };
                Cmd::None
            }
            Mode::TapEnding => {
                self.mode = Mode::TapOn;
                Cmd::None
            }
            _ => Cmd::None,
        }
    }

    pub fn escape(&mut self) -> Cmd {
        match self.mode {
            Mode::Idle => Cmd::None,
            _ => {
                self.mode = Mode::Idle;
                Cmd::Cancel
            }
        }
    }

    /// First millisecond past the limit, on the same clock as key_down.
    /// Held keys and toggled recordings share one deadline from the first press.
    pub fn cap_deadline_ms(&self) -> Option<u64> {
        self.is_active().then(|| {
            self.started_at_ms
                .saturating_add(MAX_UTTERANCE.as_millis() as u64 + 1)
        })
    }

    pub fn tick(&mut self, now_ms: u64) -> Cmd {
        if self.cap_deadline_ms().is_some_and(|at| now_ms >= at) {
            self.mode = Mode::Idle;
            Cmd::StopAndInsert
        } else {
            Cmd::None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hold_starts_immediately_and_release_inserts() {
        let mut m = HotkeyMachine::new();
        assert_eq!(m.key_down(0), Cmd::StartRecording);
        assert_eq!(m.key_up(500), Cmd::StopAndInsert); // ≥400ms → hold semantics
    }

    #[test]
    fn quick_tap_enters_toggle_and_second_tap_stops() {
        let mut m = HotkeyMachine::new();
        assert_eq!(m.key_down(0), Cmd::StartRecording);
        assert_eq!(m.key_up(200), Cmd::None); // <400ms → toggle stays on
        assert_eq!(m.key_down(1_000), Cmd::None); // second press
        assert_eq!(m.key_up(1_100), Cmd::StopAndInsert); // second tap ends toggle
    }

    #[test]
    fn escape_cancels_any_active_mode() {
        let mut m = HotkeyMachine::new();
        m.key_down(0);
        m.key_up(200); // toggled
        assert_eq!(m.escape(), Cmd::Cancel);
        assert_eq!(m.escape(), Cmd::None); // idle → no-op
    }

    #[test]
    fn deadline_is_only_armed_for_an_active_recording_and_survives_repeat() {
        for trigger in [Trigger::Hold, Trigger::Tap] {
            let mut key = HotkeyMachine::new();
            key.set_trigger(trigger);
            assert_eq!(key.cap_deadline_ms(), None);
            assert_eq!(key.preset_down(500, true), Cmd::StartRecording);
            assert_eq!(key.cap_deadline_ms(), Some(300_501));
            assert_eq!(key.key_down(550), Cmd::None);
            assert_eq!(key.key_up(600), Cmd::None);
            assert_eq!(key.key_down(295_000), Cmd::None);
            assert_eq!(key.cap_deadline_ms(), Some(300_501));
            assert_eq!(key.tick(300_500), Cmd::None);
            assert_eq!(key.tick(300_501), Cmd::StopAndInsert);
            assert_eq!(key.cap_deadline_ms(), None);
            assert_eq!(key.key_up(300_550), Cmd::None);
            assert_eq!(key.key_down(300_600), Cmd::StartRecording);
            assert_eq!(key.cap_deadline_ms(), Some(600_601));
            assert_eq!(key.escape(), Cmd::Cancel);
            assert_eq!(key.cap_deadline_ms(), None);
        }
    }

    #[test]
    fn five_minute_cap_auto_stops() {
        let mut m = HotkeyMachine::new();
        m.key_down(0);
        m.key_up(200); // toggled
        assert_eq!(m.tick(299_999), Cmd::None);
        assert_eq!(m.tick(300_001), Cmd::StopAndInsert);
    }

    #[test]
    fn five_minute_cap_auto_stops_mid_hold() {
        let mut m = HotkeyMachine::new();
        assert_eq!(m.key_down(0), Cmd::StartRecording); // held, no key_up
        assert_eq!(m.tick(300_001), Cmd::StopAndInsert); // cap fires mid-hold
        assert_eq!(m.key_up(300_100), Cmd::None); // late release is a no-op
    }

    // -- hold is unchanged by what the tap trigger added --------------------

    #[test]
    fn hold_ignores_other_keys() {
        let mut m = HotkeyMachine::new();
        m.set_trigger(Trigger::Hold);
        assert_eq!(m.key_down(0), Cmd::StartRecording);
        assert_eq!(m.other_key(), Cmd::None); // held with another key: still recording
        assert_eq!(m.key_up(500), Cmd::StopAndInsert);

        m.key_down(1_000);
        m.key_up(1_100); // toggled on
        assert_eq!(m.other_key(), Cmd::None);
        m.key_down(2_000);
        assert_eq!(m.other_key(), Cmd::None);
        assert_eq!(m.key_up(2_100), Cmd::StopAndInsert);
    }

    #[test]
    fn a_quick_shortcut_on_a_plain_hold_never_leaves_the_recording_running() {
        // Command-C with Command as the hotkey, over before it can be a hold.
        for keys in 1..=2 {
            let mut m = HotkeyMachine::new();
            assert_eq!(m.key_down(0), Cmd::StartRecording);
            for _ in 0..keys {
                assert_eq!(m.other_key(), Cmd::None); // it may still become a hold
                assert_eq!(m.take_note(), Some(Note::Chord));
            }
            assert_eq!(m.key_down(100), Cmd::None); // a repeat forgets nothing
            assert_eq!(m.key_up(399), Cmd::Cancel);
            assert!(!m.is_active());
            assert_eq!(m.tick(300_001), Cmd::None);
            // The next short press has nothing to do with it and still toggles.
            assert_eq!(m.key_down(310_000), Cmd::StartRecording);
            assert_eq!(m.key_up(310_150), Cmd::None);
            assert!(m.is_active());
            assert_eq!(m.key_down(311_000), Cmd::None);
            assert_eq!(m.key_up(311_100), Cmd::StopAndInsert);
        }
    }

    #[test]
    fn a_shortcut_during_a_long_hold_still_inserts_on_release() {
        let mut m = HotkeyMachine::new();
        assert_eq!(m.key_down(0), Cmd::StartRecording);
        assert_eq!(m.other_key(), Cmd::None);
        assert_eq!(
            m.key_up(HOLD_THRESHOLD.as_millis() as u64),
            Cmd::StopAndInsert
        );
    }

    #[test]
    fn a_release_that_was_missed_ends_a_hold_and_keeps_its_words() {
        for modified in [false, true] {
            let mut m = HotkeyMachine::new();
            assert_eq!(m.preset_down(1_000, modified), Cmd::StartRecording);
            // Up since 9,000, and noticed a second later.
            assert_eq!(m.missed_up(9_000, 10_000), Cmd::StopAndInsert);
            assert!(!m.is_active());
            assert_eq!(m.missed_up(9_000, 10_000), Cmd::None);
            // The time of another key. This one is up since some time later.
            assert_eq!(m.preset_down(20_000, modified), Cmd::StartRecording);
            assert_eq!(m.missed_up(3_000, 29_000), Cmd::StopAndInsert);
        }
    }

    #[test]
    fn a_missed_release_leaves_a_recording_that_goes_on_by_itself() {
        // A quick tap under the hold trigger, and the first tap under the other.
        for trigger in [Trigger::Hold, Trigger::Tap] {
            let mut m = HotkeyMachine::new();
            m.set_trigger(trigger);
            assert_eq!(m.key_down(1_000), Cmd::StartRecording);
            assert_eq!(m.missed_up(1_150, 2_600), Cmd::None);
            assert!(m.is_active() && !m.is_held());
            // The key is up now, so there is nothing more to miss.
            assert_eq!(m.missed_up(50_000, 50_000), Cmd::None);
            // The press that ends it, with its release missed as well.
            assert_eq!(m.key_down(60_000), Cmd::None);
            assert_eq!(m.missed_up(60_100, 61_500), Cmd::StopAndInsert);
            assert!(!m.is_active());
        }
        // Another key moved later than this one. The tap may have been short.
        let mut m = HotkeyMachine::new();
        m.set_trigger(Trigger::Tap);
        assert_eq!(m.key_down(1_000), Cmd::StartRecording);
        assert_eq!(m.missed_up(2_400, 2_600), Cmd::None);
        assert!(m.is_active() && !m.is_held());
    }

    #[test]
    fn a_missed_release_without_a_recording_tells_and_starts_nothing() {
        let mut m = HotkeyMachine::new();
        m.pass(0, false);
        assert_eq!(m.missed_up(900, 1_000), Cmd::None);
        assert_eq!(m.take_note(), None);
        assert!(!m.is_active());
    }

    #[test]
    fn a_modified_hold_that_becomes_a_shortcut_never_inserts_or_latches() {
        for release in [120, 650] {
            let mut m = HotkeyMachine::new();
            assert_eq!(m.preset_down(0, true), Cmd::StartRecording);
            assert_eq!(m.key_down(20), Cmd::None); // repeat cannot change the initial press
            assert_eq!(m.other_key(), Cmd::Cancel);
            assert_eq!(m.take_note(), Some(Note::Chord));
            assert_eq!(m.other_key(), Cmd::None);
            assert_eq!(m.take_note(), None);
            assert_eq!(m.key_up(release), Cmd::None);
            assert_eq!(m.tick(300_001), Cmd::None);
            assert!(!m.is_active());
            assert_eq!(m.key_down(310_000), Cmd::StartRecording);
            assert_eq!(m.other_key(), Cmd::None);
            assert_eq!(m.key_up(311_000), Cmd::StopAndInsert);
        }
    }

    #[test]
    fn a_shortcut_cannot_finish_a_modified_toggle_or_start_another_one() {
        for (start, end) in [(true, false), (true, true), (false, true)] {
            let mut m = HotkeyMachine::new();
            assert_eq!(m.preset_down(0, start), Cmd::StartRecording);
            assert_eq!(m.key_up(100), Cmd::None);
            assert_eq!(m.preset_down(200, end), Cmd::None);
            assert_eq!(m.other_key(), Cmd::None);
            assert_eq!(m.key_up(400), Cmd::None);
            assert!(m.is_active());
            assert_eq!(m.key_down(900), Cmd::None);
            assert_eq!(m.key_up(1_000), Cmd::StopAndInsert);
        }
    }

    #[test]
    fn modified_hold_and_tap_start_immediately_and_can_be_canceled() {
        for trigger in [Trigger::Hold, Trigger::Tap] {
            let mut m = HotkeyMachine::new();
            m.set_trigger(trigger);
            assert_eq!(m.preset_down(0, true), Cmd::StartRecording);
            assert_eq!(m.escape(), Cmd::Cancel);
            assert_eq!(m.key_up(500), Cmd::None);
            assert_eq!(m.preset_down(600, true), Cmd::StartRecording);
            if trigger == Trigger::Tap {
                assert_eq!(m.key_up(700), Cmd::None);
                assert_eq!(m.key_down(1_000), Cmd::None);
            }
            assert_eq!(m.key_up(1_100), Cmd::StopAndInsert);
            assert!(!m.is_active());
        }
    }

    #[test]
    fn only_tap_selects_the_tap_trigger() {
        assert_eq!(Trigger::parse("tap"), Trigger::Tap);
        for other in ["hold", "", "Tap", "toggle"] {
            assert_eq!(Trigger::parse(other), Trigger::Hold, "{other:?}");
        }
        assert_eq!(Trigger::default(), Trigger::Hold);
    }

    // -- tap -----------------------------------------------------------------

    fn tap_machine() -> HotkeyMachine {
        let mut m = HotkeyMachine::new();
        m.set_trigger(Trigger::Tap);
        m
    }

    #[test]
    fn one_tap_starts_and_the_next_tap_inserts() {
        let mut m = tap_machine();
        assert_eq!(m.key_down(0), Cmd::StartRecording);
        assert_eq!(m.key_up(120), Cmd::None); // the first release ends nothing
        assert!(m.is_active());
        assert_eq!(m.key_down(5_000), Cmd::None);
        assert_eq!(m.key_up(5_100), Cmd::StopAndInsert);
        assert!(!m.is_active());
        // And the next tap starts a new one.
        assert_eq!(m.key_down(6_000), Cmd::StartRecording);
    }

    #[test]
    fn a_slow_first_tap_still_starts_and_the_ending_tap_may_be_any_length() {
        let mut m = tap_machine();
        assert_eq!(m.key_down(0), Cmd::StartRecording);
        // Past the hold threshold of the other trigger, and exactly at the
        // longest a tap may be: still a tap, still only a start.
        assert_eq!(m.key_up(TAP_MAX_HOLD.as_millis() as u64), Cmd::None);
        assert!(m.is_active());
        assert_eq!(m.key_down(4_000), Cmd::None);
        assert_eq!(m.key_up(9_000), Cmd::StopAndInsert);
    }

    #[test]
    fn a_first_press_held_longer_than_a_tap_is_a_cancelled_chord() {
        // Command held for a trackpad gesture or a drag the tap never saw:
        // no other key was reported, but this was not a tap.
        let mut m = tap_machine();
        assert_eq!(m.key_down(0), Cmd::StartRecording);
        assert_eq!(m.tick(500), Cmd::None);
        assert_eq!(m.key_up(TAP_MAX_HOLD.as_millis() as u64 + 1), Cmd::Cancel);
        assert!(!m.is_active());
        // Nothing is left running: the next tap starts afresh.
        assert_eq!(m.key_down(2_000), Cmd::StartRecording);
        assert_eq!(m.key_up(2_100), Cmd::None);
        assert!(m.is_active());
    }

    #[test]
    fn a_whole_chord_hotkey_may_be_held_as_long_as_it_likes() {
        let mut m = HotkeyMachine::for_chord();
        m.set_trigger(Trigger::Tap);
        assert_eq!(m.key_down(0), Cmd::StartRecording);
        assert_eq!(m.key_up(3_000), Cmd::None);
        assert!(m.is_active());
    }

    #[test]
    fn a_click_with_the_hotkey_held_cancels_what_the_press_started() {
        // Command-click. The platform tap reports a mouse button exactly as
        // it reports a key: the hotkey was used as a modifier.
        let mut m = tap_machine();
        assert_eq!(m.key_down(0), Cmd::StartRecording);
        assert!(m.is_held());
        assert_eq!(m.other_key(), Cmd::Cancel);
        assert_eq!(m.key_up(150), Cmd::None);
        assert!(!m.is_active());
        // And during a recording it neither ends nor cancels it.
        m.key_down(1_000);
        m.key_up(1_100);
        assert!(!m.is_held());
        m.key_down(3_000);
        assert!(m.is_held());
        assert_eq!(m.other_key(), Cmd::None);
        assert_eq!(m.key_up(3_200), Cmd::None);
        assert!(m.is_active());
    }

    #[test]
    fn a_chord_is_noted_under_either_trigger_and_only_with_the_hotkey_down() {
        // Hold: Command-Tab with Command as the hotkey.
        let mut m = HotkeyMachine::new();
        m.key_down(0);
        assert_eq!(m.take_note(), None);
        assert_eq!(m.other_key(), Cmd::None);
        assert_eq!(m.take_note(), Some(Note::Chord));
        assert_eq!(m.take_note(), None); // told once
        assert_eq!(m.key_up(500), Cmd::StopAndInsert);
        // Typing with the hotkey up is not a chord.
        assert_eq!(m.other_key(), Cmd::None);
        assert_eq!(m.take_note(), None);

        // Tap: the press that started it, and a press during it.
        let mut m = tap_machine();
        m.key_down(0);
        assert_eq!(m.other_key(), Cmd::Cancel);
        assert_eq!(m.take_note(), Some(Note::Chord));
        m.key_down(1_000);
        m.key_up(1_100);
        assert_eq!(m.other_key(), Cmd::None);
        assert_eq!(m.take_note(), None);
    }

    #[test]
    fn the_press_that_may_end_a_tap_recording_is_noted() {
        let mut m = tap_machine();
        m.key_down(0);
        assert_eq!(m.take_note(), None); // the starting press is not one
        m.key_up(100);
        m.key_down(2_000);
        assert_eq!(m.take_note(), Some(Note::StopPress));
        // It became Command-C: withdrawn by the chord that follows.
        m.other_key();
        assert_eq!(m.take_note(), Some(Note::Chord));
        m.key_up(2_200);
        // The real one.
        m.key_down(4_000);
        assert_eq!(m.take_note(), Some(Note::StopPress));
        assert_eq!(m.key_up(4_100), Cmd::StopAndInsert);
        // Hold never has one.
        let mut m = HotkeyMachine::new();
        m.key_down(0);
        m.key_up(100);
        m.key_down(1_000);
        assert_eq!(m.take_note(), None);
    }

    #[test]
    fn the_hotkey_counts_as_held_only_while_it_is_down_in_a_gesture() {
        let mut m = HotkeyMachine::new();
        assert!(!m.is_held());
        m.key_down(0);
        assert!(m.is_held()); // hold trigger: Command-Tab while recording
        m.key_up(100); // toggled on, key up
        assert!(!m.is_held());
        m.key_down(1_000);
        assert!(m.is_held());
        m.key_up(1_100);
        assert!(!m.is_held());
    }

    #[test]
    fn a_shortcut_on_the_hotkey_during_a_recording_does_not_end_it() {
        let mut m = tap_machine();
        m.key_down(0);
        m.key_up(100); // recording
                       // Command-C: the hotkey goes down, then another key.
        assert_eq!(m.key_down(2_000), Cmd::None);
        assert_eq!(m.other_key(), Cmd::None);
        assert_eq!(m.other_key(), Cmd::None); // and a third key of the same chord
        assert_eq!(m.key_up(2_300), Cmd::None);
        assert!(m.is_active());
        // A clean tap afterwards still ends it.
        assert_eq!(m.key_down(4_000), Cmd::None);
        assert_eq!(m.key_up(4_100), Cmd::StopAndInsert);
    }

    #[test]
    fn a_shortcut_that_begins_with_the_hotkey_cancels_what_it_started() {
        let mut m = tap_machine();
        assert_eq!(m.key_down(0), Cmd::StartRecording);
        assert_eq!(m.other_key(), Cmd::Cancel);
        assert!(!m.is_active());
        assert_eq!(m.other_key(), Cmd::None);
        assert_eq!(m.key_up(200), Cmd::None); // the release of that shortcut
        assert_eq!(m.key_down(1_000), Cmd::StartRecording);
    }

    #[test]
    fn keys_typed_while_recording_with_the_hotkey_up_change_nothing() {
        let mut m = tap_machine();
        m.key_down(0);
        m.key_up(100);
        assert_eq!(m.other_key(), Cmd::None);
        assert!(m.is_active());
        m.key_down(1_000);
        assert_eq!(m.key_up(1_100), Cmd::StopAndInsert);
        // Idle: other keys are none of the machine's business.
        assert_eq!(m.other_key(), Cmd::None);
    }

    #[test]
    fn a_repeated_key_down_is_not_a_second_tap() {
        let mut m = tap_machine();
        assert_eq!(m.key_down(0), Cmd::StartRecording);
        assert_eq!(m.key_down(30), Cmd::None);
        assert_eq!(m.key_down(60), Cmd::None);
        assert_eq!(m.key_up(100), Cmd::None);
        assert!(m.is_active());
        assert_eq!(m.key_down(1_000), Cmd::None);
        assert_eq!(m.key_down(1_030), Cmd::None);
        assert_eq!(m.key_up(1_100), Cmd::StopAndInsert);
    }

    #[test]
    fn escape_cancels_a_tap_recording_at_every_point() {
        // Key still down from the first tap, key up, key down for the second.
        for presses in 0..3 {
            let mut m = tap_machine();
            m.key_down(0);
            if presses >= 1 {
                m.key_up(100);
            }
            if presses >= 2 {
                m.key_down(1_000);
            }
            assert_eq!(m.escape(), Cmd::Cancel, "after {presses} more events");
            assert!(!m.is_active());
            // The release of a key that was down at the cancel is not a tap.
            assert_eq!(m.key_up(1_500), Cmd::None);
            assert_eq!(m.escape(), Cmd::None);
            assert_eq!(m.key_down(2_000), Cmd::StartRecording);
        }
    }

    #[test]
    fn a_tap_recording_left_running_is_inserted_at_five_minutes() {
        let mut m = tap_machine();
        m.key_down(0);
        m.key_up(100);
        assert_eq!(m.tick(299_999), Cmd::None);
        assert_eq!(m.tick(300_001), Cmd::StopAndInsert);
        assert_eq!(m.tick(300_101), Cmd::None);
        // The tap the user finally makes starts a new recording, not a stop.
        assert_eq!(m.key_down(400_000), Cmd::StartRecording);
    }

    #[test]
    fn a_new_tap_after_the_key_was_replaced_sees_a_release_it_never_saw_pressed() {
        // Re-keying during a recording cancels it and installs a fresh
        // machine while the old key may still be down.
        let mut fresh = tap_machine();
        assert_eq!(fresh.key_up(50), Cmd::None);
        assert_eq!(fresh.other_key(), Cmd::None);
        assert!(!fresh.is_active());
        assert_eq!(fresh.key_down(1_000), Cmd::StartRecording);
    }

    // -- changing the trigger ------------------------------------------------

    #[test]
    fn switching_to_tap_while_holding_still_inserts_on_release() {
        let mut m = HotkeyMachine::new();
        assert_eq!(m.key_down(0), Cmd::StartRecording);
        m.set_trigger(Trigger::Tap);
        // Started as a hold, ends as a hold: the key coming up inserts.
        assert_eq!(m.key_up(2_000), Cmd::StopAndInsert);
        // The next gesture is a tap.
        assert_eq!(m.key_down(3_000), Cmd::StartRecording);
        assert_eq!(m.key_up(3_200), Cmd::None);
        assert!(m.is_active());
    }

    #[test]
    fn switching_to_hold_during_a_tap_recording_still_ends_on_the_next_tap() {
        let mut m = tap_machine();
        m.key_down(0);
        m.key_up(200); // recording, key up
        m.set_trigger(Trigger::Hold);
        assert!(m.is_active());
        assert_eq!(m.key_down(4_000), Cmd::None);
        assert_eq!(m.key_up(4_100), Cmd::StopAndInsert);
        // The next gesture is a hold.
        assert_eq!(m.key_down(5_000), Cmd::StartRecording);
        assert_eq!(m.key_up(6_000), Cmd::StopAndInsert);
    }

    #[test]
    fn switching_during_a_quick_tap_toggle_keeps_the_toggle_rules() {
        let mut m = HotkeyMachine::new();
        m.key_down(0);
        m.key_up(200); // toggled on under hold
        m.set_trigger(Trigger::Tap);
        assert_eq!(m.key_down(1_000), Cmd::None);
        assert_eq!(m.other_key(), Cmd::None); // hold rules: no shortcut handling
        assert_eq!(m.key_up(1_100), Cmd::StopAndInsert);
    }

    #[test]
    fn a_cancelled_recording_takes_up_the_new_trigger() {
        let mut m = tap_machine();
        m.key_down(0);
        m.key_up(100);
        m.set_trigger(Trigger::Hold);
        assert_eq!(m.escape(), Cmd::Cancel);
        assert_eq!(m.key_down(1_000), Cmd::StartRecording);
        assert_eq!(m.key_up(1_600), Cmd::StopAndInsert);
    }

    // -- a press left to the app in front ------------------------------------

    #[test]
    fn a_press_that_was_meant_as_dictation_is_told_on_release() {
        let mut m = HotkeyMachine::new();
        m.pass(0, false);
        assert_eq!(m.take_note(), None);
        m.passed_up(399);
        assert_eq!(m.take_note(), None, "a brush against the key");
        m.pass(1_000, false);
        m.passed_up(1_400);
        assert_eq!(m.take_note(), Some(Note::Refused));
        m.passed_up(1_500);
        assert_eq!(m.take_note(), None, "once");

        // Under the tap trigger a press that would have started one.
        let mut m = tap_machine();
        m.pass(0, false);
        m.passed_up(100);
        assert_eq!(m.take_note(), Some(Note::Refused));
        m.pass(1_000, false);
        m.passed_up(1_601);
        assert_eq!(m.take_note(), None);
    }

    #[test]
    fn a_shortcut_of_the_app_in_front_is_never_told_as_a_refusal() {
        for mut m in [HotkeyMachine::new(), tap_machine()] {
            // Command-C: held as long as it takes.
            m.pass(0, false);
            assert_eq!(m.other_key(), Cmd::None);
            m.passed_up(500);
            assert_eq!(m.take_note(), None);
            // With Shift or Option already down.
            m.pass(1_000, true);
            m.passed_up(1_500);
            assert_eq!(m.take_note(), None);
        }
    }

    #[test]
    fn a_start_that_was_refused_counts_from_its_press() {
        let mut m = HotkeyMachine::new();
        assert_eq!(m.key_down(1_000), Cmd::StartRecording);
        m.refuse();
        assert!(!m.is_active());
        assert_eq!(m.key_up(1_400), Cmd::None);
        assert_eq!(m.take_note(), Some(Note::Refused));
        // A gesture that is accepted forgets the press before it.
        m.pass(2_000, false);
        assert_eq!(m.key_down(3_000), Cmd::StartRecording);
        assert_eq!(m.key_up(3_500), Cmd::StopAndInsert);
        assert_eq!(m.take_note(), None);
    }
}
