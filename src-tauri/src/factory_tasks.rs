//! Voice tasks: Keebye's side of `docs/voice-tasks.md`.
//!
//! With `factory_tasks` on, the Factory gesture no longer drops an idea. It
//! asks the owner's local Factory to compose a task, shows the draft on the
//! dashboard, and starts nothing until the user confirms there. This module
//! is the client for the Factory's tasks routes, the Tauri commands the
//! dashboard calls, the gesture's entry point, and the status poller. The
//! decisions (which project was meant, whether to ask twice, whether to keep
//! polling) are pure and live in `keebye_core::tasks`.
//!
//! **Where requests can go.** The discovery file's `tasks` object names a
//! base and a token (`dispatch::tasks_offer`, re-read on every call so a
//! restarted Factory's new port is picked up). The base must be exactly
//! `http://127.0.0.1:<port>/api/keebye`; anything else is refused before a
//! socket opens, and the check runs again on every request. A job or draft id
//! becomes part of a path, so it must be plain (letters, digits, `.`, `_`,
//! `-`): an id cannot walk out of the tasks routes. The client ignores
//! proxies and never follows redirects, so the token and the task text can
//! only reach this Mac.
//!
//! **How much is read.** A response is read up to [`MAX_RESPONSE_BYTES`]
//! and no further; a larger one is an error, not a larger allocation. The
//! job list is asked for [`JOBS_LIMIT`] jobs and keeps no more than that
//! whatever comes back. The status poller re-reads the list every three
//! seconds for as long as work is active, so what one read may hold is what
//! the app may hold.
//!
//! **Who may call the commands.** Every webview in the app can invoke every
//! command: the app has no command ACL (`build.rs` is a bare
//! `tauri_build::build()`, and adopting Tauri's app manifest would mean
//! granting each of some forty-five commands to the right windows by hand,
//! with nothing but a running app to say when one was missed). So the
//! commands check their caller themselves ([`admit`]): each `tasks_*`
//! command answers only the dashboard window, and each but `tasks_status`
//! only while voice tasks are switched on. The pill, onboarding, history
//! and login windows cannot start a task, confirmed or not.
//!
//! **What is never written down.** Neither the token nor any task text is
//! logged. [`Endpoint`]'s `Debug` redacts the token, and an error sentence
//! from the server that happens to contain the token is dropped in favour of
//! the plain status message. Every failure is a sentence the user can read;
//! commands reject with that sentence.
//!
//! **The gesture** ([`draft_from_gesture`], called by `AppDispatcher` on the
//! session worker after its secure-field check and history write). It
//! composes, hands the draft to the dashboard and opens that window. If the
//! Factory offers no tasks scope, or composing fails, the caller sends the
//! text as an idea instead and says why, so a spoken thought is never lost to
//! a missing feature.
//!
//! **Delivering a draft to a window that may not exist.** When the dashboard
//! is open the `task-draft` event reaches it at once. When it is closed the
//! event would be emitted before any listener exists, so the draft is parked
//! in [`TasksState`] and delivered once: either the dashboard asks for it at
//! boot (`tasks_pending_draft`, an addition to the contract's commands) or,
//! for a dashboard that does not ask, the event is emitted shortly after the
//! window appears. Whichever comes first takes the draft, so it is never
//! shown twice.
//!
//! **Status** ([`kick_poller`]). One `keebye-tasks-poll` thread re-reads
//! `GET /jobs` every 3 s while a job is queued, running or waiting for the
//! user, and emits `tasks-changed` when the list differs from the last read.
//! It exits when nothing is active, when voice tasks are turned off, or after
//! three failed reads in a row; `tasks_start`, `tasks_respond` and a
//! `tasks_list` that finds active work start it again. A kick that arrives
//! while the thread is deciding to exit is not lost: the exit and the kick
//! are settled under one lock.
//!
//! Factory runs on macOS and Linux only. On Windows `dispatch::tasks_offer`
//! reports exactly that, so no [`Endpoint`] can exist and nothing here opens
//! a socket.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use keebye_core::tasks::{self, Draft, Job, Project};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};

use crate::dispatch::{self, TasksOffer};
use crate::local_agents::{ActivityPage, AgentsInfo};

