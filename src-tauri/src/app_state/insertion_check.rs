//! A fixed, local sample for the dashboard's dictation check. This command
//! never accepts text, paths, keycodes or a destination from the webview.
use super::{focus, injector, AppState, Ordering};
use tauri::Manager;

const SAMPLE: &str = "Hello from Keebye.";

#[tauri::command]
pub async fn test_insertion(window: tauri::WebviewWindow, typing: bool) -> Result<(), String> {
    crate::windows::only_from(
        window.label(),
        crate::windows::SETTINGS,
        "Open the dictation check from Home.",
    )?;
    tauri::async_runtime::spawn_blocking(move || run(window, typing))
        .await
        .map_err(|_| "The insertion check stopped. Try again.".to_string())?
}

fn run(window: tauri::WebviewWindow, typing: bool) -> Result<(), String> {
    let state = window.state::<AppState>();
    let auth = window.state::<crate::auth::AuthState>();
    let epoch = auth.session_epoch().ok_or("Sign in to test insertion.")?;
    let _reservation = state
        .admission
        .reserve_settings()
        .ok_or("Wait until dictation finishes.")?;
    if crate::paste_key::insertion_access() == "blocked" {
        return Err("macOS blocked insertion. Review Accessibility in Settings.".into());
    }
    let ready = || {
        state.auth_ok.load(Ordering::Acquire)
            && auth.session_epoch() == Some(epoch)
            && window.is_focused().unwrap_or(false)
            && !focus::secure_input_active()
            && !focus::secure_field_focused()
            && crate::paste_key::foreground_pid() == Some(std::process::id() as i32)
    };
    if !ready() {
        return Err("Keep this window in front and close any password prompts.".into());
    }
    if typing {
        if crate::paste_key::type_while(&mut { SAMPLE }, None, &ready) != Ok(true) {
            return Err("Typing stopped. Keep this window in front and try again.".into());
        }
    } else if injector::paste_draft(SAMPLE, ready).is_err() {
        // The draft path intentionally rejects private or unresolvable
        // clipboard data. Never overwrite it to make a test pass.
        return Err(
            "Couldn’t safely paste the sample. Try Test typing or copy plain text first.".into(),
        );
    }
    // The webview still has to observe the exact sample in the focused field.
    Ok(())
}
