//! A chat with the agent of Keebye: what stands in it, and how it grows.
//!
//! The page gets every item by its number, and the same number again when the
//! item has changed. Nothing here starts a program or has a clock.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

/// The program on this computer that does the work.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Works {
    Claude,
    Codex,
}

impl Works {
    pub fn label(self) -> &'static str {
        match self {
            Works::Claude => "Claude Code",
            Works::Codex => "Codex",
        }
    }

    pub fn other(self) -> Self {
        match self {
            Works::Claude => Works::Codex,
            Works::Codex => Works::Claude,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Icon {
    Read,
    Edit,
    Search,
    Run,
    Web,
    Think,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Progress {
    Running,
    Done,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tone {
    Info,
    Problem,
}

/// What the button of a note does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Action {
    SignIn,
    Retry,
    KeepGoing,
    OtherAgent,
    Pro,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Item {
    /// What the person wrote.
    You { seq: u32, text: String, at: String },
    /// What the agent answered, in Markdown.
    Agent {
        seq: u32,
        text: String,
        at: String,
        done: bool,
    },
    /// What it did, one line for steps of the same kind.
    Step {
        seq: u32,
        icon: Icon,
        text: String,
        detail: Option<String>,
        state: Progress,
    },
    /// What Keebye has to say.
    Note {
        seq: u32,
        tone: Tone,
        text: String,
        action: Option<Action>,
    },
}

impl Item {
    pub fn seq(&self) -> u32 {
        match self {
            Item::You { seq, .. }
            | Item::Agent { seq, .. }
            | Item::Step { seq, .. }
            | Item::Note { seq, .. } => *seq,
        }
    }

    /// Still being written or done.
    fn open(&self) -> bool {
        matches!(
            self,
            Item::Agent { done: false, .. }
                | Item::Step {
                    state: Progress::Running,
                    ..
                }
        )
    }

    /// The step that only says that nothing else is to be seen yet.
    fn is_thinking(&self) -> bool {
        matches!(
            self,
            Item::Step {
                icon: Icon::Think,
                state: Progress::Running,
                ..
            }
        )
    }
}

/// The items of one chat, oldest first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Log {
    items: Vec<Item>,
    /// The numbers of what is new or has changed since it was last taken.
    changed: BTreeSet<u32>,
}

impl Log {
    /// A chat as it was kept.
    pub fn load(items: Vec<Item>) -> Self {
        Self {
            items,
            changed: BTreeSet::new(),
        }
    }

    pub fn items(&self) -> &[Item] {
        &self.items
    }

    /// What is new or has grown since the last time.
    pub fn take_changed(&mut self) -> Vec<Item> {
        let changed = std::mem::take(&mut self.changed);
        self.items
            .iter()
            .filter(|item| changed.contains(&item.seq()))
            .cloned()
            .collect()
    }

    pub fn has_changed(&self) -> bool {
        !self.changed.is_empty()
    }

    /// The person writes. The buttons above it have had their time.
    pub fn you(&mut self, text: &str, at: &str) {
        self.retire_actions();
        self.add(|seq| Item::You {
            seq,
            text: text.to_owned(),
            at: at.to_owned(),
        });
    }

    /// Nothing is to be seen yet. What comes next takes this place.
    pub fn think(&mut self) {
        if self.items.last().is_some_and(Item::open) {
            return;
        }
        self.add(|seq| Item::Step {
            seq,
            icon: Icon::Think,
            text: "Thinking".into(),
            detail: None,
            state: Progress::Running,
        });
    }

    pub fn note(&mut self, tone: Tone, text: &str, action: Option<Action>) {
        self.add(|seq| Item::Note {
            seq,
            tone,
            text: text.to_owned(),
            action,
        });
    }

    /// The buttons of earlier notes go away, their words stay.
    pub fn retire_actions(&mut self) {
        for item in &mut self.items {
            if let Item::Note { seq, action, .. } = item {
                if action.take().is_some() {
                    self.changed.insert(*seq);
                }
            }
        }
    }

    /// Adds what `item` makes of its number, which it returns.
    fn add(&mut self, item: impl FnOnce(u32) -> Item) -> u32 {
        let seq = match self.items.last() {
            Some(last) if last.is_thinking() => {
                let seq = last.seq();
                self.items.pop();
                seq
            }
            Some(last) => last.seq().saturating_add(1),
            None => 1,
        };
        self.items.push(item(seq));
        self.changed.insert(seq);
        seq
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const AT: &str = "2026-12-24T09:00:00Z";

    #[test]
    fn the_page_gets_the_items_as_agreed() {
        let items = [
            Item::You {
                seq: 1,
                text: "Hello".into(),
                at: AT.into(),
            },
            Item::Agent {
                seq: 2,
                text: "Hi".into(),
                at: AT.into(),
                done: false,
            },
            Item::Step {
                seq: 3,
                icon: Icon::Web,
                text: "Searched the web".into(),
                detail: None,
                state: Progress::Done,
            },
            Item::Note {
                seq: 4,
                tone: Tone::Problem,
                text: "Signed out.".into(),
                action: Some(Action::SignIn),
            },
        ];
        let sent = json!([
            {"kind": "you", "seq": 1, "text": "Hello", "at": AT},
            {"kind": "agent", "seq": 2, "text": "Hi", "at": AT, "done": false},
            {"kind": "step", "seq": 3, "icon": "web", "text": "Searched the web",
             "detail": null, "state": "done"},
            {"kind": "note", "seq": 4, "tone": "problem", "text": "Signed out.",
             "action": "signIn"},
        ]);
        assert_eq!(serde_json::to_value(&items).unwrap(), sent);
        let read: Vec<Item> = serde_json::from_value(sent).unwrap();
        assert_eq!(read, items);
    }

    #[test]
    fn only_what_is_new_goes_to_the_page() {
        let mut log = Log::default();
        log.you("Hello", AT);
        log.note(Tone::Info, "One", None);
        let seqs = |items: Vec<Item>| items.iter().map(Item::seq).collect::<Vec<_>>();
        assert_eq!(seqs(log.take_changed()), [1, 2]);
        assert!(!log.has_changed());
        log.note(Tone::Info, "Two", None);
        assert_eq!(seqs(log.take_changed()), [3]);
        assert_eq!(log.items().len(), 3);

        // A chat that was kept goes on with its numbers.
        let mut again = Log::load(log.items().to_vec());
        assert!(!again.has_changed());
        again.you("More", AT);
        assert_eq!(seqs(again.take_changed()), [4]);
    }

    #[test]
    fn what_comes_next_takes_the_place_of_thinking() {
        let mut log = Log::default();
        log.you("Hello", AT);
        log.think();
        log.think();
        assert_eq!(log.items().len(), 2);
        log.take_changed();
        log.note(Tone::Info, "Stopped.", None);
        assert_eq!(log.items().len(), 2);
        assert!(matches!(
            &log.take_changed()[..],
            [Item::Note { seq: 2, .. }]
        ));
    }

    #[test]
    fn an_old_button_goes_away_when_the_person_writes_again() {
        let mut log = Log::default();
        log.note(Tone::Problem, "That did not work.", Some(Action::Retry));
        log.take_changed();
        log.you("Again", AT);
        let changed = log.take_changed();
        assert!(matches!(
            &changed[..],
            [
                Item::Note {
                    seq: 1,
                    action: None,
                    ..
                },
                Item::You { seq: 2, .. }
            ]
        ));
    }
}
