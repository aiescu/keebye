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
    let mut starts = Vec::new();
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
            if raw[i - 1].ends_with(',') && only_a_pause(&words, &raw[i..]) {
                if let Some(prev) = words.last_mut() {
                    *prev = prev.trim_end_matches(',');
                }
            }
            // The next word now starts the sentence: "I agree. Um, but not today."
            if word.starts_with(char::is_uppercase) && words.last().is_none_or(|w| ends_sentence(w))
            {
                starts.push(words.len());
            }
            continue;
        }
        // Keep "had had", emphasis, repeated digits and developer terms
        // such as "dash dash". Only collapse high-confidence stutters.
        const STUTTER_WORDS: &[&str] = &["the", "an", "a", "i", "we", "he", "she", "they"];
        // "I told you you were right" needs both.
        let stutter = words
            .last()
            .is_some_and(|prev| prev.eq_ignore_ascii_case(word))
            && word != "A"
            // "We chose plan A a week later" needs both.
            && !(word == "a" && matches!(words[..], [.., before, "A"] if !ends_sentence(before)))
            && (one_of(word, STUTTER_WORDS) || one_of(word, &["you", "it"]) && is_subject(&words));
        if !stutter {
            words.push(word);
        }
        i += 1;
    }
    let capitalized = |(n, word): (usize, &&str)| match word.chars().next() {
        Some(first) if starts.contains(&n) && !spelled_lowercase(word) => {
            first.to_uppercase().collect::<String>() + &word[first.len_utf8()..]
        }
        _ => word.to_string(),
    };
    let words: Vec<String> = words.iter().enumerate().map(capitalized).collect();
    words.join(" ")
}

// The mark may be inside a closing quote or bracket: He said “stop.”
fn ends_sentence(word: &str) -> bool {
    word.rsplit(char::is_alphanumeric)
        .next()
        .is_some_and(|end| end.contains(['.', '!', '?', '…']))
}

