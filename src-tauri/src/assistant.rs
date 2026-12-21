//! Factory desktop drafts. The user chooses one signed desktop app and
//! reviews the result there. Neither the paste path nor recovery submits it.
use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::app_state::AppState;
use crate::auth::AuthState;
use crate::settings::FactoryDestination;
use crate::{factory_tasks, focus, injector};

const DASHBOARD: &str = "settings";
const EXPIRED: &str = "Sign in again before opening a draft.";
const CHANGED: &str = "Factory is off or its destination changed.";
const MAX_DRAFTS: usize = 8;
const EXPIRY: Duration = Duration::from_secs(15 * 60);
const MAX_BYTES: usize = 64 * 1024;

#[derive(Clone, Serialize)]
pub struct Draft {
    id: String,
    destination: FactoryDestination,
    text: String,
    reason: String,
    #[serde(skip)]
    account: u64,
    #[serde(rename = "expires_in_ms", serialize_with = "remaining")]
    since: Instant,
}

fn remaining<S: serde::Serializer>(since: &Instant, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_u64(EXPIRY.saturating_sub(since.elapsed()).as_millis() as u64)
}

#[derive(Default)]
pub struct Drafts(Mutex<VecDeque<Draft>>);

impl Drafts {
    fn update<T>(
        &self,
        account: u64,
        now: Instant,
        apply: impl FnOnce(&mut VecDeque<Draft>) -> T,
    ) -> T {
        let mut queue = self.0.lock().unwrap_or_else(|e| e.into_inner());
        queue.retain(|d| d.account == account && now.saturating_duration_since(d.since) < EXPIRY);
        apply(&mut queue)
    }

    fn keep(&self, draft: Draft) {
        self.update(draft.account, draft.since, |queue| {
            queue.push_back(draft);
            if queue.len() > MAX_DRAFTS {
                queue.pop_front();
            }
        });
    }

    fn expire(&self, now: Instant) {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|d| now.saturating_duration_since(d.since) < EXPIRY);
    }

    pub(crate) fn clear(&self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }
}

/// Drop all account-bound drafts and stop any coding jobs before another
/// account or another enabled period can reuse this window.
pub(crate) fn reset(app: &AppHandle) {
    if let Some(drafts) = app.try_state::<Drafts>() {
        drafts.clear();
    }
    factory_tasks::revoke(app);
}

fn current_account(app: &AppHandle) -> Option<u64> {
    app.state::<AuthState>().session_epoch()
}

fn draft_ready(app: &AppHandle, account: u64, dest: FactoryDestination) -> bool {
    current_account(app) == Some(account) && app.state::<AppState>().allows_destination(dest)
}

fn receiver(dest: FactoryDestination) -> Option<(&'static str, &'static [&'static str])> {
    #[cfg(target_os = "macos")]
    const CHAT: &[&str] = &["com.openai.codex", "com.openai.chat"];
    #[cfg(target_os = "windows")]
    const CHAT: &[&str] = &["ChatGPT.exe", "Codex.exe"];
    #[cfg(target_os = "macos")]
    const CLAUDE: &[&str] = &["com.anthropic.claudefordesktop"];
    #[cfg(target_os = "windows")]
    const CLAUDE: &[&str] = &["Claude.exe"];
    match dest {
        FactoryDestination::ChatGpt => Some(("ChatGPT", CHAT)),
        FactoryDestination::Claude => Some(("Claude", CLAUDE)),
        FactoryDestination::Tasks => None,
    }
}

fn validate(text: &str) -> Result<(), String> {
    if text.trim().is_empty() || text.contains('\0') {
        return Err("Add text to your draft first.".into());
    }
    if text.len() > MAX_BYTES {
        return Err("Split this draft into smaller parts.".into());
    }
    Ok(())
}

struct Target;
impl Drop for Target {
    fn drop(&mut self) {
        focus::finish_assistant();
    }
}

/// Keep activation, native field identity and paste on one thread. Never
/// open a web URL with user text or search by a window's display name.
fn paste(
    app: &AppHandle,
    account: u64,
    dest: FactoryDestination,
    text: &str,
) -> Result<String, String> {
    validate(text)?;
    let (name, ids) = receiver(dest).ok_or("Open the coding task editor to review this task.")?;
    let allowed = || draft_ready(app, account, dest);
    if !allowed() {
        return Err(CHANGED.into());
    }
    let _target = Target;
    if !focus::activate_assistant(ids) {
        return Err(format!(
            "Open {name} and place the cursor in its message box."
        ));
    }
    let deadline = Instant::now() + Duration::from_millis(1400);
    loop {
        if !allowed() {
            return Err(CHANGED.into());
        }
        if focus::assistant_input_ready(ids) {
            break;
        }
        if Instant::now() >= deadline {
            return Err(format!("Select the message box in {name}, then try again."));
        }
        std::thread::sleep(Duration::from_millis(45));
    }
    if !injector::paste_draft(text, || focus::assistant_input_ready(ids) && allowed()) {
        return Err(format!(
            "Check the {name} message box and clipboard, then try again."
        ));
    }
    Ok(format!("Review in {name} before sending"))
}

/// Leave an unsent draft in memory only. The notification carries no text.
/// A dashboard opened after the event can query the same bounded queue.
pub(crate) fn dispatch(
    app: &AppHandle,
    account: u64,
    destination: FactoryDestination,
    text: &str,
) -> Result<String, String> {
    validate(text)?;
    if !draft_ready(app, account, destination) {
        return Err(CHANGED.into());
    }
    let result = if destination == FactoryDestination::Tasks {
        if factory_tasks::ai_factory_pro(app) {
            factory_tasks::draft_from_gesture(app, text)
        } else {
            Err(factory_tasks::TASKS_NEED_PRO.into())
        }
    } else {
        paste(app, account, destination, text)
    };
    if let Err(reason) = result {
        if !draft_ready(app, account, destination) {
            return Err(CHANGED.into());
        }
        app.state::<Drafts>().keep(Draft {
            id: uuid::Uuid::new_v4().to_string(),
            account,
            destination,
            reason,
            text: text.to_owned(),
            since: Instant::now(),
        });
        // Expire the native copy even if the dashboard is never opened.
        // The timer captures no transcript and cannot purge a newer session.
        let handle = app.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(EXPIRY).await;
            handle.state::<Drafts>().expire(Instant::now());
        });
        crate::windows::show_settings_deferred(app);
        let _ = app.emit_to(DASHBOARD, "factory-draft-ready", ());
        return Ok("Review your draft in Keebye".into());
    }
    result
}

