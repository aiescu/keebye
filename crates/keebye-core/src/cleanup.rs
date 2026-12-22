//! Rule-based cleanup — the enhancement stage, gated per-app. Pure text
//! grooming: strip hesitations, collapse likely stutters and spaces, capitalize, and
//! add terminal punctuation.

/// Clean up running prose. Preserve the spelling of a leading identifier
/// and avoid appending a full stop to a standalone path, address or name.
pub fn cleanup(text: &str) -> String {
    let mut result = strip_fillers(text);
    let Some(first) = result.split_whitespace().next() else {
        return result;
    };
    if looks_like_identifier(first) {
        if first.len() == result.len() {
            return result;
        }
    } else if let Some(ch) = first.chars().next().filter(|ch| ch.is_lowercase()) {
        result.replace_range(..ch.len_utf8(), &ch.to_uppercase().collect::<String>());
    }

    if result
        .chars()
        .next_back()
        .is_some_and(char::is_alphanumeric)
    {
        result.push('.');
    }
    result
}

// Dictionary replacements, file mentions and product names arrive here
// already spelled as intended. Don't turn iCloud into ICloud or @src into @Src.
pub(crate) fn looks_like_identifier(word: &str) -> bool {
    let word = word.trim_end_matches('.');
    word.starts_with("--")
        || word.contains(['@', '_', '/', '\\', '.', '(', '='])
        || (word.starts_with(char::is_lowercase)
            && word.chars().any(|c| c.is_uppercase() || c.is_ascii_digit()))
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
        // The recognizer often adds a comma. Keep acronyms (UM).
        let bare = if words.is_empty() {
            word.trim_end_matches([',', '.', '…'])
        } else {
            word.strip_suffix(',').unwrap_or(word)
        };
        let hesitation = is_hesitation(bare) && !um_is_a_word(&raw, i);
        // "We should you know move it" is a hesitation. A blanket
        // removal would also delete the verb in "do you know why?".
        let aside = word.eq_ignore_ascii_case("you")
            && next.is_some_and(|s| s.trim_end_matches(',').eq_ignore_ascii_case("know"))
            && i + 2 < raw.len()
            && follows_subject(&words);
        if hesitation || aside {
            i += if aside { 2 } else { 1 };
            // Drop both commas in "we should, uh, test" but leave the
            // greeting comma in "yes, uh, I agree".
            if raw[i - 1].ends_with(',') {
                let subject = follows_subject(&words);
                if let Some(prev) = words.last_mut() {
                    if subject || auxiliary(prev) {
                        *prev = prev.trim_end_matches(',');
                    }
                }
            }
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
            && word != "A"
            && one_of(word, STUTTER_WORDS);
        if !stutter {
            words.push(word);
        }
        i += 1;
    }
    words.join(" ")
}

pub(crate) fn is_hesitation(bare: &str) -> bool {
    matches!(bare, "uh" | "Uh" | "erm" | "Erm" | "um" | "Um")
}

