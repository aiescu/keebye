//! How the terminals, coding tasks and chats stand: for the pages of the
//! Factory, and on a small card at the bottom of the screen when an agent needs
//! the person.
//!
//! What a state means is decided in [`keebye_core::run_state`], and what stands
//! on the card, and when, in [`keebye_core::notice`]. One thread brings both
//! together with the app. It reads the tasks when something about them changed,
//! holds the card back during a dictation, and sleeps in between.

mod place;
mod voice;
mod window;

use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use keebye_core::notice::{Around, Card, Queue};
use keebye_core::run_state::{Board, Report, RunKind};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Listener, Manager};

use crate::app_state::AppState;
use crate::ask::Area;
use crate::local_agents;
use crate::settings::Settings;
use crate::windows::{only_from, NOTICE, SETTINGS, TERMINALS};

/// How one run stands now, sent only when it changed.
const STATE: &str = "factory-state";
/// How many terminals, tasks and chats need the person, for the dashboard.
const NEEDS_YOU: &str = "factory-needs-you";
/// For the card: ask [`notice_card`] again.
const CHANGED: &str = "notice-changed";
/// For the page with what the person opened: ask [`notice_target`].
const OPEN: &str = "notice-open";
/// How often the pointer is read while a card stands there.
const POINTER: Duration = Duration::from_millis(50);
/// How often to look whether the card is still held back.
const HELD: Duration = Duration::from_secs(1);
const CARD_ONLY: &str = "Only the notice itself can do this";

pub struct Notices {
    desk: Mutex<Desk>,
    turn: Condvar,
    started: Instant,
}

#[derive(Default)]
struct Desk {
    board: Board,
    queue: Queue,
    voice: voice::Voice,
    /// Which card the page has drawn, and where in its window.
    drawn: Option<(u64, Area)>,
    /// What "Open" leads to, until the page there has taken it.
    target: Option<String>,
    figures: bool,
    /// The session that all of it belongs to.
    owner: Option<u64>,
    /// Something has happened since the last turn.
    news: bool,
}

impl Notices {
    fn new() -> Self {
        Self {
            desk: Mutex::default(),
            turn: Condvar::new(),
            started: Instant::now(),
        }
    }

    fn desk(&self) -> MutexGuard<'_, Desk> {
        self.desk.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn now(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    fn wake(&self) {
        self.desk().news = true;
        self.turn.notify_one();
    }

    /// Returns whether something has happened, at the latest after `sleep`, and
    /// where the card is.
    fn sleep(&self, sleep: Option<Duration>) -> (bool, Option<(u64, Area)>) {
        let quiet = |desk: &mut Desk| !desk.news;
        // Without a reason to look again, any long time does.
        let sleep = sleep.unwrap_or(Duration::from_secs(3_600));
        let waited = self.turn.wait_timeout_while(self.desk(), sleep, quiet);
        let mut desk = waited.unwrap_or_else(|p| p.into_inner()).0;
        (std::mem::take(&mut desk.news), desk.drawn)
    }

    /// What stands on the card now, and when to look again. `came`: the person
    /// has just come to the Factory. Also says the next line, if it is time.
    fn look(&self, came: bool, around: &Around) -> (View, Option<Instant>) {
        let mut desk = self.desk();
        if came {
            desk.queue.came();
        }
        let now = self.now();
        let card = desk.queue.look(now, around);
        let line = desk.voice.look(now, around.held, crate::speak::start);
        let again = card.into_iter().chain(line).min();
        let again = again.map(|at| self.started + Duration::from_millis(at));
        (desk.view(), again)
    }
}

impl Desk {
    /// What the person chose in Settings.
    fn obey(&mut self, settings: &Settings) {
        self.queue.set_level(settings.notices);
        self.queue.show_questions(settings.notice_question);
        self.queue.set_sound(settings.notice_sound);
        self.figures = settings.notice_figures;
    }

    /// Forgets everything when the session is another one. Returns whether it
    /// was.
    fn follow(&mut self, owner: Option<u64>) -> bool {
        let other = self.owner != owner;
        if other {
            self.owner = owner;
            self.board = Board::default();
            self.queue.clear();
            self.voice.clear();
            self.target = None;
        }
        other
    }

    fn view(&self) -> View {
        View {
            card: self.queue.card(),
            figures: self.figures,
        }
    }

    fn forget(&mut self, id: &str) {
        self.board.remove(id);
        self.queue.remove(id);
    }

    /// Takes how one run stands without a notice. The pages hear
    /// of it.
    fn note(&mut self, app: &AppHandle, report: Report, now: u64) -> Option<Report> {
        let told = self.board.take(report, now)?;
        for window in [TERMINALS, SETTINGS] {
            let _ = app.emit_to(window, STATE, &told);
        }
        Some(told)
    }

