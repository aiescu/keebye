//! Greedy decoding rules for Parakeet-TDT, kept free of ONNX so they can be
//! tested on their own.
//!
//! Parakeet-TDT ("token and duration transducer") predicts, at each step, a
//! token *and* how many encoder frames to move forward (0 to 4). The
//! reference decoders for this ONNX export (NeMo, and `onnx-asr` by the
//! author of the export) follow that duration. transcribe-rs 0.3.11/0.3.12
//! does not: it slices the duration logits off and steps one frame per blank,
//! like a plain RNN-T. Staying on a frame the model meant to leave is outside
//! what it was trained on, and it shows: a word repeated until the
//! ten-tokens-per-frame cap ("app und und und und underscore"), and stray
//! words in long silences. Following the durations fixes that and needs
//! fewer decoder calls. See `docs/stt-accuracy.md` for the numbers.
//!
//! [`advance`] is the frame rule, [`detokenize`] and [`words`] turn the
//! emitted tokens back into text with the same spacing and word timings as
//! transcribe-rs, so swapping the decoder changes nothing downstream.

/// Encoder frames per second of audio: 10 ms hop, 8x subsampling.
pub const FRAME_SECS: f32 = 0.08;

/// Tokens a single frame may emit before it is forced to move on.
pub const MAX_TOKENS_PER_FRAME: usize = 10;

/// One emitted token and the encoder frame it was emitted at.
#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    /// SentencePiece text; a leading `▁` starts a word.
    pub text: String,
    pub frame: usize,
}

/// The next frame and the count of tokens emitted on it, after one decoder
/// step at `frame` that predicted a blank or not (`blank`) and a duration of
/// `duration` frames. `emitted` already counts this step's token.
///
/// A blank follows its predicted duration (at least one frame): this is
/// what skips silence. A token with duration 0 stays on the frame (the model
/// may emit several there) until the cap; a token with a longer duration
/// moves on by **one** frame, not by the duration. `onnx-asr` follows the
/// token's duration too, but with the int8 weights that dropped short words
/// and syllables on the evaluation set ("Thanks the quick review",
/// "săptămâ"): they appeared in every variant where a token followed its
/// duration and in none where it moved one frame, which kept the fix for the
/// repeats.
pub fn advance(frame: usize, emitted: usize, blank: bool, duration: usize) -> (usize, usize) {
    if blank {
        (frame + duration.max(1), 0)
    } else if duration > 0 || emitted >= MAX_TOKENS_PER_FRAME {
        (frame + 1, 0)
    } else {
        (frame, emitted)
    }
}

/// The token to emit: the plain argmax, unless that token is not `allowed`
/// (by id; ids past the end of the mask are allowed). Then the best allowed
/// token other than `blank`: the model meant a word there, and taking the
/// blank instead would silently drop it. With nothing allowed, the plain
/// argmax. Used to keep Parakeet in the speaker's writing system (see
/// `keebye_core::script`).
pub fn best_token(logits: &[f32], allowed: Option<&[bool]>, blank: usize) -> usize {
    let argmax = |filter: &dyn Fn(usize) -> bool| {
        logits
            .iter()
            .enumerate()
            .filter(|(i, _)| filter(*i))
            .max_by(|a, b| a.1.total_cmp(b.1))
            .map(|(i, _)| i)
    };
    let top = argmax(&|_| true).unwrap_or(0);
    let Some(mask) = allowed else {
        return top;
    };
    let ok = |i: usize| mask.get(i).copied().unwrap_or(true);
    if ok(top) {
        return top;
    }
    argmax(&|i| i != blank && ok(i)).unwrap_or(top)
}

/// Which token ids [`best_token`] may choose when Parakeet is kept to Latin
/// letters: tokens written in Latin (`keebye_core::script::is_latin`), and
/// the blank. Control tokens such as `<unk>` and `<|en|>` are never text, so
/// they are left out too.
pub fn latin_mask(vocab: &[String], blank: usize) -> Vec<bool> {
    vocab
        .iter()
        .enumerate()
        .map(|(id, t)| {
            let control = t.starts_with('<') && t.ends_with('>');
            id == blank || (!control && keebye_core::script::is_latin(t))
        })
        .collect()
}

/// Text of a token sequence: `▁` becomes a space, with no space at the start
/// and none before punctuation. The same output as transcribe-rs's
/// `\A\s|\s\B|(\s)\b` rewrite.
pub fn detokenize(tokens: &[Token]) -> String {
    let joined: String = tokens.iter().map(|t| t.text.replace('▁', " ")).collect();
    let chars: Vec<char> = joined.chars().collect();
    let mut out = String::with_capacity(joined.len());
    for (i, &c) in chars.iter().enumerate() {
        if c.is_whitespace() {
            let next_is_word = chars
                .get(i + 1)
                .is_some_and(|n| n.is_alphanumeric() || *n == '_');
            if out.is_empty() || !next_is_word {
                continue;
            }
            out.push(' ');
        } else {
            out.push(c);
        }
    }
    out
}

/// A word with its start and end in seconds from the start of the decoded
/// audio (padding included; the caller subtracts it).
#[derive(Debug, Clone, PartialEq)]
pub struct TimedWord {
    pub text: String,
    pub start: f32,
    pub end: f32,
}

