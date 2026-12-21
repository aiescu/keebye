//! Rule-based cleanup — the enhancement stage, gated per-app. Pure text
//! grooming: strip hesitations, collapse likely stutters and spaces, capitalize, and
//! add terminal punctuation.

/// Strip standalone filler words, collapse likely stutters, collapse
/// spaces, capitalize the first letter, and ensure terminal punctuation when
/// the input ends on an alphanumeric character.
pub fn cleanup(text: &str) -> String {
    // 1-3. Strip fillers, collapse repeats, join with single spaces.
    let mut result = strip_fillers(text);
    if result.is_empty() {
        return result;
    }

    // 4. Capitalize the first alphabetic character.
    capitalize_first(&mut result);

    // 5. Add a terminal '.' only when the text ends on an alphanumeric char.
    if result
        .chars()
        .next_back()
        .is_some_and(char::is_alphanumeric)
    {
        result.push('.');
    }
    result
}

/// Strip likely fillers and stutters without adding capitalization or
/// punctuation. Also used on local-LLM output.
pub fn strip_fillers(text: &str) -> String {
    let raw = words_outside_quotes(text);
    let mut words: Vec<&str> = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        let word = raw[i];
        let next = raw.get(i + 1);
        // The recognizer often adds a comma. Keep acronyms (UM) and
        // "um" before a time or number, as in German "um 14 Uhr".
        let bare = word.strip_suffix(',').unwrap_or(word);
        if matches!(bare, "uh" | "Uh" | "erm" | "Erm" | "um" | "Um")
            && !(word.eq_ignore_ascii_case("um")
                && next.is_some_and(|s| s.starts_with(char::is_numeric)))
        {
            i += 1;
            continue;
        }
        // "We should you know move it" is a hesitation. A blanket
        // removal would also delete the verb in "do you know why?".
        if word.eq_ignore_ascii_case("you")
            && next.is_some_and(|s| s.trim_end_matches(',').eq_ignore_ascii_case("know"))
            && i + 2 < raw.len()
            && follows_subject(&words)
        {
            i += 2;
            continue;
        }
        // Keep "had had", emphasis, repeated digits and developer terms
        // such as "dash dash". Only collapse high-confidence stutters.
        const STUTTER_WORDS: &[&str] = &[
            "the", "an", "a", "i", "we", "you", "he", "she", "they", "it",
        ];
        let stutter = words
            .last()
            .is_some_and(|prev| prev.eq_ignore_ascii_case(word))
            && one_of(word, STUTTER_WORDS);
        if !stutter {
            words.push(word);
        }
        i += 1;
    }
    words.join(" ")
}

fn one_of(word: &str, choices: &[&str]) -> bool {
    choices.iter().any(|w| word.eq_ignore_ascii_case(w))
}

// Require the subject even before an auxiliary. "Would you know where"
// is a question, unlike "we would you know take a look".
fn follows_subject(words: &[&str]) -> bool {
    let subject = match words {
        [rest @ .., w] if one_of(w, &["should", "would", "could", "just"]) => rest.last(),
        _ => words.last(),
    };
    subject.is_some_and(|w| one_of(w, &["i", "we", "he", "she", "they", "it", "this"]))
}

// Keep a quoted phrase or inline code together so its contents are literal.
// Only open at a word boundary and allow apostrophes inside contractions.
// Control whitespace (especially newlines) still separates words.
fn words_outside_quotes(text: &str) -> Vec<&str> {
    let text = text.trim_end();
    let mut words = Vec::new();
    let mut start = 0;
    let mut quote = None;
    for (i, ch) in text.char_indices() {
        if ch.is_whitespace() && (quote.is_none() || ch != ' ') {
            if start < i {
                words.push(&text[start..i]);
            }
            start = i + ch.len_utf8();
        } else if quote == Some(ch) && !text[i + ch.len_utf8()..].starts_with(char::is_alphanumeric)
        {
            quote = None;
        } else if start == i && quote.is_none() {
            quote = match ch {
                '"' | '\'' | '`' => Some(ch),
                '“' | '„' => Some('”'),
                '‘' => Some('’'),
                '«' => Some('»'),
                _ => None,
            };
        }
    }
    if start < text.len() {
        words.push(&text[start..]);
    }
    words
}

fn capitalize_first(s: &mut String) {
    let mut out = String::with_capacity(s.len());
    let mut capitalized = false;
    for ch in s.chars() {
        if !capitalized && ch.is_alphabetic() {
            out.extend(ch.to_uppercase());
            capitalized = true;
        } else {
            out.push(ch);
        }
    }
    *s = out;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removes_standalone_fillers() {
        assert_eq!(cleanup("um so uh this you know works"), "So this works.");
    }

    #[test]
    fn removes_hesitations_even_with_recognizer_commas() {
        assert_eq!(
            cleanup("Um, can you uh, check the build?"),
            "Can you check the build?"
        );
        assert_eq!(
            cleanup("Erm, we should you know move it"),
            "We should move it."
        );
        assert_eq!(cleanup("Um, uh, erm"), "");
        assert_eq!(cleanup("the UM team"), "The UM team.");
        assert_eq!(
            cleanup("Wir treffen uns um 14 Uhr"),
            "Wir treffen uns um 14 Uhr."
        );
    }

    #[test]
    fn keeps_you_know_when_it_carries_meaning() {
        for line in [
            "Do you know why it failed?",
            "Would you know where the file is?",
            "How could you know that?",
            "Should you know the answer, send it.",
            "If you know the answer, tell me.",
            "You know the drill.",
            "Tell me everything you know",
            "Just so you know, it worked.",
            "The people you know will help.",
        ] {
            assert_eq!(strip_fillers(line), line);
        }
    }

    #[test]
    fn preserves_grammar_emphasis_numbers_and_identifiers() {
        for line in [
            "I had had enough",
            "She said that that was very very good",
            "No no no, stop",
            "Enter 0 0 3 3 and two two",
            "Use path_id path_id and dash dash",
            "Merge foarte foarte bine",
            "Nu nu vreau asta",
        ] {
            assert_eq!(strip_fillers(line), line);
        }
        assert_eq!(cleanup("I I found the uh the bug"), "I found the bug.");
    }

    #[test]
    fn leaves_quoted_speech_and_code_intact() {
        for literal in [
            r#""please um check the the build""#,
            "'that's uh correct'",
            "“a um the the”",
            "„te rog um acum”",
            "«la la la»",
            "`echo  um the the`",
        ] {
            assert_eq!(
                cleanup(&format!("say {literal} uh again")),
                format!("Say {literal} again.")
            );
        }
        assert_eq!(cleanup("don't uh delete it"), "Don't delete it.");
        assert_eq!(strip_fillers("keep `a\r\nb`"), "keep `a b`");
    }

    #[test]
    fn filler_inside_word_survives() {
        assert_eq!(cleanup("umbrella"), "Umbrella.");
    }

    #[test]
    fn collapses_immediate_repeat() {
        assert_eq!(cleanup("the the cat"), "The cat.");
    }

    #[test]
    fn collapses_spaces_and_keeps_existing_punctuation() {
        assert_eq!(cleanup("hello   world!"), "Hello world!");
    }

    #[test]
    fn empty_whitespace_input() {
        assert_eq!(cleanup("   "), "");
    }
}
