//! Personal replacements, applied once to whole words and phrases.
//! Keep spelling, punctuation and whitespace outside the matched span intact.

use icu_normalizer::properties::CanonicalCombiningClassMapBorrowed;
use icu_normalizer::ComposingNormalizerBorrowed;
use std::collections::HashMap;
use std::ops::Range;

/// Remember the first word only when a personal rule actually supplied
/// it. A matching word elsewhere should never change sentence casing.
#[derive(Default)]
pub(crate) struct Initial(Option<String>);

impl Initial {
    pub fn remember<'a>(&mut self, before: &str, spelling: &'a str) -> &'a str {
        if self.0.is_none()
            && before
                .split_whitespace()
                .all(|w| crate::cleanup::is_hesitation(w.trim_end_matches([',', '.', '…'])))
        {
            self.0 = spelling.split_whitespace().next().map(str::to_owned);
        }
        spelling
    }

    /// Polish capitalizes prose and the shell lowercases commands. Undo
    /// only a case change to the same whole word. Never replay a rule.
    pub fn restore(&self, text: &mut String) {
        let Some(expected) = &self.0 else { return };
        let first = text
            .split(char::is_whitespace)
            .next()
            .unwrap_or("")
            .trim_end_matches([',', '.', ':', ';', '!', '?', '…']);
        let same = |word: &&str| {
            word.eq_ignore_ascii_case(expected)
                || !expected.is_ascii() && word.to_lowercase() == expected.to_lowercase()
        };
        let word = Some(first).filter(same).or(owner(first).filter(same));
        if let Some(word) = word {
            text.replace_range(..word.len(), expected);
        }
    }
}

/// A combining mark belongs to its word even when a Mac supplies a
/// decomposed name. Keep the original byte offsets for previews and edits.
pub(crate) fn combining_mark(c: char) -> bool {
    c >= '\u{0300}' && (c <= '\u{036f}' || CanonicalCombiningClassMapBorrowed::new().get_u8(c) != 0)
}

pub(crate) fn word_character(c: char) -> bool {
    c.is_alphanumeric() || combining_mark(c)
}

/// The "Kristy" in "Kristy's". A rule for a name also covers its possessive,
/// but a rule for "it" must never split a contraction such as "it's".
fn owner(word: &str) -> Option<&str> {
    let (name, ending) = word.rsplit_once(['\'', '’', '‘', 'ʼ'])?;
    let contraction = [
        "it", "that", "let", "what", "who", "there", "here", "he", "she", "how", "where", "when",
        "why", "one",
    ]
    .iter()
    .any(|w| name.eq_ignore_ascii_case(w));
    (ending.eq_ignore_ascii_case("s") && !contraction).then_some(name)
}

