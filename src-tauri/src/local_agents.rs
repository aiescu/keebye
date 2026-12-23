//! Coding tasks use the selected agent's own CLI and account in a reviewed
//! project. Keebye keeps a bounded activity feed in memory for the dashboard.
//! Compose only prepares a draft. Start and follow-up are explicit requests.

use std::collections::VecDeque;
use std::path::Path;
#[cfg(test)]
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use keebye_core::autonomy::LimitKind;
use keebye_core::questions::asks_for_input;
use keebye_core::run_state::{self, Report, RunKind};
use keebye_core::task_limit::{self, Limit, Tries};
use keebye_core::tasks::{Draft, Job, JobState, Project, UsageLimit, Verification};
use serde::Serialize;

/// The name the dashboard shows for this target.
pub const NAME: &str = "Factory";
/// Most characters kept for a step or summary shown on the dashboard.
const MAX_SHOWN: usize = 600;
/// Most bytes kept of an agent's closing message, its answer or question.
const MAX_ANSWER: usize = 64 * 1024;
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

    /// What the page calls it.
    fn id(self) -> &'static str {
        match self {
            Agent::Claude => "claude",
            Agent::Codex => "codex",
        }
    }

    fn other(self) -> Self {
        match self {
            Agent::Claude => Agent::Codex,
            Agent::Codex => Agent::Claude,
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

/// Resolve an explicit, leading request first. Mentioning an assistant in the
/// body never reroutes the text, and a missing choice never changes providers.
pub fn choose_agent(
    text: &str,
    claude: bool,
    codex: bool,
    preferred: Option<Agent>,
) -> Option<Agent> {
    let choice = addressed_task(text).map(|(agent, _)| agent).or(preferred);
    match choice {
        Some(Agent::Claude) => claude.then_some(Agent::Claude),
        Some(Agent::Codex) => codex.then_some(Agent::Codex),
        None if claude => Some(Agent::Claude),
        None => codex.then_some(Agent::Codex),
    }
}

/// The most a spoken task would do: `read` unless it clearly asks for a change
/// (see [`keebye_core::task_access`]), `edit_pr` when it then speaks of
/// committing, pushing or a pull request, else `edit`.
pub fn guess_autonomy(text: &str) -> &'static str {
    if keebye_core::task_access::only_asks(text) {
        "read"
    } else if asks_to_publish(&text.to_lowercase()) {
        "edit_pr"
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

/// Recognition and stripping share exactly the same prefix and word boundary.
fn addressed_task(text: &str) -> Option<(Agent, &str)> {
    let text = text.trim();
    const LEADS: &[(&str, Agent)] = &[
        ("with codex", Agent::Codex),
        ("with claude code", Agent::Claude),
        ("with claude", Agent::Claude),
        ("ask codex to", Agent::Codex),
        ("ask claude code to", Agent::Claude),
        ("ask claude to", Agent::Claude),
        ("use codex to", Agent::Codex),
        ("use claude code to", Agent::Claude),
        ("use claude to", Agent::Claude),
        ("hey codex", Agent::Codex),
        ("hey claude code", Agent::Claude),
        ("hey claude", Agent::Claude),
        ("codex", Agent::Codex),
        ("claude code", Agent::Claude),
        ("claude", Agent::Claude),
    ];
    for &(prefix, agent) in LEADS {
        if text
            .get(..prefix.len())
            .is_some_and(|s| s.eq_ignore_ascii_case(prefix))
        {
            let tail = &text[prefix.len()..];
            let rest = tail.trim_start_matches(|c: char| c == ',' || c == ':' || c.is_whitespace());
            if rest.len() != tail.len() && !rest.is_empty() {
                return Some((agent, rest));
            }
        }
    }
    None
}

pub fn strip_agent(text: &str) -> String {
    let Some((_, rest)) = addressed_task(text) else {
        return text.trim().to_owned();
    };
    let mut chars = rest.chars();
    // An address usually precedes a sentence. Keep paths, flags and identifiers
    // case-sensitive if the first word contains punctuation.
    let first = rest.split_whitespace().next().unwrap_or_default();
    if first.chars().all(char::is_alphabetic) {
        if let Some(ch) = chars.next() {
            return ch.to_uppercase().collect::<String>() + chars.as_str();
        }
    }
    rest.to_string()
}

/// The project for the focused terminal's folder, when it is in a git repo.
pub fn terminal_project(cwd: &Path) -> Option<Project> {
    git_root(install::git(), cwd)
        .ok()
        .filter(|p| Repository::snapshot(p).is_some())
        .map(|p| project_at(&p))
}

/// Read one line of `agent`'s JSON event stream.
#[cfg(test)]
fn parse_event(agent: Agent, line: &str) -> Event {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
        return Event::Nothing;
    };
    event_for(agent, &v)
}

fn event_for(agent: Agent, v: &serde_json::Value) -> Event {
    let kind = v.get("type").and_then(|t| t.as_str()).unwrap_or("");
    let text_of =
        |v: &serde_json::Value, k: &str| v.get(k).and_then(|t| t.as_str()).map(str::to_string);
    match agent {
        Agent::Claude => match kind {
            "system" if v.get("subtype").and_then(|s| s.as_str()) == Some("init") => {
                text_of(v, "session_id").map_or(Event::Nothing, Event::Session)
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
                text: text_of(v, "result"),
                error: v.get("is_error").and_then(|e| e.as_bool()).unwrap_or(false)
                    || v.get("subtype").and_then(|s| s.as_str()) != Some("success"),
            },
            _ => Event::Nothing,
        },
        Agent::Codex => match kind {
            "thread.started" => text_of(v, "thread_id").map_or(Event::Nothing, Event::Session),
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

/// [`clip`] for a text that matters most at its end: the start is cut.
fn clip_start(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut start = text.len() - max.saturating_sub('…'.len_utf8());
    while !text.is_char_boundary(start) {
        start += 1;
    }
    format!("…{}", &text[start..])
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
#[cfg(test)]
fn parse_activity(agent: Agent, line: &str, dir: &Path) -> Vec<Activity> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else {
        return Vec::new();
    };
    activity_for(agent, &v, dir)
}

fn activity_for(agent: Agent, v: &serde_json::Value, dir: &Path) -> Vec<Activity> {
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
                    let text = str_of(v, "result");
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
                let message = str_of(v, "message");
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

/// A request for a decision waits for the user, even without a trailing
/// question mark. Errors take precedence over a question in a diagnostic.
/// The agent's own words are kept whole up to [`MAX_ANSWER`]. A message that
/// asks for something asks for it at the end.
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
        Some(t) if asks_for_input(t) => (JobState::NeedsYou, Some(clip_start(t, MAX_ANSWER)), None),
        Some(t) => (JobState::Done, None, Some(clip(t, MAX_ANSWER))),
        None => (JobState::Done, None, Some("Finished".to_string())),
    }
}

// --- What is installed ------------------------------------------------------

mod install;
use install::installed;
pub(crate) mod picker;
mod project;
use project::{git_root, Repository};

/// Git for a folder nobody has vetted, ready for a subcommand.
pub(crate) fn git() -> Option<std::process::Command> {
    let mut git = install::git()?.command();
    command::isolate_git(&mut git);
    Some(git)
}

/// An installed agent, for one of Factory's terminals.
pub(crate) struct Program {
    pub program: std::path::PathBuf,
    /// Comes before the agent's own options.
    pub args: Vec<std::ffi::OsString>,
    /// The PATH coding tasks get.
    pub path: Option<std::ffi::OsString>,
}

/// Looks an agent up as for a coding task. Starts nothing.
pub(crate) fn program(agent: Agent) -> Option<Program> {
    let found = installed();
    let binary = match agent {
        Agent::Claude => found.claude,
        Agent::Codex => found.codex,
    };
    let command = binary?.command();
    Some(Program {
        program: command.get_program().into(),
        args: command.get_args().map(Into::into).collect(),
        path: found.path,
    })
}

/// Where programs are looked for. An app started from the Finder knows fewer
/// folders than the person's own terminal.
pub(crate) fn search_path() -> Option<std::ffi::OsString> {
    installed().path
}

pub fn available() -> bool {
    let i = installed();
    i.claude.is_some() || i.codex.is_some()
}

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
    let Some(home) = dirs::home_dir() else {
        return Vec::new();
    };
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
        #[cfg(windows)]
        if !project::local::directory(&dir) {
            continue;
        }
        if !root.is_empty() && dir.is_symlink() {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.')
                || (root.is_empty()
                    && PROTECTED_HOME_FOLDERS
                        .iter()
                        .any(|n| n.eq_ignore_ascii_case(&name)))
                || !entry.file_type().is_ok_and(|t| t.is_dir())
            {
                continue;
            }
            #[cfg(windows)]
            if !project::local::directory_or_file(&path.join(".git")) {
                continue;
            }
            #[cfg(not(windows))]
            if !path.join(".git").exists() {
                continue;
            }
            let Some(id) = path.to_str() else { continue };
            if !found.iter().any(|p| p.id == id) {
                found.push(Project {
                    id: id.into(),
                    name,
                });
            }
        }
    }
    found.sort_by_key(|p| p.name.to_lowercase());
    found.truncate(MAX_PROJECTS);
    found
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
    /// The other agent, when it was installed too.
    other: Option<Agent>,
    /// What the card calls `project`.
    project_id: String,
    project: Repository,
    binary: install::Binary,
    path: Option<std::ffi::OsString>,
    scope: Scope,
    autonomy: String,
    session: Option<String>,
    /// The person asked for a review when the task is done.
    review: bool,
    /// Wait at a usage limit and go on after the reset.
    keep_going: bool,
    tries: Tries,
    retry_failed_checks: bool,
    child: Option<process::Cancellation>,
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

    /// `limit` for the page. `retry_at` is when Keebye goes on by itself.
    fn limited(&self, limit: &Limit, retry_at: Option<i64>) -> UsageLimit {
        // A reset says nothing about an empty purse.
        let resets_at = limit.resets_at.filter(|_| limit.kind != LimitKind::Pay);
        UsageLimit {
            resets_at: resets_at.map(iso8601_at),
            retry_at: retry_at.map(iso8601_at),
            other_agent: self.other.map(|agent| agent.label().to_owned()),
        }
    }

    /// The limit no longer holds the task up.
    fn go_on(&mut self) {
        self.job.limit = None;
        self.job.summary = Some("Continuing after the usage limit…".into());
        self.info("Continued after the usage limit");
        touch(&mut self.job);
    }

    /// The job for the page, with its agent and the access that a reply runs
    /// with too.
    fn shown(&self) -> Job {
        Job {
            autonomy: Some(self.autonomy.clone()),
            agent: Some(self.agent.id().into()),
            ..self.job.clone()
        }
    }
}

/// Keep drafts scoped to both the account and a particular enabled period.
/// A quick off/on toggle must not resurrect a compose already in flight.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Scope {
    epoch: u64,
    revision: u64,
}

struct Prepared {
    draft: Draft,
    agent: Agent,
    other: Option<Agent>,
    /// The task that ends when this one starts in its place.
    replaces: Option<String>,
    preference: Option<&'static str>,
    binary: install::Binary,
    path: Option<std::ffi::OsString>,
    projects: Vec<picker::Checkout>,
    scope: Scope,
    pending: bool,
}

#[derive(Default)]
struct Store {
    drafts: VecDeque<Prepared>,
    choices: picker::Choices,
    runs: Vec<Run>,
    last_project: Option<(Scope, String)>,
    revision: u64,
}

fn store() -> MutexGuard<'static, Store> {
    static STORE: OnceLock<Mutex<Store>> = OnceLock::new();
    STORE
        .get_or_init(|| Mutex::new(Store::default()))
        .lock()
        .unwrap_or_else(|p| p.into_inner())
}

