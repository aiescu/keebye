//! Names the speaker is likely to say, corrected in the transcript.
//!
//! A speech model has never seen the name of the project in front of the
//! user. It writes "geek bye" for `geek-bye` and "Keeby" for `keebye`. The
//! app does know those names: the folder the focused terminal is working in,
//! its git branch and any extra project names supplied by the caller. [`names`] turns
//! them into a short list, and [`apply`] rewrites a run of one to three
//! spoken words to a name on that list.
//!
//! This is a correction after the fact. The speech engine itself is not
//! biased: the Parakeet path decodes greedily and takes no word list.
//!
//! The danger is the opposite mistake, turning an ordinary word into a name,
//! so every rule here errs towards leaving the transcript alone:
//!
//! - A name must be at least five characters and must not be a common
//!   English word ([`COMMON`]). A project called `notes` or `test` gives no
//!   hint at all.
//! - Words are compared by key: lowercase, letters and digits only. A run
//!   whose key *equals* a name's key is that name ("geek bye", "Geek-Bye" and
//!   "geekbye" are all `geek-bye`), unless every word in the run is a common
//!   word ("not able" is not the project `notable`).
//! - Several words are joined into a name only when together they spell it
//!   exactly, and never across a function word ([`FUNCTION_WORDS`]: "in",
//!   "the", "of", "is"..., and "ein" or "con" where the sentence may not be
//!   English). Joining words that were merely *close* rewrote
//!   ordinary prose: on a branch with the word `streaming` in it, "the
//!   stream in the browser" became "the streaming the browser", and next to
//!   a folder called `voice-edit`, "voice edits" lost its plural.
//! - Only a single word can be corrected when it is merely *close* to a
//!   name, and only to a name that is itself one word. Closeness is edit
//!   distance on the keys: one edit for names of six to nine characters, two
//!   from ten, none below six, and the first letter must agree. The word
//!   must also be capitalised in the middle of a sentence, which is how the
//!   model marks a word it took for a name; "liner" and "Litter is..." stay
//!   as they are next to a project called `linter`. German writes every noun
//!   that way, so a sentence that may be German has no such mark: "der
//!   Termin" is not the project `termine`. A plural or other inflection of a
//!   name is not a misspelling of it, nor is the singular of a plural name.
//! - A word of the branch is weaker evidence than a project's name: a
//!   branch is called after what is being worked on, in ordinary words. So a
//!   branch word ([`Hint::branch`]) is never matched by closeness, only by
//!   an exact key.
//! - The match must be unique. Two names equally close to a word correct
//!   nothing.
//!
//! A corrected name is written in its own casing, like a dictionary entry;
//! the punctuation around it is not touched. A name that is plain lowercase
//! has no casing to impose, so a single word that already spells it is left
//! exactly as the model wrote it.

use crate::dictionary::{self, Boundary};
use crate::languages::Languages;

/// Most names one transcript is checked against.
pub const MAX_NAMES: usize = 24;
/// Shortest name (by key) that is corrected at all.
const MIN_KEY: usize = 5;
/// Longest run of spoken words that can be one name.
const MAX_RUN: usize = 3;

/// Words too ordinary to be a hint, and too ordinary to be rewritten.
///
/// Two uses. A name whose key is on this list is dropped: it would turn the
/// plain word into the name every time it is said. And a run of several
/// words that are *all* on this list is never joined into a name.
#[rustfmt::skip]
const COMMON: &[&str] = &[
    // Function words, including the short ones a multi-word run is made of.
    "a", "an", "the", "and", "or", "but", "if", "so", "as", "at", "by", "for", "from", "in",
    "into", "of", "off", "on", "onto", "out", "over", "to", "up", "with", "about", "above",
    "after", "again", "against", "all", "also", "always", "am", "any", "are", "be", "because",
    "been", "before", "being", "below", "between", "both", "can", "could", "did", "do", "does",
    "doing", "done", "down", "during", "each", "even", "every", "few", "get", "go", "going",
    "got", "had", "has", "have", "having", "he", "her", "here", "hers", "him", "his", "how",
    "i", "is", "it", "its", "just", "let", "like", "made", "make", "many", "may", "maybe", "me",
    "might", "more", "most", "much", "must", "my", "never", "new", "no", "not", "now", "often",
    "once", "one", "only", "other", "our", "ours", "own", "please", "put", "really", "right",
    "same", "say", "see", "she", "should", "since", "some", "still", "such", "take", "than",
    "thanks", "that", "their", "theirs", "them", "then", "there", "these", "they", "thing",
    "things", "think", "this", "those", "three", "through", "today", "too", "two", "under",
    "until", "us", "use", "very", "want", "was", "we", "well", "were", "what", "when", "where",
    "which", "while", "who", "whom", "whose", "why", "will", "would", "yes", "yet", "you",
    "your", "yours", "able", "back", "come", "first", "give", "good", "great", "know", "last",
    "little", "long", "look", "need", "next", "people", "second", "time", "way", "work", "year",
    "day", "set", "run", "add", "end", "old", "big", "small",
    // Words folders and branches are routinely called.
    "main", "master", "trunk", "develop", "development", "feature", "features", "bugfix",
    "hotfix", "fixes", "fixed", "release", "releases", "staging", "production", "branch",
    "merge", "patch", "update", "updates", "change", "changes", "draft", "final", "latest",
    "stable", "legacy", "backup", "archive", "scratch", "sandbox", "example", "examples",
    "sample", "samples", "demo", "tests", "test", "testing", "notes", "note", "docs",
    "document", "documents", "project", "projects", "code", "source", "sources", "build",
    "builds", "tools", "tool", "utils", "common", "shared", "config", "settings", "default", "factory",
    "data", "files", "file", "images", "image", "assets", "public", "private", "personal",
    "website", "site", "server", "client", "backend", "frontend", "mobile", "desktop",
    "android", "windows", "linux", "service", "services", "system", "library", "package",
    "packages", "module", "modules", "plugin", "plugins", "script", "scripts", "hello", "world",
    "home", "user", "users", "admin", "local", "remote", "origin", "click", "button", "window",
    "screen", "start", "stop", "open", "close", "write", "read", "delete", "remove", "create",
    "check", "clean", "clear", "quick", "simple", "basic", "empty", "issue", "issues", "error",
    "errors", "report", "review", "version", "number", "list", "table", "group", "level",
    "point", "state", "status", "value", "event", "events", "order", "paper", "place", "power",
    "price", "water", "house", "money", "music", "story", "night", "light", "morning", "monday",
    "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday",
];