/// The only path a tasks base may have.
const BASE_PATH: &str = "/api/keebye";
/// How long any one request may take.
const TIMEOUT: Duration = Duration::from_secs(5);
/// The project list is only a hint for composing, so it gets less time.
const HINT_TIMEOUT: Duration = Duration::from_secs(2);
/// The contract's limit on a spoken task.
const MAX_TEXT_CHARS: usize = 4000;
/// How many jobs the list asks for, and the most it keeps.
const JOBS_LIMIT: usize = 20;
/// The most of any response that is read: 256 KB. Twenty jobs or a few
/// hundred projects are a few kilobytes.
pub const MAX_RESPONSE_BYTES: usize = 256 * 1024;
/// How often status is re-read while a job is active.
const POLL_EVERY: Duration = Duration::from_secs(3);
/// Failed reads in a row before the poller gives up until the next kick.
const POLL_FAILURES: u32 = 3;
/// The dashboard window (`windows::show_settings`).
const DASHBOARD: &str = "settings";
/// How long a parked draft waits for the dashboard window to appear.
const WINDOW_WAIT: Duration = Duration::from_secs(10);
/// Time a freshly created dashboard gets to ask for its draft before the
/// event is emitted for it.
const WINDOW_SETTLE: Duration = Duration::from_millis(1500);
/// Drafts whose project is remembered, so a start can record "last used".
const REMEMBERED_DRAFTS: usize = 32;

/// Shown when the discovery file is fine but carries no `tasks` object.
pub const NOT_AVAILABLE: &str = "This Factory doesn't offer voice tasks yet";
const FOREIGN_BASE: &str = "Refused: Factory tasks must run on this Mac (127.0.0.1)";
const NOT_RUNNING: &str = "Factory isn't running. Start it with: factory start";
const UNAUTHORIZED: &str = "Reconnect: run factory keebye on";
const TIMED_OUT: &str = "Factory didn't answer in time — try again";
const UNREADABLE: &str = "Factory sent an answer Keebye couldn't read";
/// Shown when a response is larger than [`MAX_RESPONSE_BYTES`].
pub const TOO_LARGE: &str = "Factory sent more than Keebye will read";
const WRONG_WINDOW: &str = "Tasks can only be worked from the Keebye dashboard";
const TURNED_OFF: &str =
    "Voice tasks are off. Turn on Send to AI Factory and Voice tasks in Integrations → AI Factory.";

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
pub const AI_FACTORY_NEEDS_PRO: &str = "AI Factory needs Keebye Pro.";

/// [`admit`] for the commands that start or answer work (`tasks_compose`,
/// `tasks_start`, `tasks_respond`): voice tasks on, and a Pro account
/// (`pro` is the `aiFactory` capability). A Free account is told about Pro
/// first, because switching tasks on would not help it. Reading
/// (`tasks_status`, `tasks_list`, …) stays open to Free accounts.
pub fn admit_work(caller: &str, tasks_on: bool, pro: bool) -> Result<(), String> {
    crate::windows::only_from(caller, DASHBOARD, WRONG_WINDOW)?;
    if !pro {
        return Err(AI_FACTORY_NEEDS_PRO.to_string());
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

/// The jobs of a list response that are kept: the first [`JOBS_LIMIT`].
fn kept_jobs(mut jobs: Vec<Job>) -> Vec<Job> {
    jobs.truncate(JOBS_LIMIT);
    jobs
}

/// Read a response body of at most `max` bytes. `Err(true)` when it is
/// larger, `Err(false)` when reading failed (`timed_out` says how).
async fn read_capped(
    mut response: reqwest::Response,
    max: usize,
    timed_out: &mut bool,
) -> Result<Vec<u8>, bool> {
    let mut body = Vec::new();
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) if body.len() + chunk.len() > max => return Err(true),
            Ok(Some(chunk)) => body.extend_from_slice(&chunk),
            Ok(None) => return Ok(body),
            Err(e) => {
                *timed_out = e.is_timeout();
                return Err(false);
            }
        }
    }
}
const BAD_ID: &str = "That task can't be found";

/// A validated Factory tasks endpoint. Constructed only by
/// [`FactoryEndpoint::from_offer`].
#[derive(Clone, PartialEq)]
pub struct FactoryEndpoint {
    base: String,
    token: String,
    name: String,
}

impl FactoryEndpoint {
    /// Whether something accepts connections on the endpoint's loopback port.
    fn listening(&self) -> bool {
        loopback_port(&self.base).is_some_and(|port| {
            std::net::TcpStream::connect_timeout(
                &(std::net::Ipv4Addr::LOCALHOST, port).into(),
                Duration::from_millis(200),
            )
            .is_ok()
        })
    }
}