/// Seconds since 1970. An alarm set on this clock is still right after the
/// computer slept.
pub(crate) fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// [`iso8601_utc`] for a time in the future, in Unix seconds.
fn iso8601_at(secs: i64) -> String {
    iso8601_utc(UNIX_EPOCH + Duration::from_secs(secs.max(0) as u64))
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

fn new_id(prefix: &str) -> String {
    format!("{prefix}-{}", uuid::Uuid::new_v4())
}

fn touch(job: &mut Job) {
    job.updated_at = Some(iso8601_utc(SystemTime::now()));
}

const MAX_DRAFTS: usize = 32;
const STALE: &str = "That draft is gone. Compose the task again.";

pub fn scope(epoch: u64) -> Scope {
    Scope {
        epoch,
        revision: store().revision,
    }
}

pub fn last_project(scope: Scope) -> Option<String> {
    store()
        .last_project
        .as_ref()
        .filter(|(who, _)| *who == scope)
        .map(|(_, project)| project.clone())
}

/// The dashboard can drain multiple voice drafts on opening. Pending and
/// start share the same bounded queue, so no stale IDs or duplicate text.
pub fn take_pending(scope: Scope) -> Option<Draft> {
    let mut store = store();
    let prepared = store
        .drafts
        .iter_mut()
        .find(|p| p.scope == scope && p.pending)?;
    prepared.pending = false;
    Some(prepared.draft.clone())
}

#[derive(Clone, Copy)]
pub struct VoiceDraft<'a> {
    pub active: &'a dyn Fn() -> bool,
    pub translated: bool,
}