/// Words that hold a sentence together. A run of spoken words with one of
/// these in it is a phrase, never a name said in pieces.
#[rustfmt::skip]
const FUNCTION_WORDS: &[&str] = &[
    "a", "an", "the", "and", "or", "but", "nor", "if", "so", "as", "at", "by", "for", "from",
    "in", "into", "of", "off", "on", "onto", "out", "over", "to", "up", "with", "about",
    "than", "then", "that", "this", "these", "those", "there", "here",
    "is", "it", "its", "am", "are", "was", "were", "be", "been", "being", "do", "does", "did",
    "has", "have", "had", "will", "would", "can", "could", "should", "may", "might", "must",
    "i", "me", "my", "we", "us", "our", "you", "your", "he", "him", "his", "she", "her",
    "they", "them", "their", "not", "no",
];

/// A name the transcript is corrected against, and how far it is trusted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hint {
    pub text: String,
    /// A word of the git branch rather than a project's name: matched by an
    /// exact key only, never by closeness.
    pub branch: bool,
}

impl Hint {
    /// A project's name, often taken from its repository folder.
    pub fn project(text: &str) -> Hint {
        Hint {
            text: text.to_string(),
            branch: false,
        }
    }

    /// One word of the current branch.
    pub fn branch(text: &str) -> Hint {
        Hint {
            text: text.to_string(),
            branch: true,
        }
    }
}

/// Endings that make a word an inflection of another rather than a
/// misspelling of it.
const INFLECTIONS: &[&str] = &["s", "es", "d", "ed", "er", "ly", "ing"];

/// Lowercase letters and digits of `text`: what two spellings of one name
/// have in common.
fn key(text: &str) -> String {
    let mut key = dictionary::key(text);
    key.retain(dictionary::word_character);
    key
}

fn is_common(key: &str) -> bool {
    COMMON.contains(&key)
}

/// Whether `name` may be used as a hint: long enough, with a letter in it,
/// and not an ordinary word.
fn eligible(name: &str) -> bool {
    let key = key(name);
    key.chars().count() >= MIN_KEY && key.chars().any(char::is_alphabetic) && !is_common(&key)
}

/// The names worth correcting a transcript against, most trusted first.
///
/// `projects` are folder names (the repository the terminal is in, and the
/// repository a worktree belongs to). `branch` is the current git branch; it
/// is split into its words, because a branch is spoken a word at a time.
/// `extra_projects` optionally supplies additional project names.
///
/// Names that are too short or too ordinary are dropped, as are repeats, and
/// the list stops at [`MAX_NAMES`]. Branch words come last so they are the
/// first to go.
pub fn names(projects: &[String], branch: Option<&str>, extra_projects: &[String]) -> Vec<Hint> {
    let branch_words = branch
        .into_iter()
        .flat_map(|b| b.split(|c| !dictionary::word_character(c)))
        .map(Hint::branch);
    let mut seen: Vec<String> = Vec::new();
    let mut out = Vec::new();
    for hint in projects
        .iter()
        .chain(extra_projects)
        .map(|n| Hint::project(n.trim()))
        .chain(branch_words)
    {
        if out.len() == MAX_NAMES {
            break;
        }
        let key = key(&hint.text);
        if eligible(&hint.text) && !seen.contains(&key) {
            seen.push(key);
            out.push(hint);
        }
    }
    out
}

