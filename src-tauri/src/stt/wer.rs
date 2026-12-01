//! Word error rate, for measuring the speech engines against reference text
//! (`examples/stt_eval.rs`). Not used at runtime.
//!
//! Both sides are normalised first, so the score counts words and not
//! formatting: lowercase, Romanian cedilla letters folded to the comma-below
//! letters (`ş` → `ș`, `ţ` → `ț`, which models and keyboards mix freely),
//! apostrophes dropped (`don't` → `dont`), and every other character that is
//! not a letter or a digit treated as a space.

/// Normalised words of `text` (see the module docs).
pub fn normalize(text: &str) -> Vec<String> {
    let mut folded = String::with_capacity(text.len());
    for c in text.chars().flat_map(char::to_lowercase) {
        match c {
            'ş' => folded.push('ș'),
            'ţ' => folded.push('ț'),
            '\'' | '’' => {}
            c if c.is_alphanumeric() => folded.push(c),
            _ => folded.push(' '),
        }
    }
    folded.split_whitespace().map(str::to_string).collect()
}

/// Word-level edit distance (substitutions + deletions + insertions) between
/// two word sequences.
pub fn edit_distance(reference: &[String], hypothesis: &[String]) -> usize {
    let mut prev: Vec<usize> = (0..=hypothesis.len()).collect();
    let mut cur = vec![0; hypothesis.len() + 1];
    for (i, r) in reference.iter().enumerate() {
        cur[0] = i + 1;
        for (j, h) in hypothesis.iter().enumerate() {
            let substitution = prev[j] + usize::from(r != h);
            cur[j + 1] = substitution.min(prev[j + 1] + 1).min(cur[j] + 1);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[hypothesis.len()]
}

/// Errors and reference length for `hypothesis` scored against the closest of
/// several equally correct `references` (for example "5432" and "five four
/// three two"). The closest is the one with the lowest error rate.
///
/// Returns `(errors, reference_words)`, so rates over a whole set can be
/// summed before dividing. Panics if `references` is empty.
pub fn best_errors(references: &[&str], hypothesis: &str) -> (usize, usize) {
    let hyp = normalize(hypothesis);
    references
        .iter()
        .map(|r| {
            let reference = normalize(r);
            (edit_distance(&reference, &hyp), reference.len().max(1))
        })
        .min_by(|a, b| (a.0 * b.1).cmp(&(b.0 * a.1)))
        .expect("at least one reference")
}

/// Word error rate of `hypothesis` against one `reference`, after
/// normalisation. An empty reference counts as one word.
pub fn wer(reference: &str, hypothesis: &str) -> f64 {
    let (errors, words) = best_errors(&[reference], hypothesis);
    errors as f64 / words as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_text_scores_zero_regardless_of_case_and_punctuation() {
        assert_eq!(wer("Deploy to Kubernetes.", "deploy to kubernetes"), 0.0);
        assert_eq!(wer("git push --force", "Git push, force!"), 0.0);
    }

    #[test]
    fn counts_substitutions_insertions_and_deletions() {
        // one substitution in four words
        assert_eq!(wer("ship it on friday", "ship it on monday"), 0.25);
        // one deletion
        assert_eq!(wer("ship it on friday", "ship it friday"), 0.25);
        // one insertion
        assert_eq!(wer("ship it on friday", "ship it on this friday"), 0.25);
        // everything missing
        assert_eq!(wer("ship it", ""), 1.0);
    }

    #[test]
    fn folds_romanian_cedilla_letters_and_apostrophes() {
        assert_eq!(wer("mulțumesc față", "mulţumesc faţă"), 0.0);
        assert_eq!(wer("don't stop", "dont stop"), 0.0);
        // other diacritics are real differences in Romanian
        assert_eq!(wer("până", "pana"), 1.0);
    }

    #[test]
    fn best_errors_picks_the_closest_reference() {
        let refs = ["port five four three two", "port 5432"];
        assert_eq!(best_errors(&refs, "Port 5432."), (0, 2));
        assert_eq!(best_errors(&refs, "port five four three"), (1, 5));
    }
}
