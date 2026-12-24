//! Factory's terminals: Claude Code, Codex or a shell, each in a project
//! folder, shown side by side in a window of their own.
//!
//! The programs belong to the app and not to the window, so closing it ends
//! none of them. The page only draws what they print and passes on the keys.
//! Every `terminals_*` command answers that window alone.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use keebye_core::autonomy::{Agent, Phase, Plan, Verdict, CONTINUE};
use keebye_core::chat::Works;
use keebye_core::crew::CrewId;
use keebye_core::delivery;
use keebye_core::owner::Account;
use keebye_core::run_limits::{Limits, Work};
use keebye_core::run_record::{Next, Record};
use keebye_core::run_state::Report;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Listener, Manager};

use crate::factory_runs;
use crate::factory_tasks::{signed_in, work_scope};
use crate::local_agents::{self, picker, picker::ProjectOption, Scope};
use crate::windows::TERMINALS as WINDOW;

mod clock;
mod first_prompt;
mod input_line;
mod keys;
mod launch;
pub(crate) use launch::foreign_variables;
mod output;
mod pty;
pub mod quit;
mod run;
mod terminal;
mod tree;

pub use keebye_core::autonomy::Access;
pub use keebye_core::run_record::{Entry as LogEntry, Event};

use clock::{Clock, Moment};
use launch::{Launch, Place};
use terminal::{About, Accounts, Live, Page, Prepare};

/// How many terminals can be open side by side.
const MAX_TERMINALS: usize = 9;

const WRONG_WINDOW: &str = "Terminals can only be used from their own window";
const NEED_PRO: &str = "Terminals need Keebye Pro.";
const SIGNED_OUT: &str = "Sign in to open a terminal. Terminals are part of Keebye Pro.";
const GONE: &str = "This terminal is already closed.";
const OPEN_ALREADY: &str = "This run is already open.";
const NO_PROJECT: &str = "Choose a project folder for this agent.";
const ONLY_AGENTS: &str = "Autonomous mode works with Claude Code and Codex.";
const EMPTY_PROMPT: &str = "Write a prompt first.";
const TOO_LONG: &str = "This text is too long for a terminal.";
/// Most bytes in one call from the page.
const MAX_INPUT: usize = 1024 * 1024;
/// How often a prompt can be sent again.
const MAX_REPEATS: u32 = 50;
/// Until the next look at a terminal where one has failed.
const AFTER_A_PANIC: Duration = Duration::from_secs(10);

/// A prompt that has not arrived, or perhaps not.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Draft {
    /// 0 while it is still on its way.
    pub id: u64,
    pub state: delivery::Delivery,
    pub text: String,
}

/// A terminal as the page shows it.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Terminal {
    pub id: String,
    pub agent: Agent,
    /// Whose part of the crew the agent plays, and what the person calls it.
    pub crew: Option<CrewId>,
    pub name: Option<String>,
    /// The program's own title, or "".
    pub title: String,
    /// The folder's path.
    pub project: String,
    pub project_name: String,
    pub access: Access,
    pub running: bool,
    pub exit_code: Option<i32>,
    pub plan: Plan,
    pub phase: Phase,
    /// How often Keebye sent the prompt of the plan.
    pub repeats: u32,
    /// How far autonomous mode may go, or `None` without limits.
    pub limits: Option<Limits>,
    /// Finished rounds since the limits were set.
    pub rounds: u32,
    /// When the hours of the limits are over, in Unix milliseconds.
    pub ends_at: Option<i64>,
    /// How the latest work ended: the agent says that it has finished, or the
    /// check of the person passed as well.
    pub result: Option<Verdict>,
    /// Keebye runs the person's check right now.
    pub checking: bool,
    /// Why the check could not run.
    pub problem: Option<String>,
    /// The person's latest prompt that went through Keebye, so that the page can
    /// offer to go on with it in another agent.
    pub prompt: Option<String>,
    /// A prompt that waits, is on its way or needs a look of the person.
    pub draft: Option<Draft>,
    /// Newest last.
    pub log: Vec<LogEntry>,
}

