//! The product lexicon: names Keebye's users say all day and the speech
//! model has never seen.
//!
//! Parakeet writes "Kibi" for Keebye and "Cloud Call" for Claude Code.
//! This list ships with the app, is always on,
//! and runs after the user dictionary (whose entries win: a heard form the
//! user mapped themselves is never touched here).
//!
//! Matching works like the dictionary: whole words, case-insensitive, never
//! inside a longer word, the punctuation around a match left as it was, and
//! the name written in its own casing. What differs is that many heard forms
//! are also ordinary words ("cloud call", "codecs"), so each
//! entry carries a [`Guard`] saying what evidence it needs:
//!
//! - the model's own capitalisation: a word capitalised in the middle of a
//!   sentence, or a run of capitalised words, is how it marks a name it did
//!   not know ("that Cloud Call did"). It says nothing where the sentence may
//!   be German, which writes every noun that way;
//! - the context: another agent or product name in the same dictation, or
//!   the dictation going into a terminal.
//!
//! When the evidence is missing the transcript is left alone: a wrong name
//! in the middle of prose is worse than a misheard one.

use crate::dictionary::{self, Boundary};
use crate::languages::Languages;
use std::{collections::HashMap, sync::OnceLock};

/// What an entry needs before it may rewrite.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Guard {
    /// The heard form is never an ordinary phrase.
    Always,
    /// "kodex": a code of conduct in German, Czech, Slovak and Swedish. There it
    /// is [`Guard::Context`], elsewhere [`Guard::Always`].
    Kodex,
    /// Capitalised by the model as a name, or said next to another product.
    Cue,
    /// Said next to another product (or in a terminal).
    Context,
    /// A related word within this sentence, even in a terminal.
    Near(&'static [&'static str]),
    /// "key by": only where "by" cannot be starting a phrase of its own.
    KeyBy,
    /// "codecs": [`Guard::Cue`], and the dictation is not about media.
    Codecs,
    /// Always, unless written as code ("keyBy" is lodash).
    NotCamel,
}

struct Entry {
    heard: Vec<&'static str>,
    name: &'static str,
    guard: Guard,
    /// The match is skipped after this word ("Google Cloud Code").
    not_after: Option<&'static str>,
    /// The match is skipped before any of these words ("the Cloud Code
    /// extension" is Google's).
    not_before: &'static [&'static str],
}