fn dashboard(app: &AppHandle, webview: &tauri::Webview) -> Result<u64, String> {
    factory_tasks::admit(webview.label(), false, false)?;
    current_account(app).ok_or_else(|| EXPIRED.into())
}

#[tauri::command]
pub fn factory_drafts(app: AppHandle, webview: tauri::Webview) -> Result<Vec<Draft>, String> {
    let account = dashboard(&app, &webview)?;
    Ok(app
        .state::<Drafts>()
        .update(account, Instant::now(), |q| q.iter().cloned().collect()))
}

#[tauri::command]
pub fn factory_discard(app: AppHandle, webview: tauri::Webview, id: String) -> Result<(), String> {
    let account = dashboard(&app, &webview)?;
    app.state::<Drafts>()
        .update(account, Instant::now(), |q| q.retain(|d| d.id != id));
    Ok(())
}

#[tauri::command]
pub async fn factory_paste(
    app: AppHandle,
    webview: tauri::Webview,
    destination: FactoryDestination,
    text: String,
    draft_id: Option<String>,
) -> Result<String, String> {
    let account = dashboard(&app, &webview)?;
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let _pause = state
            .admission
            .reserve_update()
            .ok_or("Finish dictating first.")?;
        let drafts = app.state::<Drafts>();
        if let Some(id) = draft_id.as_ref() {
            let exists = drafts.update(account, Instant::now(), |queue| {
                queue
                    .iter()
                    .any(|d| &d.id == id && d.destination == destination)
            });
            if !exists {
                return Err(
                    "This draft expired or was dismissed. Copy your edits before leaving.".into(),
                );
            }
        }
        let result = paste(&app, account, destination, &text)?;
        if let Some(id) = draft_id {
            drafts.update(account, Instant::now(), |q| q.retain(|d| d.id != id));
        }
        Ok(result)
    })
    .await
    .map_err(|_| "Could not open the desktop app. Your draft is still here.".to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_desktop_selection_can_activate_a_named_target() {
        assert!(receiver(FactoryDestination::Tasks).is_none());
        let (chat, chat_ids) = receiver(FactoryDestination::ChatGpt).unwrap();
        let (claude, claude_ids) = receiver(FactoryDestination::Claude).unwrap();
        assert_eq!(chat, "ChatGPT");
        assert_eq!(claude, "Claude");
        assert!(!chat_ids.is_empty() && !claude_ids.is_empty());
        assert!(chat_ids.iter().all(|id| !claude_ids.contains(id)));
        assert!(validate(" \n").is_err());
        assert!(validate("ok\0hidden").is_err());
        assert!(validate(&"a".repeat(MAX_BYTES + 1)).is_err());
        assert!(validate("Verifică testele\nShow me what failed").is_ok());
    }

    #[test]
    fn drafts_belong_to_one_session_and_expire_even_after_a_webview_reload() {
        let now = Instant::now();
        let drafts = Drafts::default();
        for n in 0..=MAX_DRAFTS {
            drafts.keep(Draft {
                id: n.to_string(),
                account: 1,
                destination: FactoryDestination::Claude,
                text: "private".into(),
                reason: "no window".into(),
                since: now,
            });
        }
        drafts.update(1, now, |q| {
            assert_eq!(q.len(), MAX_DRAFTS);
            assert_eq!(q[0].id, "1");
            let value = serde_json::to_value(&q[0]).unwrap();
            assert!(value.get("account").is_none());
            assert!(value.get("since").is_none());
            assert!(value["expires_in_ms"].as_u64().unwrap() <= EXPIRY.as_millis() as u64);
        });
        let saved = drafts.update(1, now, |q| q[0].clone());
        assert!(drafts.update(2, now, |q| q.is_empty()));
        drafts.keep(saved.clone());
        assert!(drafts.update(1, now + EXPIRY, |q| q.is_empty()));
        drafts.keep(saved.clone());
        drafts.keep(Draft {
            since: now + Duration::from_secs(2),
            ..saved
        });
        drafts.expire(now + EXPIRY);
        assert_eq!(drafts.0.lock().unwrap().len(), 1);
        drafts.clear();
        assert!(drafts.update(1, now, |q| q.is_empty()));
    }
}
