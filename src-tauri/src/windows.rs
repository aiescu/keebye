//! On-demand settings and onboarding windows.
//!
//! Keebye runs under the Accessory activation policy (no dock icon; see
//! `lib.rs`), so its regular windows would neither activate nor reliably take
//! keyboard focus. Both of these windows need focus — the settings window to be
//! usable, the onboarding "try it" step so dictation injects into its own text
//! field — so while either is open we flip the app to the Regular policy and
//! revert to Accessory once the last one closes. The pill overlay is an
//! `NSPanel` and is unaffected by the policy change.

mod frames;
pub(crate) mod links;
pub(crate) mod stage;
mod steps;

use frames::Frame;
use keebye_core::hotkey_capture::CaptureOwner;
#[cfg(target_os = "macos")]
use tauri::ActivationPolicy;
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};

/// Window label for the settings window.
pub(crate) const SETTINGS: &str = "settings";
/// Window label for the onboarding wizard window.
pub(crate) const ONBOARDING: &str = "onboarding";
/// Window label for the dictation-history window.
const HISTORY: &str = "history";
/// Window label for Factory's terminals.
pub(crate) const TERMINALS: &str = "terminals";
/// Window label for the sign-in window (pub: auth.rs closes it on success).
pub const LOGIN: &str = "login";

/// Window label of the pill overlay (created in `overlay`).
pub(crate) const PILL: &str = "pill";
/// Window label of the notice beside it (created in `notices`).
pub(crate) const NOTICE: &str = "notice";

/// What a window shows, and its first size on a display with room for it.
struct Page {
    label: &'static str,
    url: &'static str,
    title: &'static str,
    size: (f64, f64),
}

const DASHBOARD_PAGE: Page = Page {
    label: SETTINGS,
    url: "settings.html",
    title: "Keebye",
    size: frames::DASHBOARD_SIZE,
};

const TERMINALS_PAGE: Page = Page {
    label: TERMINALS,
    url: "terminals.html",
    title: "Keebye Factory",
    size: frames::TERMINALS_SIZE,
};

pub(crate) fn capture_owner(label: &str) -> Option<CaptureOwner> {
    match label {
        SETTINGS => Some(CaptureOwner::Settings),
        ONBOARDING => Some(CaptureOwner::Onboarding),
        _ => None,
    }
}

/// Whether a command invoked from the webview labelled `caller` may run,
/// when it is meant for the window labelled `window` alone. `Err` carries
/// `refusal`, the sentence the command rejects with.
///
/// The app has no command ACL, so any of its webviews can invoke any
/// command. A command that must not be reachable from the others (starting
/// a task, dismissing an agent's question) asks this first.
pub(crate) fn only_from(caller: &str, window: &str, refusal: &str) -> Result<(), String> {
    if caller == window {
        Ok(())
    } else {
        Err(refusal.to_string())
    }
}

/// Queue a window open for a later event-loop turn instead of running it inline.
///
/// `AppHandle::run_on_main_thread` executes its closure *immediately* when the
/// caller is already on the main thread — and every producer of `open-settings`
/// / `open-history` is: the tray menu handler, the single-instance callback, and
/// a webview `emit` (which arrives on the sync IPC path). Building a webview
/// there runs `WebviewWindowBuilder::build` inside the emit callback with the
/// event loop blocked, where it can deadlock against a concurrent
/// `auth::emit_auth_state` from a tokio thread taking the same manager locks in
/// the opposite order. Hopping through the async runtime first gives creation
/// its own turn. `auth::show_login` documents the same hazard and dodges it the
/// same way; settings and history never got the guard.
pub(crate) fn show_deferred(
    app: &AppHandle,
    what: &'static str,
    open: fn(&AppHandle) -> tauri::Result<()>,
) {
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        let h = handle.clone();
        let _ = handle.run_on_main_thread(move || {
            if let Err(e) = open(&h) {
                eprintln!("keebye: failed to open {what} window: {e}");
            }
        });
    });
}

