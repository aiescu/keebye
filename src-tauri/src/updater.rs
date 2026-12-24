//! Checks announce updates; installation is an explicit Settings action.
use crate::app_state::{self, AppState};
use serde::Serialize;
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_updater::{Update, UpdaterExt};

#[derive(Clone, Serialize)]
pub struct UpdateDto {
    pub status: &'static str,
    pub version: Option<String>,
    pub body: Option<String>,
    pub error: Option<String>,
}
impl Default for UpdateDto {
    fn default() -> Self {
        Self {
            status: if crate::settings::PREVIEW {
                "preview"
            } else {
                "idle"
            },
            version: None,
            body: None,
            error: None,
        }
    }
}
#[derive(Default)]
struct Inner {
    dto: UpdateDto,
    pending: Option<Update>,
}
#[derive(Default)]
pub struct UpdateState(Mutex<Inner>);

/// Cancellation or unwinding must not leave Settings permanently "installing".
struct OperationGuard {
    app: AppHandle,
    status: &'static str,
    completed: bool,
}
impl Drop for OperationGuard {
    fn drop(&mut self) {
        if self.completed {
            return;
        }
        let state = self.app.state::<UpdateState>();
        let mut inner = state.0.lock().unwrap_or_else(|p| p.into_inner());
        if inner.dto.status == self.status {
            inner.dto.status = "error";
            inner.dto.error = Some("Update operation interrupted. Retry from Settings.".into());
            publish(&self.app, &inner.dto);
        }
    }
}

fn publish(app: &AppHandle, dto: &UpdateDto) {
    let _ = app.emit("update-status", dto);
}
#[tauri::command]
pub fn update_status(app: AppHandle) -> UpdateDto {
    app.state::<UpdateState>()
        .0
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .dto
        .clone()
}

#[tauri::command]
pub async fn check_for_updates(app: AppHandle) -> Result<UpdateDto, String> {
    if crate::settings::PREVIEW {
        return Ok(update_status(app));
    }
    {
        let state = app.state::<UpdateState>();
        let mut inner = state.0.lock().unwrap_or_else(|p| p.into_inner());
        if matches!(inner.dto.status, "checking" | "installing" | "installed") {
            return Ok(inner.dto.clone());
        }
        inner.dto.status = "checking";
        inner.dto.error = None;
        publish(&app, &inner.dto);
    }
    let mut operation = OperationGuard {
        app: app.clone(),
        status: "checking",
        completed: false,
    };
    let result = async { app.updater()?.check().await }.await;
    let state = app.state::<UpdateState>();
    let mut inner = state.0.lock().unwrap_or_else(|p| p.into_inner());
    match result {
        Ok(update) => {
            inner.dto = UpdateDto {
                status: if update.is_some() {
                    "available"
                } else {
                    "up_to_date"
                },
                version: update.as_ref().map(|u| u.version.clone()),
                body: update.as_ref().and_then(|u| u.body.clone()),
                error: None,
            };
            inner.pending = update;
        }
        Err(error) => {
            inner.dto.status = failed_check(&error, cfg!(windows));
            inner.dto.error = Some(error.to_string());
        }
    }
    operation.completed = true;
    publish(&app, &inner.dto);
    Ok(inner.dto.clone())
}

/// The plugin looks for the platform before it compares the versions, and the
/// feed may list no Windows build. Checking again does not help then.
fn failed_check(error: &tauri_plugin_updater::Error, windows: bool) -> &'static str {
    use tauri_plugin_updater::Error::{TargetNotFound, TargetsNotFound};
    match error {
        TargetNotFound(_) | TargetsNotFound(_) if windows => "by_hand",
        _ => "error",
    }
}

/// The Windows installer closes Keebye, and a coding task, a chat or a program
/// in a terminal would end halfway.
/// On macOS the update applies at the next launch.
pub(crate) fn spare_tasks(installer_closes_keebye: bool) -> Result<(), String> {
    if installer_closes_keebye && crate::local_agents::open_tasks() > 0 {
        return Err("A coding task is still open, and Keebye closes to install the update. Finish or stop the task first".into());
    }
    if installer_closes_keebye && crate::agent_chat::at_work() > 0 {
        return Err("A chat is not finished, and Keebye closes to install the update. Stop it or wait for the answer first".into());
    }
    if installer_closes_keebye && crate::factory_terminals::any_running() {
        return Err("A terminal is still running, and Keebye closes to install the update. Close your terminals first".into());
    }
    Ok(())
}

#[tauri::command]
pub async fn install_update(app: AppHandle) -> Result<UpdateDto, String> {
    if crate::settings::PREVIEW {
        return Ok(update_status(app));
    }
    spare_tasks(cfg!(windows))?;
    let pipeline = app.state::<AppState>();
    let reservation = pipeline.admission.reserve_update().ok_or(
        "Dictation is busy. Stop recording and wait for processing to finish before installing.",
    )?;
    let update = {
        let state = app.state::<UpdateState>();
        let mut inner = state.0.lock().unwrap_or_else(|p| p.into_inner());
        if matches!(inner.dto.status, "checking" | "installing" | "installed") {
            return Err("Update is already in progress or installed.".into());
        }
        let update = inner.pending.clone().ok_or("Check for updates first.")?;
        inner.dto.status = "installing";
        inner.dto.error = None;
        publish(&app, &inner.dto);
        update
    };
    app_state::emit_availability(&app);
    let mut operation = OperationGuard {
        app: app.clone(),
        status: "installing",
        completed: false,
    };
    let result = async {
        let installer = update
            .download(|_, _| {}, || {})
            .await
            .map_err(|error| error.to_string())?;
        // A task can have started since. On Windows, install never returns.
        spare_tasks(cfg!(windows))?;
        // It also skips what Keebye does when it quits.
        #[cfg(windows)]
        {
            app.state::<AppState>().ask_desk().keep_review();
            crate::injector::finish_restore();
        }
        update.install(installer).map_err(|error| error.to_string())
    }
    .await;
    drop(reservation);
    app_state::emit_availability(&app);
    let state = app.state::<UpdateState>();
    let mut inner = state.0.lock().unwrap_or_else(|p| p.into_inner());
    match result {
        Ok(()) => {
            inner.dto.status = "installed";
            inner.pending = None;
        }
        Err(error) => {
            inner.dto.status = "error";
            inner.dto.error = Some(error);
        }
    }
    operation.completed = true;
    publish(&app, &inner.dto);
    // No automatic restart. Settings explains that the update applies on next launch.
    Ok(inner.dto.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tauri_plugin_updater::Error;

    #[test]
    fn a_feed_without_windows_is_no_error_there() {
        let missing = [
            Error::TargetNotFound("windows-x86_64".into()),
            Error::TargetsNotFound(vec!["windows-x86_64-nsis".into(), "windows-x86_64".into()]),
        ];
        for error in &missing {
            assert_eq!(failed_check(error, true), "by_hand");
            assert_eq!(failed_check(error, false), "error");
        }
        for error in [Error::ReleaseNotFound, Error::Network("offline".into())] {
            assert_eq!(failed_check(&error, true), "error");
        }
    }
}