impl std::fmt::Debug for FactoryEndpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FactoryEndpoint")
            .field("base", &self.base)
            .field("token", &"<redacted>")
            .field("name", &self.name)
            .finish()
    }
}

/// `POST /start`'s answer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Started {
    pub job_id: String,
    #[serde(default)]
    pub label: String,
}

/// A compose response plus Keebye's own project hint (a project id).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Composed {
    #[serde(flatten)]
    pub draft: Draft,
    pub hint: Option<String>,
}

/// What `tasks_status` tells the dashboard. Never carries the token.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TasksStatus {
    /// Whether the Factory offers the tasks scope.
    pub available: bool,
    /// The Factory's name, when its discovery file is usable at all.
    pub name: Option<String>,
}

#[derive(Serialize)]
struct Hints<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    project: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cwd: Option<String>,
}

#[derive(Serialize)]
struct ComposeBody<'a> {
    text: &'a str,
    spoken_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    hints: Option<Hints<'a>>,
}

#[derive(Serialize)]
struct StartBody<'a> {
    draft_id: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    project_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    task: Option<&'a str>,
}

#[derive(Serialize)]
struct RespondBody<'a> {
    text: &'a str,
}

#[derive(Deserialize)]
struct ProjectsBody {
    projects: Vec<Project>,
}

#[derive(Deserialize)]
struct JobsBody {
    jobs: Vec<Job>,
}

#[derive(Deserialize)]
struct ErrorBody {
    error: String,
}

/// Loopback-only client: no proxy (a system or env proxy would otherwise see
/// the bearer token) and no redirects (which could carry it elsewhere).
fn client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("reqwest client")
    })
}

/// Whether `id` is safe to place in a request path.
fn is_plain_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id != "."
        && id != ".."
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// The tasks endpoint in a discovery file's bytes, or the sentence that says
/// why there is none.
pub fn endpoint_from_discovery(bytes: &[u8]) -> Result<Endpoint, String> {
    FactoryEndpoint::from_offer(dispatch::parse_tasks_offer(bytes)?).map(Endpoint::Factory)
}

/// Where voice tasks go. A running Factory whose discovery file offers tasks
/// wins: the user set it up on purpose, and its ideas and tasks then go to
/// the same place. A discovery file outlives a stopped Factory, so it wins
/// only while something accepts connections on its loopback port. Otherwise
/// AI Factory runs them on the coding agents installed on this Mac
/// ([`crate::local_agents`]). Reads files and makes one local TCP check.
pub fn discover() -> Result<Endpoint, String> {
    let local = || crate::local_agents::available();
    match dispatch::tasks_offer().and_then(FactoryEndpoint::from_offer) {
        Ok(factory) if factory.listening() || !local() => Ok(Endpoint::Factory(factory)),
        Ok(_) => Ok(Endpoint::Local),
        Err(_) if local() => Ok(Endpoint::Local),
        Err(why) => Err(why),
    }
}

/// The port of a `http://127.0.0.1:<port>/…` base.
fn loopback_port(base: &str) -> Option<u16> {
    base.strip_prefix("http://127.0.0.1:")?
        .split('/')
        .next()?
        .parse()
        .ok()
}

/// Where voice tasks go: the coding agents on this Mac, or a Factory.
#[derive(Clone, Debug, PartialEq)]
pub enum Endpoint {
    Factory(FactoryEndpoint),
    Local,
}

impl Endpoint {
    pub fn name(&self) -> String {
        match self {
            Endpoint::Factory(f) => f.name().to_string(),
            Endpoint::Local => crate::local_agents::display_name(),
        }
    }

    pub async fn projects(&self) -> Result<Vec<Project>, String> {
        self.projects_within(TIMEOUT).await
    }

    async fn projects_within(&self, timeout: Duration) -> Result<Vec<Project>, String> {
        match self {
            Endpoint::Factory(f) => f.projects_within(timeout).await,
            Endpoint::Local => Ok(crate::local_agents::projects()),
        }
    }

    /// `task_agent` is the user's preferred coding agent (the setting); only
    /// AI Factory uses it, a Factory picks its own.
    pub async fn compose(
        &self,
        text: &str,
        project: Option<&str>,
        cwd: Option<&Path>,
        task_agent: &str,
    ) -> Result<Draft, String> {
        match self {
            Endpoint::Factory(f) => f.compose(text, project, cwd).await,
            Endpoint::Local => crate::local_agents::compose(text, project, cwd, task_agent),
        }
    }

