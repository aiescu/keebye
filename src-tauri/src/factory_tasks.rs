//! Voice task drafts and dashboard commands. A gesture never starts a
//! process or answers an existing task. The local runner receives text only
//! after the user reviews and confirms the destination and project.
use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use keebye_core::tasks::{self, Draft, Job, Project};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::local_agents::{self, ActivityPage, AgentsInfo};

const MAX_TEXT_CHARS: usize = 4000;
const JOBS_LIMIT: usize = 20;
const POLL_EVERY: Duration = Duration::from_secs(2);
const DASHBOARD: &str = "settings";
const REMEMBERED_DRAFTS: usize = 32;
const WRONG_WINDOW: &str = "Tasks can only be worked from the Keebye dashboard";
const TURNED_OFF: &str = "Turn on Factory in Keebye to start a coding task.";

/// Whether a `tasks_*` command may run: only for the dashboard window
/// (`caller` is the invoking webview's label), and, where `needs_tasks_on`,
/// only while voice tasks are switched on. `Err` is the sentence the command
/// rejects with.
pub fn admit(caller: &str, tasks_on: bool, needs_tasks_on: bool) -> Result<(), String> {
    crate::windows::only_from(caller, DASHBOARD, WRONG_WINDOW)?;
    if needs_tasks_on && !tasks_on {
        return Err(TURNED_OFF.to_string());
    }
    Ok(())
}

/// What a Free account is told when it tries to start or answer work.
pub const TASKS_NEED_PRO: &str = "Coding tasks need a Keebye trial or Keebye Pro.";

/// [`admit`] for the commands that start or answer work (`tasks_compose`,
/// `tasks_start`, `tasks_respond`): voice tasks on, and a Pro account
/// (`pro` is the `aiFactory` capability). A Free account is told about Pro
/// first, because switching tasks on would not help it. Reading
/// (`tasks_status`, `tasks_list`, …) stays open to Free accounts.
pub fn admit_work(caller: &str, tasks_on: bool, pro: bool) -> Result<(), String> {
    crate::windows::only_from(caller, DASHBOARD, WRONG_WINDOW)?;
    if !pro {
        return Err(TASKS_NEED_PRO.to_string());
    }
    admit(caller, tasks_on, true)
}

/// [`admit`] for a command invoked through `webview`.
fn gate(app: &AppHandle, webview: &tauri::Webview, needs_tasks_on: bool) -> Result<(), String> {
    admit(webview.label(), feature_on(app), needs_tasks_on)
}

/// [`admit_work`] for a command invoked through `webview`.
fn gate_work(app: &AppHandle, webview: &tauri::Webview) -> Result<(), String> {
    admit_work(webview.label(), feature_on(app), ai_factory_pro(app))
}

/// The `aiFactory` capability of the signed-in account.
pub fn ai_factory_pro(app: &AppHandle) -> bool {
    app.try_state::<crate::auth::AuthState>()
        .is_some_and(|auth| auth.capabilities().ai_factory)
}