/// Compose binds the CLI, permission ceiling, and native project choices.
/// The webview selects from this snapshot. No agent process runs here.
pub fn compose(
    text: &str,
    hint: Option<&str>,
    projects: &[Project],
    task_agent: &str,
    scope: Scope,
    voice: Option<VoiceDraft<'_>>,
) -> Result<Draft, String> {
    prepare(text, hint, projects, task_agent, scope, voice, installed())
}

fn prepare(
    text: &str,
    hint: Option<&str>,
    projects: &[Project],
    task_agent: &str,
    scope: Scope,
    voice: Option<VoiceDraft<'_>>,
    i: install::Installed,
) -> Result<Draft, String> {
    // A translated name may be invented or shortened. Show the entire
    // sentence for review and route only by the user's saved choice.
    let translated = voice.is_some_and(|v| v.translated);
    let address = if translated { "" } else { text };
    let explicit = addressed_task(address).map(|(agent, _)| agent);
    let agent = choose_agent(
        address,
        i.claude.is_some(),
        i.codex.is_some(),
        preferred_agent(task_agent),
    )
    .ok_or_else(|| match explicit.or_else(|| preferred_agent(task_agent)) {
        Some(agent) => unavailable(agent),
        None => "Connect Claude Code or Codex to run a coding task.".into(),
    })?;
    let task = if translated {
        text.trim().to_owned()
    } else {
        strip_agent(text)
    };
    let new = NewDraft {
        agent,
        preference: explicit
            .is_none()
            .then(|| normalized_task_agent(task_agent)),
        autonomy: guess_autonomy(&task),
        task,
        translated,
        hint: hint.map(str::to_owned),
        replaces: None,
    };
    enqueue(new, projects, scope, voice, i)
}

