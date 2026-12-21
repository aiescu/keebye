//! AI Factory, local: voice tasks run on the coding agents already installed
//! on this Mac (Claude Code, Codex) instead of a separate Factory service.
//!
//! **Proof of concept.** This module answers the same calls as the Factory's
//! tasks routes (`factory_tasks::Endpoint`), so the dashboard's Start and
//! Tasks views work unchanged: compose a draft, confirm it, follow the job,
//! answer it, cancel it.
//!
//! - **Compose** needs no model. The agent is the one named in the speech
//!   ("…with Codex") when it is installed, else the `task_agent` setting's
//!   choice when that is installed, else Claude Code, else Codex. The project
//!   is Keebye's hint (a folder), else the git root of the focused terminal.
//! - **Start** runs the agent's own CLI headless in the project folder
//!   (`claude -p … --output-format stream-json`, `codex exec --json …`) with
//!   the autonomy the draft carries: `read` cannot change files, `edit` may
//!   edit files, `edit_pr` runs without asking (above the user's cap, the
//!   dashboard asks twice before that).
//! - **Status** is read from the CLI's event stream: the latest step while it
//!   runs, the agent's last message when it ends. A run whose last message is
//!   a question waits as "Needs you"; an answer resumes the same conversation.
//! - **Cancel** stops the CLI's whole process group.
//! - **Activity** ([`activity`]): every job keeps the last [`MAX_ACTIVITY`]
//!   lines of what its agent did (said, ran, read, edited, and the output it
//!   got back), parsed from the same event stream by [`parse_activity`], for
//!   the dashboard's live view. Lines are numbered; older ones are dropped
//!   but the numbering goes on, so a reader asks for "everything from N".
//!
//! - **Spoken alerts**: when a run ends on its own (Done, Needs you or
//!   Failed; never Cancelled) and `task_voice_alerts` is on, a short line is
//!   spoken with the system voice ([`crate::speak`]); the words are
//!   `keebye_core::task_alerts::alert_line`.
//!
//! Which account runs the task: the CLI's own default, or the folder named by
//! `KEEBYE_CLAUDE_CONFIG_DIR` / `KEEBYE_CODEX_HOME` when set. Task text is
//! never logged. Jobs live in memory and are gone when Keebye quits.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use keebye_core::tasks::{Draft, Job, JobState, Project};
use serde::Serialize;

/// The name the dashboard shows for this target.
pub const NAME: &str = "AI Factory";
/// Most characters kept for a step or summary shown on the dashboard.
const MAX_SHOWN: usize = 600;
/// Most projects listed.
const MAX_PROJECTS: usize = 300;
/// Jobs kept in memory.
const MAX_JOBS: usize = 20;
/// Activity lines kept per job; older ones are dropped.
pub const MAX_ACTIVITY: usize = 400;
/// Most characters in an activity line's title.
const MAX_TITLE: usize = 140;
/// Most bytes in an activity line's detail.
const MAX_DETAIL: usize = 4096;

/// Whether a settled run is announced (`task_voice_alerts`). Set at launch
/// and on every settings save.
static VOICE_ALERTS: AtomicBool = AtomicBool::new(true);

/// Turn spoken task alerts on or off. Applies to the next run that settles.
pub fn set_voice_alerts(on: bool) {
    VOICE_ALERTS.store(on, Ordering::SeqCst);
}

/// A coding agent CLI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Agent {
    Claude,
    Codex,
}

impl Agent {
    pub fn label(self) -> &'static str {
        match self {
            Agent::Claude => "Claude Code",
            Agent::Codex => "Codex",
        }
    }
}

/// The agent the `task_agent` setting asks for: `"claude"` or `"codex"`.
/// `"auto"` and anything unknown ask for none.
pub fn preferred_agent(setting: &str) -> Option<Agent> {
    match setting {
        "claude" => Some(Agent::Claude),
        "codex" => Some(Agent::Codex),
        _ => None,
    }
}

/// The `task_agent` setting as it is applied: unknown values are `"auto"`.
pub fn normalized_task_agent(setting: &str) -> &'static str {
    match preferred_agent(setting) {
        Some(Agent::Claude) => "claude",
        Some(Agent::Codex) => "codex",
        None => "auto",
    }
}

/// The agent a task is for: one named in the speech when it is installed,
/// else `preferred` (the setting) when it is installed, else Claude Code,
/// else Codex. `None` when neither is installed.
pub fn choose_agent(
    text: &str,
    claude: bool,
    codex: bool,
    preferred: Option<Agent>,
) -> Option<Agent> {
    let lower = text.to_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let says = |w: &str| words.contains(&w);
    if codex && says("codex") {
        return Some(Agent::Codex);
    }
    if claude && (says("claude") || says("clod")) {
        return Some(Agent::Claude);
    }
    match preferred {
        Some(Agent::Claude) if claude => return Some(Agent::Claude),
        Some(Agent::Codex) if codex => return Some(Agent::Codex),
        _ => {}
    }
    if claude {
        Some(Agent::Claude)
    } else if codex {
        Some(Agent::Codex)
    } else {
        None
    }
}

/// The most a spoken task would do: `edit_pr` when it speaks of committing,
/// pushing or a pull request, `read` when it only asks about the code, else
/// `edit`.
pub fn guess_autonomy(text: &str) -> &'static str {
    let lower = text.to_lowercase();
    if asks_to_publish(&lower) {
        return "edit_pr";
    }
    let first = lower
        .split_whitespace()
        .next()
        .unwrap_or("")
        .trim_matches(|c: char| !c.is_alphanumeric());
    const ASKS: [&str; 10] = [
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
    if ASKS.contains(&first) || lower.trim_end().ends_with('?') {
        "read"
    } else {
        "edit"
    }
}

/// Whether the task asks to commit, push or open a pull request, and does not
/// negate it ("fix it, don't push" does not).
fn asks_to_publish(lower: &str) -> bool {
    let words: Vec<&str> = lower
        .split(|c: char| !(c.is_alphanumeric() || c == '\''))
        .filter(|w| !w.is_empty())
        .collect();
    const NEGATIONS: [&str; 6] = ["don't", "dont", "not", "no", "never", "without"];
    let negated = |i: usize| {
        words[i.saturating_sub(3)..i]
            .iter()
            .any(|w| NEGATIONS.contains(w))
    };
    for (i, word) in words.iter().enumerate() {
        let publish = matches!(*word, "commit" | "push" | "pr")
            || (*word == "pull" && words.get(i + 1) == Some(&"request"));
        if publish && !negated(i) {
            return true;
        }
    }
    false
}

/// A short label for a task: its first seven words.
pub fn label_for(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().take(7).collect();
    let mut label = words.join(" ");
    if text.split_whitespace().count() > 7 {
        label.push('…');
    }
    let mut chars = label.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => label,
    }
}

/// What one line of an agent's event stream says.
#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    /// The conversation id, for resuming.
    Session(String),
    /// A step worth showing while it runs.
    Step(String),
    /// A message from the agent (Codex sends its final answer this way).
    Message(String),
    /// The run ended. `text` is the final answer or the error.
    Finished {
        text: Option<String>,
        error: bool,
    },
    Nothing,
}

fn shorten(text: &str, max: usize) -> String {
    let one_line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if one_line.chars().count() <= max {
        one_line
    } else {
        one_line.chars().take(max - 1).collect::<String>() + "…"
    }
}

fn file_name(path: &str) -> &str {
    Path::new(path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(path)
}

fn describe_tool(name: &str, input: &serde_json::Value) -> String {
    let field = |k: &str| input.get(k).and_then(|v| v.as_str()).unwrap_or("");
    match name {
        "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => {
            format!("Editing {}", file_name(field("file_path")))
        }
        "Read" => format!("Reading {}", file_name(field("file_path"))),
        "Bash" => format!("Running: {}", shorten(field("command"), 80)),
        "Grep" | "Glob" => "Searching the code".to_string(),
        "TodoWrite" => "Planning the steps".to_string(),
        "WebFetch" | "WebSearch" => "Looking something up".to_string(),
        other => format!("Using {other}"),
    }
}

/// The task without the words that only picked the agent: "with Codex, fix
/// it" is "Fix it". Only a leading address is removed.
pub fn strip_agent(text: &str) -> String {
    let trimmed = text.trim();
    const LEADS: [&str; 12] = [
        "with codex",
        "with claude code",
        "with claude",
        "ask codex to",
        "ask claude code to",
        "ask claude to",
        "hey codex",
        "hey claude",
        "codex",
        "claude code",
        "claude",
        "use codex to",
    ];
    for lead in LEADS {
        // The leads are ASCII, so compare the original's first bytes
        // case-insensitively and slice the original itself (lowercasing can
        // change byte lengths, e.g. "İ").
        let matched = trimmed
            .get(..lead.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(lead));
        if matched {
            let rest = &trimmed[lead.len()..];
            if rest.starts_with(|c: char| c.is_alphanumeric()) {
                continue;
            }
            let rest = rest.trim_start_matches(|c: char| c == ',' || c == ':' || c.is_whitespace());
            if rest.is_empty() {
                break;
            }
            let mut chars = rest.chars();
            return chars
                .next()
                .map(|f| f.to_uppercase().collect::<String>() + chars.as_str())
                .unwrap_or_default();
        }
    }
    trimmed.to_string()
}

