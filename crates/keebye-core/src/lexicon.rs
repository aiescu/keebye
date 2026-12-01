//! The product lexicon: names Keebye's users say all day and the speech
//! model has never seen.
//!
//! Parakeet writes "Kibi" for Keebye, "Cloud Call" for Claude Code and
//! "A factory" for AI Factory. This list ships with the app, is always on,
//! and runs after the user dictionary (whose entries win: a heard form the
//! user mapped themselves is never touched here).
//!
//! Matching works like the dictionary: whole words, case-insensitive, never
//! inside a longer word, the punctuation around a match left as it was, and
//! the name written in its own casing. What differs is that many heard forms
//! are also ordinary words ("cloud call", "a factory", "codecs"), so each
//! entry carries a [`Guard`] saying what evidence it needs:
//!
//! - the model's own capitalisation: a word capitalised in the middle of a
//!   sentence, or a run of capitalised words, is how it marks a name it did
//!   not know ("did on A factory", "that Cloud Call did");
//! - the context: another agent or product name in the same dictation, or
//!   the dictation going into a terminal.
//!
//! When the evidence is missing the transcript is left alone: a wrong name
//! in the middle of prose is worse than a misheard one.

/// What an entry needs before it may rewrite.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Guard {
    /// The heard form is never an ordinary phrase.
    Always,
    /// Capitalised by the model as a name, or said next to another product.
    Cue,
    /// Capitalised by the model as a name; context alone is not enough.
    Capital,
    /// Said next to another product (or in a terminal).
    Context,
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
    /// "A. factory": a full stop may follow the first word, and the next
    /// word must then be lowercase (otherwise a sentence ended there).
    dotted: bool,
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
        dotted: false,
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
        // AI Factory
        entry(&["ai", "factory"], "AI Factory", Always),
        // "Hey factory owners" is a greeting: it needs a cue.
        entry(&["hey", "factory"], "AI Factory", Cue),
        entry(&["a", "factory"], "AI Factory", Capital),
        Entry {
            dotted: true,
            ..entry(&["a", "factory"], "AI Factory", Capital)
        },
        entry(&["ai", "factor"], "AI Factory", Context),
        entry(&["air", "factory"], "AI Factory", Cue),
        // Codex
        entry(&["kodex"], "Codex", Always),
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
const CONTEXT_NAMES: &[&str] = &["AI Factory", "Codex", "Gemini CLI", "opencode", "Aider"];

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
/// a word that cannot be the object of "by".
const AFTER_KEY_BY: &[&str] = &[
    "and", "or", "but", "so", "is", "was", "works", "app", "now", "today", "to", "please",
];

/// Correct the product and agent names in `text`. `user_dictionary` is the
/// user's own entries (already applied); `tech_context` is true when the
/// dictation goes into a terminal.
pub fn apply(text: &str, user_dictionary: &[(String, String)], tech_context: bool) -> String {
    let owned: Vec<String> = user_dictionary
        .iter()
        .flat_map(|(k, v)| [phrase(k), phrase(v)])
        .collect();
    let mut list: Vec<Entry> = entries()
        .into_iter()
        .filter(|e| !owned.contains(&e.heard.join(" ")))
        .collect();
    list.sort_by_key(|e| std::cmp::Reverse(e.heard.len()));

    // Names fixed on their own evidence first; their presence is then
    // context for the rest.
    let first = rewrite(text, &list, tech_context);
    let context = tech_context || has_context(&first);
    match context {
        true => rewrite(&first, &list, true),
        false => first,
    }
}

