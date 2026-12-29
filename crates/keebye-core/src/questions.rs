//! Whether an agent stopped to ask the user something.

/// Most words after a question that is still open: a remark on its options, a
/// sign-off. The options themselves, in a list, do not count.
const REMARKS: usize = 100;

/// Pause when an agent stops to ask, even with options or a sign-off after it.
/// What it quotes or shows as code is what the work is about, and a question
/// further up in a finished report is not waiting for anyone.
pub fn asks_for_input(text: &str) -> bool {
    let mut words: Vec<Word> = Vec::new();
    let mut listed = false;
    let own = own_words(text);
    let end = own.trim_end().trim_end_matches('*');
    for line in own.lines() {
        let (item, blank) = (marks_list(line), line.trim().is_empty());
        if item || blank {
            words.push(Word::new("", true));
        }
        // An indented line still belongs to the item above it.
        listed = item || listed && (blank || line.starts_with(char::is_whitespace));
        let answered =
            own_question(line).filter(|title| !item && !end.ends_with(title.trim_end_matches('*')));
        let line = match answered {
            Some(title) => line.replacen(title, &title.replace('?', ""), 1),
            None => line.to_string(),
        };
        words.extend(line.split_whitespace().map(|word| Word::new(word, listed)));
    }
    let mut after = 0;
    (0..words.len())
        .rev()
        .take_while(|&i| {
            after += usize::from(!words[i].listed);
            after <= REMARKS
        })
        .any(|i| asks(&words, i))
}

/// The same for an answer in a chat, which can have titles that ask, with an
/// answer under each. If the person `wanted` questions, such as ten for an
/// interview, two or more in a list ask nobody either, unless the agent says that
/// it wants the answers or one of them is about what it does. A last title with
/// nothing but a list below it asks as well: that can be the choices.
pub fn asks_in_chat(text: &str, wanted: bool) -> bool {
    let own = own_words(text);
    let all = own.trim_end().lines().count();
    let mut listed = false;
    // Each line, whether it is in a list, and whether its questions may ask nobody.
    let lines: Vec<(&str, bool, bool)> = own
        .lines()
        .enumerate()
        .map(|(at, line)| {
            let goes_on = line.trim().is_empty() || line.starts_with(char::is_whitespace);
            listed = marks_list(line) || listed && goes_on;
            // The last line can be the bold question to the person.
            let title = at + 1 < all && (line.starts_with('#') || line.starts_with("**"));
            (line, listed, wanted && listed || title)
        })
        .collect();
    let marks = ['?', '？', '؟'];
    let asked = |at: &usize| lines[*at].2 && lines[*at].0.contains(marks);
    let mut among = (0..lines.len()).filter(asked);
    let (Some(first), Some(_)) = (among.next(), among.next()) else {
        return asks_for_input(text);
    };
    let says = |at: usize| {
        let (line, listed, _) = lines[at];
        !listed && (at < first && begins_to_ask(line) || wants_answers(line))
    };
    let title = (first..lines.len()).rfind(|at| asked(at) && !lines[*at].1);
    let choices = title.is_some_and(|at| {
        let mut below = lines[at + 1..].iter();
        below.all(|(line, listed, _)| *listed || line.trim().is_empty())
    });
    let mut above = lines[..first].iter().rev();
    let above = above.find(|(line, listed, _)| !listed && !line.trim().is_empty());
    let above = above.map_or("", |(line, ..)| line);
    let mut items = (first..lines.len()).filter(|at| asked(at) && lines[*at].1);
    let about = items.any(|at| is_about_the_agent(lines[at].0, above));
    if choices || about || (0..lines.len()).any(says) {
        return asks_for_input(text);
    }
    let rest = lines.iter().map(|(line, _, among)| match among {
        true => line.replace(marks, ""),
        false => (*line).to_owned(),
    });
    asks_for_input(&rest.collect::<Vec<_>>().join("\n"))
}

/// Whether somebody who writes this may want questions for an answer.
pub fn wants_questions(text: &str) -> bool {
    const ABOUT: &[&str] = &[
        "question",
        "quiz",
        "faq",
        "interview",
        "survey",
        "checklist",
        "întreb",
        "intreb",
        "interviu",
        "chestionar",
        "frage",
        "umfrage",
    ];
    let text = text.to_lowercase();
    let mut words = text.split(|c: char| !c.is_alphanumeric());
    words.any(|word| word == "ask" || ABOUT.iter().any(|about| word.starts_with(about)))
}

