//! The chats with Kee, the agent of Keebye. It works through the Claude Code or
//! Codex that the person has installed, with their account, one program for one
//! message.

mod command;
mod desk;
pub(crate) mod instructions;
mod work;

#[cfg(test)]
mod courses;
#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use keebye_core::agent::{Access, MOST_NAME_CHARS, MOST_NOTE_CHARS, NAME};
use keebye_core::chat::record::{Folder, Row};
use keebye_core::chat::standing::Cut;
use keebye_core::chat::turn::Moment;
use keebye_core::chat::{Item, Works};
use keebye_core::owner::Account;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::db::{Db, OwnAgent};
use crate::factory_tasks::{permit_for, signed_in, work_scope};
use crate::local_agents::picker::{self, Kind, ProjectOption};
use crate::local_agents::{self, Agent, Permit, Program};
use crate::windows::{SETTINGS, TERMINALS};
use desk::{Around, Desk, Message, Place, Told, SIGNED_OUT};

/// How a chat stands, and what is new in it.
const CHAT: &str = "agent-chat";
/// Ask [`agent_chats`] again.
const CHATS: &str = "agent-chats-changed";
const WINDOWS: [&str; 2] = [SETTINGS, TERMINALS];

const WRONG_WINDOW: &str = "Chats can only be used in Keebye's own windows";
const NEED_PRO: &str = "Kee is part of Keebye Pro.";
const NOT_CHECKED: &str =
    "Keebye could not check your sign-in. Connect to the internet, then try again.";
const NO_AGENT: &str =
    "Kee works through Claude Code or Codex, and Keebye cannot find either on this computer. Install one of them, then try again.";
const NO_FOLDER: &str = "Keebye could not make a folder for Kee. Check that your disk has space.";
const FAILED: &str = "That did not work. Try again in a moment.";
const LONG_NAME: &str = "This name is too long. Use up to 40 characters.";
const LONG_NOTE: &str = "These notes are too long. Use up to 2,000 characters.";

/// Who Kee is on this computer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSetup {
    pub name: String,
    pub note: String,
    /// The program for new chats. `None` when both are there and the person
    /// has not chosen.
    pub works: Option<Works>,
    pub found: Vec<Works>,
    /// Why Kee cannot work now.
    pub blocked: Option<Blocked>,
    /// Why nothing here is saved now.
    pub unkept: Option<String>,
}

/// The page goes by `why` and shows `text`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Blocked {
    pub why: Why,
    pub text: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Why {
    SignedOut,
    /// The plan has no Pro.
    Pro,
    /// It has, but that has to be checked again.
    Paused,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Chat {
    #[serde(flatten)]
    pub row: Row,
    pub items: Vec<Item>,
}

#[derive(Clone, Serialize)]
struct News<'a> {
    row: &'a Row,
    items: &'a [Item],
}

/// A time in Unix seconds, as the page reads it.
fn iso(unix: i64) -> String {
    local_agents::iso8601_at(unix)
}

fn tool(works: Works) -> Agent {
    match works {
        Works::Claude => Agent::Claude,
        Works::Codex => Agent::Codex,
    }
}

fn found() -> Vec<Works> {
    let here = |works: &Works| local_agents::program(tool(*works)).is_some();
    [Works::Claude, Works::Codex]
        .into_iter()
        .filter(here)
        .collect()
}

/// Which program works in new chats. The only one is used without asking.
fn works(chosen: Option<Works>, found: &[Works]) -> Option<Works> {
    let chosen = chosen.filter(|works| found.contains(works));
    match found {
        [only] => Some(*only),
        _ => chosen,
    }
}

/// The person's words as they are kept, or what is wrong with them.
fn own_words(name: &str, note: &str) -> Result<(String, String), String> {
    let line = |c: char| if c.is_control() { ' ' } else { c };
    let name = name.chars().map(line).collect::<String>();
    let name = name.trim();
    if name.chars().count() > MOST_NAME_CHARS {
        return Err(LONG_NAME.into());
    }
    let note = note.replace("\r\n", "\n");
    let shown = |c: &char| !c.is_control() || matches!(c, '\n' | '\t');
    let note = note.chars().filter(shown).collect::<String>();
    let note = note.trim();
    if note.chars().count() > MOST_NOTE_CHARS {
        return Err(LONG_NOTE.into());
    }
    let name = if name == NAME { "" } else { name };
    Ok((name.into(), note.into()))
}