/// Runs `task` on the main thread in a turn of its own (see [`show_deferred`])
/// and waits for its answer. Only for async commands and tasks, and never with
/// a lock held.
async fn on_main<T: Send + 'static>(
    app: &AppHandle,
    task: impl FnOnce(&AppHandle) -> T + Send + 'static,
) -> Result<T, String> {
    let (send, receive) = tokio::sync::oneshot::channel();
    let handle = app.clone();
    app.run_on_main_thread(move || {
        let _ = send.send(task(&handle));
    })
    .map_err(|e| e.to_string())?;
    receive.await.map_err(|_| "Keebye is closing".to_string())
}

/// Show the settings window from an event-emit context. See [`show_deferred`].
pub fn show_settings_deferred(app: &AppHandle) {
    show_deferred(app, "settings", show_settings);
}

/// Show the history window from an event-emit context. See [`show_deferred`].
pub fn show_history_deferred(app: &AppHandle) {
    show_deferred(app, "history", show_history);
}

/// Show (creating if needed) and focus the settings window.
///
/// Dashboard layout: sidebar navigation stays visible beside the active page.
pub fn show_settings(app: &AppHandle) -> tauri::Result<()> {
    stage::dashboard_shown(app);
    show(app, &DASHBOARD_PAGE)
}

/// Keebye was opened again, from the Dock or by a second start: the dashboard,
/// or the terminals if they stand in its place or alone.
pub fn show_again_deferred(app: &AppHandle) {
    if stage::terminals_come_forward(app) {
        show_terminals_deferred(app);
    } else {
        show_settings_deferred(app);
    }
}

/// Show the onboarding window from an event-emit context. See [`show_deferred`].
pub fn show_onboarding_deferred(app: &AppHandle) {
    show_deferred(app, "onboarding", show_onboarding);
}

/// "Re-run setup" in the dashboard: open the onboarding wizard. Answers only
/// the dashboard window; the step to resume at is the caller's to set first.
#[tauri::command]
pub fn open_onboarding(app: AppHandle, webview: tauri::Webview) -> Result<(), String> {
    only_from(
        webview.label(),
        SETTINGS,
        "Setup can only be reopened from the dashboard",
    )?;
    show_onboarding_deferred(&app);
    Ok(())
}

/// Finish setup only after the dashboard has actually opened. An emitted
/// event acknowledges delivery before the window is built, so the wizard
/// used to tear down its webview even if creation failed.
#[tauri::command]
pub async fn open_dashboard(app: AppHandle, webview: tauri::Webview) -> Result<(), String> {
    only_from(
        webview.label(),
        ONBOARDING,
        "Finish setup from its own window",
    )?;
    on_main(&app, show_settings)
        .await?
        .map_err(|e| e.to_string())
}

/// Show (creating if needed) and focus the onboarding wizard window.
pub fn show_onboarding(app: &AppHandle) -> tauri::Result<()> {
    show(
        app,
        &Page {
            label: ONBOARDING,
            url: "onboarding.html",
            title: "Welcome to Keebye",
            size: (900.0, 720.0),
        },
    )
}

/// Show (creating if needed) and focus the dictation-history window.
pub fn show_history(app: &AppHandle) -> tauri::Result<()> {
    show(
        app,
        &Page {
            label: HISTORY,
            url: "history.html",
            title: "Keebye Dictation History",
            size: (900.0, 720.0),
        },
    )
}

/// Show Factory's terminals from an event-emit context. See [`show_deferred`].
pub fn show_terminals_deferred(app: &AppHandle) {
    show_deferred(app, "terminals", stage::open);
}

/// The tray's "Factory…". An unfinished setup comes first.
pub fn show_terminals_from_tray(app: &AppHandle) {
    if app.get_webview_window(ONBOARDING).is_some() {
        show_onboarding_deferred(app);
    } else {
        show_terminals_deferred(app);
    }
}

