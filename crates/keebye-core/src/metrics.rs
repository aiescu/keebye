//! Counts recognized words against actual 16 kHz captured audio, never generated text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DictationMetrics {
    pub capture_samples: u64,
    pub spoken_word_count: u64,
}
pub fn measure(
    text: &str,
    samples: usize,
    complete: bool,
    snippet: bool,
    translated: bool,
) -> Option<DictationMetrics> {
    if samples == 0 || !complete || snippet || translated {
        return None;
    }
    let words = text
        .split_whitespace()
        .filter(|word| word.chars().any(char::is_alphanumeric))
        .count();
    (words > 0).then_some(DictationMetrics {
        capture_samples: samples as u64,
        spoken_word_count: words as u64,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn counts_recognized_words_and_rejects_unmeasurable_sessions() {
        assert_eq!(
            measure("hello — world! 42", 32000, true, false, false),
            Some(DictationMetrics {
                capture_samples: 32000,
                spoken_word_count: 3
            })
        );
        for (text, samples, complete, snippet, translated) in [
            ("hello", 0, true, false, false),
            ("...", 100, true, false, false),
            ("hello", 100, false, false, false),
            ("reply", 100, true, true, false),
            ("hello", 100, true, false, true),
        ] {
            assert_eq!(measure(text, samples, complete, snippet, translated), None);
        }
    }
}