fn unavailable(agent: Agent) -> String {
    format!(
        "{} is unavailable. Choose a different agent or install it and try again.",
        agent.label()
    )
}

/// A new draft of a task that has ended: its text, project, agent and access,
/// for the person to review. With `switch`, a task at its usage limit goes to
/// the other agent instead, with a sentence about the work so far.
pub fn again(
    scope: Scope,
    job_id: &str,
    switch: bool,
    discovered: Vec<Project>,
) -> Result<Draft, String> {
    compose_again(scope, job_id, switch, discovered, installed())
}

fn compose_again(
    scope: Scope,
    job_id: &str,
    switch: bool,
    mut discovered: Vec<Project>,
    i: install::Installed,
) -> Result<Draft, String> {
    let (new, project) = {
        let store = store();
        let run = store
            .runs
            .iter()
            .find(|r| r.scope == scope && r.job.id == job_id)
            .ok_or_else(|| "That task can't be found".to_string())?;
        if switch && run.job.limit.is_none() {
            return Err("This task is not waiting at a usage limit.".into());
        }
        if !switch && run.job.state.is_active() {
            return Err("This task has not ended yet.".into());
        }
        let task = run.job.task.clone();
        let new = NewDraft {
            agent: if switch { run.agent.other() } else { run.agent },
            // The agent is part of the choice. The setting does not matter.
            preference: None,
            autonomy: match guess_autonomy(&task) {
                _ if run.autonomy == "read" => "read",
                "edit_pr" => "edit_pr",
                _ => "edit",
            },
            task: if switch {
                task_limit::handover(&task)
            } else {
                task
            },
            translated: false,
            hint: Some(run.project_id.clone()),
            replaces: switch.then(|| job_id.to_owned()),
        };
        (new, project_at(&run.project.dir))
    };
    // The focused terminal may have led to it, which no search finds again.
    discovered.push(project);
    let projects: Vec<_> = picker::list(Some(scope), discovered)
        .into_iter()
        .map(|choice| choice.project)
        .collect();
    enqueue(new, &projects, scope, None, i)
}

/// What a draft is made of once its agent, text and access are known.
struct NewDraft {
    task: String,
    agent: Agent,
    preference: Option<&'static str>,
    autonomy: &'static str,
    translated: bool,
    hint: Option<String>,
    replaces: Option<String>,
}

fn enqueue(
    new: NewDraft,
    projects: &[Project],
    scope: Scope,
    voice: Option<VoiceDraft<'_>>,
    i: install::Installed,
) -> Result<Draft, String> {
    let (own, other) = match new.agent {
        Agent::Claude => (i.claude, i.codex),
        Agent::Codex => (i.codex, i.claude),
    };
    let binary = own.ok_or_else(|| unavailable(new.agent))?;
    let projects = picker::snapshots(scope, projects);
    let project = new
        .hint
        .and_then(|id| projects.iter().find(|p| p.id == id))
        .map(picker::Checkout::project);
    let draft = Draft {
        draft_id: new_id("d"),
        project,
        specialist: Some(new.agent.label().to_string()),
        translated: new.translated,
        label: label_for(&new.task),
        autonomy: new.autonomy.to_string(),
        task: new.task,
        question: None,
    };
    // Discovery and checkout resolution can outlive a pause. Check once
    // they finish, before acquiring the store lock or claiming a queue slot.
    if voice.is_some_and(|v| !(v.active)()) {
        return Err("Dictation stopped. No task was added.".into());
    }
    let pending = voice.is_some();
    let mut store = store();
    if store.revision != scope.revision {
        return Err(STALE.into());
    }
    if store.drafts.len() >= MAX_DRAFTS {
        store.drafts.pop_front();
    }
    store.drafts.push_back(Prepared {
        draft: draft.clone(),
        agent: new.agent,
        other: other.map(|_| new.agent.other()),
        replaces: new.replaces,
        preference: new.preference,
        binary,
        path: i.path,
        projects,
        scope,
        pending,
    });
    Ok(draft)
}

