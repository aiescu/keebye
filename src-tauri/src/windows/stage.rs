//! Moves the two windows as [`super::steps`] says, to the places that
//! [`super::frames`] works out.
//!
//! The terminals window has its final frame from the start. Its page draws the
//! frame of the app and opens it from the place of the dashboard, so no window
//! is resized step by step and no terminal is laid out twice.
//!
//! Everything here runs on the main thread.

use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, Monitor, WebviewWindow};
use tokio::sync::oneshot;

use super::frames::{self, Display, Frame, Part, Start};
use super::steps::{Stage, Step};
use super::{bring_forward, build, on_main, only_from, show, DASHBOARD_PAGE, TERMINALS_PAGE};
use super::{SETTINGS, TERMINALS};

const TERMINALS_ONLY: &str = "Only the terminals window can do this";
const DASHBOARD_ONLY: &str = "Only the dashboard can do this";
/// Tells the dashboard to show its content (`true`), or nothing but its plain
/// ground, which looks the same in both windows (`false`).
const CONTENT: &str = "dashboard-content";
/// How long the way back waits for a dashboard that has to be made first.
const NEW_PAGE: Duration = Duration::from_secs(3);

struct Shared {
    stage: Stage,
    /// Not taken yet. A closed window adds to them outside of a turn.
    steps: VecDeque<Step>,
    /// The size of the terminals window since Keebye was started, in CSS
    /// pixels.
    size: (f64, f64),
    start: Option<Start>,
    /// Waits for the page of a dashboard that was made for the way back.
    page: Option<oneshot::Sender<()>>,
}

static SHARED: Mutex<Shared> = Mutex::new(Shared {
    stage: Stage::new(),
    steps: VecDeque::new(),
    size: frames::TERMINALS_SIZE,
    start: None,
    page: None,
});

/// Never held while a window is touched: that can call back into here.
fn shared() -> MutexGuard<'static, Shared> {
    SHARED.lock().unwrap_or_else(|p| p.into_inner())
}

/// Changes the stage, and starts the timer of the movement this begins.
fn change<T>(app: &AppHandle, change: impl FnOnce(&mut Stage) -> T) -> T {
    let mut shared = shared();
    let before = shared.stage.turn();
    let changed = change(&mut shared.stage);
    let turn = shared.stage.turn();
    if let Some(patience) = shared.stage.patience().filter(|_| turn != before) {
        watch(app.clone(), turn, patience);
    }
    changed
}

/// Goes on without the page if it takes longer than `patience`.
fn watch(app: AppHandle, turn: u32, patience: Duration) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(patience).await;
        let _ = on_main(&app, move |app| go(app, |stage| stage.late(turn))).await;
    });
}

/// Changes the stage and does what follows from it.
fn go(app: &AppHandle, next: impl FnOnce(&mut Stage) -> Vec<Step>) -> tauri::Result<()> {
    let steps = change(app, next);
    shared().steps.extend(steps);
    take_steps(app)
}

fn next_step() -> Option<Step> {
    shared().steps.pop_front()
}

/// Only a terminals window that cannot be made is an error for the caller.
fn take_steps(app: &AppHandle) -> tauri::Result<()> {
    while let Some(step) = next_step() {
        match (step, take(app, step)) {
            (_, Ok(())) => {}
            (Step::BuildTerminals, Err(e)) => {
                {
                    let mut shared = shared();
                    shared.stage.failed();
                    shared.steps.clear();
                }
                content(app, true);
                return Err(e);
            }
            // Without a window nobody could answer the question.
            (Step::OpenTerminals, Err(_)) => app.exit(0),
            (_, Err(e)) => eprintln!("keebye: {step:?} failed: {e}"),
        }
    }
    Ok(())
}