/// Kee's own folder, for whatever has no project. It is there and empty.
pub(crate) fn own_folder() -> Result<PathBuf, String> {
    let data = dirs::config_dir().ok_or(NO_FOLDER)?;
    let folder = data.join(crate::settings::data_dir_name()).join("kee");
    std::fs::create_dir_all(&folder).map_err(|_| NO_FOLDER)?;
    Ok(folder)
}

/// The app, as the chats know it.
struct App(AppHandle);

impl Around for App {
    fn who(&self) -> Option<Account> {
        crate::factory_terminals::who(&self.0)
    }

    fn permit(&self, owner: &Account) -> Permit {
        let same = self.who().is_some_and(|now| owner.is(&now));
        let auth = self.0.try_state::<crate::auth::AuthState>();
        let usable = auth.is_some_and(|auth| auth.task_session_epoch().is_some());
        let open = same && work_scope(&self.0).is_some();
        let refusal = crate::auth::pro_refusal(&self.0, NEED_PRO);
        permit_for(open, same, usable, refusal, NEED_PRO)
    }

    fn db(&self) -> Option<Arc<Db>> {
        self.0
            .try_state::<crate::app_state::AppState>()?
            .history_db()
    }

    fn unkept(&self) -> Option<String> {
        self.0
            .try_state::<crate::app_state::AppState>()?
            .history_problem()
    }

    fn program(&self, works: Works) -> Option<Program> {
        local_agents::program(tool(works))
    }

    fn folder(&self, path: &str) -> Result<Place, String> {
        let folder = picker::reopen_in_chat(Path::new(path))?;
        Ok(Place {
            dir: folder.dir().to_owned(),
            git: folder.git(),
        })
    }

    fn own_folder(&self) -> Result<PathBuf, String> {
        own_folder()
    }

    fn now(&self) -> Moment {
        let unix = local_agents::unix_now();
        Moment {
            unix,
            utc_offset: crate::insights::utc_offset(unix),
            iso: iso(unix),
        }
    }

    fn tell(&self, told: Told) {
        for window in WINDOWS {
            let _ = match &told {
                Told::Chat(row, items, _) => self.0.emit_to(window, CHAT, News { row, items }),
                Told::Chats(_) => self.0.emit_to(window, CHATS, ()),
            };
        }
        match told {
            Told::Chat(_, _, report) => crate::notices::report(&self.0, report),
            Told::Chats(reports) => crate::notices::chats(&self.0, reports),
        }
    }

    fn in_front(&self, id: &str) -> bool {
        crate::factory_terminals::focused_id(&self.0).as_deref() == Some(id)
    }

    fn pause(&self, time: Duration) {
        std::thread::park_timeout(time);
    }

    fn stay_awake(&self) -> Option<crate::keep_awake::Guard> {
        Some(crate::keep_awake::hold())
    }
}

static DESK: OnceLock<Arc<Desk>> = OnceLock::new();

fn desk(app: &AppHandle) -> Arc<Desk> {
    DESK.get_or_init(|| Desk::new(App(app.clone()))).clone()
}

/// Where the chats of the person work, for a terminal beside them.
pub(crate) fn folders(app: &AppHandle) -> Vec<String> {
    desk(app).folders().unwrap_or_default()
}

/// Called on sign-out and whenever the session is another one. The chats stay in
/// the database for the next time.
pub(crate) fn leave() {
    end(Cut::SignedOut);
}

/// Keebye closes. A chat that worked says so the next time.
pub(crate) fn close() {
    end(Cut::Closed);
}

fn end(cut: Cut) {
    if let Some(desk) = DESK.get() {
        desk.leave(cut);
        desk.tell_all();
    }
}

/// Makes sure that the chats belong to who is signed in now, also when no page
/// has asked for them yet.
pub(crate) fn follow(app: &AppHandle) {
    let desk = desk(app);
    desk.follow(desk.around.who().as_ref());
}