    pub async fn start(
        &self,
        draft_id: &str,
        project_id: Option<&str>,
        task: Option<&str>,
    ) -> Result<Started, String> {
        match self {
            Endpoint::Factory(f) => f.start(draft_id, project_id, task).await,
            Endpoint::Local => crate::local_agents::start(draft_id, project_id, task)
                .map(|(job_id, label)| Started { job_id, label }),
        }
    }

    pub async fn jobs(&self) -> Result<Vec<Job>, String> {
        match self {
            Endpoint::Factory(f) => f.jobs().await,
            Endpoint::Local => Ok(kept_jobs(crate::local_agents::jobs())),
        }
    }

    pub async fn job(&self, job_id: &str) -> Result<Job, String> {
        match self {
            Endpoint::Factory(f) => f.job(job_id).await,
            Endpoint::Local => crate::local_agents::job(job_id),
        }
    }

    /// `cap` is the user's limit; AI Factory lets an answer raise a task's
    /// level up to it. A Factory applies its own rules.
    pub async fn respond(&self, job_id: &str, text: &str, cap: &str) -> Result<Job, String> {
        match self {
            Endpoint::Factory(f) => f.respond(job_id, text).await,
            Endpoint::Local => crate::local_agents::respond(job_id, text, cap),
        }
    }

    pub async fn cancel(&self, job_id: &str) -> Result<Job, String> {
        match self {
            Endpoint::Factory(f) => f.cancel(job_id).await,
            Endpoint::Local => crate::local_agents::cancel(job_id),
        }
    }

    /// What a job's agent has been doing, from line `since` on. A Factory
    /// keeps no such log here: its page is empty and not running.
    pub fn activity(&self, job_id: &str, since: u32) -> Result<ActivityPage, String> {
        match self {
            Endpoint::Factory(_) => Ok(ActivityPage::default()),
            Endpoint::Local => crate::local_agents::activity(job_id, since),
        }
    }
}

/// Run one of [`Endpoint`]'s requests to completion on the calling thread.
/// For the session worker, the poller and `examples/tasks_probe.rs`; never
/// call it from inside the async runtime.
pub fn block_on<F: std::future::Future>(request: F) -> F::Output {
    tauri::async_runtime::block_on(request)
}

impl FactoryEndpoint {
    fn from_offer(offer: Option<TasksOffer>) -> Result<Self, String> {
        let offer = offer.ok_or_else(|| NOT_AVAILABLE.to_string())?;
        if !dispatch::is_loopback_route(&offer.base, BASE_PATH) {
            return Err(FOREIGN_BASE.to_string());
        }
        Ok(Self {
            base: offer.base,
            token: offer.token,
            name: offer.name,
        })
    }

    /// The Factory's display name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// `GET /projects`.
    pub async fn projects(&self) -> Result<Vec<Project>, String> {
        self.projects_within(TIMEOUT).await
    }

    async fn projects_within(&self, timeout: Duration) -> Result<Vec<Project>, String> {
        self.request::<ProjectsBody, ()>(reqwest::Method::GET, "/projects", None, timeout)
            .await
            .map(|body| body.projects)
    }

    /// `POST /compose`. `project` is Keebye's hint (a project id) and `cwd`
    /// the focused terminal's folder; both optional. Nothing runs.
    pub async fn compose(
        &self,
        text: &str,
        project: Option<&str>,
        cwd: Option<&Path>,
    ) -> Result<Draft, String> {
        if text.trim().is_empty() {
            return Err("Nothing to make a task from".to_string());
        }
        if text.chars().count() > MAX_TEXT_CHARS {
            return Err(format!(
                "That's too long for one task ({MAX_TEXT_CHARS} characters at most)"
            ));
        }
        let hints = (project.is_some() || cwd.is_some()).then(|| Hints {
            project,
            cwd: cwd.map(|cwd| cwd.to_string_lossy().into_owned()),
        });
        let body = ComposeBody {
            text,
            spoken_at: dispatch::now_iso8601(),
            hints,
        };
        self.request(reqwest::Method::POST, "/compose", Some(&body), TIMEOUT)
            .await
    }

