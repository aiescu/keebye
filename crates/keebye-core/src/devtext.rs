//! Dictation that is correct in a terminal.
//!
//! A speech model writes prose. In a terminal that is wrong twice over: a file
//! comes out as the model guessed it ("appstate.rs") instead of as it is named
//! on disk (`src-tauri/src/app_state.rs`), and a command comes out as a
//! sentence ("Git push dash dash force.") instead of `git push --force`.
//!
//! This module fixes both, from two facts the shell hands over at key-down:
//! what is running in the focused terminal ([`Target`]) and which files exist
//! under its working directory.
//!
//! - At a **shell prompt** the transcript is a command: spoken symbols become
//!   characters ([`spoken_shell`]), file names become real relative paths, and
//!   no capital letter or full stop is added.
//! - Inside a **coding agent** the transcript stays prose. File names become
//!   `@path` mentions, and an explicitly spelled long option can become a flag.
//! - Anything else running in the terminal (an editor, a REPL, ssh) is left
//!   alone: Keebye cannot know what that program expects.
//!
//! A file name is only rewritten when the speaker said its extension and it
//! matches a real file. Nothing here ever presses Return.

use std::collections::HashMap;

/// What is in the foreground of the focused terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// A shell waiting at its prompt.
    Shell,
    /// A coding agent's prompt; files are mentioned as `@path`.
    Agent,
    /// Some other program. The transcript is not touched.
    Other,
}

/// Classify the foreground process of a terminal by its executable name.
pub fn target_for(process: &str) -> Target {
    // A login shell shows up as "-zsh"; a path may be absolute.
    let name = process.rsplit(['/', '\\']).next().unwrap_or(process);
    let name = name.trim_start_matches('-').to_ascii_lowercase();
    match name.strip_suffix(".exe").unwrap_or(&name) {
        // "shell" is a Keebye terminal on Windows, where only its kind is known.
        "zsh" | "bash" | "fish" | "sh" | "dash" | "ksh" | "tcsh" | "nu" | "xonsh" | "pwsh"
        | "powershell" | "cmd" | "shell" => Target::Shell,
        name if AGENT_CLIS.iter().any(|a| a.process == name) => Target::Agent,
        _ => Target::Other,
    }
}

/// A coding agent CLI that terminal mode recognises in the foreground.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentCli {
    /// The executable name, lower case.
    pub process: &'static str,
    pub name: &'static str,
}

/// Every coding agent CLI [`target_for`] calls [`Target::Agent`]. The one
/// list detection and the "Works with" panel are made from.
pub const AGENT_CLIS: &[AgentCli] = &[
    AgentCli {
        process: "claude",
        name: "Claude Code",
    },
    AgentCli {
        process: "codex",
        name: "Codex",
    },
    AgentCli {
        process: "gemini",
        name: "Gemini CLI",
    },
    AgentCli {
        process: "opencode",
        name: "opencode",
    },
    AgentCli {
        process: "aider",
        name: "Aider",
    },
    AgentCli {
        process: "amp",
        name: "Amp",
    },
    AgentCli {
        process: "droid",
        name: "Droid",
    },
];

/// The names of the agent CLIs terminal mode recognises, in list order.
pub fn agent_names() -> Vec<&'static str> {
    AGENT_CLIS.iter().map(|a| a.name).collect()
}

/// What a dictation into a terminal is shaped by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Context {
    pub target: Target,
    /// Files under the terminal's working directory, relative to it.
    pub files: Vec<String>,
}

/// Shape a transcript for the terminal it is going into. The bool is whether
/// the result is still prose, i.e. whether the polish stage should run on it.
pub fn apply(text: &str, ctx: &Context) -> (String, bool) {
    match ctx.target {
        Target::Shell => (resolve_files(&spoken_shell(text), &ctx.files, ""), false),
        Target::Agent => {
            let mut prose = resolve_files(text, &ctx.files, "@");
            if let Some((span, flag)) = agent_flag(&prose) {
                prose.replace_range(span, &flag);
            }
            (prose, true)
        }
        Target::Other => (text.to_string(), true),
    }
}

/// Only an opening "use", "pass" or "add the flag" instruction.
/// Require an internal dash unless the speaker explicitly says "the flag"
/// or "the option". A clause boundary must close the name. Never use shell
/// guesses or interpret anything after the flag.
fn agent_flag(text: &str) -> Option<(std::ops::Range<usize>, String)> {
    // Keep punctuation attached and never join words across lines.
    fn word<'a>(tail: &mut &'a str) -> &'a str {
        let s = tail.trim_start_matches([' ', '\t']);
        let end = s.find(char::is_whitespace).unwrap_or(s.len());
        *tail = &s[end..];
        &s[..end]
    }

    let mut tail = text;
    let mut verb = word(&mut tail);
    if verb.eq_ignore_ascii_case("please") {
        verb = word(&mut tail);
    }
    let mut prefix = word(&mut tail);
    let explicit = prefix.eq_ignore_ascii_case("the");
    if !(verb.eq_ignore_ascii_case("use")
        || verb.eq_ignore_ascii_case("pass")
        || (explicit && verb.eq_ignore_ascii_case("add")))
    {
        return None;
    }
    if explicit {
        let noun = word(&mut tail);
        if !noun.eq_ignore_ascii_case("flag") && !noun.eq_ignore_ascii_case("option") {
            return None;
        }
        prefix = word(&mut tail);
    }
    let start = text.len() - tail.len() - prefix.len();
    if !(prefix.eq_ignore_ascii_case("double") || prefix.eq_ignore_ascii_case("dash"))
        || !word(&mut tail).eq_ignore_ascii_case("dash")
    {
        return None;
    }

    let mut flag = String::from("--");
    loop {
        let token = word(&mut tail);
        let part = token.strip_suffix([',', '.', '!', ';']).unwrap_or(token);
        if !part.starts_with(|c: char| c.is_ascii_lowercase())
            || !part
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            || matches!(part, "dash" | "double" | "no" | "not" | "never" | "without")
        {
            return None;
        }
        let done = part != token || tail.trim_start().is_empty();
        // "the flag double dash only" may describe the delimiter itself.
        // An explicitly joined name like "read dash only" is different.
        let modifiers = [
            "instead", "alone", "only", "itself", "again", "once", "twice",
        ];
        if done && flag == "--" && (!explicit || modifiers.contains(&part)) {
            return None;
        }
        flag.push_str(part);
        if done {
            let end = text.len() - tail.len() - (token.len() - part.len());
            return Some((start..end, flag));
        }
        if !word(&mut tail).eq_ignore_ascii_case("dash") {
            return None;
        }
        flag.push('-');
    }
}

/// Undo what the polish stage does to a mention at the very end: it closes
/// the sentence with a full stop, which an agent would read as part of the
/// path (`@src/app_state.rs.`).
pub fn finish(text: &str, ctx: &Context) -> String {
    let ends_in_mention = ctx.target == Target::Agent
        && text
            .rsplit(char::is_whitespace)
            .next()
            .is_some_and(|last| last.starts_with('@') && last.ends_with('.'));
    match ends_in_mention {
        true => text[..text.len() - 1].to_string(),
        false => text.to_string(),
    }
}

// ---------------------------------------------------------------------------
// File names
// ---------------------------------------------------------------------------

/// The comparison key of a name: letters and digits only, lowercased, so
/// `app_state.rs`, "appstate.rs" and "App State.rs" all meet.
fn key(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Split the punctuation a speech model hangs on a word from the word itself.
fn trim_punct(word: &str) -> (&str, &str, &str) {
    let is_edge = |c: char| matches!(c, ',' | ';' | ':' | '!' | '?' | '(' | ')' | '"' | '\'');
    let start = word.len() - word.trim_start_matches(is_edge).len();
    let rest = &word[start..];
    // A trailing full stop is sentence punctuation; one inside is the extension.
    let core = rest.trim_end_matches(|c: char| is_edge(c) || c == '.');
    (&word[..start], core, &rest[core.len()..])
}

/// A possible piece of a file name. Keep byte positions in the original
/// transcript so only the matched name changes, including in multiline text.
struct FileWord<'a> {
    core: &'a str,
    start: usize,
    end: usize,
    leading: bool,
    trailing: bool,
    blocked: bool,
}

/// Keep quoted arguments together, including spaces, before either shell
/// punctuation cleanup or file matching can strip their delimiters. Unclosed
/// quotes protect the remaining text, except an apostrophe: without a closing
/// one it only starts a word ("'cause"). Keep splitting at tabs and newlines.
fn terminal_words(text: &str) -> impl Iterator<Item = (usize, &str, bool)> {
    let protected = crate::dictionary::Protected::literals(text);
    let last_closing = |mark: char| {
        text.rmatch_indices(mark)
            .find(|(n, mark)| !text[n + mark.len()..].starts_with(char::is_alphanumeric))
            .map(|(n, _)| n)
    };
    let (straight, curly) = (last_closing('\''), last_closing('’'));
    let mut quote = None;
    let mut code = false;
    let mut start = 0;
    let mut offset = 0;
    text.split_inclusive(char::is_whitespace)
        .filter_map(move |chunk| {
            // A quote inside backticks is code. A quote around an address
            // still delimits a real argument, even though URLs are protected.
            code |= chunk.contains('`');
            let mut literal = quote.is_some() || code || protected.contains(offset);
            let mut chars = chunk.char_indices();
            while let Some((i, c)) = chars.next() {
                if c == '\\' {
                    chars.next();
                    continue;
                }
                if !matches!(c, '"' | '\'' | '“' | '„' | '”' | '‘' | '’' | '«' | '»')
                    || (code && protected.contains(offset + i))
                {
                    continue;
                }
                // Apostrophes in "don't", "that's" and "users'" are not
                // delimiters, including inside single-quoted prose.
                if matches!(c, '\'' | '’' | '‘')
                    && chunk[..i].ends_with(char::is_alphanumeric)
                    && (quote.is_none() || chars.as_str().starts_with(char::is_alphanumeric))
                {
                    continue;
                }
                literal = true;
                quote = match quote {
                    Some(end) if c == end => None,
                    Some(end) => Some(end),
                    None => match c {
                        '"' => Some(c),
                        '\'' if straight > Some(offset + i) => Some(c),
                        '“' | '„' => Some('”'),
                        '‘' if curly > Some(offset + i) => Some('’'),
                        '«' => Some('»'),
                        _ => None,
                    },
                };
            }
            offset += chunk.len();
            code = code && protected.contains(offset - 1);
            if (quote.is_some() || code) && chunk.ends_with(' ') && offset < text.len() {
                return None;
            }
            let from = std::mem::replace(&mut start, offset);
            let word = text[from..offset].trim_end();
            (!word.is_empty()).then_some((from, word, literal))
        })
}

fn file_words(text: &str) -> Vec<FileWord<'_>> {
    terminal_words(text)
        .map(|(start, word, literal)| {
            let (lead, core, trail) = trim_punct(word);
            FileWord {
                core,
                start: start + lead.len(),
                end: start + word.len() - trail.len(),
                leading: !lead.is_empty(),
                trailing: !trail.is_empty(),
                // Paths, literal code, addresses, flags and bare symbols are
                // already meaningful. Never reinterpret them as spoken names.
                blocked: literal
                    || word.contains(['/', '\\', '@', '=', '\'', '’', '‘', 'ʼ', '*', '~', '$'])
                    || core.starts_with('-')
                    || !core.chars().any(char::is_alphanumeric),
            }
        })
        .collect()
}

fn file_span(text: &str, run: &[FileWord]) -> Option<std::ops::Range<usize>> {
    let span = run[0].start..run[run.len() - 1].end;
    if run.iter().enumerate().any(|(n, word)| {
        word.blocked || (n > 0 && word.leading) || (n + 1 < run.len() && word.trailing)
    }) || text[span.clone()].contains(['\r', '\n'])
    {
        return None;
    }
    Some(span)
}

fn spoken_key(run: &[FileWord]) -> String {
    run.iter()
        .enumerate()
        .filter(|(n, w)| {
            !w.core.eq_ignore_ascii_case("dot")
                && !(*n > 0 && *n < run.len() - 1 && spoken_separator(w.core))
        })
        .map(|(_, w)| key(w.core))
        .collect()
}

struct SpokenPath<'a> {
    end: usize,
    mention: Option<(usize, &'a str)>,
}

/// A spoken directory is a constraint. Never replace just the basename
/// with a guess from another folder, even when it is the only file listed.
/// Return the end of the name on a miss, so no shorter suffix can match.
fn agent_path<'a>(
    text: &str,
    words: &[FileWord],
    slash: usize,
    files: &HashMap<String, Vec<&'a str>>,
) -> Option<SpokenPath<'a>> {
    // Consume a whole reference in one pass, even if it is too long to
    // resolve. Otherwise a matching suffix could still name the wrong file.
    let mut base = slash + 1;
    let mut dot = base;
    while let Some(w) = words.get(dot) {
        if w.core.eq_ignore_ascii_case("dot") || has_inner_dot(w.core) {
            break;
        }
        dot += 1;
        if w.trailing {
            return Some(SpokenPath {
                end: dot,
                mention: None,
            });
        }
        if w.core.eq_ignore_ascii_case("slash") {
            base = dot;
        }
    }
    let Some(token) = words.get(dot) else {
        return Some(SpokenPath {
            end: dot,
            mention: None,
        });
    };
    let (end, ext) = if token.core.eq_ignore_ascii_case("dot") {
        (dot + 2, words.get(dot + 1)?.core)
    } else {
        (dot + 1, token.core.rsplit_once('.')?.1)
    };
    let mention = (|| {
        let start = slash.checked_sub(1)?;
        // One token per directory. A split or unrecognised directory never
        // selects its last word as a different project folder.
        if end - base > MAX_NAME_WORDS
            || base - start > 2 * MAX_NAME_WORDS
            || words
                .get(end)
                .is_some_and(|w| w.core.eq_ignore_ascii_case("dot"))
            || start > 0 && spoken_separator(words[start - 1].core)
        {
            return None;
        }
        let span = file_span(text, &words[start..end])?;
        let mut folders = String::new();
        for pair in words[start..base].chunks(2) {
            if !pair.get(1)?.core.eq_ignore_ascii_case("slash") {
                return None;
            }
            if !folders.is_empty() {
                folders.push('/');
            }
            folders.push_str(pair[0].core);
        }
        let names = files.get(&spoken_key(&words[base..end]))?;
        let mut matches = names.iter().filter(|path| {
            let Some((parent, name)) = path.rsplit_once('/') else {
                return false;
            };
            folders.eq_ignore_ascii_case(parent)
                && name
                    .rsplit_once('.')
                    .is_some_and(|(_, e)| e.eq_ignore_ascii_case(ext))
        });
        let only = *matches.next()?;
        (matches.next().is_none() && is_plain(only)).then_some((span.start, only))
    })();
    Some(SpokenPath { end, mention })
}

/// Verbs that tell an agent what to do with a file and also begin file names.
const INSTRUCTIONS: &[&str] = &[
    "add", "build", "check", "copy", "create", "delete", "edit", "export", "find", "fix", "format",
    "get", "import", "load", "move", "open", "parse", "read", "remove", "rename", "run", "send",
    "set", "show", "start", "stop", "test", "update", "use", "write",
];

/// Words an instruction follows. After any other word, as in "look at delete
/// user.ts" or "why does test utils.py fail", the verb starts a name.
const BEFORE_AN_INSTRUCTION: &[&str] = &[
    "please", "not", "never", "to", "and", "or", "then", "but", "so", "do", "i", "you", "we",
    "they", "me", "us", "let", "let's", "lets", "help", "go", "can", "could", "should", "would",
    "will", "must", "might", "may", "better", "rather", "also", "just", "now", "first", "next",
    "always", "still", "maybe", "instead", "again", "someone", "somebody", "claude", "codex",
];