/// Bring up the terminals for the question whether to quit. Without their
/// window nobody could answer it.
pub fn ask_before_quitting(app: &AppHandle) -> tauri::Result<()> {
    stage::ask(app).inspect_err(|_| app.exit(0))
}

/// The dashboard's "Open terminals". They take the dashboard's place; see
/// [`stage`]. The programs belong to the app, so closing their window ends none
/// of them.
#[tauri::command]
pub async fn open_terminals(app: AppHandle, webview: tauri::Webview) -> Result<(), String> {
    only_from(
        webview.label(),
        SETTINGS,
        "Terminals can only be opened from the dashboard",
    )?;
    on_main(&app, stage::open).await?.map_err(|e| e.to_string())
}

/// Show (creating if needed) and focus the sign-in window.
pub fn show_login(app: &AppHandle) -> tauri::Result<()> {
    show(
        app,
        &Page {
            label: LOGIN,
            url: "login.html",
            title: "Sign in to Keebye",
            size: (420.0, 520.0),
        },
    )
}

/// Create-or-focus a labelled window, activating the app so it takes focus.
fn show(app: &AppHandle, page: &Page) -> tauri::Result<()> {
    if let Some(win) = app.get_webview_window(page.label) {
        #[cfg(target_os = "macos")]
        let _ = app.set_activation_policy(ActivationPolicy::Regular);
        return bring_forward(&win);
    }
    build(app, page, None)?.set_focus()
}

fn bring_forward(win: &WebviewWindow) -> tauri::Result<()> {
    if win.is_minimized().unwrap_or(false) {
        win.unminimize()?;
    }
    win.show()?;
    win.set_focus()
}

/// Creates a window. `hidden`: it stays out of sight, at this place on a
/// display with this scale, until something shows it.
fn build(
    app: &AppHandle,
    page: &Page,
    hidden: Option<(Frame, f64)>,
) -> tauri::Result<WebviewWindow> {
    // macOS: become a regular app so the window activates and can receive
    // keystrokes (the accessory policy would otherwise deny focus). Windows
    // windows already activate normally, so this is macOS-only.
    #[cfg(target_os = "macos")]
    let _ = app.set_activation_policy(ActivationPolicy::Regular);

    let label = page.label;
    let monitor = app.primary_monitor().ok().flatten();
    let (width, height) = monitor
        .and_then(|monitor| stage::display(&monitor))
        .map_or(page.size, |display| frames::first_size(&display, page.size));
    let builder = WebviewWindowBuilder::new(app, label, WebviewUrl::App(page.url.into()))
        .title(page.title)
        .inner_size(width, height)
        // A floor, so the flex rows (the five hotkey radios, the dictionary
        // From/To/Add row) cannot be squeezed into an unreadable stack.
        .min_inner_size(width.min(460.0), height.min(420.0))
        .resizable(true);
    // The dashboard and the terminals draw their own rounded chrome and window
    // controls. Other windows retain their native title bars.
    let builder = if matches!(label, SETTINGS | TERMINALS) {
        builder
            .decorations(false)
            .transparent(true)
            .accept_first_mouse(true)
    } else {
        builder
    };
    let builder = match hidden {
        Some((frame, scale)) => {
            let ((x, y), (width, height)) = (frame.origin(), frame.css_size(scale));
            builder
                .visible(false)
                // The terminals page opens from a part of its window, and a
                // shadow would show the rest.
                .shadow(label != TERMINALS)
                .position(x / scale, y / scale)
                .inner_size(width, height)
        }
        // Windows would start each new window a little lower than the last one,
        // with its end under the taskbar. A Mac takes the middle by itself.
        None if cfg!(windows) => builder.center(),
        None => builder,
    };
    let win = links::stay_home(app, builder).build()?;
    #[cfg(target_os = "macos")]
    give_back_a_hold(&win);
    // Only a Mac places a new window exactly.
    #[cfg(not(target_os = "macos"))]
    if let Some((frame, _)) = hidden {
        let _ = stage::place(&win, frame);
    }

    #[cfg(target_os = "macos")]
    set_move_to_active_space(&win);

    // When the last of these windows closes, drop back to the dock-less policy.
    let app_for_close = app.clone();
    let owner = capture_owner(label);
    win.on_window_event(move |event| {
        if matches!(
            event,
            WindowEvent::Focused(false)
                | WindowEvent::Destroyed
                | WindowEvent::CloseRequested { .. }
        ) {
            if let (Some(owner), Some(state)) = (
                owner,
                app_for_close.try_state::<crate::app_state::AppState>(),
            ) {
                state.end_hotkey_capture(owner);
            }
            crate::first_run::left(label);
        }
        match (event, label) {
            // A notice about what the person looks at stays away.
            (WindowEvent::Focused(_), TERMINALS) => crate::notices::look(&app_for_close),
            (WindowEvent::CloseRequested { .. }, TERMINALS) => {
                stage::remember_size(&app_for_close);
            }
            (WindowEvent::Destroyed, TERMINALS) => stage::terminals_gone(&app_for_close),
            (WindowEvent::Destroyed, SETTINGS) => stage::dashboard_gone(),
            _ => {}
        }
        if matches!(event, WindowEvent::Destroyed) {
            revert_policy_if_idle(&app_for_close);
        }
    });
    Ok(win)
}