/// Whether the agent wants the answers to the questions under this line.
fn begins_to_ask(line: &str) -> bool {
    let line = line.to_lowercase();
    // "A few quick questions:", but not "A few questions for the landlord:"
    let end = line.trim_end_matches(|c: char| !c.is_alphanumeric());
    let end = end.trim_end_matches(" first").trim_end_matches(" for you");
    let bare = ["questions", "întrebări", "fragen"]
        .iter()
        .any(|word| end.ends_with(word));
    let mut words = line.split(|c: char| !c.is_alphanumeric());
    ASKS_BELOW.iter().any(|words| line.contains(words))
        || line.contains("i have ") && line.contains("question")
        || line.contains("ich habe ") && line.contains("fragen")
        // "Here are a few questions:" hands them over.
        || bare && !line.contains("here are") && words.any(|word| FEW.contains(&word))
}

/// Whether the agent goes on once it has the answers: "Once I have your
/// answers, I'll write it", but not "Keep your answers short."
fn wants_answers(line: &str) -> bool {
    let line = line.to_lowercase().replace('’', "'");
    let mut words = line.split(|c: char| !c.is_alphanumeric());
    ANSWERS.iter().any(|answers| line.contains(answers))
        && words.any(|word| matches!(word, "i" | "me" | "am" | "îmi" | "ich"))
}

const ASKS_BELOW: &[&str] = &[
    "before i ",
    "i need ",
    "tell me",
    "let me know",
    "answer these",
    "questions first",
    "details first",
    "things first",
    "înainte să ",
    "am nevoie ",
    "am câteva întrebări",
    "spune-mi",
    "bevor ich ",
    "sag mir",
    "fragen dazu",
];

/// An agent has a few questions of its own. Somebody who wants a list asks for
/// ten.
const FEW: &[&str] = &[
    "few", "couple", "quick", "two", "three", "câteva", "două", "trei", "paar", "zwei", "drei",
];

const ANSWERS: &[&str] = &[
    "your answer",
    "you answer",
    "you've answered",
    "answer these",
    "răspunsurile tale",
    "îmi răspunzi",
    "deine antwort",
    "ihre antwort",
];

/// Whether a question in a list is about what the agent does: "Do you want me to
/// send it?" "Should I" is that too, unless the line above says that these are
/// questions for somebody else, such as a doctor.
fn is_about_the_agent(item: &str, above: &str) -> bool {
    let item = item.to_lowercase();
    let asks = item.trim_end_matches(['*', '_', ' ']).ends_with('?');
    let has = |words: &str| item.contains(words);
    let above = above.to_lowercase();
    let mut above = above.split(|c: char| !c.is_alphanumeric());
    let for_somebody = above.any(|w| matches!(w, "ask" | "question" | "questions"));
    asks && (has("want me to ") || has("like me to ") || has("should i ") && !for_somebody)
}

/// Most characters of a question that is shown on its own.
const SHOWN_CHARS: usize = 200;
/// Further up than this in an answer, a question is not the open one.
const NEAR_THE_END: usize = 600;

/// The last question in `text`, on one line and without its Markdown. `None`
/// when it asks in other words, as in "Please confirm".
pub fn last_question(text: &str) -> Option<String> {
    let skip = text.chars().count().saturating_sub(NEAR_THE_END);
    let near: String = text.chars().skip(skip).collect();
    let line = near.lines().rev().find_map(|line| {
        // A mark inside a word or an address ends no question.
        let ends = |at: usize| {
            line[at + 1..]
                .chars()
                .next()
                .is_none_or(|c| !c.is_alphanumeric())
        };
        let end = line
            .rmatch_indices('?')
            .map(|(at, _)| at)
            .find(|at| ends(*at))?;
        let asked = &line[..end];
        let start = [". ", "! ", "? ", ": "]
            .iter()
            .filter_map(|mark| asked.rfind(mark).map(|at| at + mark.len()))
            .max();
        Some(&line[start.unwrap_or(0)..=end])
    })?;
    let plain = line.replace(['*', '`'], "");
    let plain: String = plain
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let words: Vec<&str> = plain.split_whitespace().collect();
    let first = words
        .iter()
        .position(|word| word.contains(char::is_alphabetic))?;
    let marked = words
        .first()
        .is_some_and(|word| marks_list(word) || word.starts_with('#'));
    let line = words[if marked { first } else { 0 }..].join(" ");
    let long = line.chars().count() > SHOWN_CHARS;
    let cut = || line.chars().take(SHOWN_CHARS - 1).chain(['…']).collect();
    Some(if long { cut() } else { line })
}