    /// Takes how one run stands and returns whether that is new. Runs while the
    /// desk is locked, so that the pages hear two changes in their order.
    fn take(&mut self, app: &AppHandle, report: Report, now: u64) -> bool {
        let told = self.note(app, report, now);
        let news = told.is_some();
        if let Some(told) = told {
            self.queue.news(told, now);
        }
        news
    }
}

pub fn start(app: &AppHandle) {
    app.manage(Notices::new());
    // Some of these are sent with a lock held. So they only wake the thread,
    // which then asks for itself.
    for event in [
        "tasks-changed",
        "auth-state-changed",
        "settings-changed",
        "pill-state",
        crate::ask::QUESTION_EVENT,
    ] {
        let handle = app.clone();
        app.listen_any(event, move |_| handle.state::<Notices>().wake());
    }
    let handle = app.clone();
    let spawned = std::thread::Builder::new()
        .name("keebye-notices".into())
        .spawn(move || run(&handle));
    if let Err(e) = spawned {
        eprintln!("keebye: failed to start the notices: {e}");
    }
}

fn run(app: &AppHandle) {
    let notices = app.state::<Notices>();
    let mut shown = View::default();
    let mut counted = 0;
    let mut pointed = false;
    let mut in_front = false;
    loop {
        // All of this may wait for others, so it comes before the lock.
        crate::agent_chat::follow(app);
        read_tasks(app);
        if let Some(state) = app.try_state::<AppState>() {
            notices.desk().obey(&state.current_settings());
        }
        let needing = notices.desk().board.needing();
        if needing != counted {
            counted = needing;
            crate::tray::set_needing(app, needing);
            let _ = app.emit_to(SETTINGS, NEEDS_YOU, needing);
        }
        let held = held(app);
        let came = !std::mem::replace(&mut in_front, factory_in_front(app)) && in_front;
        let focused = crate::factory_terminals::focused_id(app);
        let around = Around {
            held,
            focused: focused.as_deref(),
            pointed,
        };
        let (view, again) = notices.look(came, &around);
        // The app says that it writes no more a moment before that is so.
        let again = again
            .into_iter()
            .chain(held.then(|| Instant::now() + HELD))
            .min();
        if view != shown {
            let another = view.id() != shown.id();
            if another && std::mem::take(&mut pointed) {
                window::take_clicks(app, false);
            }
            present(app, view.card.is_some() && another);
            shown = view;
        }
        pointed = wait(app, &notices, shown.id(), again, pointed);
    }
}

/// Keebye records or writes, or a question by voice is open.
fn held(app: &AppHandle) -> bool {
    app.try_state::<AppState>().is_some_and(|state| {
        state.ask_desk().pending().is_some()
            || crate::app_state::pipeline_snapshot(state).state != "idle"
    })
}

fn factory_in_front(app: &AppHandle) -> bool {
    app.get_webview_window(TERMINALS)
        .is_some_and(|window| window.is_focused().unwrap_or(false))
}

/// Tells the page, after its window is in place for a card that arrives.
fn present(app: &AppHandle, arrives: bool) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if arrives {
            if let Err(e) = window::make_ready(&handle) {
                eprintln!("keebye: could not show a notice: {e}");
            }
        }
        let _ = handle.emit_to(NOTICE, CHANGED, ());
    });
}

/// Sleeps until something happens, `until` comes, or the pointer reaches or
/// leaves the card. Returns whether it is over the card.
fn wait(
    app: &AppHandle,
    notices: &Notices,
    card: Option<u64>,
    until: Option<Instant>,
    pointed: bool,
) -> bool {
    loop {
        let left = until.map(|until| until.saturating_duration_since(Instant::now()));
        let sleep = match card {
            Some(_) => Some(left.map_or(POINTER, |left| left.min(POINTER))),
            None => left,
        };
        let (woken, drawn) = notices.sleep(sleep);
        if woken || until.is_some_and(|until| Instant::now() >= until) {
            return pointed;
        }
        let area = drawn.filter(|(drawn, _)| Some(*drawn) == card);
        // Where nobody can tell, the card has to be of use.
        let now = area.is_some_and(|(_, area)| window::pointed(app, area).unwrap_or(true));
        if now != pointed {
            window::take_clicks(app, now);
            return now;
        }
    }
}

/// Changes something for the session of this moment.
fn on_desk<T>(app: &AppHandle, change: impl FnOnce(&mut Desk, u64) -> T) -> Option<T> {
    let notices = app.try_state::<Notices>()?;
    let owner = session(app);
    let now = notices.now();
    let mut desk = notices.desk();
    let forgot = desk.follow(owner);
    let done = change(&mut desk, now);
    drop(desk);
    if forgot {
        crate::factory_terminals::tell_again();
        crate::agent_chat::tell_again();
    }
    Some(done)
}

/// How a terminal or a chat stands, which may be the same as before.
pub(crate) fn report(app: &AppHandle, report: Report) {
    if on_desk(app, |desk, now| desk.take(app, report, now)) == Some(true) {
        look(app);
    }
}

