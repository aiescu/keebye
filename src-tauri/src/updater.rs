//! Keebye looks for updates by itself and says so quietly: with an entry in its
//! menu and a mark on Settings. Installing one is an explicit action there.
use crate::app_state::{self, AppState};
use crate::windows::SETTINGS;
use keebye_core::due::due;
use serde::Serialize;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, SystemTime};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_updater::{Error, Update, UpdaterExt};

/// How long after a look the next one comes, and how long after one that failed.
const LOOK_EVERY: Duration = Duration::from_secs(24 * 60 * 60);
const LOOK_AGAIN: Duration = Duration::from_secs(60 * 60);
/// How often Keebye asks the clock whether that is now. A timer over the whole
/// day would stand still while the computer sleeps.
const TICK: Duration = Duration::from_secs(60);
/// A look without an answer by then has failed. The plugin sets no limit, and
/// one for its client would count for the download as well.
const ANSWER: Duration = Duration::from_secs(60);

/// For the page of Settings: ask [`update_asked`].
const OPEN: &str = "update-open";

#[derive(Clone, Debug, PartialEq, Serialize)]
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
impl UpdateDto {
    /// The version that waits for the person to install it.
    fn waiting(&self) -> Option<&str> {
        self.version
            .as_deref()
            .filter(|_| self.status != "installed")
    }

    /// An install, or a look that the person asked for, is going on. After an
    /// install there is nothing to look for until Keebye starts again.
    fn busy(&self) -> bool {
        matches!(self.status, "checking" | "installing" | "installed")
    }
}
#[derive(Default)]
struct Inner {
    dto: UpdateDto,
    pending: Option<Update>,
    /// When the last look ended, and whether the feed answered.
    looked: Option<(SystemTime, bool)>,
    /// The person chose the update in the menu, and Settings has not shown it yet.
    asked: bool,
}
#[derive(Default)]
pub struct UpdateState(Mutex<Inner>);
impl UpdateState {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }
}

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
        let mut inner = state.lock();
        if inner.dto.status == self.status {
            inner.dto.status = if self.status == "checking" {
                "look_failed"
            } else {
                "error"
            };
            inner.dto.error = Some("Update operation interrupted. Retry from Settings.".into());
            publish(&self.app, &inner.dto);
        }
    }
}

fn publish(app: &AppHandle, dto: &UpdateDto) {
    let _ = app.emit("update-status", dto);
    crate::tray::set_update(app, dto.waiting());
}
#[tauri::command]
pub fn update_status(app: AppHandle) -> UpdateDto {
    app.state::<UpdateState>().lock().dto.clone()
}

/// The entry in the menu: Settings, at the row of the update.
pub(crate) fn open(app: &AppHandle) {
    app.state::<UpdateState>().lock().asked = true;
    crate::windows::show_settings_deferred(app);
    // A window that opens only now asks by itself.
    let _ = app.emit_to(SETTINGS, OPEN, ());
}

/// Whether the person came from that entry. Said once.
#[tauri::command]
pub fn update_asked(app: AppHandle, webview: tauri::Webview) -> bool {
    webview.label() == SETTINGS && std::mem::take(&mut app.state::<UpdateState>().lock().asked)
}

/// Asks the feed.
async fn look(app: &AppHandle) -> Result<Option<Update>, Error> {
    let answer = async { app.updater()?.check().await };
    tokio::time::timeout(ANSWER, answer)
        .await
        .unwrap_or_else(|_| Err(Error::Network("the feed did not answer".into())))
}

/// Writes down what a look brought. Nothing moves on the screen without news.
fn looked(app: &AppHandle, inner: &mut Inner, found: Result<Option<Update>, Error>) {
    let found = match found {
        Ok(update) => {
            inner.pending = update;
            let update = inner.pending.as_ref();
            Ok(update.map(|update| (update.version.clone(), update.body.clone())))
        }
        Err(error) => {
            eprintln!("keebye: could not look for updates ({error})");
            Err((failed_look(&error, cfg!(windows)), error.to_string()))
        }
    };
    let answered = !matches!(found, Err(("look_failed", _)));
    inner.looked = Some((SystemTime::now(), answered));
    let dto = after_look(&inner.dto, found);
    if dto.version.is_none() {
        inner.pending = None;
    }
    if dto != inner.dto {
        inner.dto = dto;
        publish(app, &inner.dto);
    }
}

