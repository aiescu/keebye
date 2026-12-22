//! Whether a spoken task only asks, so that the card starts it read-only.
//!
//! The card shows the access before anything runs and the person can change it
//! there, so a wrong guess costs a click. An agent that may edit after "just
//! tell me" can cost files. A task therefore starts read-only unless its words
//! clearly ask for a change, and one in a language this module has no words for
//! always does. Decided by [`only_asks`], one sentence at a time:
//!
//! 1. A clause asks for a change when it starts with a verb that changes a
//!    project: "fix the login", "can you add a test". "Write a summary", "make
//!    sure" and "delete none of them" change nothing.
//! 2. After "and" or a comma the verb needs its object. "Check the tests and
//!    fix them" asks for a change, "check the create and update buttons" does
//!    not. After a question word only "fix it" counts, so "find where we
//!    create and delete the sessions" does not.
//! 3. A question asks, up to a polite "can you …" of its own.
//! 4. "Don't change anything" and "make no changes yet" outweigh all of that.
//!    "Don't change anything else" and "without changing the API" only limit
//!    the change that was asked for.

/// Verbs that change a project.
const CHANGES: &[&str] = &[
    "add",
    "adjust",
    "align",
    "allow",
    "append",
    "apply",
    "bump",
    "change",
    "clean",
    "commit",
    "convert",
    "correct",
    "create",
    "decrease",
    "delete",
    "disable",
    "document",
    "drop",
    "edit",
    "enable",
    "finish",
    "fix",
    "format",
    "generate",
    "hide",
    "implement",
    "improve",
    "increase",
    "insert",
    "install",
    "integrate",
    "introduce",
    "make",
    "merge",
    "migrate",
    "modify",
    "move",
    "optimise",
    "optimize",
    "patch",
    "port",
    "prevent",
    "push",
    "put",
    "redesign",
    "reduce",
    "refactor",
    "remove",
    "rename",
    "reorganise",
    "reorganize",
    "repair",
    "replace",
    "resolve",
    "restore",
    "restructure",
    "revert",
    "rework",
    "rewrite",
    "set",
    "simplify",
    "solve",
    "speed",
    "split",
    "swap",
    "switch",
    "tidy",
    "translate",
    "turn",
    "undo",
    "update",
    "upgrade",
    "write",
];

/// Openings that make a request of a question.
const CAN_YOU: &[&[&str]] = &[
    &["can", "you"],
    &["could", "you"],
    &["would", "you"],
    &["will", "you"],
    &["can", "we"],
    &["could", "we"],
];

/// Other words that come before the request itself.
const OPENINGS: &[&[&str]] = &[
    &["i", "want", "you", "to"],
    &["i", "need", "you", "to"],
    &["i'd", "like", "you", "to"],
    &["i", "would", "like", "you", "to"],
    &["we", "need", "to"],
    &["help", "me", "to"],
    &["help", "me"],
    &["go", "ahead"],
    &["mind"],
    &["let's"],
    &["also"],
    &["just"],
    &["only"],
    &["now"],
    &["first"],
    &["quickly"],
    &["maybe"],
    &["so"],
    &["ok"],
    &["okay"],
    &["hey"],
    &["hi"],
    &["hello"],
];

/// First words of a sentence that asks, with or without a question mark.
const ASKS: &[&str] = &[
    "what", "why", "how", "where", "which", "who", "when", "whose", "is", "are", "was", "were",
    "do", "does", "did", "has", "should", "can", "could", "would", "will",
];

/// First words of a sentence that wants to be told something.
const TELLS: &[&str] = &[
    "explain",
    "describe",
    "summarise",
    "summarize",
    "tell",
    "show",
];

/// Whether the words leave it open, or rule out, that files should change.
pub fn only_asks(text: &str) -> bool {
    let lower = text.to_lowercase().replace('’', "'");
    let words = words(&lower);
    let mut change = false;
    for sentence in words.split_inclusive(|word| matches!(*word, "." | "?")) {
        let clauses = clauses(sentence);
        if clauses.iter().any(|clause| holds_back(clause.words)) {
            return true;
        }
        change |= asks_for_change(&clauses, sentence.ends_with(&["?"]));
    }
    !change
}