    /// `POST /start`. `project_id` and `task` override the draft.
    pub async fn start(
        &self,
        draft_id: &str,
        project_id: Option<&str>,
        task: Option<&str>,
    ) -> Result<Started, String> {
        let body = StartBody {
            draft_id,
            project_id,
            task,
        };
        self.request(reqwest::Method::POST, "/start", Some(&body), TIMEOUT)
            .await
    }

    /// `GET /jobs`, newest first.
    pub async fn jobs(&self) -> Result<Vec<Job>, String> {
        let path = format!("/jobs?limit={JOBS_LIMIT}");
        self.request::<JobsBody, ()>(reqwest::Method::GET, &path, None, TIMEOUT)
            .await
            .map(|body| kept_jobs(body.jobs))
    }

    /// `GET /jobs/<id>`.
    pub async fn job(&self, job_id: &str) -> Result<Job, String> {
        let path = job_path(job_id, "")?;
        self.request::<Job, ()>(reqwest::Method::GET, &path, None, TIMEOUT)
            .await
    }

    /// `POST /jobs/<id>/respond`: answer a job that is waiting for the user.
    pub async fn respond(&self, job_id: &str, text: &str) -> Result<Job, String> {
        let path = job_path(job_id, "/respond")?;
        let body = RespondBody { text };
        self.request(reqwest::Method::POST, &path, Some(&body), TIMEOUT)
            .await
    }

    /// `POST /jobs/<id>/cancel`. Idempotent.
    pub async fn cancel(&self, job_id: &str) -> Result<Job, String> {
        let path = job_path(job_id, "/cancel")?;
        self.request::<Job, ()>(reqwest::Method::POST, &path, None, TIMEOUT)
            .await
    }

    /// One request. `route` is appended to the validated base; every error is
    /// a sentence for the user and never contains the token or the body sent.
    async fn request<T: DeserializeOwned, B: Serialize>(
        &self,
        method: reqwest::Method,
        route: &str,
        body: Option<&B>,
        timeout: Duration,
    ) -> Result<T, String> {
        // Defense in depth: an `Endpoint` only comes from `from_offer`, but
        // the host check is the privacy boundary, so check it again here.
        if !dispatch::is_loopback_route(&self.base, BASE_PATH) {
            return Err(FOREIGN_BASE.to_string());
        }
        let mut request = client()
            .request(method, format!("{}{route}", self.base))
            .bearer_auth(&self.token)
            .timeout(timeout);
        if let Some(body) = body {
            request = request.json(body);
        }
        let response = request.send().await.map_err(|e| {
            if e.is_timeout() {
                TIMED_OUT.to_string()
            } else {
                NOT_RUNNING.to_string()
            }
        })?;
        let status = response.status();
        let mut timed_out = false;
        let bytes = match read_capped(response, MAX_RESPONSE_BYTES, &mut timed_out).await {
            Ok(bytes) => bytes,
            Err(true) => return Err(TOO_LARGE.to_string()),
            Err(false) if timed_out => return Err(TIMED_OUT.to_string()),
            Err(false) => Default::default(),
        };
        if status.is_success() {
            return serde_json::from_slice(&bytes).map_err(|_| UNREADABLE.to_string());
        }
        if status.as_u16() == 401 {
            return Err(UNAUTHORIZED.to_string());
        }
        Err(serde_json::from_slice::<ErrorBody>(&bytes)
            .ok()
            .map(|b| b.error.trim().chars().take(300).collect::<String>())
            .filter(|sentence| !sentence.is_empty() && !sentence.contains(&self.token))
            .unwrap_or_else(|| format!("Factory couldn't do that (HTTP {})", status.as_u16())))
    }
}

fn job_path(job_id: &str, action: &str) -> Result<String, String> {
    if !is_plain_id(job_id) {
        return Err(BAD_ID.to_string());
    }
    Ok(format!("/jobs/{job_id}{action}"))
}

