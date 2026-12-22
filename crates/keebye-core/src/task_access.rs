//! Whether a spoken task only asks, so that read-only access is enough.
//!
//! The task card can narrow an edit to read-only but never the reverse, and an
//! edit still needs the user's confirmation under their one-click limit. So a
//! request for a change must not pass for a question, and a question must not
//! gain the right to edit. Decided in this order by [`only_asks`]:
//!
//! 1. "Don't change anything" and "without changing code" only ask. "Don't
//!    change anything else" limits an edit, and so does "update the docs
//!    without changing code".
//! 2. A task that starts with "what", "explain", "review" and the like asks.
//! 3. A polite opening decides nothing, the word after it does. "Can you
//!    explain the login?" asks. "Can you fix the login?" wants a change, with
//!    or without the question mark.
//! 4. "Find", "check", "look" and the like ask, unless the sentence goes on to
//!    a change: "find the bug and fix it". "Show me the timer" asks and "show
//!    the timer in the pill" wants a change.
//! 5. Any other question asks ("is the timer tested?"). Any other statement
//!    may need to edit.

/// First words of a task that only asks, whatever follows.
const ASKS: &[&str] = &[
    "what",
    "why",
    "how",
    "where",
    "which",
    "explain",
    "review",
    "summarize",
    "summarise",
    "describe",
];

/// Verbs that change a project.
const CHANGES: &[&str] = &[
    "add",
    "adjust",
    "apply",
    "bump",
    "change",
    "clean",
    "convert",
    "correct",
    "create",
    "delete",
    "disable",
    "document",
    "enable",
    "extract",
    "fix",
    "format",
    "get",
    "hide",
    "implement",
    "improve",
    "install",
    "make",
    "merge",
    "migrate",
    "move",
    "optimize",
    "optimise",
    "patch",
    "refactor",
    "remove",
    "rename",
    "repair",
    "replace",
    "resolve",
    "restore",
    "revert",
    "rewrite",
    "set",
    "simplify",
    "solve",
    "split",
    "switch",
    "translate",
    "turn",
    "update",
    "upgrade",
    "use",
    "write",
];

/// Whether the task only asks for an answer and needs no right to edit.
pub fn only_asks(text: &str) -> bool {
    let lower = text.to_lowercase().replace('’', "'");
    let words = words(&lower);
    let requests: Vec<Request> = words
        .split(|word| *word == ".")
        .flat_map(Request::all_in)
        .collect();
    let edits = requests.iter().any(|request| request.starts_with(CHANGES));
    if forbids_changes(&words, edits) || requests.first().is_some_and(|r| r.starts_with(ASKS)) {
        return true;
    }
    let wants: Vec<_> = requests.iter().map(Request::wants).collect();
    !wants.contains(&Some(Wants::Change))
        && (lower.trim_end().ends_with('?') || wants.iter().all(|w| *w == Some(Wants::Answer)))
}

/// The words of `lower`, with "," for a pause and "." for the end of a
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
            if tail.contains(['.', '!', '?']) {
                words.push(".");
            } else if word.is_empty() || tail.contains([',', ';', ':']) {
                words.push(",");
            }
        }
        words.push(".");
    }
    words
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Wants {
    Answer,
    Change,
}

/// A sentence, or the rest of one, after its polite opening.
struct Request<'a> {
    words: &'a [&'a str],
    /// It opened with "please", "let's" or a polite question.
    polite: bool,
    /// It opened with a polite question: "can you", "could we".
    question: bool,
}

impl<'a> Request<'a> {
    fn new(mut words: &'a [&'a str]) -> Self {
        let (mut polite, mut question) = (false, false);
        loop {
            words = match words {
                ["can" | "could" | "would" | "will", "you", rest @ ..]
                | ["can" | "could", "we", rest @ ..] => {
                    question = true;
                    rest
                }
                ["please" | "let's", rest @ ..] => {
                    polite = true;
                    rest
                }
                ["," | "and" | "then" | "so" | "also" | "just" | "quickly" | "ok" | "okay"
                | "hey" | "hi" | "hello", rest @ ..] => rest,
                _ => break,
            }
        }
        Self {
            words,
            polite: polite || question,
            question,
        }
    }

    /// The sentence itself and any polite question it ends in: "the login test
    /// fails, can you fix it?".
    fn all_in(sentence: &'a [&'a str]) -> impl Iterator<Item = Self> + 'a {
        (0..sentence.len()).filter_map(move |i| {
            let request = Self::new(&sentence[i..]);
            (i == 0 || sentence[i - 1] == "," && request.question).then_some(request)
        })
    }

    fn starts_with(&self, list: &[&str]) -> bool {
        self.words.first().is_some_and(|word| list.contains(word))
    }

    /// What it wants, or `None` when its first word does not say.
    fn wants(&self) -> Option<Wants> {
        let (first, rest) = self.words.split_first()?;
        if ASKS.contains(first) {
            return Some(Wants::Answer);
        }
        let looks = match *first {
            "find" | "check" | "double-check" | "list" | "compare" | "look" => true,
            "take" | "have" => rest.iter().take(3).any(|word| *word == "look"),
            "show" | "tell" => self.question || matches!(rest, ["me" | "us", ..]),
            "help" => rest.starts_with(&["me", "understand"]),
            "see" | "say" | "give" | "walk" | "investigate" | "analyze" | "analyse" | "verify"
            | "confirm" => self.question,
            _ => false,
        };
        if looks {
            return Some(if goes_on_to_change(rest) {
                Wants::Change
            } else {
                Wants::Answer
            });
        }
        (self.polite || CHANGES.contains(first)).then_some(Wants::Change)
    }
}

