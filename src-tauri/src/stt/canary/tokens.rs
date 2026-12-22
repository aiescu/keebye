//! Only an actual end-of-text token can commit a transcript. The reference
//! decoder uses the same stop signal for EOS and for a repetition guard.
//! Stopping on the guard can lose a negation or the rest of a number.

use anyhow::{ensure, Result};

/// Only these decoder stops have a message safe to display in the pill.
#[derive(Debug)]
pub(super) enum Interrupted {
    Repetition,
    Limit,
    Invalid,
}

impl std::fmt::Display for Interrupted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Repetition => "Canary repeated itself. Try shorter phrases.",
            Self::Limit => "Result too long. Try shorter phrases.",
            Self::Invalid => "Canary stopped early. Try shorter phrases.",
        })
    }
}

impl std::error::Error for Interrupted {}

#[derive(Default)]
pub(super) struct Tokens {
    previous: Option<i64>,
    consecutive: u8,
}

impl Tokens {
    pub(super) fn next(&mut self, scores: &[f32], end: i64) -> Result<Option<i64>> {
        let mut best = f32::NEG_INFINITY;
        let mut token = 0;
        for (index, &score) in scores.iter().enumerate() {
            ensure!(!score.is_nan(), Interrupted::Invalid);
            // Preserve the first maximum, including tied end tokens.
            if score > best {
                best = score;
                token = index as i64;
            }
        }
        ensure!(best.is_finite(), Interrupted::Invalid);
        if token == end {
            return Ok(None);
        }
        if self.previous != Some(token) {
            self.previous = Some(token);
            self.consecutive = 0;
        }
        // Match transcribe-rs 0.3.11's greedy decoding limit.
        ensure!(self.consecutive < 8, Interrupted::Repetition);
        self.consecutive += 1;
        Ok(Some(token))
    }
}

/// A multi-token loop can alternate fragments all the way to the token
/// budget without ever repeating a single ID. An English translation made
/// of one uninterrupted, periodic ASCII string has no safe prefix to send.
/// Preserve ordinary repetitions, non-Latin text, digits and punctuation.
/// This extra guard is never used for verbatim dictation.
pub(super) fn check_translation_tail(text: &str) -> Result<()> {
    let Some(tail) = text.as_bytes().last_chunk::<256>() else {
        return Ok(());
    };
    let loops = (1..=16).any(|period| tail[period..] == tail[..tail.len() - period]);
    if loops && tail.iter().all(u8::is_ascii_graphic) && tail.iter().any(u8::is_ascii_alphabetic) {
        return Err(Interrupted::Repetition.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_winning_end_token_finishes_a_recording() -> Result<()> {
        let mut tokens = Tokens::default();
        for _ in 0..8 {
            assert_eq!(tokens.next(&[0.0, 3.0, 3.0], 2)?, Some(1));
        }
        assert!(tokens.next(&[0.0, 3.0, 1.0], 2).is_err());
        let mut tokens = Tokens::default();
        for _ in 0..8 {
            assert_eq!(tokens.next(&[0.0, 3.0, 2.0], 2)?, Some(1));
            assert_eq!(tokens.next(&[1.0, 0.0, 0.0], 2)?, Some(0));
        }
        assert_eq!(tokens.next(&[f32::NEG_INFINITY, 0.0, 1.0], 2)?, None);
        Ok(())
    }

    #[test]
    fn translation_stops_on_a_long_unbroken_cycle_even_when_the_token_changes() {
        for unit in ["-a", "-to-lake", "abcdefghijklmnop"] {
            let phrase = format!("The office {}", unit.repeat(256 / unit.len()));
            assert!(check_translation_tail(&phrase[..phrase.len() - 1]).is_ok());
            let error = check_translation_tail(&phrase).unwrap_err();
            assert!(matches!(
                error.downcast_ref(),
                Some(Interrupted::Repetition)
            ));
        }
        for unit in ["go ", "12345", "-_.", "bună", "abcdefghijklmnopq"] {
            assert!(check_translation_tail(&unit.repeat(130)).is_ok());
        }
    }

    #[test]
    fn invalid_scores_cannot_finish_a_prefix() {
        for scores in [
            &[][..],
            &[f32::NAN, 1.0],
            &[f32::NEG_INFINITY; 2],
            &[0.0, f32::INFINITY],
        ] {
            assert!(Tokens::default().next(scores, 1).is_err());
        }
    }
}