/// Lets a closed window leave the memory. tao 0.35.3, the library under
/// Tauri, takes a second hold on each window it makes and gives back only one
/// (`create_window` in its `src/platform_impl/macos/window.rs`), so every
/// closed window would stay until Keebye quits.
///
/// Once for each window, right after `build()`. With a library that keeps no
/// hold too many this would end in a crash, so a test below watches its version.
#[cfg(target_os = "macos")]
fn give_back_a_hold(win: &WebviewWindow) {
    if let Ok(ptr) = win.ns_window() {
        // SAFETY: this is the live window behind `win`, on the main thread, and
        // the hold that ends here is the one that nobody else gives back.
        drop(unsafe { objc2::rc::Retained::from_raw(ptr.cast::<objc2_app_kit::NSWindow>()) });
    }
}

/// Pin a freshly built window to *whatever Space the user is on* instead of the
/// Space it was created on.
///
/// Without an explicit collection behavior an `NSWindow` gets the default
/// "managed, belongs to one Space" treatment. Re-showing such a window — the
/// `get_webview_window(label)` branch of [`show`] — makes tao call
/// `makeKeyAndOrderFront` + `activateIgnoringOtherApps:`, and since the window
/// cannot come to the user, the WindowServer takes the user to the window: the
/// display switches Spaces, yanking someone out of a fullscreen call just
/// because they hit the settings hotkey.
///
/// `MoveToActiveSpace` inverts that — the window migrates to the active Space
/// and no Space switch happens. Deliberately **not** `CanJoinAllSpaces`, which
/// is what the pill overlay uses (`overlay/macos.rs`): the pill is an
/// always-present status indicator that belongs on every Space, whereas
/// settings / onboarding / history / login are ordinary windows that should
/// exist in exactly one place — the place the user currently is.
///
/// Applied right after `build()` and before the first `set_focus()`, matching
/// the sequencing constraint the pill panel documents: window styling that the
/// WindowServer reads at order-in time is unreliable when toggled later.
#[cfg(target_os = "macos")]
fn set_move_to_active_space(win: &tauri::WebviewWindow) {
    use objc2_app_kit::{NSWindow, NSWindowCollectionBehavior};

    let Ok(ptr) = win.ns_window() else {
        return;
    };
    // SAFETY: `ns_window()` returns this window's live `NSWindow`, and `show`
    // only runs on the main thread (every caller goes through
    // `run_on_main_thread`; see `show_deferred`), which is where AppKit
    // requires `NSWindow` to be touched.
    let ns_window = unsafe { &*ptr.cast::<NSWindow>() };
    // OR rather than assign, so we keep whatever tao already configured.
    let behavior = ns_window.collectionBehavior() | NSWindowCollectionBehavior::MoveToActiveSpace;
    ns_window.setCollectionBehavior(behavior);
}