/// The project for the focused terminal's folder, when it is in a git repo.
pub fn terminal_project(cwd: &Path) -> Option<Project> {
    git_root(cwd).map(|p| project_at(&p))
}

/// Read one line of `agent`'s JSON event stream.
pub fn parse_event(agent: Agent, line: &str) -> Event {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
        return Event::Nothing;
    };
    let kind = v.get("type").and_then(|t| t.as_str()).unwrap_or("");
    let text_of =
        |v: &serde_json::Value, k: &str| v.get(k).and_then(|t| t.as_str()).map(str::to_string);
    match agent {
        Agent::Claude => match kind {
            "system" if v.get("subtype").and_then(|s| s.as_str()) == Some("init") => {
                text_of(&v, "session_id").map_or(Event::Nothing, Event::Session)
            }
            "assistant" => {
                let content = v.pointer("/message/content").and_then(|c| c.as_array());
                let Some(items) = content else {
                    return Event::Nothing;
                };
                // The last item is what the agent is doing now.
                for item in items.iter().rev() {
                    match item.get("type").and_then(|t| t.as_str()) {
                        Some("tool_use") => {
                            let name = item.get("name").and_then(|n| n.as_str()).unwrap_or("");
                            let empty = serde_json::Value::Null;
                            let input = item.get("input").unwrap_or(&empty);
                            return Event::Step(describe_tool(name, input));
                        }
                        Some("text") => {
                            if let Some(t) = text_of(item, "text").filter(|t| !t.trim().is_empty())
                            {
                                return Event::Step(shorten(&t, 160));
                            }
                        }
                        _ => {}
                    }
                }
                Event::Nothing
            }
            "result" => Event::Finished {
                text: text_of(&v, "result"),
                error: v.get("is_error").and_then(|e| e.as_bool()).unwrap_or(false)
                    || v.get("subtype").and_then(|s| s.as_str()) != Some("success"),
            },
            _ => Event::Nothing,
        },
        Agent::Codex => match kind {
            "thread.started" => text_of(&v, "thread_id").map_or(Event::Nothing, Event::Session),
            "item.started" | "item.completed" => {
                let Some(item) = v.get("item") else {
                    return Event::Nothing;
                };
                match item.get("type").and_then(|t| t.as_str()) {
                    Some("command_execution") => text_of(item, "command")
                        .map_or(Event::Nothing, |c| {
                            Event::Step(format!("Running: {}", shorten(&c, 80)))
                        }),
                    Some("file_change") => {
                        let path = item
                            .pointer("/changes/0/path")
                            .and_then(|p| p.as_str())
                            .unwrap_or("files");
                        Event::Step(format!("Editing {}", file_name(path)))
                    }
                    Some("agent_message") if kind == "item.completed" => {
                        text_of(item, "text").map_or(Event::Nothing, Event::Message)
                    }
                    Some("reasoning") => Event::Step("Thinking".to_string()),
                    _ => Event::Nothing,
                }
            }
            "turn.completed" => Event::Finished {
                text: None,
                error: false,
            },
            "turn.failed" => Event::Finished {
                text: v
                    .pointer("/error/message")
                    .and_then(|m| m.as_str())
                    .map(codex_error),
                error: true,
            },
            _ => Event::Nothing,
        },
    }
}

/// Codex wraps the API's error JSON in its message; keep the readable part.
fn codex_error(message: &str) -> String {
    serde_json::from_str::<serde_json::Value>(message)
        .ok()
        .and_then(|v| {
            v.pointer("/error/message")
                .and_then(|m| m.as_str())
                .map(str::to_string)
        })
        .unwrap_or_else(|| message.to_string())
}

// --- Activity ----------------------------------------------------------------

/// One line of a job's activity, as the dashboard reads it.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct ActivityLine {
    pub seq: u32,
    /// ISO 8601, UTC.
    pub at: String,
    /// `say`, `run`, `output`, `edit`, `read`, `search`, `plan`, `error` or
    /// `info`.
    pub kind: String,
    pub title: String,
    pub detail: Option<String>,
}

/// `tasks_activity`'s answer: the lines from `since` on, the `seq` to ask
/// for next, and whether the job is still running.
#[derive(Serialize, Clone, Debug, PartialEq, Eq, Default)]
pub struct ActivityPage {
    pub lines: Vec<ActivityLine>,
    pub next: u32,
    pub running: bool,
}

/// An activity line before it is numbered and stamped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Activity {
    pub kind: &'static str,
    pub title: String,
    pub detail: Option<String>,
}

impl Activity {
    fn new(kind: &'static str, title: impl AsRef<str>, detail: Option<String>) -> Self {
        Activity {
            kind,
            title: shorten(title.as_ref(), MAX_TITLE),
            detail: detail
                .filter(|d| !d.trim().is_empty())
                .map(|d| clip(d.trim_end(), MAX_DETAIL)),
        }
    }
}

/// `text` cut to at most `max` bytes on a character boundary, with "…" when
/// it was cut. Line breaks are kept.
fn clip(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max.saturating_sub('…'.len_utf8());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}

/// A path as shown: relative to the job's folder when inside it.
fn shown_path(path: &str, dir: &Path) -> String {
    Path::new(path)
        .strip_prefix(dir)
        .ok()
        .map(|p| p.to_string_lossy().into_owned())
        .filter(|p| !p.is_empty())
        .unwrap_or_else(|| path.to_string())
}