/// Compose `text` with Keebye's project hint: the Factory's project list, the
/// terminal folder `cwd` and the `last` project used go into
/// `keebye_core::tasks::project_hint`. A project list that cannot be read
/// only costs the hint; composing still happens. `task_agent` is the
/// preferred coding agent setting (see [`Endpoint::compose`]).
pub async fn compose_with_hint(
    endpoint: &Endpoint,
    text: &str,
    cwd: Option<&Path>,
    last: Option<&str>,
    task_agent: &str,
) -> Result<Composed, String> {
    let mut projects = endpoint
        .projects_within(HINT_TIMEOUT)
        .await
        .unwrap_or_default();
    // AI Factory can run in any repo: the terminal's own repo is a project
    // even when it is not one of the listed folders.
    if *endpoint == Endpoint::Local {
        if let Some(here) = cwd.and_then(crate::local_agents::terminal_project) {
            if !projects.iter().any(|p| p.id == here.id) {
                projects.push(here);
            }
        }
    }
    let hint = tasks::project_hint(text, &projects, cwd, last);
    let draft = endpoint
        .compose(text, hint.as_deref(), cwd, task_agent)
        .await?;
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
    /// Recent drafts and the project the Factory chose for each.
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

/// Whether voice tasks are switched on (Send to Factory and its tasks option).
fn feature_on(app: &AppHandle) -> bool {
    app.try_state::<crate::app_state::AppState>()
        .is_some_and(|state| state.voice_tasks_on())
}

/// The Factory gesture, as a task: compose `text`, show the draft on the
/// dashboard, start nothing. `Ok` is the pill's notice. `Err` is why no draft
/// was made; the caller then sends the text as an idea instead.
///
/// Blocks the calling (session worker) thread for at most the hint and
/// compose timeouts.
pub fn draft_from_gesture(app: &AppHandle, text: &str) -> Result<String, String> {
    let endpoint = discover()?;
    let state = state(app)?;
    let cwd = crate::terminal::focused_cwd();
    let composed = block_on(compose_with_hint(
        &endpoint,
        text,
        cwd.as_deref(),
        state.last_project().as_deref(),
        &task_agent(app),
    ))?;
    state.remember_draft(&composed.draft);
    let label = composed.draft.label.trim().to_string();
    show_draft(app, &state, composed);
    Ok(if label.is_empty() {
        "Task drafted — confirm it in Keebye".to_string()
    } else {
        format!("Task drafted · {label} — confirm it in Keebye")
    })
}

/// Where a Factory gesture's speech went, for local AI Factory tasks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Routed {
    /// It continued this job.
    Sent { job_id: String, label: String },
    /// It was for this job but could not be sent; the sentence says why.
    Refused(String),
    /// It is a new task, from this text (a "new task" prefix dropped).
    New(String),
}

/// `task-routed`'s payload: the job the speech went to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TaskRouted {
    pub job_id: String,
    pub label: String,
}

/// The label as the pill says it: its first words, no ellipsis.
fn short_label(label: &str) -> String {
    keebye_core::task_alerts::spoken_label(label)
}

/// Route `text` among the local AI Factory jobs
/// (`keebye_core::task_routing::route`) and, when it is for a job, continue
/// that job with it under `cap`. A job still working is refused, not queued.
/// No app needed: `examples/ai_factory_probe.rs` calls this directly.
pub fn route_to_local_job(text: &str, cap: &str) -> Routed {
    use keebye_core::task_routing::{route, JobRef, Route};
    let jobs = crate::local_agents::jobs();
    let refs: Vec<JobRef> = jobs
        .iter()
        .map(|job| JobRef {
            job_id: job.id.clone(),
            label: job.label.clone(),
            project: job.project.clone(),
            state: job.state,
            updated_at: job.updated_at.clone(),
        })
        .collect();
    let (job_id, text) = match route(text, &refs) {
        Route::New { text } => return Routed::New(text),
        Route::Job { job_id, text } => (job_id, text),
    };
    let Some(job) = jobs.iter().find(|j| j.id == job_id) else {
        return Routed::Refused("That task can't be found".to_string());
    };
    let label = job.label.clone();
    if matches!(
        job.state,
        tasks::JobState::Running | tasks::JobState::Queued
    ) {
        return Routed::Refused(format!(
            "{} is still working… Say \"new task\" to start another.",
            short_label(&label)
        ));
    }
    match crate::local_agents::respond(&job_id, &text, cap) {
        Ok(_) => Routed::Sent { job_id, label },
        Err(why) => Routed::Refused(format!("Not sent to {}: {why}", short_label(&label))),
    }
}

/// What the Factory gesture does with its speech before composing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GestureRoute {
    /// It went to an existing job: `Ok` is the pill's notice, `Err` why it
    /// could not be sent. Either way no task is composed and no idea sent.
    Answered(Result<String, String>),
    /// Compose a new task from this text.
    New(String),
}