/// Compose only lookup keys. Never strip accents, use compatibility
/// normalization, or change the spelling inserted by a personal rule.
pub(crate) fn key(s: &str) -> String {
    if s.is_ascii() {
        return s.to_ascii_lowercase();
    }
    let lower = ComposingNormalizerBorrowed::new_nfc()
        .normalize(s)
        .to_lowercase();
    if !lower.contains(['’', '‘', 'ʼ', 'ş', 'ţ']) {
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

/// Protected byte ranges shared by the dictionary, name hints and product
/// corrections. An address or code example can contain many apparent words.
#[derive(Default)]
pub(crate) struct Protected(Vec<Range<usize>>);

impl Protected {
    pub(crate) fn literals(text: &str) -> Self {
        let mut spans = Self::default();
        if !text.contains(['`', ':', '?', '#']) && !text.contains("www.") {
            return spans;
        }
        let mut offset = 0;
        let mut fence = None;
        for chunk in text.split_inclusive(char::is_whitespace) {
            let start = offset;
            offset += chunk.len();
            // "Is it in session.rs?" only ends a question. A query or an
            // anchor has a letter or a digit after its mark.
            let address = chunk.contains("://")
                || chunk.contains("www.")
                || chunk.split_once(['?', '#']).is_some_and(|(host, rest)| {
                    host.contains(['.', '/', ':']) && rest.contains(char::is_alphanumeric)
                });
            if fence.is_none() && address && !chunk.contains('`') {
                spans.0.push(start..offset);
                continue;
            }

            // Match backtick runs of the same length across words and
            // lines. Leave the prose on either side available for correction.
            let mut rest = chunk;
            while let Some((_, tail)) = rest.split_once('`') {
                rest = tail.trim_start_matches('`');
                let length = 1 + tail.len() - rest.len();
                let end = offset - rest.len();
                match fence {
                    None => fence = Some((end - length, length)),
                    Some((from, n)) if n == length => {
                        spans.0.push(from..end);
                        fence = None;
                    }
                    _ => {}
                }
            }
        }
        if let Some((start, _)) = fence {
            spans.0.push(start..text.len());
        }
        spans
    }

    pub(crate) fn contains(&self, offset: usize) -> bool {
        let i = self.0.partition_point(|span| span.end <= offset);
        self.0.get(i).is_some_and(|span| span.contains(&offset))
    }
}

/// Both name recognizers alternate words and separators. Inspect the
/// separators immediately outside a candidate, preserving a final period.
#[derive(PartialEq)]
pub(crate) enum Boundary {
    Identifier,
    Contraction,
    Whole,
}

pub(crate) fn boundary<'a, T>(
    left: &[T],
    right: &[T],
    text: impl Fn(&T) -> &'a str + Copy,
) -> Boundary {
    let before = left.last().map(text).unwrap_or_default();
    let after = right.first().map(text).unwrap_or_default();
    let joiners = ['_', '-', '@', '#', '/', '\\', '+'];
    let apostrophe = |s: &str| matches!(s, "'" | "’" | "‘" | "ʼ");
    // A dictionary rule also covers a possessive that ends the word.
    let possessive = || {
        text(&right[1]).eq_ignore_ascii_case("s")
            && boundary(&[], &right[2..], text) == Boundary::Whole
    };
    if before.ends_with(joiners)
        || before.ends_with('.')
        || after.starts_with(joiners)
        || (after == "." && right.len() > 1)
    {
        Boundary::Identifier
    } else if (left.len() > 1 && apostrophe(before))
        || (right.len() > 1 && apostrophe(after) && !possessive())
    {
        // A built-in name can keep any other ending, but a whole-word
        // dictionary rule wouldn't match that spelling in History.
        Boundary::Contraction
    } else {
        Boundary::Whole
    }
}

fn normalized(s: &str) -> Vec<String> {
    s.split_whitespace().map(key).collect()
}

/// Look up only a complete name produced by automatic correction. Running
/// the dictionary on the whole transcript again would cascade personal rules
/// and turn parts of a newly formed product name into unrelated words.
/// Build the index only if a name actually changes.
pub(crate) fn name_spellings<'a>(
    entries: &'a [(String, String)],
) -> impl FnMut(&str) -> Option<&'a str> {
    let mut names = HashMap::new();
    move |name| {
        if entries.is_empty() {
            return None;
        }
        if names.is_empty() {
            for (heard, write) in entries {
                names.entry(normalized(heard)).or_insert(write.as_str());
            }
        }
        names.get(&normalized(name)).copied()
    }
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
            || (start.is_some() && (matches!(c, '+' | '#') || combining_mark(c)));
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
    rest: Vec<&'a str>,
    write: &'a str,
    form: Form,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Form {
    Exact,
    Possessive,
    Dotted,
    Spelled,
    Joined,
}

fn inline_spaces(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| matches!(c, ' ' | '\t' | '\u{a0}' | '\u{202f}'))
}

/// Models sometimes insert a space inside a name such as "Next. js".
/// Only remove it if the saved pair explicitly spells that dotted name.
fn dotted_name(first: &str, rest: &[&str], write: &str) -> bool {
    let [suffix] = rest else { return false };
    first.chars().all(word_character)
        && first.chars().any(char::is_alphabetic)
        && (2..=4).contains(&suffix.len())
        && suffix.bytes().all(|c| c.is_ascii_alphabetic())
        && write
            .split_once('.')
            .is_some_and(|(stem, end)| key(stem) == first && end.eq_ignore_ascii_case(suffix))
}

/// "view dot tsx" and "view dot t s x" are interchangeable only when
/// the person saved the matching spelling "View.tsx". Without "dot",
/// the saved spelling must explicitly end in capitals, as in "OpenAI".
fn initials<'a>(
    first: &str,
    mut parts: std::str::SplitWhitespace<'_>,
    write: &'a str,
    rest: &mut Vec<&'a str>,
    lookup: &mut impl FnMut(&str) -> Option<&'a str>,
) -> Option<Rule<'a>> {
    let (stem, end) = write.split_at_checked(first.len())?;
    if stem.len() < 2
        || !stem.eq_ignore_ascii_case(first)
        || !stem.bytes().all(|c| c.is_ascii_alphanumeric())
        || !stem.starts_with(|c: char| c.is_ascii_alphabetic())
    {
        return None;
    }
    let dotted = end.starts_with('.');
    let suffix = end.strip_prefix('.').unwrap_or(end);
    if !(2..=4).contains(&suffix.len())
        || !suffix.bytes().all(|c| c.is_ascii_alphabetic())
        || (!dotted && !suffix.bytes().all(|c| c.is_ascii_uppercase()))
    {
        return None;
    }
    // Reuse the phrase buffer until every part is present. Many entries
    // can start with the same two words, such as "index dot".
    rest.clear();
    if dotted {
        if !parts.next()?.eq_ignore_ascii_case("dot") {
            return None;
        }
        rest.push(lookup("dot")?);
    }
    let letters = (0..suffix.len()).map(|i| &suffix[i..i + 1]);
    let form = if parts.clone().next()?.eq_ignore_ascii_case(suffix) {
        parts.next();
        for letter in letters {
            rest.push(lookup(letter)?);
        }
        Form::Spelled
    } else {
        for letter in letters {
            if !parts.next()?.eq_ignore_ascii_case(letter) {
                return None;
            }
        }
        rest.push(lookup(suffix)?);
        Form::Joined
    };
    parts.next().is_none().then(|| Rule {
        rest: std::mem::take(rest),
        write,
        form,
    })
}

