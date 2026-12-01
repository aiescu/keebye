//! Rule-based cleanup — the enhancement stage, gated per-app. Pure text
//! grooming: strip filler words, collapse repeats and spaces, capitalize, and
//! add terminal punctuation.

/// Strip standalone filler words, collapse immediate word repeats, collapse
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

/// Steps 1–3 of [`cleanup`] only: strip standalone fillers ("um", "uh",
/// "erm", "you know"), collapse immediate word repeats, and join with single
/// spaces. No capitalization or punctuation. Also used on local-LLM output,
/// which sometimes keeps a filler the prompt asked it to remove.
pub fn strip_fillers(text: &str) -> String {
    let raw: Vec<&str> = text.split_whitespace().collect();

    // 1. Strip standalone fillers ("um", "uh", "erm", and two-word "you know").
    let mut words: Vec<&str> = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        let lower = raw[i].to_lowercase();
        if lower == "um" || lower == "uh" || lower == "erm" {
            i += 1;
            continue;
        }
        if lower == "you" && i + 1 < raw.len() && raw[i + 1].eq_ignore_ascii_case("know") {
            i += 2;
            continue;
        }
        words.push(raw[i]);
        i += 1;
    }

    // 2. Collapse immediate (case-insensitive) word repeats, keeping the first.
    let mut collapsed: Vec<&str> = Vec::with_capacity(words.len());
    for word in words {
        if collapsed
            .last()
            .is_some_and(|last| last.eq_ignore_ascii_case(word))
        {
            continue;
        }
        collapsed.push(word);
    }

    // 3. Join with single spaces (split_whitespace already trimmed + collapsed).
    collapsed.join(" ")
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