/// What goes on in the terminals, in numbers, for the dashboard.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Overview {
    pub open: usize,
    /// For a usage limit to reset.
    pub waiting: usize,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenRequest {
    pub agent: Agent,
    /// The ID or the path of a listed project. "" is the home folder, which
    /// only a shell may open.
    pub project: String,
    pub access: Access,
    pub crew: Option<CrewId>,
    pub plan: Option<Plan>,
    pub limits: Option<Limits>,
    pub prompt: Option<String>,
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

/// All terminals of the app.
struct Terminals {
    list: Mutex<List>,
    /// The terminal that has the keyboard, as the page says.
    focused: Mutex<Option<String>>,
    page: Arc<dyn Page>,
    accounts: Arc<dyn Accounts>,
    /// Who was signed in when that last changed. Asking can take a while, and
    /// the window must not wait. Whatever is sent asks again.
    viewer: Mutex<Option<Account>>,
    /// Somebody may have signed in or out since.
    account_changed: AtomicBool,
    clock: Arc<Clock>,
}

#[derive(Default)]
struct List {
    /// In the order they were opened.
    open: Vec<Arc<Live>>,
    /// Programs that are starting and not in `open` yet.
    opening: usize,
    /// Runs of an earlier Keebye among them.
    again: Vec<String>,
    quitting: bool,
}

impl List {
    /// Of the terminals that are open or opening again.
    fn ids(&self) -> impl Iterator<Item = &String> {
        self.open.iter().map(|live| &live.id).chain(&self.again)
    }
}

/// A place among the [`MAX_TERMINALS`], given back when the start fails. With
/// the ID of a run that opens again, so that nobody opens it twice.
struct Seat<'a>(&'a Terminals, Option<String>);

impl Drop for Seat<'_> {
    fn drop(&mut self) {
        let mut list = self.0.list();
        list.opening -= 1;
        list.again.retain(|id| self.1.as_ref() != Some(id));
    }
}

impl Terminals {
    fn new(page: Arc<dyn Page>, accounts: Arc<dyn Accounts>) -> Arc<Self> {
        Arc::new(Self {
            list: Mutex::default(),
            focused: Mutex::default(),
            page,
            accounts,
            viewer: Mutex::default(),
            account_changed: AtomicBool::new(true),
            clock: Arc::default(),
        })
    }

    /// Looks at the terminals from now on.
    fn watch(self: &Arc<Self>) {
        let clock = self.clock.clone();
        let all = Arc::downgrade(self);
        let watch = std::thread::Builder::new()
            .name("keebye-terminals".into())
            .spawn(move || clock::run(&clock, &all));
        if let Err(error) = watch {
            eprintln!("keebye: autonomous mode cannot run: {error}");
        }
    }

    fn list(&self) -> MutexGuard<'_, List> {
        self.list.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn all(&self) -> Vec<Arc<Live>> {
        self.list().open.clone()
    }

    fn viewer(&self) -> Option<Account> {
        let viewer = self.viewer.lock().unwrap_or_else(|p| p.into_inner());
        viewer.clone()
    }

    fn set_viewer(&self, now: Option<Account>) {
        *self.viewer.lock().unwrap_or_else(|p| p.into_inner()) = now;
    }

    /// Somebody signed in or out, or their login was refreshed. Returns at once.
    fn account_changed(&self) {
        self.account_changed.store(true, Ordering::Relaxed);
        self.clock.wake();
    }

    /// Looks who is signed in, if that may have changed. What another account
    /// wrote is no longer shown, and every terminal is looked at.
    fn follow_account(&self) {
        if !self.account_changed.swap(false, Ordering::Relaxed) {
            return;
        }
        self.set_viewer(self.accounts.who());
        for live in self.all() {
            live.look_next();
            live.tell_next();
        }
        self.page.changed();
    }

    fn overview(&self) -> Overview {
        let all = self.all();
        Overview {
            open: all.len(),
            waiting: all.iter().filter(|live| live.waits()).count(),
        }
    }

    /// The terminals that quitting would interrupt.
    fn at_work(&self) -> quit::AtWork {
        let all = self.all();
        let (waiting, others): (Vec<_>, Vec<_>) = all.iter().partition(|live| live.waits());
        quit::AtWork {
            working: others.iter().filter(|live| live.busy()).count(),
            waiting: waiting.len(),
            ..quit::AtWork::default()
        }
    }