/// The Factory gesture, before a new task is drafted: is the speech for a
/// task already running or waiting (see `keebye_core::task_routing`)? Only
/// for AI Factory's local jobs; a Factory's tasks are always new. A routed
/// answer kicks the poller and emits `task-routed` (`{ job_id, label }`) to
/// the dashboard.
pub fn route_from_gesture(app: &AppHandle, text: &str) -> GestureRoute {
    if !matches!(discover(), Ok(Endpoint::Local)) {
        return GestureRoute::New(text.to_string());
    }
    let cap = app
        .try_state::<crate::app_state::AppState>()
        .map(|s| s.task_autonomy_cap())
        .unwrap_or_else(|| "read".to_string());
    match route_to_local_job(text, &cap) {
        Routed::New(text) => GestureRoute::New(text),
        Routed::Refused(why) => GestureRoute::Answered(Err(why)),
        Routed::Sent { job_id, label } => {
            let notice = format!("Sent to {}", short_label(&label));
            let _ = app.emit_to(DASHBOARD, "task-routed", TaskRouted { job_id, label });
            kick_poller(app);
            GestureRoute::Answered(Ok(notice))
        }
    }
}

/// Hand a gesture's draft to the dashboard and bring that window forward.
/// See the module docs for why a closed dashboard gets it later, once.
fn show_draft(app: &AppHandle, state: &TasksState, composed: Composed) {
    if app.get_webview_window(DASHBOARD).is_some() {
        let _ = app.emit_to(DASHBOARD, "task-draft", &composed);
        crate::windows::show_settings_deferred(app);
        return;
    }
    *lock(&state.pending) = Some(composed);
    crate::windows::show_settings_deferred(app);
    let app = app.clone();
    let spawned = std::thread::Builder::new()
        .name("keebye-task-draft".into())
        .spawn(move || {
            let step = Duration::from_millis(100);
            let mut waited = Duration::ZERO;
            while app.get_webview_window(DASHBOARD).is_none() {
                if waited >= WINDOW_WAIT {
                    return;
                }
                std::thread::sleep(step);
                waited += step;
            }
            std::thread::sleep(WINDOW_SETTLE);
            let pending = app
                .try_state::<TasksState>()
                .and_then(|state| state.take_pending());
            if let Some(composed) = pending {
                let _ = app.emit_to(DASHBOARD, "task-draft", &composed);
            }
        });
    if let Err(e) = spawned {
        eprintln!("keebye: failed to spawn task-draft delivery: {e}");
    }
}

/// Make sure status is being followed. Cheap to call often: it starts the
/// `keebye-tasks-poll` thread only when none is running and voice tasks are
/// on, and otherwise just tells the running one that work may have appeared.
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

/// The poller thread's body. See the module docs.
fn poll(app: &AppHandle) {
    let Some(state) = app.try_state::<TasksState>() else {
        return;
    };
    let mut seen: Option<Vec<Job>> = None;
    let mut failures = 0;
    loop {
        lock(&state.poller).kicked = false;
        let keep_going = if !feature_on(app) {
            false
        } else {
            match discover().and_then(|endpoint| block_on(endpoint.jobs())) {
                Ok(jobs) => {
                    failures = 0;
                    if seen.as_ref().is_some_and(|before| *before != jobs) {
                        let _ = app.emit("tasks-changed", ());
                    }
                    let active = tasks::should_poll(&jobs);
                    seen = Some(jobs);
                    active
                }
                Err(_) => {
                    failures += 1;
                    failures < POLL_FAILURES
                }
            }
        };
        if !keep_going {
            let mut poller = lock(&state.poller);
            // A kick since the read above means the list just judged is stale.
            if !poller.kicked || !feature_on(app) {
                poller.running = false;
                return;
            }
            failures = 0;
        }
        std::thread::sleep(POLL_EVERY);
    }
}

/// Whether the Factory offers voice tasks, and its name. Reads a file; no
/// network, never the token.
pub fn status() -> TasksStatus {
    match discover() {
        Ok(endpoint) => TasksStatus {
            available: true,
            name: Some(endpoint.name()),
        },
        Err(_) => TasksStatus {
            available: false,
            name: dispatch::detect().name,
        },
    }
}

