//! Voice task drafts and dashboard commands. A gesture never starts a
//! process or answers an existing task. The local runner receives text only
//! after the user reviews and confirms the destination and project.
use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use keebye_core::tasks::{self, Draft, Job, Project};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::local_agents::{self, picker, ActivityPage, AgentsInfo, Permit};

const MAX_TEXT_CHARS: usize = 4000;
const JOBS_LIMIT: usize = 20;
const POLL_EVERY: Duration = Duration::from_secs(2);
/// The dashboard counts tasks, the Factory window works them.
const WINDOWS: [&str; 2] = [crate::windows::SETTINGS, crate::windows::TERMINALS];
const WRONG_WINDOW: &str = "Tasks can only be worked from Keebye's own Factory";

/// Whether a `tasks_*` command may run: only for the two [`WINDOWS`]
/// (`caller` is the invoking webview's label). `Err` is the sentence the
/// command rejects with. The switch for the second shortcut has no say here:
/// it decides what a key pair does, never whether a task may run.
pub fn admit(caller: &str) -> Result<(), String> {
    WINDOWS
        .contains(&caller)
        .then_some(())
        .ok_or_else(|| WRONG_WINDOW.to_string())
}

const SESSION_ENDED: &str = "The task was stopped because the session ended.";

/// What a Free account is told when it tries to start or answer work.
pub const TASKS_NEED_PRO: &str = "Coding tasks need Keebye Pro.";

/// [`admit`] for the commands that start or answer work (`tasks_compose`,
/// `tasks_start`, `tasks_respond`): a Pro account (`pro` is the `aiFactory`
/// capability). Reading (`tasks_status`, `tasks_list`, …) stays open to Free
/// accounts.
pub fn admit_work(caller: &str, pro: bool) -> Result<(), String> {
    admit(caller)?;
    pro.then_some(()).ok_or_else(|| TASKS_NEED_PRO.to_string())
}

/// [`admit_work`] for a command invoked through `webview`.
fn gate_work(app: &AppHandle, webview: &tauri::Webview) -> Result<local_agents::Scope, String> {
    let scope = work_scope(app);
    admit_work(webview.label(), scope.is_some()).map_err(|said| {
        if said == TASKS_NEED_PRO {
            need_pro(app).into()
        } else {
            said
        }
    })?;
    scope.ok_or_else(|| need_pro(app).into())
}

/// [`TASKS_NEED_PRO`], or that Pro is only paused.
pub(crate) fn need_pro(app: &AppHandle) -> &'static str {
    crate::auth::pro_refusal(app, TASKS_NEED_PRO)
}

/// Snapshot only a generation. Never hand a credential to an agent or webview.
pub(crate) fn signed_in(app: &AppHandle) -> Option<local_agents::Scope> {
    app.try_state::<crate::auth::AuthState>()?
        .session_epoch()
        .map(local_agents::scope)
}

pub(crate) fn work_scope(app: &AppHandle) -> Option<local_agents::Scope> {
    let auth = app.try_state::<crate::auth::AuthState>()?;
    let scope = || auth.task_session_epoch().map(local_agents::scope);
    let before = scope()?;
    (auth.capabilities().ai_factory && scope() == Some(before)).then_some(before)
}

/// Whether a task that `scope` started may go on. A login that ran out while
/// the computer slept, or a Pro that has to be checked again, is no reason to
/// drop it.
fn permit(app: &AppHandle, scope: local_agents::Scope) -> Permit {
    let Some(auth) = app.try_state::<crate::auth::AuthState>() else {
        return Permit::Closed(SESSION_ENDED);
    };
    let usable = auth.task_session_epoch().is_some();
    let refusal = auth.pro_refusal(TASKS_NEED_PRO);
    let open = work_scope(app) == Some(scope);
    let same = signed_in(app) == Some(scope);
    permit_for(open, same, usable, refusal, TASKS_NEED_PRO)
}