/// Whether the first word of `words[run]` can tell an agent what to do with
/// the file named after it, as in "do not delete user.ts".
fn instructs(words: &[FileWord], run: std::ops::Range<usize>) -> bool {
    let is = |word: &FileWord, list: &[&str]| {
        let word = word.core.to_lowercase().replace('’', "'");
        list.contains(&word.as_str())
    };
    // "Test utils.py is too long" has its own verb after the name.
    let subject = !words[run.end - 1].trailing
        && words.get(run.end).is_some_and(|after| {
            is(
                after,
                &["is", "was", "has", "does", "fails", "needs", "should"],
            )
        });
    let follows = run.start.checked_sub(1).is_none_or(|before| {
        let before = &words[before];
        before.trailing
            || before.core.ends_with("ly")
            || before.core.ends_with("n't")
            || before.core.ends_with("n’t")
            || is(before, BEFORE_AN_INSTRUCTION)
    });
    // Only a verb can stand here, whichever it is: "do not reset user.ts".
    let verb = run.start.checked_sub(1).is_some_and(|before| {
        let before = &words[before];
        !before.trailing
            && (before.core.ends_with("n't")
                || before.core.ends_with("n’t")
                || is(
                    before,
                    &[
                        "not", "never", "can", "could", "should", "will", "must", "may",
                    ],
                ))
    });
    (verb || is(&words[run.start], INSTRUCTIONS) && follows) && !subject
}

/// Replace spoken file names with the real ones.
///
/// A run of up to six words is a candidate when it names an extension
/// ("appstate.rs", "app state dot rs", "read me dot md") and its [`key`]
/// equals the key of a real file's name. A name that exists once becomes its
/// path relative to the working directory, prefixed with `prefix`; a name that
/// exists in several folders is only corrected to its real spelling, because
/// choosing a folder would be a guess.
pub fn resolve_files(text: &str, files: &[String], prefix: &str) -> String {
    if files.is_empty() {
        return text.to_string();
    }
    // Most agent prompts name no file. Avoid indexing up to 20,000
    // project paths unless a word could actually introduce an extension.
    if !text.split_whitespace().any(|word| {
        let (_, core, _) = trim_punct(word);
        core.eq_ignore_ascii_case("dot") || has_inner_dot(core)
    }) {
        return text.to_string();
    }

    let mut by_key: HashMap<String, Vec<&str>> = HashMap::new();
    for path in files {
        let name = path.rsplit('/').next().unwrap_or(path);
        // A control character in a name (a newline, an escape) could act on
        // the terminal it is pasted into. Such a file is never offered.
        if name.contains('.') && !path.chars().any(char::is_control) {
            by_key.entry(key(name)).or_default().push(path);
        }
    }

    // The files with the name as spoken, or the same with a misheard name
    // ("Ridmi" for README) and a misheard extension ("dot ars" for `.rs`) put
    // right.
    let named = |run: &[FileWord]| {
        // Drop spoken separators only inside a name.
        let spoken = spoken_key(run);
        let names = std::iter::once(spoken.clone()).chain(HEARD_NAMES.iter().filter_map(
            |(heard, real)| {
                spoken
                    .strip_prefix(heard)
                    .filter(|rest| !rest.is_empty())
                    .map(|rest| format!("{real}{rest}"))
            },
        ));
        names
            .flat_map(|name| {
                let fixed: Vec<String> = HEARD_EXTENSIONS
                    .iter()
                    .filter_map(|(heard, real)| {
                        name.strip_suffix(heard)
                            .filter(|stem| !stem.is_empty())
                            .map(|stem| format!("{stem}{real}"))
                    })
                    .collect();
                std::iter::once(name).chain(fixed)
            })
            .find_map(|k| by_key.get(&k))
    };

    let words = file_words(text);
    let slash = |w: &FileWord| w.core.eq_ignore_ascii_case("slash");
    let spoken_paths = prefix == "@" && words.iter().any(slash);
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    let mut i = 0;
    'words: while i < words.len() {
        if spoken_paths && slash(&words[i]) {
            if let Some(SpokenPath { end, mention }) = agent_path(text, &words, i, &by_key) {
                if let Some((start, path)) = mention.filter(|(start, _)| *start >= copied) {
                    out.push_str(&text[copied..start]);
                    out.push('@');
                    out.push_str(path);
                    copied = words[end - 1].end;
                }
                i = end;
                continue;
            }
        }
        for len in (1..=MAX_NAME_WORDS.min(words.len() - i)).rev() {
            let run = &words[i..i + len];
            // Internal punctuation and line breaks delimit separate clauses.
            if spoken_paths && (run.iter().any(slash) || words.get(i + len).is_some_and(slash)) {
                continue;
            }
            let Some(span) = file_span(text, run) else {
                continue;
            };
            if !run.iter().enumerate().any(|(n, word)| {
                (n > 0 && word.core.eq_ignore_ascii_case("dot")) || has_inner_dot(word.core)
            }) {
                continue;
            }
            let Some(paths) = named(run) else {
                continue;
            };
            // Both user.ts and deleteUser.ts exist: which of them "delete
            // user.ts" is about would be a guess.
            if prefix == "@"
                && len > 1
                && instructs(&words, i..i + len)
                && named(&run[1..]).is_some()
            {
                i += len;
                continue 'words;
            }
            let real = match paths.as_slice() {
                // At a prompt the path is an argument: quote what the shell
                // would otherwise split or expand. A mention has no quoting,
                // so an unsafe path is left as it was spoken.
                [only] if prefix.is_empty() => shell_quote(only),
                [only] if is_plain(only) => format!("{prefix}{only}"),
                [_] => continue,
                several => {
                    let name = several[0].rsplit('/').next().unwrap_or(several[0]);
                    let same = several.iter().all(|p| p.rsplit('/').next() == Some(name));
                    if !same || !is_plain(name) {
                        continue;
                    }
                    if prefix.is_empty() {
                        shell_quote(name)
                    } else {
                        name.to_string()
                    }
                }
            };
            out.push_str(&text[copied..span.start]);
            out.push_str(&real);
            copied = span.end;
            i += len;
            continue 'words;
        }
        i += 1;
    }
    out.push_str(&text[copied..]);
    out
}

/// The longest run of words tried as one file name: "app underscore state
/// dot r s" is six.
const MAX_NAME_WORDS: usize = 6;

/// A separator said aloud inside a file name. [`key`] ignores the character
/// itself, so the word is ignored too.
fn spoken_separator(word: &str) -> bool {
    ["underscore", "dash", "hyphen"]
        .iter()
        .any(|s| word.eq_ignore_ascii_case(s))
}

/// Whether `path` is made only of characters no shell treats specially.
fn is_plain(path: &str) -> bool {
    path.chars()
        .all(|c| c.is_ascii_alphanumeric() || "._/+@%=,-".contains(c))
}

/// `path` as one shell word: unchanged when plain, single-quoted otherwise.
fn shell_quote(path: &str) -> String {
    // Quoting alone does not stop a leading hyphen being parsed as a flag.
    let prefix = if path.starts_with('-') { "./" } else { "" };
    match is_plain(path) {
        true => format!("{prefix}{path}"),
        false => format!("{prefix}'{}'", path.replace('\'', "'\\''")),
    }
}

/// Extensions as a speech model writes them when the letters are spoken, and
/// what was meant. Only ever tried against the names of real files, after an
/// extension was spoken, so a wrong guess here matches nothing.
const HEARD_EXTENSIONS: &[(&str, &str)] = &[
    ("ars", "rs"),
    ("arse", "rs"),
    ("ares", "rs"),
    ("tees", "ts"),
    ("jays", "js"),
    ("pie", "py"),
    ("pi", "py"),
    ("jason", "json"),
    ("tommel", "toml"),
    ("tomel", "toml"),
    ("yamel", "yaml"),
    ("yammel", "yaml"),
    ("mdf", "md"),
];

/// File names as a speech model writes them, by key, and what was meant.
/// Like [`HEARD_EXTENSIONS`], only ever tried against real files.
const HEARD_NAMES: &[(&str, &str)] = &[
    ("ridmi", "readme"),
    ("ridmy", "readme"),
    ("redmi", "readme"),
    ("readmi", "readme"),
];

/// Command names as a speech model mishears them, and the command meant.
/// Applied only to the word that starts a command at a shell prompt, where
/// none of the misheard forms is itself a command.
const HEARD_COMMANDS: &[(&str, &str)] = &[
    ("ket", "cat"),
    ("kat", "cat"),
    ("greb", "grep"),
    ("grab", "grep"),
    ("grape", "grep"),
    ("cdot", "cd"),
    ("seedy", "cd"),
];

/// Subcommands that make a misheard "get" unmistakably `git`.
const GIT_SUBCOMMANDS: &[&str] = &[
    "status", "push", "pull", "commit", "add", "checkout", "switch", "diff", "log", "branch",
    "merge", "rebase", "stash", "clone", "fetch", "restore", "reset", "tag", "show",
];

/// The command meant by the word starting a command, when it was misheard.
fn heard_command(word: &str, next: Option<&str>) -> Option<&'static str> {
    if matches!(word, "get" | "ket" | "gid") && next.is_some_and(|n| GIT_SUBCOMMANDS.contains(&n)) {
        return Some("git");
    }
    HEARD_COMMANDS
        .iter()
        .find(|(heard, _)| *heard == word)
        .map(|(_, real)| *real)
}

/// Git subcommands as a speech model mishears them. Only tried on the word
/// right after `git`, where none of these is a subcommand.
fn heard_git_subcommand(word: &str) -> Option<&'static str> {
    match word {
        "porsche" | "posh" | "pusch" | "pushed" => Some("push"),
        _ => None,
    }
}

/// "dash" as a speech model hears it. English: "dez", "desh", "dush";
/// Romanian: "daș", "deș" (cedilla forms too). Never a dash alone: see
/// [`misheard_dash`].
const HEARD_DASHES: &[&str] = &["dez", "dezh", "desh", "dush", "daș", "deș", "daş", "deş"];

/// A misheard "dash", or "there's", which is what "dash dash" before a
/// flag sounds like to the model. Only ever a dash in a pair or in a flag.
fn misheard_dash(word: &str) -> bool {
    HEARD_DASHES.contains(&word) || matches!(word, "there's" | "theres" | "there\u{2019}s")
}

/// "dash" or a misheard form of it: two in a row are `--`.
fn spoken_dash(word: &str) -> bool {
    word == "dash" || misheard_dash(word)
}

/// "pipe" or a misheard form of it.
fn spoken_pipe(word: &str) -> bool {
    matches!(word, "pipe" | "paipe" | "paip")
}

/// Long flags the model splits into other words when the dashes inside them
/// are not spoken (or are swallowed): "force with leash", "for sweet leash".
const HEARD_FLAGS: &[(&[&str], &str)] = &[
    (&["force", "with", "lease"], "force-with-lease"),
    (&["force", "with", "leash"], "force-with-lease"),
    (&["force", "with", "least"], "force-with-lease"),
    (&["for", "sweet", "lease"], "force-with-lease"),
    (&["for", "sweet", "leash"], "force-with-lease"),
    // Russian-sounding "force", written out from Cyrillic ("форс").
    (&["fors"], "force"),
    (&["forse"], "force"),
];

/// A long flag heard as words, at the start of `words` (lowercase): two
/// spoken dashes or a typed `--`, then a [`HEARD_FLAGS`] entry. The flag and
/// how many words it used.
fn heard_long_flag(words: &[String]) -> Option<(String, usize)> {
    let (rest, used): (Vec<&str>, usize) = match words {
        [a, b, rest @ ..] if spoken_dash(a) && spoken_dash(b) => {
            (rest.iter().map(String::as_str).collect(), 2)
        }
        [both, rest @ ..] if both == "dashdash" => (rest.iter().map(String::as_str).collect(), 1),
        [typed, rest @ ..] if typed.len() > 2 && typed.starts_with("--") => (
            std::iter::once(&typed[2..])
                .chain(rest.iter().map(String::as_str))
                .collect(),
            0,
        ),
        _ => return None,
    };
    HEARD_FLAGS
        .iter()
        .find(|(heard, _)| rest.len() >= heard.len() && rest[..heard.len()] == **heard)
        .map(|(heard, flag)| (format!("--{flag}"), used + heard.len()))
}

fn has_inner_dot(word: &str) -> bool {
    word.char_indices()
        .any(|(n, c)| c == '.' && n > 0 && n + 1 < word.len())
}

// ---------------------------------------------------------------------------
// Spoken shell
// ---------------------------------------------------------------------------

/// How a symbol attaches to the words around it.
#[derive(Clone, Copy, PartialEq)]
enum Glue {
    /// Stands alone: `a | b`.
    None,
    /// Joins the word before and the word after: `a/b`.
    Both,
    /// Closes an argument without attaching the next one.
    Previous,
    /// Joins only the word after: `~/x`, `$HOME`.
    Next,
}

/// Whether nothing in `rest` belongs to the word before it: the command is
/// over, or an operator, an option or a path under `~` comes next.
fn word_ends(rest: &[String]) -> bool {
    let word = |n: usize| rest.get(n).map_or("", String::as_str);
    match word(0) {
        "semicolon" | "tilde" | "minus" | "dashdash" => true,
        "and" | "ampersand" => word(1) == word(0),
        "greater" | "less" => word(1) == "than" || word(1) == word(0),
        w => {
            spoken_dash(w)
                || spoken_pipe(w)
                || w.starts_with("..")
                || !w.starts_with(|c: char| c.is_alphanumeric() || "_$*/.".contains(c))
        }
    }
}

/// One-letter options said as one word, "dash it" or "dash lah": never the
/// rest of a name or of a long option.
const OPTION_LETTERS: &[&str] = &[
    "it", "ti", "rf", "rfv", "la", "am", "lah", "alh", "lha", "lat", "ltr", "lrt", "lart", "avz",
    "avzh", "avzp", "avzn", "avp", "xzf", "xvf", "czf", "cvf", "xzvf", "czvf", "rni", "rin",
    "fssl", "itd", "dit", "vvv", "xvs", "tulpn", "fdx",
];

fn option_letters(word: &str) -> bool {
    word.len() == 1 && number(word).is_none() || OPTION_LETTERS.contains(&word)
}

/// Whether `word` is an option `command` writes out after a single dash:
/// "find src dash name", "go test dash run".
fn word_option(command: &str, word: &str) -> bool {
    match command {
        "curl" => word == "ssl",
        "defaults" => matches!(word, "array" | "bool" | "dict" | "float" | "int" | "string"),
        "find" => matches!(
            word,
            "name"
                | "iname"
                | "path"
                | "type"
                | "size"
                | "mtime"
                | "mmin"
                | "newer"
                | "user"
                | "perm"
                | "empty"
                | "not"
                | "maxdepth"
                | "mindepth"
                | "exec"
                | "delete"
                | "print"
                | "prune"
        ),
        "go" => matches!(
            word,
            "run"
                | "race"
                | "count"
                | "bench"
                | "benchmem"
                | "cover"
                | "coverprofile"
                | "failfast"
                | "gcflags"
                | "ldflags"
                | "parallel"
                | "timeout"
                | "tags"
                | "trimpath"
                | "short"
        ),
        _ => false,
    }
}

/// First parts that are never an option on their own: "--no-o", "--top-p",
/// "-only-testing".
const OPTION_STARTS: &[&str] = &[
    "--max",
    "--min",
    "--no",
    "--quit-if",
    "--top",
    "--unidiff",
    "--with",
    "--without",
    "-auto",
    "-enable",
    "-fno",
    "-no",
    "-only",
    "-skip",
];

/// Whether a dash said right after `option` is a hyphen inside it, as in
/// "dash dash no dash verify". Otherwise `next` starts another option, as in
/// "dash a dash m".
fn joins_option(option: &str, next: &str) -> bool {
    if let Some((key, _)) = option.split_once('=') {
        // "us-central1-a" and "it-it" end in letters that are no option.
        return !option_letters(next) || ["zone", "locale", "lang"].iter().any(|k| key.contains(k));
    }
    let word = !option_letters(next) && number(next).is_none();
    let long = option.len() > 2 && option.starts_with("--");
    long && word
        || OPTION_STARTS
            .iter()
            .any(|start| match option.strip_prefix(start) {
                Some("") => true,
                Some(more) => word && more.starts_with('-') && !more.contains(':'),
                None => false,
            })
}

