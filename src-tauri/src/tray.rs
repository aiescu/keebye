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
        CheckMenuItem, CheckMenuItemBuilder, Menu, MenuBuilder, MenuItem, MenuItemBuilder, Submenu,
        SubmenuBuilder,
    },
    tray::TrayIconBuilder,
    AppHandle, Emitter, Listener, Manager, Wry,
};

#[cfg(target_os = "macos")]
use tauri::menu::MenuItemKind;

use crate::{
    app_state::{
        speech_menu::{Change, SpeechMenu},
        AppState,
    },
    stt::canary::CANARY_V2_LANGUAGES,
};

/// The tray template glyph, embedded at compile time so it resolves regardless
/// of the process working directory (dev `cargo run`) or bundle layout (`.app`).
const TRAY_ICON: &[u8] = include_bytes!("../icons/tray-template.png");
/// Windows shows an icon as it is, on a dark or a light taskbar, so it gets the
/// app icon in color.
const WINDOWS_TRAY_ICON: &[u8] = include_bytes!("../icons/32x32.png");

/// A held menu remains a view of saved preferences. A click that loses
/// access or races a recording must also restore the native checkmarks.
#[derive(Clone)]
struct LanguageMenu {
    submenu: Submenu<Wry>,
    translate: CheckMenuItem<Wry>,
    previous: MenuItem<Wry>,
    languages: Vec<CheckMenuItem<Wry>>,
}

impl LanguageMenu {
    fn build(app: &AppHandle) -> tauri::Result<Self> {
        let translate =
            CheckMenuItemBuilder::with_id("translate", "Translate into English").build(app)?;
        let previous = MenuItemBuilder::with_id("previous_language", "Previous language")
            .enabled(false)
            .build(app)?;
        let mut menu = SubmenuBuilder::new(app, "Canary Spoken Language")
            .item(&previous)
            .item(&translate)
            .separator();
        let languages = CANARY_V2_LANGUAGES
            .iter()
            .map(|(code, label)| {
                CheckMenuItemBuilder::with_id(format!("lang:{code}"), *label).build(app)
            })
            .collect::<tauri::Result<Vec<_>>>()?;
        for item in &languages {
            menu = menu.item(item);
        }
        let view = Self {
            submenu: menu.build()?,
            translate,
            previous,
            languages,
        };
        view.refresh(app.state::<AppState>().speech_menu());
        Ok(view)
    }

    fn refresh(&self, speech: SpeechMenu) {
        let _ = self.submenu.set_enabled(speech.enabled);
        let last = speech.previous_label();
        let _ = self
            .previous
            .set_text(last.as_deref().unwrap_or("Previous language"));
        let _ = self.previous.set_enabled(last.is_some());
        let _ = self.translate.set_enabled(speech.can_translate());
        let _ = self.translate.set_checked(speech.translating);
        let mut title = "Canary Spoken Language".to_owned();
        for (item, &(code, label)) in self.languages.iter().zip(CANARY_V2_LANGUAGES) {
            let selected = Some(code) == speech.source;
            if selected {
                title = if speech.translating {
                    format!("Canary · {label} → English")
                } else {
                    format!("Canary · {label}")
                };
            }
            let _ = item.set_checked(selected);
        }
        let _ = self.submenu.set_text(title);
    }

    fn previous_language(&self, app: &AppHandle) {
        let label = self.previous.text().unwrap_or_default();
        self.select(app, Change::Previous(&label));
    }

    fn select(&self, app: &AppHandle, change: Change<'_>) {
        let state = app.state::<AppState>();
        if let Err(message) = state.change_speech(change) {
            self.refresh(state.speech_menu());
            let _ = app.emit("session-error", serde_json::json!({ "message": message }));
        }
    }
}

struct EnableDictation(CheckMenuItem<Wry>);