fn phrase(s: &str) -> String {
    s.split_whitespace()
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join(" ")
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

fn rewrite(text: &str, list: &[Entry], context: bool) -> String {
    let tokens = tokenize(text);
    let media = about_media(&tokens);
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    'tokens: while i < tokens.len() {
        if tokens[i].is_word {
            for e in list {
                let Some(end) = match_at(&tokens, i, e) else {
                    continue;
                };
                if allowed(&tokens, i, end, e, context, media) {
                    out.push_str(e.name);
                    i = end;
                    continue 'tokens;
                }
            }
        }
        out.push_str(&tokens[i].text);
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
    for (n, word) in e.heard[1..].iter().enumerate() {
        let sep = tokens.get(idx)?;
        let sep_ok = match (e.dotted && n == 0, sep.text.strip_prefix('.')) {
            (true, Some(rest)) => !rest.is_empty() && rest.chars().all(char::is_whitespace),
            (true, None) => false,
            (false, _) => sep.text.chars().all(char::is_whitespace),
        };
        if sep.is_word || !sep_ok {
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

fn allowed(tokens: &[Token], i: usize, end: usize, e: &Entry, context: bool, media: bool) -> bool {
    let capital = |t: &Token| t.text.chars().next().is_some_and(char::is_uppercase);
    let words: Vec<&Token> = tokens[i..end].iter().filter(|t| t.is_word).collect();
    let mid_sentence = !sentence_start(tokens, i);
    let cued = (capital(words[0]) && mid_sentence)
        || (words.len() > 1 && words.iter().all(|t| capital(t)));
    if e.dotted && words.get(1).is_some_and(|t| capital(t)) {
        return false;
    }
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
        Guard::Cue => cued || context,
        Guard::Capital => capital(words[0]) && mid_sentence,
        Guard::Context => context,
        Guard::Codecs => (cued || context) && !media,
        Guard::NotCamel => !words[0].text.chars().skip(1).any(char::is_uppercase),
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
struct Token {
    is_word: bool,
    text: String,
}

fn tokenize(text: &str) -> Vec<Token> {
    let mut tokens: Vec<Token> = Vec::new();
    for ch in text.chars() {
        let is_word = ch.is_alphanumeric();
        match tokens.last_mut() {
            Some(t) if t.is_word == is_word => t.text.push(ch),
            _ => tokens.push(Token {
                is_word,
                text: ch.to_string(),
            }),
        }
    }
    tokens
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fix(text: &str) -> String {
        apply(text, &[], false)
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
    }

    #[test]
    fn what_the_owners_real_voice_was_heard_as() {
        // Parakeet on clips of the owner's demo, 25 Nov 2026.
        assert_eq!(
            fix("Hello, so this is Kim Bai, it's an app for people who work with coding agents."),
            "Hello, so this is Keebye, it's an app for people who work with coding agents."
        );
        assert_eq!(
            fix("we can plug in in the Air Factory."),
            "we can plug in in the AI Factory."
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

    // -- AI Factory ---------------------------------------------------------

    #[test]
    fn ai_factory_in_every_casing() {
        assert_eq!(fix("open ai factory now"), "open AI Factory now");
        assert_eq!(fix("open AI factory now"), "open AI Factory now");
        assert_eq!(
            fix("hey factory, commit it to the repo"),
            "AI Factory, commit it to the repo"
        );
        assert_eq!(
            fix("Hey Factory, run the tests"),
            "AI Factory, run the tests"
        );
    }

    #[test]
    fn a_capital_a_mid_sentence_is_ai_factory() {
        assert_eq!(fix("the fixes on A factory"), "the fixes on AI Factory");
        assert_eq!(fix("the fixes on A. factory."), "the fixes on AI Factory.");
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
    fn an_ordinary_factory_stays() {
        assert_eq!(fix("I work in a factory."), "I work in a factory.");
        assert_eq!(fix("A factory burned down."), "A factory burned down.");
        assert_eq!(
            fix("We need plan A. Factory workers agree."),
            "We need plan A. Factory workers agree."
        );
        // Claude Code in the sentence is no reason to rename a factory.
        assert_eq!(
            fix("Claude Code built a factory pattern"),
            "Claude Code built a factory pattern"
        );
    }

    #[test]
    fn ai_factor_needs_an_agent_nearby() {
        assert_eq!(fix("the AI factor in hiring"), "the AI factor in hiring");
        assert_eq!(
            fix("ask the agents in AI factor to review it"),
            "ask the agents in AI Factory to review it"
        );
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
    fn the_demo_sentence_about_claude_code_and_ai_factory() {
        assert_eq!(
            fix("review the fixes that Cloud Call did on A factory"),
            "review the fixes that Claude Code did on AI Factory"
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
    fn punctuation_and_spacing_survive() {
        assert_eq!(
            fix("Kibi, Cloud Code; and A factory!"),
            "Keebye, Claude Code; and AI Factory!"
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
}