/// `- old` / `+ new` lines for one replacement.
fn diff_lines(old: &str, new: &str) -> String {
    let mut out = String::new();
    for line in old.lines() {
        out.push_str("- ");
        out.push_str(line);
        out.push('\n');
    }
    for line in new.lines() {
        out.push_str("+ ");
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// The text of a tool result's `content`: a string, or `{type:"text"}` items.
fn result_text(content: Option<&serde_json::Value>) -> String {
    match content {
        Some(serde_json::Value::String(s)) => s.clone(),
        Some(serde_json::Value::Array(items)) => items
            .iter()
            .filter_map(|i| i.get("text").and_then(|t| t.as_str()))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// The first line with something on it, for a title.
fn first_line(text: &str) -> &str {
    text.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
}

/// A long text's detail: the whole text when the title could not hold it.
fn detail_if_longer(text: &str) -> Option<String> {
    let one_line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    (one_line.chars().count() > MAX_TITLE || text.trim().contains('\n'))
        .then(|| text.trim().to_string())
}

fn claude_tool(name: &str, input: &serde_json::Value, dir: &Path) -> Activity {
    let field = |k: &str| input.get(k).and_then(|v| v.as_str()).unwrap_or("");
    let path = shown_path(field("file_path"), dir);
    match name {
        "Edit" => Activity::new(
            "edit",
            format!("Edit {path}"),
            Some(diff_lines(field("old_string"), field("new_string"))),
        ),
        "MultiEdit" => {
            let edits = input.get("edits").and_then(|e| e.as_array());
            let detail = edits.map(|edits| {
                edits
                    .iter()
                    .map(|e| {
                        let f = |k: &str| e.get(k).and_then(|v| v.as_str()).unwrap_or("");
                        diff_lines(f("old_string"), f("new_string"))
                    })
                    .collect::<Vec<_>>()
                    .join("@@\n")
            });
            Activity::new("edit", format!("Edit {path}"), detail)
        }
        "Write" => Activity::new(
            "edit",
            format!("Write {path}"),
            Some(diff_lines("", field("content"))),
        ),
        "NotebookEdit" => Activity::new(
            "edit",
            format!(
                "Edit {}",
                shown_path(
                    input
                        .get("notebook_path")
                        .and_then(|v| v.as_str())
                        .unwrap_or(""),
                    dir
                )
            ),
            Some(diff_lines("", field("new_source"))),
        ),
        "Read" => Activity::new("read", format!("Read {path}"), None),
        "Bash" => {
            let command = field("command");
            let description = field("description");
            let detail = if description.is_empty() {
                detail_if_longer(command)
            } else {
                Some(format!("{description}\n\n{command}"))
            };
            Activity::new("run", command, detail)
        }
        "Grep" => {
            let within = input
                .get("path")
                .and_then(|v| v.as_str())
                .map(|p| format!(" in {}", shown_path(p, dir)))
                .unwrap_or_default();
            Activity::new(
                "search",
                format!("Search \"{}\"{within}", field("pattern")),
                None,
            )
        }
        "Glob" => Activity::new("search", format!("Find {}", field("pattern")), None),
        "LS" => Activity::new(
            "read",
            format!("List {}", shown_path(field("path"), dir)),
            None,
        ),
        "WebSearch" => Activity::new("search", format!("Web search: {}", field("query")), None),
        "WebFetch" => Activity::new("read", format!("Fetch {}", field("url")), None),
        "TodoWrite" => {
            let todos = input.get("todos").and_then(|t| t.as_array());
            let detail = todos.map(|todos| {
                todos
                    .iter()
                    .map(|t| {
                        let mark = match t.get("status").and_then(|s| s.as_str()) {
                            Some("completed") => "[x]",
                            Some("in_progress") => "[~]",
                            _ => "[ ]",
                        };
                        let text = t.get("content").and_then(|c| c.as_str()).unwrap_or("");
                        format!("{mark} {text}")
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            });
            Activity::new("plan", "Updated the plan", detail)
        }
        "Task" | "Agent" => Activity::new(
            "info",
            format!("Delegated: {}", field("description")),
            detail_if_longer(field("prompt")),
        ),
        other => Activity::new("info", format!("Using {other}"), None),
    }
}

/// Whether a Codex `error` item is only a startup or config warning.
fn is_codex_warning(message: &str) -> bool {
    let lower = message.to_lowercase();
    [
        "config",
        "deprecated",
        "clamping",
        "warning",
        "unknown field",
        "feature flag",
    ]
    .iter()
    .any(|w| lower.contains(w))
}

/// What one line of `agent`'s JSON event stream adds to the activity log:
/// zero or more lines. `dir` is the job's folder, for shorter paths.
pub fn parse_activity(agent: Agent, line: &str, dir: &Path) -> Vec<Activity> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
        return Vec::new();
    };
    let kind = v.get("type").and_then(|t| t.as_str()).unwrap_or("");
    let str_of = |v: &serde_json::Value, k: &str| {
        v.get(k).and_then(|t| t.as_str()).unwrap_or("").to_string()
    };
    let mut out = Vec::new();
    match agent {
        Agent::Claude => match kind {
            "assistant" | "user" => {
                let Some(items) = v.pointer("/message/content").and_then(|c| c.as_array()) else {
                    return out;
                };
                for item in items {
                    match item.get("type").and_then(|t| t.as_str()) {
                        Some("text") if kind == "assistant" => {
                            let text = str_of(item, "text");
                            if !text.trim().is_empty() {
                                out.push(Activity::new(
                                    "say",
                                    first_line(&text),
                                    detail_if_longer(&text),
                                ));
                            }
                        }
                        Some("tool_use") => {
                            let empty = serde_json::Value::Null;
                            let input = item.get("input").unwrap_or(&empty);
                            out.push(claude_tool(&str_of(item, "name"), input, dir));
                        }
                        Some("tool_result") => {
                            let text = result_text(item.get("content"));
                            let failed = item
                                .get("is_error")
                                .and_then(|e| e.as_bool())
                                .unwrap_or(false);
                            let title = match first_line(&text) {
                                "" if failed => "The step failed",
                                "" => "(no output)",
                                line => line,
                            };
                            out.push(Activity::new(
                                if failed { "error" } else { "output" },
                                title,
                                Some(text.clone()),
                            ));
                        }
                        _ => {}
                    }
                }
            }
            "result" => {
                let error = v.get("is_error").and_then(|e| e.as_bool()).unwrap_or(false)
                    || v.get("subtype").and_then(|s| s.as_str()) != Some("success");
                if error {
                    let text = str_of(&v, "result");
                    let title = if text.trim().is_empty() {
                        "The agent stopped with an error".to_string()
                    } else {
                        first_line(&text).to_string()
                    };
                    out.push(Activity::new("error", title, detail_if_longer(&text)));
                }
            }
            _ => {}
        },
        Agent::Codex => match kind {
            "item.started" | "item.completed" => {
                let Some(item) = v.get("item") else {
                    return out;
                };
                let done = kind == "item.completed";
                match item.get("type").and_then(|t| t.as_str()) {
                    Some("command_execution") if !done => {
                        let command = str_of(item, "command");
                        out.push(Activity::new("run", &command, detail_if_longer(&command)));
                    }
                    Some("command_execution") => {
                        let output = str_of(item, "aggregated_output");
                        let code = item.get("exit_code").and_then(|c| c.as_i64());
                        let failed = code.is_some_and(|c| c != 0);
                        let line = first_line(&output);
                        let title = match (code, line) {
                            (Some(c), "") if c != 0 => format!("Exit {c}"),
                            (Some(c), line) if c != 0 => format!("Exit {c}: {line}"),
                            (_, "") => "(no output)".to_string(),
                            (_, line) => line.to_string(),
                        };
                        out.push(Activity::new(
                            if failed { "error" } else { "output" },
                            title,
                            Some(output),
                        ));
                    }
                    Some("file_change") if done => {
                        for change in item
                            .get("changes")
                            .and_then(|c| c.as_array())
                            .into_iter()
                            .flatten()
                        {
                            let verb = match change.get("kind").and_then(|k| k.as_str()) {
                                Some("add") => "Add",
                                Some("delete") => "Delete",
                                _ => "Edit",
                            };
                            let path = shown_path(&str_of(change, "path"), dir);
                            let diff = change
                                .get("diff")
                                .or_else(|| change.get("unified_diff"))
                                .and_then(|d| d.as_str())
                                .map(str::to_string);
                            out.push(Activity::new("edit", format!("{verb} {path}"), diff));
                        }
                    }
                    Some("agent_message") if done => {
                        let text = str_of(item, "text");
                        if !text.trim().is_empty() {
                            out.push(Activity::new(
                                "say",
                                first_line(&text),
                                detail_if_longer(&text),
                            ));
                        }
                    }
                    Some("reasoning") if done => {
                        let text = str_of(item, "text");
                        if !text.trim().is_empty() {
                            let title = first_line(&text).trim_matches('*').trim().to_string();
                            out.push(Activity::new("plan", title, detail_if_longer(&text)));
                        }
                    }
                    Some("todo_list") => {
                        let items = item.get("items").and_then(|i| i.as_array());
                        let detail = items.map(|items| {
                            items
                                .iter()
                                .map(|t| {
                                    let mark = if t.get("completed").and_then(|c| c.as_bool())
                                        == Some(true)
                                    {
                                        "[x]"
                                    } else {
                                        "[ ]"
                                    };
                                    format!("{mark} {}", str_of(t, "text"))
                                })
                                .collect::<Vec<_>>()
                                .join("\n")
                        });
                        out.push(Activity::new("plan", "Updated the plan", detail));
                    }
                    Some("web_search") if done => {
                        out.push(Activity::new(
                            "search",
                            format!("Web search: {}", str_of(item, "query")),
                            None,
                        ));
                    }
                    Some("mcp_tool_call") if !done => {
                        out.push(Activity::new(
                            "info",
                            format!("Using {}.{}", str_of(item, "server"), str_of(item, "tool")),
                            None,
                        ));
                    }
                    Some("error") => {
                        let message = str_of(item, "message");
                        if !is_codex_warning(&message) && !message.trim().is_empty() {
                            out.push(Activity::new(
                                "info",
                                first_line(&message),
                                detail_if_longer(&message),
                            ));
                        }
                    }
                    _ => {}
                }
            }
            // A stream-level notice, such as a reconnect.
            "error" => {
                let message = str_of(&v, "message");
                if !message.trim().is_empty() {
                    out.push(Activity::new("info", first_line(&message), None));
                }
            }
            "turn.failed" => {
                let message = v
                    .pointer("/error/message")
                    .and_then(|m| m.as_str())
                    .map(codex_error)
                    .unwrap_or_else(|| "The agent stopped with an error".to_string());
                out.push(Activity::new(
                    "error",
                    first_line(&message),
                    detail_if_longer(&message),
                ));
            }
            _ => {}
        },
    }
    out
}

/// Where a finished run leaves its job: a final message ending in a question
/// waits for the user; an error fails; anything else is done.
pub fn settle(text: Option<&str>, error: bool) -> (JobState, Option<String>, Option<String>) {
    let text = text.map(|t| t.trim()).filter(|t| !t.is_empty());
    if error {
        return (
            JobState::Failed,
            None,
            Some(shorten(
                text.unwrap_or("The agent stopped with an error"),
                MAX_SHOWN,
            )),
        );
    }
    match text {
        Some(t) if t.ends_with('?') => (JobState::NeedsYou, Some(shorten(t, MAX_SHOWN)), None),
        Some(t) => (JobState::Done, None, Some(shorten(t, MAX_SHOWN))),
        None => (JobState::Done, None, Some("Finished".to_string())),
    }
}

// --- What is installed ------------------------------------------------------

struct Installed {
    claude: Option<PathBuf>,
    codex: Option<PathBuf>,
    /// The user's login-shell PATH, so the agents find git, node and friends
    /// even though a menu-bar app starts with a bare PATH.
    path: Option<String>,
}

/// Ask the user's login shell where the agents live and what PATH it has.
/// Bounded: a slow or interactive profile is killed after
/// [`PROBE_TIMEOUT`] and the hard-coded locations are used instead.
fn login_shell_probe(shell: &str) -> Option<String> {
    let mut child = Command::new(shell)
        .args([
            "-lc",
            "printf '%s\\n%s\\n%s\\n' \"$(command -v claude)\" \"$(command -v codex)\" \"$PATH\"",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let started = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() < PROBE_TIMEOUT => {
                std::thread::sleep(std::time::Duration::from_millis(25))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let mut text = String::new();
    child.stdout.take()?.read_to_string(&mut text).ok()?;
    Some(text)
}

/// How long the login-shell probe may take.
const PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);

fn installed() -> &'static Installed {
    static INSTALLED: OnceLock<Installed> = OnceLock::new();
    INSTALLED.get_or_init(|| {
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_string());
        let out = login_shell_probe(&shell).unwrap_or_default();
        let mut lines = out.lines();
        let found = |line: Option<&str>| {
            line.map(str::trim)
                .filter(|l| l.starts_with('/'))
                .map(PathBuf::from)
                .filter(|p| p.exists())
        };
        let home = std::env::var("HOME").unwrap_or_default();
        let fallback = |name: &str| {
            [
                format!("{home}/.local/bin/{name}"),
                format!("{home}/.claude/local/{name}"),
                format!("/opt/homebrew/bin/{name}"),
                format!("/usr/local/bin/{name}"),
            ]
            .into_iter()
            .map(PathBuf::from)
            .find(|p| p.exists())
        };
        let claude = found(lines.next()).or_else(|| fallback("claude"));
        let codex = found(lines.next()).or_else(|| fallback("codex"));
        let path = lines
            .next()
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(str::to_string);
        Installed {
            claude,
            codex,
            path,
        }
    })
}

/// Whether AI Factory can run tasks: a coding agent is installed and
/// `KEEBYE_AI_FACTORY=off` does not send tasks to a Factory instead.
pub fn available() -> bool {
    if std::env::var("KEEBYE_AI_FACTORY").is_ok_and(|v| v == "off") {
        return false;
    }
    let i = installed();
    i.claude.is_some() || i.codex.is_some()
}

/// "AI Factory (Claude Code, Codex)": what Settings shows as found.
pub fn display_name() -> String {
    let i = installed();
    let agents: Vec<&str> = [
        i.claude.as_ref().map(|_| "Claude Code"),
        i.codex.as_ref().map(|_| "Codex"),
    ]
    .into_iter()
    .flatten()
    .collect();
    format!("{NAME} ({})", agents.join(", "))
}

// --- Projects ---------------------------------------------------------------

/// Git repositories one level under the home folder and the usual code
/// folders. The id is the absolute path; the name is the folder's name.
/// Folders in the home folder that macOS guards with a permission prompt.
const PROTECTED_HOME_FOLDERS: [&str; 8] = [
    "Desktop",
    "Documents",
    "Downloads",
    "Library",
    "Movies",
    "Music",
    "Pictures",
    "Public",
];

pub fn projects() -> Vec<Project> {
    let Ok(home) = std::env::var("HOME") else {
        return Vec::new();
    };
    let home = PathBuf::from(home);
    // No root under Documents, Desktop or Downloads: looking inside them makes
    // macOS ask the user for folder access.
    let roots = ["", "code", "projects", "src", "dev", "Developer"];
    let mut found: Vec<Project> = Vec::new();
    for root in roots {
        let dir = if root.is_empty() {
            home.clone()
        } else {
            home.join(root)
        };
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.')
                || (root.is_empty() && PROTECTED_HOME_FOLDERS.contains(&name.as_str()))
                || !path.is_dir()
                || !path.join(".git").exists()
            {
                continue;
            }
            let id = path.to_string_lossy().into_owned();
            if !found.iter().any(|p| p.id == id) {
                found.push(Project { id, name });
            }
        }
    }
    found.sort_by_key(|p| p.name.to_lowercase());
    found.truncate(MAX_PROJECTS);
    found
}

fn git_root(dir: &Path) -> Option<PathBuf> {
    let out = Command::new("git")
        .args(["rev-parse", "--show-toplevel"])
        .current_dir(dir)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| PathBuf::from(String::from_utf8_lossy(&out.stdout).trim()))
        .filter(|p| p.is_dir())
}

fn project_at(path: &Path) -> Project {
    Project {
        id: path.to_string_lossy().into_owned(),
        name: path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.to_string_lossy().into_owned()),
    }
}

// --- Drafts and jobs --------------------------------------------------------

struct Run {
    job: Job,
    agent: Agent,
    dir: PathBuf,
    autonomy: String,
    session: Option<String>,
    pid: Option<u32>,
    cancelled: bool,
    /// Bumped on every launch; a follow thread only updates the run it
    /// started, so a killed run can never overwrite its successor.
    generation: u64,
    /// Whether an agent process for this job is still running (set at spawn,
    /// cleared when its follow thread finishes).
    alive: bool,
    /// The last [`MAX_ACTIVITY`] activity lines.
    activity: VecDeque<ActivityLine>,
    /// The `seq` the next activity line gets.
    next_seq: u32,
}

impl Run {
    /// Append an activity line, dropping the oldest beyond [`MAX_ACTIVITY`].
    fn log(&mut self, line: Activity) {
        self.activity.push_back(ActivityLine {
            seq: self.next_seq,
            at: iso8601_utc(SystemTime::now()),
            kind: line.kind.to_string(),
            title: line.title,
            detail: line.detail,
        });
        self.next_seq = self.next_seq.wrapping_add(1);
        while self.activity.len() > MAX_ACTIVITY {
            self.activity.pop_front();
        }
    }

    fn info(&mut self, title: impl AsRef<str>) {
        self.log(Activity::new("info", title, None));
    }
}

#[derive(Default)]
struct Store {
    drafts: Vec<(Draft, Agent)>,
    runs: Vec<Run>,
    seq: u64,
}

fn store() -> MutexGuard<'static, Store> {
    static STORE: OnceLock<Mutex<Store>> = OnceLock::new();
    STORE
        .get_or_init(|| Mutex::new(Store::default()))
        .lock()
        .unwrap_or_else(|p| p.into_inner())
}

