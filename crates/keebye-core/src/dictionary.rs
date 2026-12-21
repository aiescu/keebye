//! Personal replacements, applied once to whole words and phrases.
//! Keep spelling, punctuation and whitespace outside the matched span intact.

use std::collections::HashMap;
use std::ops::Range;

/// The same spelling can arrive from the keyboard or the speech model.
fn key(s: &str) -> String {
    let lower = s.to_lowercase();
    if lower.is_ascii() {
        return lower;
    }
    lower
        .chars()
        .map(|c| match c {
            '’' | '‘' | 'ʼ' => '\'',
            'ş' => 'ș',
            'ţ' => 'ț',
            other => other,
        })
        .collect()
}

struct Word {
    span: Range<usize>,
    key: String,
}

fn words(text: &str) -> Vec<Word> {
    let mut words = Vec::new();
    let mut chars = text.char_indices().peekable();
    let mut start = None;
    while let Some((i, c)) = chars.next() {
        // Keep contractions, emails, handles and technical names atomic.
        // A final sentence period or closing quote is still punctuation.
        let followed_by_letter = chars.peek().is_some_and(|(_, next)| next.is_alphanumeric());
        let internal = start.is_some() && matches!(c, '\'' | '’' | '‘' | 'ʼ');
        let connector = matches!(c, '.' | '-' | '@' | '#' | '/' | '\\' | '+');
        let part = c.is_alphanumeric()
            || c == '_'
            || ((internal || connector) && followed_by_letter)
            || (start.is_some() && matches!(c, '+' | '#' | '\u{0300}'..='\u{036f}'));
        if part {
            start.get_or_insert(i);
        } else if let Some(begin) = start.take() {
            words.push(Word {
                span: begin..i,
                key: key(&text[begin..i]),
            });
        }
    }
    if let Some(begin) = start {
        words.push(Word {
            span: begin..text.len(),
            key: key(&text[begin..]),
        });
    }
    words
}

struct Rule<'a> {
    rest: Vec<String>,
    write: &'a str,
}

/// Prefer the longest phrase, then the earliest entry. Group by first word
/// so unrelated entries aren't tested at every position in a long dictation.
pub fn apply(text: &str, entries: &[(String, String)]) -> String {
    if entries.is_empty() {
        return text.to_string();
    }
    let mut index: HashMap<String, Vec<Rule>> = HashMap::new();
    for (heard, write) in entries {
        let mut parts = heard.split_whitespace().map(key);
        if let Some(first) = parts.next() {
            index.entry(first).or_default().push(Rule {
                rest: parts.collect(),
                write,
            });
        }
    }
    for rules in index.values_mut() {
        rules.sort_by_key(|r| std::cmp::Reverse(r.rest.len()));
    }

    let tokens = words(text);
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    let mut i = 0;
    while let Some(word) = tokens.get(i) {
        let found = index.get(&word.key).and_then(|rules| {
            rules.iter().find(|r| {
                r.rest.iter().enumerate().all(|(j, expected)| {
                    let Some(next) = tokens.get(i + j + 1) else {
                        return false;
                    };
                    let gap = &text[tokens[i + j].span.end..next.span.start];
                    next.key == *expected && gap.chars().all(char::is_whitespace)
                })
            })
        });
        if let Some(rule) = found {
            out.push_str(&text[copied..word.span.start]);
            out.push_str(rule.write);
            i += rule.rest.len();
            copied = tokens[i].span.end;
        }
        i += 1;
    }
    out.push_str(&text[copied..]);
    out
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

    #[test]
    fn follows_the_speakers_spelling_across_scripts_and_apostrophes() {
        let entries = [
            e("Ștefan", "Ștefan I."),
            e("café", "Café"),
            e("αθήνα", "Αθήνα"),
            e("o'neil", "O’Neill"),
        ];
        assert_eq!(
            apply("ŞTEFAN, CAFÉ, ΑΘΉΝΑ, O’Neil!", &entries),
            "Ștefan I., Café, Αθήνα, O’Neill!"
        );
    }

    #[test]
    fn literal_terms_with_punctuation_work_and_shorter_keys_cannot_corrupt_them() {
        let entries = [
            e("node.js", "Node.js"),
            e("node", "server"),
            e("c", "see"),
            e("c++", "C++"),
            e("user", "admin"),
            e("don't", "do not"),
            e("don", "Dawn"),
            e("can", "tin"),
        ];
        assert_eq!(
            apply("‘Node.js’, node, c++ and C#; user_id /user/tmp user@example.com. Don, don’t, can’t.", &entries),
            "‘Node.js’, server, C++ and C#; user_id /user/tmp user@example.com. Dawn, do not, can’t."
        );
        assert_eq!(
            apply("node.js.org new-node @user #user", &entries),
            "node.js.org new-node @user #user"
        );
    }

    #[test]
    fn replacements_are_literal_single_pass_and_do_not_join_sentences() {
        let entries = [
            e("test", "QA"),
            e("test case", "Case"),
            e("QA", "Wrong"),
            e("TEST", "Duplicate"),
            e(" ", "Bad"),
            e("node dot js", "Node.js"),
        ];
        assert_eq!(
            apply(
                "test   CASE, test. Case test case! test, case? node dot js.",
                &entries
            ),
            "Case, QA. Case Case! QA, case? Node.js."
        );
    }
}