fn entry(heard: &[&'static str], name: &'static str, guard: Guard) -> Entry {
    Entry {
        heard: heard.to_vec(),
        name,
        guard,
        not_after: None,
        not_before: &[],
    }
}

fn entries() -> Vec<Entry> {
    use Guard::*;
    let mut list = vec![
        // Keebye
        entry(&["kibi"], "Keebye", Always),
        entry(&["kibai"], "Keebye", Always),
        entry(&["keeby"], "Keebye", Always),
        entry(&["kiby"], "Keebye", Always),
        entry(&["kibye"], "Keebye", Always),
        entry(&["kebye"], "Keebye", Always),
        entry(&["kee", "bye"], "Keebye", Always),
        entry(&["kee", "by"], "Keebye", Always),
        entry(&["key", "bye"], "Keebye", Always),
        entry(&["key", "by"], "Keebye", KeyBy),
        entry(&["keyby"], "Keebye", NotCamel),
        // The owner's own voice, measured: "this is Kim Bai".
        entry(&["kim", "bai"], "Keebye", Context),
        // Join the spoken words. A single lowercase token may be a CLI
        // executable or package name, so preserve it exactly.
        entry(&["chat", "gpt"], "ChatGPT", Always),
        entry(&["chat", "g", "p", "t"], "ChatGPT", Always),
        // Codex
        entry(&["kodex"], "Codex", Kodex),
        entry(&["codex"], "Codex", Cue),
        entry(&["code", "x"], "Codex", Cue),
        entry(&["code", "ex"], "Codex", Cue),
        entry(&["codecs"], "Codex", Codecs),
        // The other agent CLIs terminal mode knows (`devtext::AGENT_CLIS`).
        // "Amp" and "Droid" are ordinary words with no misheard form worth
        // a guess, so they are not here.
        entry(&["gemini", "cli"], "Gemini CLI", Always),
        entry(&["gemini", "c", "l", "i"], "Gemini CLI", Always),
        entry(&["open", "code"], "opencode", Context),
        entry(&["aider"], "Aider", Cue),
    ];
    // These are recognition errors heard across English and Romanian
    // speakers. Ordinary phrases such as "Cuba needs" are not aliases.
    let cluster = Near(&[
        "cluster",
        "clusters",
        "pod",
        "pods",
        "kubectl",
        "deploy",
        "deployment",
        "container",
        "containers",
        "namespace",
        "aplicația",
        "aplicatia",
        "serviciul",
    ]);
    for name in [
        "kubernetes",
        "cubernetes",
        "cubaneets",
        "cubanets",
        "cubanates",
    ] {
        list.push(entry(&[name], "Kubernetes", cluster));
    }
    let database = Near(&[
        "database",
        "databases",
        "db",
        "query",
        "migration",
        "migrations",
        "server",
        "backup",
        "table",
        "schema",
        "baza",
        "datele",
        "migrare",
        "interogare",
        "tabel",
    ]);
    list.push(entry(&["postgresql"], "PostgreSQL", database));
    for first in ["postgre", "postgres", "postgur", "postgar", "postgare"] {
        list.push(entry(&[first, "sql"], "PostgreSQL", database));
    }

    // Claude, only in front of one of its products.
    for first in [
        "cloud", "clod", "clawed", "claud", "clawd", "clode", "claude",
    ] {
        for (second, name) in [
            ("code", "Claude Code"),
            ("coat", "Claude Code"),
            ("call", "Claude Code"),
            ("desktop", "Claude Desktop"),
            ("opus", "Claude Opus"),
            ("sonnet", "Claude Sonnet"),
            ("haiku", "Claude Haiku"),
        ] {
            // "a cloud call", "a cloud desktop" are ordinary phrases, and a
            // "cloud haiku" is a poem.
            let guard = match (first, second) {
                ("cloud", "call" | "desktop" | "sonnet" | "haiku") => Cue,
                _ => Always,
            };
            list.push(Entry {
                not_after: Some("google"),
                not_before: &["extension", "plugin"],
                ..entry(&[first, second], name, guard)
            });
        }
    }
    list
}

/// Words that make a dictation about agents and code. None of them is a
/// heard form of an entry, so a word cannot vouch for itself.
const CONTEXT_WORDS: &[&str] = &[
    "agent",
    "agents",
    "claude",
    "keebye",
    "terminal",
    "repo",
    "repository",
    "commit",
    "git",
    "github",
    "prompt",
    "cli",
];

/// Product names, as written, that are context once they are in the text.
const CONTEXT_NAMES: &[&str] = &["Codex", "Gemini CLI", "opencode", "Aider"];

/// Words that make "codecs" mean codecs.
const MEDIA_WORDS: &[&str] = &[
    "video",
    "audio",
    "ffmpeg",
    "mp4",
    "mp3",
    "h264",
    "hevc",
    "av1",
    "vp9",
    "webm",
    "mkv",
    "encode",
    "encoding",
    "decode",
    "decoding",
    "transcode",
    "stream",
    "streaming",
    "media",
    "container",
    "pack",
    "player",
    "vlc",
];

/// What may follow "key by" when it is the name: the end, punctuation, or
/// a word that cannot be the object of "by". "The key by now" is a deadline.
const AFTER_KEY_BY: &[&str] = &[
    "and", "or", "but", "so", "is", "was", "works", "app", "to", "please",
];

/// Nouns that follow the name of a tool: "the Claude call session" is about
/// Claude Code, but "the Claude call" is one request to the model.
const TOOL_NOUNS: &[&str] = &[
    "account",
    "agent",
    "agents",
    "app",
    "chat",
    "cli",
    "command",
    "commands",
    "config",
    "docs",
    "hook",
    "hooks",
    "instance",
    "job",
    "limit",
    "limits",
    "model",
    "pane",
    "plan",
    "process",
    "project",
    "prompt",
    "repo",
    "run",
    "sdk",
    "session",
    "sessions",
    "settings",
    "skill",
    "skills",
    "subscription",
    "tab",
    "tabs",
    "task",
    "tasks",
    "team",
    "terminal",
    "thread",
    "tool",
    "update",
    "usage",
    "user",
    "users",
    "version",
    "window",
    "windows",
];

/// French words before the verb "aider", which means to help.
const BEFORE_FRENCH_AIDER: &[&str] = &[
    "nous", "vous", "les", "à", "pour", "sans", "faire", "va", "vas", "vais", "vont", "allez",
    "allons", "peut", "peux", "pouvez", "pouvons", "peuvent", "pouvoir", "pouvant", "pourra",
    "pourrait", "pourrais", "pourriez", "veut", "veux", "voulez", "veulent", "voudrais", "doit",
    "dois", "devez", "doivent", "devrait", "faut", "aimerais", "pas", "mieux", "aussi", "vraiment",
];

/// The shipped list is immutable. Compile it once, with the most specific
/// forms first. Every heard form in this list starts with an ASCII word.
fn candidates(word: &str) -> &'static [Entry] {
    static INDEX: OnceLock<HashMap<&str, Vec<Entry>>> = OnceLock::new();
    let index = INDEX.get_or_init(|| {
        let mut map: HashMap<_, Vec<_>> = HashMap::new();
        for entry in entries() {
            map.entry(entry.heard[0]).or_default().push(entry);
        }
        for forms in map.values_mut() {
            forms.sort_by_key(|e| std::cmp::Reverse(e.heard.len()));
        }
        map
    });
    let lower;
    let key = if word.bytes().any(|b| b.is_ascii_uppercase()) {
        lower = word.to_ascii_lowercase();
        &lower
    } else {
        word
    };
    index.get(key).map_or(&[], Vec::as_slice)
}

/// Correct product and agent names. The user's own spellings always win.
pub fn apply(
    text: &str,
    user_dictionary: &[(String, String)],
    languages: &Languages,
    tech_context: bool,
) -> String {
    apply_with_initial(
        text,
        user_dictionary,
        languages,
        tech_context,
        &mut dictionary::Initial::default(),
    )
}

pub(crate) fn apply_with_initial(
    text: &str,
    user_dictionary: &[(String, String)],
    languages: &Languages,
    tech_context: bool,
    initial: &mut dictionary::Initial,
) -> String {
    // Names fixed on their own evidence first; their presence is then
    // context for the rest. A terminal already supplies that context.
    let first = rewrite(text, user_dictionary, languages, tech_context, initial);
    if !tech_context && has_context(&first) {
        rewrite(&first, user_dictionary, languages, true, initial)
    } else {
        first
    }
}

