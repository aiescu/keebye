//! The crew of the Factory: who can be started, and what the person has changed
//! about them.

use std::sync::Arc;

use keebye_core::autonomy::Agent;
use keebye_core::crew::{self, CrewId, Member, CREW};
use serde::Serialize;
use tauri::{AppHandle, Manager};

use crate::db::{Db, OwnCrew};

const NEED_ACCOUNT: &str = "Sign in to change your crew.";
const NO_STORE: &str = "Keebye cannot open its saved data right now. Try again in a moment.";
const LONG_NAME: &str = "This name is too long. Use up to 40 characters.";
const LONG_NOTE: &str = "These notes are too long. Use up to 2,000 characters.";

/// A crew member as the page shows it.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CrewMember {
    pub id: CrewId,
    pub name: &'static str,
    /// The person's own name for it.
    pub own_name: Option<String>,
    pub line: &'static str,
    /// Without any, Keebye does its work itself.
    pub agents: &'static [Agent],
    pub only_reads: bool,
    pub checked: &'static str,
    /// The very text that its agent gets, in Markdown.
    pub instructions: &'static str,
    /// The person's own notes, which its agent gets as well.
    pub note: String,
}

impl CrewMember {
    fn new(member: &Member, own: OwnCrew) -> Self {
        Self {
            id: member.id,
            name: member.name,
            own_name: Some(own.name).filter(|name| !name.is_empty()),
            line: member.line,
            agents: member.agents,
            only_reads: member.only_reads,
            checked: member.checked,
            instructions: member.instructions,
            note: own.note,
        }
    }
}

/// The account that is signed in.
pub(crate) fn account(app: &AppHandle) -> Option<String> {
    app.try_state::<crate::auth::AuthState>()?.account_key()
}

fn db(app: &AppHandle) -> Option<Arc<Db>> {
    app.try_state::<crate::app_state::AppState>()?.history_db()
}

/// The person's own words for a crew member. Without an account or a database
/// it has its own name and nothing else.
fn own(app: &AppHandle, id: CrewId) -> OwnCrew {
    let found = account(app).zip(db(app));
    let own = found.and_then(|(account, db)| db.own_crew(&account, id).ok());
    own.unwrap_or_default()
}

/// The person's words as they are kept, or what is wrong with them.
fn own_words(name: &str, note: &str, original: &str) -> Result<OwnCrew, String> {
    let line = |c: char| if c.is_control() { ' ' } else { c };
    let name = name.chars().map(line).collect::<String>();
    let name = name.trim();
    if name.chars().count() > crew::MOST_NAME_CHARS {
        return Err(LONG_NAME.into());
    }
    let note = note.replace("\r\n", "\n");
    let shown = |c: &char| !c.is_control() || matches!(c, '\n' | '\t');
    let note = note.chars().filter(shown).collect::<String>();
    let note = note.trim();
    if note.chars().count() > crew::MOST_NOTE_CHARS {
        return Err(LONG_NOTE.into());
    }
    Ok(OwnCrew {
        name: if name == original { "" } else { name }.into(),
        note: note.into(),
    })
}

#[tauri::command]
pub async fn crew_list(app: AppHandle, webview: tauri::Webview) -> Result<Vec<CrewMember>, String> {
    crate::factory_terminals::admit(&webview)?;
    let member = |member| CrewMember::new(member, own(&app, member.id));
    Ok(CREW.iter().map(member).collect())
}

#[tauri::command]
pub async fn crew_save(
    app: AppHandle,
    webview: tauri::Webview,
    id: CrewId,
    name: String,
    note: String,
) -> Result<CrewMember, String> {
    crate::factory_terminals::admit(&webview)?;
    let member = crew::member(id);
    let own = own_words(&name, &note, member.name)?;
    let account = account(&app).ok_or(NEED_ACCOUNT)?;
    let db = db(&app).ok_or(NO_STORE)?;
    db.save_own_crew(&account, id, &own).map_err(|_| NO_STORE)?;
    Ok(CrewMember::new(member, own))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_sees_a_member_with_the_persons_words() {
        let reader = crew::member(CrewId::Reader);
        let plain = CrewMember::new(reader, OwnCrew::default());
        assert_eq!((plain.own_name, plain.note.as_str()), (None, ""));
        let own = own_words(" Owl\n", " Look twice.\r\nThen again.\x07 ", reader.name).unwrap();
        let member = CrewMember::new(reader, own);
        assert_eq!(member.own_name.as_deref(), Some("Owl"));
        assert_eq!(member.note, "Look twice.\nThen again.");
        let json = serde_json::to_value(&member).unwrap();
        assert_eq!(json["id"], "reader");
        assert_eq!(json["ownName"], "Owl");
        assert_eq!(json["agents"], serde_json::json!(["claude", "codex"]));
        assert_eq!(json["onlyReads"], true);
    }

    #[test]
    fn own_words_have_a_size_and_an_empty_name_is_the_original() {
        assert_eq!(own_words("Reader", "", "Reader").unwrap().name, "");
        assert_eq!(
            own_words("  ", " \n", "Reader").unwrap(),
            OwnCrew::default()
        );
        let long = |count: usize| "ă".repeat(count);
        assert!(own_words(&long(40), &long(2000), "Reader").is_ok());
        assert_eq!(own_words(&long(41), "", "Reader"), Err(LONG_NAME.into()));
        assert_eq!(own_words("", &long(2001), "Reader"), Err(LONG_NOTE.into()));
    }
}