pub fn apply(text: &str, entries: &[(String, String)]) -> String {
    apply_tracking(text, entries, None, &mut Initial::default())
}

/// When project names are active, mark the exact occurrences the user
/// already spelled. An identical word elsewhere can still be corrected.
pub(crate) fn apply_tracking(
    text: &str,
    entries: &[(String, String)],
    personal: Option<&mut Protected>,
    initial: &mut Initial,
) -> String {
    if entries.is_empty() {
        return text.to_string();
    }
    replace(text, entries.iter(), personal, initial)
}

/// Only a whole phrase can bridge a name correction or a removed filler.
/// Individual rules already ran on speech and on complete generated names.
pub(crate) fn apply_phrases(text: &str, entries: &[(String, String)]) -> String {
    replace(
        text,
        entries
            .iter()
            .filter(|(heard, _)| heard.split_whitespace().nth(1).is_some()),
        None,
        &mut Initial::default(),
    )
}

fn replace<'a>(
    text: &str,
    entries: impl Iterator<Item = &'a (String, String)>,
    mut personal: Option<&mut Protected>,
    initial: &mut Initial,
) -> String {
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    for_each_match(text, entries, |span, write| {
        let span = with_full_stop(text, span, write);
        out.push_str(&text[copied..span.start]);
        if let Some(personal) = &mut personal {
            personal.0.push(out.len()..out.len() + write.len());
        }
        out.push_str(initial.remember(&out, write));
        copied = span.end;
    });
    out.push_str(&text[copied..]);
    out
}

/// "I work at acme." with the spelling "ACME Inc." needs one full stop, not two.
/// The three of an ellipsis stay.
fn with_full_stop(text: &str, span: Range<usize>, write: &str) -> Range<usize> {
    let rest = text[span.end..].strip_prefix('.');
    let single = rest.is_some_and(|r| !r.starts_with(|c: char| c == '.' || word_character(c)));
    let end = span.end + usize::from(single && write.ends_with('.'));
    span.start..end
}