/// All chats of who is signed in. One that waits since an earlier start of
/// Keebye is on the list, but no notice comes for it again.
pub(crate) fn chats(app: &AppHandle, reports: Vec<Report>) {
    on_desk(app, |desk, now| {
        let gone = |known: &Report| {
            let is_chat = known.kind == RunKind::Chat;
            is_chat && !reports.iter().any(|report| report.id == known.id)
        };
        let known = desk.board.all();
        for report in known.iter().filter(|known| gone(known)) {
            desk.forget(&report.id);
        }
        for report in reports {
            desk.note(app, report, now);
        }
    });
    look(app);
}

/// Says `line` out loud, as soon as no microphone listens.
pub(crate) fn say(app: &AppHandle, line: String) {
    on_desk(app, |desk, _| desk.voice.add(line));
    look(app);
}

/// A terminal is no longer on the list.
pub(crate) fn gone(app: &AppHandle, id: &str) {
    on_desk(app, |desk, _| desk.forget(id));
    look(app);
}

/// Something is different. The thread looks at once.
pub(crate) fn look(app: &AppHandle) {
    if let Some(notices) = app.try_state::<Notices>() {
        notices.wake();
    }
}

/// The session now. Nothing of an earlier one is told any more.
fn session(app: &AppHandle) -> Option<u64> {
    app.try_state::<crate::auth::AuthState>()?.session_epoch()
}

fn read_tasks(app: &AppHandle) {
    let owner = session(app);
    let tasks = crate::factory_tasks::signed_in(app)
        .map(local_agents::reports)
        .unwrap_or_default();
    on_desk(app, |desk, now| {
        // Another person signed in while the tasks were read. That woke this
        // thread again, so the next turn reads theirs.
        if desk.owner != owner {
            return;
        }
        for known in desk.board.all() {
            if known.kind == RunKind::Task && !tasks.iter().any(|task| task.id == known.id) {
                desk.forget(&known.id);
            }
        }
        for task in tasks {
            desk.take(app, task, now);
        }
    });
}

/// The number of [`NEEDS_YOU`], for a dashboard that opens later.
#[tauri::command(async)]
pub fn factory_needs_you(app: AppHandle, webview: tauri::Webview) -> Result<usize, String> {
    only_from(
        webview.label(),
        SETTINGS,
        "Only the dashboard can ask for this",
    )?;
    Ok(on_desk(&app, |desk, _| desk.board.needing()).unwrap_or_default())
}

/// How everything stands, for a page that opens later than [`STATE`] was sent.
#[tauri::command(async)]
pub fn factory_states(app: AppHandle, webview: tauri::Webview) -> Result<Vec<Report>, String> {
    if ![TERMINALS, SETTINGS].contains(&webview.label()) {
        return Err("Only the Factory can see how its work stands".into());
    }
    // For the session of this moment: another person may have just signed in.
    Ok(on_desk(&app, |desk, _| desk.board.all()).unwrap_or_default())
}

/// What the page of the card draws.
#[derive(Clone, Default, PartialEq, Serialize)]
pub struct View {
    card: Option<Card>,
    /// With the figure or the mark of the agent.
    figures: bool,
}

impl View {
    fn id(&self) -> Option<u64> {
        self.card.as_ref().map(|card| card.id)
    }
}

#[tauri::command]
pub fn notice_card(
    notices: tauri::State<'_, Notices>,
    webview: tauri::Webview,
) -> Result<View, String> {
    only_from(webview.label(), NOTICE, CARD_ONLY)?;
    Ok(notices.desk().view())
}

/// The page has drawn this card. `area` is where, as parts of the window.
#[tauri::command]
pub fn notice_area(
    notices: tauri::State<'_, Notices>,
    webview: tauri::Webview,
    card: u64,
    area: Area,
) -> Result<(), String> {
    only_from(webview.label(), NOTICE, CARD_ONLY)?;
    notices.desk().drawn = Some((card, area));
    Ok(())
}

#[tauri::command]
pub fn notice_later(
    notices: tauri::State<'_, Notices>,
    webview: tauri::Webview,
    card: u64,
) -> Result<(), String> {
    only_from(webview.label(), NOTICE, CARD_ONLY)?;
    let now = notices.now();
    notices.desk().queue.later(card, now);
    notices.wake();
    Ok(())
}

#[tauri::command]
pub fn notice_open(
    app: AppHandle,
    notices: tauri::State<'_, Notices>,
    webview: tauri::Webview,
    card: u64,
    run: String,
) -> Result<(), String> {
    only_from(webview.label(), NOTICE, CARD_ONLY)?;
    let now = notices.now();
    let mut desk = notices.desk();
    let Some((_, id)) = desk.queue.open(card, &run, now) else {
        return Ok(());
    };
    desk.target = Some(id);
    drop(desk);
    notices.wake();
    crate::windows::show_terminals_deferred(&app);
    // A window that opens only now asks by itself.
    let _ = app.emit_to(TERMINALS, OPEN, ());
    Ok(())
}

/// The terminal, task or chat that the person opened from a notice. Said once.
#[tauri::command]
pub fn notice_target(
    notices: tauri::State<'_, Notices>,
    webview: tauri::Webview,
) -> Option<String> {
    if webview.label() != TERMINALS {
        return None;
    }
    notices.desk().target.take()
}