fn take(app: &AppHandle, step: Step) -> tauri::Result<()> {
    let dashboard = app.get_webview_window(SETTINGS);
    let terminals = app.get_webview_window(TERMINALS);
    match (step, terminals, dashboard) {
        (Step::BuildTerminals, _, dashboard) => build_terminals(app, dashboard),
        (Step::OpenTerminals, ..) => {
            shared().start = None;
            show(app, &TERMINALS_PAGE)
        }
        (Step::ShowTerminals, Some(win), _) => {
            #[cfg(windows)]
            let was = frame_of(&win);
            bring_forward(&win)?;
            // Windows may tell a window the scale of its display only when it
            // is shown, and then it gets another size.
            #[cfg(windows)]
            if let (Some((was, _)), Some((is, _))) = (was, frame_of(&win)) {
                if is != was {
                    place(&win, was)?;
                }
            }
            Ok(())
        }
        (Step::Shadow, Some(win), _) => {
            shadow(&win, true);
            still(&win, false);
            Ok(())
        }
        (Step::CloseTerminals, Some(win), dashboard) => {
            if let Some(dashboard) = dashboard {
                still(&dashboard, false);
            }
            win.destroy()
        }
        (Step::ShowDashboard, terminals, Some(win)) => {
            // Without the terminals it does not take the place of a window.
            still(&win, terminals.is_some());
            content(app, true);
            bring_forward(&win)
        }
        (Step::ShowDashboard, _, None) => show(app, &DASHBOARD_PAGE),
        (Step::HideDashboard, terminals, Some(win)) => {
            let frame = |win: &WebviewWindow| frame_of(win).map(|(frame, _)| frame);
            if let (Some(dashboard), Some(terminals)) =
                (frame(&win), terminals.as_ref().and_then(frame))
            {
                shared().start = Some(Start {
                    dashboard,
                    terminals,
                });
            }
            content(app, false);
            still(&win, true);
            #[cfg(windows)]
            let maximized = win.is_maximized().unwrap_or(false);
            win.hide()?;
            // Windows may activate a maximized window before it hides it.
            #[cfg(windows)]
            if let Some(terminals) = terminals.filter(|_| maximized) {
                terminals.set_focus()?;
            }
            Ok(())
        }
        (Step::CloseDashboard, _, Some(win)) => win.destroy(),
        // Gone in the meantime.
        _ => Ok(()),
    }
}

/// The terminals window over the dashboard, or in the middle of the first
/// display. Hidden: its page has to draw the place it opens from first.
fn build_terminals(app: &AppHandle, dashboard: Option<WebviewWindow>) -> tauri::Result<()> {
    if shared().stage.is_instead() {
        content(app, false);
    }
    let from = dashboard
        .filter(on_screen)
        .and_then(|win| frame_of(&win))
        .map(|(frame, scale)| (frame, display_at(app, frame, scale)))
        .or_else(|| {
            let first = app.primary_monitor().ok().flatten();
            let display = first.as_ref().and_then(display)?;
            Some((frames::middle(&display), display))
        });
    let Some((dashboard, display)) = from else {
        shared().start = None;
        return show(app, &TERMINALS_PAGE);
    };
    let terminals = frames::opened(dashboard, shared().size, &display);
    let win = build(app, &TERMINALS_PAGE, Some((terminals, display.scale)))?;
    still(&win, true);
    shared().start = Some(Start {
        dashboard,
        terminals,
    });
    Ok(())
}

fn content(app: &AppHandle, shown: bool) {
    let _ = app.emit_to(SETTINGS, CONTENT, shown);
}

fn on_screen(win: &WebviewWindow) -> bool {
    win.is_visible().unwrap_or(false) && !win.is_minimized().unwrap_or(false)
}

/// Pixels of the system per unit of a [`Frame`]. A Mac answers in pixels too,
/// but multiplies its points by the scale of each display, so that places on
/// two displays could not be compared.
fn unit(scale: f64) -> f64 {
    if cfg!(target_os = "macos") {
        scale
    } else {
        1.0
    }
}

fn frame(at: (i32, i32), size: (u32, u32), scale: f64) -> Option<(Frame, f64)> {
    let unit = unit(scale);
    let [x, y, width, height] =
        [at.0.into(), at.1.into(), size.0.into(), size.1.into()].map(|n: f64| n / unit);
    Some((Frame::new(x, y, width, height)?, scale / unit))
}

/// What the page fills, and the units per CSS pixel.
fn frame_of(win: &WebviewWindow) -> Option<(Frame, f64)> {
    let (at, size) = (win.inner_position().ok()?, win.inner_size().ok()?);
    frame(at.into(), size.into(), win.scale_factor().ok()?)
}