    fn find(&self, id: &str) -> Result<Arc<Live>, String> {
        let list = self.list();
        let found = list.open.iter().find(|live| live.id == id);
        found.cloned().ok_or_else(|| GONE.into())
    }

    fn seat(&self, run: Option<&str>) -> Result<Seat<'_>, String> {
        let mut list = self.list();
        if run.is_some_and(|run| list.ids().any(|id| id == run)) {
            return Err(OPEN_ALREADY.into());
        }
        if list.open.len() + list.opening >= MAX_TERMINALS {
            return Err(format!(
                "{MAX_TERMINALS} terminals are open. Close one of them first."
            ));
        }
        list.opening += 1;
        list.again.extend(run.map(Into::into));
        Ok(Seat(self, run.map(Into::into)))
    }

    /// Blocks until the program runs.
    fn open(
        &self,
        about: About,
        prepare: Prepare,
        prompt: Option<&str>,
        size: portable_pty::PtySize,
        owner: Account,
    ) -> Result<Terminal, String> {
        let seat = self.seat(None)?;
        let (page, accounts) = (self.page.clone(), self.accounts.clone());
        let live = Live::new(about, prepare, page, accounts, self.clock.clone());
        let live = Arc::new(live);
        live.start(size, prompt, owner.clone())?;
        self.add(live, seat, &owner)
    }

    /// Opens a run of an earlier Keebye again. `same` in its conversation, where
    /// work that was cut short goes on at once.
    fn go_on(
        &self,
        run: Record,
        same: bool,
        prepare: Prepare,
        size: portable_pty::PtySize,
        owner: Account,
    ) -> Result<Terminal, String> {
        let seat = self.seat(Some(&run.id))?;
        let limits = run.limits.clone().map(Limits::valid).transpose();
        // Without the limits it had, a run does not go on by itself.
        let known = limits.is_ok();
        let prompt = (same && known && run.goes_on()).then_some(CONTINUE);
        let mut plan = if known {
            run.plan.clone()
        } else {
            Plan::default()
        };
        // A prompt is not repeated in a conversation that never had it.
        plan.repeat.take_if(|_| !same);
        // What was used of the limits before stays used.
        let (used, sent) = (run.used, run.sent);
        let work = limits
            .ok()
            .flatten()
            .map(|limits| Work::resume(limits, Moment::now().unix, used, sent));
        let (page, accounts) = (self.page.clone(), self.accounts.clone());
        let live = Live::again(run, prepare, page, accounts, self.clock.clone());
        let live = Arc::new(live);
        live.start(size, prompt, owner.clone())?;
        live.set_plan(plan, Some(&owner));
        if work.is_some() {
            live.set_limits(work, Some(&owner));
        }
        self.add(live, seat, &owner)
    }

    /// Puts a terminal that has started on the list.
    fn add(&self, live: Arc<Live>, seat: Seat<'_>, owner: &Account) -> Result<Terminal, String> {
        let mut list = self.list();
        if list.quitting {
            drop(list);
            live.stop();
            return Err(GONE.into());
        }
        list.open.push(live.clone());
        drop(list);
        drop(seat);
        // It may have asked to be looked at before the clock could find it.
        self.clock.wake();
        self.page.changed();
        Ok(live.view(Some(owner)))
    }

    /// Takes the terminal off the list at once and ends its program meanwhile.
    fn close(&self, id: &str) -> Result<(), String> {
        let live = self.find(id)?;
        self.list().open.retain(|other| other.id != id);
        self.focused().take_if(|focused| focused == id);
        live.forget();
        std::thread::spawn(move || live.stop());
        self.page.gone(id);
        self.page.changed();
        Ok(())
    }

    /// Ends all programs side by side, once their runs are written down as they
    /// are now. Blocks for up to a second.
    fn quit(&self) {
        let open = {
            let mut list = self.list();
            list.quitting = true;
            std::mem::take(&mut list.open)
        };
        for live in &open {
            live.keep();
        }
        std::thread::scope(|scope| {
            for live in &open {
                scope.spawn(|| live.stop());
            }
        });
    }

    fn send(&self, ids: &[String], text: &str) -> Delivery {
        let mut delivery = Delivery::default();
        let owner = self.viewer();
        for id in ids {
            let live = self.find(id);
            let sent = live.is_ok_and(|live| live.say(text, owner.as_ref()));
            let list = if sent {
                &mut delivery.sent
            } else {
                &mut delivery.skipped
            };
            list.push(id.clone());
        }
        if !delivery.sent.is_empty() {
            self.page.changed();
        }
        delivery
    }

    fn focused(&self) -> MutexGuard<'_, Option<String>> {
        self.focused.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Looks at every terminal whose time has come. Returns when the next one
    /// is due.
    fn look(&self, now: &Moment) -> Option<Instant> {
        self.follow_account();
        let viewer = self.viewer();
        let look = |live: Arc<Live>| {
            // A panic would end the clock, and autonomous mode in every
            // terminal with it.
            let next = AssertUnwindSafe(|| {
                let look = live.look(now);
                let tell = live.tell(now, viewer.as_ref());
                if self.find(&live.id).is_err() {
                    // Closed while its report was on its way.
                    self.page.gone(&live.id);
                }
                look.into_iter().chain(tell).min()
            });
            catch_unwind(next)
                .unwrap_or_else(|_| Some(live.look_later(now.instant + AFTER_A_PANIC)))
        };
        self.all().into_iter().filter_map(look).min()
    }

    fn need_computer(&self, now: &Moment) -> bool {
        self.all().iter().any(|live| live.needs_computer(now))
    }
}

