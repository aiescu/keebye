//! Which gesture a hotkey press is.
//!
//! The push-to-talk key always records; what happens to the transcript is
//! decided once, at key-down, from the modifiers held alongside it. Plain press
//! dictates (paste into the focused app). Holding the configured Factory
//! modifier sends the transcript to the owner's local Aiescu Factory instead.
//!
//! The platform tap only reports which modifiers were held (already excluding
//! the hotkey's own key); the choice lives here so it is pure and testable.
//! A further gesture adds a variant and its own input to [`select`].

/// What the session does with a finished transcript.
#[derive(Debug, Default, PartialEq, Eq, Clone, Copy)]
pub enum Gesture {
    /// Paste into the focused app (the original behavior).
    #[default]
    Dictate,
    /// Hand the text to the local Factory; nothing is pasted.
    SendToFactory,
}

/// A modifier the owner can pick to select a gesture.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Modifier {
    Option,
    Control,
    Shift,
}

impl Modifier {
    /// Map a persisted setting string; `None` for anything unknown.
    pub fn parse(s: &str) -> Option<Modifier> {
        match s {
            "Option" => Some(Modifier::Option),
            "Control" => Some(Modifier::Control),
            "Shift" => Some(Modifier::Shift),
            _ => None,
        }
    }
}

/// Modifiers held at key-down, not counting the hotkey itself.
#[derive(Debug, Default, PartialEq, Eq, Clone, Copy)]
pub struct Modifiers {
    pub option: bool,
    pub control: bool,
    pub shift: bool,
}

impl Modifiers {
    pub fn holds(self, m: Modifier) -> bool {
        match m {
            Modifier::Option => self.option,
            Modifier::Control => self.control,
            Modifier::Shift => self.shift,
        }
    }
}

/// Pick the gesture for a press. `factory` is the configured Factory modifier,
/// or `None` while Send to Factory is turned off — then every press dictates.
pub fn select(held: Modifiers, factory: Option<Modifier>) -> Gesture {
    match factory {
        Some(m) if held.holds(m) => Gesture::SendToFactory,
        _ => Gesture::Dictate,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OPTION: Modifiers = Modifiers {
        option: true,
        control: false,
        shift: false,
    };

    #[test]
    fn plain_press_dictates() {
        assert_eq!(
            select(Modifiers::default(), Some(Modifier::Option)),
            Gesture::Dictate
        );
    }

    #[test]
    fn configured_modifier_sends_to_factory() {
        assert_eq!(
            select(OPTION, Some(Modifier::Option)),
            Gesture::SendToFactory
        );
        let shift = Modifiers {
            shift: true,
            ..Modifiers::default()
        };
        assert_eq!(select(shift, Some(Modifier::Shift)), Gesture::SendToFactory);
    }

    #[test]
    fn a_different_modifier_still_dictates() {
        assert_eq!(select(OPTION, Some(Modifier::Control)), Gesture::Dictate);
    }

    #[test]
    fn turned_off_ignores_the_modifier() {
        assert_eq!(select(OPTION, None), Gesture::Dictate);
    }

    #[test]
    fn parse_accepts_only_known_modifiers() {
        assert_eq!(Modifier::parse("Option"), Some(Modifier::Option));
        assert_eq!(Modifier::parse("Control"), Some(Modifier::Control));
        assert_eq!(Modifier::parse("Shift"), Some(Modifier::Shift));
        assert_eq!(Modifier::parse("option"), None);
        assert_eq!(Modifier::parse(""), None);
    }

    #[test]
    fn default_gesture_is_dictate() {
        assert_eq!(Gesture::default(), Gesture::Dictate);
    }
}