fn has_context(text: &str) -> bool {
    CONTEXT_NAMES.iter().any(|n| text.contains(n))
        || tokenize(text)
            .iter()
            .any(|t| t.is_word && CONTEXT_WORDS.contains(&t.text.to_lowercase().as_str()))
}

fn about_media(tokens: &[Token]) -> bool {
    tokens
        .iter()
        .any(|t| t.is_word && MEDIA_WORDS.contains(&t.text.to_lowercase().as_str()))
}

/// Protect only the occurrence covered by a personal rule. For example
/// "Kibi Jones" should neither become "Keebye Jones" nor prevent a separate
/// mention of "Kibi" elsewhere in this sentence from being fixed.
fn protect_personal(tokens: &mut [Token], user: &[(String, String)]) {
    if user.is_empty() {
        return;
    }
    let mut positions: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, token) in tokens.iter().enumerate().filter(|(_, t)| t.is_word) {
        positions
            .entry(token.text.to_ascii_lowercase())
            .or_default()
            .push(i);
    }
    for value in user.iter().flat_map(|(k, v)| [k, v]) {
        // Filter on both ends before testing each occurrence. Many rules
        // can share their first word (for example a list of team names).
        let mut words = value
            .split(|c| !dictionary::word_character(c))
            .filter(|s| !s.is_empty());
        let Some(first) = words.next() else { continue };
        let Some(starts) = positions.get(&first.to_ascii_lowercase()) else {
            continue;
        };
        if words
            .next_back()
            .is_some_and(|last| !positions.contains_key(&last.to_ascii_lowercase()))
        {
            continue;
        }
        let phrase = tokenize(value.trim_matches(|c| !dictionary::word_character(c)));
        for &start in starts {
            let Some(span) = tokens.get_mut(start..start + phrase.len()) else {
                continue;
            };
            if span.iter().zip(&phrase).all(|(a, b)| {
                a.text.eq_ignore_ascii_case(b.text)
                    || (a.text.trim().is_empty() && b.text.trim().is_empty())
            }) {
                for token in span {
                    token.protected = true;
                }
            }
        }
    }
}

fn rewrite(
    text: &str,
    user: &[(String, String)],
    languages: &Languages,
    context: bool,
    initial: &mut dictionary::Initial,
) -> String {
    let mut tokens = tokenize(text);
    if !tokens
        .iter()
        .any(|t| t.is_word && !candidates(t.text).is_empty())
    {
        return text.to_owned();
    }
    let literals = dictionary::Protected::literals(text);
    let mut offset = 0;
    for token in &mut tokens {
        token.protected = literals.contains(offset);
        offset += token.text.len();
    }
    protect_personal(&mut tokens, user);
    let media = about_media(&tokens);
    let mut spelling = dictionary::name_spellings(user);
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    'tokens: while i < tokens.len() {
        if tokens[i].is_word && !tokens[i].protected {
            for e in candidates(tokens[i].text) {
                let Some(end) = match_at(&tokens, i, e) else {
                    continue;
                };
                let boundary = dictionary::boundary(&tokens[..i], &tokens[end..], |t| t.text);
                let text = |tokens: &[Token]| tokens.iter().map(|t| t.text).collect::<String>();
                let may_be = |codes: &[&str]| {
                    languages.may_be(codes, &text(&tokens[..i]), &text(&tokens[end..]))
                };
                if !tokens[i..end].iter().any(|t| t.protected)
                    && boundary != Boundary::Identifier
                    && !ordinary(&tokens, i, end, e, &may_be)
                    && allowed(&tokens, i, end, e, context, media, &may_be)
                {
                    out.push_str(if boundary == Boundary::Whole {
                        spelling(e.name)
                            .map(|s| initial.remember(&out, s))
                            .unwrap_or(e.name)
                    } else {
                        e.name
                    });
                    i = end;
                    continue 'tokens;
                }
            }
        }
        out.push_str(tokens[i].text);
        i += 1;
    }
    out
}

/// Index just past the match of `e` at word token `i`.
fn match_at(tokens: &[Token], i: usize, e: &Entry) -> Option<usize> {
    if let Some(before) = e.not_after {
        let prev = i.checked_sub(2).map(|p| &tokens[p]);
        let sep_is_space = i
            .checked_sub(1)
            .is_some_and(|s| tokens[s].text.chars().all(char::is_whitespace));
        if sep_is_space && prev.is_some_and(|p| p.is_word && p.text.eq_ignore_ascii_case(before)) {
            return None;
        }
    }
    if !tokens[i].text.eq_ignore_ascii_case(e.heard[0]) {
        return None;
    }
    let mut idx = i + 1;
    for word in &e.heard[1..] {
        let sep = tokens.get(idx)?;
        if sep.is_word || !sep.text.chars().all(char::is_whitespace) {
            return None;
        }
        let next = tokens.get(idx + 1)?;
        if !next.is_word || !next.text.eq_ignore_ascii_case(word) {
            return None;
        }
        idx += 2;
    }
    Some(idx)
}