impl Drop for Terminals {
    fn drop(&mut self) {
        self.clock.wake();
    }
}

/// The page, as the terminals know it.
struct TerminalsWindow(AppHandle);

#[derive(Clone, Serialize)]
struct Output<'a> {
    id: &'a str,
    seq: u64,
    data: &'a str,
}

impl Page for TerminalsWindow {
    fn output(&self, id: &str, seq: u64, text: &str) {
        let output = Output {
            id,
            seq,
            data: text,
        };
        let _ = self.0.emit_to(WINDOW, "terminal-output", output);
    }

    fn changed(&self) {
        let _ = self.0.emit_to(WINDOW, "terminals-changed", ());
        // Nobody holds a terminal while telling this, so all can be asked.
        let app = self.0.clone();
        let _ = self.0.run_on_main_thread(move || {
            let _ = app.emit_to(crate::windows::SETTINGS, "terminals-overview", overview());
        });
    }

    fn remember(&self, owner: &Account, record: Record) {
        factory_runs::recorder(&self.0).keep(owner, record);
    }

    fn forget(&self, owner: &Account, id: &str) {
        factory_runs::recorder(&self.0).forget(owner, id);
    }

    fn stands(&self, report: Report) {
        crate::notices::report(&self.0, report);
    }

    fn gone(&self, id: &str) {
        crate::notices::gone(&self.0, id);
    }
}

/// Keebye's account.
struct SignedIn(AppHandle);

pub(crate) fn who(app: &AppHandle) -> Option<Account> {
    SignedIn(app.clone()).who()
}

impl Accounts for SignedIn {
    fn who(&self) -> Option<Account> {
        let auth = self.0.try_state::<crate::auth::AuthState>()?;
        loop {
            let login = auth.session_epoch();
            let person = auth.account_key()?;
            // Somebody else can sign in between the two.
            if auth.session_epoch() == login {
                return Some(Account::new(person, login));
            }
        }
    }

    fn may_work(&self) -> bool {
        work_scope(&self.0).is_some()
    }
}

static TERMINALS: OnceLock<Arc<Terminals>> = OnceLock::new();

fn overview() -> Overview {
    TERMINALS
        .get()
        .map_or_else(Overview::default, |terminals| terminals.overview())
}

/// What the dashboard says about the terminals when its window opens.
#[tauri::command]
pub fn terminals_overview(webview: tauri::Webview) -> Result<Overview, String> {
    crate::windows::only_from(
        webview.label(),
        crate::windows::SETTINGS,
        "Only the dashboard can ask for this",
    )?;
    Ok(overview())
}