/// Unix time → `YYYY-MM-DDTHH:MM:SSZ` (UTC).
fn iso8601_utc(t: SystemTime) -> String {
    let secs = t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()) as i64;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Howard Hinnant's civil-from-days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rem / 3_600,
        rem % 3_600 / 60,
        rem % 60
    )
}

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or_default()
}

fn new_id(prefix: &str, store: &mut Store) -> String {
    store.seq += 1;
    format!("{prefix}-{}-{}", store.seq, now_ms())
}

fn touch(job: &mut Job) {
    job.updated_at = Some(iso8601_utc(SystemTime::now()));
}

/// Make a draft from spoken `text`. `hint` is Keebye's project guess (a
/// folder); `cwd` the focused terminal's folder; `task_agent` the setting
/// (see [`choose_agent`]). Nothing runs.
pub fn compose(
    text: &str,
    hint: Option<&str>,
    cwd: Option<&Path>,
    task_agent: &str,
) -> Result<Draft, String> {
    let i = installed();
    let agent = choose_agent(
        text,
        i.claude.is_some(),
        i.codex.is_some(),
        preferred_agent(task_agent),
    )
    .ok_or_else(|| "Install Claude Code or Codex to run tasks".to_string())?;
    let project = hint
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .or_else(|| cwd.and_then(git_root))
        .map(|p| project_at(&p));
    let task = strip_agent(text);
    let mut store = store();
    let draft = Draft {
        draft_id: new_id("d", &mut store),
        project,
        specialist: Some(agent.label().to_string()),
        label: label_for(&task),
        autonomy: guess_autonomy(&task).to_string(),
        task,
        question: None,
    };
    store.drafts.retain(|(d, _)| d.draft_id != draft.draft_id);
    if store.drafts.len() >= 32 {
        store.drafts.remove(0);
    }
    store.drafts.push((draft.clone(), agent));
    Ok(draft)
}