/// `needs` is what `refusal` says when Pro has ended and is not only paused.
pub(crate) fn permit_for(
    open: bool,
    same: bool,
    usable: bool,
    refusal: &'static str,
    needs: &'static str,
) -> Permit {
    match (open, same) {
        (true, _) => Permit::Open,
        (_, false) => Permit::Closed(SESSION_ENDED),
        _ if usable && refusal == needs => Permit::Closed(needs),
        _ => Permit::Paused,
    }
}

pub fn ai_factory_pro(app: &AppHandle) -> bool {
    work_scope(app).is_some()
}

fn runner_context(app: &AppHandle, scope: local_agents::Scope) -> local_agents::Context {
    let access = app.clone();
    let events = app.clone();
    let speaker = app.clone();
    let awake = Mutex::new(None);
    local_agents::Context {
        scope,
        permit: Box::new(move || permit(&access, scope)),
        changed: Box::new(move || {
            let _ = events.emit("tasks-changed", ());
        }),
        alert: Box::new(move |line| crate::notices::say(&speaker, line)),
        now: Box::new(local_agents::unix_now),
        pause: Box::new(std::thread::park_timeout),
        keep_awake: Box::new(move |on| {
            let mut held = awake.lock().unwrap_or_else(|p| p.into_inner());
            if !on {
                *held = None;
            } else if held.is_none() {
                *held = Some(crate::keep_awake::hold());
            }
        }),
    }
}