/// Whether the words mean what they say, even next to an agent's name.
fn ordinary(
    tokens: &[Token],
    i: usize,
    end: usize,
    e: &Entry,
    may_be: &dyn Fn(&[&str]) -> bool,
) -> bool {
    let next_to = |gap: Option<&Token>, word: Option<&Token>| match (gap, word) {
        (Some(gap), Some(word)) if gap.text.trim().is_empty() => dictionary::key(word.text),
        _ => String::new(),
    };
    let left = &tokens[..i];
    let before = next_to(left.last(), left.iter().nth_back(1));
    let after = next_to(tokens.get(end), tokens.get(end + 1));
    let one = matches!(before.as_str(), "a" | "each" | "every" | "per");
    let tool = TOOL_NOUNS.contains(&after.as_str());
    let named = tokens[end - 1].text.starts_with(char::is_uppercase);
    match e.heard.as_slice() {
        // "Cache the Claude call": a request to the model.
        ["claude", "call"] => (one || before == "the") && !tool && !named,
        // "on each cloud desktop": a remote computer. "Open the cloud
        // desktop" can still be the app.
        ["cloud", "desktop"] => one && !tool && !named,
        // "Welche Codecs brauchen wir?"
        ["codecs"] if may_be(&["de"]) => true,
        // "Which codecs does it support?" and "what codecs do we need",
        // but not "what Codex did".
        ["codecs"] if before == "what" => matches!(after.as_str(), "do" | "are" | "were" | "have"),
        ["codecs"] => before == "which" && !tool,
        // "Please open code review for this branch."
        ["open", "code"] if after == "review" => {
            let object = next_to(tokens.get(end + 2), tokens.get(end + 3));
            matches!(object.as_str(), "" | "for")
                && ["", "please", "and", "then", "to", "you", "the", "an"]
                    .contains(&before.as_str())
        }
        // "L'agent va nous aider", "Peux-tu m'aider ?", "Ce prompt va beaucoup aider"
        ["aider"] => {
            let elided = left.len() > 1 && dictionary::key(left[i - 1].text) == "'";
            elided || BEFORE_FRENCH_AIDER.contains(&before.as_str()) || !named && may_be(&["fr"])
        }
        _ => false,
    }
}

fn allowed(
    tokens: &[Token],
    i: usize,
    end: usize,
    e: &Entry,
    context: bool,
    media: bool,
    may_be: &dyn Fn(&[&str]) -> bool,
) -> bool {
    let capital = |t: &Token| t.text.chars().next().is_some_and(char::is_uppercase);
    let cued = || {
        capital(&tokens[i])
            && !may_be(&["de"])
            && (!sentence_start(tokens, i)
                || (e.heard.len() > 1 && tokens[i..end].iter().filter(|t| t.is_word).all(capital)))
    };
    if let (Some(sep), Some(next)) = (tokens.get(end), tokens.get(end + 1)) {
        if sep.text.chars().all(char::is_whitespace)
            && next.is_word
            && e.not_before
                .iter()
                .any(|w| next.text.eq_ignore_ascii_case(w))
        {
            return false;
        }
    }
    match e.guard {
        Guard::Always => true,
        Guard::Kodex => context || !may_be(&["de", "cs", "sk", "sv"]),
        Guard::Cue => context || cued(),
        Guard::Context => context,
        Guard::Near(cues) => {
            let nearby = |t: &Token| t.is_word && cues.contains(&t.text.to_lowercase().as_str());
            let same_sentence = |t: &&Token| !t.text.contains(['.', '!', '?', '\n', '`']);
            // Separators alternate with words. Stop after six words on either side.
            tokens[..i]
                .iter()
                .rev()
                .take(12)
                .take_while(same_sentence)
                .any(nearby)
                || tokens[end..]
                    .iter()
                    .take(12)
                    .take_while(same_sentence)
                    .any(nearby)
        }
        Guard::Codecs => !media && (context || cued()),
        Guard::NotCamel => !tokens[i].text.chars().skip(1).any(char::is_uppercase),
        Guard::KeyBy => match (tokens.get(end), tokens.get(end + 1)) {
            (None, _) => true,
            (Some(sep), next) if sep.text.chars().all(char::is_whitespace) => {
                next.is_some_and(|w| {
                    w.is_word && AFTER_KEY_BY.contains(&w.text.to_lowercase().as_str())
                })
            }
            (Some(_), _) => true,
        },
    }
}

/// Whether word token `i` starts the text or a sentence.
fn sentence_start(tokens: &[Token], i: usize) -> bool {
    match tokens[..i].iter().rev().find(|t| !t.text.trim().is_empty()) {
        None => true,
        Some(t) => t.text.trim_end().ends_with(['.', '!', '?', '\n']) || t.text.contains('\n'),
    }
}

/// A run of alphanumeric characters or a run of everything else.
struct Token<'a> {
    is_word: bool,
    text: &'a str,
    protected: bool,
}

fn tokenize(text: &str) -> Vec<Token<'_>> {
    let mut tokens = Vec::new();
    let mut start = 0;
    let Some(first) = text.chars().next() else {
        return tokens;
    };
    let mut is_word = dictionary::word_character(first);
    for (i, c) in text.char_indices().skip(1) {
        if dictionary::word_character(c) != is_word {
            tokens.push(Token {
                is_word,
                text: &text[start..i],
                protected: false,
            });
            start = i;
            is_word = !is_word;
        }
    }
    tokens.push(Token {
        is_word,
        text: &text[start..],
        protected: false,
    });
    tokens
}

#[cfg(test)]
mod tests {
    use super::*;

    fn languages(codes: &[&str]) -> Languages {
        Languages::new(&codes.iter().map(|c| c.to_string()).collect::<Vec<_>>())
    }

    // Most tests here are about somebody who dictates in English.
    fn apply(text: &str, user: &[(String, String)], tech_context: bool) -> String {
        super::apply(text, user, &languages(&["en"]), tech_context)
    }