// "Um" is also a German word ("um 14 Uhr", "es geht um die Firma") and the
// Portuguese "a" ("um carro"). The language isn't known here, so the words nearby
// have to show it. If they don't, as in English and Romanian, it is a hesitation.
fn um_is_a_word(words: &[&str], i: usize) -> bool {
    // Everyday words that English and Romanian don't have. German: the small words
    // around "um" and the hours it tells. Portuguese: its small words, "I have",
    // "I want", and what most often follows "um" ("um dia", "um pouco").
    const GERMAN: &[&str] = &[
        "ich", "wir", "uns", "mich", "dich", "sich", "es", "ist", "nicht", "und", "zu", "das",
        "ein", "eine", "einen", "auf", "bitte", "uhr", "halb", "eins", "zwei", "drei", "vier",
        "sechs", "sieben", "acht", "neun", "zehn", "zwölf",
    ];
    const PORTUGUESE: &[&str] = &[
        "não", "é", "há", "só", "você", "uma", "ao", "para", "que", "por", "mais", "vou", "quero",
        "preciso", "tenho", "temos", "dia", "pouco", "momento", "beijo",
    ];
    // Spanish, French, Italian and Hungarian share "es", "que" or accents with them.
    const OTHER: &[&str] = &[
        "el", "la", "un", "una", "en", "y", "con", "del", "az", "egy",
    ];
    let nearby = &words[i.saturating_sub(10)..words.len().min(i + 11)];
    let near = |list: &[&str]| {
        nearby.iter().map(|w| without_end_mark(w)).any(|w| {
            let acronym = w.chars().nth(1).is_some_and(char::is_uppercase); // IST, EIN
            !acronym && list.contains(&w.to_lowercase().as_str())
        })
    };
    // Letters show a language too, unless the word may be a name (Jürgen, Dvořák).
    let letter = |found: fn(char) -> bool| {
        nearby
            .iter()
            .any(|w| w.starts_with(char::is_lowercase) && w.contains(found))
    };
    let other = near(OTHER)
        || letter(|c| c.is_alphabetic() && !c.is_ascii() && !"äöüßãõçáâàéêíóôú".contains(c));
    let previous = i.checked_sub(1).map(|p| words[p]);
    let next = words.get(i + 1).map_or("", |w| without_end_mark(w));
    match words[i] {
        "um" | "Um" => {
            next.starts_with(char::is_numeric)
                || matches!(next, "die" | "den" | "elf" | "dos")
                || !other
                    && (near(GERMAN)
                        || near(PORTUGUESE)
                        // Not ä and ö, which Swedish and Finnish have as well.
                        || letter(|c| "üßãõçáêíóú".contains(c))
                        // English or Romanian has these, so they count only right before it.
                        || previous.is_some_and(|w| one_of(w, &["com", "em", "tem", "foi", "cada"])))
        }
        // "Ich ziehe um, weil…" is part of the verb. A pause has a comma on both sides.
        "um," => {
            !other && near(GERMAN) && previous.is_some_and(|w| w.ends_with(char::is_alphanumeric))
        }
        _ => false,
    }
}

fn without_end_mark(word: &str) -> &str {
    word.trim_end_matches(|c: char| !c.is_alphanumeric())
}

fn one_of(word: &str, choices: &[&str]) -> bool {
    choices.iter().any(|w| word.eq_ignore_ascii_case(w))
}

fn auxiliary(word: &str) -> bool {
    one_of(
        word.trim_end_matches(','),
        &[
            "should", "would", "could", "just", "is", "am", "are", "was", "were",
        ],
    )
}

// Require the subject even before an auxiliary. "Would you know where"
// is a question, unlike "we would you know take a look".
fn follows_subject(words: &[&str]) -> bool {
    let before = match words {
        [rest @ .., w] if auxiliary(w) => rest,
        _ => words,
    };
    let Some((word, prefix)) = before.split_last() else {
        return false;
    };
    let word = word.trim_end_matches(',');
    // "It" and "this" are also objects in "if you read it you know…".
    one_of(word, &["i", "we", "he", "she", "they"])
        || (one_of(word, &["it", "this"])
            && prefix
                .last()
                .is_none_or(|w| one_of(w, &["so", "and", "then", "but"])))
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
            let word = text[start..i].trim();
            if !word.is_empty() {
                words.push(word);
            }
            start = i + ch.len_utf8();
        } else if quote == Some(ch) && !text[i + ch.len_utf8()..].starts_with(char::is_alphanumeric)
        {
            quote = None;
        } else if start == i && quote.is_none() {
            quote = closing_quote(ch);
        }
    }
    if start < text.len() {
        words.push(text[start..].trim_start());
    }
    words
}

fn closing_quote(open: char) -> Option<char> {
    match open {
        '"' | '\'' | '`' => Some(open),
        '“' | '„' => Some('”'),
        '‘' => Some('’'),
        '«' => Some('»'),
        _ => None,
    }
}

