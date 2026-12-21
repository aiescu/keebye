//! Menu-bar tray icon. Keebye has no dock icon (accessory activation policy,
//! set in `lib.rs`), so this status-bar item is the app's only persistent UI.
//!
//! The icon is a **template** image: black pixels + alpha only, so macOS tints
//! it automatically for light/dark menu bars. `icon` and `icon_as_template` are
//! set together on the builder to avoid the double-render flicker you get when
//! toggling the template flag after the icon is already displayed.

use tauri::{
    image::Image,
    menu::{
        CheckMenuItem, CheckMenuItemBuilder, MenuBuilder, MenuItem, MenuItemBuilder, SubmenuBuilder,
    },
    tray::TrayIconBuilder,
    AppHandle, Emitter, Listener, Manager, Wry,
};

use crate::app_state::AppState;

/// The tray template glyph, embedded at compile time so it resolves regardless
/// of the process working directory (dev `cargo run`) or bundle layout (`.app`).
const TRAY_ICON: &[u8] = include_bytes!("../icons/tray-template.png");

/// Curated Canary languages offered in the tray quick-switch (the full 25-language
/// set lives in Settings). `(code, label)`; the menu-item id is `lang:<code>`.
const TRAY_LANGUAGES: &[(&str, &str)] = &[
    ("en", "English"),
    ("ro", "Romanian"),
    ("fr", "French"),
    ("de", "German"),
    ("es", "Spanish"),
    ("it", "Italian"),
    ("pt", "Portuguese"),
    ("nl", "Dutch"),
    ("pl", "Polish"),
    ("ru", "Russian"),
    ("uk", "Ukrainian"),
];

/// The pill is deliberately non-activating. Keep the same action available
/// from the native menu without exposing the question in another window.
struct DismissQuestion(MenuItem<Wry>);

pub(crate) fn set_question_pending(app: &AppHandle, pending: bool) {
    if let Some(item) = app.try_state::<DismissQuestion>() {
        let _ = item.0.set_enabled(pending);
    }
}

/// Build the menu-bar tray icon and wire its menu actions.
pub fn create(app: &AppHandle) -> tauri::Result<()> {
    // Reflect the live dictation-enabled flag (default on).
    let enabled = app.state::<AppState>().dictation_enabled();

    let enable_item = CheckMenuItemBuilder::with_id("enable_dictation", "Enable Dictation")
        .checked(enabled)
        .build(app)?;
    let dismiss = MenuItemBuilder::with_id("dismiss_question", "Dismiss Agent Question")
        .enabled(app.state::<AppState>().ask_desk().pending().is_some())
        .build(app)?;
    app.manage(DismissQuestion(dismiss.clone()));
    let recover_item =
        MenuItemBuilder::with_id("recover_last", "Copy Last Dictation").build(app)?;
    let history_item = MenuItemBuilder::with_id("history", "Dictation History…").build(app)?;

    // "Dictation Language" submenu (Canary quick-switch). Reflects the current
    // language with a checkmark; the full list stays in Settings.
    let current_lang = app.state::<AppState>().stt_language();
    let can_choose_source = app.state::<AppState>().using_canary();
    let lang_items: Vec<CheckMenuItem<Wry>> = TRAY_LANGUAGES
        .iter()
        .map(|(code, label)| {
            CheckMenuItemBuilder::with_id(format!("lang:{code}"), *label)
                .enabled(can_choose_source)
                .checked(*code == current_lang)
                .build(app)
        })
        .collect::<tauri::Result<_>>()?;
    let mut lang_menu = SubmenuBuilder::new(app, "Canary Spoken Language");
    for item in &lang_items {
        lang_menu = lang_menu.item(item);
    }
    let lang_submenu = lang_menu.build()?;

    let settings_item = MenuItemBuilder::with_id("settings", "Settings…").build(app)?;
    let quit_item = MenuItemBuilder::with_id("quit", "Quit Keebye").build(app)?;

    let availability_item = MenuItemBuilder::with_id("availability", "Dictation: checking…")
        .enabled(false)
        .build(app)?;
    let menu = MenuBuilder::new(app)
        .item(&availability_item)
        .item(&enable_item)
        .item(&dismiss)
        .separator()
        .item(&recover_item)
        .item(&history_item)
        .item(&lang_submenu)
        .item(&settings_item)
        .separator()
        .item(&quit_item)
        .build()?;

    // Keep a clone so the menu-event handler can update the checkmark.
    let enable_for_events = enable_item.clone();
    // Language items are cloned into the handler so the selected one can be
    // checked and the others unchecked on switch.
    let lang_for_events = lang_items.clone();

    let source_app = app.clone();
    app.listen("settings-changed", move |_| {
        let state = source_app.state::<AppState>();
        let enabled = state.using_canary();
        let selected = format!("lang:{}", state.stt_language());
        for item in &lang_items {
            let _ = item.set_enabled(enabled);
            let _ = item.set_checked(item.id().as_ref() == selected);
        }
    });

    let status_app = app.clone();
    app.listen("dictation-availability", move |event| {
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(event.payload()) {
            let reason = value["reason"].as_str().unwrap_or("busy");
            let label = match reason {
                "ready" => "Ready",
                "signed_out" => "Sign in required",
                "disabled" => "Disabled",
                "permissions" => "Permissions required",
                _ => "Busy",
            };
            let _ = availability_item.set_text(format!("Dictation: {label}"));
            if let Some(tray) = status_app.tray_by_id("keebye-tray") {
                let _ = tray.set_tooltip(Some(format!("Keebye — {label}")));
            }
        }
    });
    let icon = Image::from_bytes(TRAY_ICON)?;

    TrayIconBuilder::with_id("keebye-tray")
        .icon(icon)
        .icon_as_template(true)
        .tooltip("Keebye")
        .menu(&menu)
        .on_menu_event(move |app, event| match event.id().as_ref() {
            "enable_dictation" => {
                let state = app.state::<AppState>();
                let next = !state.dictation_enabled();
                state.set_dictation_enabled(next);
                let _ = enable_for_events.set_checked(next);
            }
            id if id.starts_with("lang:") => {
                let code = &id["lang:".len()..];
                let state = app.state::<AppState>();
                if let Err(message) = state.set_stt_language(code.to_string()) {
                    let _ = app.emit("session-error", serde_json::json!({ "message": message }));
                }
                // Restore checkmarks even if the native menu toggled before a rejected save.
                let selected = format!("lang:{}", state.stt_language());
                for item in &lang_for_events {
                    let _ = item.set_checked(item.id().as_ref() == selected);
                }
            }
            "dismiss_question" => {
                app.state::<AppState>().ask_desk().dismiss();
            }
            "recover_last" => {
                // Re-copy the most recent dictation to the clipboard.
                let _ = app.state::<AppState>().recover_last_to_clipboard();
            }
            "history" => {
                // A global `open-history` listener (lib.rs) creates/focuses the
                // history window on the main thread.
                let _ = app.emit("open-history", ());
            }
            "settings" => {
                // A global `open-settings` listener (registered in `lib.rs`)
                // creates/focuses the settings window on the main thread.
                let _ = app.emit("open-settings", ());
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .build(app)?;

    Ok(())
}