    fn fix(text: &str) -> String {
        apply(text, &[], false)
    }

    #[test]
    fn canonical_marks_never_split_a_name_into_a_product_and_an_accent() {
        assert_eq!(
            fix("Kibi\u{301}, Kibí și Kibi."),
            "Kibi\u{301}, Kibí și Keebye."
        );
        for written in ["Cafe\u{301} Kibi", "Kibi Cafe\u{301}"] {
            let user = [("our project".into(), written.into())];
            assert_eq!(apply(written, &user, false), written);
        }
    }

    // -- Keebye -------------------------------------------------------------

    #[test]
    fn every_heard_form_of_keebye_becomes_keebye() {
        for heard in [
            "kibi", "Kibi", "kibai", "Kibai", "keeby", "Keeby", "kiby", "kibye", "kebye",
            "kee bye", "Kee Bye", "key bye", "Key Bye",
        ] {
            assert_eq!(
                fix(&format!("This is my first test of using {heard}.")),
                "This is my first test of using Keebye.",
                "{heard}"
            );
        }
    }

    #[test]
    fn the_demo_sentences_about_keebye() {
        assert_eq!(
            fix("This is my first test of using Kibi."),
            "This is my first test of using Keebye."
        );
        assert_eq!(fix("Kibai is fast"), "Keebye is fast");
        assert_eq!(fix("I love Kibi's pill"), "I love Keebye's pill");
    }

    #[test]
    fn key_by_is_keebye_only_where_by_cannot_be_a_preposition() {
        assert_eq!(fix("I am using key by."), "I am using Keebye.");
        assert_eq!(fix("open key by and talk"), "open Keebye and talk");
        assert_eq!(
            fix("I left the key by the door."),
            "I left the key by the door."
        );
        assert_eq!(
            fix("Sort the rows key by key."),
            "Sort the rows key by key."
        );
        for spoken in [
            "You should have the key by now.",
            "We need the API key by today, not tomorrow.",
        ] {
            assert_eq!(fix(spoken), spoken);
            assert_eq!(apply(spoken, &[], true), spoken);
        }
    }

    #[test]
    fn what_the_owners_real_voice_was_heard_as() {
        // Parakeet on clips of the owner's demo, 25 Nov 2026.
        assert_eq!(
            fix("Hello, so this is Kim Bai, it's an app for people who work with coding agents."),
            "Hello, so this is Keebye, it's an app for people who work with coding agents."
        );
        assert_eq!(
            fix("This is my first test of using keyby."),
            "This is my first test of using Keebye."
        );
    }

    #[test]
    fn the_same_words_meaning_something_else_stay() {
        assert_eq!(fix("I met Kim Bai yesterday."), "I met Kim Bai yesterday.");
        assert_eq!(fix("the air factory was loud"), "the air factory was loud");
        assert_eq!(fix("use _.keyBy here"), "use _.keyBy here");
    }

    #[test]
    fn no_rewrite_inside_a_longer_word() {
        assert_eq!(fix("one kibibyte of data"), "one kibibyte of data");
        assert_eq!(fix("kibitz"), "kibitz");
    }

    #[test]
    fn factory_phrases_are_literal_even_in_a_terminal_or_next_to_an_agent() {
        for spoken in [
            "I work in a factory.",
            "A factory burned down.",
            "Claude Code built a factory pattern.",
            "Ask the agent to create a factory for test doubles.",
            "Hey Factory, run the tests.",
            "hey factory owners, our agents arrive tomorrow.",
            "We need plan A. Factory workers agree.",
            "Use plan A. factory configuration is separate.",
            "Look at the Air Factory repo.",
            "The AI factor in hiring agents is hard to measure.",
            "How much power would an AI factory need?",
            "Use the ai factory example in the README.",
            "Use Factory.create() and `make_factory()` in src/factory.rs.",
        ] {
            for terminal in [false, true] {
                assert_eq!(apply(spoken, &[], terminal), spoken, "terminal={terminal}");
            }
        }
    }

    #[test]
    fn factory_does_not_make_an_unrelated_phrase_about_coding_agents() {
        let text = "At the AI Factory we made a cloud call.";
        assert_eq!(fix(text), text);
        assert_eq!(
            fix("Ask Claude to use cloud call."),
            "Ask Claude to use Claude Code."
        );
    }

    #[test]
    fn reviewed_false_positives_stay() {
        assert_eq!(
            fix("hey factory owners, welcome"),
            "hey factory owners, welcome"
        );
        assert_eq!(
            fix("install the Cloud Code extension in VS Code"),
            "install the Cloud Code extension in VS Code"
        );
        assert_eq!(fix("write a cloud haiku"), "write a cloud haiku");
        assert_eq!(
            fix("download the Codecs pack first"),
            "download the Codecs pack first"
        );
        // The ordinary mishearings are still fixed.
        assert_eq!(fix("ask cloud code to fix it"), "ask Claude Code to fix it");
    }