/// The words of `lower`, with "," for a pause and "." or "?" for the end of a
/// sentence or line. A dot inside a word ("login.ts") belongs to it.
fn words(lower: &str) -> Vec<&str> {
    let mut words = Vec::new();
    for line in lower.lines() {
        for token in line.split_whitespace() {
            let start = token.trim_start_matches(|c: char| !c.is_alphanumeric());
            let word = start.trim_end_matches(|c: char| !c.is_alphanumeric());
            let tail = &start[word.len()..];
            if !word.is_empty() {
                words.push(word);
            }
            if tail.contains('?') {
                words.push("?");
            } else if tail.contains(['.', '!']) {
                words.push(".");
            } else if word.is_empty() || tail.contains([',', ';', ':']) {
                words.push(",");
            }
        }
        words.push(".");
    }
    words
}

/// A part of a sentence, without its opening.
struct Clause<'a> {
    words: &'a [&'a str],
    /// It opened with "can you".
    can_you: bool,
    /// It opened with "please" or "then", which only a request does.
    request: bool,
}

/// What follows the first of `openings` that `words` start with.
fn after<'a>(words: &'a [&'a str], openings: &[&[&'a str]]) -> Option<&'a [&'a str]> {
    openings.iter().find_map(|o| words.strip_prefix(*o))
}

