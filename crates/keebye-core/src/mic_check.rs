//! What setup says about the microphone before the first dictation.
//!
//! The page shows a living level, but a moving bar alone does not tell a new
//! user whether it is their voice, a fan, or nothing at all. This module
//! turns the readings of the level meter (about ten a second) into one of a
//! few answers. It keeps loudness only, never sound.

use crate::gain::SILENCE_FLOOR;
use std::collections::VecDeque;

/// How many readings are looked at together: about a second and a half.
const WINDOW: usize = 15;
/// How many of them have to be a voice. A click or a cough is shorter.
const VOICED: usize = 4;
/// The quietest a voice can be (~ -50 dBFS), however quiet the room is.
const VOICE_FLOOR: f32 = 0.003;
/// A voice stands out from the room by this much.
const ABOVE_ROOM: f32 = 3.0;
/// How many readings pass before silence is worth a sentence: four seconds,
/// so that nobody is told off while they are still reading the page.
const PATIENCE: usize = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hearing {
    /// Too early to say anything.
    Listening,
    /// A voice was heard. This stays, whatever comes after.
    Heard,
    /// The microphone works, but nobody has spoken.
    Quiet,
    /// The microphone delivers nothing at all: muted, or the wrong one.
    Silent,
}

impl Hearing {
    /// The word the page gets.
    pub fn id(self) -> &'static str {
        match self {
            Self::Listening => "listening",
            Self::Heard => "heard",
            Self::Quiet => "quiet",
            Self::Silent => "silent",
        }
    }
}

/// The judgement on one microphone. Another microphone needs a new one.
#[derive(Default)]
pub struct MicCheck {
    recent: VecDeque<f32>,
    /// The quietest reading so far with any sound in it: the room.
    room: Option<f32>,
    readings: usize,
    any_sound: bool,
    heard: bool,
}

impl MicCheck {
    /// Take the next reading (RMS, 0..1) and say what is known now.
    pub fn reading(&mut self, level: f32) -> Hearing {
        let level = if level.is_finite() { level } else { 0.0 };
        self.readings += 1;
        if level >= SILENCE_FLOOR {
            self.any_sound = true;
            self.room = Some(self.room.map_or(level, |room| room.min(level)));
        }
        self.recent.push_back(level);
        if self.recent.len() > WINDOW {
            self.recent.pop_front();
        }
        let voice = VOICE_FLOOR.max(self.room.unwrap_or(0.0) * ABOVE_ROOM);
        self.heard |= self.recent.iter().filter(|&&l| l >= voice).count() >= VOICED;
        if self.heard {
            Hearing::Heard
        } else if self.readings < PATIENCE {
            Hearing::Listening
        } else if self.any_sound {
            Hearing::Quiet
        } else {
            Hearing::Silent
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn after(levels: impl IntoIterator<Item = f32>) -> Hearing {
        let mut check = MicCheck::default();
        levels
            .into_iter()
            .fold(Hearing::Listening, |_, level| check.reading(level))
    }

    #[test]
    fn a_voice_is_heard_within_a_second_in_a_quiet_and_in_a_loud_room() {
        // A MacBook on a desk, then speech with its natural gaps.
        assert_eq!(
            after([0.0012, 0.0011, 0.02, 0.05, 0.008, 0.03, 0.04]),
            Hearing::Heard
        );
        // A fan beside the microphone, and someone speaking over it.
        assert_eq!(
            after([0.01, 0.011, 0.01, 0.05, 0.06, 0.012, 0.05, 0.07]),
            Hearing::Heard
        );
        // A soft voice in a quiet room.
        assert_eq!(after([0.0010, 0.005, 0.006, 0.004, 0.007]), Hearing::Heard);
    }

    #[test]
    fn someone_already_speaking_when_the_page_opens_is_heard() {
        assert_eq!(
            after([0.05, 0.06, 0.04, 0.07, 0.01, 0.05, 0.05]),
            Hearing::Heard
        );
    }

    #[test]
    fn a_room_a_fan_or_a_single_click_is_not_a_voice() {
        assert_eq!(after([0.0015; 39]), Hearing::Listening);
        assert_eq!(after([0.0015; 40]), Hearing::Quiet);
        assert_eq!(after([0.012; 60]), Hearing::Quiet);
        let click = (0..60).map(|i| if i == 20 { 0.3 } else { 0.0015 });
        assert_eq!(after(click), Hearing::Quiet);
        // Four clicks far apart are not a sentence either.
        let clicks = (0..80).map(|i| if i % 20 == 0 { 0.3 } else { 0.0015 });
        assert_eq!(after(clicks), Hearing::Quiet);
    }

    #[test]
    fn a_microphone_that_delivers_nothing_is_told_from_a_quiet_one() {
        assert_eq!(after([0.0; 39]), Hearing::Listening);
        assert_eq!(after([0.0; 40]), Hearing::Silent);
        assert_eq!(after([0.0004; 40]), Hearing::Silent);
        // Unmuting after a while is noticed, and so is a voice then.
        let mut check = MicCheck::default();
        for _ in 0..50 {
            check.reading(0.0);
        }
        assert_eq!(check.reading(0.0015), Hearing::Quiet);
        for level in [0.03, 0.04, 0.05] {
            assert_eq!(check.reading(level), Hearing::Quiet);
        }
        assert_eq!(check.reading(0.04), Hearing::Heard);
    }

    #[test]
    fn once_heard_it_stays_heard() {
        let mut check = MicCheck::default();
        for level in [0.001, 0.05, 0.05, 0.05, 0.05] {
            check.reading(level);
        }
        for _ in 0..200 {
            assert_eq!(check.reading(0.0), Hearing::Heard);
        }
    }

    #[test]
    fn a_reading_that_is_no_number_counts_as_nothing() {
        assert_eq!(after([f32::NAN; 40]), Hearing::Silent);
        assert_eq!(after([f32::INFINITY; 40]), Hearing::Silent);
    }
}
