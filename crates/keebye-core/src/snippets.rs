//! Whole-utterance literal expansions, separate from dictionary substitutions.
fn normalize(text: &str) -> String {
    text.trim()
        .trim_end_matches(['.', '?', '!', '…'])
        .split_whitespace()
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn expand<'a>(text: &str, entries: &'a [(String, String)]) -> Option<&'a str> {
    let key = normalize(text);
    if key.is_empty() {
        return None;
    }
    entries
        .iter()
        .find(|(trigger, expansion)| normalize(trigger) == key && !expansion.trim().is_empty())
        .map(|(_, expansion)| expansion.as_str())
}

pub fn validate(entries: &[(String, String)]) -> Result<(), String> {
    if entries.len() > 100 {
        return Err("Voice snippets are limited to 100 entries".into());
    }
    let mut keys = std::collections::HashSet::new();
    for (trigger, expansion) in entries {
        let key = normalize(trigger);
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