fn terminals(app: &AppHandle) -> &'static Arc<Terminals> {
    TERMINALS.get_or_init(|| {
        let page = Arc::new(TerminalsWindow(app.clone()));
        let terminals = Terminals::new(page, Arc::new(SignedIn(app.clone())));
        terminals.watch();
        let all = Arc::downgrade(&terminals);
        app.listen("auth-state-changed", move |_| {
            if let Some(all) = all.upgrade() {
                all.account_changed();
            }
        });
        terminals
    })
}

/// Whoever keeps how the terminals stand has forgotten it.
pub(crate) fn tell_again() {
    if let Some(terminals) = TERMINALS.get() {
        for live in terminals.all() {
            live.tell_next();
        }
        terminals.clock.wake();
    }
}

/// Keebye quits: every program ends with it.
pub(crate) fn end_all() {
    if let Some(terminals) = TERMINALS.get() {
        terminals.quit();
    }
}

pub(crate) fn admit(webview: &tauri::Webview) -> Result<(), String> {
    crate::windows::only_from(webview.label(), WINDOW, WRONG_WINDOW)
}

/// Opening a program takes an account with Pro. The Factory shortcut's switch
/// has no say here.
fn admit_work(app: &AppHandle, webview: &tauri::Webview) -> Result<Scope, String> {
    admit(webview)?;
    work_scope(app).ok_or_else(|| blocked(app).into())
}

/// The same, and whose work it will be. Asked first, so that a change in
/// between is noticed before anything starts.
pub(crate) fn admit_owner(
    app: &AppHandle,
    webview: &tauri::Webview,
) -> Result<(Account, Scope), String> {
    admit(webview)?;
    let owner = SignedIn(app.clone()).who();
    let scope = admit_work(app, webview)?;
    Ok((owner.ok_or(SIGNED_OUT)?, scope))
}

fn blocked(app: &AppHandle) -> &'static str {
    if signed_in(app).is_some() {
        crate::auth::pro_refusal(app, NEED_PRO)
    } else {
        SIGNED_OUT
    }
}

fn place(scope: Scope, agent: Agent, project: &str) -> Result<Place, String> {
    match project {
        "" if agent == Agent::Shell => Place::home(),
        "" => Err(NO_PROJECT.into()),
        project => picker::folder(scope, project).map(Place::Project),
    }
}

/// A plan the page may ask for, or what is wrong with it.
fn checked(agent: Agent, mut plan: Plan) -> Result<Plan, String> {
    if agent == Agent::Shell && plan != Plan::default() {
        return Err(ONLY_AGENTS.into());
    }
    if let Some(repeat) = &mut plan.repeat {
        repeat.prompt = keys::prompt(&repeat.prompt);
        repeat.times = repeat.times.clamp(1, MAX_REPEATS);
        if repeat.prompt.is_empty() {
            return Err(EMPTY_PROMPT.into());
        }
        if repeat.prompt.len() > MAX_INPUT {
            return Err(TOO_LONG.into());
        }
    }
    Ok(plan)
}

/// Limits the page may ask for, or what is wrong with them. Keebye has to find
/// the program of the check in `folder` or where programs are. Looking for it
/// can take a moment.
fn within(agent: Agent, limits: Limits, folder: &Path) -> Result<Work, String> {
    if agent == Agent::Shell {
        return Err(ONLY_AGENTS.into());
    }
    let limits = limits.valid()?;
    if let Some(check) = &limits.check {
        factory_runs::check::try_out(check, folder)?;
    }
    Ok(Work::new(limits, Moment::now().unix))
}

/// Runs something that waits for Git or for a program, away from the window.
async fn away<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|_| "The terminal could not be opened.".to_string())?
}

#[tauri::command]
pub fn terminals_list(app: AppHandle, webview: tauri::Webview) -> Result<Vec<Terminal>, String> {
    admit(&webview)?;
    let terminals = terminals(&app);
    let viewer = terminals.viewer();
    let all = terminals.all();
    Ok(all.iter().map(|live| live.view(viewer.as_ref())).collect())
}