/// Whoever keeps how the chats stand has forgotten it.
pub(crate) fn tell_again() {
    if let Some(desk) = DESK.get() {
        desk.tell_again();
    }
}

/// How many chats closing Keebye would cut off.
pub(crate) fn at_work() -> usize {
    DESK.get().map_or(0, |desk| desk.at_work())
}

/// For everything that is there without Pro too: a person can always read,
/// stop and delete what is theirs.
fn admit(webview: &tauri::Webview) -> Result<(), String> {
    let known = WINDOWS.contains(&webview.label());
    known.then_some(()).ok_or_else(|| WRONG_WINDOW.into())
}

fn blocked(app: &AppHandle) -> Option<Blocked> {
    let auth = app.try_state::<crate::auth::AuthState>();
    blocked_by(
        signed_in(app).is_some(),
        work_scope(app).is_some(),
        auth.is_some_and(|auth| auth.capabilities().ai_factory),
        crate::auth::pro_refusal(app, NEED_PRO),
    )
}

/// `open`: work may start. `refusal` is what [`crate::auth::pro_refusal`] says.
fn blocked_by(
    signed_in: bool,
    open: bool,
    has_pro: bool,
    refusal: &'static str,
) -> Option<Blocked> {
    let (why, text) = match () {
        () if !signed_in => (Why::SignedOut, SIGNED_OUT),
        () if open => return None,
        () if refusal != NEED_PRO => (Why::Paused, refusal),
        () if has_pro => (Why::Other, NOT_CHECKED),
        () => (Why::Pro, NEED_PRO),
    };
    Some(Blocked { why, text })
}

/// For whatever lets Kee work.
fn admit_work(app: &AppHandle, webview: &tauri::Webview) -> Result<local_agents::Scope, String> {
    admit(webview)?;
    work_scope(app).ok_or_else(|| blocked(app).map_or(FAILED, |blocked| blocked.text).into())
}

/// Runs something that waits for the disk or a program, away from the window.
async fn away<T: Send + 'static>(
    app: AppHandle,
    work: impl FnOnce(Arc<Desk>) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(move || work(desk(&app)))
        .await
        .map_err(|_| FAILED.to_string())?
}

fn setup(app: &AppHandle, desk: &Desk, own: OwnAgent) -> AgentSetup {
    setup_of(own, found(), blocked(app), desk.around.unkept())
}

fn setup_of(
    own: OwnAgent,
    found: Vec<Works>,
    blocked: Option<Blocked>,
    unkept: Option<String>,
) -> AgentSetup {
    AgentSetup {
        name: match own.name.as_str() {
            "" => NAME.into(),
            name => name.into(),
        },
        note: own.note,
        works: works(own.works, &found),
        found,
        blocked,
        unkept,
    }
}

#[tauri::command]
pub async fn agent_setup(app: AppHandle, webview: tauri::Webview) -> Result<AgentSetup, String> {
    admit(&webview)?;
    let handle = app.clone();
    // Signed out, it says so in `blocked`.
    away(app, move |desk| {
        let own = desk.own().unwrap_or_default();
        Ok(setup(&handle, &desk, own))
    })
    .await
}

#[tauri::command]
pub async fn agent_save(
    app: AppHandle,
    webview: tauri::Webview,
    name: String,
    note: String,
) -> Result<AgentSetup, String> {
    admit(&webview)?;
    let words = own_words(&name, &note)?;
    let handle = app.clone();
    away(app, move |desk| {
        let own = desk.set_own(|own| (own.name, own.note) = words)?;
        Ok(setup(&handle, &desk, own))
    })
    .await
}

#[tauri::command]
pub async fn agent_choose(
    app: AppHandle,
    webview: tauri::Webview,
    works: Works,
) -> Result<AgentSetup, String> {
    admit(&webview)?;
    let handle = app.clone();
    away(app, move |desk| {
        let own = desk.set_own(|own| own.works = Some(works))?;
        Ok(setup(&handle, &desk, own))
    })
    .await
}

