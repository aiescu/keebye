//! The runs of the Factory: which of them were open when Keebye closed, and how
//! each of them goes on.
//!
//! A run is a terminal with an agent in it. What is kept of one says who, where
//! and how far, never what the terminal showed. It belongs to the account that
//! opened it, and nothing here starts without a press of the person.

pub(crate) mod check;
pub(crate) mod instructions;
mod recorder;

use std::path::Path;
use std::sync::{Arc, OnceLock};

use keebye_core::autonomy::{Access, Agent};
use keebye_core::owner::Account;
use keebye_core::run_limits::Limits;
use keebye_core::run_record::{Entry, Here, Next, Record, State};
use serde::Serialize;
use tauri::{AppHandle, Manager};

use crate::db::Db;
use crate::factory_terminals::Terminal;
use crate::local_agents::picker;
use recorder::{Recorder, Surroundings};

const SIGNED_OUT: &str = "Sign in to see your runs.";
const GONE: &str = "This run is no longer in the list.";
const NO_STORE: &str = "Keebye cannot open its saved data right now. Try again in a moment.";

/// A run that was open when Keebye closed.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenRun {
    pub id: String,
    pub agent: Agent,
    pub access: Access,
    pub project: String,
    pub project_name: String,
    /// When Keebye last looked.
    pub state: State,
    /// Both in Unix milliseconds.
    pub opened_at: i64,
    pub last_at: i64,
    pub prompt: Option<String>,
    pub limits: Option<Limits>,
    pub log: Vec<Entry>,
    /// What "Continue" does: "resume", "fresh" or "blocked".
    pub next: &'static str,
    /// Says why it is not the same conversation, or why nothing can open.
    pub why: Option<String>,
    /// "Continue" also tells the agent to go on.
    pub goes_on: bool,
}

impl OpenRun {
    fn new(record: Record, here: Here) -> Self {
        let (next, why) = match record.next(here) {
            Next::Resume(_) => ("resume", None),
            Next::Fresh(why) => ("fresh", Some(why)),
            Next::Blocked(why) => ("blocked", Some(why)),
        };
        Self {
            goes_on: next == "resume" && record.goes_on(),
            id: record.id,
            agent: record.agent,
            access: record.access,
            project: record.project,
            project_name: record.project_name,
            state: record.state,
            opened_at: record.opened_at,
            last_at: record.last_at,
            prompt: record.prompt,
            limits: record.limits,
            log: record.journal,
            next,
            why,
        }
    }
}

/// The app, as the recorder knows it.
struct App(AppHandle);

impl Surroundings for App {
    fn who(&self) -> Option<Account> {
        crate::factory_terminals::who(&self.0)
    }

    fn db(&self) -> Option<Arc<Db>> {
        db(&self.0)
    }
}

static RECORDER: OnceLock<Recorder> = OnceLock::new();

pub(crate) fn recorder(app: &AppHandle) -> &'static Recorder {
    RECORDER.get_or_init(|| Recorder::new(App(app.clone())))
}

/// Keebye quits: what is still being written gets a moment.
pub(crate) fn settle() {
    if let Some(recorder) = RECORDER.get() {
        recorder.settle();
    }
}

/// The person signed `account` out themselves. A login that ran out is another
/// matter: its runs stay and wait for it.
pub(crate) fn signed_out(app: &AppHandle, account: String) {
    recorder(app).leave(account);
}

/// The account that is signed in.
pub(crate) fn account(app: &AppHandle) -> Option<String> {
    app.try_state::<crate::auth::AuthState>()?.account_key()
}

fn db(app: &AppHandle) -> Option<Arc<Db>> {
    app.try_state::<crate::app_state::AppState>()?.history_db()
}

/// What is there on this computer for a run.
pub(crate) fn here(record: &Record) -> Here {
    use crate::local_agents::{program, Agent as Tool};
    let tool = match record.agent {
        Agent::Claude => Some(Tool::Claude),
        Agent::Codex => Some(Tool::Codex),
        Agent::Shell => None,
    };
    Here {
        folder: picker::reopen(Path::new(&record.project)).is_ok(),
        program: tool.and_then(program).is_some(),
    }
}

/// The runs of the signed-in account.
fn runs(app: &AppHandle) -> Result<(String, Arc<Db>, Vec<Record>), String> {
    let account = account(app).ok_or(SIGNED_OUT)?;
    let (db, runs) = runs_of(app, &account)?;
    Ok((account, db, runs))
}

fn runs_of(app: &AppHandle, account: &str) -> Result<(Arc<Db>, Vec<Record>), String> {
    let db = db(app).ok_or(NO_STORE)?;
    recorder(app).settle();
    let runs = db.runs(account).map_err(|_| NO_STORE)?;
    Ok((db, runs))
}