pub(crate) fn sync_enabled(app: &AppHandle, enabled: bool) {
    if let Some(item) = app.try_state::<EnableDictation>() {
        let _ = item.0.set_checked(enabled);
    }
}

/// The pill is deliberately non-activating. Keep the same action available
/// from the native menu without exposing the question in another window.
struct DismissQuestion(MenuItem<Wry>);

pub(crate) fn set_question_pending(app: &AppHandle, pending: bool) {
    if let Some(item) = app.try_state::<DismissQuestion>() {
        let _ = item.0.set_enabled(pending);
    }
}

/// Terminals and tasks run on without their window, so the menu tells when one
/// needs the person.
struct FactoryEntry(MenuItem<Wry>);

pub(crate) fn set_needing(app: &AppHandle, needing: usize) {
    if let Some(entry) = app.try_state::<FactoryEntry>() {
        let _ = entry.0.set_text(factory_label(needing));
    }
}

fn factory_label(needing: usize) -> String {
    match needing {
        0 => "Factory…".into(),
        1 => "Factory… (1 needs you)".into(),
        _ => format!("Factory… ({needing} need you)"),
    }
}

/// Stands above "Settings…" while an update waits. An entry cannot be hidden, so
/// it is put into the menu and taken out again.
struct UpdateEntry {
    menu: Menu<Wry>,
    item: MenuItem<Wry>,
}

/// `version` is the update that waits. The caller holds a lock that the main
/// thread may want, so this does not wait for the menu.
pub(crate) fn set_update(app: &AppHandle, version: Option<&str>) {
    let label = version.map(update_label);
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let Some(entry) = handle.try_state::<UpdateEntry>() else {
            return;
        };
        let shown = entry.menu.get("update").is_some();
        if let Some(label) = &label {
            let _ = entry.item.set_text(label);
        }
        if shown && label.is_none() {
            let _ = entry.menu.remove(&entry.item);
        } else if !shown && label.is_some() {
            let items = entry.menu.items().unwrap_or_default();
            if let Some(settings) = items.iter().position(|item| item.id() == "settings") {
                let _ = entry.menu.insert(&entry.item, settings);
            }
        }
    });
}

fn update_label(version: &str) -> String {
    format!("Update to {version}…")
}

/// Tauri's own "Quit" in the Mac's menu bar ends the app at once. This puts one
/// in its place that asks like the tray's. Logging out does not go through it.
#[cfg(target_os = "macos")]
pub fn ask_in_app_menu(app: &AppHandle) -> tauri::Result<()> {
    let menus = app.menu().map(|menu| menu.items()).transpose()?;
    let Some(MenuItemKind::Submenu(menu)) = menus.unwrap_or_default().into_iter().next() else {
        return Ok(());
    };
    let Some(theirs @ MenuItemKind::Predefined(_)) = menu.items()?.pop() else {
        return Ok(());
    };
    let ours = MenuItemBuilder::with_id("quit", format!("Quit {}", app.package_info().name))
        .accelerator("Cmd+Q")
        .build(app)?;
    menu.append(&ours)?;
    menu.remove(&theirs)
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
    let factory_item = MenuItemBuilder::with_id("factory", factory_label(0)).build(app)?;
    app.manage(FactoryEntry(factory_item.clone()));

    let language = LanguageMenu::build(app)?;
    for event in ["settings-changed", "auth-state-changed"] {
        let view = language.clone();
        let handle = app.clone();
        app.listen(event, move |_| {
            let view = view.clone();
            let app = handle.clone();
            let _ = handle
                .run_on_main_thread(move || view.refresh(app.state::<AppState>().speech_menu()));
        });
    }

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
        .item(&factory_item)
        .item(&recover_item)
        .item(&history_item)
        .item(&language.submenu)
        .item(&settings_item)
        .separator()
        .item(&quit_item)
        .build()?;

    app.manage(EnableDictation(enable_item));
    app.manage(UpdateEntry {
        menu: menu.clone(),
        item: MenuItemBuilder::with_id("update", update_label("")).build(app)?,
    });

    let status_app = app.clone();
    app.listen("dictation-availability", move |event| {
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(event.payload()) {
            let reason = value["reason"].as_str().unwrap_or("busy");
            let label = availability_label(reason);
            let _ = availability_item.set_text(format!("Dictation: {label}"));
            if let Some(tray) = status_app.tray_by_id("keebye-tray") {
                let _ = tray.set_tooltip(Some(format!("Keebye: {label}")));
            }
        }
    });
    let icon = Image::from_bytes(if cfg!(windows) {
        WINDOWS_TRAY_ICON
    } else {
        TRAY_ICON
    })?;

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
            }
            "previous_language" => language.previous_language(app),
            "translate" => language.select(app, Change::ToggleTranslation),
            id if id.starts_with("lang:") => {
                language.select(app, Change::Language(&id["lang:".len()..]))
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
            "factory" => crate::windows::show_terminals_from_tray(app),
            "update" => crate::updater::open(app),
            "settings" => {
                // A global `open-settings` listener (registered in `lib.rs`)
                // creates/focuses the settings window on the main thread.
                let _ = app.emit("open-settings", ());
            }
            // Also for the item in the Mac's menu bar, see `ask_in_app_menu`.
            "quit" => crate::factory_terminals::quit::quit(app),
            _ => {}
        })
        .build(app)?;

    Ok(())
}

