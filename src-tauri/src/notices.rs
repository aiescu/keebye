//! How the terminals and coding tasks stand, for the pages of the Factory.
//!
//! What a state means is decided in [`keebye_core::run_state`]. One thread
//! reads the tasks when something about them changed and tells the pages only
//! what is new. It sleeps in between.

use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::Instant;

use keebye_core::run_state::{Board, Report, RunKind};
use tauri::{AppHandle, Emitter, Listener, Manager};

use crate::local_agents;
use crate::windows::{SETTINGS, TERMINALS};

/// How one run stands now, sent only when it changed.
const STATE: &str = "factory-state";

pub struct Notices {
    desk: Mutex<Desk>,
    turn: Condvar,
    started: Instant,
}

#[derive(Default)]
struct Desk {
    board: Board,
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
}

impl Desk {
    /// Takes how one run stands. Runs while the desk is locked, so that the
    /// pages hear two changes in their order.
    fn take(&mut self, app: &AppHandle, report: Report, now: u64) {
        let Some(told) = self.board.take(report, now) else {
            return;
        };
        for window in [TERMINALS, SETTINGS] {
            let _ = app.emit_to(window, STATE, &told);
        }
    }
}

pub fn start(app: &AppHandle) {
    app.manage(Notices::new());
    // Some of these are sent with a lock held. So they only wake the thread,
    // which then asks for itself.
    for event in ["tasks-changed", "auth-state-changed"] {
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
    loop {
        read_tasks(app, &notices);
        let desk = notices.desk();
        let quiet = |desk: &mut Desk| !desk.news;
        let waited = notices.turn.wait_while(desk, quiet);
        waited.unwrap_or_else(|p| p.into_inner()).news = false;
    }
}

/// The session now. Nothing of an earlier one is told any more.
fn session(app: &AppHandle) -> Option<u64> {
    app.try_state::<crate::auth::AuthState>()?.session_epoch()
}

fn read_tasks(app: &AppHandle, notices: &Notices) {
    let owner = session(app);
    let tasks = crate::factory_tasks::work_scope(app)
        .map(local_agents::reports)
        .unwrap_or_default();
    // Another person signed in while the tasks were read. That woke this thread
    // again, so the next turn reads theirs.
    if session(app) != owner {
        return;
    }
    let now = notices.now();
    let mut desk = notices.desk();
    if desk.owner != owner {
        desk.owner = owner;
        desk.board = Board::default();
    }
    for known in desk.board.all() {
        if known.kind == RunKind::Task && !tasks.iter().any(|task| task.id == known.id) {
            desk.board.remove(&known.id);
        }
    }
    for task in tasks {
        desk.take(app, task, now);
    }
}

/// How everything stands, for a page that opens later than [`STATE`] was sent.
#[tauri::command]
pub fn factory_states(
    notices: tauri::State<'_, Notices>,
    webview: tauri::Webview,
) -> Result<Vec<Report>, String> {
    if ![TERMINALS, SETTINGS].contains(&webview.label()) {
        return Err("Only the Factory can see how its work stands".into());
    }
    Ok(notices.desk().board.all())
}