/// The runs that are not open as a terminal.
fn closed(runs: Vec<Record>, open: &[String]) -> Vec<Record> {
    let closed = |run: &Record| !open.contains(&run.id);
    runs.into_iter().filter(closed).collect()
}

fn closed_ids(runs: Vec<Record>) -> Vec<String> {
    let closed = closed(runs, &crate::factory_terminals::open_ids());
    closed.into_iter().map(|run| run.id).collect()
}

#[tauri::command]
pub async fn runs_open(app: AppHandle, webview: tauri::Webview) -> Result<Vec<OpenRun>, String> {
    crate::factory_terminals::admit(&webview)?;
    let (_, _, runs) = runs(&app)?;
    let look = move || {
        let runs = closed(runs, &crate::factory_terminals::open_ids());
        let view = |run: Record| {
            let here = here(&run);
            OpenRun::new(run, here)
        };
        runs.into_iter().map(view).collect()
    };
    // Git looks at every folder.
    tauri::async_runtime::spawn_blocking(look)
        .await
        .map_err(|_| NO_STORE.into())
}

/// Opens a run again because the person pressed "Continue". It keeps its ID.
#[tauri::command]
pub async fn runs_continue(
    app: AppHandle,
    webview: tauri::Webview,
    id: String,
    cols: u16,
    rows: u16,
) -> Result<Terminal, String> {
    let (owner, _) = crate::factory_terminals::admit_owner(&app, &webview)?;
    let (_, runs) = runs_of(&app, owner.person())?;
    let run = runs.into_iter().find(|run| run.id == id).ok_or(GONE)?;
    crate::factory_terminals::go_on(app, run, cols, rows, owner).await
}

/// Sets how far a run may go by itself, or takes its limits away.
#[tauri::command]
pub async fn runs_limits(
    app: AppHandle,
    webview: tauri::Webview,
    id: String,
    limits: Option<Limits>,
) -> Result<Terminal, String> {
    crate::factory_terminals::limit(app, webview, id, limits).await
}

/// Forgets one run. The conversation stays in the agent's own files.
#[tauri::command]
pub async fn runs_remove(
    app: AppHandle,
    webview: tauri::Webview,
    id: String,
) -> Result<(), String> {
    crate::factory_terminals::admit(&webview)?;
    let (account, db, runs) = runs(&app)?;
    let mut ids = closed_ids(runs);
    ids.retain(|listed| *listed == id);
    if ids.is_empty() {
        return Err(GONE.into());
    }
    db.remove_runs(&account, &ids).map_err(|_| NO_STORE.into())
}

/// Forgets every run that is not open right now.
#[tauri::command]
pub async fn runs_remove_all(app: AppHandle, webview: tauri::Webview) -> Result<(), String> {
    crate::factory_terminals::admit(&webview)?;
    let (account, db, runs) = runs(&app)?;
    db.remove_runs(&account, &closed_ids(runs))
        .map_err(|_| NO_STORE.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use keebye_core::autonomy::Plan;

    pub(super) fn record(id: &str) -> Record {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        Record {
            id: id.into(),
            agent: Agent::Claude,
            access: Access::Ask,
            project: "/code/site".into(),
            project_name: "site".into(),
            conversation: Some("019fe8f3-e859-7f6d-90fd-b72a079d5050".into()),
            began: true,
            prompt: None,
            plan: Plan::default(),
            limits: None,
            used: 0,
            sent: 0,
            state: State::Working,
            journal: Vec::new(),
            opened_at: now,
            last_at: now,
        }
    }

    #[test]
    fn an_open_run_says_what_continue_will_do() {
        let ready = Here {
            folder: true,
            program: true,
        };
        let run = OpenRun::new(record("a"), ready);
        assert_eq!((run.next, run.why, run.goes_on), ("resume", None, true));
        // A new conversation has nothing to go on with.
        let unknown = Record {
            conversation: None,
            ..record("a")
        };
        let run = OpenRun::new(unknown, ready);
        assert_eq!((run.next, run.goes_on), ("fresh", false));
        assert!(run.why.is_some());
        let gone = Here {
            folder: false,
            ..ready
        };
        let run = OpenRun::new(record("a"), gone);
        assert_eq!((run.next, run.goes_on), ("blocked", false));
        let json = serde_json::to_value(&run).unwrap();
        for field in ["projectName", "openedAt", "lastAt", "goesOn", "log"] {
            assert!(json.get(field).is_some(), "{field}");
        }
    }

    #[test]
    fn a_folder_that_moved_is_noticed() {
        let mut run = record("a");
        run.project = "/nowhere/at/all".into();
        assert!(!here(&run).folder);
    }

    #[test]
    fn a_run_that_is_open_is_not_listed() {
        let runs = closed(vec![record("shown"), record("open")], &["open".into()]);
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].id, "shown");
    }
}