/// The parts of a sentence between pauses, "and" and "but".
fn clauses<'a>(sentence: &'a [&'a str]) -> Vec<Clause<'a>> {
    sentence
        .split(|word| matches!(*word, "." | "?" | "," | "and" | "but"))
        .filter(|words| !words.is_empty())
        .map(|mut words| {
            let (mut can_you, mut request) = (false, false);
            loop {
                if let Some(rest) = after(words, CAN_YOU) {
                    can_you = true;
                    words = rest;
                } else if let Some(rest) = after(words, &[&["please"], &["then"]]) {
                    request = true;
                    words = rest;
                } else if let Some(rest) = after(words, OPENINGS) {
                    words = rest;
                } else {
                    break Clause {
                        words,
                        can_you,
                        request,
                    };
                }
            }
        })
        .collect()
}

fn asks_for_change(clauses: &[Clause], question_mark: bool) -> bool {
    let Some(first) = clauses.first() else {
        return false;
    };
    let starts_with = |list: &[&str]| first.words.first().is_some_and(|w| list.contains(w));
    let question = !first.can_you && (question_mark || starts_with(ASKS));
    let mut wonders = false;
    clauses.iter().enumerate().any(|(i, clause)| {
        let asked = clause.can_you
            || !question
                && !(wonders && starts_with(TELLS))
                && (i == 0 || clause.request || names_its_object(clause.words, wonders));
        wonders |= clause.words.iter().any(|word| {
            matches!(
                *word,
                "what" | "why" | "how" | "where" | "which" | "who" | "when" | "whether"
            )
        });
        asked && changes(clause)
    })
}

/// Whether the clause starts with a verb that changes the project.
fn changes(clause: &Clause) -> bool {
    let Some((verb, rest)) = clause.words.split_first() else {
        return false;
    };
    // "Would you mind renaming the button?"
    let plain = verb.strip_suffix("ing").unwrap_or(verb);
    if !CHANGES
        .iter()
        .any(|change| change == verb || change.trim_end_matches('e') == plain)
    {
        // Building the project changes nothing, building a page does.
        return *verb == "build" && matches!(rest, ["a" | "an" | "me", ..])
            || *verb == "open" && rest.iter().any(|word| matches!(*word, "pr" | "pull"));
    }
    match rest {
        ["no" | "none" | "nothing", ..] => false,
        ["sure" | "sense" | "down", ..] => false,
        _ if matches!(*verb, "write" | "make" | "create" | "generate") => !is_an_answer(rest),
        // "Update me on the migration."
        ["me" | "us", ..] => false,
        _ => true,
    }
}

/// "(me) a short summary of the login": something to read, not a change. "A
/// summary card" is a change.
fn is_an_answer(object: &[&str]) -> bool {
    let answer = |word: &str| {
        matches!(
            word,
            "analysis"
                | "answer"
                | "comparison"
                | "explanation"
                | "list"
                | "overview"
                | "plan"
                | "proposal"
                | "report"
                | "review"
                | "suggestion"
                | "suggestions"
                | "summary"
        )
    };
    object
        .iter()
        .take(5)
        .position(|word| answer(word))
        .is_some_and(|i| {
            object.get(i + 1).is_none_or(|next| {
                matches!(
                    *next,
                    "of" | "for" | "about" | "on" | "in" | "with" | "that" | "how" | "to"
                )
            })
        })
}

/// "Fix them", "turn off the animation". After a question word ("where we
/// create and delete the sessions") only a pronoun tells a request apart.
fn names_its_object(words: &[&str], wonders: bool) -> bool {
    let object = match words {
        [_, "up" | "off" | "on" | "out", object, ..] | [_, object, ..] => *object,
        _ => return false,
    };
    matches!(object, "it" | "them" | "this" | "that" | "these" | "those")
        || !wonders
            && matches!(
                object,
                "the"
                    | "a"
                    | "an"
                    | "any"
                    | "all"
                    | "every"
                    | "each"
                    | "what"
                    | "whatever"
                    | "my"
                    | "our"
                    | "your"
                    | "its"
                    | "their"
            )
}

/// Whether the clause says to leave the whole project alone, at least for now.
fn holds_back(clause: &[&str]) -> bool {
    let words: Vec<&str> = clause
        .iter()
        .copied()
        .filter(|word| {
            !matches!(
                *word,
                "any" | "the" | "code" | "file" | "files" | "actually" | "at" | "all" | "please"
            )
        })
        .collect();
    let touches = |word: &str| {
        matches!(
            word,
            "change"
                | "changing"
                | "edit"
                | "editing"
                | "modify"
                | "modifying"
                | "touch"
                | "touching"
                | "write"
                | "writing"
                | "make"
                | "making"
        )
    };
    let told_not_to = matches!(
        words[..],
        ["don't" | "dont" | "never" | "no", ..] | ["do", "not", ..] | ["make", "no", ..]
    ) || words.contains(&"without");
    told_not_to
        && match words[..] {
            [.., verb, "anything"] => touches(verb),
            [.., "no" | "without" | "make" | "making", "changes" | "edits" | "modifications"] => {
                true
            }
            [.., "yet"] | [.., "for", "now"] => words.iter().any(|word| touches(word)),
            _ => false,
        }
}

#[cfg(test)]
mod tests {
    use super::only_asks;

    #[track_caller]
    fn assert_all(asks: bool, tasks: &[&str]) {
        let wrong: Vec<_> = tasks
            .iter()
            .filter(|task| only_asks(task) != asks)
            .collect();
        assert!(wrong.is_empty(), "expected {asks}: {wrong:#?}");
    }

    #[test]
    fn a_task_that_rules_changes_out_starts_read_only() {
        assert_all(
            true,
            &[
                "Don't change anything, just tell me how the login works.",
                "Don’t change anything, just tell me how the login works.",
                "Please don't edit any files, only explain the build script.",
                "Without changing any code, tell me why the tests are slow.",
                "Look at the login code and tell me what is wrong, do not fix it.",
                "Find out why the build fails, but leave the files alone.",
                "I only want to understand how the payments work, nothing should be modified.",
                "Check whether the migration is safe, don't run or change it.",
                "I don't want you to change the code, I want to know how it works.",
                "Suggest improvements but don't apply them.",
                "Report every unused function, delete none of them.",
                "Fix nothing, I just want your opinion on the parser.",
                "Before you change anything, tell me your plan.",
                "Refactor? No. Just tell me if it is worth it.",
                "Write down what you would change but leave the code as it is.",
                "Look at the parser, don't change anything, and write me a summary.",
                // The change is named, and held back.
                "Fix the login bug, but don't change any files yet.",
                "Update the parser. Make no changes yet, show me the plan first.",
                "Fix the label without changing anything.",
            ],
        );
    }

    #[test]
    fn a_task_that_limits_its_change_can_edit() {
        assert_all(
            false,
            &[
                "Add a dark mode, but don't touch the settings page.",
                "Rename the button. Don't change anything else.",
                "Fix the login bug without changing anything in the API",
                "Update the docs without changing any code",
                "Upgrade the parser, but don't make changes to the tests",
                "Update the API without breaking changes.",
                "Refactor the parser and don't break anything.",
                "Fix the login bug, but don't push it yet.",
                "Fix the bug and don't commit the changes.",
                "Don't delete the tests, fix them.",
                "The settings don't save any changes, fix it.",
                "Update the README, nothing else.",
            ],
        );
    }

    #[test]
    fn a_task_that_wants_an_answer_starts_read_only() {
        assert_all(
            true,
            &[
                "Explain how the hotkey tap works",
                "Can you explain how login works?",
                "Is the retry limit used anywhere",
                "Is the pill timer tested?",
                "Show me where the retry limit is set.",
                "Take a look at the failing tests and only report back.",
                "Read-only: list the open questions in the code.",
                "Investigate the crash on launch",
                "Run the tests and tell me what fails.",
                "Could you walk me through the login flow?",
                "What did the last commit change?",
                "I want to know whether we still use the old client.",
                // Something to read is not a change to the project.
                "Write me a summary of the login code.",
                "Make a plan for the new login, do not start with it yet.",
                "Create an overview of the modules, in chat only.",
                "Update me on the state of the migration.",
                "Check the config and make sure it is valid.",
                "Build the project and tell me whether it passes.",
            ],
        );
    }

    #[test]
    fn a_verb_inside_a_question_is_not_a_request() {
        assert_all(
            true,
            &[
                "Does the form validate and update the user?",
                "Does the form validate and update the user",
                "Should we add a theme?",
                "Is it safe to delete the old folder?",
                "How would you refactor the parser?",
                "Tell me how to clean and rebuild the cache.",
                "Explain how the workers fetch and update the jobs.",
                "Find where we create and delete sessions.",
                "Check the create, update and delete buttons.",
            ],
        );
    }

    #[test]
    fn a_task_that_asks_for_a_change_can_edit() {
        assert_all(
            false,
            &[
                "Fix the failing login test",
                "improve the print layout",
                "Can you fix the failing login test?",
                "Could you please add dark mode to the settings page?",
                "Would you mind renaming the button?",
                "Can we drop the old parser?",
                "Can you help me fix the login test?",
                "Let's replace the old icons.",
                "Hi, can you update login.ts?",
                "I'd like you to move the logo to the left.",
                "Go ahead and delete the old folder.",
                "Write me a test for the date parser.",
                "Create a summary card for the dashboard.",
                "Build a settings page with two tabs.",
                "Fix the crash that happens when there is no network.",
                "Commit the fix and open a pull request.",
                "Open a pull request for the fix",
            ],
        );
    }

    #[test]
    fn a_change_named_after_a_look_can_edit() {
        assert_all(
            false,
            &[
                "Find the bug in the login form and fix it",
                "Review the login code and fix what is wrong.",
                "Find out why the build fails and fix it.",
                "Check the tests, fix what fails",
                "Look into the crash and clean up the leftovers.",
                "Explain the old parser and then delete it.",
                "What is wrong with the login? Fix it.",
                "How does the cache work, and can you make it faster?",
                "The login test fails, so can you fix it?",
                "Is the timer tested? Add a test if not.",
                "The login button does nothing, make it work.",
            ],
        );
    }

    #[test]
    fn a_task_without_clear_words_starts_read_only() {
        assert_all(
            true,
            &[
                "",
                "Dark mode for the settings page.",
                "The button should be blue.",
                "Nu modifica nimic, doar spune-mi cum funcționează autentificarea.",
                "Repară testele care pică.",
                "Ändere nichts, sag mir nur, was der Build macht.",
                "Corrige les tests qui échouent.",
            ],
        );
    }
}