/// `text` with "…" in place of its code and of each thing it quotes.
fn own_words(text: &str) -> String {
    let parts: Vec<&str> = text.split("```").collect();
    let mut own = String::new();
    for (n, part) in parts.iter().enumerate() {
        // The last part is never code: nothing closes it.
        if n % 2 == 1 && n + 1 < parts.len() {
            own.push('…');
            continue;
        }
        for line in part.split_inclusive('\n') {
            let mut rest = line;
            while let Some((start, end)) = quotation(rest) {
                own.push_str(&rest[..start]);
                let mark = |c: char| c.is_ascii_punctuation() && c != '?' || c == '”' || c == '’';
                let ends = rest[..end].trim_end_matches(mark).ends_with('?')
                    && rest[end..].trim_matches(mark).trim().is_empty();
                let asks = ends && opens_question(&own);
                own.push_str(if asks { "…?" } else { "…" });
                rest = &rest[end..];
            }
            own.push_str(rest);
        }
    }
    own
}

/// Whether the last sentence of `text` begins like a question to the user: in
/// "Should I run `rm -rf old?`" the mark stands inside the code.
fn opens_question(text: &str) -> bool {
    let sentence = text.rsplit(['.', '!', '?', ':', '\n']).next();
    let sentence = sentence.unwrap_or_default().to_lowercase();
    let sentence = sentence.trim_start_matches(|c: char| !c.is_alphanumeric());
    [
        "should i ",
        "shall i ",
        "may i ",
        "can i ",
        "do you want ",
        "would you like ",
        "want me ",
    ]
    .iter()
    .any(|start| sentence.starts_with(start))
}

/// The first quotation or inline code in `line`, of ordinary length.
fn quotation(line: &str) -> Option<(usize, usize)> {
    // Beside a letter, these are an apostrophe or an inch mark.
    let apostrophe = |mark: char, beside: Option<char>| {
        matches!(mark, '"' | '\'' | '’') && beside.is_some_and(char::is_alphanumeric)
    };
    line.char_indices().find_map(|(start, open)| {
        let close: &[char] = match open {
            '`' | '"' | '\'' => &[open],
            '‘' => &['’'],
            '“' | '„' => &['”', '“'],
            '«' => &['»'],
            _ => return None,
        };
        if apostrophe(open, line[..start].chars().next_back()) {
            return None;
        }
        let inner = start + open.len_utf8();
        line[inner..]
            .char_indices()
            .take(500)
            .filter(|(_, mark)| close.contains(mark))
            .map(|(at, mark)| (inner + at + mark.len_utf8(), mark))
            .find(|&(end, mark)| !apostrophe(mark, line[end..].chars().next()))
            .map(|(end, _)| (start, end))
    })
}

/// "-", "2.", "b)" or a table row.
pub(crate) fn marks_list(line: &str) -> bool {
    let first = line.split_whitespace().next().unwrap_or_default();
    let number = first.trim_matches(['*', '_', '(']).strip_suffix(['.', ')']);
    first.starts_with('|')
        || matches!(first, "-" | "*" | "+" | "•" | "–")
        || number.is_some_and(|n| n.len() == 1 || n.parse::<u16>().is_ok())
}

/// A heading, or bold words at the start of a line, with a question that the
/// report answers right after it, like "What changed?" or "Why did it fail?":
/// it asks about what has happened. Any other question waits for the user, as
/// does "What did you mean?".
fn own_question(line: &str) -> Option<&str> {
    let line = line.trim_start();
    let title = match line.strip_prefix("**") {
        Some(bold) => bold.split_once("**")?.0,
        None => line.strip_prefix('#')?,
    };
    let lower = title.to_lowercase();
    let mut words = lower.split(|c: char| !c.is_alphanumeric());
    let first = words.find(|word| word.starts_with(char::is_alphabetic));
    (matches!(first?, "what" | "why" | "how" | "when" | "where")
        && words.clone().all(|word| word != "you")
        && words.any(|word| matches!(word, "changed" | "did" | "was" | "were")))
    .then_some(title)
}

/// One word of a message, or an empty one where a paragraph or an item starts.
struct Word {
    /// As written. A provider can emphasize any part of a request.
    text: String,
    /// In lower case, without punctuation.
    plain: String,
    listed: bool,
}

impl Word {
    fn new(word: &str, listed: bool) -> Self {
        let text = word.replace(['*', '_', '~'], "");
        let plain = text
            .trim_matches(|c: char| !c.is_alphanumeric())
            .to_lowercase()
            .replace('’', "'");
        Self {
            text,
            plain,
            listed,
        }
    }
}