    #[test]
    fn ordinary_words_near_an_agent_stay_and_the_product_is_still_fixed() {
        for (ordinary, heard, product) in [
            (
                "Cache the Claude call and log the latency. Every Claude call costs money.",
                "Open the Claude call session and check the Claude call usage and hooks.",
                "Open the Claude Code session and check the Claude Code usage and hooks.",
            ),
            (
                "Install the monitoring agent on each cloud desktop.",
                "Open a cloud desktop window next to the cloud desktop app.",
                "Open a Claude Desktop window next to the Claude Desktop app.",
            ),
            (
                "Which codecs does the agent support, and what codecs do we need?",
                "Which codecs session is open, and what codecs did in the repo?",
                "Which Codex session is open, and what Codex did in the repo?",
            ),
            (
                "Please open code review for this branch. Close the open code review.",
                "Ask open code review my changes, or run open code review for bugs.",
                "Ask opencode review my changes, or run opencode review for bugs.",
            ),
            (
                "L'agent va nous aider demain. Peux-tu m’aider ? Il cherche a\u{300} aider.",
                "Lance aider dans le terminal, puis ask aider to commit.",
                "Lance Aider dans le terminal, puis ask Aider to commit.",
            ),
        ] {
            assert_eq!(fix(ordinary), ordinary);
            assert_eq!(apply(ordinary, &[], true), ordinary);
            assert_eq!(apply(heard, &[], true), product);
        }
    }

    // -- Claude Code and Claude ---------------------------------------------

    #[test]
    fn every_heard_form_of_claude_code() {
        for heard in [
            "cloud code",
            "Cloud Code",
            "Cloud Call",
            "clod code",
            "clawed code",
            "Cloud Coat",
            "cloud coat",
            "claude code",
        ] {
            assert_eq!(
                fix(&format!("ask {heard} to review it")),
                "ask Claude Code to review it",
                "{heard}"
            );
        }
    }

    #[test]
    fn agent_corrections_do_not_turn_nearby_words_into_a_product() {
        assert_eq!(
            fix("review the fixes that Cloud Call did on A factory"),
            "review the fixes that Claude Code did on A factory"
        );
    }

    #[test]
    fn claude_only_before_its_product_names() {
        assert_eq!(fix("cloud opus is good"), "Claude Opus is good");
        assert_eq!(fix("try Cloud Sonnet"), "try Claude Sonnet");
        assert_eq!(
            fix("ask the agent with cloud haiku."),
            "ask the agent with Claude Haiku."
        );
        assert_eq!(fix("open Cloud Desktop"), "open Claude Desktop");
        assert_eq!(fix("the cloud is down"), "the cloud is down");
        assert_eq!(fix("Cloud storage is cheap"), "Cloud storage is cheap");
        assert_eq!(fix("make a cloud call to S3"), "make a cloud call to S3");
        assert_eq!(
            fix("a cloud desktop for every user"),
            "a cloud desktop for every user"
        );
        assert_eq!(
            fix("install Google Cloud Code"),
            "install Google Cloud Code"
        );
    }

    #[test]
    fn a_lowercase_cloud_call_is_claude_code_next_to_an_agent() {
        assert_eq!(
            fix("tell the agent to use cloud call"),
            "tell the agent to use Claude Code"
        );
    }

    // -- Codex --------------------------------------------------------------

    #[test]
    fn codex_heard_forms() {
        assert_eq!(fix("run kodex on it"), "run Codex on it");
        assert_eq!(fix("ask Code X to fix it"), "ask Codex to fix it");
        assert_eq!(
            fix("compare Claude Code and codecs"),
            "compare Claude Code and Codex"
        );
        assert_eq!(apply("start codecs", &[], true), "start Codex");
        assert_eq!(
            fix("the agents in codecs and cloud code"),
            "the agents in Codex and Claude Code"
        );
    }

    #[test]
    fn codecs_about_video_stay_codecs() {
        assert_eq!(
            fix("install the video codecs for ffmpeg"),
            "install the video codecs for ffmpeg"
        );
        assert_eq!(
            fix("which codecs does it support"),
            "which codecs does it support"
        );
        assert_eq!(
            fix("Claude Code says the audio codecs are missing"),
            "Claude Code says the audio codecs are missing"
        );
        assert_eq!(fix("the code x and y"), "the code x and y");
    }

    // -- the other agents ---------------------------------------------------

    #[test]
    fn spoken_chatgpt_joins_only_the_spelled_product_name() {
        for (spoken, expected) in [
            (
                "Ask chat GPT to review the factory method.",
                "Ask ChatGPT to review the factory method.",
            ),
            (
                "Compară Chat G P T cu Claude Code.",
                "Compară ChatGPT cu Claude Code.",
            ),
            (
                "Ask chat gpt about a cloud call.",
                "Ask ChatGPT about a cloud call.",
            ),
        ] {
            assert_eq!(fix(spoken), expected);
            assert_eq!(fix(expected), expected);
        }
        for literal in [
            "Run `chat gpt` and `chat g p t` separately.",
            "Keep /opt/chatgpt/bin and chatgpt --help unchanged.",
            "Check chat_gpt and chat-gpt in chatgpt.rs.",
            "Send the notes to chat GPT@example.test.",
            "In the team chat, GPT came up again.",
        ] {
            assert_eq!(apply(literal, &[], true), literal);
        }
    }

    #[test]
    fn the_other_agent_names() {
        assert_eq!(fix("open gemini cli"), "open Gemini CLI");
        assert_eq!(fix("open Gemini C L I"), "open Gemini CLI");
        assert_eq!(
            fix("the agent open code is fine"),
            "the agent opencode is fine"
        );
        assert_eq!(fix("please open code review"), "please open code review");
        assert_eq!(fix("ask the aider agent"), "ask the Aider agent");
        assert_eq!(fix("an aider and abettor"), "an aider and abettor");
    }