/// Commands that act on the names after them. macOS reads their options only
/// before the first name, and `rm -rf app -old` deletes `app`. When the words
/// can be read in two ways, the reading that touches less is the right one.
const FILE_COMMANDS: &[&str] = &[
    "cd", "chmod", "chown", "clean", "cp", "ln", "mkdir", "mv", "restore", "rm", "rmdir", "tee",
    "touch", "trash",
];

/// Whether `word` is a file command wherever it stands. A folder can be called
/// "cd" or "touch", and "clean" and "restore" belong to git.
fn acts_anywhere(word: &str) -> bool {
    FILE_COMMANDS.contains(&word) && !matches!(word, "cd" | "clean" | "restore" | "touch")
}

/// Where the file command in `command` is: at "rm" in "sudo -u www rm", "ssh
/// prod rm" and "git rm". It acts on the names after it, whoever runs it.
fn acting(command: &[String]) -> usize {
    let from = match command.first().map_or("", String::as_str) {
        "find" => command.iter().take_while(|w| *w != "-exec").count(),
        // Packages are no files, and what takes paths itself runs no command.
        "npm" | "pnpm" | "yarn" | "bun" | "cargo" => return 0,
        name if FILE_COMMANDS.contains(&name) || PATH_COMMANDS.contains(&name) => return 0,
        _ => 0,
    };
    let git = |n: usize| {
        n > 0 && command[n - 1] == "git" && matches!(command[n].as_str(), "clean" | "restore")
    };
    (from..command.len())
        .find(|&n| acts_anywhere(&command[n]) || git(n))
        .unwrap_or(0)
}

/// Commands whose options are whole words after one dash, as in "openssl
/// s_client -connect" and "java -version".
const WORD_OPTION_COMMANDS: &[&str] = &[
    "atos",
    "cc",
    "clang",
    "convert",
    "ffmpeg",
    "ffplay",
    "ffprobe",
    "gcc",
    "hdiutil",
    "ifconfig",
    "java",
    "javac",
    "keytool",
    "ld",
    "lipo",
    "magick",
    "mysql",
    "mysqldump",
    "openssl",
    "plutil",
    "route",
    "sqlite3",
    "swiftc",
    "terraform",
    "textutil",
    "xcodebuild",
];

/// Two-letter words that end a name. Any other two letters are options.
const NAME_ENDINGS: &[&str] = &["ui", "js", "ts", "db", "ai", "qa", "ci", "py"];

/// Whether `path` ends in a file name like "notes.txt", not in "app" or "v1.2".
fn has_extension(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.').is_some_and(|(stem, extension)| {
        !stem.is_empty() && extension.starts_with(char::is_alphabetic)
    })
}

/// Whether `rest` starts with an extension, as in "dot jpg".
fn starts_with_extension(rest: &[String]) -> bool {
    matches!(rest, [dot, next, ..] if dot == "dot" && !matches!(next.as_str(), "dot" | "slash"))
        && !word_ends(&rest[1..])
}

/// Whether a tilde said before `rest` ends a name, as in "rm star tilde": the
/// copies an editor leaves. Before a slash, and as the place that "mv star
/// tilde" moves to, it is the home folder.
fn ends_in_tilde(command: &str, rest: &[String]) -> bool {
    !is_place(command, rest)
        && rest
            .first()
            .is_none_or(|w| w != "slash" && !w.starts_with('/'))
}

/// Whether the word before `rest` is the place that `command` moves or copies
/// to: the last one, which no hyphen goes on with.
fn is_place(command: &str, rest: &[String]) -> bool {
    let hyphen = match rest {
        [dash, next, ..] if matches!(dash.as_str(), "dash" | "minus" | "-") => {
            !spoken_dash(next) && !late_option(command, &rest[1..])
        }
        [word, ..] => typed_hyphen(command, word),
        _ => false,
    };
    matches!(command, "cp" | "ln" | "mv" | "rsync" | "scp") && word_ends(rest) && !hyphen
}

/// Whether the dash of `word` is a hyphen that the model typed apart from the
/// name before it, as in "app -2", and not an option of `command`.
fn typed_hyphen(command: &str, word: &str) -> bool {
    word.strip_prefix('-').is_some_and(|word| {
        word.starts_with(char::is_alphanumeric)
            && !option_letters(word)
            && !late_option(command, &[word.to_string()])
    })
}

/// Whether a path that the model typed with its slash goes on with the last
/// word of `command`: "dollar home /old" is `$HOME/old`, and "dist /old" is
/// `dist/old` where that is a name to act on or to write into. `rest` is what
/// was said after it.
fn typed_path_goes_on(command: &[String], named: bool, rest: &[String]) -> bool {
    let Some((last, before)) = command.split_last() else {
        return false;
    };
    let variable = last.starts_with('$') && !last.contains('/');
    let another = before.iter().skip(1).any(|t| !t.starts_with('-'));
    let written = before.last().is_some_and(|t| t.ends_with('>'));
    (named || variable || written) && (!is_place(&command[0], rest) || variable && another)
}

/// Whether `rest`, said after a name and a dash, is an option of `command`:
/// "rm build dash rf". The name goes on in "rm app dash r slash star", and rm
/// has no option in "rm app dash n".
fn late_option(command: &str, rest: &[String]) -> bool {
    let word = |n: usize| rest.get(n).map_or("", String::as_str);
    let options: &[&str] = match command {
        "rm" | "trash" => &["r", "f", "rf", "fr", "v", "i"],
        "cp" => &["r", "f", "rf", "fr", "v", "i", "n", "p"],
        "mv" | "ln" => &["f", "v", "i", "n"],
        "chmod" | "chown" => &["r", "f", "rf", "fr", "v"],
        "mkdir" | "rmdir" => &["p", "v"],
        "tee" => &["a", "i"],
        "clean" => &["n", "f", "d", "x", "q", "i", "fd", "df", "fdx", "xdf"],
        "restore" => &["p", "s", "q", "w", "m"],
        _ => &[],
    };
    let dash = |w: &str| w == "minus" || spoken_dash(w);
    (options.contains(&word(0)) || command == ">" && option_letters(word(0)))
        && match word(1) {
            "slash" | "star" | "asterisk" | "underscore" => false,
            "dot" => !starts_with_extension(&rest[1..]),
            "tilde" => !ends_in_tilde(command, &rest[2..]),
            w if w.starts_with(['/', '*']) => false,
            w if dash(w) => dash(word(2)) || late_option(command, &rest[2..]),
            _ => true,
        }
}

/// Whether a dash said after the words of `command` is a hyphen in the last
/// one, as in "app dash old". Otherwise it starts an option, as in "main
/// dash f". `rest` is what was said after the dash.
fn joins_name(command: &[String], first: bool, rest: &[String]) -> bool {
    let (Some((last, before)), Some(next)) = (command.split_last(), rest.first()) else {
        return false;
    };
    let next = next.as_str();
    let name = before.first().unwrap_or(last).as_str();
    // No option has an extension, "report dash 2024 dot pdf", unless in its
    // value: "photo dot ppm dash mapfile=colors dot ppm".
    let value = next.contains('=') || rest.get(1).is_some_and(|w| w == "equals");
    let extended = !value && starts_with_extension(&rest[1..]);

    if before.is_empty() {
        // "sudo apt dash get", "./run dash all dot sh", but "cd dash".
        let word = next.len() > 2 && number(next).is_none();
        let plain = last.chars().all(char::is_alphanumeric);
        return last.contains('/') && extended
            || !first && plain && word && !option_letters(next) && !word_option(name, next);
    }
    if FILE_COMMANDS.contains(&name) {
        // Without any option yet, "rm build dash rf" is taken as it was said.
        // After a mode comes no name: "chmod 755 dash capital r slash usr".
        let mode = starts_argument(command, first);
        let option = !before.iter().any(|t| t.starts_with('-'))
            && late_option(name, if mode { &rest[..1] } else { rest });
        return !option && !matches!(last.as_str(), "." | ".." | ">" | "<");
    }

    // After a lone `--` git reads no options.
    if name == "git" && before.iter().any(|t| t == "--") {
        return true;
    }
    let segment = last.rsplit('/').next().unwrap_or(last);
    // ">" empties the file after it: "config dot yml dash backup" is another
    // file. Only letters after a whole file are an option: "out dot txt dash la".
    if before.last().is_some_and(|t| t.ends_with('>')) {
        return !(has_extension(last) && late_option(">", rest));
    }
    if option_letters(next) {
        // "feature slash x dash y", but "feature slash x dash f" and
        // "dot slash x dash y".
        return last.trim_start_matches("./").contains('/')
            && matches!((segment.to_ascii_lowercase().as_bytes(), next.as_bytes()), ([a], [b]) if a + 1 == *b);
    }
    if word_option(name, next) || !last.ends_with(|c: char| c.is_alphanumeric() || c == '*') {
        return false;
    }
    // Packages and branches: no number and no whole word is an option there.
    let named = match name {
        "npm" | "yarn" | "pnpm" => true,
        "git" => before.get(1).is_some_and(|sub| {
            matches!(
                sub.as_str(),
                "checkout"
                    | "switch"
                    | "branch"
                    | "merge"
                    | "rebase"
                    | "push"
                    | "pull"
                    | "fetch"
                    | "reset"
            )
        }),
        _ => false,
    };
    // After a file or an address a word is an option: "in dot mp4 dash
    // vcodec", "localhost colon 443 dash servername". A version ("3 dot 11
    // dash slim") and an image ("node colon 20 dash alpine") are neither.
    let file = has_extension(last);
    let port = segment
        .rsplit_once(':')
        .is_some_and(|(_, n)| number(n).is_some());
    let address = segment.matches('.').count() == 3
        && segment.split('.').all(|n| number(n).is_some())
        || port && !matches!(name, "docker" | "podman");
    let plain = last.chars().all(char::is_alphanumeric);
    let complete = !plain && (file || address || value || WORD_OPTION_COMMANDS.contains(&name));
    let version = next.strip_prefix('v').is_some_and(|n| number(n).is_some());
    extended
        || version
        || match next.len() {
            _ if number(next).is_some() => named,
            2 => NAME_ENDINGS.contains(&next),
            _ => named || !complete,
        }
}

/// Commands followed by a path. Later in a line any other word before a slash
/// can be a folder: "and and scripts slash run dot sh".
const PATH_COMMANDS: &[&str] = &[
    "bash", "cat", "cd", "clean", "cp", "du", "find", "grep", "head", "jq", "less", "ln", "ls",
    "mkdir", "mv", "nano", "open", "restore", "rm", "rmdir", "sh", "source", "tail", "tee",
    "touch", "vi", "vim",
];

/// Whether `word` is what chmod sets: "755", "u+x", "go-w".
fn mode(word: &str) -> bool {
    let takes = word.split_once('-').is_some_and(|(who, rights)| {
        who.chars().all(|c| "ugoa".contains(c)) && rights.chars().all(|c| "rwxst".contains(c))
    });
    takes || number(word).is_some() || word.contains(['+', '='])
}

/// Whether a path said after the words of `command` is an argument of its
/// own, as in "cat slash etc" and "ls dash la dot git". Otherwise it goes on
/// with the last word. `first` is a command that starts the line.
fn starts_argument(command: &[String], first: bool) -> bool {
    let option = |t: &String| t.starts_with('-') && !t.contains(['=', '/', ':']);
    match command {
        [] => true,
        [name] if name.contains('/') || name.ends_with('~') || name == ".." => false,
        [name] => first || PATH_COMMANDS.contains(&name.as_str()),
        [.., last] if option(last) || last.ends_with('>') => true,
        [name, sub] if name == "git" => GIT_SUBCOMMANDS.contains(&sub.as_str()),
        // A mode or an owner comes before the path, and so does a line count.
        // In "chmod -x scripts/run.sh" the option is the mode.
        [name, options @ .., last] if name == "chmod" => {
            mode(last)
                && options
                    .iter()
                    .all(|o| option(o) && !o.ends_with(['w', 'x']))
        }
        [name, options @ .., _] if name == "chown" => options.iter().all(option),
        [name, .., lines, count] if matches!(name.as_str(), "head" | "tail") => {
            option(lines) && lines.ends_with(['n', 'c']) && number(count).is_some()
        }
        _ => false,
    }
}

/// Whether what was said after an option and a dot goes on with its name, as in
/// "dash dash server dot port equals 8080", and is not a file (".env"). The same
/// for the name of a variable: "NODE underscore ENV equals production".
fn names_setting(rest: &[String]) -> bool {
    rest.chunks(2)
        .find_map(|part| match part {
            [word, ..] if word.contains('=') => Some(true),
            [_, joint] if matches!(joint.as_str(), "dot" | "dash" | "underscore") => None,
            [_, joint] => Some(joint == "equals"),
            _ => Some(false),
        })
        .unwrap_or(false)
}

/// How many words at the start of `rest` close a spoken quotation: "unquote",
/// "end quote", "close quote" or a second "quote". The clearest one still to
/// come decides, so "quote add quote marks unquote" is one message.
fn closing_quote(rest: &[String]) -> usize {
    let ends = |w: &[String]| matches!(w, [a, b] if matches!(a.as_str(), "end" | "close") && b.as_str() == "quote");
    let used = match rest[0].as_str() {
        "unquote" => return 1,
        "quote" => 1,
        _ if rest.len() > 1 && ends(&rest[..2]) => 2,
        _ => return 0,
    };
    let clearer = rest.iter().any(|w| w == "unquote") || used == 1 && rest.windows(2).any(ends);
    if clearer {
        0
    } else {
        used
    }
}

/// Whether the next word glued to `token` goes on with the name of a variable:
/// "$", "${" and "$BUILD_", but not "$HOME/my_" or "$1_".
fn in_variable(token: &str) -> bool {
    let Some((_, name)) = token.rsplit_once('$') else {
        return false;
    };
    let name = name.trim_start_matches('{');
    let digit = |c: char| c.is_ascii_digit();
    name.is_empty()
        || name.ends_with('_')
            && !name.starts_with(digit)
            && name
                .chars()
                .all(|c| c == '_' || c.is_ascii_uppercase() || digit(c))
}

/// How many words at the start of `rest` say a curly bracket: "curly", "left
/// curly bracket" or "close brace".
fn curly_bracket(rest: &[String]) -> usize {
    let word = |n: usize| rest.get(n).map_or("", String::as_str);
    let side = usize::from(matches!(word(0), "left" | "open" | "right" | "close"));
    match (word(side), word(side + 1)) {
        ("curly", "bracket" | "brace") => side + 2,
        ("curly" | "brace", _) => side + 1,
        _ => 0,
    }
}