/// Start a draft. `project_id` (a folder) and `task` override the draft's.
/// Returns the job id and label.
pub fn start(
    draft_id: &str,
    project_id: Option<&str>,
    task: Option<&str>,
) -> Result<(String, String), String> {
    let (draft, agent) = store()
        .drafts
        .iter()
        .find(|(d, _)| d.draft_id == draft_id)
        .cloned()
        .ok_or_else(|| "That draft is gone. Compose the task again.".to_string())?;
    let dir = project_id
        .map(PathBuf::from)
        .or_else(|| draft.project.as_ref().map(|p| PathBuf::from(&p.id)))
        .filter(|p| p.is_dir())
        .ok_or_else(|| "Pick a project for this task".to_string())?;
    // Agents only run inside a git repository: never in the home folder or /.
    if git_root(&dir).is_none() {
        return Err("Pick a project that is a git repository".to_string());
    }
    let prompt = task
        .map(str::to_string)
        .unwrap_or_else(|| draft.task.clone());
    let label = if draft.label.is_empty() {
        label_for(&prompt)
    } else {
        draft.label.clone()
    };
    let job_id = {
        let mut store = store();
        let id = new_id("j", &mut store);
        let mut job = Job {
            id: id.clone(),
            label: label.clone(),
            project: Some(project_at(&dir).name),
            task: prompt.clone(),
            state: JobState::Running,
            question: None,
            summary: Some(format!("Starting {}…", agent.label())),
            updated_at: None,
        };
        touch(&mut job);
        let mut run = Run {
            job,
            agent,
            dir: dir.clone(),
            autonomy: draft.autonomy.clone(),
            session: None,
            pid: None,
            cancelled: false,
            generation: 0,
            alive: false,
            activity: VecDeque::new(),
            next_seq: 0,
        };
        run.info(format!(
            "Started {} in {}",
            agent.label(),
            project_at(&dir).name
        ));
        if store.runs.len() >= MAX_JOBS {
            // Make room by forgetting the oldest settled task; a running one
            // is never dropped (its process would keep going untracked).
            match store
                .runs
                .iter()
                .rposition(|r| !r.job.state.is_active() && !r.alive)
            {
                Some(oldest) => {
                    store.runs.remove(oldest);
                }
                None => {
                    return Err(format!(
                        "{MAX_JOBS} tasks are still running. Cancel one first."
                    ))
                }
            }
        }
        store.drafts.retain(|(d, _)| d.draft_id != draft_id);
        store.runs.insert(0, run);
        id
    };
    launch(&job_id, &prompt)?;
    Ok((job_id, label))
}

/// Jobs, newest first.
pub fn jobs() -> Vec<Job> {
    store().runs.iter().map(|r| r.job.clone()).collect()
}

pub fn job(job_id: &str) -> Result<Job, String> {
    store()
        .runs
        .iter()
        .find(|r| r.job.id == job_id)
        .map(|r| r.job.clone())
        .ok_or_else(|| "That task can't be found".to_string())
}

/// A job's activity lines with `seq >= since`, the `seq` to ask for next,
/// and whether the job is still running.
pub fn activity(job_id: &str, since: u32) -> Result<ActivityPage, String> {
    let store = store();
    let run = store
        .runs
        .iter()
        .find(|r| r.job.id == job_id)
        .ok_or_else(|| "That task can't be found".to_string())?;
    Ok(page_of(
        &run.activity,
        run.next_seq,
        since,
        run.job.state == JobState::Running,
    ))
}

/// The page of `lines` from `since` on.
fn page_of(lines: &VecDeque<ActivityLine>, next: u32, since: u32, running: bool) -> ActivityPage {
    ActivityPage {
        lines: lines.iter().filter(|l| l.seq >= since).cloned().collect(),
        next,
        running,
    }
}

/// `tasks_agents`'s answer: which agents are installed, the setting, and
/// which agent a task that names none would run on now.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct AgentsInfo {
    pub claude: bool,
    pub codex: bool,
    pub chosen: String,
    pub using: Option<String>,
}

/// [`AgentsInfo`] for the `task_agent` setting.
pub fn agents_info(task_agent: &str) -> AgentsInfo {
    let i = installed();
    agents_info_for(task_agent, i.claude.is_some(), i.codex.is_some())
}

fn agents_info_for(task_agent: &str, claude: bool, codex: bool) -> AgentsInfo {
    AgentsInfo {
        claude,
        codex,
        chosen: normalized_task_agent(task_agent).to_string(),
        using: choose_agent("", claude, codex, preferred_agent(task_agent))
            .map(|a| a.label().to_string()),
    }
}

/// Answer a job: the same conversation continues with `text`, at the level
/// the task was started with. An answer never raises what a task may do;
/// `_cap` is kept for the caller's signature.
pub fn respond(job_id: &str, text: &str, _cap: &str) -> Result<Job, String> {
    {
        let mut store = store();
        let run = store
            .runs
            .iter_mut()
            .find(|r| r.job.id == job_id)
            .ok_or_else(|| "That task can't be found".to_string())?;
        if run.job.state == JobState::Running {
            return Err("The agent is still working. Answer when it asks.".to_string());
        }
        if run.session.is_none() {
            return Err("This task can't be continued: the agent never started it".to_string());
        }
        if run.alive {
            return Err("The last run is still stopping. Try again in a moment.".to_string());
        }
        run.job.state = JobState::Running;
        run.job.question = None;
        run.job.summary = Some("Continuing with your answer…".to_string());
        run.cancelled = false;
        run.info("Continued with your answer");
        touch(&mut run.job);
    }
    launch(job_id, text)?;
    job(job_id)
}

/// Stop a job's agent. Idempotent.
pub fn cancel(job_id: &str) -> Result<Job, String> {
    let pid = {
        let mut store = store();
        let run = store
            .runs
            .iter_mut()
            .find(|r| r.job.id == job_id)
            .ok_or_else(|| "That task can't be found".to_string())?;
        if run.job.state.is_active() {
            run.cancelled = true;
            run.job.state = JobState::Cancelled;
            run.job.question = None;
            touch(&mut run.job);
            run.info("Cancelled");
        }
        run.pid.take()
    };
    if let Some(pid) = pid {
        // The CLI's own children (shells, test runners) are in its group.
        kill_group(pid);
    }
    job(job_id)
}

/// The command line for one run.
/// What a Claude Code task below the "edit_pr" level is told: it has no
/// shell. Headless runs cannot answer approval prompts, and any shell access
/// (even "read-only" commands, which take writing flags, or test runners,
/// which run code the agent just edited) would make the level meaningless.
const NO_SHELL_NOTE: &str = "You are running headless for Keebye without shell access. \
Use your file tools (Read, Grep, Glob, Edit, Write) only; do not try to run commands.";