/// The branch a `.git/HEAD` file points at, or `None` for a detached head or
/// anything else that is not a branch reference.
pub fn branch_from_head(head: &str) -> Option<String> {
    let branch = head
        .lines()
        .next()?
        .trim()
        .strip_prefix("ref:")?
        .trim()
        .strip_prefix("refs/heads/")?;
    (!branch.is_empty()).then(|| branch.to_string())
}

/// Edits (insert, delete, substitute) between `a` and `b`, or `None` once
/// they exceed `budget`.
fn distance(a: &str, b: &str, budget: usize) -> Option<usize> {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if a.len().abs_diff(b.len()) > budget {
        return None;
    }
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, &ca) in a.iter().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, &cb) in b.iter().enumerate() {
            let substitute = diagonal + usize::from(ca != cb);
            diagonal = row[j + 1];
            row[j + 1] = substitute.min(row[j] + 1).min(row[j + 1] + 1);
        }
    }
    let edits = row[b.len()];
    (edits <= budget).then_some(edits)
}

/// How far a spoken key may be from a name's key of `len` characters.
fn budget(len: usize) -> usize {
    match len {
        0..=5 => 0,
        6..=9 => 1,
        _ => 2,
    }
}

/// Whether `spoken` and `name` are two forms of one word: "zephyrs" for
/// `zephyr`, "customer" for `customers`. A name with a capital inside is no
/// ordinary word, so "elevenlab" is a misspelling of `ElevenLabs`.
fn inflected(spoken: &str, name: &Name<'_>) -> bool {
    let stem = |word: &str, ending: &str| word.strip_suffix(ending).map(str::to_string);
    let stems = |word: &str| {
        let endings = INFLECTIONS.iter().chain(&[""]);
        endings.filter_map(|e| stem(word, e)).collect::<Vec<_>>()
    };
    let brand = name.text.chars().skip(1).any(char::is_uppercase);
    let of_name = stems(&name.key);
    stems(spoken).iter().any(|s| of_name.contains(s)) && !(brand && name.key.starts_with(spoken))
}

/// Whether `spoken` may be `name` with the ending of another language, as in
/// the Polish "Pavleura" or the Czech "v Praze": after the same beginning it
/// has one to three letters more, or in place of the last one.
fn declined(spoken: &str, name: &str) -> bool {
    let same = spoken.chars().zip(name.chars());
    let stem = same.take_while(|(a, b)| a == b).count();
    let rest = |word: &str| word.chars().count() - stem;
    (1..=3).contains(&rest(spoken)) && rest(name) <= 1
}

struct Name<'a> {
    text: &'a str,
    key: String,
    /// Whether a word that is only close to this name may be corrected to
    /// it: a project's name that is a single word.
    fuzzy: bool,
}

/// The one name within reach of the single word `spoken`, if there is
/// exactly one.
fn close<'a>(spoken: &str, names: &'a [Name<'a>]) -> Option<&'a Name<'a>> {
    let mut found = names.iter().filter(|name| {
        name.fuzzy
            && name.key.chars().next() == spoken.chars().next()
            && distance(spoken, &name.key, budget(name.key.chars().count())).is_some()
    });
    let first = found.next()?;
    found.next().is_none().then_some(first)
}

/// A run of letters and digits (`word`) or of everything else.
struct Token<'a> {
    word: bool,
    personal: bool,
    text: &'a str,
}

fn tokenize<'a>(text: &'a str, personal: &dictionary::Protected) -> Vec<Token<'a>> {
    let literals = dictionary::Protected::literals(text);
    let mut tokens = Vec::new();
    let mut start = 0;
    let mut kind: Option<bool> = None;
    for (at, ch) in text.char_indices() {
        let word = dictionary::word_character(ch);
        if kind.is_some_and(|k| k != word) {
            tokens.push(Token {
                word: !word && !literals.contains(start),
                personal: personal.contains(start),
                text: &text[start..at],
            });
            start = at;
        }
        kind = Some(word);
    }
    if let Some(word) = kind {
        tokens.push(Token {
            word: word && !literals.contains(start),
            personal: personal.contains(start),
            text: &text[start..],
        });
    }
    tokens
}

/// What to do with the run of words starting at a token.
enum Verdict<'a> {
    /// Write this name over the run.
    Rewrite(&'a str),
    /// The run is a name already; leave it and look no further.
    Keep,
}