pub(super) fn display(monitor: &Monitor) -> Option<Display> {
    let work = monitor.work_area();
    let (work, scale) = frame(
        work.position.into(),
        work.size.into(),
        monitor.scale_factor(),
    )?;
    Some(Display { work, scale })
}

/// The display of a window with this frame.
fn display_at(app: &AppHandle, frame: Frame, scale: f64) -> Display {
    let all = app.available_monitors().unwrap_or_default();
    let all: Vec<_> = all.iter().filter_map(display).collect();
    frames::display_of(&frame, &all)
        .copied()
        .unwrap_or(Display { work: frame, scale })
}

/// Gives the page of a window this frame. On a Mac it takes effect after this
/// turn, so it is no use right before the window is shown.
pub(super) fn place(win: &WebviewWindow, frame: Frame) -> tauri::Result<()> {
    #[cfg(target_os = "macos")]
    use tauri::{LogicalPosition as Position, LogicalSize as Size};
    #[cfg(not(target_os = "macos"))]
    use tauri::{PhysicalPosition as Position, PhysicalSize as Size};

    let ((x, y), (width, height)) = (frame.origin(), frame.size());
    // Windows changes the size of a window that comes to a display with
    // another scale.
    for _ in 0..2 {
        // The hidden border around a page with a shadow.
        #[cfg(windows)]
        let (x, y) = {
            let (outer, inner) = (win.outer_position()?, win.inner_position()?);
            (
                x - f64::from(inner.x - outer.x),
                y - f64::from(inner.y - outer.y),
            )
        };
        win.set_position(Position::new(x, y))?;
        win.set_size(Size::new(width, height))?;
    }
    Ok(())
}

/// The shadow follows what the page has drawn, so there is none while that is
/// only a part of the window.
fn shadow(win: &WebviewWindow, on: bool) {
    // Windows takes the room for it from the page.
    #[cfg(windows)]
    let frame = frame_of(win).filter(|_| !win.is_maximized().unwrap_or(false));
    let _ = win.set_shadow(on);
    #[cfg(windows)]
    if let Some((frame, _)) = frame {
        let _ = place(win, frame);
    }
}