/// Whether the word at `i` ends a question or starts a request.
fn asks(words: &[Word], i: usize) -> bool {
    let word = words[i]
        .text
        .trim_end_matches([')', ']', '"', '\'', '”', '»', '`']);
    if word.contains(['？', '؟']) {
        return true;
    }
    if word.ends_with('?') {
        // "a ? b : c" is code.
        let next = words.get(i + 1).map_or("", |next| &next.text);
        return word.len() > 1 || !next.starts_with(char::is_lowercase);
    }
    let here = words_at(words, i);
    let says = |phrases: &[&str]| phrases.iter().any(|phrase| here.starts_with(phrase));
    let before = |skip: &[&str]| {
        let mut earlier = words[..i].iter().rev().map(|w| w.plain.as_str());
        earlier
            .find(|word| !skip.contains(word))
            .unwrap_or_default()
    };
    if says(REQUESTS) && !signs_off(words, i) {
        // "Set the label to: Please select a file" repeats what a screen says.
        return !word.starts_with(['L', 'P', 'T', 'W'])
            || !matches!(
                before(&[]),
                "to" | "as" | "says" | "reads" | "shows" | "message" | "label" | "text"
            );
    }
    // Visitors can pick one too, and so can the steps of a manual.
    let begins = i == 0 || words[i - 1].text.is_empty() || words[i - 1].text.ends_with(['.', '!']);
    if says(ORDERS) && begins && !words[i].listed {
        return true;
    }
    // "- Waiting for approval" can be the state of an order.
    let state = here.starts_with("waiting for approval")
        && (words[i].listed || i > 0 && words[i - 1].text.ends_with(':'));
    // Users can need approval too, and a queue can be blocked.
    !state
        && says(OWN_NEEDS)
        && (matches!(
            before(&["am", "also", "currently", "now", "still", "will", "would"]),
            "" | "i" | "i'll" | "i'd" | "i'm" | "we" | "we're"
        ) || words[i - 1].text.ends_with(['.', '!', '?', ':'])
            // "If you agree, reply with yes"
            || word == "reply" && words[i - 1].text.ends_with(','))
}

/// The next words, as many as the longest phrase below has.
fn words_at(words: &[Word], i: usize) -> String {
    let next = words[i..].iter().take(9).map(|word| word.plain.as_str());
    next.collect::<Vec<_>>().join(" ")
}

/// Whether the sentence at `i` ends a finished report. A prompt to repeat must
/// not wait for an answer to it.
fn signs_off(words: &[Word], i: usize) -> bool {
    let here = words_at(words, i);
    let Some(what) = here.strip_prefix("let me know ") else {
        return false;
    };
    // The agent goes on only after the answer.
    let rest = words[i..].iter().take(40).map(|word| word.plain.as_str());
    let rest = rest.collect::<Vec<_>>().join(" ") + " ";
    let next = ["i'll", "i will", "and i can", "so i can", "before i"];
    if next.iter().any(|next| rest.contains(&format!(" {next} "))) {
        return false;
    }
    let opinion = ["what you think", "your thoughts"]
        .iter()
        .any(|start| what.starts_with(start));
    let more = [" also", " anything else", " change anything"];
    let more = what.starts_with("if i should") && more.iter().any(|more| what.contains(more));
    more || SIGN_OFFS.iter().any(|start| what.starts_with(start)) || opinion && !offers(words)
}

/// Whether the message offers a plan or a choice. Only what is sure counts.
fn offers(words: &[Word]) -> bool {
    let empty = |word: Option<&Word>| word.is_none_or(|word| word.plain.is_empty());
    (0..words.len()).any(|i| {
        let title = matches!(words[i].plain.as_str(), "plan" | "options")
            && empty(words[..i].last())
            && empty(words.get(i + 1));
        let here = words_at(words, i) + " ";
        // "There are two options", "Here are a few ways"
        let several = SHOWN.iter().any(|shown| {
            here.strip_prefix(shown).is_some_and(|what| {
                let mut what = what.split(' ').take(3);
                what.any(|word| matches!(word, "ways" | "options" | "approaches"))
            })
        });
        title || several || OFFERS.iter().any(|offer| here.starts_with(offer))
    })
}

/// After "let me know".
const SIGN_OFFS: &[&str] = &[
    "how it goes",
    "how it went",
    "how it looks",
    "how it works for you",
    "how that goes",
    "how that looks",
    "how that works for you",
    "when you want the next",
    "when you'd like the next",
    "when you're ready for the next",
    "when you are ready for the next",
    "whether you'd like anything",
    "whether you want anything",
    "whether you need anything",
];

/// Before the ways or options that an answer offers.
const SHOWN: &[&str] = &["there are ", "here are ", "i see ", "i found ", "i have "];