/// `autonomy` is the access chosen on the card. It can lower a task to reading,
/// or allow local edits when the words did not clearly ask for any. Changing the
/// prompt, the preferred agent or a later reply never raises the access.
pub struct Start<'a> {
    pub draft_id: &'a str,
    pub project_id: &'a str,
    pub task: Option<&'a str>,
    pub task_agent: &'a str,
    pub autonomy: Option<&'a str>,
    pub confirmed: bool,
    pub cap: &'a str,
    pub verify: bool,
    pub retry_failed_checks: bool,
    /// Wait at the account's usage limit and go on after the reset.
    pub keep_going: bool,
    /// How often the prompt is sent, one of [`task_limit::ROUNDS`].
    pub times: u32,
}

impl Start<'_> {
    fn level(&self, draft: &Draft) -> Result<&'static str, String> {
        match (self.autonomy, draft.autonomy.as_str()) {
            (Some("read"), _) | (None, "read") => return Ok("read"),
            (Some("edit"), _) | (None, "edit" | "edit_pr") => {}
            _ => return Err("Choose read-only or compose a new edit task.".into()),
        }
        let prompt = self.task.unwrap_or(&draft.task);
        // Edits that go on without the person are always confirmed.
        if !self.confirmed
            && (self.keep_going
                || self.times > 1
                || !matches!(self.cap, "edit" | "edit_pr")
                || draft.autonomy == "edit_pr"
                || guess_autonomy(prompt) == "edit_pr")
        {
            return Err("This task goes beyond your limit. Confirm it to start.".into());
        }
        // Legacy edit_pr requests never confer publication rights.
        Ok("edit")
    }
}

/// A registered job, ready to launch.
#[derive(Debug)]
struct Reserved {
    id: String,
    label: String,
    prompt: String,
    /// The task that ends now that this one takes its place.
    replaces: Option<String>,
}

/// Validate filesystem identity without blocking cancellation, then claim
/// the draft and register its job under a single lock before spawning.
fn reserve(scope: Scope, request: Start<'_>) -> Result<Reserved, String> {
    if !task_limit::ROUNDS.contains(&request.times) {
        return Err("Choose how often to send this prompt again.".into());
    }
    let matches = |p: &Prepared| p.draft.draft_id == request.draft_id && p.scope == scope;
    let (project, level, prompt) = {
        let store = store();
        let prepared = store.drafts.iter().find(|p| matches(p)).ok_or(STALE)?;
        if prepared
            .preference
            .is_some_and(|p| p != normalized_task_agent(request.task_agent))
        {
            return Err("Your coding agent changed. Review a new draft before starting.".into());
        }
        let level = request.level(&prepared.draft)?;
        if request.retry_failed_checks
            && (!request.verify || level != "edit" || prepared.agent != Agent::Codex)
        {
            return Err(
                "Retry requires an editable task and a review that can run local checks.".into(),
            );
        }
        let prompt = request.task.unwrap_or(&prepared.draft.task).trim();
        if prompt.is_empty() || prompt.contains('\0') {
            return Err("Describe the task before continuing.".into());
        }
        if addressed_task(prompt).is_some_and(|(agent, _)| agent != prepared.agent) {
            return Err("The task names another agent. Compose it again to switch.".into());
        }
        let project = prepared
            .projects
            .iter()
            .find(|checkout| checkout.id == request.project_id)
            .ok_or("Choose a project from this draft's project list.")?;
        (project.repo.clone(), level, prompt.to_owned())
    };
    project.check()?;
    let label = label_for(&prompt);
    let mut store = store();
    let index = store.drafts.iter().position(matches).ok_or(STALE)?;
    if !store.drafts[index]
        .projects
        .iter()
        .any(|p| p.id == request.project_id && p.repo == project)
    {
        return Err(STALE.into());
    }
    if store.runs.len() >= MAX_JOBS {
        let oldest = store
            .runs
            .iter()
            .rposition(|r| !r.job.state.is_active() && !r.alive)
            .ok_or_else(|| format!("{MAX_JOBS} tasks are still running. Cancel one first."))?;
        store.runs.remove(oldest);
    }
    let prepared = store.drafts.remove(index).ok_or(STALE)?;
    let id = new_id("j");
    let agent = prepared.agent;
    let name = project_at(&project.dir).name;
    let mut job = Job {
        id: id.clone(),
        label: label.clone(),
        project: Some(name.clone()),
        task: prompt.clone(),
        state: JobState::Running,
        autonomy: None,
        agent: None,
        verification: request.verify.then_some(Verification::Pending),
        limit: None,
        round: (request.times > 1).then_some(1),
        rounds: (request.times > 1).then_some(request.times),
        question: None,
        summary: Some(format!("Starting {}…", agent.label())),
        updated_at: None,
    };
    touch(&mut job);
    let mut run = Run {
        job,
        agent,
        other: prepared.other,
        project_id: request.project_id.to_owned(),
        project,
        binary: prepared.binary,
        path: prepared.path,
        scope,
        autonomy: level.into(),
        session: None,
        review: request.verify,
        keep_going: request.keep_going,
        tries: Tries::default(),
        retry_failed_checks: request.retry_failed_checks,
        child: None,
        cancelled: false,
        generation: 0,
        alive: true,
        activity: VecDeque::new(),
        next_seq: 0,
    };
    run.info(format!("Started {} in {}", agent.label(), name));
    store.last_project = Some((scope, request.project_id.to_owned()));
    store.runs.insert(0, run);
    Ok(Reserved {
        id,
        label,
        prompt,
        replaces: prepared.replaces,
    })
}