/// `true`: the system shows, hides and closes this window without an animation
/// of its own.
fn still(win: &WebviewWindow, still: bool) {
    #[cfg(target_os = "macos")]
    if let Ok(ptr) = win.ns_window() {
        use objc2_app_kit::{NSWindow, NSWindowAnimationBehavior as Behavior};
        // SAFETY: this is the live window behind `win`, on the main thread.
        let ns_window = unsafe { &*ptr.cast::<NSWindow>() };
        ns_window.setAnimationBehavior(if still {
            Behavior::None
        } else {
            Behavior::Default
        });
    }
    #[cfg(windows)]
    if let Ok(hwnd) = win.hwnd() {
        use ::windows::Win32::Foundation::HWND;
        use ::windows::Win32::Graphics::Dwm::{
            DwmSetWindowAttribute, DWMWA_TRANSITIONS_FORCEDISABLED,
        };
        let disabled = i32::from(still);
        // SAFETY: the window is alive, and the attribute takes a BOOL.
        let _ = unsafe {
            DwmSetWindowAttribute(
                HWND(hwnd.0),
                DWMWA_TRANSITIONS_FORCEDISABLED,
                std::ptr::from_ref(&disabled).cast(),
                std::mem::size_of_val(&disabled) as u32,
            )
        };
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = (win, still);
}

/// Terminals, from the dashboard or the tray.
pub(super) fn open(app: &AppHandle) -> tauri::Result<()> {
    let dashboard = app
        .get_webview_window(SETTINGS)
        .is_some_and(|win| on_screen(&win));
    go(app, |stage| stage.open(dashboard))
}

/// The terminals for the question whether to quit.
pub(super) fn ask(app: &AppHandle) -> tauri::Result<()> {
    go(app, Stage::ask)
}

/// Whether Keebye, opened again, shows the terminals and not the dashboard.
pub(super) fn terminals_come_forward(app: &AppHandle) -> bool {
    let dashboard = app.get_webview_window(SETTINGS).is_some();
    shared().stage.comes_forward(dashboard)
}

/// Something else is about to show the dashboard. It comes with its content.
pub(super) fn dashboard_shown(app: &AppHandle) {
    shared().stage.dashboard_shown();
    if let Some(win) = app.get_webview_window(SETTINGS) {
        still(&win, false);
        content(app, true);
    }
}

pub(super) fn dashboard_gone() {
    shared().stage.dashboard_gone();
}

/// The terminals window goes, and the next one gets its size. Not that of a
/// maximized one: there would be no smaller size to go back to.
pub(super) fn remember_size(app: &AppHandle) {
    if let Some((frame, scale)) = app
        .get_webview_window(TERMINALS)
        .filter(|win| !win.is_maximized().unwrap_or(false))
        .and_then(|win| frame_of(&win))
    {
        shared().size = frame.css_size(scale);
    }
}

pub(super) fn terminals_gone(app: &AppHandle) {
    let steps = change(app, Stage::terminals_gone);
    // A question asked in the meantime waits for the next window.
    if !steps.contains(&Step::OpenTerminals) {
        crate::factory_terminals::quit::forget();
    }
    shared().steps.extend(steps);
    // This is inside of a window event, where no window can be made.
    let app = app.clone();
    tauri::async_runtime::spawn(async move { on_main(&app, take_steps).await });
}

/// How the terminals window comes in.
#[derive(Debug, Serialize)]
pub struct Entrance {
    /// Where the dashboard is, for a page of the terminals window.
    from: Part,
    nova: bool,
}

/// How it goes.
#[derive(Debug, Serialize)]
pub struct Exit {
    to: Part,
}

fn from_terminals(caller: &str) -> Result<(), String> {
    only_from(caller, TERMINALS, TERMINALS_ONLY)
}

fn from_dashboard(caller: &str) -> Result<(), String> {
    only_from(caller, SETTINGS, DASHBOARD_ONLY)
}

/// The terminals page asks this first. `None`: it is simply there.
#[tauri::command]
pub async fn terminals_entrance(
    app: AppHandle,
    webview: tauri::Webview,
) -> Result<Option<Entrance>, String> {
    from_terminals(webview.label())?;
    on_main(&app, |app| {
        let nova = change(app, Stage::entrance)?;
        let start = shared().start?;
        let (window, scale) = frame_of(&app.get_webview_window(TERMINALS)?)?;
        let from = window.part(&start.dashboard, scale);
        Some(Entrance { from, nova })
    })
    .await
}

/// The page has drawn its first state.
#[tauri::command]
pub async fn terminals_show(app: AppHandle, webview: tauri::Webview) -> Result<(), String> {
    from_terminals(webview.label())?;
    on_main(&app, |app| go(app, Stage::show))
        .await?
        .map_err(|e| e.to_string())
}

/// The page fills the window.
#[tauri::command]
pub async fn terminals_settled(app: AppHandle, webview: tauri::Webview) -> Result<(), String> {
    from_terminals(webview.label())?;
    on_main(&app, |app| go(app, Stage::settled))
        .await?
        .map_err(|e| e.to_string())
}

/// The way back to the dashboard. `None`: not now, or something else ended it.
#[tauri::command]
pub async fn terminals_leave(
    app: AppHandle,
    webview: tauri::Webview,
) -> Result<Option<Exit>, String> {
    from_terminals(webview.label())?;
    let Some((to, turn, page)) = on_main(&app, leave).await?? else {
        return Ok(None);
    };
    if let Some(page) = page {
        let _ = tokio::time::timeout(NEW_PAGE, page).await;
    }
    on_main(&app, move |app| {
        let leaves = shared().stage.leaves(turn);
        let win = app.get_webview_window(TERMINALS).filter(|_| leaves)?;
        still(&win, true);
        shadow(&win, false);
        Some(Exit { to })
    })
    .await
}

type WayBack = (Part, u32, Option<oneshot::Receiver<()>>);

fn leave(app: &AppHandle) -> Result<Option<WayBack>, String> {
    let dashboard = app.get_webview_window(SETTINGS);
    let there = dashboard.as_ref().is_some_and(on_screen);
    if !change(app, |stage| stage.leave(there)) {
        return Ok(None);
    }
    let turn = shared().stage.turn();
    match prepare_dashboard(app, dashboard, there) {
        Ok((to, page)) => Ok(Some((to, turn, page))),
        Err(e) => {
            let _ = go(app, Stage::stay);
            Err(e.to_string())
        }
    }
}

/// Puts the dashboard to where the terminals close down to, still hidden.
fn prepare_dashboard(
    app: &AppHandle,
    dashboard: Option<WebviewWindow>,
    there: bool,
) -> tauri::Result<(Part, Option<oneshot::Receiver<()>>)> {
    let (terminals, scale) = app
        .get_webview_window(TERMINALS)
        .and_then(|win| frame_of(&win))
        .ok_or(tauri::Error::WindowNotFound)?;
    remember_size(app);
    let start = shared().start;
    let was = dashboard.as_ref().and_then(frame_of);
    // A maximized window on Windows would lose that, and come up at once.
    let stays = there
        || cfg!(windows)
            && dashboard
                .as_ref()
                .is_some_and(|win| win.is_maximized().unwrap_or(false));
    if let (Some((frame, _)), true) = (was, stays) {
        if !there {
            content(app, false);
        }
        return Ok((terminals.part(&frame, scale), None));
    }
    let size = was.map_or(frames::DASHBOARD_SIZE, |(frame, scale)| {
        frame.css_size(scale)
    });
    let display = display_at(app, terminals, scale);
    let back = frames::came_back(size, start.as_ref(), terminals, &display);
    let page = if let Some(win) = dashboard {
        content(app, false);
        place(&win, back)?;
        None
    } else {
        let (send, receive) = oneshot::channel();
        shared().page = Some(send);
        build(app, &DASHBOARD_PAGE, Some((back, display.scale)))?;
        Some(receive)
    };
    Ok((terminals.part(&back, scale), page))
}

/// The terminals page has closed down to the dashboard's place.
#[tauri::command]
pub async fn terminals_left(app: AppHandle, webview: tauri::Webview) -> Result<(), String> {
    from_terminals(webview.label())?;
    on_main(&app, |app| go(app, Stage::left))
        .await?
        .map_err(|e| e.to_string())
}

/// The dashboard's page has started, or has drawn what it was asked to.
/// `true`: it stays at its plain ground until it hears [`CONTENT`].
#[tauri::command]
pub async fn dashboard_ready(app: AppHandle, webview: tauri::Webview) -> Result<bool, String> {
    from_dashboard(webview.label())?;
    on_main(&app, |app| {
        if let Some(page) = shared().page.take() {
            let _ = page.send(());
        }
        let (plain, steps) = change(app, Stage::dashboard_ready);
        go(app, |_| steps).map(|()| plain)
    })
    .await?
    .map_err(|e| e.to_string())
}

/// The dashboard goes for the terminals. `unsent`: it holds work that the
/// person has not sent yet, so it comes back when their window is closed.
#[tauri::command]
pub fn dashboard_unsent(webview: tauri::Webview, unsent: bool) -> Result<(), String> {
    from_dashboard(webview.label())?;
    shared().stage.dashboard_unsent(unsent);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{HISTORY, LOGIN, ONBOARDING, PILL};
    use super::*;

    #[test]
    fn each_page_speaks_only_for_its_own_window() {
        assert_eq!(from_terminals(TERMINALS), Ok(()));
        assert_eq!(from_dashboard(SETTINGS), Ok(()));
        for caller in [
            PILL,
            ONBOARDING,
            HISTORY,
            LOGIN,
            "",
            "terminals ",
            "SETTINGS",
        ] {
            assert_eq!(from_terminals(caller), Err(TERMINALS_ONLY.to_string()));
            assert_eq!(from_dashboard(caller), Err(DASHBOARD_ONLY.to_string()));
        }
        assert!(from_terminals(SETTINGS).is_err());
        assert!(from_dashboard(TERMINALS).is_err());
    }

    #[test]
    fn a_mac_counts_points_and_windows_counts_pixels() {
        let (at, scale) = frame((-200, 66), (3024, 1740), 2.0).unwrap();
        let points = if cfg!(target_os = "macos") { 2.0 } else { 1.0 };
        assert_eq!(scale, 2.0 / points);
        assert_eq!(at.origin(), (-200.0 / points, 66.0 / points));
        assert_eq!(at.css_size(scale), (1512.0, 870.0));
        assert_eq!(frame((-32000, -32000), (0, 0), 1.0), None);
    }
}