/// Group tokens into words as transcribe-rs does: a token starting with `▁`
/// starts a word; a word starts at its first token's frame and ends where the
/// token after its last one starts (50 ms after the last token at the end).
pub fn words(tokens: &[Token]) -> Vec<TimedWord> {
    let at = |i: usize| tokens[i].frame as f32 * FRAME_SECS;
    let end_of = |i: usize| {
        if i + 1 < tokens.len() {
            at(i + 1)
        } else {
            at(i) + 0.05
        }
    };
    let mut out: Vec<TimedWord> = Vec::new();
    let mut current: Option<(String, usize, usize)> = None;
    for (i, token) in tokens.iter().enumerate() {
        if token.text.trim().is_empty() {
            continue;
        }
        let starts_word = token.text.starts_with('▁');
        let piece = token.text.trim_start_matches('▁');
        match current.as_mut() {
            Some((text, _, last)) if !starts_word => {
                text.push_str(piece);
                *last = i;
            }
            _ => {
                if let Some((text, first, last)) = current.take() {
                    out.push(TimedWord {
                        text: text.trim().to_string(),
                        start: at(first),
                        end: end_of(last),
                    });
                }
                current = Some((piece.to_string(), i, i));
            }
        }
    }
    if let Some((text, first, last)) = current {
        out.push(TimedWord {
            text: text.trim().to_string(),
            start: at(first),
            end: end_of(last),
        });
    }
    out.retain(|w| !w.text.is_empty());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tok(text: &str, frame: usize) -> Token {
        Token {
            text: text.to_string(),
            frame,
        }
    }

    #[test]
    fn best_token_skips_tokens_that_are_not_allowed() {
        // Token 3 is the blank.
        let logits = [0.1, 3.0, 2.0, 1.0];
        assert_eq!(best_token(&logits, None, 3), 1);
        assert_eq!(best_token(&logits, Some(&[true, false, true, true]), 3), 2);
        // A mask shorter than the logits allows what it does not cover.
        assert_eq!(best_token(&logits, Some(&[true]), 3), 1);
        // Nothing allowed: the plain argmax, never a panic.
        assert_eq!(best_token(&logits, Some(&[false; 4]), 3), 1);
        assert_eq!(best_token(&[], None, 0), 0);
    }

    #[test]
    fn the_latin_mask_keeps_latin_words_and_the_blank_only() {
        let vocab: Vec<String> = ["<unk>", "▁git", "▁пуш", "ș", "<|en|>", "<blk>", "α", "▁5"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(
            latin_mask(&vocab, 5),
            vec![false, true, false, true, false, true, false, true]
        );
    }

    #[test]
    fn a_masked_word_is_replaced_by_a_word_not_by_silence() {
        // The model wants token 1 (not allowed); the blank (2) scores above
        // the allowed token 0. Taking the blank would drop the word, so the
        // best allowed *token* is chosen instead.
        let logits = [1.0, 3.0, 2.0];
        assert_eq!(best_token(&logits, Some(&[true, false, true]), 2), 0);
        // When the model wants the blank, the mask changes nothing.
        let logits = [1.0, 0.5, 3.0];
        assert_eq!(best_token(&logits, Some(&[true, false, true]), 2), 2);
    }

    #[test]
    fn a_blank_follows_its_duration_and_a_token_moves_one_frame() {
        assert_eq!(advance(5, 0, true, 4), (9, 0), "silence is skipped");
        assert_eq!(
            advance(5, 1, false, 3),
            (6, 0),
            "a token never jumps over the next one"
        );
    }

    #[test]
    fn duration_zero_keeps_a_token_on_its_frame_and_moves_a_blank_on() {
        assert_eq!(advance(5, 1, false, 0), (5, 1));
        assert_eq!(advance(5, 0, true, 0), (6, 0));
    }

    #[test]
    fn a_frame_emitting_too_many_tokens_is_left() {
        assert_eq!(
            advance(5, MAX_TOKENS_PER_FRAME, false, 0),
            (6, 0),
            "the cap stops a runaway repeat on one frame"
        );
    }

    #[test]
    fn detokenize_spaces_words_and_not_punctuation() {
        let tokens = [
            tok("▁Bun", 0),
            tok("ă", 1),
            tok("▁dimineața", 2),
            tok("!", 3),
            tok("▁git", 4),
            tok("▁push", 5),
            tok("▁,", 6),
            tok("▁ok", 7),
        ];
        assert_eq!(detokenize(&tokens), "Bună dimineața! git push, ok");
        assert_eq!(detokenize(&[]), "");
    }

    #[test]
    fn words_carry_the_frames_of_their_tokens() {
        let tokens = [
            tok("▁Deploy", 3),
            tok("▁Kub", 10),
            tok("ern", 11),
            tok("etes", 12),
            tok(".", 14),
        ];
        let w = words(&tokens);
        assert_eq!(w.len(), 2);
        assert_eq!(w[0].text, "Deploy");
        assert!((w[0].start - 0.24).abs() < 1e-6 && (w[0].end - 0.80).abs() < 1e-6);
        assert_eq!(w[1].text, "Kubernetes.");
        assert!((w[1].start - 0.80).abs() < 1e-6);
        assert!((w[1].end - (14.0 * FRAME_SECS + 0.05)).abs() < 1e-6);
    }
}