/// Turn a spoken command into the command.
///
/// "git push dash dash force dash with dash lease" becomes
/// `git push --force-with-lease`; "cd tilde slash keebye and and npm run
/// build" becomes `cd ~/keebye && npm run build`. The first word is lowercased
/// and sentence punctuation is dropped, since both are the speech model's
/// habit, not the speaker's intent. A variable that is set there keeps its
/// capitals: "PORT equals 3000 npm start". Say "capital" before a word to keep it
/// uppercase, and "quote" before and "end quote" after words to put in quotation
/// marks.
pub fn spoken_shell(text: &str) -> String {
    // Each word without the model's punctuation, and whether it closed a
    // sentence (the word after it then starts a new command). A token that is
    // nothing but symbols ("..", "|") was meant as written and is kept whole.
    let mut raw = Vec::new();
    let (mut words, closes): (Vec<String>, Vec<bool>) = terminal_words(text)
        .map(|(_, w, literal)| {
            raw.push((w, literal));
            if literal {
                return (w.to_string(), false);
            }
            let (_, core, trail) = trim_punct(w);
            match core.is_empty() {
                true => (w.to_string(), false),
                false => (core.to_string(), trail.contains(['.', '?', '!', ';'])),
            }
        })
        .unzip();
    // "double dash" is "dash dash".
    for n in 1..words.len() {
        let next = words[n].to_lowercase();
        let symbol = spoken_dash(&next)
            || spoken_pipe(&next)
            || matches!(next.as_str(), "minus" | "ampersand" | "equals")
            || next == "greater"
                && words
                    .get(n + 1)
                    .is_some_and(|w| w.eq_ignore_ascii_case("than"));
        if symbol && words[n - 1].eq_ignore_ascii_case("double") {
            words[n - 1] = words[n].clone();
        }
    }

    let lower: Vec<String> = words.iter().map(|w| w.to_lowercase()).collect();
    let mut out: Vec<String> = Vec::new();
    // Where the current command starts in `out`, after "sudo".
    let mut command = 0;
    // The next word is glued onto the last token instead of starting a new one.
    let mut glue_next = false;
    let mut in_quote = false;
    // A sentence ended inside a name to delete: "dist slash. Make build".
    let mut last_name = false;
    let mut i = 0;
    while i < words.len() {
        // A new command starts at the beginning, after a separator or "sudo",
        // and after a sentence the model ended.
        if out
            .last()
            .is_none_or(|t| matches!(t.as_str(), "&&" | "||" | "|" | ";"))
        {
            command = out.len();
        }
        let acts = command + acting(&out[command..]);
        let program = out.get(acts).map_or("", String::as_str);
        let files = FILE_COMMANDS.contains(&program);
        // Where files are touched, a symbol the model typed is the word that
        // was said: "rm logs *" is "rm logs star".
        let w = match words[i].as_str() {
            "/" if glue_next || files && !is_place(program, &lower[i + 1..]) => "slash".into(),
            "*" if files => "star".into(),
            "~" if files => "tilde".into(),
            "-" if files => "dash".into(),
            word => word.to_ascii_lowercase(),
        };
        let next = words.get(i + 1).map(|n| n.to_ascii_lowercase());
        let two = |a: &str, b: &str| w == a && next.as_deref() == Some(b);
        let greater = |n: usize| matches!(&lower[n..], [a, b, ..] if a == "greater" && b == "than");
        // The words so far end in a name the command acts on.
        let named = !starts_argument(&out[acts..], acts == 0)
            && match &out[acts..] {
                [git, names @ ..] if git == "git" => names.iter().any(|t| t == "--"),
                [name, _, ..] => FILE_COMMANDS.contains(&name.as_str()),
                _ => false,
            };
        let quoted = in_quote;
        let sentence = i > 0 && closes[i - 1];
        let starts_command = command == out.len() && !w.starts_with('-') || sentence;
        // "Rm dash rf dist. Make build.": what follows the sentence is a
        // command, not another name to delete.
        let deletes = matches!(&out[acts..], [name, names @ ..]
            if matches!(name.as_str(), "clean" | "restore" | "rm" | "rmdir" | "trash")
                && names.iter().any(|t| !t.starts_with('-')));
        last_name |= sentence && deletes && glue_next;
        let closed = sentence && deletes || last_name;

        let dash = |w: &str| w == "minus" || spoken_dash(w);
        let dashes = match dash(&w) && next.as_deref().is_some_and(dash) {
            true => 2,
            false => usize::from(w == "dashdash"),
        };
        // What a dash here comes before: the letter in "dash capital c".
        let after_dash = &lower[i + 1 + usize::from(next.as_deref() == Some("capital"))..];
        let dash_glue = |joined: bool| match joined {
            // Nothing follows: "cd dash", "cat dash pipe sort".
            _ if word_ends(&lower[i + 1..]) => Glue::None,
            true => Glue::Both,
            false => Glue::Next,
        };
        let (original, literal) = raw[i];
        let closing = match in_quote && !literal {
            true => closing_quote(&lower[i..]),
            false => 0,
        };
        let (symbol, used, glue): (String, usize, Glue) = if literal || (in_quote && closing == 0) {
            // In a spoken quotation every word is what it says: a commit
            // message about a pipe is not a pipeline.
            (original.to_string(), 1, Glue::None)
        } else if closing > 0 {
            in_quote = false;
            ("\"".into(), closing, Glue::Previous)
        } else if let Some((flag, used)) = heard_long_flag(&lower[i..]) {
            (flag, used, Glue::None)
        } else if dashes > 0 {
            // "dash dash dot" and "dash dash dash dash watch": what no option
            // starts with is what a lone `--` comes before.
            let rest = &lower[i + dashes..];
            let alone = word_ends(rest)
                || rest[0].starts_with(['/', '.'])
                || matches!(rest[0].as_str(), "dot" | "slash" | "star" | "quote")
                // "kubectl exec web dash dash rm", but "docker run dash dash rm".
                || FILE_COMMANDS.contains(&rest[0].as_str())
                    && out[command..].iter().any(|t| t == "exec");
            (
                "--".into(),
                dashes,
                if alone { Glue::None } else { Glue::Next },
            )
        } else if (w == "dash" || w == "minus" || misheard_dash(&w))
            && out.last().is_some_and(|t| t.starts_with('-'))
            && !glue_next
        {
            // "force dez with dez lease": next to a flag, a misheard dash is
            // one too. Anywhere else it is the word it sounds like.
            let word = after_dash.first().map_or("", String::as_str);
            let joined = joins_option(&out[out.len() - 1], word);
            ("-".into(), 1, dash_glue(joined))
        } else if named && typed_hyphen(program, &w) {
            (words[i].clone(), 1, Glue::Previous)
        } else if w == "dash" || w == "minus" {
            // Right after it, "ssh prod rm dash rf" is an option and "git
            // checkout rm dash old" a name.
            let words = if acts + 1 == out.len() { command } else { acts };
            let joined = joins_name(&out[words..], words == 0, after_dash);
            ("-".into(), 1, dash_glue(joined))
        } else if two("and", "and") || two("ampersand", "ampersand") {
            ("&&".into(), 2, Glue::None)
        } else if two("greater", "greater") && greater(i + 1) {
            (">>".into(), 3, Glue::None)
        } else if greater(i) {
            // Said twice it adds to the file. One alone empties it first.
            match greater(i + 2) {
                true => (">>".into(), 4, Glue::None),
                false => (">".into(), 2, Glue::None),
            }
        } else if two("less", "than") {
            ("<".into(), 2, Glue::None)
        } else if two("dot", "dot") {
            // The model may type the rest: "dot dot /src".
            let path = lower.get(i + 2).is_some_and(|w| w.starts_with('/'));
            ("..".into(), 2, if path { Glue::Next } else { Glue::None })
        } else if two("dot", "slash") {
            ("./".into(), 2, Glue::Next)
        } else if spoken_pipe(&w) {
            match next.as_deref().is_some_and(spoken_pipe) {
                true => ("||".into(), 2, Glue::None),
                false => ("|".into(), 1, Glue::None),
            }
        } else if w == "semicolon" {
            (";".into(), 1, Glue::None)
        } else if w == "star" || w == "asterisk" || files && w.starts_with('*') {
            // "rm build star" is `build*`, "dist/ star" is `dist/*`, "star
            // star" is `**` and "star .log" is `*.log`. On its own the star
            // would take every file there is, so only "notes dot txt star dot
            // log" is read as two names.
            let extension = next.as_deref().is_some_and(|w| {
                w.strip_prefix('.')
                    .is_some_and(|w| w.starts_with(char::is_alphanumeric))
            });
            let typed = w.starts_with('*');
            let again = i > 0 && matches!(lower[i - 1].as_str(), "star" | "asterisk" | "*");
            let joined = match &out[acts..] {
                [.., last] if again && last.ends_with('*') => true,
                [_, .., last] if !last.starts_with('-') && last != "/" => {
                    let another =
                        extension || w.starts_with("*.") || starts_with_extension(&lower[i + 1..]);
                    last.ends_with(['/', '-']) || named && !(another && has_extension(last))
                }
                _ => false,
            };
            (
                if typed { words[i].clone() } else { "*".into() },
                1,
                match (joined, extension) {
                    (true, true) => Glue::Both,
                    (true, false) => Glue::Previous,
                    (false, true) => Glue::Next,
                    (false, false) => Glue::None,
                },
            )
        } else if w == "tilde" {
            let copy = named && ends_in_tilde(&out[acts], &lower[i + 1..]);
            (
                "~".into(),
                1,
                match copy {
                    true => Glue::Previous,
                    false if word_ends(&lower[i + 1..]) => Glue::None,
                    false => Glue::Next,
                },
            )
        } else if w == "dollar" {
            // "dollar sign home" too, but "echo dollar sign underscore in".
            let sign = next.as_deref() == Some("sign")
                && !word_ends(&lower[i + 2..])
                && lower[i + 2] != "underscore";
            let used = 1 + usize::from(sign);
            match curly_bracket(&lower[i + used..]) {
                0 => ("$".into(), used, Glue::Next),
                bracket => ("${".into(), used + bracket, Glue::Next),
            }
        } else if curly_bracket(&lower[i..]) > 0
            && out.last().is_some_and(|t| t.rfind("${") > t.rfind('}'))
        {
            ("}".into(), curly_bracket(&lower[i..]), Glue::Previous)
        } else if w.starts_with('/') && typed_path_goes_on(&out[acts..], named, &lower[i + 1..]) {
            let alone = w == "/";
            (
                words[i].clone(),
                1,
                if alone { Glue::Both } else { Glue::Previous },
            )
        } else if w == "slash" {
            (
                "/".into(),
                1,
                if starts_argument(&out[acts..], acts == 0) {
                    Glue::Next
                } else {
                    Glue::Both
                },
            )
        } else if w == "underscore" || w == "equals" || w == "colon" {
            let c = match w.as_str() {
                "underscore" => "_",
                "equals" => "=",
                _ => ":",
            };
            (c.into(), 1, Glue::Both)
        } else if w == "dot" {
            // "out dot txt" is one name; "find dot git" is a command and a
            // dotfile; "find dot dash name" and "add dot and and" are the
            // current directory. "tls 1 dot 2" and "sed dash i dot bak", the
            // ending of the copy it keeps, go on with an option.
            let has_next = !word_ends(&lower[i + 1..]);
            let last = out.last().map_or("", String::as_str);
            let decimal = last.ends_with(|c: char| c.is_ascii_digit())
                && next.as_deref().is_some_and(|n| number(n).is_some());
            let in_name = decimal
                || last.starts_with('-')
                    && last.ends_with('i')
                    && matches!(out[acts].as_str(), "sed" | "gsed" | "perl")
                || last.starts_with('-') && names_setting(&lower[i + 1..])
                || !starts_argument(&out[acts..], acts == 0);
            (
                ".".into(),
                1,
                match (has_next, in_name) {
                    (true, true) => Glue::Both,
                    (true, false) => Glue::Next,
                    (false, _) => Glue::None,
                },
            )
        } else if w == "quote" {
            in_quote = true;
            ("\"".into(), 1, Glue::Next)
        } else if w == "unquote" {
            ("\"".into(), 1, Glue::Previous)
        } else if w == "capital" && next.is_some() && !raw[i + 1].1 {
            i += 1;
            (words[i].to_ascii_uppercase(), 1, Glue::None)
        } else {
            // A plain word. After a single dash a spoken number is a digit and
            // a spoken letter is lowercase; after a dollar it is a variable.
            let prev = out.last().map(String::as_str).unwrap_or("");
            let word = if glue_next && prev == "-" {
                // `chmod -r 755 docs` would take away the right to read docs.
                let inside = w == "r" && out[acts] == "chmod" && next.as_deref().is_some_and(mode);
                match number(&w) {
                    Some(n) => n.to_string(),
                    None if inside => "R".into(),
                    None => w.clone(),
                }
            } else if glue_next && prev.ends_with('-') && !prev.starts_with('-') {
                // "app dash two" is `app-2`; "2024 dash 01" keeps its zero.
                match number(&w) {
                    Some(n) if w.starts_with(char::is_alphabetic) => n.to_string(),
                    _ => words[i].clone(),
                }
            } else if glue_next && in_variable(prev) {
                // The model may type the path after it: "dollar home/app".
                let end = words[i].find(|c: char| !c.is_alphanumeric() && c != '_');
                let (name, path) = words[i].split_at(end.unwrap_or(words[i].len()));
                name.to_ascii_uppercase() + path
            } else if out.last().is_some_and(|t| t == "git") && !glue_next {
                // A subcommand is lowercase ("Gid Push" is `git push`).
                match heard_git_subcommand(&w) {
                    Some(real) => real.to_string(),
                    None if GIT_SUBCOMMANDS.contains(&w.as_str()) || acts_anywhere(&w) => w.clone(),
                    None => words[i].clone(),
                }
            } else if starts_command && !glue_next {
                // After an option and before the first name a full stop is
                // only a pause: "Rm dash rf. App", "Rm. App".
                let pause = out.last().is_some_and(|t| t.starts_with('-'))
                    || matches!(&out[acts..], [name, ..] if FILE_COMMANDS.contains(&name.as_str()))
                        && starts_argument(&out[acts..], acts == 0);
                if closed || !pause {
                    command = out.len() + usize::from(w == "sudo");
                }
                // One capital can be the start of a sentence, two are a name.
                let name = words[i].split('=').next().unwrap_or("");
                let capitals = name.chars().filter(|c| c.is_uppercase()).count() > 1
                    && !name.contains(char::is_lowercase);
                if words[i].contains('/') || capitals && names_setting(&lower[i..]) {
                    words[i].clone()
                } else {
                    heard_command(&w, next.as_deref())
                        .map(str::to_string)
                        .unwrap_or_else(|| w.clone())
                }
            } else if !glue_next && acts_anywhere(&w) {
                // "ssh prod RM" is `ssh prod rm`.
                w.clone()
            } else {
                words[i].clone()
            };
            // The model typed the slash: "rm dash rf ./ build".
            let open = word.ends_with('/')
                && !closes[i]
                && matches!(
                    program,
                    "chmod" | "chown" | "clean" | "restore" | "rm" | "rmdir" | "trash"
                )
                && !word_ends(&lower[i + 1..])
                && lower[i + 1].starts_with(char::is_alphanumeric);
            (word, 1, if open { Glue::Next } else { Glue::None })
        };

        // An operator is no part of a name: "cd src slash and and ls".
        let operator =
            !quoted && matches!(symbol.as_str(), "&&" | "||" | "|" | ";" | ">" | ">>" | "<");
        let attach = !operator && (glue_next || matches!(glue, Glue::Both | Glue::Previous));
        match out.last_mut() {
            Some(last) if attach => last.push_str(&symbol),
            // The words of a quotation are one argument.
            Some(last) if quoted => {
                last.push(' ');
                last.push_str(&symbol);
            }
            Some(_) if closed && !operator && !symbol.starts_with('-') => {
                // `&&`: if "cd src" before it failed, nothing more is deleted.
                command = command.max(out.len()) + 1;
                out.push("&&".into());
                last_name = false;
                out.push(symbol);
            }
            _ => out.push(symbol),
        }
        last_name &= !operator;
        glue_next = matches!(glue, Glue::Both | Glue::Next);
        i += used;
    }
    out.join(" ")
}