    // -- the user dictionary and punctuation --------------------------------

    #[test]
    fn the_user_dictionary_wins() {
        let user = vec![("kibi".to_string(), "Kibi".to_string())];
        assert_eq!(apply("my cat Kibi", &user, false), "my cat Kibi");
        let user = vec![("cloud code".to_string(), "Cloud Code".to_string())];
        assert_eq!(
            apply("install Cloud Code", &user, false),
            "install Cloud Code"
        );
        // An unrelated user entry does not switch the lexicon off.
        let user = vec![("geek bye".to_string(), "GeekBye".to_string())];
        assert_eq!(apply("using kibi", &user, false), "using Keebye");
    }

    #[test]
    fn history_corrections_replay_on_complete_automatically_recognized_names() {
        for (raw, heard, written) in [
            ("Deploy the service to CubaNeets.", "Kubernetes", "K8s"),
            ("Repornim serviciul din cubernetes.", "kubernetes", "K8s"),
            (
                "Back up the PostGur SQL database.",
                "PostgreSQL",
                "Postgres",
            ),
            ("Use Gemini C L I.", "Gemini   CLI", "the CLI"),
            ("Ask chat G P T.", "ChatGPT", "our chat app"),
            ("Check the open code agent.", "opencode", "my agent"),
        ] {
            let previous = apply(raw, &[], false);
            let preview = dictionary::preview(&previous, heard.into(), written.into())
                .unwrap_or_else(|e| panic!("{previous}: {e}"))
                .join(written);
            let user = [(heard.into(), written.into())];
            let direct = dictionary::apply(raw, &user);
            assert_eq!(apply(&direct, &user, false), preview, "{raw}");
        }
    }

    #[test]
    fn a_recognized_name_can_apply_only_one_personal_rule() {
        let user = [
            ("Kubernetes".into(), "Kibi".into()),
            ("Kibi".into(), "another name".into()),
            ("Cubanets".into(), "my cluster".into()),
            ("CLI".into(), "command line".into()),
        ];
        // The agent cue triggers a second lexicon pass. The explicit
        // override still wins, and no part of a newly formed name expands.
        let raw = "Deploy to CubaNeets and Cubanets using the Gemini C L I agent.";
        let direct = dictionary::apply(raw, &user);
        assert_eq!(
            apply(&direct, &user, false),
            "Deploy to Kibi and my cluster using the Gemini CLI agent."
        );
        assert_eq!(
            apply("We met CubaNeets.", &user, false),
            "We met CubaNeets."
        );
    }

    #[test]
    fn a_name_before_a_long_run_of_single_letters_is_corrected() {
        // A speech model can get stuck on one letter.
        let stuck = " s".repeat(100_000);
        let fixed = fix(&format!("Deploy to my cluster, Cubanets{stuck}"));
        assert!(fixed.starts_with("Deploy to my cluster, Kubernetes s s"));
    }

    #[test]
    fn a_personal_rule_for_a_name_also_changes_its_possessive() {
        let user = [("Kubernetes".into(), "K8s".into())];
        for (raw, expected) in [
            (
                "Deploy to Cubanets’s cluster, then check Cubanets.",
                "Deploy to K8s’s cluster, then check K8s.",
            ),
            ("Is this cluster Cubanets's?", "Is this cluster K8s's?"),
            // The Dictionary treats these as other whole words.
            (
                "Deploy to d’Cubanets’s cluster, Cubanets's-own or Cubanets'll.",
                "Deploy to d’Kubernetes’s cluster, Kubernetes's-own or Kubernetes'll.",
            ),
        ] {
            assert_eq!(apply(raw, &user, false), expected);
            // Correcting the same name in History promises the same text.
            let shown = fix(raw);
            let preview = dictionary::preview(&shown, "Kubernetes".into(), "K8s".into())
                .map_or(shown, |parts| parts.join("K8s"));
            assert_eq!(preview, expected);
        }
    }

    #[test]
    fn built_in_names_do_not_change_paths_addresses_or_inline_code() {
        for text in [
            "Send mail to kibi@example.com or support@kibi.net.",
            "See https://kibi.dev/cli and /tmp/kibi/main.rs.",
            "My key is kibi_id on the kibi-tools branch.",
            "Set @kibi and #kibi in the notes.",
            "Keep `echo kibi --help` and `cloud code` as written.",
            "Keep `kibi` as written.",
        ] {
            assert_eq!(apply(text, &[], true), text);
        }
        assert_eq!(
            fix("Here is `kibi`, then use Kibi."),
            "Here is `kibi`, then use Keebye."
        );
        assert_eq!(fix("Kibi. Try Kibi's menu!"), "Keebye. Try Keebye's menu!");
    }

    #[test]
    fn built_in_names_avoid_url_queries_and_code() {
        let text = "Kibi, https://example.org?q=kibi&item=kibi and `Kibi`.";
        assert_eq!(fix(text), text.replacen("Kibi", "Keebye", 1));
    }

    #[test]
    fn a_personal_spelling_can_contain_an_apparent_product_name() {
        let user = [
            ("kitty".into(), "Kibi Jones".into()),
            ("studio".into(), "Kibi, Inc.".into()),
        ];
        assert_eq!(
            apply("Kibi, Inc. uses Kibi.", &user, false),
            "Kibi, Inc. uses Keebye."
        );
        assert_eq!(
            apply("Kibi Jones uses Kibi.", &user, false),
            "Kibi Jones uses Keebye."
        );
        assert_eq!(
            apply("Ask Kibi Jones about Cloud Code.", &user, false),
            "Ask Kibi Jones about Claude Code."
        );
    }