#[tauri::command]
pub async fn terminals_open(
    app: AppHandle,
    webview: tauri::Webview,
    request: OpenRequest,
) -> Result<Terminal, String> {
    let (owner, scope) = admit_owner(&app, &webview)?;
    if request.prompt.as_ref().is_some_and(|p| p.len() > MAX_INPUT) {
        return Err(TOO_LONG.into());
    }
    let access = match request.crew {
        Some(id) => factory_runs::access(id, request.agent, request.access)?,
        None => request.access,
    };
    let plan = checked(request.agent, request.plan.unwrap_or_default())?;
    let terminals = terminals(&app).clone();
    away(move || {
        let launch = Launch {
            agent: request.agent,
            access,
            place: place(scope, request.agent, &request.project)?,
            crew: member(&app, request.crew),
            resume: Mutex::default(),
        };
        let about = About {
            agent: request.agent,
            access,
            crew: request.crew,
            project: launch.place.dir().to_string_lossy().into_owned(),
            project_name: launch.place.name(),
        };
        let limits = request.limits;
        let work = limits.map(|limits| within(request.agent, limits, launch.place.dir()));
        let work = work.transpose()?;
        let prepare = Box::new(move |prompt: Option<&str>| launch.prepare(prompt));
        let size = pty::size(request.cols, request.rows);
        let prompt = request.prompt.as_deref();
        let opened = terminals.open(about, prepare, prompt, size, owner.clone())?;
        if plan == Plan::default() && work.is_none() {
            return Ok(opened);
        }
        let live = terminals.find(&opened.id)?;
        live.set_plan(plan, Some(&owner));
        live.set_limits(work, Some(&owner));
        Ok(live.view(Some(&owner)))
    })
    .await
}

/// Opens the agent that Kee works through in a terminal, where the person signs
/// in to it. Keebye never sees the login.
#[tauri::command]
pub async fn agent_sign_in(
    app: AppHandle,
    webview: tauri::Webview,
    works: Works,
    cols: u16,
    rows: u16,
) -> Result<Terminal, String> {
    let (owner, _) = admit_owner(&app, &webview)?;
    let terminals = terminals(&app).clone();
    away(move || {
        let launch = Launch {
            agent: match works {
                Works::Claude => Agent::Claude,
                Works::Codex => Agent::Codex,
            },
            access: Access::Read,
            place: Place::Own(crate::agent_chat::own_folder()?),
            crew: None,
            resume: Mutex::default(),
        };
        let about = About {
            agent: launch.agent,
            access: launch.access,
            crew: None,
            project: String::new(),
            project_name: launch.place.name(),
        };
        let prepare = Box::new(move |prompt: Option<&str>| launch.prepare(prompt));
        terminals.open(about, prepare, None, pty::size(cols, rows), owner)
    })
    .await
}

fn member(app: &AppHandle, id: Option<CrewId>) -> Option<launch::FindMember> {
    let app = app.clone();
    id.map(|id| Box::new(move || factory_runs::own_member(&app, id)) as launch::FindMember)
}

/// Opens a run of an earlier Keebye again, the way [`Record::next`] says.
pub(crate) async fn go_on(
    app: AppHandle,
    mut run: Record,
    cols: u16,
    rows: u16,
    owner: Account,
) -> Result<Terminal, String> {
    let terminals = terminals(&app).clone();
    away(move || {
        let conversation = match run.next(factory_runs::here(&run)) {
            Next::Resume(id) => Some(id),
            Next::Fresh(_) => None,
            Next::Blocked(why) => return Err(why),
        };
        if let Some(id) = run.crew {
            run.access = factory_runs::access(id, run.agent, run.access)?;
        }
        let same = conversation.is_some();
        let launch = Launch {
            agent: run.agent,
            access: run.access,
            place: Place::Project(picker::reopen(Path::new(&run.project))?),
            crew: member(&app, run.crew),
            resume: Mutex::new(conversation),
        };
        let prepare = Box::new(move |prompt: Option<&str>| launch.prepare(prompt));
        terminals.go_on(run, same, prepare, pty::size(cols, rows), owner)
    })
    .await
}