/// An unsigned integer or a spoken number from zero to ninety-nine.
pub(crate) fn number(word: &str) -> Option<u32> {
    const ONES: [&str; 20] = [
        "zero",
        "one",
        "two",
        "three",
        "four",
        "five",
        "six",
        "seven",
        "eight",
        "nine",
        "ten",
        "eleven",
        "twelve",
        "thirteen",
        "fourteen",
        "fifteen",
        "sixteen",
        "seventeen",
        "eighteen",
        "nineteen",
    ];
    const TENS: [&str; 8] = [
        "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
    ];
    if let Ok(n) = word.parse::<u32>() {
        return Some(n);
    }
    if let Some(n) = ONES.iter().position(|o| *o == word) {
        return Some(n as u32);
    }
    let (tens, ones) = word.split_once('-').unwrap_or((word, ""));
    let t = TENS.iter().position(|t| *t == tens)? as u32 * 10 + 20;
    match ones {
        "" => Some(t),
        o => ONES[1..10]
            .iter()
            .position(|x| *x == o)
            .map(|n| t + n as u32 + 1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files() -> Vec<String> {
        [
            "README.md",
            "package.json",
            "src-tauri/src/app_state.rs",
            "src-tauri/src/hotkey_tap/macos.rs",
            "src-tauri/src/focus/macos.rs",
            "src-tauri/src/hotkey_tap/mod.rs",
            "src-tauri/src/focus/mod.rs",
            "src/settings-types.ts",
            "crates/keebye-core/src/session.rs",
            "Makefile",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect()
    }

    // -- targets ------------------------------------------------------------

    #[test]
    fn shells_agents_and_everything_else() {
        assert_eq!(target_for("zsh"), Target::Shell);
        assert_eq!(target_for("-zsh"), Target::Shell);
        assert_eq!(target_for("/bin/bash"), Target::Shell);
        // On Windows a Keebye terminal gives its kind, a program or a path.
        for shell in ["shell", "powershell", "pwsh", "cmd", "PowerShell.exe"] {
            assert_eq!(target_for(shell), Target::Shell, "{shell}");
        }
        assert_eq!(target_for(r"C:\Windows\System32\cmd.exe"), Target::Shell);
        assert_eq!(target_for("claude.exe"), Target::Agent);
        assert_eq!(target_for("claude"), Target::Agent);
        assert_eq!(target_for("codex"), Target::Agent);
        assert_eq!(target_for("vim"), Target::Other);
        assert_eq!(target_for("ssh"), Target::Other);
        assert_eq!(target_for(""), Target::Other);
        for agent in AGENT_CLIS {
            assert_eq!(
                target_for(agent.process),
                Target::Agent,
                "{}",
                agent.process
            );
        }
        assert!(agent_names().contains(&"Claude Code"));
        assert_eq!(agent_names().len(), AGENT_CLIS.len());
    }

    // -- file names -----------------------------------------------------------

    #[test]
    fn a_name_the_model_squashed_becomes_the_real_path() {
        // What Parakeet actually wrote for "open app state dot rs".
        assert_eq!(
            resolve_files(
                "Open appstate.rs and look at the session worker.",
                &files(),
                ""
            ),
            "Open src-tauri/src/app_state.rs and look at the session worker."
        );
    }

    #[test]
    fn spoken_dot_and_split_words_match_too() {
        assert_eq!(
            resolve_files("cat read me dot md", &files(), ""),
            "cat README.md"
        );
        assert_eq!(
            resolve_files("run the settings types.ts tests", &files(), ""),
            "run the src/settings-types.ts tests"
        );
    }

    #[test]
    fn an_extension_spelled_letter_by_letter_matches() {
        assert_eq!(
            resolve_files("open app state dot r s", &files(), "@"),
            "open @src-tauri/src/app_state.rs"
        );
        assert_eq!(
            resolve_files("open app underscore state dot r s please", &files(), "@"),
            "open @src-tauri/src/app_state.rs please"
        );
        assert_eq!(
            resolve_files("cat read me dot m d", &files(), ""),
            "cat README.md"
        );
    }

    #[test]
    fn agents_get_an_at_mention_and_keep_their_punctuation() {
        assert_eq!(
            resolve_files(
                "Look at session.rs, then update package.json.",
                &files(),
                "@"
            ),
            "Look at @crates/keebye-core/src/session.rs, then update @package.json."
        );
    }

    #[test]
    fn a_verb_before_a_file_name_is_not_swallowed_into_another_name() {
        let files: Vec<String> = [
            "src/user.ts",
            "src/api/deleteUser.ts",
            "src/api/createUser.ts",
            "src/api/resetUser.ts",
            "src/userSettings.ts",
            "utils.py",
            "tests/test_utils.py",
            "src/hotkey.rs",
            "src/custom_hotkey.rs",
        ]
        .map(String::from)
        .into();
        for text in [
            "Do not delete user.ts yet.",
            "Delete user dot ts because nobody uses it.",
            "Create user.ts from the template.",
            "Please test utils.py and fix the failing case.",
            "You can now delete user.ts.",
            "Don’t delete user.ts!",
            "Read it, delete user.ts, and stop.",
            // After these words any word is a verb.
            "Do not reset user.ts yet.",
            "Please don't reset user dot ts.",
            "Never reset user.ts, but you should reset user dot ts.",
        ] {
            assert_eq!(resolve_files(text, &files, "@"), text);
        }
        // Where no instruction can stand, the verb is part of the name.
        for (text, expected) in [
            (
                "Look at delete user dot ts.",
                "Look at @src/api/deleteUser.ts.",
            ),
            (
                "Open test utils dot py, then create user.ts.",
                "Open @tests/test_utils.py, then create user.ts.",
            ),
            (
                "Why does test utils dot py fail?",
                "Why does @tests/test_utils.py fail?",
            ),
            (
                "Do not change test utils dot py.",
                "Do not change @tests/test_utils.py.",
            ),
            (
                "Can you open user settings dot ts?",
                "Can you open @src/userSettings.ts?",
            ),
            (
                "You should not touch reset user dot ts.",
                "You should not touch @src/api/resetUser.ts.",
            ),
            (
                "Is it test utils dot py or user dot ts?",
                "Is it @tests/test_utils.py or @src/user.ts?",
            ),
            (
                "Test utils dot py is too long.",
                "@tests/test_utils.py is too long.",
            ),
            (
                "Uită-te la test utils dot py.",
                "Uită-te la @tests/test_utils.py.",
            ),
            (
                "Fix custom hotkey dot rs and hotkey dot rs.",
                "Fix @src/custom_hotkey.rs and @src/hotkey.rs.",
            ),
        ] {
            assert_eq!(resolve_files(text, &files, "@"), expected);
        }
        // Nothing to confuse it with, and no verb at a shell prompt.
        assert_eq!(
            resolve_files("Do not delete user dot ts yet.", &files[1..2], "@"),
            "Do not @src/api/deleteUser.ts yet."
        );
        assert_eq!(
            resolve_files("cat test utils dot py", &files, ""),
            "cat tests/test_utils.py"
        );
    }

    #[test]
    fn a_spoken_directory_selects_the_exact_checkout_path_in_an_agent() {
        let files = vec![
            "api/index.ts".into(),
            "web/index.ts".into(),
            "web/v2/PriceList.tsx".into(),
            "src/cache_entry.rs".into(),
        ];
        for (spoken, expected) in [
            (
                "Compare web slash index dot ts, not api slash index.ts.",
                "Compare @web/index.ts, not @api/index.ts.",
            ),
            (
                "Review Web slash v2 slash price list dot tsx!",
                "Review @web/v2/PriceList.tsx!",
            ),
            (
                "Read src slash cache underscore entry dot rs, then stop.",
                "Read @src/cache_entry.rs, then stop.",
            ),
        ] {
            assert_eq!(resolve_files(spoken, &files, "@"), expected);
        }
        assert_eq!(
            resolve_files("Review index dot ts", &files, "@"),
            "Review index.ts"
        );
    }

    #[test]
    fn a_missing_or_ambiguous_directory_never_mentions_some_other_file() {
        let files = vec![
            "settings.json".into(),
            "web/v2/PriceList.tsx".into(),
            "web/list.tsx".into(),
            "src/cache_entry.rs".into(),
            "src/CacheEntry.rs".into(),
            "src/bad name.py".into(),
            "bin/test.ts".into(),
        ];
        for spoken in [
            "Keep archive slash settings dot json.",
            "Do not touch web slash v3 slash price list dot tsx.",
            "Open v2 slash price list dot tsx.",
            "Read src slash cache entry dot rs.",
            "Check src slash bad name dot py.",
            "Do not change web slash extra list dot tsx.",
            "Skip archive slash temporary web slash list dot tsx.",
            "Keep archive dash web slash list dot tsx.",
            "Keep unknown slash a much longer temporary archive copy of list dot tsx.",
            "Leave bin slash test dot ts dot old alone.",
            "Keep `bin slash test.ts` exactly.",
            "Keep “bin slash test dot ts” exactly.",
            "Keep @bin/test.ts exactly.",
            "Use --bin slash test dot ts.",
            "Read bin slash\n  test dot ts.",
        ] {
            assert_eq!(resolve_files(spoken, &files, "@"), spoken, "{spoken}");
        }
    }

    #[test]
    fn executable_paths_keep_their_case_when_they_start_a_command() {
        for line in [
            "./RunV2 --NOTIFY=no",
            "../tools/CheckABI --version",
            "~/Apps/TestClient --no-cache",
            "/opt/Team/runTask --release",
            "git status && ./DeployAPI --dry-run",
        ] {
            assert_eq!(spoken_shell(line), line);
        }
        assert_eq!(
            spoken_shell("Cargo test dash dash workspace."),
            "cargo test --workspace"
        );
    }

    #[test]
    fn prose_without_a_file_name_keeps_spacing_between_lines() {
        let prompt = "Check the last two commits.\n  Then add a test.";
        assert_eq!(resolve_files(prompt, &files(), "@"), prompt);
    }

    #[test]
    fn explicit_paths_addresses_and_mentions_are_not_spoken_file_names() {
        let files = vec![
            "lib/tmp-session.rs".into(),
            "public/example.com".into(),
            "lib/session.rs".into(),
            "lib/sessionrs.rs".into(),
            "dist/aexample.com".into(),
        ];
        for text in [
            "Review /tmp/session.rs, then ./session.rs",
            "Review @session.rs",
            "Review session\n  dot rs",
            "Open https://example.com",
            "Email a@example.com",
            "Explain `cat session.rs --help`",
            "Explain `session.rs`",
            "Keep --session.rs",
        ] {
            assert_eq!(resolve_files(text, &files, "@"), text);
        }
        assert_eq!(
            resolve_files("Line one.\n  Fix  session.rs,\tthen test.", &files, "@"),
            "Line one.\n  Fix  @lib/session.rs,\tthen test."
        );
        assert_eq!(
            resolve_files("Compare @session.rs with session dot rs", &files, "@"),
            "Compare @session.rs with @lib/session.rs"
        );
    }

    #[test]
    fn quoted_arguments_and_messages_do_not_resolve_file_names() {
        let ctx = Context {
            target: Target::Shell,
            files: vec![
                "user files/app_state_data_report.csv".into(),
                "data/report.csv".into(),
            ],
        };
        for (spoken, expected) in [
            (
                "cat quote app state data report dot csv unquote",
                r#"cat "app state data report dot csv""#,
            ),
            (
                "git commit dash m quote update report.csv unquote",
                r#"git commit -m "update report.csv""#,
            ),
            (
                "cat app state data report dot csv",
                "cat 'user files/app_state_data_report.csv'",
            ),
            (
                "grep quote update report.csv unquote report.csv",
                r#"grep "update report.csv" data/report.csv"#,
            ),
            (
                r#"grep "keep  pipe report.csv" report.csv"#,
                r#"grep "keep  pipe report.csv" data/report.csv"#,
            ),
            (
                "cat 'user files/app_state_data_report.csv' report.csv",
                "cat 'user files/app_state_data_report.csv' data/report.csv",
            ),
            (
                "grep `echo  pipe report.csv` report.csv",
                "grep `echo  pipe report.csv` data/report.csv",
            ),
            (
                "grep quote don't change, report.csv! unquote ./report.csv",
                r#"grep "don't change, report.csv!" ./report.csv"#,
            ),
        ] {
            assert_eq!(apply(spoken, &ctx), (expected.into(), false), "{spoken}");
        }
    }

    #[test]
    fn a_leading_apostrophe_is_not_an_opening_quotation_mark() {
        let path = "@crates/keebye-core/src/session.rs";
        for text in [
            "It fails 'cause session.rs is broken.",
            "Back in the '90s session.rs didn't exist.",
            "Get ‘em from session.rs, don’t wait.",
            "Get 'em out of session.rs 'til Monday.",
        ] {
            assert_eq!(
                resolve_files(text, &files(), "@"),
                text.replace("session.rs", path)
            );
        }
        // With a closing mark still to come it is a quotation.
        for text in [
            "Print 'session.rs is broken' and stop.",
            "He wrote 'don't touch session.rs' there.",
            "Say ‘look at session.rs’ again.",
        ] {
            assert_eq!(resolve_files(text, &files(), "@"), text);
        }
    }

    #[test]
    fn agent_mentions_remain_available_outside_literal_spans() {
        let agent = Context {
            target: Target::Agent,
            files: vec!["data/report.csv".into()],
        };
        for literal in [
            r#""don't edit report.csv""#,
            "'that's report.csv'",
            "“leave report.csv alone”",
            "‘don’t change report.csv’",
            "«keep report.csv»",
            r#"("update report.csv")"#,
            r#"--message="say \"hello\" report.csv""#,
            r#""https://example.com and report.csv here""#,
            r#""visit https://example.com""#,
            "`echo \"report.csv`",
            "./tmp/report.csv",
            "@data/report.csv",
        ] {
            let prompt = format!("Don't change {literal}, then review report.csv");
            let expected = format!("Don't change {literal}, then review @data/report.csv");
            assert_eq!(apply(&prompt, &agent), (expected, true), "{literal}");
        }
        let unfinished = r#"Keep "report.csv and report.csv"#;
        assert_eq!(apply(unfinished, &agent).0, unfinished);
    }

    #[test]
    fn resolved_shell_paths_never_start_with_an_option_marker() {
        let files = vec!["-report.csv".into(), "-data/log.txt".into()];
        assert_eq!(
            resolve_files("cat report.csv", &files, ""),
            "cat ./-report.csv"
        );
        assert_eq!(
            resolve_files("cat log.txt", &files, ""),
            "cat ./-data/log.txt"
        );
    }

    #[test]
    fn a_name_in_several_folders_is_spelled_right_but_not_guessed() {
        assert_eq!(
            resolve_files("open mac os.rs", &files(), "@"),
            "open macos.rs"
        );
    }

    #[test]
    fn words_without_a_spoken_extension_are_never_touched() {
        let text = "read me the session notes and make file changes";
        assert_eq!(resolve_files(text, &files(), ""), text);
    }

    #[test]
    fn unknown_files_and_empty_listings_pass_through() {
        assert_eq!(
            resolve_files("open nothing.rs", &files(), ""),
            "open nothing.rs"
        );
        assert_eq!(
            resolve_files("open appstate.rs", &[], ""),
            "open appstate.rs"
        );
    }

    #[test]
    fn a_match_never_spans_a_clause_boundary() {
        assert_eq!(
            resolve_files("that is the app, state.rs is gone", &files(), ""),
            "that is the app, state.rs is gone"
        );
    }

    // -- spoken shell -------------------------------------------------------

    #[test]
    fn long_flags_and_their_hyphens() {
        // Verbatim Parakeet output for the spoken command.
        assert_eq!(
            spoken_shell("Git push dash dash force dash with dash lease"),
            "git push --force-with-lease"
        );
        assert_eq!(
            spoken_shell("npm install dash dash save dash dev vitest"),
            "npm install --save-dev vitest"
        );
    }

    #[test]
    fn short_flags_numbers_and_pipes() {
        assert_eq!(
            spoken_shell("Cargo test dash dash workspace pipe tail dash twenty"),
            "cargo test --workspace | tail -20"
        );
        assert_eq!(spoken_shell("Grep dash R n todo"), "grep -r n todo");
        assert_eq!(spoken_shell("ls dash capital r"), "ls -R");
    }

    #[test]
    fn quotes_wrap_what_is_between_them() {
        assert_eq!(
            spoken_shell("Git commit dash m quote fix the hot tap unquote."),
            "git commit -m \"fix the hot tap\""
        );
        for (spoken, command) in [
            (
                "Git commit dash m quote fix the bug end quote.",
                "git commit -m \"fix the bug\"",
            ),
            (
                "git commit dash m quote fix the bug close quote and and git push",
                "git commit -m \"fix the bug\" && git push",
            ),
            (
                "git commit dash m quote fix the bug quote",
                "git commit -m \"fix the bug\"",
            ),
            (
                "grep quote foo quote notes dot txt pipe grep quote bar quote",
                "grep \"foo\" notes.txt | grep \"bar\"",
            ),
            (
                "grep quote foo end quote a dot txt pipe grep quote bar end quote",
                "grep \"foo\" a.txt | grep \"bar\"",
            ),
            ("echo quote quote", "echo \"\""),
            // The same words belong to the message when it is closed later.
            (
                "git commit dash m quote add quote marks unquote",
                "git commit -m \"add quote marks\"",
            ),
            (
                "git commit dash m quote add quote marks end quote",
                "git commit -m \"add quote marks\"",
            ),
            (
                "git commit dash m quote style the end quote and close quote unquote",
                "git commit -m \"style the end quote and close quote\"",
            ),
        ] {
            assert_eq!(spoken_shell(spoken), command, "{spoken}");
        }
    }

    #[test]
    fn paths_home_and_chaining() {
        assert_eq!(
            spoken_shell("Cd tilde slash keebye and and npm run build"),
            "cd ~/keebye && npm run build"
        );
        assert_eq!(
            spoken_shell("ls dash l source dash tauri slash source"),
            "ls -l source-tauri/source"
        );
        assert_eq!(spoken_shell("cd dot dot"), "cd ..");
        assert_eq!(spoken_shell("dot slash run dot sh"), "./run.sh");
        assert_eq!(
            spoken_shell("find dot dash name notes"),
            "find . -name notes"
        );
        assert_eq!(spoken_shell("ls dot git"), "ls .git");
    }

    #[test]
    fn a_dot_before_an_operator_is_this_folder() {
        for (spoken, command) in [
            (
                "git add dot and and git commit dash m quote wip unquote",
                "git add . && git commit -m \"wip\"",
            ),
            ("du dash sh dot pipe sort", "du -sh . | sort"),
            ("du dash sh dot | sort", "du -sh . | sort"),
            ("git add dot semicolon git status", "git add . ; git status"),
            ("ls dot greater than out dot txt", "ls . > out.txt"),
            ("cp dash r dot tilde slash backup", "cp -r . ~/backup"),
            ("git add dot dash dash patch", "git add . --patch"),
            // The same words can still be the rest of a name, and a path the
            // model typed is the rest of this one.
            ("cat style dot less", "cat style.less"),
            ("dot /run.sh", "./run.sh"),
            ("rm dash rf dot /build", "rm -rf ./build"),
            ("git diff main dot .dev", "git diff main..dev"),
            ("cp dash r dot ../backup", "cp -r . ../backup"),
            ("rm dash rf dot dot /old", "rm -rf ../old"),
            ("rm star dot log and and ls", "rm *.log && ls"),
        ] {
            assert_eq!(spoken_shell(spoken), command, "{spoken}");
        }
    }

    #[test]
    fn a_hyphen_in_a_name_never_becomes_an_option() {
        for (spoken, command) in [
            // Read as an option, each of these acts on another file.
            (
                "rm dash rf tilde slash code slash app dash old",
                "rm -rf ~/code/app-old",
            ),
            (
                "rm dash rf tilde slash code slash app dash v2",
                "rm -rf ~/code/app-v2",
            ),
            ("rm dash rf build dash 2", "rm -rf build-2"),
            ("rm dash rf build dash two", "rm -rf build-2"),
            ("rm dash rf web dash ui", "rm -rf web-ui"),
            ("rm dash rf my dash app dash old", "rm -rf my-app-old"),
            ("rm dash rf star dash old", "rm -rf *-old"),
            ("rm app dot log dash old", "rm app.log-old"),
            ("Rm dash rf. App dash 2.", "rm -rf app-2"),
            ("Sudo RM dash RF build dash 2", "sudo rm -rf build-2"),
            (
                "sudo rm dash rf slash opt slash keebye dash old",
                "sudo rm -rf /opt/keebye-old",
            ),
            (
                "cd app and and rm dash rf dist slash old dash site",
                "cd app && rm -rf dist/old-site",
            ),
            ("mv a dash b dot dot slash c", "mv a-b ../c"),
            (
                "rm dash rf quote my app unquote dash old",
                "rm -rf \"my app\"-old",
            ),
            // Paths, addresses and branches.
            (
                "cd tilde slash code slash geek dash bye",
                "cd ~/code/geek-bye",
            ),
            (
                "cat docs slash local dash cleanup dot md",
                "cat docs/local-cleanup.md",
            ),
            ("open report dash 2024 dot pdf", "open report-2024.pdf"),
            (
                "dot slash scripts slash run dash all dot sh",
                "./scripts/run-all.sh",
            ),
            (
                "git clone git@github.com:org/my dash repo dot git",
                "git clone git@github.com:org/my-repo.git",
            ),
            (
                "docker pull node colon 20 dot 1 dash alpine",
                "docker pull node:20.1-alpine",
            ),
            (
                "git checkout feature slash login dash page",
                "git checkout feature/login-page",
            ),
            (
                "git push dash dash force dash with dash lease origin feature slash x dash y",
                "git push --force-with-lease origin feature/x-y",
            ),
            (
                "git checkout dash b fix slash issue dash 42",
                "git checkout -b fix/issue-42",
            ),
            (
                "git push origin release dash 2 dot 0",
                "git push origin release-2.0",
            ),
            ("npm run test dash ci", "npm run test-ci"),
            ("sudo apt dash get install jq", "sudo apt-get install jq"),
        ] {
            assert_eq!(spoken_shell(spoken), command, "{spoken}");
        }
    }

    #[test]
    fn a_file_command_acts_on_its_names_whoever_runs_it() {
        for (spoken, command) in [
            (
                "sudo dash u www rm dash rf slash var slash www slash example dot com dash old",
                "sudo -u www rm -rf /var/www/example.com-old",
            ),
            (
                "Sudo dash capital E RM dash RF slash srv slash postgres dash 14 slash star.",
                "sudo -E rm -rf /srv/postgres-14/*",
            ),
            (
                "ssh prod rm dash rf release dash 2 slash star",
                "ssh prod rm -rf release-2/*",
            ),
            (
                "ssh prod rm slash tmp slash plan dash b slash star",
                "ssh prod rm /tmp/plan-b/*",
            ),
            (
                "time rm dash rfv node underscore modules dash 2",
                "time rm -rfv node_modules-2",
            ),
            (
                "ls pipe xargs rm dash rf app dash 2 slash star",
                "ls | xargs rm -rf app-2/*",
            ),
            (
                "docker exec web rm dash rf cache dash 2 slash star",
                "docker exec web rm -rf cache-2/*",
            ),
            (
                "kubectl exec web dash dash rm dash rf cache dash 2 slash star",
                "kubectl exec web -- rm -rf cache-2/*",
            ),
            (
                "find dot dash type d dash exec rm dash rf app dash 2 slash star",
                "find . -type d -exec rm -rf app-2/*",
            ),
            (
                "ssh prod mv app dash new slash star app dash 2",
                "ssh prod mv app-new/* app-2",
            ),
            (
                "sudo dash u root chmod dash r 755 slash srv slash app dash 2",
                "sudo -u root chmod -R 755 /srv/app-2",
            ),
            (
                "sudo dash u root chown dash capital r me slash srv slash app dash 2",
                "sudo -u root chown -R me /srv/app-2",
            ),
            ("git rm dash r app dash 2", "git rm -r app-2"),
            ("git rm dot env", "git rm .env"),
            ("git mv app dash 2 app dash 3", "git mv app-2 app-3"),
            ("docker rm dash f web dash 1", "docker rm -f web-1"),
            ("docker rm web dash f", "docker rm web -f"),
            // In a name, a package command or a message it is only a word.
            (
                "git checkout rm dash unused dash code",
                "git checkout rm-unused-code",
            ),
            ("cat trash slash my dash notes", "cat trash/my-notes"),
            ("rm dash rf touch slash old", "rm -rf touch/old"),
            ("rm dash rf mv slash old", "rm -rf mv/old"),
            ("npm rm react dash g", "npm rm react -g"),
            ("cargo rm serde dash p app", "cargo rm serde -p app"),
            (
                "find dot dash name trash dash type d dash delete",
                "find . -name trash -type d -delete",
            ),
            (
                "git commit dash m quote please rm old files unquote dash a",
                "git commit -m \"please rm old files\" -a",
            ),
            ("grep dash n rm notes dot txt", "grep -n rm notes.txt"),
        ] {
            assert_eq!(spoken_shell(spoken), command, "{spoken}");
        }
    }

    #[test]
    fn a_letter_after_a_name_is_an_option_only_where_the_name_ends() {
        for (spoken, command) in [
            ("rm app dash r slash star", "rm app-r/*"),
            ("rm photo dash r dot jpg", "rm photo-r.jpg"),
            ("rm photo dash capital r dot jpg", "rm photo-R.jpg"),
            ("rm app dash f star", "rm app-f*"),
            ("rm plan dash i underscore old", "rm plan-i_old"),
            ("rm app dash v dash 2", "rm app-v-2"),
            ("rm app dash r dash f slash star", "rm app-r-f/*"),
            ("chmod 644 app dash r slash etc", "chmod 644 app-r/etc"),
            // No option of this command.
            ("rm app dash n", "rm app-n"),
            ("mv app dash r app dash s", "mv app-r app-s"),
            // As it was said.
            ("rm build dash r dash f", "rm build -r -f"),
            ("cp src dash r dest", "cp src -r dest"),
            ("mkdir src slash new dash p", "mkdir src/new -p"),
            (
                "chmod 755 dash capital r slash usr slash local",
                "chmod 755 -R /usr/local",
            ),
            ("chown me dash capital r star", "chown me -R *"),
        ] {
            assert_eq!(spoken_shell(spoken), command, "{spoken}");
        }
    }

    #[test]
    fn a_variable_is_upper_case_up_to_its_end() {
        for (spoken, command) in [
            // `$BUILD_dir` does not exist, and what is left is `/*`.
            (
                "rm dash rf dollar build underscore dir slash star",
                "rm -rf $BUILD_DIR/*",
            ),
            (
                "rm dash rf $BUILD underscore dir slash star",
                "rm -rf $BUILD_DIR/*",
            ),
            (
                "cd dollar home slash my underscore app",
                "cd $HOME/my_app",
            ),
            ("cd dollar home/my_app", "cd $HOME/my_app"),
            ("echo dollar 1 underscore old", "echo $1_old"),
            ("rm dash rf dollar sign home slash old", "rm -rf $HOME/old"),
            // In curly brackets.
            (
                "rm dash rf dollar left curly bracket build underscore dir right curly bracket slash star",
                "rm -rf ${BUILD_DIR}/*",
            ),
            (
                "rm dash rf dollar open curly app close curly underscore old",
                "rm -rf ${APP}_old",
            ),
            ("echo dollar curly home curly pipe sort", "echo ${HOME} | sort"),
            ("echo dollar left curly", "echo ${"),
            ("echo dollar left", "echo $LEFT"),
        ] {
            assert_eq!(spoken_shell(spoken), command, "{spoken}");
        }
    }

    /// A star, a tilde or a variable is no letter of a name, so such a word is
    /// not the file that has the same letters.
    #[test]
    fn a_pattern_or_a_copy_is_never_replaced_by_the_real_file() {
        let shell = Context {
            target: Target::Shell,
            files: [
                "notes.txt",
                "logs/app.log",
                ".env",
                "src/user.json",
                "name.txt",
            ]
            .map(str::to_string)
            .to_vec(),
        };
        for (said, command) in [
            ("rm notes dot txt tilde", "rm notes.txt~"),
            ("rm dash f app dash star dot log", "rm -f app-*.log"),
            ("rm app dot log star", "rm app.log*"),
            ("rm star dot env", "rm *.env"),
            ("rm user star dot json", "rm user*.json"),
            ("rm dollar name dot txt", "rm $NAME.txt"),
            ("rm notes dot txt", "rm notes.txt"),
            ("rm app dot log", "rm logs/app.log"),
        ] {
            assert_eq!(apply(said, &shell).0, command, "{said:?}");
        }
    }

    #[test]
    fn a_star_or_a_tilde_goes_on_with_the_name_before_it() {
        for (spoken, command) in [
            (
                "rm dash rf star star slash node underscore modules",
                "rm -rf **/node_modules",
            ),
            ("rm logs star dot gz", "rm logs*.gz"),
            ("mv app star dot dot slash backup", "mv app* ../backup"),
            (
                "rm dash rf quote my folder end quote star",
                "rm -rf \"my folder\"*",
            ),
            ("rm dash rf dollar curly app curly star", "rm -rf ${APP}*"),
            ("rm dash rf dot dot star", "rm -rf ..*"),
            ("trash build star", "trash build*"),
            ("cp config star backup", "cp config* backup"),
            ("chmod dash x build star", "chmod -x build*"),
            ("chown me app star", "chown me app*"),
            // The copies an editor leaves, not the home folder.
            ("rm dash rf star tilde", "rm -rf *~"),
            ("rm dash rf build tilde", "rm -rf build~"),
            ("rm app dash r tilde", "rm app-r~"),
            (
                "mv notes dot txt tilde notes dot txt",
                "mv notes.txt~ notes.txt",
            ),
            // A name of its own.
            ("chmod 755 star", "chmod 755 *"),
            ("chmod go dash w star dot log", "chmod go-w *.log"),
            ("sudo dash u www trash star", "sudo -u www trash *"),
            ("mv star tilde", "mv * ~"),
            ("cp star tilde slash backup", "cp * ~/backup"),
            (
                "rm notes dot txt tilde slash old dot txt",
                "rm notes.txt ~/old.txt",
            ),
            ("git add src star", "git add src *"),
        ] {
            assert_eq!(spoken_shell(spoken), command, "{spoken}");
        }
    }

    #[test]
    fn git_throws_away_only_what_was_said() {
        for (spoken, command) in [
            // `-2` is an option of "git restore" that drops the changes.
            ("git restore app dash 2", "git restore app-2"),
            (
                "git restore dash dash staged app star",
                "git restore --staged app*",
            ),
            ("git clean dash fd build star", "git clean -fd build*"),
            (
                "sudo git clean dash fd plan dash b slash star",
                "sudo git clean -fd plan-b/*",
            ),
            (
                "git checkout dash dash dot slash app star",
                "git checkout -- ./app*",
            ),
            (
                "git checkout dash dash dot slash plan dash b",
                "git checkout -- ./plan-b",
            ),
            (
                "git reset dash dash hard release dash 2",
                "git reset --hard release-2",
            ),
            // As it was said.
            ("git restore dot env", "git restore .env"),
            ("git restore star", "git restore *"),
            ("git restore src dash p", "git restore src -p"),
            ("git clean src dash fd", "git clean src -fd"),
            ("git checkout main star dot md", "git checkout main *.md"),
            ("git checkout main dash f", "git checkout main -f"),
            ("make clean dash j 4", "make clean -j 4"),
        ] {
            assert_eq!(spoken_shell(spoken), command, "{spoken}");
        }
    }

    #[test]
    fn a_sentence_after_a_name_is_not_deleted_with_it() {
        for (spoken, command) in [
            ("Rm dash rf dist. Make build.", "rm -rf dist && make build"),
            (
                "Sudo rm dash rf dist. Sudo make install.",
                "sudo rm -rf dist && sudo make install",
            ),
            (
                "ssh prod rm dash rf app. Dot slash deploy dot sh.",
                "ssh prod rm -rf app && ./deploy.sh",
            ),
            ("Rm build dash rf. Make dist.", "rm build -rf && make dist"),
            (
                "Git clean dash fd dist. Make build.",
                "git clean -fd dist && make build",
            ),
            (
                "Rm dash rf quote my folder unquote. Rm app dash 2.",
                "rm -rf \"my folder\" && rm app-2",
            ),
            // A pause in the name or a new sentence: one name more at most.
            ("Rm dash rf src slash. App dash 2.", "rm -rf src/App-2"),
            (
                "Rm dash rf dist slash. Npm run build.",
                "rm -rf dist/Npm && run build",
            ),
            // The name or the command goes on.
            ("Rm dash rf dist. Slash build.", "rm -rf dist/build"),
            ("Rm dash rf app. Dash 2 docs.", "rm -rf app-2 docs"),
            ("Rm dash. Rf app dash 2 docs.", "rm -rf app-2 docs"),
            ("Rm dash rf dist. Dash 2.", "rm -rf dist-2"),
            ("Rm dash rf dist. Star.", "rm -rf dist*"),
            ("Rm build. Dash rf.", "rm build -rf"),
            (
                "Rm dash rf dist. And and npm run build.",
                "rm -rf dist && npm run build",
            ),
            // A second delete runs only where "cd" went.
            (
                "Cd src. Rm dash rf dist. Rm dash rf logs.",
                "cd src rm -rf dist && rm -rf logs",
            ),
            (
                "Rm dash rf build; npm run build.",
                "rm -rf build && npm run build",
            ),
            // Before the first name it is only a pause.
            ("Rm. Build dash 2.", "rm build-2"),
            ("Git restore. App dash 2.", "git restore app-2"),
            ("Chmod 755. App dash 2.", "chmod 755 app-2"),
            // Any other command may be spoken with pauses.
            ("Npm run. Build.", "npm run build"),
            ("Cp a dot txt. B dot txt.", "cp a.txt b.txt"),
        ] {
            assert_eq!(spoken_shell(spoken), command, "{spoken}");
        }
    }

    #[test]
    fn a_symbol_the_model_typed_goes_on_with_the_name() {
        for (spoken, command) in [
            ("rm dash rf dollar home /old", "rm -rf $HOME/old"),
            ("rm -rf ${HOME} /old", "rm -rf ${HOME}/old"),
            (
                "find dollar home /old dash delete",
                "find $HOME/old -delete",
            ),
            ("mv dollar home /old /tmp", "mv $HOME/old /tmp"),
            ("mv src /app dash 2 backup", "mv src/app-2 backup"),
            ("mv src /app -2 backup", "mv src/app-2 backup"),
            ("rm app dash r /logs", "rm app-r/logs"),
            ("echo hello greater than logs /app", "echo hello > logs/app"),
            (
                "mv dollar home /old dollar home /new",
                "mv $HOME/old $HOME/new",
            ),
            ("chown dash capital r me ~ /code", "chown -R me ~/code"),
            ("rm -rf . /build", "rm -rf ./build"),
            ("rm -rf ./ build", "rm -rf ./build"),
            ("rm dash rf tilde / code", "rm -rf ~/code"),
            ("sudo rm -rf / var / www", "sudo rm -rf /var/www"),
            ("rm dash rf dist /old", "rm -rf dist/old"),
            ("rm dash rf dist / star", "rm -rf dist/*"),
            ("rm dash rf logs *", "rm -rf logs*"),
            ("rm * .log", "rm *.log"),
            ("rm -rf build ~", "rm -rf build~"),
            ("rm dash rf app - old", "rm -rf app-old"),
            ("rm dash rf app -2", "rm -rf app-2"),
            // A name, a place or an option of its own.
            ("rm -rf /", "rm -rf /"),
            ("rm -rf dist ./old ~/old", "rm -rf dist ./old ~/old"),
            ("rm notes.txt *.log", "rm notes.txt *.log"),
            ("rm build -rf", "rm build -rf"),
            ("rm dist/ -rf", "rm dist/ -rf"),
            ("mv ./a.txt /tmp", "mv ./a.txt /tmp"),
            ("mv a.txt b.txt /tmp", "mv a.txt b.txt /tmp"),
            ("mv a.txt /tmp dash f", "mv a.txt /tmp -f"),
            ("mv a.txt ~", "mv a.txt ~"),
            ("cp dollar file /tmp", "cp $FILE /tmp"),
            ("cp -r . /backup", "cp -r . /backup"),
            ("cp -r src/ backup", "cp -r src/ backup"),
            ("chmod 755 /srv", "chmod 755 /srv"),
            ("grep -r foo /etc", "grep -r foo /etc"),
        ] {
            assert_eq!(spoken_shell(spoken), command, "{spoken}");
        }
    }

    #[test]
    fn a_star_after_a_name_never_deletes_everything() {
        for (spoken, command) in [
            ("rm dash rf build star", "rm -rf build*"),
            (
                "rm tilde slash downloads slash old star",
                "rm ~/downloads/old*",
            ),
            ("mv log star archive", "mv log* archive"),
            // Said on its own, or as the start of a name, it still is one.
            ("rm dash rf star", "rm -rf *"),
            ("rm dash rf build slash star", "rm -rf build/*"),
            ("rm star dot log star dot tmp", "rm *.log *.tmp"),
            ("rm notes dot txt star dot log", "rm notes.txt *.log"),
            ("ls src star", "ls src *"),
            // The model typed the rest of the name.
            ("rm star .log", "rm *.log"),
            ("rm dash rf dist/ star", "rm -rf dist/*"),
            ("rm dash rf ~/tmp/ star dot zip", "rm -rf ~/tmp/*.zip"),
            ("rm app- star .log", "rm app-*.log"),
            ("cp star ../backup", "cp * ../backup"),
            ("ls / star", "ls / *"),
        ] {
            assert_eq!(spoken_shell(spoken), command, "{spoken}");
        }
    }

    #[test]
    fn dash_r_before_a_mode_changes_everything_inside() {
        for (spoken, command) in [
            (
                "chmod dash R 755 slash usr slash local slash bin",
                "chmod -R 755 /usr/local/bin",
            ),
            ("sudo chmod dash r 644 docs", "sudo chmod -R 644 docs"),
            ("chmod dash r u+w docs", "chmod -R u+w docs"),
            // Without a mode after it, it is the mode.
            ("chmod dash r notes dot txt", "chmod -r notes.txt"),
            ("cp dash r 2024 old", "cp -r 2024 old"),
        ] {
            assert_eq!(spoken_shell(spoken), command, "{spoken}");
        }
    }

    #[test]
    fn long_and_whole_word_options_are_said_as_they_are_written() {
        for (spoken, command) in [
            (
                "rsync dash a dash dash no dash o dash dash no dash g src tilde slash backup",
                "rsync -a --no-o --no-g src ~/backup",
            ),
            (
                "gcloud list dash dash zone equals us dash central1 dash a",
                "gcloud list --zone=us-central1-a",
            ),
            (
                "less dash dash quit dash if dash one dash screen notes dot txt",
                "less --quit-if-one-screen notes.txt",
            ),
            (
                "clang dash fno dash exceptions dash o app main dot cpp",
                "clang -fno-exceptions -o app main.cpp",
            ),
            (
                "java dash jar app dot jar dash dash server dot port equals 8081",
                "java -jar app.jar --server.port=8081",
            ),
            (
                "node dash dash env dash file dot env server dot js",
                "node --env-file .env server.js",
            ),
            (
                "openssl s underscore client dash connect localhost colon 443 dash servername app",
                "openssl s_client -connect localhost:443 -servername app",
            ),
            (
                "lipo dash create build slash a build slash b dash output app",
                "lipo -create build/a build/b -output app",
            ),
            (
                "ifconfig en0 inet 192 dot 0 dot 2 dot 45 dash alias",
                "ifconfig en0 inet 192.0.2.45 -alias",
            ),
            (
                "curl localhost colon 3000 slash users dash ssl",
                "curl localhost:3000/users -ssl",
            ),
            ("pytest tests slash unit dash xvs", "pytest tests/unit -xvs"),
            (
                "terraform apply prod dot tfplan dash auto dash approve",
                "terraform apply prod.tfplan -auto-approve",
            ),
            (
                "go test dot slash pkg dash failfast",
                "go test ./pkg -failfast",
            ),
            ("cat old slash x dash y dot txt", "cat old/x-y.txt"),
            ("diff a dot txt dot slash x dash y", "diff a.txt ./x -y"),
            (
                "defaults write com dot apple dot dock autohide dash delay dash float 0",
                "defaults write com.apple.dock autohide-delay -float 0",
            ),
            (
                "mvn test dash pl my underscore app dash dtest=login",
                "mvn test -pl my_app -dtest=login",
            ),
            // A dash that nothing follows is one of its own.
            ("diff known underscore hosts dash", "diff known_hosts -"),
            (
                "git checkout dash and and git pull",
                "git checkout - && git pull",
            ),
            (
                "docker run node colon 20 dash alpine",
                "docker run node:20-alpine",
            ),
        ] {
            assert_eq!(spoken_shell(spoken), command, "{spoken}");
        }
    }

    #[test]
    fn an_option_after_a_name_stays_an_option() {
        for (spoken, command) in [
            ("git push origin main dash f", "git push origin main -f"),
            (
                "git push origin feature slash login dash f",
                "git push origin feature/login -f",
            ),
            ("git log main dash 5", "git log main -5"),
            (
                "git diff origin slash main minus minus stat",
                "git diff origin/main --stat",
            ),
            ("rm build dash rf", "rm build -rf"),
            ("chmod 755 dash capital r dist", "chmod 755 -R dist"),
            ("cp dash r dot dash v", "cp -r . -v"),
            (
                "sudo chmod dash capital r 755 slash usr slash local slash bin",
                "sudo chmod -R 755 /usr/local/bin",
            ),
            (
                "tar dash xzf a dot tar dot gz dash capital c slash tmp",
                "tar -xzf a.tar.gz -C /tmp",
            ),
            ("ls tilde slash code dash lah", "ls ~/code -lah"),
            ("ls tilde slash code dash lat", "ls ~/code -lat"),
            ("ls src dash la", "ls src -la"),
            (
                "rsync tilde slash a tilde slash b dash avz",
                "rsync ~/a ~/b -avz",
            ),
            (
                "find src dash tauri dash name star dot rs",
                "find src-tauri -name *.rs",
            ),
            (
                "find dot dash name star dot log dash delete",
                "find . -name *.log -delete",
            ),
            (
                "go test dot slash pkg dash run TestX",
                "go test ./pkg -run TestX",
            ),
            (
                "ffmpeg dash i in dot mp4 dash vcodec copy out dot mp4",
                "ffmpeg -i in.mp4 -vcodec copy out.mp4",
            ),
            ("ps aux pipe grep dash rni node", "ps aux | grep -rni node"),
            ("cd src and and cd dash", "cd src && cd -"),
        ] {
            assert_eq!(spoken_shell(spoken), command, "{spoken}");
        }
    }

    #[test]
    fn options_said_one_after_another_stay_apart() {
        for (spoken, command) in [
            (
                "git commit dash a dash m quote fix the login unquote",
                "git commit -a -m \"fix the login\"",
            ),
            (
                "docker run dash d dash p 80 colon 80 nginx",
                "docker run -d -p 80:80 nginx",
            ),
            ("ls dash l dash a", "ls -l -a"),
            ("rm dash r dash f build", "rm -r -f build"),
            (
                "git log dash dash oneline dash n 5",
                "git log --oneline -n 5",
            ),
            (
                "git log dash dash oneline dash ten",
                "git log --oneline -10",
            ),
            (
                "docker run dash it dash dash rm dash p 8080 colon 80 name colon 1 dot 2",
                "docker run -it --rm -p 8080:80 name:1.2",
            ),
            (
                "docker run dash dash rm dash it ubuntu",
                "docker run --rm -it ubuntu",
            ),
            (
                "docker run dash dash name equals web dash p 80 colon 80 nginx",
                "docker run --name=web -p 80:80 nginx",
            ),
            (
                "find dot dash type f dash name notes",
                "find . -type f -name notes",
            ),
            ("find dot dash empty dash delete", "find . -empty -delete"),
            ("npm run build dash dash dash p", "npm run build -- -p"),
            // The hyphens inside one option stay hyphens.
            (
                "git commit dash dash no dash verify",
                "git commit --no-verify",
            ),
            (
                "git merge dash dash no dash ff main",
                "git merge --no-ff main",
            ),
            (
                "git push dash dash set dash upstream dash to origin",
                "git push --set-upstream-to origin",
            ),
            (
                "git log dash dash since equals 2024 dash 12 dash 01",
                "git log --since=2024-12-01",
            ),
            ("run dash dash name equals my dash app", "run --name=my-app"),
            (
                "xcodebuild dash only dash testing",
                "xcodebuild -only-testing",
            ),
        ] {
            assert_eq!(spoken_shell(spoken), command, "{spoken}");
        }
    }

    #[test]
    fn two_dashes_stand_alone_before_what_no_option_starts_with() {
        for (spoken, command) in [
            ("git checkout dash dash dot", "git checkout -- ."),
            (
                "git checkout dash dash dot env dot example",
                "git checkout -- .env.example",
            ),
            ("git add dash dash star dot md", "git add -- *.md"),
            ("npm test dash dash dash dash watch", "npm test -- --watch"),
            (
                "cargo test dashdash dashdash nocapture",
                "cargo test -- --nocapture",
            ),
            ("grep dash dash quote dash x unquote", "grep -- \"dash x\""),
            ("git push dash dash tags", "git push --tags"),
        ] {
            assert_eq!(spoken_shell(spoken), command, "{spoken}");
        }
    }

    #[test]
    fn a_path_after_an_option_or_a_command_is_its_own_argument() {
        for (spoken, command) in [
            ("ls dash la slash etc", "ls -la /etc"),
            ("rm dash rf slash tmp slash build", "rm -rf /tmp/build"),
            (
                "tail dash f slash var slash log slash system dot log",
                "tail -f /var/log/system.log",
            ),
            (
                "tail dash n 50 slash var slash log slash syslog",
                "tail -n 50 /var/log/syslog",
            ),
            ("sudo cat slash etc slash hosts", "sudo cat /etc/hosts"),
            (
                "npm test pipe tee slash tmp slash log",
                "npm test | tee /tmp/log",
            ),
            (
                "cd app and and cat slash etc slash hosts",
                "cd app && cat /etc/hosts",
            ),
            (
                "sudo chmod 755 slash usr slash local slash bin",
                "sudo chmod 755 /usr/local/bin",
            ),
            // Only a mode or a line count ends before the path.
            (
                "chmod dash x scripts slash run dot sh",
                "chmod -x scripts/run.sh",
            ),
            ("chmod dash w star dot log", "chmod -w *.log"),
            ("chmod dash x 2024 slash run dot sh", "chmod -x 2024/run.sh"),
            ("chmod dash r dot dot slash docs", "chmod -r ../docs"),
            ("tail dash f 2024 dot log", "tail -f 2024.log"),
            ("ls dash la dot git", "ls -la .git"),
            ("rm dash rf dot next", "rm -rf .next"),
            ("git add dot env dot example", "git add .env.example"),
            ("sudo nano dot env", "sudo nano .env"),
            ("Sudo -E Make install", "sudo -E Make install"),
            // What goes on with the word before it still does.
            ("rm dash rf 2024 slash 12", "rm -rf 2024/12"),
            ("mkdir dash p src slash new", "mkdir -p src/new"),
            (
                "configure dash dash prefix equals slash usr slash local",
                "configure --prefix=/usr/local",
            ),
            (
                "npm test and and scripts slash run dot sh",
                "npm test && scripts/run.sh",
            ),
            ("dot slash scripts slash run dot sh", "./scripts/run.sh"),
            ("echo dash 1 dot 5", "echo -1.5"),
            ("curl dash dash tlsv1 dot 2 url", "curl --tlsv1.2 url"),
            ("sed dash i dot bak notes", "sed -i.bak notes"),
            ("perl dash pi dot bak edit dot pl", "perl -pi.bak edit.pl"),
            ("rm dash i dot env", "rm -i .env"),
            ("Ls dash l src. Slash app", "ls -l src/app"),
        ] {
            assert_eq!(spoken_shell(spoken), command, "{spoken}");
        }
    }

    #[test]
    fn variables_redirects_and_joiners() {
        assert_eq!(
            spoken_shell("Echo Dollar Home greater than out.txt"),
            "echo $HOME > out.txt"
        );
        assert_eq!(spoken_shell("grep find underscore cut"), "grep find_cut");
        assert_eq!(
            spoken_shell("export port equals three thousand"),
            "export port=three thousand"
        );
    }

    #[test]
    fn a_variable_set_before_a_command_keeps_its_capitals() {
        for (said, typed) in [
            (
                "NODE underscore ENV equals production npm run build.",
                "NODE_ENV=production npm run build",
            ),
            (
                "RUST_LOG equals debug cargo run.",
                "RUST_LOG=debug cargo run",
            ),
            ("PORT equals 3000 npm start", "PORT=3000 npm start"),
            ("NODE_ENV=test npm test", "NODE_ENV=test npm test"),
            (
                "make build and and CC equals clang make",
                "make build && CC=clang make",
            ),
            // The capital of a sentence or a shouted command is no variable.
            ("Port equals 3000 npm start", "port=3000 npm start"),
            ("NPM run build", "npm run build"),
        ] {
            assert_eq!(spoken_shell(said), typed);
        }
    }

    #[test]
    fn a_file_that_is_written_keeps_the_end_of_its_name() {
        for (spoken, command) in [
            (
                "cat config dot yml greater than config dot yml dash backup",
                "cat config.yml > config.yml-backup",
            ),
            ("echo hello greater than app dash 2", "echo hello > app-2"),
            (
                "echo hello double greater than slash tmp slash plan dash b",
                "echo hello >> /tmp/plan-b",
            ),
            (
                "ls pipe sudo tee slash etc slash app dash 2",
                "ls | sudo tee /etc/app-2",
            ),
            (
                "echo hello greater than example dot com dash b dot log",
                "echo hello > example.com-b.log",
            ),
            ("ls greater than out dot txt dash la", "ls > out.txt -la"),
            ("ls pipe tee log dash a", "ls | tee log -a"),
        ] {
            assert_eq!(spoken_shell(spoken), command, "{spoken}");
        }
    }

    #[test]
    fn a_command_ends_at_the_operator_after_a_folder() {
        for (spoken, command) in [
            (
                "ls src slash and and rm dash rf app dash 2",
                "ls src/ && rm -rf app-2",
            ),
            (
                "ls tilde pipe xargs rm dash rf app dash 2",
                "ls ~ | xargs rm -rf app-2",
            ),
            ("cd slash && Git status", "cd / && git status"),
            ("ls src slash greater than out dot txt", "ls src/ > out.txt"),
            ("echo quote | unquote", "echo \"|\""),
        ] {
            assert_eq!(spoken_shell(spoken), command, "{spoken}");
        }
    }

    #[test]
    fn a_symbol_said_twice_or_as_double_is_one_operator() {
        for (spoken, command) in [
            // A single `>` empties the file first.
            (
                "echo hello double greater than tilde slash dot zshrc",
                "echo hello >> ~/.zshrc",
            ),
            (
                "echo quote export path quote double greater than tilde slash dot zshrc",
                "echo \"export path\" >> ~/.zshrc",
            ),
            (
                "echo hello greater than greater than notes dot txt",
                "echo hello >> notes.txt",
            ),
            ("ls dot double greater than out dot txt", "ls . >> out.txt"),
            ("ls greater than out dot txt", "ls > out.txt"),
            // A single `|` always runs the second command.
            ("make double pipe rm dash rf dist", "make || rm -rf dist"),
            (
                "make pipe pipe rm dash rf dist dash 2",
                "make || rm -rf dist-2",
            ),
            (
                "npm test || chmod dash r 755 dist",
                "npm test || chmod -R 755 dist",
            ),
            ("npm test double ampersand git push", "npm test && git push"),
            (
                "rsync dash a double dash dry dash run src dest",
                "rsync -a --dry-run src dest",
            ),
            (
                "git push double dash force with lease",
                "git push --force-with-lease",
            ),
            (
                "pip install django double equals 4 dot 2",
                "pip install django==4.2",
            ),
            // Before anything else it is a word.
            ("echo double trouble", "echo double trouble"),
            ("cat double dot txt", "cat double.txt"),
            ("echo quote a double pipe unquote", "echo \"a double pipe\""),
        ] {
            assert_eq!(spoken_shell(spoken), command, "{spoken}");
        }
    }

    #[test]
    fn words_between_quotes_are_never_symbols() {
        assert_eq!(
            spoken_shell("git commit dash m quote add a pipe and a star dash rating unquote"),
            "git commit -m \"add a pipe and a star dash rating\""
        );
    }

    #[test]
    fn a_new_command_starts_lowercase_and_typed_symbols_survive() {
        assert_eq!(
            spoken_shell("Git status. Git push and and Npm test"),
            "git status git push && npm test"
        );
        assert_eq!(spoken_shell("cd .."), "cd ..");
        assert_eq!(spoken_shell("ls . | wc"), "ls . | wc");
    }

    #[test]
    fn a_path_the_shell_would_split_or_expand_is_quoted() {
        let files = vec![
            "My Docs/notes.md".to_string(),
            "it's/$(x).md".to_string(),
            "bad\nname/evil.md".to_string(),
        ];
        assert_eq!(
            resolve_files("cat notes.md", &files, ""),
            "cat 'My Docs/notes.md'"
        );
        assert_eq!(
            resolve_files("cat x.md", &files, ""),
            "cat 'it'\\''s/$(x).md'"
        );
        // A mention cannot be quoted, so it is left as spoken.
        assert_eq!(resolve_files("open notes.md", &files, "@"), "open notes.md");
        // A name with a control character is never offered.
        assert_eq!(resolve_files("cat evil.md", &files, ""), "cat evil.md");
    }

    #[test]
    fn what_a_real_voice_was_heard_as_still_becomes_the_command() {
        // Verbatim transcripts from a first hands-on test, 25 Nov 2026.
        let ctx = Context {
            target: Target::Shell,
            files: files(),
        };
        assert_eq!(
            apply("Open app State dot ars.", &ctx).0,
            "open src-tauri/src/app_state.rs"
        );
        assert_eq!(
            apply("Ket read me dot md pipe greb install.", &ctx).0,
            "cat README.md | grep install"
        );
        assert_eq!(apply("Cdot dot dot.", &ctx).0, "cd ..");
        assert_eq!(
            spoken_shell("Get status and and get push"),
            "git status && git push"
        );
    }

    #[test]
    fn the_owners_demo_commands_are_recovered() {
        // Verbatim transcripts from the owner's demo, 25 Nov 2026; he said
        // "git push dash dash force" (and "... dash with dash lease"), and
        // "cat readme dot md pipe grep install".
        assert_eq!(spoken_shell("git push dez dezh force"), "git push --force");
        assert_eq!(
            spoken_shell("git push there's there's force with leash"),
            "git push --force-with-lease"
        );
        assert_eq!(
            spoken_shell("git push --for sweet leash"),
            "git push --force-with-lease"
        );
        let ctx = Context {
            target: Target::Shell,
            files: files(),
        };
        assert_eq!(
            apply("Ket Ridmi dot mdf paipe grep install", &ctx).0,
            "cat README.md | grep install"
        );
    }

    #[test]
    fn misheard_dashes_in_english_and_romanian() {
        for (heard, want) in [
            ("Git push desh desh force.", "git push --force"),
            ("git push dush dash force", "git push --force"),
            ("git push daș daș force", "git push --force"),
            ("git push deș deș force", "git push --force"),
            ("git push theres theres force", "git push --force"),
            (
                "git push dez dez force dez with dez lease",
                "git push --force-with-lease",
            ),
            (
                "git push dash dash force with lease",
                "git push --force-with-lease",
            ),
        ] {
            assert_eq!(spoken_shell(heard), want, "{heard}");
        }
    }

    #[test]
    fn a_command_heard_as_russian_and_written_out_is_recovered() {
        // "Гит пуш даш даш форс" written out in Latin letters
        // (keebye_core::script::to_latin), and Parakeet's take on the same
        // command in a Russian voice.
        assert_eq!(spoken_shell("Git push dash dash fors"), "git push --force");
        assert_eq!(spoken_shell("Gid Push, Dashdash fors"), "git push --force");
        // The owner's real clip: "git push" heard as "git Porsche".
        assert_eq!(
            spoken_shell("git Porsche dash dash force"),
            "git push --force"
        );
        assert_eq!(
            spoken_shell("You git Porsche dash dash force"),
            "you git push --force"
        );
        // "fors" is only a flag after the dashes.
        assert_eq!(spoken_shell("echo fors"), "echo fors");
        assert_eq!(spoken_shell("echo Porsche"), "echo Porsche");
    }

    #[test]
    fn misheard_dashes_are_only_dashes_where_a_flag_can_be() {
        // A lone "there's" or "dez" is a word.
        assert_eq!(spoken_shell("echo there's a cat"), "echo there's a cat");
        assert_eq!(spoken_shell("echo dez"), "echo dez");
        // A flag the table does not know is left as heard.
        assert_eq!(
            spoken_shell("git push dash dash for sweet"),
            "git push --for sweet"
        );
        // Prose to an agent is never shaped.
        let agent = Context {
            target: Target::Agent,
            files: files(),
        };
        let prose = "there's there's force with leash in the paipe";
        assert_eq!(apply(prose, &agent).0, prose);
    }

    #[test]
    fn ket_is_git_before_a_git_subcommand_and_cat_otherwise() {
        assert_eq!(spoken_shell("Ket push"), "git push");
        assert_eq!(spoken_shell("ket status"), "git status");
        assert_eq!(spoken_shell("Ket notes dot txt"), "cat notes.txt");
        assert_eq!(spoken_shell("ls paipe grep x"), "ls | grep x");
        // An unrecoverable name stays as heard.
        assert_eq!(
            spoken_shell("Ket Ridmi dot mdf paipe grep install"),
            "cat Ridmi.mdf | grep install"
        );
    }

    #[test]
    fn misheard_forms_are_only_corrected_where_a_command_starts() {
        // "get" before something that is not a git subcommand stays "get".
        assert_eq!(spoken_shell("get me the logs"), "get me the logs");
        // An argument is never rewritten.
        assert_eq!(spoken_shell("echo grab the ket"), "echo grab the ket");
        // A misheard extension only ever matches a real file.
        assert_eq!(
            resolve_files("open cars dot ars", &files(), ""),
            "open cars dot ars"
        );
    }

    #[test]
    fn ordinary_words_and_their_case_survive() {
        assert_eq!(
            spoken_shell("Docker build the API image."),
            "docker build the API image"
        );
        assert_eq!(spoken_shell(""), "");
    }

    // -- the whole thing ----------------------------------------------------

    #[test]
    fn a_shell_gets_a_command_with_real_paths_and_no_polish() {
        let ctx = Context {
            target: Target::Shell,
            files: files(),
        };
        assert_eq!(
            apply("Cat read me dot md pipe grep install.", &ctx),
            ("cat README.md | grep install".to_string(), false)
        );
    }

    #[test]
    fn an_agent_gets_prose_with_mentions_and_keeps_polish() {
        let ctx = Context {
            target: Target::Agent,
            files: files(),
        };
        assert_eq!(
            apply("fix the bug in appstate.rs", &ctx),
            (
                "fix the bug in @src-tauri/src/app_state.rs".to_string(),
                true
            )
        );
    }

    #[test]
    fn an_agent_formats_only_the_spoken_flag_span() {
        let agent = Context {
            target: Target::Agent,
            files: vec![],
        };
        for (text, expected) in [
            (
                "Pass double dash dry dash run, then review the output.",
                "Pass --dry-run, then review the output.",
            ),
            (
                "Use double dash page dash size, not --limit.",
                "Use --page-size, not --limit.",
            ),
            ("Use double dash read dash only.", "Use --read-only."),
            (
                "Add the flag double dash skip dash network, then check the log.",
                "Add the flag --skip-network, then check the log.",
            ),
            ("Use the option dash dash quiet.", "Use the option --quiet."),
            (
                "Please pass the flag double dash verbose, then check.",
                "Please pass the flag --verbose, then check.",
            ),
            ("Use dash dash all dash features.", "Use --all-features."),
            (
                "  please  pass  double dash http2 dash prior dash knowledge!  ",
                "  please  pass  --http2-prior-knowledge!  ",
            ),
            ("use dash dash check dash mode", "use --check-mode"),
            (
                "Pass double dash dry dash run,\n  keep --quiet and `dash dash`.",
                "Pass --dry-run,\n  keep --quiet and `dash dash`.",
            ),
        ] {
            let (shaped, prose) = apply(text, &agent);
            assert!(prose);
            assert_eq!(shaped, expected, "{text}");
            assert_eq!(apply(&shaped, &agent).0, shaped);
        }
    }

    #[test]
    fn ambiguous_or_literal_flag_prompts_remain_prose() {
        let agent = Context {
            target: Target::Agent,
            files: vec![],
        };
        for line in [
            "What does double dash mean?",
            "Use double dash instead.",
            "Add double dash dry dash run.",
            "Add the words double dash dry dash run.",
            "Use the flag double dash only.",
            "Pass the option double dash itself.",
            "Pass the flag double dash again.",
            "Use the option double dash once.",
            "Pass the flag double dash.",
            "Use the flag double dash",
            "Pass double dash dry dash run...",
            "Use dash dash dry dash run (the example).",
            "Use double dash dry dash run.\u{201d}",
            "Use the flag double dash instead.",
            "Use the option double dash alone.",
            "Use double dash verbose.",
            "Use the double dash dry dash run.",
            "Use the flag dash dash verbose on the command.",
            "Pass double dash dry run.",
            "Use dash dash all dash features as punctuation.",
            "Use double dash dry dash run?",
            "Use double dash dry dash.",
            "Use double dash dry, dash run.",
            "Use double dash dry\ndash run.",
            "Pass double dash dry dash run.sh.",
            "Use double dash dry dash Run.",
            "Pass double dash dry dash run=true.",
            "Use dash desh dry dash run.",
            "Use dashdash dry dash run.",
            "Use --dry-run.",
            "Use --dry dash run.",
            "Use dash dash --dry-run.",
            "Never pass double dash dry dash run.",
            "Don't use dash dash all dash features.",
            "Use double dash no dash verify.",
            "Use double dash dry dash not.",
            "Use `double dash dry dash run`.",
            "`Pass double dash dry dash run.`",
            "Use “double dash dry dash run”.",
            "'Use dash dash all dash features.'",
            "Use double dash dry dash https://example.com/run.",
            "Git push dash dash force.",
            "Run git status double dash short dash format.",
        ] {
            assert_eq!(apply(line, &agent), (line.to_string(), true), "{line}");
        }
    }

    #[test]
    fn spoken_flags_are_agent_prose_through_polish_and_finish() {
        use crate::session::{Polisher, RuleBasedPolisher};

        let agent = Context {
            target: Target::Agent,
            files: files(),
        };
        let raw = "pass double dash dry dash run, then review appstate.rs";
        let (shaped, prose) = apply(raw, &agent);
        assert!(prose);
        let mut polisher = RuleBasedPolisher;
        for (enabled, expected) in [
            (
                true,
                "Pass --dry-run, then review @src-tauri/src/app_state.rs",
            ),
            (
                false,
                "pass --dry-run, then review @src-tauri/src/app_state.rs",
            ),
        ] {
            let polished = polisher.polish(&shaped, &Default::default(), enabled);
            assert_eq!(finish(&polished, &agent), expected);
        }
        let text = "Pass double dash dry dash run.";
        let other = Context {
            target: Target::Other,
            files: files(),
        };
        assert_eq!(apply(text, &other), (text.to_string(), true));
        let shell = Context {
            target: Target::Shell,
            files: vec![],
        };
        assert_eq!(apply(text, &shell), (spoken_shell(text), false));
    }

    #[test]
    fn a_closing_full_stop_is_taken_off_a_final_mention_only() {
        let agent = Context {
            target: Target::Agent,
            files: files(),
        };
        assert_eq!(finish("Fix @package.json.", &agent), "Fix @package.json");
        assert_eq!(
            finish("Fix @package.json and stop.", &agent),
            "Fix @package.json and stop."
        );
        let shell = Context {
            target: Target::Shell,
            files: files(),
        };
        assert_eq!(finish("see @package.json.", &shell), "see @package.json.");
    }

    #[test]
    fn other_programs_are_left_alone() {
        let ctx = Context {
            target: Target::Other,
            files: files(),
        };
        let text = "Git push dash dash force appstate.rs";
        assert_eq!(apply(text, &ctx), (text.to_string(), true));
    }
}