const OFFERS: &[&str] = &[
    "i suggest ",
    "i'd suggest ",
    "i recommend ",
    "i'd recommend ",
    "i propose ",
    "i'd propose ",
    "i would ",
    "my plan ",
    "here's the plan ",
    "here is the plan ",
    "the plan is ",
    "of the plan ",
    "about the plan ",
    "option 1 ",
    "option a ",
];

const REQUESTS: &[&str] = &[
    "please confirm",
    "please authorize",
    "please grant",
    "please provide",
    "please allow",
    "please select",
    "please respond",
    "please reply with",
    "please tell me",
    "please specify",
    "please advise",
    "please choose",
    "please pick",
    "please approve",
    "please clarify",
    // Not every "let me know if": a finished report signs off with it.
    "let me know if i should",
    "let me know which",
    "let me know how",
    "let me know what",
    "let me know when",
    "let me know where",
    "let me know whether",
    "let me know once",
    "let me know your",
    "tell me which",
    "tell me your",
    "i need to know",
    "once you approve",
    "once you confirm",
    "need you to approve",
    "need you to confirm",
    "need your input",
    "need your approval",
    "need your permission",
    "need your confirmation",
    "need your go-ahead",
    "want your go-ahead",
    "like your go-ahead",
    "waiting for your",
    "waiting on your",
    "awaiting your",
    "blocked until you",
    "i'm blocked",
    "i am blocked",
    "i cannot continue",
    "i can't continue",
    "i cannot proceed",
    "i can't proceed",
    "am nevoie de confirmarea",
    "am nevoie de acordul",
    "nu pot continua",
    "aștept confirmarea",
    "spune-mi care",
    "bitte bestätige",
    "sag mir welche",
];

/// Requests only as a sentence of their own.
const ORDERS: &[&str] = &["pick one", "say go"];