/// Called on sign-out and app exit. The next account never inherits pending
/// drafts, project history or agent conversations.
pub fn revoke(app: &AppHandle) {
    local_agents::revoke();
    if let Some(state) = app.try_state::<TasksState>() {
        *lock(&state.review) = Kept::default();
    }
    let _ = app.emit("tasks-changed", ());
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_detail: Option<String>,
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

fn composed(draft: Draft) -> Composed {
    let hint = draft.project.as_ref().map(|project| project.id.clone());
    let project_detail = picker::draft_detail(&draft);
    Composed {
        draft,
        hint,
        project_detail,
    }
}

fn compose_with_hint(
    text: &str,
    cwd: Option<&Path>,
    task_agent: &str,
    scope: local_agents::Scope,
    voice: Option<local_agents::VoiceDraft<'_>>,
) -> Result<Composed, String> {
    validate_task_text(text)?;
    let mut discovered = local_agents::projects();
    let here = cwd.and_then(local_agents::terminal_project);
    if let Some(here) = &here {
        discovered.push(here.clone());
    }
    let choices = picker::list(Some(scope), discovered);
    let here = here.and_then(|p| {
        choices
            .iter()
            .find(|c| Path::new(&c.detail) == Path::new(&p.id))
            .map(|c| c.project.id.clone())
    });
    let projects: Vec<Project> = choices.into_iter().map(|c| c.project).collect();
    let hint = if voice.is_some_and(|v| v.translated) {
        // Only a verified checkout in the focused terminal is reliable here.
        // Never guess a repository from translated words or the previous task.
        here
    } else {
        let task = local_agents::strip_agent(text);
        // An explicitly named project wins, then the actual terminal checkout
        // (including linked worktrees with duplicate names), then the last choice.
        tasks::project_hint(&task, &projects, None, None)
            .or(here)
            .or_else(|| {
                tasks::project_hint(
                    &task,
                    &projects,
                    cwd,
                    local_agents::last_project(scope).as_deref(),
                )
            })
    };
    local_agents::compose(text, hint.as_deref(), &projects, task_agent, scope, voice).map(composed)
}

#[derive(Default)]
struct Poller {
    running: bool,
    /// Set by a kick, cleared before each read: work may have appeared since
    /// the list the thread is about to judge.
    kicked: bool,
}

/// Native drafts and jobs share a single lock in the runner. Only polling
/// coordination is kept on the dashboard side.
#[derive(Default)]
pub struct TasksState {
    poller: Mutex<Poller>,
    review: Mutex<Kept>,
}

/// Longest open review that is kept, as the page writes it.
const MAX_REVIEW_BYTES: usize = 64 * 1024;

/// The page of the Factory goes with its window. The task that someone still
/// checks there waits here for the next page: in memory only, and only for the
/// session it was written in.
#[derive(Default)]
struct Kept(Option<(local_agents::Scope, String)>);

impl Kept {
    fn keep(&mut self, scope: local_agents::Scope, review: Option<String>) -> Result<(), String> {
        if review.as_ref().is_some_and(|r| r.len() > MAX_REVIEW_BYTES) {
            return Err("This task is too long to keep.".into());
        }
        self.0 = review.map(|review| (scope, review));
        Ok(())
    }

    fn read(&self, scope: local_agents::Scope) -> Option<String> {
        let (of, review) = self.0.as_ref()?;
        (*of == scope).then(|| review.clone())
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

/// The `task_agent` setting; `"auto"` before the app state exists.
fn task_agent(app: &AppHandle) -> String {
    app.try_state::<crate::app_state::AppState>()
        .map(|s| s.task_agent())
        .unwrap_or_else(|| "auto".to_string())
}

/// The agent chosen for one task, or the one from the settings.
fn agent_for(chosen: Option<&str>, usual: String) -> String {
    match chosen {
        Some(agent @ ("claude" | "codex")) => agent.into(),
        _ => usual,
    }
}

/// Store first, then notify. A newly opened webview also drains the queue after
/// it registers its listener, so no timeout or broadcast of the task is needed.
pub fn draft_from_gesture(
    app: &AppHandle,
    text: &str,
    voice: local_agents::VoiceDraft<'_>,
) -> Result<String, String> {
    let scope = work_scope(app).ok_or_else(|| need_pro(app))?;
    let cwd = crate::factory_terminals::focused_pane(app)
        .map(|pane| pane.cwd)
        .or_else(crate::terminal::focused_cwd);
    compose_with_hint(text, cwd.as_deref(), &task_agent(app), scope, Some(voice))?;
    if work_scope(app) != Some(scope) {
        return Err("The session changed. Dictate a new task.".into());
    }
    crate::windows::show_terminals_deferred(app);
    let _ = app.emit("task-draft-ready", ());
    Ok("Review your task in Keebye".into())
}

pub fn kick_poller(app: &AppHandle) {
    let Some(state) = app.try_state::<TasksState>() else {
        return;
    };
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

/// Tell the windows about tasks only while one is active.
fn poll(app: &AppHandle) {
    let Some(state) = app.try_state::<TasksState>() else {
        return;
    };
    let mut seen: Option<Vec<Job>> = None;

    loop {
        lock(&state.poller).kicked = false;
        let jobs = if let Some(scope) = signed_in(app) {
            local_agents::revoke_superseded(scope);
            local_agents::jobs(scope)
        } else {
            revoke(app);
            Vec::new()
        };
        if seen.as_ref().is_none_or(|before| *before != jobs) {
            let _ = app.emit("tasks-changed", ());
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
pub fn tasks_status(webview: tauri::Webview) -> Result<TasksStatus, String> {
    admit(webview.label())?;
    Ok(status())
}

/// The projects a task can be started in.
#[tauri::command]
pub async fn tasks_projects(
    app: AppHandle,
    webview: tauri::Webview,
) -> Result<Vec<picker::ProjectOption>, String> {
    admit(webview.label())?;
    let scope = work_scope(&app);
    let choices = picker::list(scope, local_agents::projects());
    if work_scope(&app) != scope {
        return Err("Your session changed. Refresh the projects list.".into());
    }
    Ok(choices)
}

const SESSION_CHANGED: &str = "Your session changed. Choose the project again.";

/// No file or path argument is accepted from a webview. A choice is only
/// available in the session that opened this dialog.
#[tauri::command]
pub async fn tasks_choose_project(
    app: AppHandle,
    webview: tauri::Webview,
    draft_id: Option<String>,
) -> Result<Option<picker::ProjectOption>, String> {
    choose_folder(app, webview, draft_id, picker::Kind::Checkout, gate_work).await
}

/// The folder dialog over the window that asks for it. `gate` says whether
/// that window may still choose, and for whom.
pub(crate) async fn choose_folder(
    app: AppHandle,
    webview: tauri::Webview,
    draft_id: Option<String>,
    kind: picker::Kind,
    gate: fn(&AppHandle, &tauri::Webview) -> Result<local_agents::Scope, String>,
) -> Result<Option<picker::ProjectOption>, String> {
    let scope = gate(&app, &webview)?;
    let window = webview.window();
    if !window.is_focused().unwrap_or(false) {
        return Err("Bring this window to the front before choosing a project.".into());
    }
    picker::ready(scope, draft_id.as_deref())?;
    let lease = picker::Lease::acquire()?;
    let (sender, receiver) = tokio::sync::oneshot::channel();
    let complete = move |result: picker::Selection| {
        let _ = sender.send((lease, result));
    };
    let owner = (app.clone(), webview.clone());
    let active = move || gate(&owner.0, &owner.1) == Ok(scope);

    #[cfg(target_os = "macos")]
    app.run_on_main_thread(move || {
        if !active() {
            return complete(Err(SESSION_CHANGED.into()));
        }
        let Ok(parent) = window.ns_window() else {
            return complete(Err(picker::UNAVAILABLE.into()));
        };
        // SAFETY: the live settings window owns this pointer, borrowed
        // synchronously on the main thread while attaching the sheet.
        unsafe { picker::macos::begin(parent, kind, complete) };
    })
    .map_err(|_| picker::UNAVAILABLE)?;

    #[cfg(windows)]
    {
        let parent = window.hwnd().map_err(|_| picker::UNAVAILABLE)?.0 as usize;
        std::thread::Builder::new()
            .name("project-picker".into())
            .spawn(move || {
                if !active() {
                    return complete(Err(SESSION_CHANGED.into()));
                }
                complete(picker::windows::pick(parent, kind));
            })
            .map_err(|_| picker::UNAVAILABLE)?;
    }
    let (lease, result) = receiver.await.map_err(|_| picker::UNAVAILABLE)?;
    tokio::task::spawn_blocking(move || {
        let _lease = lease;
        picker::finish(scope, draft_id.as_deref(), kind, result, || {
            if gate(&app, &webview)? != scope {
                return Err(SESSION_CHANGED.to_owned());
            }
            Ok(())
        })
    })
    .await
    .map_err(|_| picker::UNAVAILABLE)?
}

/// Compose a task from `text` with Keebye's project hint. Nothing starts.
/// With `again`, compose that earlier task once more, for the other agent if
/// `switch_agent` says so.
#[tauri::command]
pub async fn tasks_compose(
    app: AppHandle,
    webview: tauri::Webview,
    text: Option<String>,
    agent: Option<String>,
    again: Option<String>,
    switch_agent: Option<bool>,
) -> Result<Composed, String> {
    let scope = gate_work(&app, &webview)?;
    let composed = if let Some(job) = again {
        let projects = local_agents::projects();
        composed(local_agents::again(
            scope,
            &job,
            switch_agent.unwrap_or(false),
            projects,
        )?)
    } else {
        let cwd = crate::terminal::focused_cwd();
        let text = text.unwrap_or_default();
        let agent = agent_for(agent.as_deref(), task_agent(&app));
        compose_with_hint(&text, cwd.as_deref(), &agent, scope, None)?
    };
    if gate_work(&app, &webview)? != scope {
        return Err("The session changed. Compose a new task.".into());
    }
    Ok(composed)
}

/// Start a confirmed draft, then follow its status.
#[tauri::command]
#[allow(clippy::too_many_arguments)] // The webview sends flat, individually optional fields.
pub async fn tasks_start(
    app: AppHandle,
    webview: tauri::Webview,
    draft_id: String,
    project_id: Option<String>,
    task: Option<String>,
    confirmed: Option<bool>,
    autonomy: Option<String>,
    verify: Option<bool>,
    retry_failed_checks: Option<bool>,
    keep_going: Option<bool>,
    times: Option<u32>,
) -> Result<Started, String> {
    let scope = gate_work(&app, &webview)?;
    let cap = app
        .try_state::<crate::app_state::AppState>()
        .map(|s| s.task_autonomy_cap())
        .unwrap_or_else(|| "read".to_string());
    if let Some(text) = &task {
        validate_task_text(text)?;
    }
    let (job_id, label) = local_agents::start(
        runner_context(&app, scope),
        local_agents::Start {
            draft_id: &draft_id,
            project_id: project_id
                .as_deref()
                .ok_or("Pick a project for this task.")?,
            task: task.as_deref(),
            task_agent: &task_agent(&app),
            autonomy: autonomy.as_deref(),
            confirmed: confirmed.unwrap_or(false),
            cap: &cap,
            verify: verify.unwrap_or(false),
            retry_failed_checks: retry_failed_checks.unwrap_or(false),
            keep_going: keep_going.unwrap_or(false),
            times: times.unwrap_or(1),
        },
    )?;
    let started = Started { job_id, label };
    kick_poller(&app);
    Ok(started)
}

/// Tasks started from Keebye, newest first.
#[tauri::command]
pub async fn tasks_list(app: AppHandle, webview: tauri::Webview) -> Result<Vec<Job>, String> {
    admit(webview.label())?;
    let jobs = kept_jobs(signed_in(&app).map(local_agents::jobs).unwrap_or_default());
    if tasks::should_poll(&jobs) {
        kick_poller(&app);
    }
    Ok(jobs)
}

/// Answer a task that is waiting for the user. Without a text the person tells
/// a task at its usage limit to continue now.
#[tauri::command]
pub async fn tasks_respond(
    app: AppHandle,
    webview: tauri::Webview,
    job_id: String,
    text: Option<String>,
) -> Result<Job, String> {
    let scope = gate_work(&app, &webview)?;
    let context = runner_context(&app, scope);
    let job = match text {
        Some(text) => {
            validate_task_text(&text)?;
            local_agents::respond(context, &job_id, &text)?
        }
        None => local_agents::continue_now(context, &job_id)?,
    };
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
    admit(webview.label())?;
    let job = local_agents::cancel(signed_in(&app).ok_or("Sign in to see this task.")?, &job_id)?;
    let _ = app.emit("tasks-changed", ());
    Ok(job)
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
    admit(webview.label())?;
    local_agents::activity(
        signed_in(&app).ok_or("Sign in to see this task.")?,
        &job_id,
        since,
    )
}

/// Which coding agents are installed, the `task_agent` setting, and which
/// agent a task that names none would run on now. The lookup never starts an
/// agent.
#[tauri::command]
pub async fn tasks_agents(app: AppHandle, webview: tauri::Webview) -> Result<AgentsInfo, String> {
    admit(webview.label())?;
    Ok(crate::local_agents::agents_info(&task_agent(&app)))
}

/// Take the next unseen voice draft. Drain until empty at boot and after
/// each `task-draft-ready` notification.
#[tauri::command]
pub fn tasks_pending_draft(
    app: AppHandle,
    webview: tauri::Webview,
) -> Result<Option<Composed>, String> {
    let scope = gate_work(&app, &webview)?;
    Ok(local_agents::take_pending(scope).map(composed))
}

/// Remember the review that is open, or that there is none.
#[tauri::command]
pub fn tasks_keep_review(
    app: AppHandle,
    webview: tauri::Webview,
    state: tauri::State<'_, TasksState>,
    review: Option<String>,
) -> Result<(), String> {
    let scope = gate_work(&app, &webview)?;
    lock(&state.review).keep(scope, review)
}

/// The review that was open when the last page went.
#[tauri::command]
pub fn tasks_kept_review(
    app: AppHandle,
    webview: tauri::Webview,
    state: tauri::State<'_, TasksState>,
) -> Result<Option<String>, String> {
    let scope = gate_work(&app, &webview)?;
    Ok(lock(&state.review).read(scope))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_task_is_only_dropped_when_its_session_has_ended() {
        let paused = keebye_core::account::PRO_PAUSED;
        for (open, same, usable, refusal, permit) in [
            (true, true, true, TASKS_NEED_PRO, Permit::Open),
            // The computer slept for longer than the login lasts.
            (false, true, false, TASKS_NEED_PRO, Permit::Paused),
            (false, true, false, paused, Permit::Paused),
            (false, true, true, paused, Permit::Paused),
            (
                false,
                true,
                true,
                TASKS_NEED_PRO,
                Permit::Closed(TASKS_NEED_PRO),
            ),
            (false, false, true, paused, Permit::Closed(SESSION_ENDED)),
        ] {
            let given = permit_for(open, same, usable, refusal, TASKS_NEED_PRO);
            assert_eq!(given, permit);
        }
    }

    #[test]
    fn only_the_dashboard_and_the_factory_may_work_tasks() {
        assert_eq!(admit("settings"), Ok(()));
        assert_eq!(admit("terminals"), Ok(()));
        // Every other window the app has, and one it does not.
        for caller in [
            "pill",
            "onboarding",
            "history",
            "login",
            "",
            "Settings",
            "settings2",
            "terminals2",
        ] {
            assert_eq!(admit(caller), Err(WRONG_WINDOW.to_string()), "{caller:?}");
        }
    }

    #[test]
    fn starting_or_answering_work_needs_pro_and_nothing_else() {
        // compose / start / respond. No shortcut has to be on for them.
        for window in WINDOWS {
            assert_eq!(admit_work(window, true), Ok(()));
            assert_eq!(admit_work(window, false), Err(TASKS_NEED_PRO.to_string()));
        }
        // The wrong window is told that, not how to get Pro.
        assert_eq!(admit_work("pill", true), Err(WRONG_WINDOW.to_string()));
        assert_eq!(admit_work("pill", false), Err(WRONG_WINDOW.to_string()));
        assert!(TASKS_NEED_PRO.contains("Keebye Pro"));
        // Reading stays open to Free accounts.
        assert_eq!(admit("settings"), Ok(()));
    }

    #[test]
    fn an_open_review_waits_for_the_next_page_of_the_same_session() {
        let (mine, other) = (local_agents::scope(1), local_agents::scope(2));
        let mut kept = Kept::default();
        assert_eq!(kept.read(mine), None);
        kept.keep(mine, Some("half a task".into())).unwrap();
        assert_eq!(kept.read(mine).as_deref(), Some("half a task"));
        assert_eq!(kept.read(other), None, "another session never sees it");
        // Too long is refused, and what was kept before stays.
        assert!(kept
            .keep(mine, Some("x".repeat(MAX_REVIEW_BYTES + 1)))
            .is_err());
        assert_eq!(kept.read(mine).as_deref(), Some("half a task"));
        // Started or discarded.
        kept.keep(mine, None).unwrap();
        assert_eq!(kept.read(mine), None);
    }

    #[test]
    fn a_task_runs_on_the_agent_it_was_given_to_or_on_the_usual_one() {
        assert_eq!(agent_for(Some("codex"), "claude".into()), "codex");
        assert_eq!(agent_for(Some("claude"), "auto".into()), "claude");
        assert_eq!(agent_for(None, "codex".into()), "codex");
        // Nothing else a page may say names a program.
        assert_eq!(agent_for(Some("shell"), "auto".into()), "auto");
        assert_eq!(agent_for(Some(""), "claude".into()), "claude");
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
            translated: false,
            task: "t".to_string(),
            label: String::new(),
            autonomy: "edit".to_string(),
            question: None,
        }
    }

    #[test]
    fn a_composed_draft_serialises_flat_with_its_hint() {
        let json = serde_json::to_value(Composed {
            draft: draft("d1", Some("keebye")),
            hint: Some("keebye".to_string()),
            project_detail: Some("/work/keebye".to_string()),
        })
        .unwrap();
        assert_eq!(json["draft_id"], "d1");
        assert_eq!(json["project"]["id"], "keebye");
        assert_eq!(json["hint"], "keebye");
        assert_eq!(json["project_detail"], "/work/keebye");
        assert_eq!(json["question"], serde_json::Value::Null);
    }
}