fn command_for(run: &Run, binary: &Path, prompt: &str) -> Command {
    let mut cmd = Command::new(binary);
    match run.agent {
        Agent::Claude => {
            // Unknown levels fail closed to read-only planning.
            let mode = match run.autonomy.as_str() {
                "edit" => "acceptEdits",
                "edit_pr" => "bypassPermissions",
                _ => "plan",
            };
            cmd.args([
                "-p",
                "--output-format",
                "stream-json",
                "--verbose",
                "--permission-mode",
                mode,
            ]);
            if run.autonomy != "edit_pr" {
                cmd.args([
                    "--disallowedTools",
                    "Bash",
                    "--append-system-prompt",
                    NO_SHELL_NOTE,
                ]);
            }
            if let Some(session) = &run.session {
                cmd.args(["--resume", session]);
            }
            // `--` so a prompt starting with "-" is never read as an option.
            cmd.args(["--", prompt]);
            if let Ok(dir) = std::env::var("KEEBYE_CLAUDE_CONFIG_DIR") {
                cmd.env("CLAUDE_CONFIG_DIR", dir);
            }
        }
        Agent::Codex => {
            cmd.args(["exec", "--json", "--skip-git-repo-check"]);
            // Unknown levels fail closed to the read-only sandbox.
            match run.autonomy.as_str() {
                "edit" => cmd.args(["-s", "workspace-write"]),
                "edit_pr" => cmd.arg("--dangerously-bypass-approvals-and-sandbox"),
                _ => cmd.args(["-s", "read-only"]),
            };
            match &run.session {
                Some(session) => cmd.args(["resume", session, "--", prompt]),
                None => cmd.args(["--", prompt]),
            };
            if let Ok(dir) = std::env::var("KEEBYE_CODEX_HOME") {
                cmd.env("CODEX_HOME", dir);
            }
        }
    }
    cmd.current_dir(&run.dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(path) = &installed().path {
        cmd.env("PATH", path);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd
}

fn update(job_id: &str, f: impl FnOnce(&mut Run)) {
    let mut store = store();
    if let Some(run) = store.runs.iter_mut().find(|r| r.job.id == job_id) {
        f(run);
        touch(&mut run.job);
    }
}

/// [`update`], but only while `generation` is still the job's current run.
fn update_run(job_id: &str, generation: u64, f: impl FnOnce(&mut Run)) {
    update(job_id, |run| {
        if run.generation == generation {
            f(run);
        }
    });
}

/// Most bytes of an agent's stderr kept for the failure message.
const MAX_STDERR: u64 = 64 * 1024;

fn kill_group(pid: u32) {
    let _ = Command::new("/bin/kill")
        .args(["-TERM", &format!("-{pid}")])
        .stderr(Stdio::null())
        .status();
}

/// Spawn the agent for `job_id` with `prompt` and follow it on a thread.
fn launch(job_id: &str, prompt: &str) -> Result<(), String> {
    let (mut cmd, agent, generation) = {
        let mut store = store();
        let run = store
            .runs
            .iter_mut()
            .find(|r| r.job.id == job_id)
            .ok_or_else(|| "That task can't be found".to_string())?;
        run.generation += 1;
        let generation = run.generation;
        let i = installed();
        let binary = match run.agent {
            Agent::Claude => i.claude.clone(),
            Agent::Codex => i.codex.clone(),
        }
        .ok_or_else(|| format!("{} is not installed", run.agent.label()))?;
        (command_for(run, &binary, prompt), run.agent, generation)
    };
    let mut child = cmd.spawn().map_err(|e| {
        let why = format!("Couldn't start {}: {e}", agent.label());
        update(job_id, |run| {
            run.job.state = JobState::Failed;
            run.job.summary = Some(why.clone());
            run.log(Activity::new("error", &why, None));
        });
        why
    })?;
    let pid = child.id();
    let mut cancelled_meanwhile = false;
    update_run(job_id, generation, |run| {
        run.pid = Some(pid);
        run.alive = true;
        cancelled_meanwhile = run.cancelled;
    });
    if cancelled_meanwhile {
        // Cancelled between the spawn and storing the pid: stop it now.
        kill_group(pid);
    }
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let job_id = job_id.to_string();
    let dir = store()
        .runs
        .iter()
        .find(|r| r.job.id == job_id)
        .map(|r| r.dir.clone())
        .unwrap_or_default();
    std::thread::Builder::new()
        .name("keebye-agent-run".into())
        .spawn(move || {
            let err_tail = std::thread::spawn(move || {
                let mut text = String::new();
                if let Some(e) = stderr {
                    let _ = e.take(MAX_STDERR).read_to_string(&mut text);
                }
                text
            });
            let mut last_message: Option<String> = None;
            let mut finished: Option<(Option<String>, bool)> = None;
            if let Some(out) = stdout {
                for line in BufReader::new(out).lines().map_while(Result::ok) {
                    let lines = parse_activity(agent, &line, &dir);
                    if !lines.is_empty() {
                        update_run(&job_id, generation, |run| {
                            lines.into_iter().for_each(|l| run.log(l))
                        });
                    }
                    match parse_event(agent, &line) {
                        Event::Session(id) => {
                            update_run(&job_id, generation, |run| run.session = Some(id))
                        }
                        Event::Step(step) => update_run(&job_id, generation, |run| {
                            if run.job.state == JobState::Running {
                                run.job.summary = Some(shorten(&step, MAX_SHOWN));
                            }
                        }),
                        Event::Message(text) => {
                            update_run(&job_id, generation, |run| {
                                if run.job.state == JobState::Running {
                                    run.job.summary = Some(shorten(&text, MAX_SHOWN));
                                }
                            });
                            last_message = Some(text);
                        }
                        Event::Finished { text, error } => {
                            finished = Some((text.or_else(|| last_message.clone()), error));
                        }
                        Event::Nothing => {}
                    }
                }
            }
            let status = child.wait();
            let err_text = err_tail.join().unwrap_or_default();
            let mut alert = None;
            update_run(&job_id, generation, |run| {
                run.pid = None;
                run.alive = false;
                if run.cancelled {
                    run.job.state = JobState::Cancelled;
                    return;
                }
                let (text, error) = match finished.take() {
                    Some(done) => done,
                    None => {
                        let ok = status.as_ref().is_ok_and(|s| s.success());
                        let tail = err_text
                            .lines()
                            .rev()
                            .find(|l| !l.trim().is_empty())
                            .map(str::to_string);
                        (last_message.clone().or(tail), !ok)
                    }
                };
                let (state, question, summary) = settle(text.as_deref(), error);
                match state {
                    JobState::NeedsYou => run.info("Finished: waiting for your answer"),
                    JobState::Failed => run.log(Activity::new(
                        "error",
                        summary
                            .as_deref()
                            .unwrap_or("The agent stopped with an error"),
                        None,
                    )),
                    _ => run.info("Finished"),
                }
                alert = keebye_core::task_alerts::alert_line(
                    run.job.state,
                    state,
                    &keebye_core::task_alerts::spoken_name(
                        run.job.project.as_deref(),
                        &run.job.label,
                    ),
                );
                run.job.state = state;
                run.job.question = question;
                run.job.summary = summary;
            });
            // Outside the store's lock; the voice runs on its own thread.
            if let Some(line) = alert.filter(|_| VOICE_ALERTS.load(Ordering::SeqCst)) {
                crate::speak::say(line);
            }
        })
        .map_err(|e| format!("Couldn't follow the agent: {e}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn agent_events_use_utc() {
        use std::time::Duration;
        assert_eq!(iso8601_utc(UNIX_EPOCH), "1970-01-01T00:00:00Z");
        assert_eq!(
            iso8601_utc(UNIX_EPOCH + Duration::from_secs(1_791_882_000)),
            "2026-10-13T09:00:00Z"
        );
        assert_eq!(
            iso8601_utc(UNIX_EPOCH + Duration::from_secs(951_782_400)),
            "2000-02-29T00:00:00Z"
        );
    }

    use super::*;

    #[test]
    fn asking_to_publish_respects_negation() {
        assert_eq!(guess_autonomy("fix it and commit the change"), "edit_pr");
        assert_eq!(guess_autonomy("open a pull request for the fix"), "edit_pr");
        assert_eq!(guess_autonomy("fix it, but don't commit or push"), "edit");
        assert_eq!(guess_autonomy("fix it without pushing"), "edit");
        assert_eq!(guess_autonomy("fix the bug, do not push"), "edit");
        assert_eq!(guess_autonomy("never commit, just fix it"), "edit");
    }

    #[test]
    fn strip_agent_is_safe_on_any_unicode() {
        assert_eq!(strip_agent("Codex İİİİİİİİ"), "İİİİİİİİ");
        assert_eq!(strip_agent("Codex, fix İİİİ"), "Fix İİİİ");
        assert_eq!(
            strip_agent("Codex, rename İstanbul to x"),
            "Rename İstanbul to x"
        );
        assert_eq!(strip_agent("Claude ẞtraße"), "ẞtraße");
        assert_eq!(strip_agent("İstanbul fix"), "İstanbul fix");
    }

    #[test]
    fn agent_named_in_speech_wins_when_installed() {
        for preferred in [None, Some(Agent::Claude), Some(Agent::Codex)] {
            assert_eq!(
                choose_agent("ask Codex to add a test", true, true, preferred),
                Some(Agent::Codex)
            );
            assert_eq!(
                choose_agent("with claude, fix the pill", true, true, preferred),
                Some(Agent::Claude)
            );
        }
        assert_eq!(
            choose_agent("ask codex to add a test", true, false, None),
            Some(Agent::Claude)
        );
        assert_eq!(
            choose_agent("fix the pill", false, true, None),
            Some(Agent::Codex)
        );
        assert_eq!(choose_agent("fix the pill", false, false, None), None);
        // "codexes" is not the agent's name.
        assert_eq!(
            choose_agent("list the codexes", true, true, None),
            Some(Agent::Claude)
        );
    }

    #[test]
    fn the_setting_picks_the_agent_when_the_speech_names_none() {
        let codex = preferred_agent("codex");
        let claude = preferred_agent("claude");
        assert_eq!(codex, Some(Agent::Codex));
        assert_eq!(claude, Some(Agent::Claude));
        assert_eq!(
            choose_agent("fix the pill", true, true, codex),
            Some(Agent::Codex)
        );
        assert_eq!(
            choose_agent("fix the pill", true, true, claude),
            Some(Agent::Claude)
        );
        // Auto: Claude Code, then Codex.
        assert_eq!(
            choose_agent("fix the pill", true, true, None),
            Some(Agent::Claude)
        );
        // The chosen agent is not installed: fall back like auto.
        assert_eq!(
            choose_agent("fix the pill", true, false, codex),
            Some(Agent::Claude)
        );
        assert_eq!(
            choose_agent("fix the pill", false, true, claude),
            Some(Agent::Codex)
        );
        assert_eq!(choose_agent("fix the pill", false, false, codex), None);
        // The speech still wins over the setting.
        assert_eq!(
            choose_agent("with codex, fix it", true, true, claude),
            Some(Agent::Codex)
        );
        // Anything unknown is auto.
        for odd in ["auto", "", "Codex", "gemini"] {
            assert_eq!(preferred_agent(odd), None, "{odd}");
            assert_eq!(normalized_task_agent(odd), "auto", "{odd}");
        }
        assert_eq!(normalized_task_agent("codex"), "codex");
    }

    #[test]
    fn agents_info_says_what_a_task_would_run_on() {
        let info = agents_info_for("codex", true, true);
        assert_eq!(info.chosen, "codex");
        assert_eq!(info.using.as_deref(), Some("Codex"));
        let info = agents_info_for("codex", true, false);
        assert_eq!(info.using.as_deref(), Some("Claude Code"));
        let info = agents_info_for("weird", false, false);
        assert_eq!(info.chosen, "auto");
        assert_eq!(info.using, None);
        let json = serde_json::to_value(agents_info_for("auto", false, true)).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"claude": false, "codex": true, "chosen": "auto", "using": "Codex"})
        );
    }

    #[test]
    fn autonomy_follows_what_the_task_would_do() {
        assert_eq!(guess_autonomy("Explain how the hotkey tap works"), "read");
        assert_eq!(guess_autonomy("is the pill timer tested?"), "read");
        assert_eq!(guess_autonomy("add a test for the pill timer"), "edit");
        assert_eq!(guess_autonomy("fix it and commit the change"), "edit_pr");
        assert_eq!(guess_autonomy("open a pull request for the fix"), "edit_pr");
        assert_eq!(guess_autonomy("improve the print layout"), "edit");
    }

    #[test]
    fn agent_address_is_not_part_of_the_task() {
        assert_eq!(
            strip_agent("with Codex, fix the add function"),
            "Fix the add function"
        );
        assert_eq!(strip_agent("ask claude to add a test"), "Add a test");
        assert_eq!(strip_agent("codexify the build"), "codexify the build");
        assert_eq!(strip_agent("fix the add function"), "fix the add function");
        assert_eq!(strip_agent("codex"), "codex");
    }

    #[test]
    fn label_is_the_first_words() {
        assert_eq!(label_for("add a test"), "Add a test");
        assert_eq!(
            label_for("in keebye add a test for the pill timer please"),
            "In keebye add a test for the…"
        );
    }

    #[test]
    fn claude_events() {
        let init = r#"{"type":"system","subtype":"init","session_id":"abc"}"#;
        assert_eq!(
            parse_event(Agent::Claude, init),
            Event::Session("abc".into())
        );
        let hook = r#"{"type":"system","subtype":"hook_started","session_id":"abc"}"#;
        assert_eq!(parse_event(Agent::Claude, hook), Event::Nothing);
        let edit = r#"{"type":"assistant","message":{"content":[{"type":"text","text":"I'll fix it."},{"type":"tool_use","name":"Edit","input":{"file_path":"/x/src/pill.ts"}}]}}"#;
        assert_eq!(
            parse_event(Agent::Claude, edit),
            Event::Step("Editing pill.ts".into())
        );
        let bash = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Bash","input":{"command":"npm test"}}]}}"#;
        assert_eq!(
            parse_event(Agent::Claude, bash),
            Event::Step("Running: npm test".into())
        );
        let done =
            r#"{"type":"result","subtype":"success","is_error":false,"result":"Added the test."}"#;
        assert_eq!(
            parse_event(Agent::Claude, done),
            Event::Finished {
                text: Some("Added the test.".into()),
                error: false
            }
        );
        let failed = r#"{"type":"result","subtype":"success","is_error":true,"result":"Failed to authenticate"}"#;
        assert_eq!(
            parse_event(Agent::Claude, failed),
            Event::Finished {
                text: Some("Failed to authenticate".into()),
                error: true
            }
        );
    }

    #[test]
    fn codex_events() {
        let start = r#"{"type":"thread.started","thread_id":"t-1"}"#;
        assert_eq!(
            parse_event(Agent::Codex, start),
            Event::Session("t-1".into())
        );
        let cmd =
            r#"{"type":"item.started","item":{"type":"command_execution","command":"cargo test"}}"#;
        assert_eq!(
            parse_event(Agent::Codex, cmd),
            Event::Step("Running: cargo test".into())
        );
        let msg = r#"{"type":"item.completed","item":{"id":"item_0","type":"agent_message","text":"pong"}}"#;
        assert_eq!(
            parse_event(Agent::Codex, msg),
            Event::Message("pong".into())
        );
        let warn = r#"{"type":"item.completed","item":{"type":"error","message":"clamping hook timeout"}}"#;
        assert_eq!(parse_event(Agent::Codex, warn), Event::Nothing);
        let done = r#"{"type":"turn.completed","usage":{}}"#;
        assert_eq!(
            parse_event(Agent::Codex, done),
            Event::Finished {
                text: None,
                error: false
            }
        );
        let failed = r#"{"type":"turn.failed","error":{"message":"{\"type\":\"error\",\"error\":{\"message\":\"model not supported\"}}"}}"#;
        assert_eq!(
            parse_event(Agent::Codex, failed),
            Event::Finished {
                text: Some("model not supported".into()),
                error: true
            }
        );
    }

    fn dir() -> PathBuf {
        PathBuf::from("/repo")
    }

    fn kinds(lines: &[Activity]) -> Vec<&str> {
        lines.iter().map(|l| l.kind).collect()
    }

    #[test]
    fn claude_activity_says_runs_and_edits() {
        let line = r#"{"type":"assistant","message":{"content":[{"type":"text","text":"I'll fix the subtraction."},{"type":"tool_use","id":"t1","name":"Edit","input":{"file_path":"/repo/src/calc.py","old_string":"    return a - b","new_string":"    return a + b"}}]}}"#;
        let lines = parse_activity(Agent::Claude, line, &dir());
        assert_eq!(kinds(&lines), ["say", "edit"]);
        assert_eq!(lines[0].title, "I'll fix the subtraction.");
        assert_eq!(lines[0].detail, None);
        assert_eq!(lines[1].title, "Edit src/calc.py");
        assert_eq!(
            lines[1].detail.as_deref(),
            Some("-     return a - b\n+     return a + b")
        );

        let bash = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Bash","input":{"command":"python -m pytest -q","description":"Run the tests"}}]}}"#;
        let lines = parse_activity(Agent::Claude, bash, &dir());
        assert_eq!(kinds(&lines), ["run"]);
        assert_eq!(lines[0].title, "python -m pytest -q");
        assert_eq!(
            lines[0].detail.as_deref(),
            Some("Run the tests\n\npython -m pytest -q")
        );

        let write = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Write","input":{"file_path":"/elsewhere/new.txt","content":"one\ntwo"}}]}}"#;
        let lines = parse_activity(Agent::Claude, write, &dir());
        assert_eq!(lines[0].title, "Write /elsewhere/new.txt");
        assert_eq!(lines[0].detail.as_deref(), Some("+ one\n+ two"));

        let multi = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"MultiEdit","input":{"file_path":"/repo/a.rs","edits":[{"old_string":"a","new_string":"b"},{"old_string":"c","new_string":"d"}]}}]}}"#;
        let lines = parse_activity(Agent::Claude, multi, &dir());
        assert_eq!(lines[0].detail.as_deref(), Some("- a\n+ b\n@@\n- c\n+ d"));

        let others = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Read","input":{"file_path":"/repo/README.md"}},{"type":"tool_use","name":"Grep","input":{"pattern":"fn add","path":"/repo/src"}},{"type":"tool_use","name":"TodoWrite","input":{"todos":[{"content":"Fix add","status":"completed"},{"content":"Run tests","status":"in_progress"}]}}]}}"#;
        let lines = parse_activity(Agent::Claude, others, &dir());
        assert_eq!(kinds(&lines), ["read", "search", "plan"]);
        assert_eq!(lines[0].title, "Read README.md");
        assert_eq!(lines[1].title, "Search \"fn add\" in src");
        assert_eq!(
            lines[2].detail.as_deref(),
            Some("[x] Fix add\n[~] Run tests")
        );
    }

    #[test]
    fn claude_tool_results_are_output_in_either_shape() {
        let string = r#"{"type":"user","message":{"role":"user","content":[{"tool_use_id":"t1","type":"tool_result","content":"3 passed in 0.01s","is_error":false}]}}"#;
        let lines = parse_activity(Agent::Claude, string, &dir());
        assert_eq!(kinds(&lines), ["output"]);
        assert_eq!(lines[0].title, "3 passed in 0.01s");
        let array = r#"{"type":"user","message":{"role":"user","content":[{"tool_use_id":"t2","type":"tool_result","content":[{"type":"text","text":"\nline one\nline two"}]}]}}"#;
        let lines = parse_activity(Agent::Claude, array, &dir());
        assert_eq!(lines[0].title, "line one");
        assert_eq!(lines[0].detail.as_deref(), Some("\nline one\nline two"));
        let failed = r#"{"type":"user","message":{"content":[{"type":"tool_result","content":"Exit code 1\nboom","is_error":true}]}}"#;
        assert_eq!(
            kinds(&parse_activity(Agent::Claude, failed, &dir())),
            ["error"]
        );
        // The prompt echoed back as plain text is not activity.
        let prompt = r#"{"type":"user","message":{"content":"fix it"}}"#;
        assert!(parse_activity(Agent::Claude, prompt, &dir()).is_empty());
        // Neither is the init line, nor a successful result (already said).
        let init = r#"{"type":"system","subtype":"init","session_id":"abc"}"#;
        assert!(parse_activity(Agent::Claude, init, &dir()).is_empty());
        let done = r#"{"type":"result","subtype":"success","is_error":false,"result":"Done."}"#;
        assert!(parse_activity(Agent::Claude, done, &dir()).is_empty());
        let auth = r#"{"type":"result","subtype":"success","is_error":true,"result":"Failed to authenticate. API Error: 401"}"#;
        let lines = parse_activity(Agent::Claude, auth, &dir());
        assert_eq!(kinds(&lines), ["error"]);
        assert_eq!(lines[0].title, "Failed to authenticate. API Error: 401");
        assert!(parse_activity(Agent::Claude, "not json", &dir()).is_empty());
    }

    #[test]
    fn long_text_is_cut_to_size() {
        let long = "word ".repeat(2000);
        let line = serde_json::json!({"type":"assistant","message":{"content":[{"type":"text","text": long}]}}).to_string();
        let lines = parse_activity(Agent::Claude, &line, &dir());
        assert!(lines[0].title.chars().count() <= MAX_TITLE);
        assert!(lines[0].title.ends_with('…'));
        let detail = lines[0].detail.as_deref().unwrap();
        assert!(detail.len() <= MAX_DETAIL);
        assert!(detail.ends_with('…'));
        // A cut never splits a character.
        assert_eq!(clip("ééé", 5), "é…");
        assert_eq!(clip("abc", 5), "abc");
    }

    #[test]
    fn codex_activity() {
        let started = r#"{"type":"item.started","item":{"id":"item_1","type":"command_execution","command":"bash -lc 'cat calc.py'","aggregated_output":"","exit_code":null,"status":"in_progress"}}"#;
        let lines = parse_activity(Agent::Codex, started, &dir());
        assert_eq!(kinds(&lines), ["run"]);
        assert_eq!(lines[0].title, "bash -lc 'cat calc.py'");
        let completed = r#"{"type":"item.completed","item":{"id":"item_1","type":"command_execution","command":"bash -lc 'cat calc.py'","aggregated_output":"def add(a, b):\n    return a - b\n","exit_code":0,"status":"completed"}}"#;
        let lines = parse_activity(Agent::Codex, completed, &dir());
        assert_eq!(kinds(&lines), ["output"]);
        assert_eq!(lines[0].title, "def add(a, b):");
        assert_eq!(
            lines[0].detail.as_deref(),
            Some("def add(a, b):\n    return a - b")
        );
        let failed = r#"{"type":"item.completed","item":{"type":"command_execution","command":"pytest","aggregated_output":"","exit_code":5,"status":"failed"}}"#;
        let lines = parse_activity(Agent::Codex, failed, &dir());
        assert_eq!(kinds(&lines), ["error"]);
        assert_eq!(lines[0].title, "Exit 5");

        let change = r#"{"type":"item.completed","item":{"id":"item_2","type":"file_change","changes":[{"path":"/repo/calc.py","kind":"update"},{"path":"/repo/test_calc.py","kind":"add"}],"status":"completed"}}"#;
        let lines = parse_activity(Agent::Codex, change, &dir());
        assert_eq!(kinds(&lines), ["edit", "edit"]);
        assert_eq!(lines[0].title, "Edit calc.py");
        assert_eq!(lines[1].title, "Add test_calc.py");
        // Only the completed change is logged, not its start too.
        let change_started = change.replace("item.completed", "item.started");
        assert!(parse_activity(Agent::Codex, &change_started, &dir()).is_empty());

        let msg = r#"{"type":"item.completed","item":{"id":"item_3","type":"agent_message","text":"Fixed `add` to return a + b."}}"#;
        assert_eq!(kinds(&parse_activity(Agent::Codex, msg, &dir())), ["say"]);
        let thinking = r#"{"type":"item.completed","item":{"id":"item_0","type":"reasoning","text":"**Inspecting calc.py**"}}"#;
        let lines = parse_activity(Agent::Codex, thinking, &dir());
        assert_eq!(kinds(&lines), ["plan"]);
        assert_eq!(lines[0].title, "Inspecting calc.py");

        // A config warning at startup is not activity; an unknown error is info.
        let warn = r#"{"type":"item.completed","item":{"type":"error","message":"clamping hook timeout to 600s"}}"#;
        assert!(parse_activity(Agent::Codex, warn, &dir()).is_empty());
        let other = r#"{"type":"item.completed","item":{"type":"error","message":"MCP server docs failed to start"}}"#;
        assert_eq!(
            kinds(&parse_activity(Agent::Codex, other, &dir())),
            ["info"]
        );
        let reconnect = r#"{"type":"error","message":"Reconnecting... 1/5"}"#;
        assert_eq!(
            kinds(&parse_activity(Agent::Codex, reconnect, &dir())),
            ["info"]
        );
        let turn_failed = r#"{"type":"turn.failed","error":{"message":"{\"type\":\"error\",\"error\":{\"message\":\"model not supported\"}}"}}"#;
        let lines = parse_activity(Agent::Codex, turn_failed, &dir());
        assert_eq!(kinds(&lines), ["error"]);
        assert_eq!(lines[0].title, "model not supported");
        for quiet in [
            r#"{"type":"thread.started","thread_id":"t-1"}"#,
            r#"{"type":"turn.started"}"#,
            r#"{"type":"turn.completed","usage":{}}"#,
        ] {
            assert!(
                parse_activity(Agent::Codex, quiet, &dir()).is_empty(),
                "{quiet}"
            );
        }
    }

    fn test_run() -> Run {
        Run {
            job: Job {
                id: "j".into(),
                label: "l".into(),
                project: None,
                task: "t".into(),
                state: JobState::Running,
                question: None,
                summary: None,
                updated_at: None,
            },
            agent: Agent::Codex,
            dir: dir(),
            autonomy: "edit".into(),
            session: None,
            pid: None,
            cancelled: false,
            activity: VecDeque::new(),
            next_seq: 0,
            generation: 0,
            alive: false,
        }
    }

    #[test]
    fn the_activity_log_is_capped_and_keeps_counting() {
        let mut run = test_run();
        for i in 0..MAX_ACTIVITY + 50 {
            run.info(format!("line {i}"));
        }
        assert_eq!(run.activity.len(), MAX_ACTIVITY);
        assert_eq!(run.activity.front().unwrap().seq, 50);
        assert_eq!(run.next_seq as usize, MAX_ACTIVITY + 50);
        // Asking from an old seq gets what is kept; from the end, nothing.
        let page = page_of(&run.activity, run.next_seq, 0, true);
        assert_eq!(page.lines.len(), MAX_ACTIVITY);
        assert_eq!(page.next, run.next_seq);
        assert!(page.running);
        let page = page_of(&run.activity, run.next_seq, 440, false);
        assert_eq!(page.lines.len(), 10);
        assert_eq!(page.lines[0].title, "line 440");
        assert!(page_of(&run.activity, run.next_seq, run.next_seq, false)
            .lines
            .is_empty());
        let json = serde_json::to_value(&page.lines[0]).unwrap();
        assert_eq!(json["kind"], "info");
        assert_eq!(json["seq"], 440);
        assert_eq!(json["detail"], serde_json::Value::Null);
        assert!(json.get("at").is_some());
    }

    #[test]
    fn a_closing_question_waits_for_the_user() {
        assert_eq!(settle(Some("Done. Tests pass."), false).0, JobState::Done);
        let (state, question, _) = settle(Some("Should I also update the docs?"), false);
        assert_eq!(state, JobState::NeedsYou);
        assert_eq!(question.as_deref(), Some("Should I also update the docs?"));
        assert_eq!(settle(Some("Is that right?"), true).0, JobState::Failed);
        assert_eq!(settle(None, false).0, JobState::Done);
    }
}