/// Complete literal spans the optional polish model must preserve verbatim.
pub(crate) fn quoted_literals(text: &str) -> impl Iterator<Item = &str> {
    words_outside_quotes(text).into_iter().filter_map(|word| {
        let literal = word.trim_end_matches(['.', ',', ':', ';', '!', '?']);
        let open = literal.chars().next()?;
        let close = closing_quote(open)?;
        (literal.len() > open.len_utf8() && literal.ends_with(close)).then_some(literal)
    })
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
    fn keeps_um_as_a_german_or_portuguese_word() {
        for line in [
            "Es geht um die Zukunft unserer Firma.",
            "Wir treffen uns um zwei Uhr.",
            "Um neun Uhr.",
            "Mittagessen um zwölf.",
            "Gleich um die Ecke.",
            "Ich ziehe um, weil die Wohnung zu klein ist.",
            "Eu tenho um carro novo.",
            "Um dia eu vou lá.",
            "Um dia.",
            "É um prazer.",
            "Ela tem um gato.",
            "Um dos clientes ligou hoje.",
        ] {
            assert_eq!(cleanup(line), line);
        }
        for (spoken, clean) in [
            ("Um, ich weiß nicht.", "Ich weiß nicht."),
            ("Can um we go", "Can we go."),
            ("Test um one two.", "Test one two."),
            ("Eu um cred că da.", "Eu cred că da."),
            (
                "Can you um send it to Jürgen?",
                "Can you send it to Jürgen?",
            ),
            ("At five IST um tomorrow.", "At five IST tomorrow."),
            (
                "Creo que um es muy tarde, y no sé.",
                "Creo que es muy tarde, y no sé.",
            ),
            ("Tulen um myöhemmin tänään.", "Tulen myöhemmin tänään."),
            ("Přijdu um pozdě, nemám čas.", "Přijdu pozdě, nemám čas."),
        ] {
            assert_eq!(cleanup(spoken), clean);
        }
    }

    #[test]
    fn keeps_you_know_when_it_carries_meaning() {
        for line in [
            "If you got this you know what to do.",
            "If you read it, you know the answer.",
            "If you read it you know the answer.",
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
    fn trims_leading_hesitation_sentences_and_paired_pauses() {
        assert_eq!(cleanup("Um. Uh…"), "");
        assert_eq!(cleanup("Uh... can you check it?"), "Can you check it?");
        assert_eq!(cleanup("Um, this is, uh, broken"), "This is broken.");
        assert_eq!(
            cleanup("We should, you know, test it."),
            "We should test it."
        );
        assert_eq!(cleanup("Yes, uh, I agree."), "Yes, I agree.");
        assert_eq!(cleanup("He said “Um.”"), "He said “Um.”");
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
            "A A batteries",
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
        assert_eq!(strip_fillers("keep `a   \r\n b`"), "keep `a b`");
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
        assert_eq!(cleanup("hello."), "Hello.");
        assert_eq!(cleanup("it's ready"), "It's ready.");
        assert_eq!(cleanup("încă merge"), "Încă merge.");
    }

    #[test]
    fn keeps_spoken_syntax_from_developer_dictation() {
        for line in [
            "Please run git push dash dash force on the feature branch.",
            "Type https colon slash slash keebye dot com.",
            "Set the version to one dot zero zero.",
        ] {
            assert_eq!(cleanup(line), line);
        }
    }

    #[test]
    fn does_not_recase_leading_names_or_code() {
        for name in [
            "iCloud",
            "macOS",
            "getUserID",
            "keebye.com",
            "account_id",
            "src/main.rs",
            "me@example.com",
            "@src/app_state.rs",
            "v2",
            "`return false`",
            "“my phrase”",
        ] {
            assert_eq!(
                cleanup(&format!("um {name} is correct")),
                format!("{name} is correct.")
            );
        }
        for literal in ["@src/app_state.rs", "keebye.com", "getUserID", "account_id"] {
            assert_eq!(cleanup(literal), literal);
        }
    }

    #[test]
    fn a_resolved_agent_mention_keeps_the_real_path_at_sentence_start() {
        use crate::devtext::{apply, finish, Context, Target};
        let ctx = Context {
            target: Target::Agent,
            files: vec!["src/app_state.rs".into()],
        };
        let (text, prose) = apply("app state dot rs needs tests", &ctx);
        assert!(prose);
        assert_eq!(
            finish(&cleanup(&text), &ctx),
            "@src/app_state.rs needs tests."
        );
    }

    #[test]
    fn empty_whitespace_input() {
        assert_eq!(cleanup("   "), "");
    }
}
