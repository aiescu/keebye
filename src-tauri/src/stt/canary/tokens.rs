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