/// "… and fix it", "…, then please update them". Making sure of something
/// changes nothing.
fn goes_on_to_change(words: &[&str]) -> bool {
    (1..words.len()).any(|i| {
        let next = Request::new(&words[i..]);
        matches!(words[i - 1], "," | "and" | "then" | "also")
            && next.starts_with(CHANGES)
            && !next.words.starts_with(&["make", "sure"])
    })
}

/// Whether the task says to leave the project alone. With `edits` it also asks
/// for a change of its own, so sparing the code still leaves something to edit.
fn forbids_changes(words: &[&str], edits: bool) -> bool {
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
        )
    };
    let words: Vec<&str> = words
        .iter()
        .copied()
        .filter(|word| !matches!(*word, "any" | "the" | "actually" | "please"))
        .collect();
    (0..words.len()).any(|i| {
        let rest = match &words[i..] {
            ["don't" | "dont" | "never" | "without", rest @ ..] | ["do", "not", rest @ ..] => rest,
            _ => return false,
        };
        let rest = match rest {
            [verb, "anything", rest @ ..] if touches(verb) => rest,
            [verb, "code" | "files", rest @ ..] if touches(verb) && !edits => rest,
            ["make" | "making", "changes" | "edits", rest @ ..] => rest,
            ["make" | "making", "code", "changes", rest @ ..] if !edits => rest,
            _ => return false,
        };
        // More words name what to leave alone: "anything else", "files in src".
        matches!(
            rest,
            ["." | "," | "and" | "just" | "only" | "yet" | "now", ..] | ["for", "now", ..]
        )
    })
}

#[cfg(test)]
mod tests {
    use super::only_asks;

    fn assert_all(asks: bool, tasks: &[&str]) {
        for task in tasks {
            assert_eq!(only_asks(task), asks, "{task}");
        }
    }

    #[test]
    fn a_polite_request_is_judged_by_what_follows() {
        assert_all(
            false,
            &[
                "Can you fix the failing login test?",
                "Can you fix the failing login test",
                "Could you please add dark mode to the settings page?",
                "Please fix the login bug, okay?",
                "Would you mind renaming the button?",
                "Will you just clean up the README?",
                "Can we drop the old parser?",
                "Can you help me fix the login test?",
                "Let's use the new icons.",
                "Hi, can you update login.ts?",
                "The login test fails. Can you fix it?",
                "The login test fails, so can you fix it?",
            ],
        );
        assert_all(
            true,
            &[
                "Can you explain how login works?",
                "Can you explain how login works",
                "Please explain how login works. I'm new here.",
                "Could you please review my changes?",
                "Can you quickly tell me what the timer does?",
                "Would you compare the two parsers?",
                "Can you take a quick look at the login test?",
                "Can you see why the login test fails?",
                "Can you help me understand the login test?",
                "Can you check why the build is failing on main?",
                "The build is slow, can you explain why?",
            ],
        );
    }

    #[test]
    fn questions_and_asking_words_only_ask() {
        assert_all(
            true,
            &[
                "Is the pill timer tested?",
                "Does the form validate and update the user?",
                "Should we add a theme?",
                "Explain how the hotkey tap works",
                "What is wrong with the login form?",
                // Named first, a review stays a review.
                "Review the auth code and fix the bugs you find",
                "Show me how login works.",
                "Tell us which tests are slow",
                "Find where the timer is set.",
                "List the endpoints that need sign-in",
                "Look at the auth code and tell me what you think.",
                "Check the config and make sure it is valid.",
            ],
        );
    }

    #[test]
    fn a_change_named_after_a_look_can_edit() {
        assert_all(
            false,
            &[
                "Find the bug in the login form and fix it",
                "Can you find the bug and fix it?",
                "Could you look into the login test, then please fix it?",
                "Check the tests, fix what fails",
                "Look at the login form. Fix the button.",
                "Look at the login form. The button should be blue.",
                "Find the slow query and make it faster",
                "Is the timer tested? Add a test if not.",
            ],
        );
    }

    #[test]
    fn a_statement_can_edit() {
        assert_all(
            false,
            &[
                "Fix the failing login test",
                "improve the print layout",
                "Show the project name in the pill",
                "Tell the user when the upload fails",
                "Let's show a spinner while the list loads",
                "Investigate the crash on launch",
            ],
        );
    }

    #[test]
    fn a_task_that_forbids_changes_only_asks() {
        assert_all(
            true,
            &[
                "Run the tests, don't change anything.",
                "Run the tests but don’t change anything yet",
                "Don't change anything, just tell me what is wrong.",
                "Do not make any changes. Investigate the crash.",
                "Investigate the crash without changing code",
                "Can you run the tests without changing any code?",
                "Never touch the files. Try the new parser.",
                "Look at the parser, don't change anything, and write me a summary.",
            ],
        );
        assert_all(
            false,
            &[
                "Rename the button. Don't change anything else.",
                "Fix the login bug without changing anything in the API",
                "Fix the test, don't touch the parser",
                "Don't change anything but the label",
                "Update the docs without changing any code",
                "Fix the typo in the README but don't change the code.",
                "Upgrade the parser, but don't make changes to the tests",
                "Refactor login without changing the code style",
            ],
        );
    }
}