/// Bound the dashboard snapshot.
fn kept_jobs(mut jobs: Vec<Job>) -> Vec<Job> {
    jobs.truncate(JOBS_LIMIT);
    jobs
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Started {
    pub job_id: String,
    pub label: String,
}

/// A task preview with a local project hint.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Composed {
    #[serde(flatten)]
    pub draft: Draft,
    pub hint: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TasksStatus {
    pub available: bool,
    pub name: Option<String>,
}

pub fn validate_task_text(text: &str) -> Result<(), String> {
    if text.trim().is_empty() {
        return Err("Describe the task before continuing.".into());
    }
    if text.chars().count() > MAX_TEXT_CHARS || text.contains('\0') {
        return Err(format!(
            "Use up to {MAX_TEXT_CHARS} characters for this task."
        ));
    }
    Ok(())
}

pub fn compose_with_hint(
    text: &str,
    cwd: Option<&Path>,
    last: Option<&str>,
    task_agent: &str,
) -> Result<Composed, String> {
    validate_task_text(text)?;
    let mut projects = local_agents::projects();
    if let Some(here) = cwd.and_then(local_agents::terminal_project) {
        if !projects.iter().any(|p| p.id == here.id) {
            projects.push(here);
        }
    }
    let hint = tasks::project_hint(text, &projects, cwd, last);
    let draft = local_agents::compose(text, hint.as_deref(), cwd, task_agent)?;
    Ok(Composed { draft, hint })
}

#[derive(Default)]
struct Poller {
    running: bool,
    /// Set by a kick, cleared before each read: work may have appeared since
    /// the list the thread is about to judge.
    kicked: bool,
}

/// Voice-tasks state shared by the commands, the gesture and the poller.
/// Managed by Tauri next to `AppState`; holds no token and no task text
/// beyond a draft waiting for the dashboard.
#[derive(Default)]
pub struct TasksState {
    /// The project of the last task started, for the next hint.
    last_project: Mutex<Option<String>>,
    /// Recent drafts and the project selected for each.
    drafts: Mutex<Vec<(String, Option<String>)>>,
    /// How much each recent draft would do, for the limit check at start.
    levels: Mutex<Vec<(String, String)>>,
    /// A gesture's draft the dashboard has not been shown yet.
    pending: Mutex<Option<Composed>>,
    poller: Mutex<Poller>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

impl TasksState {
    fn last_project(&self) -> Option<String> {
        lock(&self.last_project).clone()
    }

    fn remember_draft(&self, draft: &Draft) {
        let mut drafts = lock(&self.drafts);
        drafts.retain(|(id, _)| *id != draft.draft_id);
        if drafts.len() >= REMEMBERED_DRAFTS {
            drafts.remove(0);
        }
        drafts.push((
            draft.draft_id.clone(),
            draft.project.as_ref().map(|p| p.id.clone()),
        ));
        let mut levels = lock(&self.levels);
        levels.retain(|(id, _)| *id != draft.draft_id);
        if levels.len() >= REMEMBERED_DRAFTS {
            levels.remove(0);
        }
        levels.push((draft.draft_id.clone(), draft.autonomy.clone()));
    }

    /// A draft was started: its project (or the override) is the last used.
    fn record_start(&self, draft_id: &str, project_override: Option<&str>) {
        let mut drafts = lock(&self.drafts);
        let drafted = drafts
            .iter()
            .position(|(id, _)| id == draft_id)
            .and_then(|i| drafts.remove(i).1);
        if let Some(project) = project_override.map(str::to_string).or(drafted) {
            *lock(&self.last_project) = Some(project);
        }
    }

    /// Whether starting `draft_id` under `cap` needs the user's second
    /// confirmation. A draft Keebye no longer remembers is treated as doing
    /// the most a task can, so forgetting never lowers the bar.
    fn beyond_limit(&self, draft_id: &str, cap: &str) -> bool {
        let level = lock(&self.levels)
            .iter()
            .find(|(id, _)| id == draft_id)
            .map(|(_, level)| level.clone())
            .unwrap_or_else(|| "edit_pr".to_string());
        tasks::needs_second_confirmation(&level, cap)
    }

    fn take_pending(&self) -> Option<Composed> {
        lock(&self.pending).take()
    }
}

fn state(app: &AppHandle) -> Result<tauri::State<'_, TasksState>, String> {
    app.try_state::<TasksState>()
        .ok_or_else(|| "Keebye is still starting — try again".to_string())
}

/// The `task_agent` setting; `"auto"` before the app state exists.
fn task_agent(app: &AppHandle) -> String {
    app.try_state::<crate::app_state::AppState>()
        .map(|s| s.task_agent())
        .unwrap_or_else(|| "auto".to_string())
}

/// Whether the user has enabled the Factory shortcut.
fn feature_on(app: &AppHandle) -> bool {
    app.try_state::<crate::app_state::AppState>()
        .is_some_and(|state| state.voice_tasks_on())
}

/// Store first, then notify. A newly opened webview also checks the slot after
/// it registers its listener, so no timeout or broadcast of the task is needed.
pub fn draft_from_gesture(app: &AppHandle, text: &str) -> Result<String, String> {
    let state = state(app)?;
    let cwd = crate::terminal::focused_cwd();
    let composed = compose_with_hint(
        text,
        cwd.as_deref(),
        state.last_project().as_deref(),
        &task_agent(app),
    )?;
    state.remember_draft(&composed.draft);
    *lock(&state.pending) = Some(composed);
    crate::windows::show_settings_deferred(app);
    let _ = app.emit_to(DASHBOARD, "task-draft-ready", ());
    Ok("Review your task in Keebye".into())
}

pub fn kick_poller(app: &AppHandle) {
    let Some(state) = app.try_state::<TasksState>() else {
        return;
    };
    if !feature_on(app) {
        return;
    }
    {
        let mut poller = lock(&state.poller);
        poller.kicked = true;
        if poller.running {
            return;
        }
        poller.running = true;
    }
    let thread_app = app.clone();
    let spawned = std::thread::Builder::new()
        .name("keebye-tasks-poll".into())
        .spawn(move || poll(&thread_app));
    if let Err(e) = spawned {
        eprintln!("keebye: failed to spawn tasks poller: {e}");
        lock(&state.poller).running = false;
    }
}

/// Refresh the dashboard only while a task is active.
fn poll(app: &AppHandle) {
    let Some(state) = app.try_state::<TasksState>() else {
        return;
    };
    let mut seen: Option<Vec<Job>> = None;

    loop {
        lock(&state.poller).kicked = false;
        let jobs = local_agents::jobs();
        if seen.as_ref().is_none_or(|before| *before != jobs) {
            let _ = app.emit_to(DASHBOARD, "tasks-changed", ());
        }
        let keep_going = tasks::should_poll(&jobs);
        seen = Some(jobs);
        if !keep_going {
            let mut poller = lock(&state.poller);
            if !poller.kicked {
                poller.running = false;
                return;
            }
        }
        std::thread::sleep(POLL_EVERY);
    }
}

pub fn status() -> TasksStatus {
    let available = local_agents::available();
    TasksStatus {
        available,
        name: available.then(local_agents::display_name),
    }
}

#[tauri::command]
pub fn tasks_status(app: AppHandle, webview: tauri::Webview) -> Result<TasksStatus, String> {
    gate(&app, &webview, false)?;
    Ok(status())
}

/// The projects a task can be started in.
#[tauri::command]
pub async fn tasks_projects(
    app: AppHandle,
    webview: tauri::Webview,
) -> Result<Vec<Project>, String> {
    gate(&app, &webview, true)?;
    Ok(local_agents::projects())
}

/// Compose a task from `text` with Keebye's project hint. Nothing starts.
#[tauri::command]
pub async fn tasks_compose(
    app: AppHandle,
    webview: tauri::Webview,
    state: tauri::State<'_, TasksState>,
    text: String,
) -> Result<Composed, String> {
    gate_work(&app, &webview)?;
    // The dashboard is usually in front when it calls this, so there is
    // rarely a terminal to read; the last project carries the hint then.
    let cwd = crate::terminal::focused_cwd();
    let last = state.last_project();
    let composed = compose_with_hint(&text, cwd.as_deref(), last.as_deref(), &task_agent(&app))?;
    state.remember_draft(&composed.draft);
    Ok(composed)
}

/// Start a confirmed draft, then follow its status.
#[tauri::command]
pub async fn tasks_start(
    app: AppHandle,
    webview: tauri::Webview,
    state: tauri::State<'_, TasksState>,
    draft_id: String,
    project_id: Option<String>,
    task: Option<String>,
    confirmed: Option<bool>,
) -> Result<Started, String> {
    gate_work(&app, &webview)?;
    // The dashboard asks twice for a task above the user's limit. The rule is
    // checked here as well, so nothing that can call this command skips it.
    let cap = app
        .try_state::<crate::app_state::AppState>()
        .map(|s| s.task_autonomy_cap())
        .unwrap_or_else(|| "read".to_string());
    if state.beyond_limit(&draft_id, &cap) && confirmed != Some(true) {
        return Err("This task goes beyond your limit. Confirm it to start.".to_string());
    }
    if let Some(text) = &task {
        validate_task_text(text)?;
    }
    let (job_id, label) = local_agents::start(&draft_id, project_id.as_deref(), task.as_deref())?;
    let started = Started { job_id, label };
    state.record_start(&draft_id, project_id.as_deref());
    kick_poller(&app);
    Ok(started)
}

/// Tasks started from Keebye, newest first.
#[tauri::command]
pub async fn tasks_list(app: AppHandle, webview: tauri::Webview) -> Result<Vec<Job>, String> {
    gate(&app, &webview, false)?;
    let jobs = kept_jobs(local_agents::jobs());
    if tasks::should_poll(&jobs) {
        kick_poller(&app);
    }
    Ok(jobs)
}

/// Answer a task that is waiting for the user.
#[tauri::command]
pub async fn tasks_respond(
    app: AppHandle,
    webview: tauri::Webview,
    job_id: String,
    text: String,
) -> Result<Job, String> {
    gate_work(&app, &webview)?;
    let cap = app
        .try_state::<crate::app_state::AppState>()
        .map(|s| s.task_autonomy_cap())
        .unwrap_or_else(|| "read".to_string());
    validate_task_text(&text)?;
    let job = local_agents::respond(&job_id, &text, &cap)?;
    kick_poller(&app);
    Ok(job)
}

/// Cancel a task.
#[tauri::command]
pub async fn tasks_cancel(
    app: AppHandle,
    webview: tauri::Webview,
    job_id: String,
) -> Result<Job, String> {
    gate(&app, &webview, false)?;
    local_agents::cancel(&job_id)
}

/// What a task's agent has been doing: the activity lines with
/// `seq >= since`, the `seq` to ask for next, and whether it still runs.
#[tauri::command]
pub fn tasks_activity(
    app: AppHandle,
    webview: tauri::Webview,
    job_id: String,
    since: u32,
) -> Result<ActivityPage, String> {
    gate(&app, &webview, true)?;
    local_agents::activity(&job_id, since)
}

/// Which coding agents are installed, the `task_agent` setting, and which
/// agent a task that names none would run on now. Answers with voice tasks
/// off too, so Settings can show the choice. Async: the first call probes the
/// login shell, which must not hold the main thread.
#[tauri::command]
pub async fn tasks_agents(app: AppHandle, webview: tauri::Webview) -> Result<AgentsInfo, String> {
    gate(&app, &webview, false)?;
    Ok(crate::local_agents::agents_info(&task_agent(&app)))
}

/// The gesture's draft that no dashboard has shown yet, if any; taking it
/// clears it. For a dashboard that was closed when the draft was made: call
/// once at boot, next to listening for `task-draft`.
#[tauri::command]
pub fn tasks_pending_draft(
    app: AppHandle,
    webview: tauri::Webview,
    state: tauri::State<'_, TasksState>,
) -> Result<Option<Composed>, String> {
    gate(&app, &webview, true)?;
    Ok(state.take_pending())
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_dashboard_may_work_tasks() {
        assert_eq!(admit("settings", true, true), Ok(()));
        // Every other window the app has, and one it does not.
        for caller in [
            "pill",
            "onboarding",
            "history",
            "login",
            "",
            "Settings",
            "settings2",
        ] {
            assert_eq!(
                admit(caller, true, true),
                Err(WRONG_WINDOW.to_string()),
                "{caller:?}"
            );
            // Not even the status read.
            assert!(admit(caller, true, false).is_err(), "{caller:?}");
        }
    }

    #[test]
    fn with_voice_tasks_off_only_the_status_is_answered() {
        // `tasks_status`: so the dashboard can say what is off.
        assert_eq!(admit("settings", false, false), Ok(()));
        // Everything else, `tasks_start` with `confirmed: true` included.
        assert_eq!(admit("settings", false, true), Err(TURNED_OFF.to_string()));
        assert!(TURNED_OFF.contains("Turn on Factory"));
        // The wrong window is told that, not how to switch tasks on.
        assert_eq!(admit("pill", false, true), Err(WRONG_WINDOW.to_string()));
    }

    #[test]
    fn starting_or_answering_work_needs_pro() {
        // compose / start / respond: Pro is told before the tasks switch.
        assert_eq!(admit_work("settings", true, true), Ok(()));
        assert_eq!(
            admit_work("settings", true, false),
            Err(TASKS_NEED_PRO.to_string())
        );
        assert_eq!(
            admit_work("settings", false, false),
            Err(TASKS_NEED_PRO.to_string())
        );
        assert_eq!(
            admit_work("settings", false, true),
            Err(TURNED_OFF.to_string())
        );
        assert_eq!(
            admit_work("pill", true, true),
            Err(WRONG_WINDOW.to_string())
        );
        assert!(TASKS_NEED_PRO.contains("Keebye Pro"));
        // Reading stays open to Free accounts.
        assert_eq!(admit("settings", true, true), Ok(()));
        assert_eq!(admit("settings", false, false), Ok(()));
    }

    #[test]
    fn a_job_list_keeps_no_more_than_it_asked_for() {
        let job = |n: usize| -> Job {
            serde_json::from_value(serde_json::json!({
                "id": format!("j{n}"), "label": "l", "project": "p", "task": "t",
                "state": "running", "updated_at": "2026-11-23T10:02:11Z",
            }))
            .unwrap()
        };
        let kept = kept_jobs((0..500).map(job).collect());
        assert_eq!(kept.len(), JOBS_LIMIT);
        assert_eq!(kept[0].id, "j0", "the newest, which come first");
        assert_eq!(kept_jobs((0..3).map(job).collect()).len(), 3);
    }

    fn draft(id: &str, project: Option<&str>) -> Draft {
        Draft {
            draft_id: id.to_string(),
            project: project.map(|p| Project {
                id: p.to_string(),
                name: p.to_string(),
            }),
            specialist: None,
            task: "t".to_string(),
            label: String::new(),
            autonomy: "edit".to_string(),
            question: None,
        }
    }

    #[test]
    fn starting_a_draft_records_its_project_as_last_used() {
        let state = TasksState::default();
        assert_eq!(state.last_project(), None);
        state.remember_draft(&draft("d1", Some("keebye")));
        state.remember_draft(&draft("d2", None));
        state.record_start("d2", None);
        assert_eq!(state.last_project(), None, "no project selected");
        state.record_start("d1", None);
        assert_eq!(state.last_project().as_deref(), Some("keebye"));
        state.record_start("unknown", None);
        assert_eq!(state.last_project().as_deref(), Some("keebye"));
        state.record_start("d3", Some("geek-bye"));
        assert_eq!(state.last_project().as_deref(), Some("geek-bye"));
    }

    #[test]
    fn a_draft_above_the_limit_or_forgotten_needs_confirmation() {
        let state = TasksState::default();
        state.remember_draft(&draft("d1", None)); // autonomy "edit"
        assert!(state.beyond_limit("d1", "read"));
        assert!(!state.beyond_limit("d1", "edit"));
        assert!(!state.beyond_limit("d1", "edit_pr"));
        // Never seen: treated as the most a task can do.
        assert!(state.beyond_limit("gone", "edit"));
        assert!(!state.beyond_limit("gone", "edit_pr"));
    }

    #[test]
    fn remembered_drafts_are_bounded() {
        let state = TasksState::default();
        for i in 0..REMEMBERED_DRAFTS + 5 {
            state.remember_draft(&draft(&format!("d{i}"), Some("p")));
        }
        assert_eq!(lock(&state.drafts).len(), REMEMBERED_DRAFTS);
        state.record_start("d0", None);
        assert_eq!(state.last_project(), None, "the oldest draft was dropped");
    }

    #[test]
    fn a_pending_draft_is_taken_once() {
        let state = TasksState::default();
        *lock(&state.pending) = Some(Composed {
            draft: draft("d1", None),
            hint: None,
        });
        assert!(state.take_pending().is_some());
        assert!(state.take_pending().is_none());
    }

    #[test]
    fn a_composed_draft_serialises_flat_with_its_hint() {
        let json = serde_json::to_value(Composed {
            draft: draft("d1", Some("keebye")),
            hint: Some("keebye".to_string()),
        })
        .unwrap();
        assert_eq!(json["draft_id"], "d1");
        assert_eq!(json["project"]["id"], "keebye");
        assert_eq!(json["hint"], "keebye");
        assert_eq!(json["question"], serde_json::Value::Null);
    }
}
