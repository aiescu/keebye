//! Whole-utterance literal expansions, separate from dictionary substitutions.
fn normalize(text: &str, word: fn(&str) -> String) -> String {
    text.trim()
        .trim_end_matches(['.', '?', '!', '…'])
        .split_whitespace()
        .map(word)
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn expand<'a>(text: &str, entries: &'a [(String, String)]) -> Option<&'a str> {
    let find = |word| {
        let key = normalize(text, word);
        entries.iter().find(|(trigger, expansion)| {
            !key.is_empty() && normalize(trigger, word) == key && !expansion.trim().is_empty()
        })
    };
    // The recognizer can write another apostrophe, or build an accented
    // letter another way, than the saved phrase.
    find(str::to_lowercase)
        .or_else(|| find(crate::dictionary::key))
        .map(|(_, expansion)| expansion.as_str())
}

pub fn validate(entries: &[(String, String)]) -> Result<(), String> {
    if entries.len() > 100 {
        return Err("Voice snippets are limited to 100 entries".into());
    }
    let mut keys = std::collections::HashSet::new();
    for (trigger, expansion) in entries {
        // Two spellings of one phrase stay allowed. This check covers every
        // saved row, so rejecting an old pair would block all settings.
        let key = normalize(trigger, str::to_lowercase);
        if key.is_empty() || trigger.chars().count() > 120 {
            return Err("Snippet triggers must contain text and be at most 120 characters".into());
        }
        if expansion.trim().is_empty() || expansion.chars().count() > 10000 {
            return Err(
                "Snippet expansions must contain text and be at most 10000 characters".into(),
            );
        }
        if !keys.insert(key) {
            return Err("Snippet triggers must be unique".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn whole_trigger_preserves_literal_multiline_and_internal_punctuation() {
        let entries = vec![("My reply".into(), "  Hello!\n\nRegards,\n  Me  ".into())];
        assert_eq!(
            expand(" MY   REPLY…?! ", &entries),
            Some("  Hello!\n\nRegards,\n  Me  ")
        );
        assert_eq!(expand("please my reply", &entries), None);
        assert_eq!(expand("my, reply", &entries), None);
        assert_eq!(expand("my reply extra", &entries), None);
    }
    #[test]
    fn a_phrase_fires_however_its_accents_and_apostrophes_are_written() {
        let saved = |phrase: &str| [(phrase.to_string(), "text".to_string())];
        for (phrase, heard) in [
            ("ștampila și ținta", "Ştampila şi ţinta."),
            ("ştampila şi ţinta", "Ștampila și ținta"),
            ("ștampila", "s\u{326}tampila"),
            ("s\u{327}tampila", "Ștampila!"),
            ("semnătura mea", "Semna\u{306}tura mea."),
            ("adresse de l'hôtel", "Adresse de l’ho\u{302}tel."),
            ("that's all", "That’s all."),
            ("that’s all", "that's all"),
            ("that's all", "That‘s ALL…"),
        ] {
            assert_eq!(expand(heard, &saved(phrase)), Some("text"), "{heard}");
        }
        // Another letter makes another word.
        for (phrase, heard) in [
            ("ștampila", "stampila"),
            ("stampila", "ștampila"),
            ("ținta", "tinta"),
            ("cafe", "café"),
            ("that's all", "thats all"),
        ] {
            assert_eq!(expand(heard, &saved(phrase)), None, "{heard}");
        }
    }
    #[test]
    fn two_saved_spellings_of_a_phrase_stay_valid_and_the_exact_one_wins() {
        let entries = [
            ("that's all".to_string(), "straight".to_string()),
            ("that’s all".to_string(), "curly".to_string()),
        ];
        assert!(validate(&entries).is_ok());
        assert_eq!(expand("That's all.", &entries), Some("straight"));
        assert_eq!(expand("That’s all.", &entries), Some("curly"));
        assert_eq!(expand("That‘s all.", &entries), Some("straight"));
    }
    #[test]
    fn rejects_invalid_and_duplicate_entries_with_character_limits() {
        for entries in [
            vec![("...".into(), "x".into())],
            vec![("x".into(), " \n".into())],
            vec![
                ("Reply!".into(), "a".into()),
                (" reply ".into(), "b".into()),
            ],
            vec![("a".repeat(121), "b".into())],
            vec![("a".into(), "b".repeat(10001))],
            (0..101).map(|i| (format!("key {i}"), "x".into())).collect(),
        ] {
            assert!(validate(&entries).is_err());
        }
        assert!(validate(&[("é".repeat(120), "é".repeat(10000))]).is_ok());
    }
}