/// The folders that a new chat can work in: the projects on this computer, what
/// the person chose since they signed in, and where their chats work.
#[tauri::command]
pub async fn agent_folders(
    app: AppHandle,
    webview: tauri::Webview,
) -> Result<Vec<ProjectOption>, String> {
    admit(&webview)?;
    let scope = work_scope(&app);
    away(app, move |desk| {
        // Signed out there are none.
        let earlier = desk.folders().unwrap_or_default();
        let projects = local_agents::projects();
        Ok(picker::for_chats(scope, projects, &earlier))
    })
    .await
}

/// The system's dialog. It is the only way to a folder that is not listed.
#[tauri::command]
pub async fn agent_choose_folder(
    app: AppHandle,
    webview: tauri::Webview,
) -> Result<Option<ProjectOption>, String> {
    crate::factory_tasks::choose_folder(app, webview, None, Kind::Any, admit_work).await
}

#[tauri::command]
pub async fn agent_chats(app: AppHandle, webview: tauri::Webview) -> Result<Vec<Row>, String> {
    admit(&webview)?;
    away(app, |desk| desk.rows()).await
}

/// A chat to read. Only the page knows whether the person has it in front of
/// them and so has `seen` it.
#[tauri::command]
pub async fn agent_chat(
    app: AppHandle,
    webview: tauri::Webview,
    id: String,
    seen: bool,
) -> Result<Chat, String> {
    admit(&webview)?;
    away(app, move |desk| {
        let (row, items) = desk.chat(&id, seen)?;
        Ok(Chat { row, items })
    })
    .await
}

#[tauri::command]
pub async fn agent_send(
    app: AppHandle,
    webview: tauri::Webview,
    id: Option<String>,
    text: String,
    project: Option<String>,
    access: Access,
    keep_going: bool,
) -> Result<Chat, String> {
    let scope = admit_work(&app, &webview)?;
    away(app, move |desk| {
        let mut message = Message {
            id,
            text,
            project: None,
            access,
            keep_going,
            works: Works::Claude,
        };
        if message.id.is_none() {
            let found = found();
            let first = *found.first().ok_or(NO_AGENT)?;
            message.works = works(desk.own()?.works, &found).unwrap_or(first);
            let project = project.filter(|project| !project.is_empty());
            let earlier = desk.folders()?;
            let folder =
                project.map(|project| picker::folder(Kind::Any, scope, &project, &earlier));
            message.project = folder.transpose()?.map(|folder| {
                let path = folder.dir().to_string_lossy().into_owned();
                Folder {
                    id: path.clone(),
                    name: folder.name(),
                    path,
                    git: folder.git(),
                }
            });
        }
        let (row, items) = desk.send(message)?;
        Ok(Chat { row, items })
    })
    .await
}

#[tauri::command]
pub async fn agent_stop(
    app: AppHandle,
    webview: tauri::Webview,
    id: String,
) -> Result<Row, String> {
    admit(&webview)?;
    away(app, move |desk| desk.stop(&id)).await
}

/// The last message again. `works` names the other program to go on with it.
#[tauri::command]
pub async fn agent_retry(
    app: AppHandle,
    webview: tauri::Webview,
    id: String,
    works: Option<Works>,
) -> Result<Row, String> {
    admit_work(&app, &webview)?;
    away(app, move |desk| desk.retry(&id, works)).await
}

#[tauri::command]
pub async fn agent_options(
    app: AppHandle,
    webview: tauri::Webview,
    id: String,
    access: Access,
    keep_going: bool,
) -> Result<Row, String> {
    admit(&webview)?;
    let more = admit_work(&app, &webview).map(|_| ());
    away(app, move |desk| desk.options(&id, access, keep_going, more)).await
}

#[tauri::command]
pub async fn agent_rename(
    app: AppHandle,
    webview: tauri::Webview,
    id: String,
    title: String,
) -> Result<Row, String> {
    admit(&webview)?;
    away(app, move |desk| desk.rename(&id, &title)).await
}

#[tauri::command]
pub async fn agent_delete(
    app: AppHandle,
    webview: tauri::Webview,
    id: String,
) -> Result<(), String> {
    admit(&webview)?;
    away(app, move |desk| desk.delete(&id)).await
}