/// Whether the word at `tokens[at]` opens a sentence: nothing before it, or
/// a sentence end between it and the previous word.
fn opens_sentence(tokens: &[Token<'_>], at: usize) -> bool {
    at == 0
        || !tokens[..at].iter().any(|t| t.word)
        || tokens[at - 1].text.contains(['.', '!', '?', '\n'])
}

/// The words of the run of `count` words starting at `tokens[at]`, when they
/// are separated by nothing but spaces, hyphens or underscores. Returns the
/// words and the index just past the run.
fn run<'a>(tokens: &[Token<'a>], at: usize, count: usize) -> Option<(Vec<&'a str>, usize)> {
    let mut words = vec![tokens[at].text];
    let mut end = at + 1;
    while words.len() < count {
        let (gap, next) = (tokens.get(end)?, tokens.get(end + 1)?);
        if !next.word || !gap.text.chars().all(|c| c == ' ' || c == '-' || c == '_') {
            return None;
        }
        words.push(next.text);
        end += 2;
    }
    Some((words, end))
}

fn judge<'a>(
    tokens: &[Token<'_>],
    at: usize,
    words: &[&str],
    names: &'a [Name<'a>],
    languages: &Languages,
) -> Option<Verdict<'a>> {
    let keys: Vec<String> = words.iter().map(|w| key(w)).collect();
    let spoken = keys.concat();
    let single = words.len() == 1;
    let all_common = keys.iter().all(|k| is_common(k));
    // A run has a gap between every two words.
    let end = at + 2 * words.len() - 1;
    let text = |tokens: &[Token<'_>]| tokens.iter().map(|t| t.text).collect::<String>();
    let around = || (text(&tokens[..at]), text(&tokens[end..]));

    if let Some(name) = names.iter().find(|n| n.key == spoken) {
        if single {
            // The same word. Only a name with casing or punctuation of its
            // own has anything to change.
            let plain = name
                .text
                .chars()
                .all(|c| dictionary::word_character(c) && !c.is_uppercase());
            return Some(if plain || name.text == words[0] {
                Verdict::Keep
            } else {
                Verdict::Rewrite(name.text)
            });
        }
        // Several words that spell the name between them, unless a
        // function word is among them: that is a phrase.
        let phrase = keys.iter().any(|k| FUNCTION_WORDS.contains(&k.as_str()))
            || keys.iter().any(|k| languages.joins_a_sentence(k)) && {
                let (before, after) = around();
                languages.may_not_be_english(&before, &after)
            };
        return (!all_common && !phrase).then_some(Verdict::Rewrite(name.text));
    }

    // Only close. Several words are never joined on that evidence.
    if !single {
        return None;
    }
    let name = close(&spoken, names)?;
    let capitalised = words[0].chars().next().is_some_and(char::is_uppercase);
    let marked_as_name = capitalised && !opens_sentence(tokens, at);
    if !marked_as_name || all_common || inflected(&spoken, name) {
        return None;
    }
    let (before, after) = around();
    let ordinary = languages.may_be(&["de"], &before, &after)
        || declined(&spoken, &name.key) && languages.may_not_be_english(&before, &after);
    (!ordinary).then_some(Verdict::Rewrite(name.text))
}

/// Rewrite runs of one to three words in `text` to the name in `names` they
/// spell or nearly spell (see the module docs for what counts). Text is
/// returned unchanged when `names` is empty or holds nothing usable.
pub fn apply(text: &str, names: &[Hint], languages: &Languages) -> String {
    let initial = &mut dictionary::Initial::default();
    apply_with_dictionary(text, names, &[], languages, initial)
}