#[tauri::command]
pub async fn terminals_attach(
    app: AppHandle,
    webview: tauri::Webview,
    id: String,
) -> Result<Attached, String> {
    admit(&webview)?;
    Ok(terminals(&app).find(&id)?.attach())
}

/// Not `async`: the runtime would run several calls at once, and keys would
/// overtake each other. This only puts them into a queue.
#[tauri::command]
pub fn terminals_input(
    app: AppHandle,
    webview: tauri::Webview,
    id: String,
    data: String,
) -> Result<(), String> {
    admit(&webview)?;
    if data.len() > MAX_INPUT {
        return Err(TOO_LONG.into());
    }
    Ok(terminals(&app).find(&id)?.input(data)?)
}

/// The size is noted in the order of the calls and set away from the window,
/// because Windows can take its time.
#[tauri::command]
pub fn terminals_resize(
    app: AppHandle,
    webview: tauri::Webview,
    id: String,
    cols: u16,
    rows: u16,
) -> Result<(), String> {
    admit(&webview)?;
    let live = terminals(&app).find(&id)?;
    live.want_size(pty::size(cols, rows));
    tauri::async_runtime::spawn_blocking(move || live.apply_size());
    Ok(())
}

#[tauri::command]
pub fn terminals_send(
    app: AppHandle,
    webview: tauri::Webview,
    ids: Vec<String>,
    text: String,
) -> Result<Delivery, String> {
    admit(&webview)?;
    if text.len() > MAX_INPUT {
        return Err(TOO_LONG.into());
    }
    if keys::prompt(&text).is_empty() {
        return Err(EMPTY_PROMPT.into());
    }
    Ok(terminals(&app).send(&ids, &text))
}

/// Sends a prompt that did not arrive, as the person has it now, or discards
/// it without `text`.
#[tauri::command]
pub fn terminals_draft(
    app: AppHandle,
    webview: tauri::Webview,
    id: String,
    draft: u64,
    text: Option<String>,
) -> Result<Terminal, String> {
    admit(&webview)?;
    if text.as_ref().is_some_and(|text| text.len() > MAX_INPUT) {
        return Err(TOO_LONG.into());
    }
    let empty = |text: &String| keys::prompt(text).is_empty();
    if text.as_ref().is_some_and(empty) {
        return Err(EMPTY_PROMPT.into());
    }
    let terminals = terminals(&app);
    let live = terminals.find(&id)?;
    let viewer = terminals.viewer();
    live.settle_draft(draft, text.as_deref(), viewer.as_ref())?;
    Ok(live.view(viewer.as_ref()))
}

#[tauri::command]
pub fn terminals_plan(
    app: AppHandle,
    webview: tauri::Webview,
    id: String,
    plan: Plan,
) -> Result<Terminal, String> {
    admit(&webview)?;
    let live = terminals(&app).find(&id)?;
    let plan = checked(live.about.agent, plan)?;
    // Switching it off is always possible.
    let planner = if plan == Plan::default() {
        None
    } else {
        Some(admit_owner(&app, &webview)?.0)
    };
    live.set_plan(plan, planner.as_ref());
    Ok(live.view(terminals(&app).viewer().as_ref()))
}

/// How far autonomous mode may go in a terminal. Without `limits` it goes on as
/// before they were set, which is always possible.
pub(crate) async fn limit(
    app: AppHandle,
    webview: tauri::Webview,
    id: String,
    limits: Option<Limits>,
) -> Result<Terminal, String> {
    admit(&webview)?;
    let live = terminals(&app).find(&id)?;
    let Some(limits) = limits else {
        live.set_limits(None, None);
        return Ok(live.view(terminals(&app).viewer().as_ref()));
    };
    let (owner, _) = admit_owner(&app, &webview)?;
    away(move || {
        let work = within(live.about.agent, limits, Path::new(&live.about.project))?;
        live.set_limits(Some(work), Some(&owner));
        Ok(live.view(Some(&owner)))
    })
    .await
}

