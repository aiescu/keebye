//! What a search in saved dictations finds.

use crate::dictionary;

/// Text as a search compares it. Like the dictionary it ignores letter case in
/// every script, and takes each accented letter and apostrophe as one however
/// it was typed. A search also finds part of a word, so a sigma counts as the
/// same letter at the end of one, and ß as the SS it becomes in capitals.
pub fn folded(text: &str) -> String {
    let key = dictionary::key(text);
    if key.contains(['ς', 'ß']) {
        key.replace('ς', "σ").replace('ß', "ss")
    } else {
        key
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letter_case_is_ignored_in_every_script() {
        for (typed, saved) in [
            ("invoice", "INVOICE"),
            ("știu", "ȘTIU"),
            ("über", "Über"),
            ("STRASSE", "Straße"),
            ("привет", "Привет"),
            ("її", "ЇЇ"),
            ("ΟΔΌΣ", "Οδός"),
            ("łódź", "ŁÓDŹ"),
        ] {
            assert_eq!(folded(typed), folded(saved), "{typed}");
        }
    }

    #[test]
    fn part_of_a_word_is_found_whatever_letter_it_ends_with() {
        assert!(folded("Προσοχή!").contains(&folded("ΠΡΟΣ")));
        assert!(folded("Großartig").contains(&folded("GROSS")));
    }

    #[test]
    fn the_same_letter_typed_another_way_matches() {
        // A decomposed name, Romanian cedilla letters, a curly apostrophe.
        assert_eq!(folded("Zoe\u{308}"), folded("Zoë"));
        assert_eq!(folded("şi ţara"), folded("și țara"));
        assert_eq!(folded("don’t"), folded("don't"));
        // Different letters stay different.
        assert_ne!(folded("tata"), folded("tată"));
    }
}
