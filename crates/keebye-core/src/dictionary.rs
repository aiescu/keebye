//! Dictionary substitutions — the always-on stage of the post-processing
//! pipeline. Pure, regex-free, whole-word/case-insensitive replacement.

/// Apply whole-word, case-insensitive substitutions. Multi-word entries (e.g.
/// "geek bye") match across tokens (sliding window), longest entry first.
/// Replacement uses the entry's own casing. Does NOT substitute inside larger
/// words ("geekbyeish" is left untouched).
pub fn apply(text: &str, entries: &[(String, String)]) -> String {
    if entries.is_empty() {
        return text.to_string();
    }

    // Split each entry key into lowercased words. Sort so the longest entries
    // (by word count, then char length) are tried first — longest-match-first.
    let mut prepared: Vec<(Vec<String>, &str)> = entries
        .iter()
        .filter_map(|(key, replacement)| {
            let words: Vec<String> = key.split_whitespace().map(|w| w.to_lowercase()).collect();
            if words.is_empty() {
                None
            } else {
                Some((words, replacement.as_str()))
            }
        })
        .collect();
    prepared.sort_by(|a, b| {
        let a_len: usize = a.0.iter().map(|w| w.chars().count()).sum();
        let b_len: usize = b.0.iter().map(|w| w.chars().count()).sum();
        b.0.len().cmp(&a.0.len()).then(b_len.cmp(&a_len))
    });

    let tokens = tokenize(text);
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < tokens.len() {
        if tokens[i].is_word {
            if let Some((end, replacement)) = try_match(&tokens, i, &prepared) {
                out.push_str(replacement);
                i = end;
                continue;
            }
        }
        out.push_str(&tokens[i].text);
        i += 1;
    }
    out
}

/// A run of alphanumeric characters (`is_word == true`) or a run of everything
/// else (whitespace/punctuation). Splitting this way keeps word boundaries so
/// substitutions never fire inside a larger word.
struct Token {
    is_word: bool,
    text: String,
}

fn tokenize(text: &str) -> Vec<Token> {
    let mut tokens: Vec<Token> = Vec::new();
    let mut current = String::new();
    let mut current_is_word: Option<bool> = None;
    for ch in text.chars() {
        let is_word_char = ch.is_alphanumeric();
        match current_is_word {
            Some(prev) if prev == is_word_char => current.push(ch),
            Some(prev) => {
                tokens.push(Token {
                    is_word: prev,
                    text: std::mem::take(&mut current),
                });
                current.push(ch);
                current_is_word = Some(is_word_char);
            }
            None => {
                current.push(ch);
                current_is_word = Some(is_word_char);
            }
        }
    }
    if let Some(is_word) = current_is_word {
        tokens.push(Token {
            is_word,
            text: current,
        });
    }
    tokens
}

/// Try each prepared entry at token index `i` (a word token). Returns the index
/// just past the matched span plus the replacement text.
fn try_match<'a>(
    tokens: &[Token],
    i: usize,
    prepared: &[(Vec<String>, &'a str)],
) -> Option<(usize, &'a str)> {
    for (words, replacement) in prepared {
        if let Some(end) = match_at(tokens, i, words) {
            return Some((end, replacement));
        }
    }
    None
}

/// Match `words` starting at word token `i`. Consecutive entry words must line
/// up with consecutive word tokens separated only by whitespace.
fn match_at(tokens: &[Token], i: usize, words: &[String]) -> Option<usize> {
    if !tokens[i].is_word || !tokens[i].text.eq_ignore_ascii_case(&words[0]) {
        return None;
    }
    let mut idx = i + 1;
    for word in &words[1..] {
        // Expect a whitespace-only separator between words.
        let sep = tokens.get(idx)?;
        if sep.is_word || !sep.text.chars().all(char::is_whitespace) {
            return None;
        }
        idx += 1;
        let next = tokens.get(idx)?;
        if !next.is_word || !next.text.eq_ignore_ascii_case(word) {
            return None;
        }
        idx += 1;
    }
    Some(idx)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(k: &str, v: &str) -> (String, String) {
        (k.to_string(), v.to_string())
    }

    #[test]
    fn single_word_case_insensitive() {
        let entries = [e("github", "GitHub")];
        assert_eq!(apply("i use github daily", &entries), "i use GitHub daily");
    }

    #[test]
    fn multi_word_entry() {
        let entries = [e("geek bye", "GeekBye")];
        assert_eq!(apply("i love geek bye", &entries), "i love GeekBye");
    }

    #[test]
    fn no_substring_match() {
        let entries = [e("geek bye", "GeekBye")];
        assert_eq!(apply("geekbyeish vibes", &entries), "geekbyeish vibes");
    }

    #[test]
    fn longest_match_first() {
        let entries = [e("new", "NEW"), e("new york", "New York")];
        assert_eq!(apply("i love new york", &entries), "i love New York");
    }
}
