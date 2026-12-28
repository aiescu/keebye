//! The question before Keebye quits while a terminal, a coding task or a chat
//! still works.
//!
//! Only "Quit Keebye" in the menus asks. When the person logs out, the computer
//! shuts down or an update restarts the app, all of them end without it.

use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Emitter};

use super::{admit, TERMINALS, WINDOW};

/// A held or doubled key repeats faster than this. That is no answer.
const REPEATS: Duration = Duration::from_millis(600);

/// What quitting would interrupt.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct AtWork {
    /// Terminals.
    pub working: usize,
    /// Terminals that wait for a usage limit to reset.
    pub waiting: usize,
    /// Coding tasks that run, wait or have a question.
    pub tasks: usize,
    /// Chats with an agent at work, or at a limit until its reset.
    pub chats: usize,
}

/// The question on the screen, and when Quit was last chosen.
type Open = Option<(AtWork, Instant)>;

static QUESTION: Mutex<Open> = Mutex::new(None);

fn question() -> MutexGuard<'static, Open> {
    QUESTION.lock().unwrap_or_else(|p| p.into_inner())
}

#[derive(Debug, PartialEq, Eq)]
enum Step {
    Quit,
    Ask,
    Nothing,
}

/// Choosing Quit again while the question is open answers it.
fn step(open: &mut Open, at_work: AtWork, now: Instant) -> Step {
    if at_work == AtWork::default() {
        return Step::Quit;
    }
    match open.replace((at_work, now)) {
        None => Step::Ask,
        Some((_, last)) if now.duration_since(last) < REPEATS => Step::Nothing,
        Some(_) => Step::Quit,
    }
}

/// "Quit Keebye" in the tray or in the Mac's menu bar.
pub(crate) fn quit(app: &AppHandle) {
    crate::windows::show_deferred(app, "terminals", choose);
}

/// In one turn: a terminals window that closed between the question and its
/// place on the screen would take the question along.
fn choose(app: &AppHandle) -> tauri::Result<()> {
    let mut at_work = TERMINALS
        .get()
        .map_or_else(AtWork::default, |t| t.at_work());
    at_work.tasks = crate::local_agents::open_tasks();
    at_work.chats = crate::agent_chat::at_work();
    let step = step(&mut question(), at_work, Instant::now());
    match step {
        Step::Quit => app.exit(0),
        Step::Ask => {
            crate::windows::ask_before_quitting(app)?;
            // A window that opens only now asks for the question itself.
            let _ = app.emit_to(WINDOW, "terminals-quit", ());
        }
        Step::Nothing => {}
    }
    Ok(())
}

/// The window is gone, and the question with it.
pub(crate) fn forget() {
    question().take();
}

#[tauri::command]
pub fn terminals_quit_question(webview: tauri::Webview) -> Result<Option<AtWork>, String> {
    admit(&webview)?;
    Ok(question().map(|(at_work, _)| at_work))
}

/// The answer to an open question.
#[tauri::command]
pub fn terminals_quit(app: AppHandle, webview: tauri::Webview, quit: bool) -> Result<(), String> {
    admit(&webview)?;
    if question().take().is_some() && quit {
        app.exit(0);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE: AtWork = AtWork {
        working: 1,
        waiting: 0,
        tasks: 0,
        chats: 0,
    };

    #[test]
    fn quit_asks_once_and_the_second_time_it_quits() {
        let mut open = None;
        let start = Instant::now();
        let after = |ms| start + Duration::from_millis(ms);
        assert_eq!(step(&mut open, ONE, start), Step::Ask);
        assert_eq!(step(&mut open, ONE, after(5_000)), Step::Quit);
        // After Cancel it is a new question.
        open = None;
        assert_eq!(step(&mut open, ONE, after(6_000)), Step::Ask);
    }

    #[test]
    fn a_held_key_does_not_answer_the_question() {
        let mut open = None;
        let start = Instant::now();
        assert_eq!(step(&mut open, ONE, start), Step::Ask);
        for ms in (500..5_000).step_by(90) {
            let now = start + Duration::from_millis(ms);
            assert_eq!(step(&mut open, ONE, now), Step::Nothing, "{ms}");
        }
    }

    #[test]
    fn a_coding_task_or_a_chat_alone_is_asked_about() {
        for (tasks, chats) in [(1, 0), (0, 1)] {
            let at_work = AtWork {
                tasks,
                chats,
                ..AtWork::default()
            };
            assert_eq!(step(&mut None, at_work, Instant::now()), Step::Ask);
        }
    }

    #[test]
    fn nothing_at_work_quits_at_once() {
        let mut open = None;
        let now = Instant::now();
        assert_eq!(step(&mut open, AtWork::default(), now), Step::Quit);
        // Also when the work ended while the question was open.
        assert_eq!(step(&mut open, ONE, now), Step::Ask);
        assert_eq!(step(&mut open, AtWork::default(), now), Step::Quit);
    }
}