pub fn start(context: Context, request: Start<'_>) -> Result<(String, String), String> {
    let new = reserve(context.scope, request)?;
    if let Some(old) = new.replaces {
        // Two agents must never work on the same task in the same folder. The
        // old one may be forgotten by now.
        let _ = cancel(context.scope, &old);
        // One that had already stopped at its limit could still be continued.
        let mut store = store();
        let old = |r: &&mut Run| r.scope == context.scope && r.job.id == old;
        if let Some(old) = store.runs.iter_mut().find(old) {
            old.job.limit = None;
        }
    }
    runner::launch(context, &new.id, new.prompt)?;
    Ok((new.id, new.label))
}

/// Jobs, newest first.
pub fn jobs(scope: Scope) -> Vec<Job> {
    store()
        .runs
        .iter()
        .filter(|r| r.scope == scope)
        .map(Run::shown)
        .collect()
}

/// How every task stands, newest first.
pub fn reports(scope: Scope) -> Vec<Report> {
    let unix = unix_now();
    let utc_offset = crate::insights::utc_offset(unix);
    let report = |run: &Run| {
        let (standing, line) = run_state::of_task(&run.job, unix, utc_offset);
        Report {
            id: run.job.id.clone(),
            kind: RunKind::Task,
            name: run.agent.label().to_owned(),
            project: run.job.project.clone().unwrap_or_default(),
            crew: None,
            state: standing.state,
            line,
            since_ms: unix * 1_000,
            why: standing.why,
        }
    };
    let store = store();
    let runs = store.runs.iter().filter(|run| run.scope == scope);
    runs.map(report).collect()
}

/// How many tasks run or wait for something. All of them end with Keebye.
pub fn open_tasks() -> usize {
    let store = store();
    let open = store.runs.iter().filter(|r| r.job.state.is_active());
    open.count()
}

fn job(scope: Scope, job_id: &str) -> Result<Job, String> {
    store()
        .runs
        .iter()
        .find(|r| r.scope == scope && r.job.id == job_id)
        .map(Run::shown)
        .ok_or_else(|| "That task can't be found".to_string())
}

