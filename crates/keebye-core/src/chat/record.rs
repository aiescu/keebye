//! One chat as the page and the database get it.

use serde::{Deserialize, Serialize};

use super::standing::{interrupted, Cut, Standing, State};
use super::{Item, Log, Works};
use crate::agent::Access;

/// The folder that a chat works in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Folder {
    pub id: String,
    pub name: String,
    pub path: String,
    /// Changes in it can be taken back with Git.
    #[serde(default = "yes")]
    pub git: bool,
}

/// A chat without its items, as a list shows it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    pub id: String,
    pub title: String,
    /// `None`: it answers in the chat and has no files to work with.
    pub project: Option<Folder>,
    pub works: Works,
    pub access: Access,
    pub state: State,
    pub line: String,
    /// ISO 8601, UTC, like all times here.
    pub updated_at: String,
    /// At a usage limit it waits for the reset.
    pub keep_going: bool,
    /// When it goes on by itself.
    pub retry_at: Option<String>,
    /// The person has had it in front of them since its last turn ended. Until
    /// then a chat that needs them says so.
    #[serde(default = "yes")]
    pub seen: bool,
    /// Grows with every change while Keebye runs. An answer to the page and an
    /// event can overtake each other, and the row with the larger number is the
    /// later one.
    #[serde(default)]
    pub change: u64,
}

fn yes() -> bool {
    true
}

/// Every ID of a chat begins with this, so that a notice can tell it from a
/// terminal and a task.
pub const PREFIX: &str = "c-";

pub fn is_id(id: &str) -> bool {
    id.strip_prefix(PREFIX).is_some_and(|rest| {
        (8..=64).contains(&rest.len())
            && rest.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    })
}

impl Row {
    pub fn stands(&mut self, standing: Standing) {
        self.state = standing.state;
        self.line = standing.line;
        self.retry_at = None;
    }
}

/// What the database keeps next to the items.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Head {
    #[serde(flatten)]
    pub row: Row,
    /// The conversation of the program that works in this chat.
    #[serde(default)]
    pub session: Option<String>,
    /// A mark of what the agent was told last in it.
    #[serde(default)]
    pub told: Option<String>,
}

impl Head {
    /// Work was under way when it was written down.
    pub fn was_cut_off(&self) -> bool {
        self.row.state == State::Working || self.row.retry_at.is_some()
    }
}

/// A chat from an earlier start of Keebye. What was under way then has ended,
/// and nothing begins again by itself.
pub fn reopen(head: &mut Head, items: Vec<Item>, name: &str) -> Log {
    let mut log = Log::load(items);
    let cut = match head.row.state {
        State::Working => Cut::Closed,
        _ if head.row.retry_at.is_some() => Cut::ClosedWaiting,
        _ => return log,
    };
    let standing = interrupted(&mut log, name, cut);
    head.row.stands(standing);
    log
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::{Action, Tone};
    use serde_json::json;

    fn head() -> Head {
        Head {
            row: Row {
                id: "c-0f7c2f5e".into(),
                title: "Make the pill calmer".into(),
                project: Some(Folder {
                    id: "/code/site".into(),
                    name: "site".into(),
                    path: "~/code/site".into(),
                    git: false,
                }),
                works: Works::Claude,
                access: Access::Read,
                state: State::Working,
                line: "Reading a.css".into(),
                updated_at: "2026-12-24T09:00:00Z".into(),
                keep_going: true,
                retry_at: None,
                seen: false,
                change: 7,
            },
            session: Some("0f7c2f5e-6a3b-4c1d-9e8f-1a2b3c4d5e6f".into()),
            told: None,
        }
    }

    #[test]
    fn the_page_gets_the_row_as_agreed() {
        let sent = json!({
            "id": "c-0f7c2f5e", "title": "Make the pill calmer",
            "project": {"id": "/code/site", "name": "site", "path": "~/code/site", "git": false},
            "works": "claude", "access": "read", "state": "working", "line": "Reading a.css",
            "updatedAt": "2026-12-24T09:00:00Z", "keepGoing": true, "retryAt": null,
            "seen": false, "change": 7,
        });
        assert_eq!(serde_json::to_value(head().row).unwrap(), sent);
        let kept = serde_json::to_string(&head()).unwrap();
        assert_eq!(serde_json::from_str::<Head>(&kept).unwrap(), head());
        // One that was kept without it asks for nobody.
        let old = kept.replace(r#","seen":false"#, "");
        assert!(serde_json::from_str::<Head>(&old).unwrap().row.seen);
        // At first every folder had to have Git.
        let old = kept.replace(r#","git":false"#, "");
        let old = serde_json::from_str::<Head>(&old).unwrap();
        assert!(old.row.project.unwrap().git);
    }

    #[test]
    fn work_that_was_under_way_has_ended_with_keebye() {
        let mut log = Log::default();
        log.you("Please", "2026-12-24T09:00:00Z");
        log.think();
        let mut kept = head();
        let log = reopen(&mut kept, log.items().to_vec(), "Kee");
        assert_eq!(kept.row.state, State::Resting);
        assert!(kept.session.is_some() && kept.row.keep_going);
        assert!(matches!(
            log.items(),
            [
                Item::You { .. },
                Item::Note {
                    tone: Tone::Info,
                    action: Some(Action::Retry),
                    ..
                }
            ]
        ));

        // A chat that waited for a limit does not go on alone either.
        let mut kept = head();
        kept.row.state = State::Limit;
        kept.row.retry_at = Some("2026-12-24T12:00:00Z".into());
        let log = reopen(&mut kept, vec![], "Kee");
        assert_eq!((kept.row.state, kept.row.retry_at), (State::Resting, None));
        assert!(matches!(&log.items()[0], Item::Note { text, .. }
            if text == "Keebye closed while Kee was waiting for the limit to reset."));

        for state in [State::Resting, State::Ready, State::Needs, State::Limit] {
            let mut kept = head();
            kept.row.state = state;
            assert!(!kept.was_cut_off() && head().was_cut_off());
            assert!(reopen(&mut kept, vec![], "Kee").items().is_empty());
            assert_eq!(kept.row.state, state);
        }
    }

    #[test]
    fn an_id_is_plain_and_says_that_it_is_a_chat() {
        assert!(is_id("c-0f7c2f5e-6a3b-4c1d-9e8f-1a2b3c4d5e6f"));
        for bad in ["", "c-", "c-1", "t-0f7c2f5e", "c-../../etc", "c-0f7c2f5e\n"] {
            assert!(!is_id(bad), "{bad}");
        }
        assert!(!is_id(&format!("c-{}", "a".repeat(65))));
    }
}
