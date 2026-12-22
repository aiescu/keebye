//! Factory's terminals: Claude Code, Codex or a shell, each in a project
//! folder, shown side by side in a window of their own.
//!
//! The programs belong to the app and not to the window, so closing it ends
//! none of them. The page only draws what they print and passes on the keys.
//! Every `terminals_*` command answers that window alone.

use std::path::PathBuf;

use keebye_core::autonomy::{Agent, Phase, Plan};
use serde::{Deserialize, Serialize};
use tauri::AppHandle;

use crate::local_agents::picker::ProjectOption;
use crate::windows::TERMINALS as WINDOW;

mod keys;
mod launch;
mod output;
mod pty;
mod tree;

/// How many terminals can be open side by side.
const MAX_TERMINALS: usize = 9;

const WRONG_WINDOW: &str = "Terminals can only be used from their own window";
const LATER: &str = "Terminals are not ready yet.";

/// What an agent may do without asking. Neither switches its own safety rules
/// off.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Access {
    /// The agent's own default: it asks before changes and commands.
    Ask,
    /// It works on without asking, inside its own safety rules.
    Auto,
}

/// What autonomous mode did.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Event {
    Limit,
    Continued,
    Repeated,
    NeedsYou,
    Finished,
    Stopped,
    Account,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LogEntry {
    /// Unix milliseconds.
    pub at: i64,
    pub what: Event,
    /// When the limit resets, in Unix seconds.
    pub until: Option<i64>,
}

/// A terminal as the page shows it.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Terminal {
    pub id: String,
    pub agent: Agent,
    /// The program's own title, or "".
    pub title: String,
    /// The folder's path.
    pub project: String,
    pub project_name: String,
    pub access: Access,
    pub running: bool,
    pub exit_code: Option<i32>,
    /// Unix milliseconds.
    pub started_at: i64,
    pub account: Option<String>,
    pub plan: Plan,
    pub phase: Phase,
    /// How many prompts Keebye sent on its own.
    pub sent: u32,
    /// Newest last.
    pub log: Vec<LogEntry>,
    /// The program takes several lines at once.
    pub bracketed: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenRequest {
    pub agent: Agent,
    /// The ID or the path of a listed project. "" is the home folder, which
    /// only a shell may open.
    pub project: String,
    pub access: Access,
    pub prompt: Option<String>,
    pub account: Option<String>,
    pub cols: u16,
    pub rows: u16,
}

/// Everything kept of a terminal's output. `seq` is the last output event that
/// is part of `data`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Attached {
    pub seq: u64,
    pub data: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Delivery {
    pub sent: Vec<String>,
    pub skipped: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AgentsHere {
    pub claude: bool,
    pub codex: bool,
    /// Why nothing can be opened, or `None`.
    pub blocked: Option<String>,
}

fn admit(caller: &str) -> Result<(), String> {
    crate::windows::only_from(caller, WINDOW, WRONG_WINDOW)
}

#[tauri::command]
pub fn terminals_list(webview: tauri::Webview) -> Result<Vec<Terminal>, String> {
    admit(webview.label())?;
    Ok(Vec::new())
}

#[tauri::command]
pub async fn terminals_open(
    app: AppHandle,
    webview: tauri::Webview,
    request: OpenRequest,
) -> Result<Terminal, String> {
    admit(webview.label())?;
    let _ = (app, request);
    Err(LATER.into())
}

#[tauri::command]
pub async fn terminals_attach(webview: tauri::Webview, id: String) -> Result<Attached, String> {
    admit(webview.label())?;
    let _ = id;
    Err(LATER.into())
}

#[tauri::command]
pub fn terminals_input(webview: tauri::Webview, id: String, data: String) -> Result<(), String> {
    admit(webview.label())?;
    let _ = (id, data);
    Err(LATER.into())
}

#[tauri::command]
pub fn terminals_resize(
    webview: tauri::Webview,
    id: String,
    cols: u16,
    rows: u16,
) -> Result<(), String> {
    admit(webview.label())?;
    let _ = (id, cols, rows);
    Err(LATER.into())
}

#[tauri::command]
pub fn terminals_send(
    webview: tauri::Webview,
    ids: Vec<String>,
    text: String,
) -> Result<Delivery, String> {
    admit(webview.label())?;
    let _ = (ids, text);
    Err(LATER.into())
}

#[tauri::command]
pub fn terminals_plan(webview: tauri::Webview, id: String, plan: Plan) -> Result<Terminal, String> {
    admit(webview.label())?;
    let _ = (id, plan);
    Err(LATER.into())
}

#[tauri::command]
pub async fn terminals_restart(
    app: AppHandle,
    webview: tauri::Webview,
    id: String,
    cols: u16,
    rows: u16,
) -> Result<Terminal, String> {
    admit(webview.label())?;
    let _ = (app, id, cols, rows);
    Err(LATER.into())
}

#[tauri::command]
pub fn terminals_close(webview: tauri::Webview, id: String) -> Result<(), String> {
    admit(webview.label())?;
    let _ = id;
    Err(LATER.into())
}

#[tauri::command]
pub fn terminals_focus(webview: tauri::Webview, id: Option<String>) -> Result<(), String> {
    admit(webview.label())?;
    let _ = id;
    Ok(())
}

#[tauri::command]
pub async fn terminals_projects(
    app: AppHandle,
    webview: tauri::Webview,
) -> Result<Vec<ProjectOption>, String> {
    admit(webview.label())?;
    let _ = app;
    Ok(Vec::new())
}

#[tauri::command]
pub async fn terminals_choose_project(
    app: AppHandle,
    webview: tauri::Webview,
) -> Result<Option<ProjectOption>, String> {
    admit(webview.label())?;
    let _ = app;
    Err(LATER.into())
}

#[tauri::command]
pub async fn terminals_agents(
    app: AppHandle,
    webview: tauri::Webview,
) -> Result<AgentsHere, String> {
    admit(webview.label())?;
    let _ = app;
    Ok(AgentsHere {
        claude: false,
        codex: false,
        blocked: Some(LATER.into()),
    })
}

// --- Dictation into a terminal ----------------------------------------------

/// The terminal that has the keyboard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Pane {
    pub id: String,
    /// The program in front in this terminal, like "claude" or "zsh".
    pub process: String,
    pub cwd: PathBuf,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PaneKey {
    Return,
    Escape,
}

/// The pane with the keyboard, while the terminals window is in front and the
/// pane's program runs.
pub(crate) fn focused_pane(app: &AppHandle) -> Option<Pane> {
    let _ = app;
    None
}

/// Give `text` to the pane's program. A line break never runs a command: it is
/// marked as pasted, or becomes a space.
pub(crate) fn type_words(app: &AppHandle, pane: &Pane, text: &str) -> bool {
    let _ = (app, pane, text);
    false
}

pub(crate) fn press(app: &AppHandle, pane: &Pane, key: PaneKey) -> bool {
    let _ = (app, pane, key);
    false
}

/// Whether the program hides what is typed, as a password prompt does. Always
/// `false` on Windows, where this cannot be seen.
pub(crate) fn hides_input(id: &str) -> bool {
    let _ = id;
    false
}

pub(crate) fn any_running() -> bool {
    false
}