// Names such as iPhone, and commands such as npm and jq, which have no vowel.
fn spelled_lowercase(word: &str) -> bool {
    looks_like_identifier(word)
        || word.len() > 1
            && word.chars().all(|c| {
                c.is_ascii_alphanumeric() && !matches!(c, 'a' | 'e' | 'i' | 'o' | 'u' | 'y')
            })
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
    // Not with a capital: "La Strada" and "Del Valle" are names in any language.
    let other = nearby.iter().any(|w| OTHER.contains(&without_end_mark(w)))
        || letter(|c| c.is_alphabetic() && !c.is_ascii() && !"äöüßãõçáâàéêíóôú".contains(c));
    let previous = i.checked_sub(1).map(|p| words[p]);
    let next = words.get(i + 1).map_or("", |w| without_end_mark(w));
    // Without it, the number would be another one: "vinte e um", "sete, um, dois".
    const DIGITS: &[&str] = &[
        "dois", "três", "quatro", "cinco", "seis", "sete", "oito", "nove",
    ];
    const TENS: &[&str] = &[
        "vinte",
        "trinta",
        "quarenta",
        "cinquenta",
        "sessenta",
        "setenta",
        "oitenta",
        "noventa",
        "cento",
    ];
    let before = |n: usize| i.checked_sub(n).map_or("", |p| without_end_mark(words[p]));
    let counted = one_of(next, DIGITS)
        || one_of(before(1), DIGITS)
        || before(1) == "e" && one_of(before(2), TENS);
    if counted && one_of(without_end_mark(words[i]), &["um"]) {
        return true;
    }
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
                        || previous.is_some_and(|w| one_of(w, &["com", "em", "tem", "foi", "cada"]))
                            && before(2) != "dot")
        }
        // "Ich ziehe um, weil…" is part of the verb. A pause has a comma on both sides.
        "um," => {
            !other
                && (near(GERMAN) || near(PORTUGUESE))
                && previous.is_some_and(|w| w.ends_with(char::is_alphanumeric))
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

// Whether the comma before a removed hesitation only marked the pause, because the
// phrase can't end there: "we should, uh, test", "the, um, meeting". Elsewhere the
// sentence may need it: "yes, uh, I agree", "apples, um, pears", "Anna, uh, can you".
fn only_a_pause(words: &[&str], ahead: &[&str]) -> bool {
    let Some(last) = words.last().map(|w| w.trim_end_matches(',')) else {
        return false;
    };
    if follows_subject(words) || auxiliary(last) {
        return true;
    }
    let mut ahead = ahead
        .iter()
        .skip_while(|w| is_hesitation(w.trim_end_matches(',')));
    let next = ahead.next().copied().unwrap_or("");
    let after = ahead.next().copied().unwrap_or("");
    // Another aside needs the comma: "it's, uh, you know, slow", "it's, uh, like, slow".
    let aside = one_of(next, &["like,", "well,"])
        || one_of(next, &["i", "you"])
            && one_of(
                after,
                &["know", "know,", "mean", "mean,", "think,", "guess,", "see,"],
            );
    // Capitals are a name: plan A, the UN.
    if aside || last.chars().all(char::is_uppercase) {
        return false;
    }
    match last.to_lowercase().replace('’', "'").as_str() {
        "the" | "a" | "an" | "my" | "your" | "our" | "their" | "his" | "its" => true,
        "and" | "or" | "but" | "because" | "if" | "when" | "as" | "than" | "be" => true,
        // The same in Romanian.
        "un" | "o" | "lui" | "de" | "la" | "în" | "din" | "cu" | "pe" | "pentru" => true,
        "și" | "că" | "să" => true,
        // A clause can end on these: "hold on, uh, let me check".
        "to" | "of" | "for" | "from" | "with" | "at" | "in" | "on" | "into" | "about" | "by" => {
            const NEXT_CLAUSE: &[&str] = &[
                "i", "we", "you", "he", "she", "they", "it", "let", "then", "but", "and", "or",
                "so", "because", "not", "please", "thanks", "is", "are", "was", "can", "could",
                "will", "would", "should",
            ];
            let next = next.split(|c: char| !c.is_alphanumeric()).next(); // I'll, let's
            !next.is_some_and(|w| one_of(w, NEXT_CLAUSE))
        }
        "you" | "it" => is_subject(words),
        "it's" | "that's" | "there's" | "here's" | "what's" | "who's" | "where's" | "how's" => true,
        "he's" | "she's" | "let's" => true,
        // Not "if you can't, uh, call me" or "that's Anna's, uh, not mine".
        word => ["'re", "'m", "'ve", "'ll", "'d"]
            .iter()
            .any(|ending| word.ends_with(ending)),
    }
}

// Whether a last "you" or "it" is the subject: "if it", "can you". Elsewhere it may
// be the object that ends a clause: "if you hit it", "thank you", "I told you".
fn is_subject(words: &[&str]) -> bool {
    const OPENERS: &[&str] = &[
        "and", "but", "or", "so", "because", "that", "if", "when", "then",
    ];
    const SUBJECT_NEXT: &[&str] = &[
        "as", "what", "where", "how", "can", "could", "will", "would", "should",
    ];
    const VERB_FIRST: &[&str] = &["is", "are", "was", "were", "has", "have", "does", "did"];
    let clause_start = |words: &[&str]| {
        words
            .last()
            .is_none_or(|w| !w.ends_with(char::is_alphanumeric) || one_of(w, OPENERS))
    };
    let [before @ .., pronoun] = words else {
        return false;
    };
    let you = one_of(pronoun.trim_end_matches(','), &["you"]);
    match before {
        // Always the subject after these: "what you", "as it", "can you", "what do you".
        [.., w] if one_of(w, SUBJECT_NEXT) => true,
        [.., w] if you && one_of(w, &["do", "did"]) => true,
        // "Is it ready", but not "this is it", "how are you" or "I did it".
        [rest @ .., verb] if one_of(verb, VERB_FIRST) => clause_start(rest),
        _ => clause_start(before),
    }
}

// Keep a quoted phrase or inline code together so its contents are literal.
// Only open at a word boundary and allow apostrophes inside contractions.
// A word can start with one too ('cause, 'em, '90s), so open there only if a
// closing one follows. Control whitespace (especially newlines) still separates words.
fn words_outside_quotes(text: &str) -> Vec<&str> {
    let text = text.trim_end();
    let closes = |i: usize, ch: char| !text[i + ch.len_utf8()..].starts_with(char::is_alphanumeric);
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
        } else if quote == Some(ch) && closes(i, ch) {
            quote = None;
        } else if start == i && quote.is_none() {
            quote = closing_quote(ch).filter(|&close| {
                !matches!(ch, '\'' | '‘')
                    || text[i + ch.len_utf8()..]
                        .match_indices(close)
                        .any(|(n, _)| closes(i + ch.len_utf8() + n, close))
            });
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
            "Ela tem vinte e um anos.",
            "Custa trinta e um reais.",
            "O código é sete, um, quatro, nove.",
            "Um, dois, três, testando.",
            "Três, dois, um, já!",
            "Quero um, por favor.",
            "Só tenho um, mas serve.",
            "Wir treffen uns um acht im La Strada.",
            "Tenho um amigo em La Paz.",
            "Quero um suco Del Valle.",
        ] {
            assert_eq!(cleanup(line), line);
        }
        for (spoken, clean) in [
            ("Um, ich weiß nicht.", "Ich weiß nicht."),
            ("Can um we go", "Can we go."),
            ("Test um one two.", "Test one two."),
            ("Eu um cred că da.", "Eu cred că da."),
            ("Eu acho que, um, não.", "Eu acho que, não."),
            ("Eu tenho sete, uh, quatro.", "Eu tenho sete, quatro."),
            ("Zero, um, five.", "Zero, five."),
            ("We could um, maybe wait.", "We could maybe wait."),
            (
                "Go to keebye dot com um and click download.",
                "Go to keebye dot com and click download.",
            ),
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
    fn drops_the_comma_of_a_pause_and_keeps_the_one_the_sentence_needs() {
        for (spoken, clean) in [
            ("The, uh, meeting is at five.", "The meeting is at five."),
            ("We went to, uh, London.", "We went to London."),
            (
                "Can you, uh, send me the file?",
                "Can you send me the file?",
            ),
            (
                "Fix the, uh, login handler and, um, return a result.",
                "Fix the login handler and return a result.",
            ),
            (
                "If you, um, need help, call me.",
                "If you need help, call me.",
            ),
            ("Is it, uh, ready?", "Is it ready?"),
            ("What do you, uh, think?", "What do you think?"),
            ("It's, uh, fine.", "It's fine."),
            ("Ne vedem la, um, birou.", "Ne vedem la birou."),
        ] {
            assert_eq!(cleanup(spoken), clean);
        }
        for clean in [
            "I like apples, oranges and bananas.",
            "It's not working, can you help?",
            "Thank you, that helps.",
            "How are you, is it ready?",
            "If you hit it, it breaks.",
            "If you can't, call me.",
            "Hold on, let me check.",
            "Come on, so what's next?",
            "I know who it's from, thanks.",
            "That's Anna's, not mine.",
            "Foto's, video's en muziek.",
            "When you log in, you see it.",
            "Take plan A, not plan B.",
            "It's, you know, slow.",
            "Can you, you know, send it?",
        ] {
            assert_eq!(cleanup(&clean.replace(", ", ", uh, ")), clean);
        }
    }

    #[test]
    fn a_removed_hesitation_leaves_its_capital_to_the_next_word() {
        for (spoken, clean) in [
            ("I agree. Um, but not today.", "I agree. But not today."),
            (
                "Is it ready? Um, uh, the client waits.",
                "Is it ready? The client waits.",
            ),
            (
                "He said “stop.” Uh, so we left.",
                "He said “stop.” So we left.",
            ),
            (
                "Mulțumesc. Um, îți scriu mâine.",
                "Mulțumesc. Îți scriu mâine.",
            ),
            ("Okay... um, maybe later.", "Okay... maybe later."),
            ("It works — Um, mostly.", "It works — mostly."),
            ("Done. Um, iCloud is next.", "Done. iCloud is next."),
            ("Done. Um, npm install fails.", "Done. npm install fails."),
            ("Okay. Um, hmm, let me think.", "Okay. Hmm, let me think."),
            (
                "Dobrze. Um, w piątek nie mogę.",
                "Dobrze. W piątek nie mogę.",
            ),
        ] {
            assert_eq!(cleanup(spoken), clean);
        }
        assert_eq!(strip_fillers("Um, the second line"), "The second line");
        assert_eq!(strip_fillers("um, the second line"), "the second line");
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
            "Give option A a try.",
            "We chose plan A a week later.",
            "I told you you were right.",
            "Did I tell you you look great today?",
            "If you hit it it breaks.",
            "This is it it works.",
        ] {
            assert_eq!(strip_fillers(line), line);
        }
        assert_eq!(cleanup("I I found the uh the bug"), "I found the bug.");
        for (spoken, clean) in [
            ("It it works.", "It works."),
            ("A a week later we left.", "A week later we left."),
            ("and it it works", "And it works."),
            ("So, you you need this.", "So, you need this."),
            ("What do you you think?", "What do you think?"),
            ("What you you need is time.", "What you need is time."),
        ] {
            assert_eq!(cleanup(spoken), clean);
        }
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
    fn a_leading_apostrophe_without_a_closing_one_is_not_a_quotation() {
        for (spoken, clean) in [
            (
                "I was late 'cause um the the train broke down.",
                "I was late 'cause the train broke down.",
            ),
            ("Tell 'em uh we don't know.", "Tell 'em we don't know."),
            ("Tell ‘em uh we don’t know.", "Tell ‘em we don’t know."),
            ("In the '90s um it was fine.", "In the '90s it was fine."),
            ("Say 'um the the' again.", "Say 'um the the' again."),
            ("Say ‘um the the’ again.", "Say ‘um the the’ again."),
        ] {
            assert_eq!(cleanup(spoken), clean);
        }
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