/// What is known after a look. One that failed takes nothing back: the update
/// that was found before it is still there.
fn after_look(
    known: &UpdateDto,
    found: Result<Option<(String, Option<String>)>, (&'static str, String)>,
) -> UpdateDto {
    let (status, news, error) = match found {
        Err(("look_failed", _)) if known.version.is_some() => {
            return UpdateDto {
                status: "available",
                error: None,
                ..known.clone()
            }
        }
        Err((status, error)) => (status, None, Some(error)),
        Ok(None) => ("up_to_date", None, None),
        Ok(news) => ("available", news, None),
    };
    let (version, body) = news.unzip();
    UpdateDto {
        status,
        version,
        body: body.flatten(),
        error,
    }
}

/// Looks for an update at the start, once a day, and an hour after a look that
/// failed, for as long as Keebye runs.
pub async fn keep_looking(app: AppHandle) {
    loop {
        let last = app.state::<UpdateState>().lock().looked;
        if look_due(last, SystemTime::now()) {
            look_by_itself(&app).await;
        }
        tokio::time::sleep(TICK).await;
    }
}

fn look_due(last: Option<(SystemTime, bool)>, now: SystemTime) -> bool {
    last.is_none_or(|(at, answered)| due(at, if answered { LOOK_EVERY } else { LOOK_AGAIN }, now))
}

/// The person did not ask for this one, so it neither says that it looks nor
/// gets in the way of an install.
async fn look_by_itself(app: &AppHandle) {
    let state = app.state::<UpdateState>();
    if state.lock().dto.busy() {
        return;
    }
    let found = look(app).await;
    let mut inner = state.lock();
    // What the person started in the meantime goes on.
    if !inner.dto.busy() {
        looked(app, &mut inner, found);
    }
}

#[tauri::command]
pub async fn check_for_updates(app: AppHandle) -> Result<UpdateDto, String> {
    if crate::settings::PREVIEW {
        return Ok(update_status(app));
    }
    {
        let state = app.state::<UpdateState>();
        let mut inner = state.lock();
        if inner.dto.busy() {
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
    let found = look(&app).await;
    let state = app.state::<UpdateState>();
    let mut inner = state.lock();
    operation.completed = true;
    looked(&app, &mut inner, found);
    Ok(inner.dto.clone())
}

/// The plugin looks for the platform before it compares the versions, and the
/// feed may list no Windows build. Checking again does not help then.
fn failed_look(error: &Error, windows: bool) -> &'static str {
    match error {
        Error::TargetNotFound(_) | Error::TargetsNotFound(_) if windows => "by_hand",
        _ => "look_failed",
    }
}

/// The Windows installer closes Keebye, and a coding task, a chat or a program
/// in a terminal would end halfway.
/// On macOS the update applies at the next launch.
pub(crate) fn spare_tasks(installer_closes_keebye: bool) -> Result<(), String> {
    if installer_closes_keebye && crate::local_agents::open_tasks() > 0 {
        return Err("A coding task is still open, and Keebye closes to install the update. Finish or stop the task first.".into());
    }
    if installer_closes_keebye && crate::agent_chat::at_work() > 0 {
        return Err("A chat is not finished, and Keebye closes to install the update. Stop it or wait for the answer first.".into());
    }
    if installer_closes_keebye && crate::factory_terminals::any_running() {
        return Err("A terminal is still running, and Keebye closes to install the update. Close your terminals first.".into());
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
        "Keebye is still busy. Finish your dictation or wait a moment, then choose Install update again.",
    )?;
    let update = {
        let state = app.state::<UpdateState>();
        let mut inner = state.lock();
        if inner.dto.busy() {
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
    let failed = |error: Error| ("error", error.to_string());
    let result = async {
        let installer = update.download(|_, _| {}, || {}).await.map_err(failed)?;
        // A task can have started since. On Windows, install never returns.
        spare_tasks(cfg!(windows)).map_err(|reason| ("available", reason))?;
        // It also skips what Keebye does when it quits.
        #[cfg(windows)]
        {
            app.state::<AppState>().ask_desk().keep_review();
            crate::injector::finish_restore();
        }
        update.install(installer).map_err(failed)
    }
    .await;
    drop(reservation);
    app_state::emit_availability(&app);
    let state = app.state::<UpdateState>();
    let mut inner = state.lock();
    if result.is_ok() {
        inner.pending = None;
    }
    operation.completed = true;
    let told = after_install(&mut inner.dto, result);
    publish(&app, &told);
    // No automatic restart. Settings explains that the update applies on next launch.
    Ok(told)
}

/// What Settings hears after an install. One that had to wait is said once, with
/// its reason: a window that opens later finds an update that can be installed.
fn after_install(dto: &mut UpdateDto, result: Result<(), (&'static str, String)>) -> UpdateDto {
    let (status, error) = match result {
        Ok(()) => ("installed", None),
        Err((status, error)) => (status, Some(error)),
    };
    dto.status = status;
    dto.error = error;
    let told = dto.clone();
    if status == "available" {
        dto.error = None;
    }
    told
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: Duration = Duration::from_secs(60 * 60);

    fn known(status: &'static str, version: Option<&str>) -> UpdateDto {
        UpdateDto {
            status,
            version: version.map(Into::into),
            body: version.map(|_| "Faster.".into()),
            error: None,
        }
    }

    #[test]
    fn a_feed_without_windows_is_no_error_there() {
        let missing = [
            Error::TargetNotFound("windows-x86_64".into()),
            Error::TargetsNotFound(vec!["windows-x86_64-nsis".into(), "windows-x86_64".into()]),
        ];
        for error in &missing {
            assert_eq!(failed_look(error, true), "by_hand");
            assert_eq!(failed_look(error, false), "look_failed");
        }
        for error in [Error::ReleaseNotFound, Error::Network("offline".into())] {
            assert_eq!(failed_look(&error, true), "look_failed");
        }
    }

    #[test]
    fn keebye_looks_at_the_start_then_once_a_day_and_an_hour_after_a_failure() {
        let at = SystemTime::now();
        assert!(look_due(None, at));
        assert!(!look_due(Some((at, true)), at + 23 * HOUR));
        assert!(look_due(Some((at, true)), at + 24 * HOUR));
        // The computer slept in between.
        assert!(look_due(Some((at, true)), at + 48 * HOUR));
        assert!(!look_due(Some((at, false)), at + HOUR / 2));
        assert!(look_due(Some((at, false)), at + HOUR));
    }

    #[test]
    fn no_look_starts_during_an_install_or_after_it() {
        for status in ["checking", "installing", "installed"] {
            assert!(known(status, Some("0.3.1")).busy(), "{status}");
        }
        for status in ["idle", "available", "up_to_date", "by_hand", "look_failed"] {
            assert!(!known(status, None).busy(), "{status}");
        }
        // An install that failed can be repeated, and a look may help.
        assert!(!known("error", Some("0.3.1")).busy());
    }

    #[test]
    fn a_look_that_fails_takes_back_no_update_that_was_found() {
        let offline = || Err(("look_failed", "offline".to_string()));
        for status in ["available", "checking", "error"] {
            let after = after_look(&known(status, Some("0.3.1")), offline());
            assert_eq!(after, known("available", Some("0.3.1")), "{status}");
        }
        let after = after_look(&known("up_to_date", None), offline());
        assert_eq!((after.status, after.version), ("look_failed", None));
        assert_eq!(after.error.as_deref(), Some("offline"));
    }

    #[test]
    fn a_look_that_was_answered_replaces_what_was_known() {
        let before = known("available", Some("0.3.1"));
        let newer = Ok(Some(("0.3.2".to_string(), None)));
        let after = after_look(&before, newer);
        assert_eq!(
            (after.status, after.waiting()),
            ("available", Some("0.3.2"))
        );
        assert_eq!(after.body, None);
        // It was taken down, or the feed lost its Windows build.
        assert_eq!(after_look(&before, Ok(None)), known("up_to_date", None));
        let missing = Err(("by_hand", "windows-x86_64".to_string()));
        let after = after_look(&before, missing);
        assert_eq!((after.status, after.waiting()), ("by_hand", None));
    }

    #[test]
    fn an_install_that_has_to_wait_after_the_download_says_what_for_and_can_be_repeated() {
        let mut dto = known("installing", Some("0.3.1"));
        let told = after_install(&mut dto, Err(("available", "A terminal runs.".into())));
        assert_eq!(told.error.as_deref(), Some("A terminal runs."));
        assert_eq!((told.status, told.waiting()), ("available", Some("0.3.1")));
        assert_eq!(dto, known("available", Some("0.3.1")), "said once");

        let mut dto = known("installing", Some("0.3.1"));
        let told = after_install(&mut dto, Err(("error", "disk full".into())));
        assert_eq!(
            (told.status, told.error.as_deref()),
            ("error", Some("disk full"))
        );
        assert_eq!(dto, told);
        let told = after_install(&mut dto, Ok(()));
        assert_eq!(
            (told.status, told.error, told.version),
            ("installed", None, dto.version)
        );
    }

    #[test]
    fn an_update_waits_until_it_is_installed() {
        for status in ["available", "checking", "installing", "error"] {
            let dto = known(status, Some("0.3.1"));
            assert_eq!(dto.waiting(), Some("0.3.1"), "{status}");
        }
        assert_eq!(known("installed", Some("0.3.1")).waiting(), None);
        // Nothing can be installed here, so nothing is announced every day.
        assert_eq!(known("by_hand", None).waiting(), None);
    }
}