/// [`status`] for the dashboard. Answers with voice tasks off too, so the
/// dashboard can say what is missing.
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
    discover()?.projects().await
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
    let endpoint = discover()?;
    // The dashboard is usually in front when it calls this, so there is
    // rarely a terminal to read; the last project carries the hint then.
    let cwd: Option<PathBuf> = crate::terminal::focused_cwd();
    let last = state.last_project();
    let composed = compose_with_hint(
        &endpoint,
        &text,
        cwd.as_deref(),
        last.as_deref(),
        &task_agent(&app),
    )
    .await?;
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
    let started = discover()?
        .start(&draft_id, project_id.as_deref(), task.as_deref())
        .await?;
    state.record_start(&draft_id, project_id.as_deref());
    kick_poller(&app);
    Ok(started)
}

/// Tasks started from Keebye, newest first.
#[tauri::command]
pub async fn tasks_list(app: AppHandle, webview: tauri::Webview) -> Result<Vec<Job>, String> {
    gate(&app, &webview, true)?;
    let jobs = discover()?.jobs().await?;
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
    let job = discover()?.respond(&job_id, &text, &cap).await?;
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
    gate(&app, &webview, true)?;
    discover()?.cancel(&job_id).await
}

/// What a task's agent has been doing: the activity lines with
/// `seq >= since`, the `seq` to ask for next, and whether it still runs.
/// Empty for a Factory's tasks.
#[tauri::command]
pub fn tasks_activity(
    app: AppHandle,
    webview: tauri::Webview,
    job_id: String,
    since: u32,
) -> Result<ActivityPage, String> {
    gate(&app, &webview, true)?;
    discover()?.activity(&job_id, since)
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
    fn the_loopback_port_is_read_from_the_base() {
        assert_eq!(
            loopback_port("http://127.0.0.1:4317/api/keebye/tasks"),
            Some(4317)
        );
        assert_eq!(loopback_port("http://127.0.0.1:99999/x"), None);
        assert_eq!(loopback_port("http://example.com:80/x"), None);
    }

    #[test]
    fn a_closed_port_is_not_listening() {
        // Bind then drop: the port is free and nothing listens on it.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let f = FactoryEndpoint {
            base: format!("http://127.0.0.1:{port}/api"),
            token: "t".into(),
            name: "F".into(),
        };
        assert!(!f.listening());
        let live = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = live.local_addr().unwrap().port();
        let f = FactoryEndpoint {
            base: format!("http://127.0.0.1:{port}/api"),
            token: "t".into(),
            name: "F".into(),
        };
        assert!(f.listening());
    }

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
        assert!(TURNED_OFF.contains("Send to AI Factory") && TURNED_OFF.contains("Voice tasks"));
        // The wrong window is told that, not how to switch tasks on.
        assert_eq!(admit("pill", false, true), Err(WRONG_WINDOW.to_string()));
    }

    #[test]
    fn starting_or_answering_work_needs_pro() {
        // compose / start / respond: Pro is told before the tasks switch.
        assert_eq!(admit_work("settings", true, true), Ok(()));
        assert_eq!(
            admit_work("settings", true, false),
            Err(AI_FACTORY_NEEDS_PRO.to_string())
        );
        assert_eq!(
            admit_work("settings", false, false),
            Err(AI_FACTORY_NEEDS_PRO.to_string())
        );
        assert_eq!(
            admit_work("settings", false, true),
            Err(TURNED_OFF.to_string())
        );
        assert_eq!(
            admit_work("pill", true, true),
            Err(WRONG_WINDOW.to_string())
        );
        assert!(AI_FACTORY_NEEDS_PRO.contains("Keebye Pro"));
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
    fn only_plain_ids_reach_a_path() {
        for ok in ["j1", "job_2-a.b", "0", &"a".repeat(128)] {
            assert!(is_plain_id(ok), "{ok}");
        }
        for bad in [
            "",
            ".",
            "..",
            "a/b",
            "../admin",
            "j1?x=1",
            "j1#f",
            "j 1",
            "j%2f",
            "é",
            &"a".repeat(129),
        ] {
            assert!(!is_plain_id(bad), "{bad}");
            assert_eq!(job_path(bad, "/cancel"), Err(BAD_ID.to_string()));
        }
        assert_eq!(
            job_path("j1", "/respond").as_deref(),
            Ok("/jobs/j1/respond")
        );
    }

    #[test]
    fn starting_a_draft_records_its_project_as_last_used() {
        let state = TasksState::default();
        assert_eq!(state.last_project(), None);
        state.remember_draft(&draft("d1", Some("keebye")));
        state.remember_draft(&draft("d2", None));
        state.record_start("d2", None);
        assert_eq!(state.last_project(), None, "the Factory chose no project");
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