#[tauri::command]
pub async fn terminals_restart(
    app: AppHandle,
    webview: tauri::Webview,
    id: String,
    cols: u16,
    rows: u16,
) -> Result<Terminal, String> {
    let (owner, _) = admit_owner(&app, &webview)?;
    let live = terminals(&app).find(&id)?;
    away(move || {
        live.restart(pty::size(cols, rows), owner.clone())?;
        Ok(live.view(Some(&owner)))
    })
    .await
}

#[tauri::command]
pub fn terminals_close(app: AppHandle, webview: tauri::Webview, id: String) -> Result<(), String> {
    admit(&webview)?;
    terminals(&app).close(&id)
}

#[tauri::command]
pub fn terminals_focus(
    app: AppHandle,
    webview: tauri::Webview,
    id: Option<String>,
) -> Result<(), String> {
    admit(&webview)?;
    *terminals(&app).focused() = id;
    crate::notices::look(&app);
    Ok(())
}

#[tauri::command]
pub async fn terminals_projects(
    app: AppHandle,
    webview: tauri::Webview,
) -> Result<Vec<ProjectOption>, String> {
    admit(&webview)?;
    Ok(picker::list(work_scope(&app), local_agents::projects()))
}

#[tauri::command]
pub async fn terminals_choose_project(
    app: AppHandle,
    webview: tauri::Webview,
) -> Result<Option<ProjectOption>, String> {
    crate::factory_tasks::choose_project(app, webview, None, admit_work).await
}

#[tauri::command]
pub async fn terminals_agents(
    app: AppHandle,
    webview: tauri::Webview,
) -> Result<AgentsHere, String> {
    admit(&webview)?;
    let here = local_agents::agents_info("auto");
    Ok(AgentsHere {
        claude: here.claude,
        codex: here.codex,
        blocked: work_scope(&app).is_none().then(|| blocked(&app).into()),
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

/// The ID of the pane with the keyboard, while the terminals window is in front.
pub(crate) fn focused_id(app: &AppHandle) -> Option<String> {
    let window = app.get_webview_window(WINDOW)?;
    if !window.is_focused().unwrap_or(false) {
        return None;
    }
    TERMINALS.get()?.focused().clone()
}

/// The same pane, while its program runs.
pub(crate) fn focused_pane(app: &AppHandle) -> Option<Pane> {
    let id = focused_id(app)?;
    let (process, cwd) = TERMINALS.get()?.find(&id).ok()?.in_front()?;
    Some(Pane { id, process, cwd })
}

/// `pane`, if the keyboard is still there.
fn still_focused(app: &AppHandle, pane: &Pane) -> Option<Arc<Live>> {
    let now = focused_pane(app)?;
    (now.id == pane.id && now.process == pane.process).then_some(())?;
    TERMINALS.get()?.find(&pane.id).ok()
}

/// Give `text` to the pane's program. A line break never runs a command: it is
/// marked as pasted, or becomes a space.
pub(crate) fn type_words(app: &AppHandle, pane: &Pane, text: &str) -> bool {
    still_focused(app, pane).is_some_and(|live| !live.hides_input() && live.insert(text).is_ok())
}

pub(crate) fn press(app: &AppHandle, pane: &Pane, key: PaneKey) -> bool {
    let key = match key {
        PaneKey::Return => "\r",
        PaneKey::Escape => "\x1b",
    };
    still_focused(app, pane).is_some_and(|live| live.input(key.into()).is_ok())
}

/// Whether the program hides what is typed, as a password prompt does. Always
/// `false` on Windows, where this cannot be seen.
pub(crate) fn hides_input(id: &str) -> bool {
    let terminal = TERMINALS.get().and_then(|all| all.find(id).ok());
    terminal.is_some_and(|live| live.hides_input())
}

/// The terminals that are open or opening again, also those whose program has
/// ended.
pub(crate) fn open_ids() -> Vec<String> {
    let all = TERMINALS.get();
    all.map(|all| all.list().ids().cloned().collect())
        .unwrap_or_default()
}

pub(crate) fn any_running() -> bool {
    let all = TERMINALS.get().map(|terminals| terminals.all());
    all.is_some_and(|all| all.iter().any(|live| live.running()))
}

#[cfg(all(test, target_os = "macos"))]
#[path = "factory_terminals/tests.rs"]
mod tests;