/// Requests only when the agent speaks of itself, or at the start of a
/// sentence: two routes can reply with JSON.
const OWN_NEEDS: &[&str] = &[
    "reply with",
    "need permission",
    "need approval",
    "need confirmation",
    "waiting for approval",
    "blocked until",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_question_stands_on_its_own() {
        for (text, question) in [
            (
                "Done. Should I run the tests?",
                Some("Should I run the tests?"),
            ),
            (
                "Two ways: **Keep `old.rs`, or delete it?**\n\n- keep\n- delete",
                Some("Keep old.rs, or delete it?"),
            ),
            (
                "What changed?\nThe login.\n\n2. Which branch\tshould I use?",
                Some("Which branch should I use?"),
            ),
            ("See example.com/a?b=1 first. Ship it?", Some("Ship it?")),
            ("Please confirm the plan.", None),
            ("???", None),
            ("", None),
        ] {
            assert_eq!(last_question(text).as_deref(), question, "{text}");
        }
        let old = format!("Which one?\n{}", "It is done. ".repeat(60));
        assert_eq!(last_question(&old), None);
        let long = last_question(&format!("Should I {}now?", "really ".repeat(60))).unwrap();
        assert_eq!((long.chars().count(), long.ends_with('…')), (200, true));
    }

    #[test]
    fn permission_requests_and_questions_with_signoffs_wait_for_the_user() {
        for text in [
            "I need your confirmation before I can continue.",
            "I need permission to update the fixture.",
            "Please **confirm** before I edit the project.",
            "I need **your approval** to change this file.",
            "Please\nconfirm before I continue.",
            "I need\u{a0}__your__\tpermission to edit.",
            "Please **con**firm before editing.",
            "I’m waiting for\nyour approval.",
            "I need *your permission* for this step.",
            "Please confirm.\n\nThank you.",
            "Which setting should I use? Let me know.",
            "Please choose one of the two files.",
            "I cannot continue because credentials are missing.",
            "Am nevoie de confirmarea ta pentru a continua.",
            "I’m blocked until you choose.",
            "The tests failed. Please approve this change.",
            "会继续吗？请选择。",
            "Voulez-vous continuer ?",
            "I still need approval for the migration.",
            "Tests pass.\n- Need permission to push the branch.",
            "Blocked until the signing key is here.",
            "The release is blocked until you approve it.",
            "**Decision needed**\nPlease confirm the label.",
            "Action needed: Please provide the API key.",
            "The policy says I cannot continue without approval.",
            "Should the title be \"Delete this project?\" or \"Remove project\"?",
            "Do you want the users' table or the teams' table?",
            "**Should I drop the old table?** That signs everyone out.",
            "Before I start:\n1. **Which database?** Both are configured.\n2. **Which port?** 5432 is taken.",
            "Which one do you want?\n\n1. Keep both tables.\n2. Drop the old one, which signs everyone out.\n\nI would keep both for one release.",
            &format!("Which one do you want?\n\n{}", "- One more option.\n".repeat(60)),
            "```npm test``` passes.\n\nShould I continue?",
            "```\nnpm test\n\nShould I continue?",
            // Without a question mark.
            "I found two ways.\n\n1. Refresh early.\n2. Retry once.\n\nLet me know which one you prefer and I'll implement it.",
            "The limit is set in three places. Let me know how you'd like to proceed.",
            "Please let me know whether the old helper can go.",
            "Both ways keep the old table. Please let me know your choice.",
            "The staging key is missing. Let me know once you have added it.",
            "The project configures two databases. Tell me which one to use and I'll write the migration.",
            "Please tell me which of the two files is the right one.",
            "Please specify the folder you want me to clean up.",
            "Please advise on how to handle the duplicates.",
            "I have not changed anything yet. Reply with 1 or 2 and I'll make the change.",
            "Both ways keep the old table. If you agree, reply with yes and I'll go on.",
            "Once you approve, I'll start with step 1.",
            "I'll delete the table once you confirm.",
            "I need to know which of the two login screens you mean.",
            "Aștept confirmarea ta înainte să șterg fișierele.",
            "Bitte bestätige, dass ich die alte Tabelle löschen soll.",
            "Es gibt zwei Dateien. Sag mir, welche die richtige ist.",
            "Sunt două variante. Spune-mi care îți convine.",
            "Please let me know if I should drop the table.",
            "I can rewrite the reader or keep it. Tell me your pick.",
            "Two files match. Pick one:\n\n1. src/a.ts\n2. src/b.ts",
            "Two files match. Please pick one.",
            "I have not run the migration. Say go and I will.",
            "Ready to delete 14 branches. Waiting on your OK.",
            "Waiting for approval to push.",
            "I'm still waiting for approval.",
            "I'd like your go-ahead before I drop the table.",
            "I need your **go-ahead** for the push.",
            // Headings that offer a choice or turn to the user, and one that
            // nothing answers.
            "### Which one do you prefer?\n\n1. Keep both tables.\n2. Drop the old one.",
            "### Ce variantă preferi?\n\n1. Păstrez ambele tabele.\n2. O șterg pe cea veche.",
            "**Which database?**\nBoth are configured, and 5432 is taken.",
            "**What should happen to the old table?** Nothing reads it.",
            "## What changed?\n\nNothing yet.\n\n## **What now?**",
            "I stopped before changing anything.\n\n**What is the right API URL?** The config names two: staging.example.com and api.example.com.",
            "### Where does the new file belong?\n\nBoth folders hold parsers.",
            "Should I run `rm -rf old?`",
            "Should I run `rm -rf old`?`",
            "The old build is still there. **Do you want to run \"npm run clean?\"**",
            "**How many retries are allowed?**\nThe docs say three, the code says five.",
            "**What did you mean by the old folder?** There are two of them.",
            "## Which tests were you thinking of?\n\nBoth suites cover it.",
        ] {
            assert!(asks_for_input(text), "{text}");
        }
        for text in [
            "Checks passed.",
            "I removed the permission request. Done.",
            "Updated the route /check?name=joe and verified it.",
            "The previously blocked test passed.",
        ] {
            assert!(!asks_for_input(text), "{text}");
        }
    }

    #[test]
    fn a_report_that_only_mentions_a_question_is_finished() {
        let answered = "The refresh now runs a minute before the token expires. ".repeat(12);
        for text in [
            "Changed the dialog title to \"Delete this project?\" and updated its test.",
            "The dialog now asks “Delete this project? You can’t undo this.” before removing it.",
            "Added the prompt 'Don't you want to save?' to the editor.",
            "标题改为“删除此项目？”，并更新了测试。",
            "The settings page returns 403 because editors need permission to publish. I documented that.",
            "Set the empty field message to: Please provide a valid email address.",
            "The card now shows Waiting for your answer.",
            "The upload queue is blocked until the worker drains it, so I raised the worker count.",
            "Used a ternary: const label = count > 1 ? many : one. Tests pass.",
            "Made the field optional with `name?` and documented it.",
            "Added the check.\n\n```sh\nread -p \"Continue?\" answer\necho Which one?\n```\n\nTests pass.",
            &format!("Why did it fail? The token had expired.\n\n{answered}"),
            "The button says Save now. Let me know if you want me to change anything else.",
            "The rename is complete. Please let me know if you have any questions.",
            "## What was wrong?\n\nThe token had expired.\n\n## What changed?\n\nThe refresh now runs earlier.",
            "### What changed?\n- The refresh runs earlier.\n- A test covers it.",
            "**What changed?**\nThe refresh now runs earlier.",
            "**Why did it fail?** The token had expired. All tests pass now.",
            "If something looks off, please let me know.",
            "Both routes reply with JSON now.",
            "I fixed it. The test 'is it empty?' passes now.",
            "The dialog now asks \"Delete this project?\"",
            "The hint below the field now reads: Let me know what you are looking for.",
            "All tests pass. Let me know if I missed anything.",
            "All tests pass. Let me know if I should change anything else.",
            "Visitors can now pick one of three colors.",
            "The empty menu now says Pick one.",
            "How it works:\n\n1. Pick one file.\n2. Rename it.",
            "Orders waiting for approval now show a badge.",
            "An order now has one of three states:\n\n- New\n- Waiting for approval\n- Paid",
            "All tests pass. PR 45: waiting for approval from the team.",
            "All tests pass. Let me know if I should also update the docs.",
            "With your go-ahead I dropped the old table. All tests pass.",
        ] {
            assert!(!asks_for_input(text), "{text}");
        }
    }

    #[test]
    fn questions_that_the_person_asked_for_wait_for_nobody() {
        let questions = "1. What did you build last?\n2. What went wrong there?\n   What did you do then?\n\n3. **How** do you test your work?";
        let titles = "## Who pays for repairs?\nThe owner.\n\n**How long is the notice?** Three months.\n\n**Are pets allowed?**\nAsk first.";
        for text in [
            questions.to_owned(),
            format!("Five questions for the interview:\n\n{questions}"),
            format!("Here are a few questions for the landlord:\n\n{questions}"),
            format!("Quick questions to ask at the viewing:\n\n{questions}"),
            format!("Iată câteva întrebări pentru interviu:\n\n{questions}"),
            format!("Hier sind ein paar Fragen für den Vermieter:\n\n{questions}"),
            "Questions for your doctor:\n\n- Should I stop taking it?\n- What should I eat?"
                .to_owned(),
            format!("{questions}\n\nTake notes of the answers."),
            format!("{questions}\n\nKeep your answers short."),
            format!("Here are ten questions:\n\n{questions}"),
            format!("A few questions for the landlord:\n\n{questions}"),
            format!("Am pregătit câteva întrebări pentru interviu:\n\n{questions}"),
            format!("Ein paar Fragen für das Gespräch:\n\n{questions}"),
            titles.to_owned(),
            format!("**What do I need?**\n- the lease\n- a pen\n\n{titles}"),
        ] {
            assert!(!asks_in_chat(&text, true), "{text}");
        }
        for text in [
            // The agent asks something itself, after its work or before it.
            format!("{questions}\n\nShould I add some about the team?"),
            format!("{titles}\n\n**Should I send it to her?**"),
            format!("Which of these do you want to use?\n\n{questions}"),
            format!("Before I start:\n\n{questions}"),
            format!("**I have a few questions first**\n\n{questions}"),
            format!("Tell me more about it, please.\n\n{questions}"),
            format!("A few questions:\n\n{questions}"),
            format!("Happy to help. A few quick questions first:\n\n{questions}"),
            format!("**Two quick questions:**\n\n{questions}"),
            format!("Some details first:\n\n{questions}"),
            format!("Please answer these:\n\n{questions}"),
            format!("Am câteva întrebări:\n\n{questions}"),
            format!("Ein paar Fragen dazu:\n\n{questions}"),
            format!("Ich habe noch Fragen:\n\n{questions}"),
            // An item speaks about what the agent does.
            "Two things are unclear:\n\n1. Should I delete the old file?\n2. Which letter is the right one?".to_owned(),
            "The task has two open points:\n\n- Should I delete the old file?\n- Which letter is the right one?".to_owned(),
            "I found two versions.\n\n- Which one do you want me to use?\n- What about the other?".to_owned(),
            // One question, in whatever form.
            "- Which color should it have?".to_owned(),
            "**Which color should it have?**\n- red\n- blue".to_owned(),
            "Red or blue?".to_owned(),
        ] {
            assert!(asks_in_chat(&text, true), "{text}");
            assert!(asks_in_chat(&text, false), "{text}");
        }
    }

    #[test]
    fn questions_of_the_agent_itself_wait_for_the_person() {
        let list = "1. Which database do you use?\n2. Do you want a dark mode?\n3. Who may see it?";
        for text in [
            // One question with its choices, below a report with a title that asks.
            "## What went wrong?\nThe token ran out.\n\n**Should I renew it earlier?**\n- Yes: nobody is signed out.\n- No: it stays as it is.".to_owned(),
            "**Which color should it have?**\n- Red, as in the logo?\n- Or blue?".to_owned(),
            // It says so, but not right above the first question.
            "I have a few questions before I start.\n\n**Data**\n- Which database do you use?\n- Who may see it?\n\n**Look**\n- Do you want a dark mode?".to_owned(),
            format!("I can build that.\n\n{list}\n\nOnce I have your answers, I’ll write the page."),
            format!("{list}\n\nCând am răspunsurile tale, scriu pagina."),
            format!("{list}\n\nSobald ich deine Antworten habe, schreibe ich die Seite."),
            format!("A few quick questions:\n\n{list}"),
            format!("**Just two questions first:**\n\n{list}"),
            format!("Am câteva întrebări:\n\n{list}"),
            format!("Ich habe ein paar Fragen:\n\n{list}"),
        ] {
            assert!(asks_in_chat(&text, true), "{text}");
            assert!(asks_in_chat(&text, false), "{text}");
        }
    }

    #[test]
    fn a_list_of_questions_that_nobody_wanted_waits_for_the_person() {
        let text = "To plan this well, a bit more detail would help:\n\n- What is your budget?\n- When do you want to travel?";
        assert!(asks_in_chat(text, false));
        assert!(!asks_in_chat(text, true));
        // Titles with an answer under each ask nobody.
        let titles = "## Who pays for repairs?\nThe owner.\n\n## Are pets allowed?\nYes.";
        assert!(!asks_in_chat(titles, false));
        for wanted in [
            "Give me ten questions for the interview",
            "What should I ask the landlord?",
            "Scrie-mi câteva întrebări pentru proprietar",
            "Fragen für den Vermieter, bitte",
        ] {
            assert!(wants_questions(wanted), "{wanted}");
        }
        for other in ["Plan a trip to Rome", "Scrie o scrisoare", "Mask the task"] {
            assert!(!wants_questions(other), "{other}");
        }
    }

    #[test]
    fn a_sign_off_that_something_waits_for_is_a_question() {
        for text in [
            "I've deployed to staging. Let me know how it looks and I'll push it to production.",
            "The migration is written but not run. Let me know how it looks before I run it.",
            "The PR is ready. Let me know whether you want anything changed before I merge it.",
            "Phase 1 is complete. Let me know when you're ready for the next phase and I'll drop the old table.",
            "Let me know if I should change anything before I push.",
            "Let me know your thoughts, then I'll start.",
            "Let me know what you think. Once you're happy, I will push.",
            "I've paused before deleting the production table. Let me know when you want to continue.",
        ] {
            assert!(asks_for_input(text), "{text}");
        }
    }

    #[test]
    fn a_report_can_sign_off_in_many_ways() {
        for text in [
            "All tests pass. Let me know how it goes.",
            "Deployed to staging. Let me know how it looks on your phone!",
            "Fixed. Let me know how that works for you.",
            "Step 2 is done. Let me know when you want the next step.",
            "Step 2 is done. Let me know when you're ready for the next one.",
            "The fix is in. Let me know whether you'd like anything else.",
            "The fix is in. Please let me know whether you need anything else changed.",
            "All done, the login works. Let me know what you think.",
            "**Done.** Let me know what you think 🙂",
            "I added the --dry-run option.\n\n- The old names still work.\n- A test covers both.\n\nLet me know what you think of the new colors.",
            "The plan page now shows both prices. Let me know your thoughts.",
        ] {
            assert!(!asks_for_input(text), "{text}");
        }
        for text in [
            // The answer offers a plan or a choice.
            "Here's the plan:\n\n1. Refresh early.\n2. Retry once.\n\nLet me know what you think.",
            "## Plan\n\n1. Refresh early.\n2. Retry once.\n\nLet me know what you think.",
            "I see two ways: refresh early, or retry once. Let me know what you think.",
            "There are two options:\n\n1. Refresh early.\n2. Retry once.\n\nLet me know what you think.",
            "Here are the options:\n\n1. Refresh early.\n2. Retry once.\n\nLet me know what you think.",
            "There are a few ways to fix this. Refresh early, or retry once. Let me know your thoughts.",
            "I found three possible approaches. Let me know what you think.",
            "I'd suggest to drop the old table. Let me know what you think.",
            "I recommend option B. Let me know your thoughts.",
            "The old table is still there. Let me know what you think and I'll go on.",
            "The old table is still there. Let me know what you think before I drop it.",
            // More than a sign-off.
            "The limit is set in three places. Let me know how it should behave.",
            "The staging key is missing. Let me know when you have added it.",
            "Let me know when you want me to run the migration.",
            "Please let me know whether the old helper can go.",
            "Which table should go? Let me know what you think.",
        ] {
            assert!(asks_for_input(text), "{text}");
        }
    }
}