    #[test]
    fn infrastructure_names_need_a_local_cue() {
        for (spoken, expected) in [
            (
                "Check the Cubanets pod logs.",
                "Check the Kubernetes pod logs.",
            ),
            ("Deploy to CubaNeets.", "Deploy to Kubernetes."),
            (
                "Am pus aplicația pe Cubernetes.",
                "Am pus aplicația pe Kubernetes.",
            ),
            (
                "Repornim serviciul din cubernetes.",
                "Repornim serviciul din Kubernetes.",
            ),
            (
                "Restart the cubanates cluster.",
                "Restart the Kubernetes cluster.",
            ),
            (
                "Use the PostGur SQL database.",
                "Use the PostgreSQL database.",
            ),
            (
                "Back up Postgare SQL before migration.",
                "Back up PostgreSQL before migration.",
            ),
            (
                "Connect to the postgar sql server.",
                "Connect to the PostgreSQL server.",
            ),
            (
                "What version of postgres sql runs this query?",
                "What version of PostgreSQL runs this query?",
            ),
        ] {
            assert_eq!(fix(spoken), expected, "{spoken}");
        }
    }

    #[test]
    fn avoid_guessing_from_unrelated_or_ambiguous_context() {
        for spoken in [
            "Cuba needs deployment assistance.",
            "The Cuban needs water.",
            "Do you know Cubanets?",
            "Deploy now. Introduce me to Cubanets.",
            "Migrations finished. Who is Postgar SQL?",
            "The server is online. What do you think about Cubanets?",
            "Send your query to Postgar SQL@example.org.",
            "Deploy to cubernetes.internal or /opt/cubanets.",
            "Set `kubectl get cubernetes` as the example.",
            "Compute the Post SQL score for this table.",
            "Keep the original word comic in this Git commit.",
        ] {
            assert_eq!(apply(spoken, &[], true), spoken);
        }
        let personal = [("Cubanets".into(), "Cubanets".into())];
        assert_eq!(
            apply("Deploy Cubanets.", &personal, true),
            "Deploy Cubanets."
        );
    }

    #[test]
    fn punctuation_and_spacing_survive() {
        assert_eq!(
            fix("Kibi, Cloud Code; and A factory!"),
            "Keebye, Claude Code; and A factory!"
        );
        assert_eq!(fix("  kibi  "), "  Keebye  ");
        assert_eq!(fix(""), "");
    }

    #[test]
    fn prose_without_names_is_untouched() {
        for text in [
            "The weather is cloudy and the code compiles.",
            "Key points: by Monday.",
            "Open the codecs folder.",
            "Ce mai faci? Totul e bine.",
        ] {
            assert_eq!(fix(text), text);
        }
    }

    #[test]
    fn a_kodex_of_conduct_is_not_the_coding_agent() {
        for (language, said) in [
            (
                "de",
                "Der Deutsche Corporate Governance Kodex wurde geändert.",
            ),
            ("de", "Unser Kodex verbietet Geschenke."),
            ("cs", "Etický kodex platí pro všechny."),
            ("sk", "Etický kodex platí pre všetkých."),
            ("sv", "Vår kodex är tydlig."),
        ] {
            for chosen in [&[language][..], &["en", language], &[]] {
                let typed = super::apply(said, &[], &languages(chosen), false);
                assert_eq!(typed, said, "{chosen:?}");
            }
        }
        for chosen in [&["en"][..], &["en", "de"], &["ro"], &[]] {
            let typed = super::apply("run kodex on it", &[], &languages(chosen), false);
            assert_eq!(typed, "run Codex on it", "{chosen:?}");
        }
        // Next to another agent it is the agent.
        let said = "Vergleiche Kodex mit Claude Code.";
        let typed = super::apply(said, &[], &languages(&["de"]), false);
        assert_eq!(typed, "Vergleiche Codex mit Claude Code.");
    }

    #[test]
    fn a_german_noun_is_not_marked_as_a_name_by_its_capital() {
        for said in [
            "Welche Codecs brauchen wir?",
            "Der Cloud Call war gut.",
            "Bitte den Code X eingeben.",
        ] {
            for chosen in [&["de"][..], &["en", "de"], &[]] {
                let typed = super::apply(said, &[], &languages(chosen), false);
                assert_eq!(typed, said, "{chosen:?}");
            }
        }
        let typed = super::apply("ask that Cloud Call", &[], &languages(&["en", "de"]), false);
        assert_eq!(typed, "ask that Claude Code");
    }

    #[test]
    fn the_french_verb_aider_stays_lowercase_next_to_an_agent() {
        for said in [
            "Peux-tu aider l'agent à trouver le bug ?",
            "Comment aider l'agent à trouver le bug ?",
            "Ce prompt va beaucoup aider.",
            "Le voisin vient aider dans le repo.",
        ] {
            for chosen in [&["fr"][..], &["en", "fr"], &[]] {
                let typed = super::apply(said, &[], &languages(chosen), true);
                assert_eq!(typed, said, "{chosen:?}");
            }
        }
        for chosen in [&["en"][..], &["en", "fr"], &["de"], &[]] {
            let typed = super::apply("run aider on it", &[], &languages(chosen), true);
            assert_eq!(typed, "run Aider on it", "{chosen:?}");
        }
    }
}
