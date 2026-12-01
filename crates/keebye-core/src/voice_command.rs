//! Spoken key presses for coding agents (the `voice_commands` setting).
//!
//! With the setting on, a dictation into a terminal whose foreground program
//! is a coding agent ([`Target::Agent`]) that is nothing but one command word
//! becomes a key press instead of text: "send" presses Return, "deny" presses
//! Escape, and so on (see [`voice_command`]). At a shell prompt only the
//! "send" words apply. Anything longer than one word, any other word and any
//! other program is dictated as before. The setting is off by default, which
//! keeps the promise that dictation never presses Return.

use crate::devtext::Target;

/// The key a command presses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Return,
    Escape,
}

/// A recognised command: the key it presses and the word that was said, in
/// lower case (for history).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoiceCommand {
    pub key: Key,
    pub word: &'static str,
}

/// Words that submit what is typed: Return.
const SEND: &[&str] = &["send", "submit", "enter"];
/// Words that accept an approval prompt. The highlighted default option in
/// Claude Code's and Codex's approval prompts is Yes, so Return accepts it.
/// "yes" and "no" are left out: they are ordinary answers to an agent's
/// question and must reach it as text.
const APPROVE: &[&str] = &["approve", "allow"];
/// Words that decline an approval prompt: Escape.
const DENY: &[&str] = &["deny", "reject"];
/// Words that interrupt the agent: Escape.
const STOP: &[&str] = &["stop", "cancel", "interrupt"];

/// The command `transcript` is when it goes into a terminal running `target`,
/// or `None` when it is text to dictate.
///
/// A command is a transcript that is exactly one word of the lists above,
/// compared case-insensitively, with punctuation around it ignored ("Send.",
/// "approve!"). In an agent every list applies; at a shell prompt only the
/// "send" words; anywhere else none.
pub fn voice_command(transcript: &str, target: Target) -> Option<VoiceCommand> {
    let lists: &[(&[&'static str], Key)] = match target {
        Target::Agent => &[
            (SEND, Key::Return),
            (APPROVE, Key::Return),
            (DENY, Key::Escape),
            (STOP, Key::Escape),
        ],
        Target::Shell => &[(SEND, Key::Return)],
        Target::Other => return None,
    };
    let word = transcript
        .trim()
        .trim_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase();
    if word.is_empty() || !word.chars().all(char::is_alphabetic) {
        return None;
    }
    lists.iter().find_map(|(words, key)| {
        words
            .iter()
            .find(|w| **w == word)
            .map(|w| VoiceCommand { key: *key, word: w })
    })
}

/// How a command's history row starts.
pub const HISTORY_PREFIX: &str = "[command] ";

/// What history keeps for a command: `"[command] <word>"`.
pub fn history_text(command: VoiceCommand) -> String {
    format!("{HISTORY_PREFIX}{}", command.word)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(text: &str, target: Target) -> Option<Key> {
        voice_command(text, target).map(|c| c.key)
    }

    #[test]
    fn every_word_maps_to_its_key_in_an_agent() {
        for w in ["send", "submit", "enter", "approve", "allow"] {
            assert_eq!(key(w, Target::Agent), Some(Key::Return), "{w}");
        }
        for w in ["deny", "reject", "stop", "cancel", "interrupt"] {
            assert_eq!(key(w, Target::Agent), Some(Key::Escape), "{w}");
        }
    }

    #[test]
    fn yes_and_no_are_answers_not_commands() {
        for w in ["yes", "Yes.", "no", "No!"] {
            assert_eq!(key(w, Target::Agent), None, "{w}");
        }
    }

    #[test]
    fn case_and_punctuation_around_the_word_do_not_matter() {
        assert_eq!(key("Approve.", Target::Agent), Some(Key::Return));
        assert_eq!(key("  SEND!  ", Target::Agent), Some(Key::Return));
        assert_eq!(key("Deny?", Target::Agent), Some(Key::Escape));
        assert_eq!(key("\"Stop.\"", Target::Agent), Some(Key::Escape));
        assert_eq!(key("Allow,", Target::Agent), Some(Key::Return));
    }

    #[test]
    fn the_word_said_is_kept_in_lower_case() {
        let cmd = voice_command("Approve.", Target::Agent).unwrap();
        assert_eq!(cmd.word, "approve");
        assert_eq!(history_text(cmd), "[command] approve");
    }

    #[test]
    fn near_misses_are_text() {
        for text in [
            "send it to bob",
            "yes please",
            "no, use the other file",
            "stop the server",
            "Sent.",
            "sending",
            "yes yes",
            "approved",
            "cancel-it",
            "s end",
            "",
            "   ",
            ".",
            "enter 2",
        ] {
            assert_eq!(voice_command(text, Target::Agent), None, "{text:?}");
        }
    }

    #[test]
    fn a_shell_prompt_takes_only_the_send_words() {
        for w in ["send", "Submit.", "enter"] {
            assert_eq!(key(w, Target::Shell), Some(Key::Return), "{w}");
        }
        for w in ["approve", "allow", "deny", "reject", "stop", "cancel"] {
            assert_eq!(key(w, Target::Shell), None, "{w}");
        }
    }

    #[test]
    fn another_program_takes_none() {
        for w in ["send", "approve", "stop", "deny"] {
            assert_eq!(key(w, Target::Other), None, "{w}");
        }
    }
}