/// Prefer the longest phrase, then the exact words over a possessive, then
/// the earliest entry. Group by first word so unrelated entries aren't
/// tested at every position in a long dictation.
fn for_each_match<'a>(
    text: &str,
    entries: impl IntoIterator<Item = &'a (String, String)>,
    mut visit: impl FnMut(Range<usize>, &str),
) {
    let literals = Protected::literals(text);
    let mut tokens = words(text);
    tokens.retain(|word| !literals.contains(word.span.start));
    if tokens.is_empty() {
        return;
    }

    // Index the short utterance. A saved phrase can only match if all
    // its words occur here. Reuse a single buffer for ASCII lookups.
    let mut index: HashMap<&str, Vec<Rule>> = tokens
        .iter()
        .map(|w| (w.key.as_str(), Vec::new()))
        .collect();
    let ascii_only = tokens.iter().all(|w| w.key.is_ascii());
    let mut scratch = String::new();
    let mut rest = Vec::new();
    // Alternate spacing can only matter if the transcript contains two
    // initials, a short capitalized acronym, or a spoken extension.
    let may_spell = tokens.windows(2).any(|pair| {
        let next = &pair[1];
        match next.key.len() {
            1 => pair[0].key.len() == 1,
            2..=4 => {
                pair[0].key == "dot"
                    || text[next.span.clone()]
                        .bytes()
                        .all(|c| c.is_ascii_uppercase())
            }
            _ => false,
        }
    });
    let mut variants = Vec::new();
    let may_own = tokens.iter().any(|w| owner(&w.key).is_some());
    'entries: for (heard, write) in entries {
        let mut candidate = |word: &str| {
            if word.is_ascii() {
                scratch.clear();
                scratch.push_str(word);
                scratch.make_ascii_lowercase();
            } else if ascii_only && word.chars().any(combining_mark) {
                // A decomposed accent cannot disappear under NFC. Other
                // non-ASCII symbols, such as curly apostrophes, can match.
                return None;
            } else {
                scratch = key(word);
            }
            index.get_key_value(scratch.as_str()).map(|(&w, _)| w)
        };
        // A replacement without letters, such as "$", can't own anything.
        if may_own && write.contains(char::is_alphanumeric) {
            let heard = format!("{}'s", heard.trim_end());
            let words: Option<Vec<&str>> = heard.split_whitespace().map(&mut candidate).collect();
            let owned = words.filter(|words| words.last().copied().and_then(owner).is_some());
            if let Some(mut rest) = owned {
                let first = rest.remove(0);
                let form = Form::Possessive;
                variants.push((first, Rule { rest, write, form }));
            }
        }
        let mut parts = heard.split_whitespace();
        let Some(head) = parts.next() else { continue };
        let dotted = head.ends_with('.');
        let Some(first) = candidate(head.strip_suffix('.').unwrap_or(head)) else {
            continue;
        };
        if may_spell && !dotted {
            if let Some(variant) = initials(first, parts.clone(), write, &mut rest, &mut candidate)
            {
                variants.push((first, variant));
            }
        }
        rest.clear();
        for word in parts {
            let Some(found) = candidate(word) else {
                continue 'entries;
            };
            rest.push(found);
        }
        if dotted && !dotted_name(first, &rest, write) {
            continue;
        }
        index.entry(first).or_default().push(Rule {
            rest: std::mem::take(&mut rest),
            write,
            form: if dotted { Form::Dotted } else { Form::Exact },
        });
    }
    // Stable sort preserves explicit rules on the same span.
    for (first, variant) in variants {
        index.entry(first).or_default().push(variant);
    }
    for rules in index.values_mut() {
        rules.sort_by_key(|r| std::cmp::Reverse(r.rest.len()));
    }

    let mut i = 0;
    while let Some(word) = tokens.get(i) {
        let found = index.get(word.key.as_str()).and_then(|rules| {
            rules.iter().find(|r| {
                // Never consume the first letters of a longer initialism.
                if r.form == Form::Spelled {
                    let end = i + r.rest.len();
                    if tokens.get(end + 1).is_some_and(|next| {
                        next.key.len() == 1
                            && inline_spaces(&text[tokens[end].span.end..next.span.start])
                    }) {
                        return false;
                    }
                }
                r.rest.iter().enumerate().all(|(j, expected)| {
                    let Some(next) = tokens.get(i + j + 1) else {
                        return false;
                    };
                    let gap = &text[tokens[i + j].span.end..next.span.start];
                    if next.key != *expected {
                        return false;
                    }
                    match r.form {
                        Form::Exact | Form::Possessive => gap.chars().all(char::is_whitespace),
                        Form::Dotted => gap.strip_prefix('.').is_some_and(inline_spaces),
                        // "do i t" → "DoIT" must never consume "do it".
                        Form::Joined if r.rest.len() == 1 => {
                            inline_spaces(gap)
                                && text[next.span.clone()]
                                    .bytes()
                                    .all(|c| c.is_ascii_uppercase())
                        }
                        _ => inline_spaces(gap),
                    }
                })
            })
        });
        if let Some(rule) = found {
            i += rule.rest.len();
            let last = &tokens[i].span;
            let mut end = last.end;
            // Keep the ending as it was spoken, unless the replacement has
            // its own, as in "McDonald's".
            if rule.form == Form::Possessive && owner(rule.write).is_none() {
                end = last.start + owner(&text[last.clone()]).map_or(last.len(), str::len);
            }
            visit(word.span.start..end, rule.write);
        }
        i += 1;
    }
}

/// A saved rule must be able to match what was typed in the "Heard as"
/// field. A literal command or a paragraph belongs in a voice snippet.
fn validate(heard: &str, write: &str) -> Result<(), String> {
    let literal = heard.trim();
    let mut matched = false;
    for_each_match(
        literal,
        &[(literal.to_string(), write.to_string())],
        |span, _| {
            matched = span == (0..literal.len());
        },
    );
    if !literal.chars().any(char::is_alphanumeric) || !matched {
        return Err("Use a word or phrase without enclosing punctuation.".into());
    }
    if write.trim().is_empty() || write.chars().any(char::is_control) {
        return Err("Enter a single line of replacement text.".into());
    }
    Ok(())
}