/// A job's activity lines with `seq >= since`, the `seq` to ask for next,
/// and whether the job is still running.
pub fn activity(scope: Scope, job_id: &str, since: u32) -> Result<ActivityPage, String> {
    let store = store();
    let run = store
        .runs
        .iter()
        .find(|r| r.scope == scope && r.job.id == job_id)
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
/// the task was started with. Only a task waiting for an answer can resume.
pub fn respond(context: Context, job_id: &str, text: &str) -> Result<Job, String> {
    let scope = context.scope;
    {
        let mut store = store();
        let run = store
            .runs
            .iter_mut()
            .find(|r| r.scope == scope && r.job.id == job_id)
            .ok_or_else(|| "That task can't be found".to_string())?;
        if run.job.state != JobState::NeedsYou {
            return Err("Answer only when the agent asks a question.".to_string());
        }
        if run.session.is_none() {
            return Err("This task can't be continued: the agent never started it".to_string());
        }
        if run.alive {
            return Err("The last run is still stopping. Try again in a moment.".to_string());
        }
        run.job.state = JobState::Running;
        run.job.verification = None;
        run.review = false;
        // The question ended the rounds.
        run.job.round = None;
        run.job.rounds = None;
        run.tries = Tries::default();
        run.retry_failed_checks = false;
        run.alive = true;
        run.job.question = None;
        run.job.summary = Some("Continuing with your answer…".to_string());
        run.cancelled = false;
        run.info("Continued with your answer");
        touch(&mut run.job);
    }
    runner::launch(context, job_id, text.to_owned())?;
    job(scope, job_id)
}

/// Go on now with a task that waits or stopped at its account's usage limit:
/// the same conversation, project, agent and access.
pub fn continue_now(context: Context, job_id: &str) -> Result<Job, String> {
    let scope = context.scope;
    let prompt = {
        let mut store = store();
        let run = store
            .runs
            .iter_mut()
            .find(|r| r.scope == scope && r.job.id == job_id)
            .ok_or_else(|| "That task can't be found".to_string())?;
        if run.job.limit.is_none() {
            return Err("This task is not waiting at a usage limit.".to_string());
        }
        run.tries = Tries::default();
        if run.alive && run.job.state == JobState::Running {
            // Its supervisor waits and goes on as soon as the limit is off.
            run.go_on();
            if let Some(waiting) = &run.child {
                waiting.wake();
            }
            return Ok(run.shown());
        }
        if run.alive {
            return Err("The last run is still stopping. Try again in a moment.".to_string());
        }
        run.job.state = JobState::Running;
        if run.review {
            run.job.verification = Some(Verification::Pending);
        }
        run.alive = true;
        run.go_on();
        task_limit::resume_prompt(&run.job.task, run.session.is_some())
    };
    runner::launch(context, job_id, prompt)?;
    job(scope, job_id)
}

/// Stop a job's agent. Idempotent.
pub fn cancel(scope: Scope, job_id: &str) -> Result<Job, String> {
    let child = {
        let mut store = store();
        let run = store
            .runs
            .iter_mut()
            .find(|r| r.scope == scope && r.job.id == job_id)
            .ok_or_else(|| "That task can't be found".to_string())?;
        if run.job.state.is_active() {
            run.cancelled = true;
            run.job.state = JobState::Cancelled;
            run.job.question = None;
            run.job.limit = None;
            run.job.summary = Some("Cancelled".into());
            run.job.verification = match run.job.verification {
                Some(Verification::Pending) => Some(Verification::Skipped),
                Some(Verification::Running) => Some(Verification::Unverified),
                other => other,
            };
            touch(&mut run.job);
            run.info("Cancelled");
        }
        run.child.take()
    };
    if let Some(child) = child {
        child.stop();
    }
    job(scope, job_id)
}

/// Abort all children and forget account-bound data. Incrementing the
/// revision also invalidates an in-flight compose before it can enqueue.
pub fn revoke() {
    let runs = {
        let mut store = store();
        store.revision = store.revision.wrapping_add(1);
        store.drafts.clear();
        store.choices = picker::Choices::default();
        store.last_project = None;
        std::mem::take(&mut store.runs)
    };
    for child in runs.into_iter().filter_map(|run| run.child) {
        child.stop();
    }
}

/// A replacement login can complete between two polls, without either
/// poll observing a signed-out state. Only evict earlier generations so
/// that a late poll can never tear down a newer account's work.
pub fn revoke_superseded(scope: Scope) {
    let mut children = Vec::new();
    {
        let mut store = store();
        if scope.revision != store.revision {
            return;
        }
        store.drafts.retain(|d| d.scope.epoch >= scope.epoch);
        store.choices.supersede(scope);
        if store
            .last_project
            .as_ref()
            .is_some_and(|(who, _)| who.epoch < scope.epoch)
        {
            store.last_project = None;
        }
        store.runs.retain_mut(|run| {
            if run.scope.epoch >= scope.epoch {
                return true;
            }
            children.extend(run.child.take());
            false
        });
    }
    for child in children {
        child.stop();
    }
}

pub(crate) mod command;
pub(crate) mod process;
mod runner;
mod verification;
pub use runner::{Context, Permit};

#[cfg(test)]
mod runner_tests;

#[cfg(test)]
mod tests {
    #[test]
    fn agent_events_use_utc() {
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
    fn mentioning_an_assistant_in_the_task_does_not_change_the_recipient() {
        for text in [
            "Check the Codex integration",
            "Compare Claude and Codex",
            "Fix clod detection",
            "Do not use Codex",
        ] {
            assert_eq!(
                choose_agent(text, true, true, Some(Agent::Claude)),
                Some(Agent::Claude),
                "{text}"
            );
            assert_eq!(strip_agent(text), text);
        }
        assert_eq!(
            choose_agent("Use Claude Code to review it", false, true, None),
            None
        );
        assert_eq!(strip_agent("Use Claude Code to review it"), "Review it");
        assert_eq!(
            strip_agent("Claude, fix the Codex parser"),
            "Fix the Codex parser"
        );
        assert_eq!(
            choose_agent("Claude, fix the Codex parser", true, true, None),
            Some(Agent::Claude)
        );
        assert_eq!(strip_agent("Codex.exe must open"), "Codex.exe must open");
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
            None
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
        // An unavailable named agent must never select a different provider.
        assert_eq!(choose_agent("fix the pill", true, false, codex), None);
        assert_eq!(choose_agent("fix the pill", false, true, claude), None);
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
        assert_eq!(info.using, None);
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
        assert_eq!(guess_autonomy("What did the last commit change?"), "read");
        assert_eq!(
            guess_autonomy("Don't change anything, just tell me how to push this."),
            "read"
        );
        assert_eq!(guess_autonomy("add a test for the pill timer"), "edit");
        assert_eq!(guess_autonomy("fix it and commit the change"), "edit_pr");
        assert_eq!(guess_autonomy("open a pull request for the fix"), "edit_pr");
        assert_eq!(guess_autonomy("improve the print layout"), "edit");
        assert_eq!(
            guess_autonomy("Can you fix the failing login test?"),
            "edit"
        );
        assert_eq!(
            guess_autonomy("Can you fix the login test and commit it?"),
            "edit_pr"
        );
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

    pub(super) fn test_run() -> Run {
        Run {
            job: Job {
                id: "j".into(),
                label: "l".into(),
                project: None,
                task: "t".into(),
                state: JobState::Running,
                autonomy: None,
                agent: None,
                verification: None,
                limit: None,
                round: None,
                rounds: None,
                question: None,
                summary: None,
                updated_at: None,
            },
            agent: Agent::Codex,
            other: None,
            project_id: "p".into(),
            project: Repository::fixture(dir()),
            binary: install::Binary::native("fixture".into()),
            path: None,
            scope: scope(0),
            autonomy: "edit".into(),
            session: None,
            review: false,
            keep_going: false,
            tries: Tries::default(),
            retry_failed_checks: false,
            child: None,
            cancelled: false,
            activity: VecDeque::new(),
            next_seq: 0,
            generation: 0,
            alive: false,
        }
    }

    #[test]
    fn a_job_shows_its_agent_and_the_access_its_replies_run_with() {
        let mut run = test_run();
        run.autonomy = "read".into();
        let shown = serde_json::to_value(run.shown()).unwrap();
        assert_eq!(shown["autonomy"], "read");
        assert_eq!(shown["agent"], "codex");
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
        let quoted = "The dialog now asks \"Delete this project?\" first.";
        assert_eq!(settle(Some(quoted), false).0, JobState::Done);
        let (state, question, _) = settle(Some("Should I also update the docs?"), false);
        assert_eq!(state, JobState::NeedsYou);
        assert_eq!(question.as_deref(), Some("Should I also update the docs?"));
        assert_eq!(settle(Some("Is that right?"), true).0, JobState::Failed);
        assert_eq!(settle(None, false).0, JobState::Done);
    }

    #[test]
    fn a_long_message_keeps_the_question_it_ends_with() {
        let question = "Should I delete the old sessions table, or keep both?";
        let findings = "Nothing reads this table.\n".repeat(40);
        let message = format!("{findings}\n{question}");
        let (state, shown, _) = settle(Some(&message), false);
        assert_eq!(state, JobState::NeedsYou);
        assert_eq!(shown.as_deref(), Some(message.as_str()));
        let (state, _, shown) = settle(Some(&findings), false);
        assert_eq!(state, JobState::Done);
        assert_eq!(shown.as_deref(), Some(findings.trim()));
        // Over the limit a question loses its start and an answer its end.
        let endless = "é ".repeat(MAX_ANSWER);
        let shown = settle(Some(&format!("{endless}{question}")), false)
            .1
            .unwrap();
        assert!(shown.starts_with('…') && shown.ends_with(question));
        assert!(shown.len() <= MAX_ANSWER);
        let shown = settle(Some(&endless), false).2.unwrap();
        assert!(shown.starts_with('é') && shown.ends_with('…'));
        assert!(shown.len() <= MAX_ANSWER);
    }
}