/// What the menu and the tooltip say for a serialized `AvailabilityReason`.
fn availability_label(reason: &str) -> &'static str {
    match reason {
        "ready" => "Ready",
        "signed_out" => "Sign in required",
        "disabled" => "Disabled",
        "permissions" => "Permissions required",
        "secure_input" => "Paused for secure input",
        "insertion" => "Check typing access in Settings",
        "shortcut" => "Shortcut unavailable",
        _ => "Busy",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app_state::AvailabilityReason::{self, *};

    #[test]
    fn the_menu_tells_how_many_in_the_factory_wait() {
        assert_eq!(factory_label(0), "Factory…");
        assert_eq!(factory_label(1), "Factory… (1 needs you)");
        assert_eq!(factory_label(3), "Factory… (3 need you)");
    }

    #[test]
    fn the_menu_names_the_version_that_waits() {
        assert_eq!(update_label("0.3.1"), "Update to 0.3.1…");
    }

    #[test]
    fn the_menu_names_every_reason_dictation_is_unavailable() {
        // No catch-all: a new reason has to be given its label here.
        let expected = |reason: &AvailabilityReason| match reason {
            Ready => "Ready",
            SignedOut => "Sign in required",
            Disabled => "Disabled",
            Permissions => "Permissions required",
            SecureInput => "Paused for secure input",
            Insertion => "Check typing access in Settings",
            Shortcut => "Shortcut unavailable",
            Busy => "Busy",
        };
        for reason in [
            Ready,
            SignedOut,
            Disabled,
            Permissions,
            SecureInput,
            Insertion,
            Shortcut,
            Busy,
        ] {
            let sent = serde_json::to_value(&reason).unwrap();
            let label = availability_label(sent.as_str().unwrap());
            assert_eq!(label, expected(&reason), "{reason:?}");
        }
    }

    #[test]
    fn the_windows_icon_stands_out_on_a_dark_and_a_light_taskbar() {
        let icon = Image::from_bytes(WINDOWS_TRAY_ICON).unwrap();
        for taskbar in [0x20, 0xF3] {
            let clear = icon.rgba().chunks_exact(4).filter(|pixel| {
                let brightness = pixel[..3].iter().map(|c| i32::from(*c)).sum::<i32>() / 3;
                pixel[3] > 128 && (brightness - taskbar).abs() > 60
            });
            let share = clear.count() * 100 / (icon.width() * icon.height()) as usize;
            assert!(share > 10, "{share}% on {taskbar:#x}");
        }
    }
}