/// Personal replacements take priority over project names on the same
/// span. For other recognized names, honor a saved spelling exactly once.
pub(crate) fn apply_with_dictionary(
    text: &str,
    names: &[Hint],
    user: &[(String, String)],
    languages: &Languages,
    initial: &mut dictionary::Initial,
) -> String {
    let names: Vec<Name<'_>> = names
        .iter()
        .filter(|n| eligible(&n.text))
        .take(MAX_NAMES)
        .map(|n| {
            let text = n.text.trim();
            Name {
                text,
                key: key(text),
                fuzzy: !n.branch && text.chars().all(char::is_alphanumeric),
            }
        })
        .collect();
    if names.is_empty() {
        return dictionary::apply_tracking(text, user, None, initial);
    }

    let mut personal = dictionary::Protected::default();
    let text = dictionary::apply_tracking(text, user, Some(&mut personal), initial);
    let tokens = tokenize(&text, &personal);
    let mut spelling = dictionary::name_spellings(user);
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    'tokens: while at < tokens.len() {
        if tokens[at].word {
            // Longest run first, so "geek bye" is one name and not a word
            // followed by a stray "bye".
            for count in (1..=MAX_RUN).rev() {
                let Some((words, end)) = run(&tokens, at, count) else {
                    continue;
                };
                match judge(&tokens, at, &words, &names, languages) {
                    Some(Verdict::Rewrite(name)) => {
                        let boundary =
                            dictionary::boundary(&tokens[..at], &tokens[end..], |t| t.text);
                        if boundary == Boundary::Identifier {
                            continue;
                        }
                        let source = &tokens[at..end];
                        if source.iter().any(|t| t.personal) {
                            // "geek buy" + buy → bye can still join as
                            // geek-bye. Never change a personal word or
                            // replace a space inside a personal phrase.
                            if words.len() == 1
                                || source.iter().any(|t| t.personal && !t.word)
                                || !name.split(['-', '_']).eq(words.iter().copied())
                            {
                                break;
                            }
                            out.push_str(name);
                        } else if boundary == Boundary::Whole {
                            out.push_str(
                                spelling(name)
                                    .map(|s| initial.remember(&out, s))
                                    .unwrap_or(name),
                            );
                        } else {
                            out.push_str(name);
                        }
                        at = end;
                        continue 'tokens;
                    }
                    Some(Verdict::Keep) => break,
                    None => {}
                }
            }
        }
        out.push_str(tokens[at].text);
        at += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn languages(codes: &[&str]) -> Languages {
        Languages::new(&codes.iter().map(|c| c.to_string()).collect::<Vec<_>>())
    }

    // Most tests here are about somebody who dictates in English.
    fn apply(text: &str, names: &[Hint]) -> String {
        super::apply(text, names, &languages(&["en"]))
    }

    #[test]
    fn project_names_avoid_url_queries_and_code() {
        let text = "Try geekbye, https://example.org?q=geekbye, www.geekbye.dev and `cd geekbye`.";
        assert_eq!(
            apply(text, &[Hint::project("GeekBye")]),
            text.replacen("geekbye", "GeekBye", 1)
        );
    }

    #[test]
    fn a_project_correction_cannot_leak_into_identifiers() {
        let text = concat!(
            "Use geekbye. Keep @geekbye, /tmp/geekbye, geekbye@example.org, ",
            "geekbye.rs, user_geekbye, geekbye-tool and #geekbye."
        );
        let user = [("GeekBye".into(), "MyRepo".into())];
        assert_eq!(
            apply_with_dictionary(
                text,
                &[Hint::project("GeekBye")],
                &user,
                &Languages::default(),
                &mut dictionary::Initial::default()
            ),
            text.replacen("geekbye", "MyRepo", 1)
        );
    }

    fn list(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    /// `names` as project names.
    fn hints(names: &[&str]) -> Vec<Hint> {
        names.iter().map(|n| Hint::project(n)).collect()
    }

    fn fix(text: &str, names: &[&str]) -> String {
        apply(text, &hints(names))
    }

    /// The names a terminal in `folder` on `branch` gives.
    fn place(folder: &str, branch: &str) -> Vec<Hint> {
        names(&list(&[folder]), Some(branch), &[])
    }

    // -- which names are hints ----------------------------------------------

    #[test]
    fn names_come_from_folders_extra_projects_and_the_words_of_the_branch() {
        let names = names(
            &list(&["geek-bye"]),
            Some("fix/overlay-click-through-desync"),
            &list(&["Pavleur"]),
        );
        // "fix" is too short; "click" and "through" are ordinary words.
        assert_eq!(
            names,
            vec![
                Hint::project("geek-bye"),
                Hint::project("Pavleur"),
                Hint::branch("overlay"),
                Hint::branch("desync"),
            ]
        );
    }

    #[test]
    fn ordinary_short_and_numeric_names_are_not_hints() {
        for name in [
            "notes", "test", "Tests", "Factory", "main", "docs", "app", "v2", "2024", "12345",
        ] {
            assert!(
                names(&list(&[name]), Some(name), &list(&[name])).is_empty(),
                "{name}"
            );
        }
    }

    #[test]
    fn repeats_are_dropped_and_the_list_is_capped_with_branch_words_last() {
        let same = names(&list(&["keebye", "Keebye", "kee-bye"]), Some("keebye"), &[]);
        assert_eq!(same, hints(&["keebye"]));

        let many: Vec<String> = (0..40).map(|n| format!("project{n:02}x")).collect();
        let capped = names(&many, Some("zebrafish"), &[]);
        assert_eq!(capped.len(), MAX_NAMES);
        assert!(capped.iter().all(|hint| !hint.branch));
    }

    #[test]
    fn the_branch_is_read_from_a_head_file() {
        let head = "ref: refs/heads/ve/transcript\n";
        assert_eq!(branch_from_head(head), Some("ve/transcript".to_string()));
        // Detached, empty or not a branch.
        for head in [
            "4b825dc642cb6eb9a060e54bf8d69288fbee4904\n",
            "",
            "ref: refs/heads/\n",
            "ref: refs/tags/v1\n",
        ] {
            assert_eq!(branch_from_head(head), None, "{head:?}");
        }
    }

    // -- what is corrected ---------------------------------------------------

    #[test]
    fn nothing_changes_without_names() {
        let text = "Open the Geek Bye repo, please.";
        assert_eq!(apply(text, &[]), text);
        assert_eq!(fix(text, &["notes", "app"]), text);
        assert_eq!(fix("", &["keebye"]), "");
    }

    #[test]
    fn words_that_spell_a_name_are_joined_into_it() {
        let names = ["geek-bye"];
        assert_eq!(
            fix("open the geek bye repo", &names),
            "open the geek-bye repo"
        );
        assert_eq!(
            fix("open the Geek Bye repo", &names),
            "open the geek-bye repo"
        );
        assert_eq!(
            fix("open the geekbye repo", &names),
            "open the geek-bye repo"
        );
        assert_eq!(
            fix("it is in super ai skills now", &["super-ai-skills"]),
            "it is in super-ai-skills now"
        );
    }

    #[test]
    fn a_name_is_written_in_its_own_casing() {
        assert_eq!(
            fix("push geekbye today", &["GeekBye"]),
            "push GeekBye today"
        );
        assert_eq!(fix("Geekbye is ready.", &["GeekBye"]), "GeekBye is ready.");
        assert_eq!(
            fix("the eleven labs key", &["ElevenLabs"]),
            "the ElevenLabs key"
        );
    }

    #[test]
    fn canonical_project_names_match_without_losing_accents_or_changing_literals() {
        let mac = "Cafe\u{301}Lab";
        assert_eq!(fix("Open CaféLab.", &[mac]), format!("Open {mac}."));
        assert_eq!(fix(&format!("Open {mac}."), &["CaféLab"]), "Open CaféLab.");
        for unchanged in [
            "Open cafelab.",
            "Open `Cafe\u{301}Lab`.",
            "Keep Cafe\u{301}Lab.ts.",
            "Try https://example.test/Cafe\u{301}Lab now.",
        ] {
            assert_eq!(fix(unchanged, &[mac]), unchanged);
        }
        assert_eq!(names(&[mac.into(), "CaféLab".into()], None, &[]).len(), 1);
        assert_eq!(fix("Open CAFÉLAB.", &["cafe\u{301}lab"]), "Open CAFÉLAB.");
    }

    #[test]
    fn a_plain_lowercase_name_leaves_the_same_word_as_the_model_wrote_it() {
        // Nothing to correct: it is the same word, and the capital belongs
        // to the sentence.
        let text = "Keebye is ready. I like keebye.";
        assert_eq!(fix(text, &["keebye"]), text);
        assert_eq!(
            fix("Transcript of the call.", &["transcript"]),
            "Transcript of the call."
        );
    }

    #[test]
    fn punctuation_around_a_name_is_kept() {
        assert_eq!(fix("(geek bye), then.", &["geek-bye"]), "(geek-bye), then.");
        assert_eq!(
            fix("Is it \"Geek Bye\"?", &["GeekBye"]),
            "Is it \"GeekBye\"?"
        );
        // A sentence end between two words is not a name split in two.
        assert_eq!(fix("the geek. Bye now", &["geek-bye"]), "the geek. Bye now");
        assert_eq!(fix("the geek, bye now", &["geek-bye"]), "the geek, bye now");
    }

    // -- near misses ---------------------------------------------------------

    #[test]
    fn several_words_are_a_name_only_when_they_spell_it_exactly() {
        assert_eq!(fix("open kee bye now", &["keebye"]), "open keebye now");
        // Close is not enough for a run of words: these are just words.
        for text in ["open key bye now", "open key by now"] {
            assert_eq!(fix(text, &["keebye"]), text, "{text}");
        }
        assert_eq!(fix("open geek by now", &["geek-bye"]), "open geek by now");
    }

    #[test]
    fn ordinary_prose_next_to_a_branch_or_folder_name_is_left_alone() {
        // The worktree this was found in.
        let here = place("voice-edit", "feat/voice-edit-and-streaming");
        assert!(here.contains(&Hint::branch("streaming")));
        for text in [
            "the stream in the browser",
            "Open the stream in a new tab.",
            "I made two voice edits today",
            "the voice edits are done",
            "a stream is fine, streams are better",
            "we were Streamin all night",
            "Stream it, edit it, voice it.",
            "he will edit the voice over",
        ] {
            assert_eq!(apply(text, &here), text, "{text}");
        }
        // The same names as project names: still no joining of near misses.
        for text in ["the stream in the browser", "I made two voice edits today"] {
            assert_eq!(fix(text, &["voice-edit", "streaming"]), text, "{text}");
        }
        // What does still work there: the name said in full.
        assert_eq!(
            apply("push the voice edit branch", &here),
            "push the voice-edit branch"
        );
    }

    #[test]
    fn a_run_with_a_function_word_in_it_is_a_phrase_not_a_name() {
        for (text, name) in [
            ("put it in memory first", "in-memory"),
            ("that was out of office work", "outofoffice"),
            ("log in to the box", "login"),
            ("the over lay is fine", "overlay"),
            ("it is on call again", "oncall"),
        ] {
            assert_eq!(fix(text, &[name]), text, "{text}");
        }
        for (language, text, name) in [
            ("de", "Das ist ein Kauf auf Probe.", "einkauf"),
            ("de", "Es geht um Satz drei.", "umsatz"),
            ("de", "Ich rede mit Arbeitern von dort.", "mitarbeitern"),
            ("es", "No hay con trato mejor.", "contrato"),
        ] {
            for chosen in [&[language][..], &["en", language], &[]] {
                let typed = super::apply(text, &hints(&[name]), &languages(chosen));
                assert_eq!(typed, text, "{chosen:?}");
            }
        }
        // "Jest" is Polish, "os" and "para" are Portuguese: only for who speaks it.
        for (text, name, joined, language) in [
            ("Open jest utils", "jest-utils", "Open jest-utils", "pl"),
            ("Open os map", "osmap", "Open osmap", "pt"),
            ("Open para graph", "paragraph", "Open paragraph", "es"),
        ] {
            for chosen in [&["en"][..], &["en", "ro"], &["en", "de"]] {
                let typed = super::apply(text, &hints(&[name]), &languages(chosen));
                assert_eq!(typed, joined, "{chosen:?}");
            }
            for chosen in [&["en", language][..], &[]] {
                let typed = super::apply(text, &hints(&[name]), &languages(chosen));
                assert_eq!(typed, text, "{chosen:?}");
            }
        }
        // The same names without a function word in the run are still joined.
        assert_eq!(
            fix("check the geek bye log", &["geek-bye"]),
            "check the geek-bye log"
        );
    }

    #[test]
    fn a_branch_word_is_matched_exactly_or_not_at_all() {
        let text = "the Desynk happened again";
        // As a project name the capitalised near miss is corrected...
        assert_eq!(fix(text, &["desync"]), "the desync happened again");
        // ...as a word of the branch it is not.
        assert_eq!(apply(text, &[Hint::branch("desync")]), text);
        assert_eq!(
            apply("rebase the Overlai branch", &[Hint::branch("overlay")]),
            "rebase the Overlai branch"
        );
        // An exact match still takes the branch word's own casing.
        assert_eq!(
            apply("the webgpu path", &[Hint::branch("WebGPU")]),
            "the WebGPU path"
        );
    }

    #[test]
    fn a_name_of_several_words_is_never_matched_by_closeness() {
        // "Geekby" is one edit from `geek-bye`, but that name is two words.
        assert_eq!(
            fix("push to Geekby now", &["geek-bye"]),
            "push to Geekby now"
        );
        assert_eq!(
            fix("push to geekbye now", &["geek-bye"]),
            "push to geek-bye now"
        );
    }

    #[test]
    fn one_word_is_corrected_only_when_the_model_marked_it_as_a_name() {
        let names = ["keebye"];
        assert_eq!(
            fix("I pushed it to Keeby today.", &names),
            "I pushed it to keebye today."
        );
        assert_eq!(fix("Is it Keebie?", &names), "Is it keebye?");
        // Lowercase, or capitalised only because it opens a sentence.
        assert_eq!(
            fix("I pushed it to keeby today.", &names),
            "I pushed it to keeby today."
        );
        assert_eq!(
            fix("Keeby is ready. Keeby is fast.", &names),
            "Keeby is ready. Keeby is fast."
        );
    }

    #[test]
    fn real_words_one_letter_from_a_name_are_left_alone() {
        let names = ["linter", "render", "vercel"];
        for text in [
            "the liner notes are long",
            "Litter is a problem here.",
            "a tender moment",
            "winter is coming",
            "the vessel sank",
            "she will lend her pen",
        ] {
            assert_eq!(fix(text, &names), text, "{text}");
        }
    }

    #[test]
    fn an_inflection_of_a_name_is_not_a_misspelling_of_it() {
        assert_eq!(
            fix("all the Zephyrs agree", &["zephyr"]),
            "all the Zephyrs agree"
        );
        assert_eq!(fix("we Dockerized it", &["dockerize"]), "we Dockerized it");
    }

    #[test]
    fn a_german_noun_does_not_become_the_project_it_resembles() {
        for (project, said) in [
            ("projekte", "Bitte öffne das Projekt und lies die Dateien."),
            ("termine", "Der Termin ist morgen."),
            ("rechnungen", "Die Rechnung fehlt noch."),
            ("bestellung", "Zeig mir alle Bestellungen von heute."),
            ("inventar", "Die Inventur ist fertig."),
            ("planer", "Morgen kommt der Planet ins Bild."),
        ] {
            for chosen in [&["de"][..], &["en", "de"], &[]] {
                let typed = super::apply(said, &hints(&[project]), &languages(chosen));
                assert_eq!(typed, said, "{chosen:?}");
            }
        }
        // Said in full it still is the project, and English has the mark.
        for (said, typed) in [
            ("Öffne bitte geek bye.", "Öffne bitte geek-bye."),
            (
                "I pushed the Keeby repo today.",
                "I pushed the keebye repo today.",
            ),
        ] {
            for chosen in [&["en", "de"][..], &[]] {
                let names = hints(&["geek-bye", "keebye"]);
                assert_eq!(super::apply(said, &names, &languages(chosen)), typed);
            }
        }
    }

    #[test]
    fn a_word_next_to_its_plural_folder_keeps_its_number() {
        for (project, said) in [
            ("customers", "Open the Customer page."),
            ("accounts", "Rename the Account class."),
            ("reports", "Start the Reporting job."),
        ] {
            assert_eq!(fix(said, &[project]), said);
        }
    }

    #[test]
    fn a_name_keeps_the_ending_of_another_language() {
        for (language, said) in [
            ("pl", "Otwórz projekt Pavleura i sprawdź logi."),
            ("cs", "Chyba je v Pavleuru od včera."),
            ("fi", "Avaa Pavleurin asetukset."),
            ("hu", "Nyisd meg a Pavleurt most."),
        ] {
            for chosen in [&[language][..], &["en", language], &[]] {
                let typed = super::apply(said, &hints(&["pavleur"]), &languages(chosen));
                assert_eq!(typed, said, "{chosen:?}");
            }
        }
        // A letter that is wrong inside the name is still a mistake.
        let typed = super::apply(
            "deschide Păvleur acum",
            &hints(&["pavleur"]),
            &languages(&["ro"]),
        );
        assert_eq!(typed, "deschide pavleur acum");
    }

    #[test]
    fn short_names_are_matched_exactly_or_not_at_all() {
        assert_eq!(
            fix("build it with tauri", &["Tauri"]),
            "build it with Tauri"
        );
        assert_eq!(fix("build it with Tori", &["Tauri"]), "build it with Tori");
        assert_eq!(
            fix("build it with Taury", &["Tauri"]),
            "build it with Taury"
        );
    }

    #[test]
    fn longer_names_allow_two_edits() {
        let names = ["ElevenLabs"];
        assert_eq!(
            fix("call the Elevenlab API", &names),
            "call the ElevenLabs API"
        );
        // Two words that only nearly spell it are left as words.
        assert_eq!(
            fix("call the Eleven Lab API", &names),
            "call the Eleven Lab API"
        );
        assert_eq!(
            fix("call the Elevenlads API", &names),
            "call the ElevenLabs API"
        );
        // Three edits.
        assert_eq!(
            fix("call the Elevenpath API", &names),
            "call the Elevenpath API"
        );
    }

    #[test]
    fn common_words_are_never_joined_into_a_name() {
        assert_eq!(fix("I was not able to", &["notable"]), "I was not able to");
        assert_eq!(fix("go into it", &["gointo"]), "go into it");
        assert_eq!(fix("My Notes are here", &["notes"]), "My Notes are here");
        assert_eq!(fix("run the Test again", &["test"]), "run the Test again");
    }

    #[test]
    fn a_name_does_not_swallow_the_word_next_to_it() {
        // "typescriptis" is two edits from the name; so is "typescript".
        let names = ["typescript"];
        assert_eq!(fix("typescript is strict", &names), "typescript is strict");
        assert_eq!(
            fix("so Typescrip is strict", &names),
            "so typescript is strict"
        );
        assert_eq!(fix("Typescrip is strict", &names), "Typescrip is strict");
        assert_eq!(
            fix("in typescript we trust", &names),
            "in typescript we trust"
        );
    }

    #[test]
    fn a_match_must_be_unique_and_an_exact_one_wins() {
        assert_eq!(fix("ask Keeby now", &["keebye", "keebyo"]), "ask Keeby now");
        assert_eq!(
            fix("ask geekbye now", &["GeekBye", "geekbyte"]),
            "ask GeekBye now"
        );
    }

    #[test]
    fn letters_outside_ascii_are_compared_as_characters() {
        // One edit: "ă" for "a" is one character, whatever its bytes.
        assert_eq!(
            fix("deschide Păvleur acum", &["pavleur"]),
            "deschide pavleur acum"
        );
        assert_eq!(
            fix("open the Müsli Bar repo", &["müslibar"]),
            "open the müslibar repo"
        );
    }

    #[test]
    fn distance_counts_edits_and_gives_up_past_the_budget() {
        assert_eq!(distance("keebye", "keebye", 1), Some(0));
        assert_eq!(distance("keeby", "keebye", 1), Some(1));
        assert_eq!(distance("keybye", "keebye", 1), Some(1));
        assert_eq!(distance("keyby", "keebye", 1), None);
        assert_eq!(distance("keyby", "keebye", 2), Some(2));
        assert_eq!(distance("", "abc", 2), None);
    }
}