/// Revert to the Accessory (dock-less) policy once no settings/onboarding window
/// remains open. macOS-only; a no-op on Windows (no activation policy / dock).
fn revert_policy_if_idle(app: &AppHandle) {
    #[cfg(target_os = "macos")]
    {
        let still_open = app.get_webview_window(SETTINGS).is_some()
            || app.get_webview_window(ONBOARDING).is_some()
            || app.get_webview_window(HISTORY).is_some()
            || app.get_webview_window(TERMINALS).is_some()
            || app.get_webview_window(LOGIN).is_some();
        if !still_open {
            let _ = app.set_activation_policy(ActivationPolicy::Accessory);
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = app;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_shortcut_editors_can_reserve_capture() {
        assert_eq!(capture_owner(SETTINGS), Some(CaptureOwner::Settings));
        assert_eq!(capture_owner(ONBOARDING), Some(CaptureOwner::Onboarding));
        for label in [
            PILL,
            HISTORY,
            TERMINALS,
            LOGIN,
            "",
            "onboarding ",
            "SETTINGS",
        ] {
            assert_eq!(capture_owner(label), None);
        }
    }

    #[test]
    fn every_window_may_call_the_app_and_drawn_title_bars_may_move_it() {
        let windows = |capability: &str| -> Vec<String> {
            let capability: serde_json::Value = serde_json::from_str(capability).unwrap();
            serde_json::from_value(capability["windows"].clone()).unwrap()
        };
        let mut all = windows(include_str!("../capabilities/default.json"));
        all.sort();
        let mut labels = [
            PILL, NOTICE, SETTINGS, ONBOARDING, HISTORY, TERMINALS, LOGIN,
        ];
        labels.sort();
        assert_eq!(all, labels);
        assert_eq!(
            windows(include_str!("../capabilities/dashboard.json")),
            [SETTINGS, TERMINALS]
        );
    }

    #[test]
    fn the_hold_is_given_back_only_to_the_library_that_keeps_it() {
        let lock: Vec<_> = include_str!("../../Cargo.lock").lines().collect();
        let tao = lock
            .split(|line| line.is_empty())
            .filter(|part| part.contains(&"name = \"tao\""));
        let known = [
            "version = \"0.35.3\"",
            "source = \"registry+https://github.com/rust-lang/crates.io-index\"",
        ];
        assert!(
            tao.map(|part| &part[2..4]).eq([&known[..]]),
            "tao has changed. Look at create_window in its \
             src/platform_impl/macos/window.rs. If it still calls \
             Retained::retain on the window it has just made, write the new \
             version here. If not, remove give_back_a_hold: with it, closing \
             a window would crash Keebye."
        );
    }

    #[test]
    fn a_command_for_one_window_refuses_every_other_label() {
        assert_eq!(only_from(SETTINGS, SETTINGS, "no"), Ok(()));
        assert_eq!(only_from(PILL, PILL, "no"), Ok(()));
        assert_eq!(only_from(ONBOARDING, ONBOARDING, "no"), Ok(()));
        for caller in [PILL, SETTINGS, HISTORY, LOGIN, "onboarding "] {
            assert!(only_from(caller, ONBOARDING, "no").is_err(), "{caller:?}");
        }
        for caller in [
            PILL,
            ONBOARDING,
            HISTORY,
            LOGIN,
            "",
            "settings ",
            "SETTINGS",
        ] {
            assert_eq!(
                only_from(caller, SETTINGS, "Not from here"),
                Err("Not from here".to_string()),
                "{caller:?}"
            );
        }
        for caller in [SETTINGS, ONBOARDING, HISTORY, LOGIN] {
            assert!(only_from(caller, PILL, "no").is_err(), "{caller:?}");
        }
    }
}