/// Older settings may contain conflicting or unusable rules. Keep them
/// editable and removable, but never let a new one silently lose to another.
pub fn validate_update(
    before: &[(String, String)],
    after: &[(String, String)],
) -> Result<(), String> {
    if before == after {
        return Ok(());
    }
    let mut existing = HashMap::new();
    for row in before {
        *existing.entry(row).or_insert(0usize) += 1;
    }
    let mut counts = HashMap::new();
    for (heard, _) in after {
        *counts.entry(normalized(heard)).or_insert(0usize) += 1;
    }
    for row in after {
        if let Some(n) = existing.get_mut(row).filter(|n| **n > 0) {
            *n -= 1;
            continue;
        }
        let (heard, write) = row;
        validate(heard, write)?;
        if counts[&normalized(heard)] > 1 {
            return Err("This phrase already has a replacement. Edit it in Dictionary.".into());
        }
    }
    Ok(())
}

/// Preview exactly one proposed replacement. Never replay the full dictionary
/// over history, where existing rules have already been applied.
/// Return the untouched pieces. Joining them with the proposed spelling
/// reconstructs the result and identifies the precise changes without
/// converting Rust byte offsets to JavaScript string indices.
pub fn preview(text: &str, heard: String, written: String) -> Result<Vec<String>, String> {
    validate(&heard, &written)?;
    let mut parts = Vec::new();
    let mut copied = 0;
    for_each_match(text, &[(heard, written)], |span, write| {
        let span = with_full_stop(text, span, write);
        if &text[span.clone()] != write {
            parts.push(text[copied..span.start].to_owned());
            copied = span.end;
        }
    });
    if parts.is_empty() {
        return Err("Choose a whole word or phrase and a different spelling.".into());
    }
    parts.push(text[copied..].to_owned());
    Ok(parts)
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
    fn large_dictionaries_keep_order_and_require_contiguous_terms() {
        let mut entries: Vec<_> = (0..2_000)
            .map(|i| e(&format!("please build project{i}"), "different"))
            .collect();
        entries.extend([
            e("please build", "short"),
            e("Please build now", "first"),
            e("PLEASE BUILD NOW", "second"),
            e("don’t build", "skip"),
            e("Cafe\u{301}", "espresso"),
            e("do not", "never"),
        ]);
        assert_eq!(
            apply(
                "Please build now, don't build. Please build. Do, not cafe.",
                &entries
            ),
            "first, skip. short. Do, not cafe."
        );
        assert_eq!(
            apply("Please build project1999. Café? `do not`.", &entries),
            "different. espresso? `do not`."
        );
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
    fn canonical_spellings_preserve_original_spans_and_replacement_bytes() {
        let written = "S\u{326}ablon.Mac";
        for (heard, speech, control) in [
            ("Ștefan", "S\u{327}TEFAN", "Stefan"),
            ("StraDă", "STRADA\u{306}", "strada"),
            ("T\u{326}ara", "ŢARA", "Tara"),
            ("Iaşi", "IAS\u{326}I", "Iașiului"),
            (
                "don't edit încă",
                "don’t EDIT i\u{302}nca\u{306}",
                "don't edit inca",
            ),
            ("Léa D'Amour", "Le\u{301}a D’Amour", "Léa, D'Amour"),
            ("Cafe\u{301}", "Café", "cafe"),
            ("ήλιος", "η\u{301}λιος", "ηλιος"),
            ("йога", "и\u{306}ога", "иога"),
            ("ガラス", "カ\u{3099}ラス", "カラス"),
            ("Șablon.ts", "S\u{326}ablon.ts", "Șablon.ts.bak"),
            ("C++", "c++", "C++20"),
            ("C#", "c#", "C#-sdk"),
            ("Node.js", "NODE.JS", "node.js.org"),
        ] {
            let rule = e(heard, written);
            let raw = format!("🦊 {speech}, nu {control}! `{speech}` și {speech}.");
            let expected = format!("🦊 {written}, nu {control}! `{speech}` și {written}.");
            assert_eq!(
                apply(&raw, std::slice::from_ref(&rule)),
                expected,
                "{heard}"
            );
            let parts = preview(&raw, rule.0, rule.1).unwrap();
            assert_eq!(parts.len(), 3);
            assert_eq!(parts.join(written), expected);
        }
    }

    #[test]
    fn canonical_duplicates_are_rejected_without_invalidating_legacy_rows() {
        let nfc = e("Ștefan și Ana", "one");
        let nfd = e("S\u{327}TEFAN  s\u{326}i ANA", "two");
        let legacy = [nfc.clone(), nfd.clone()];
        assert!(validate_update(std::slice::from_ref(&nfc), &legacy).is_err());
        assert!(validate_update(&legacy, std::slice::from_ref(&nfd)).is_ok());
        assert!(validate_update(&[], &[nfc, e("Stefan si Ana", "three")]).is_ok());
        assert_eq!(apply("Ştefan și Ana", &legacy), "one");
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
    fn a_rule_for_a_name_corrects_its_possessive_and_keeps_the_ending() {
        for (heard, write, spoken, expected) in [
            (
                "kristy",
                "Christie",
                "Kristy's laptop is on Kristy’s desk, and the rest is KRISTY'S.",
                "Christie's laptop is on Christie’s desk, and the rest is Christie'S.",
            ),
            (
                "james",
                "Jaymes",
                "James's car, James' bike and James.",
                "Jaymes's car, Jaymes' bike and Jaymes.",
            ),
            (
                "geek bye",
                "GeekBye",
                "Open geek bye's site, not geek's bye.",
                "Open GeekBye's site, not geek's bye.",
            ),
            (
                "sales board",
                "Revenue Dashboard",
                "“The sales board’s numbers” (sales board's)",
                "“The Revenue Dashboard’s numbers” (Revenue Dashboard's)",
            ),
            (
                "Ștefan",
                "Stephen",
                "S\u{326}tefan’s and Ştefan's notes",
                "Stephen’s and Stephen's notes",
            ),
            ("o'neil", "O'Neill", "O’Neil's idea", "O'Neill's idea"),
            ("node.js", "Node.js", "node.js's docs", "Node.js's docs"),
        ] {
            let rule = e(heard, write);
            assert_eq!(apply(spoken, std::slice::from_ref(&rule)), expected);
            assert_eq!(
                preview(spoken, rule.0, rule.1).unwrap().join(write),
                expected
            );
        }
        // Another ending, a plural or a joined word is still a whole word.
        for spoken in [
            "the Kristys and the Kristys' house",
            "Kristy'll call, Kristy'd like it",
            "l'kristy, kristy'an",
            "the kristy-led team, Kristy/Anna, Kristy's-own, Anna/Kristy's",
            "`Kristy's` https://example.com/kristy's?q=kristy's",
            "the dollar's value",
        ] {
            let rules = [e("kristy", "Christie"), e("dollar", "$")];
            assert_eq!(apply(spoken, &rules), spoken);
        }
    }

    #[test]
    fn a_longer_or_exact_rule_wins_over_the_name_in_a_possessive() {
        let mut rules = vec![
            e("kristy", "one"),
            e("kristy's", "two"),
            e("kristy's desk", "three"),
            e("geek", "four"),
            e("geek bye", "five"),
            e("geek bye’s", "six"),
            e("bye's", "seven"),
        ];
        for _ in 0..2 {
            assert_eq!(
                apply(
                    "Kristy, Kristy’s, Kristy's desk. Geek's, geek bye, geek bye's, bye's, geek byes.",
                    &rules
                ),
                "one, two, three. four's, five, six, seven, four byes."
            );
            assert!(validate_update(&[], &rules).is_ok());
            rules.reverse();
        }
    }

    #[test]
    fn a_rule_never_splits_a_contraction() {
        for word in [
            "it", "that", "let", "what", "who", "there", "here", "he", "she", "how", "where",
            "when", "why", "one",
        ] {
            let rules = [e(word, "Wrong"), e(&format!("say {word}"), "Wrong")];
            let title = word[..1].to_uppercase() + &word[1..];
            let shout = word.to_uppercase();
            let text = format!(
                "{title}'s fine, {word}’s fine, say {word}'s, {shout}'S and {word}'d or {word}n't."
            );
            assert_eq!(apply(&text, &rules), text);
            assert_eq!(apply(&format!("{word}?"), &rules), "Wrong?");
            // A rule for the contraction itself still applies.
            let own = [e(&format!("{word}'s"), "Right")];
            assert!(validate_update(&[], &own).is_ok());
            assert_eq!(apply(&format!("{title}’s fine"), &own), "Right fine");
        }
    }

    #[test]
    fn a_replacement_with_its_own_ending_never_gets_a_second_one() {
        let rules = [e("mcdonald", "McDonald's"), e("trader joe", "Trader Joe’s")];
        assert_eq!(
            apply(
                "McDonald, McDonald's, mcdonald’s menu, trader joe and Trader Joe's.",
                &rules
            ),
            "McDonald's, McDonald's, McDonald's menu, Trader Joe’s and Trader Joe’s."
        );
        let [(heard, write), _] = rules;
        let parts = preview("McDonald's or mcdonald's", heard, write);
        assert_eq!(parts.unwrap(), ["McDonald's or ", ""]);
    }

    #[test]
    fn a_leading_alias_keeps_its_spelling_before_an_ending() {
        let project = crate::hints::names(&["zebracorn".to_string()], None, &[]);
        for (heard, write, spoken, expected) in [
            (
                "package runner",
                "pnpm",
                "Um, package runner's cache is full",
                "pnpm's cache is full.",
            ),
            ("wendys", "wendy's", "Wendys is open", "wendy's is open."),
            ("ștefan", "ștef", "Ştefan’s notes", "ștef’s notes."),
            (
                "zebracorn",
                "zebraCorn",
                "zebra corn's build failed",
                "zebraCorn's build failed.",
            ),
        ] {
            let mut initial = Initial::default();
            let rules = [e(heard, write)];
            let named = crate::hints::apply_with_dictionary(
                spoken,
                &project,
                &rules,
                &Default::default(),
                &mut initial,
            );
            let mut text = crate::cleanup::cleanup(&named, &Default::default());
            initial.restore(&mut text);
            assert_eq!(text, expected);
        }
    }

    #[test]
    fn a_saved_period_gap_matches_only_the_same_dotted_name() {
        let rows = [e("next. js", "Next.js"), e("firmă. js", "Firmă.js")];
        let text = "Use next. JS or firma\u{306}. js. Keep next js, next.js and next! js.";
        let expected = "Use Next.js or Firmă.js. Keep next js, next.js and next! js.";
        assert!(validate_update(&[], &rows).is_ok());
        assert_eq!(apply(text, &rows), expected);
        let parts = preview(text, "next. js".into(), "Next.js".into()).unwrap();
        assert_eq!(parts.join("Next.js"), text.replace("next. JS", "Next.js"));
        for control in [
            "next.\njs",
            "next. \u{2029}js",
            "next... js",
            "next. js.org",
            "next. js2",
            "next? js",
            "next. js's",
            "/next. js",
            "https://host/next. js",
            "`next. js`",
        ] {
            assert_eq!(apply(control, &rows), control);
        }
        for entry in [
            e("next. js", "different"),
            e("next. js", "next-js"),
            e("next. js", "next.jsx"),
            e("next. js.", "next.js"),
            e("next.\njs", "next.js"),
            e("next. js now", "next.js"),
        ] {
            assert!(validate_update(&[], &[entry]).is_err());
        }
    }

    #[test]
    fn technical_spellings_allow_exact_initials_with_or_without_spaces() {
        for (heard, write, spoken) in [
            ("next dot js", "Next.js", "next dot J S"),
            ("view dot t s x", "View.tsx", "view dot tsx"),
            ("postgre sql", "PostgreSQL", "postgre S Q L"),
            ("open a i", "OpenAI", "open AI"),
        ] {
            let text = format!("Use {spoken} or {heard}.");
            let expected = format!("Use {write} or {write}.");
            let row = e(heard, write);
            assert_eq!(apply(&text, std::slice::from_ref(&row)), expected);
            assert_eq!(preview(&text, row.0, row.1).unwrap().join(write), expected);
        }
    }

    #[test]
    fn initials_never_join_ordinary_words_or_displace_a_saved_spelling() {
        let rows = [
            e("do i t", "DoIT"),
            e("git hub", "GitHub"),
            e("next dot js", "Next.js"),
            e("postgre sql", "Wrong"),
            e("view dot tsx", "View.tsx"),
            e("view dot t s x", "Chosen"),
            e("View.tsx", "Later"),
        ];
        let text = "do it, git h u b, postgre s q l. next dot. j s, next\ndot j s. next dot j s x.";
        assert_eq!(apply(text, &rows), text);
        assert_eq!(apply("view dot T S X", &rows), "Chosen");
        assert_eq!(
            apply("view dot T S X", &[rows[6].clone(), rows[4].clone()]),
            "View.tsx"
        );
        for literal in [
            "`next dot j s`",
            "https://org?q=next dot j s",
            "/next dot j s",
            "next dot j s.test",
        ] {
            assert_eq!(apply(literal, &rows), literal);
        }
    }

    #[test]
    fn corrections_avoid_code_and_url_contents_in_preview_and_dictation() {
        let rule = e("key", "changed");
        let text = concat!(
            "Use key, `git add key` and https://example.com/search?q=key&key=1. ",
            "Also example.org/a?x=key, (http://localhost:3000/#/key), ",
            "Și ```sh\necho key\n``` then KEY."
        );
        let expected = text
            .replace("Use key", "Use changed")
            .replace("then KEY", "then changed");
        assert_eq!(apply(text, std::slice::from_ref(&rule)), expected);
        let parts = preview(text, rule.0, rule.1).unwrap();
        assert_eq!(parts.len(), 3);
        assert_eq!(parts.join("changed"), expected);
        assert!(preview("Keep `key`.", "key".into(), "changed".into()).is_err());
    }

    #[test]
    fn a_name_at_the_end_of_a_question_is_not_an_address() {
        use crate::devtext::{self, Context, Target};
        let agent = Context {
            target: Target::Agent,
            files: vec!["src/session.rs".into(), "package.json".into()],
        };
        for (spoken, expected) in [
            (
                "Can you look at session.rs?",
                "Can you look at @src/session.rs?",
            ),
            (
                "Did you change (session.rs)?",
                "Did you change (@src/session.rs)?",
            ),
            (
                "Should I edit session.rs or package.json?!",
                "Should I edit @src/session.rs or @package.json?!",
            ),
            (
                "Why is session.rs?raw=1 there?",
                "Why is session.rs?raw=1 there?",
            ),
            (
                "See example.com/session.rs#L10 or https://example.com/session.rs?",
                "See example.com/session.rs#L10 or https://example.com/session.rs?",
            ),
        ] {
            assert_eq!(devtext::apply(spoken, &agent).0, expected);
        }

        let rule = e("acme.com", "Acme.com");
        let text = "Is it acme.com? Not acme.com?from=acme.com or acme.com#team.";
        let expected = text.replacen("acme.com", "Acme.com", 1);
        assert_eq!(apply(text, std::slice::from_ref(&rule)), expected);
        assert_eq!(
            preview(text, rule.0, rule.1).unwrap().join("Acme.com"),
            expected
        );
    }

    #[test]
    fn only_the_code_span_is_literal_even_without_word_spaces() {
        let entries = [e("key", "changed")];
        assert_eq!(
            apply("key,`key`,key? ``key ` key`` key. `key", &entries),
            "changed,`key`,changed? ``key ` key`` changed. `key"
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
    #[test]
    fn reject_unmatchable_terms_or_new_collisions_but_accept_legacy_rows() {
        let saved = vec![
            e("Ştefan", "Steve"),
            e("legacy", "first"),
            e("Legacy", "second"),
        ];
        let adding = |heard: &str, write: &str| {
            let mut next = saved.clone();
            next.push(e(heard, write));
            validate_update(&saved, &next)
        };
        assert!(adding("  ȘTEFAN  ", "Stefan").is_err());
        assert!(adding("foo, bar", "foo").is_err());
        assert!(adding("...", "abc").is_err());
        assert!(adding("name", "   ").is_err());
        assert!(adding("ok", "hi\rbye").is_err());
        assert!(adding("node.js", "Node.js").is_ok());
        assert!(validate_update(&saved, &saved[1..]).is_ok());
        assert!(validate_update(&saved, &[e("Ștefan", "Ștefan")]).is_ok());
        assert!(validate_update(
            &[e("new   name", "A")],
            &[e("New name", "B"), e("new name", "A")]
        )
        .is_err());
    }

    #[test]
    fn preview_shows_every_matching_term_or_an_actionable_error() {
        let preview = |heard: &str| {
            super::preview(
                "Try Bix. BIX works, Bixby stays.",
                heard.into(),
                "Bics".into(),
            )
        };
        assert_eq!(
            preview("bix").unwrap(),
            ["Try ", ". ", " works, Bixby stays."]
        );
        let original = "gitlab 🦊 GitLab și GITLAB";
        let parts = super::preview(original, "gitlab".into(), "GitLab".into()).unwrap();
        assert_eq!(parts, ["", " 🦊 GitLab și ", ""]);
        assert_eq!(
            parts.join("GitLab"),
            apply(original, &[e("gitlab", "GitLab")])
        );
        assert!(preview("bi").is_err());
        assert!(preview("not here").is_err());
        assert!(preview("").is_err());
        assert!(super::preview("a", "a".into(), "a".into()).is_err());
    }

    #[test]
    fn a_spelling_with_its_own_full_stop_does_not_get_a_second_one() {
        let rules = [e("acme", "ACME Inc."), e("acme inc", "ACME Inc.")];
        for (said, typed) in [
            (
                "I work at acme. We ship tomorrow.",
                "I work at ACME Inc. We ship tomorrow.",
            ),
            ("I work at ACME Inc.", "I work at ACME Inc."),
            ("Is it acme?", "Is it ACME Inc.?"),
            ("Well, acme... maybe.", "Well, ACME Inc.... maybe."),
        ] {
            assert_eq!(apply(said, &rules), typed);
        }
        // History shows the same text before the rule is saved.
        let parts = super::preview("Call acme.", "acme".into(), "ACME Inc.".into()).unwrap();
        assert_eq!(parts.join("ACME Inc."), "Call ACME Inc.");
    }
}
