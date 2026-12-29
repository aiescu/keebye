//! A chat with the agent of Keebye: what stands in it, and how it grows.
//!
//! The page gets every item by its number, and the same number again when the
//! item has changed. Nothing here starts a program or has a clock.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::excerpt::{clip, first_line, shorten};

pub mod record;
pub mod standing;
pub mod steps;
pub mod turn;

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
    /// The page of the program's maker about updating it.
    Update,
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

    fn bytes(&self) -> usize {
        match self {
            Item::You { text, .. } | Item::Agent { text, .. } | Item::Note { text, .. } => {
                text.len()
            }
            Item::Step { text, detail, .. } => text.len() + detail.as_ref().map_or(0, String::len),
        }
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
    /// The open answer broke off, so the next piece begins it again.
    broken: bool,
    /// An answer has lost its end since the work began.
    cut: bool,
}

/// Most bytes of one answer that are kept.
const MOST_ANSWER: usize = 64 * 1024;
/// Below an answer that was longer.
const CUT: &str = "This answer is too long to keep whole, so its end is missing. Ask for the rest in your next message.";
/// Most items of one chat, and most bytes of words in them. The oldest go, but
/// never the last message of the person.
pub const MOST_ITEMS: usize = 400;
pub const MOST_BYTES: usize = 1024 * 1024;

impl Log {
    /// A chat as it was kept.
    pub fn load(items: Vec<Item>) -> Self {
        Self {
            items,
            ..Self::default()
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

    /// Nothing is to be seen yet. What comes next takes this place. Below a
    /// step nothing has to be said.
    pub fn think(&mut self) {
        match self.items.last() {
            Some(Item::Step { .. } | Item::Agent { done: false, .. }) => {}
            _ => {
                let state = Progress::Running;
                self.step(None, Icon::Think, "Thinking".into(), None, state);
            }
        }
    }

    /// The program has lost the conversation and gets it from this chat. The
    /// work goes on meanwhile, so this is a step of it. A note would say that
    /// it had stopped.
    pub fn begins_anew(&mut self, agent: &str) {
        let why = format!("{agent} no longer has the earlier part");
        let read = "Read this chat again".into();
        self.step(None, Icon::Read, read, Some(why), Progress::Done);
        let state = Progress::Running;
        self.step(None, Icon::Think, "Thinking".into(), None, state);
    }

    /// A step under the number it has, or as a new one. Returns its number.
    fn step(
        &mut self,
        known: Option<u32>,
        icon: Icon,
        text: String,
        detail: Option<String>,
        state: Progress,
    ) -> u32 {
        let step = |seq| Item::Step {
            seq,
            icon,
            text,
            detail,
            state,
        };
        let Some(seq) = known else {
            return self.add(step);
        };
        // It may be so long ago that it was dropped.
        if let Some(item) = self.items.iter_mut().rfind(|item| item.seq() == seq) {
            let step = step(seq);
            if *item != step {
                *item = step;
                self.changed.insert(seq);
            }
        }
        seq
    }

    /// Whether the agent has said nothing since this step.
    fn is_among_last_steps(&self, seq: u32) -> bool {
        self.items
            .iter()
            .rev()
            .take_while(|item| matches!(item, Item::Step { .. }))
            .any(|item| item.seq() == seq)
    }

    /// Nothing works or waits in this chat any more. A step that never
    /// reported its end did not get there.
    pub fn stops(&mut self) {
        self.answer_ends();
        self.retire_actions();
        for item in &mut self.items {
            if item.is_thinking() {
                continue;
            }
            if let Item::Step { seq, state, .. } = item {
                if *state == Progress::Running {
                    *state = Progress::Failed;
                    self.changed.insert(*seq);
                }
            }
        }
        // Not sooner: the agent can say the same answer twice.
        if std::mem::take(&mut self.cut) {
            self.note(Tone::Info, CUT, None);
        }
    }

    pub fn note(&mut self, tone: Tone, text: &str, action: Option<Action>) {
        self.add(|seq| Item::Note {
            seq,
            tone,
            text: text.to_owned(),
            action,
        });
    }

    /// The agent begins to write. An answer that is still open then has broken
    /// off, and its program asks for the whole of it again.
    pub fn answer_begins(&mut self) {
        self.broken = matches!(self.items.last(), Some(Item::Agent { done: false, .. }));
    }

    /// The next piece of the open answer.
    pub fn answer_grows(&mut self, piece: &str, at: &str) {
        let broken = std::mem::take(&mut self.broken);
        if let Some(Item::Agent {
            seq,
            text,
            done: false,
            ..
        }) = self.items.last_mut()
        {
            if broken {
                text.clear();
            }
            if text.len() <= MOST_ANSWER {
                text.push_str(piece);
                self.changed.insert(*seq);
            }
        } else if !piece.trim().is_empty() {
            self.add(|seq| Item::Agent {
                seq,
                text: piece.trim_start().to_owned(),
                at: at.to_owned(),
                done: false,
            });
        }
    }

    /// A whole answer, in place of the pieces that came before it.
    pub fn answer(&mut self, whole: &str, at: &str) {
        self.broken = false;
        let whole = whole.trim();
        if whole.is_empty() {
            return self.answer_ends();
        }
        self.cut |= whole.len() > MOST_ANSWER;
        let whole = clip(whole, MOST_ANSWER);
        match self.items.last_mut() {
            Some(Item::Agent { text, done, .. }) if *done && text.trim() == whole => {}
            Some(Item::Agent {
                seq, text, done, ..
            }) if !*done => {
                *text = whole;
                *done = true;
                self.changed.insert(*seq);
            }
            _ => {
                self.add(|seq| Item::Agent {
                    seq,
                    text: whole,
                    at: at.to_owned(),
                    done: true,
                });
            }
        }
    }

    /// What looked like an answer was an error of the program. A note about it
    /// takes its place.
    fn unsay(&mut self, text: &str) {
        let said = |item: &Item| matches!(item, Item::Agent { text: said, .. } if said.trim() == text.trim());
        if self.items.last().is_some_and(said) {
            let seq = self.items.last().map(Item::seq);
            let state = Progress::Running;
            self.step(seq, Icon::Think, "Thinking".into(), None, state);
        }
    }

    /// No more pieces come for the open answer.
    pub fn answer_ends(&mut self) {
        self.broken = false;
        if let Some(Item::Agent {
            seq, text, done, ..
        }) = self.items.last_mut()
        {
            if !*done {
                self.cut |= text.trim_end().len() > MOST_ANSWER;
                *text = clip(text.trim_end(), MOST_ANSWER);
                *done = true;
                self.changed.insert(*seq);
            }
        }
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

    /// Makes room at the end for what is to be said of a usage limit now. It
    /// gets the numbers of what was said before, so the page replaces that.
    pub fn take_back_limit(&mut self) {
        let of_limit = |item: &Item| {
            matches!(
                item,
                Item::Note {
                    action: Some(Action::KeepGoing | Action::OtherAgent),
                    ..
                }
            )
        };
        while self.items.last().is_some_and(of_limit) {
            self.items.pop();
        }
    }

    /// Adds what `item` makes of its number, which it returns.
    fn add(&mut self, item: impl FnOnce(u32) -> Item) -> u32 {
        self.answer_ends();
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
        self.drop_oldest();
        seq
    }

    fn drop_oldest(&mut self) {
        // The work after the last message of the person goes on from it, so it
        // stays however much came after it.
        let asked = |item: &Item| matches!(item, Item::You { .. });
        let asked = self.items.iter().rposition(asked);
        let mut bytes = asked.map_or(0, |at| self.items[at].bytes());
        let mut count = usize::from(asked.is_some());
        let kept = self
            .items
            .iter()
            .enumerate()
            .rev()
            .take_while(|(at, item)| {
                if asked != Some(*at) {
                    (bytes, count) = (bytes + item.bytes(), count + 1);
                }
                count <= MOST_ITEMS && bytes <= MOST_BYTES
            })
            .count();
        // What came last stays too, however long it is.
        let mut gone = self.items.len() - kept.max(1);
        if let Some(at) = asked.filter(|at| *at < gone) {
            gone -= 1;
            self.items.swap(at, gone);
        }
        self.items.drain(..gone);
    }
}

/// Most bytes of an earlier chat that a new conversation begins with. The
/// longest answer fits in twice, and it leaves an agent most of what it can
/// keep in mind.
const MOST_RECAP: usize = 2 * MOST_ANSWER;

/// The last message of the person for a program that knows nothing of the chat
/// so far. `None` without a message.
pub fn recap(items: &[Item]) -> Option<String> {
    let asked = |item: &Item| matches!(item, Item::You { .. });
    let at = items.iter().rposition(asked)?;
    let Item::You { text: message, .. } = &items[at] else {
        return None;
    };
    // The numbers begin at 1 and skip none, so a long chat has lost some.
    let mut all = items.last()?.seq() as usize == items.len();
    let mut room = MOST_RECAP;
    let mut said = Vec::new();
    for (n, item) in items.iter().enumerate().rev() {
        let (who, text) = match item {
            _ if n == at => continue,
            Item::You { text, .. } => ("The person wrote", text),
            Item::Agent { text, .. } => ("You answered", text),
            _ => continue,
        };
        // Half a text would pass for the whole of it, so it is left out.
        let Some(rest) = room.checked_sub(text.len()) else {
            all = false;
            break;
        };
        room = rest;
        said.push(format!("{who}:\n{text}"));
    }
    if said.is_empty() {
        return Some(message.clone());
    }
    said.reverse();
    let begins = if all {
        "What was said in it so far, oldest first:"
    } else {
        "It is too long to repeat here, so its older part is missing. If you need something from there, ask the person. The newest part of what was said, oldest first:"
    };
    Some(format!(
        "This chat goes on in a new conversation. {begins}\n\n{}\n\nWork on the last message may have begun already, so look first at what is there.\n\nThe last message of the person:\n\n{message}",
        said.join("\n\n")
    ))
}

/// Most characters of a title, also of one that the person writes.
pub const MOST_TITLE: usize = 60;

/// What a chat is called after its first message: the first words of it.
pub fn title(message: &str) -> String {
    let words = plain(first_line(message));
    let mut title = String::new();
    for word in words.split_whitespace() {
        if title.chars().count() + 1 + word.chars().count() > MOST_TITLE - 1 {
            if title.is_empty() {
                title = shorten(word, MOST_TITLE);
            } else {
                title.push('…');
            }
            break;
        }
        if !title.is_empty() {
            title.push(' ');
        }
        title.push_str(word);
    }
    let title = title.trim_end_matches(['.', ',', ':', ';']);
    let mut chars = title.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => "New chat".into(),
    }
}

/// One line without the marks of Markdown, for a place that shows plain text.
fn plain(line: &str) -> String {
    let line = line.trim_start_matches(['#', '>', '-', '*', ' ']);
    let words: String = line
        .chars()
        .filter(|c| !matches!(c, '*' | '`'))
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    words.split_whitespace().collect::<Vec<_>>().join(" ")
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
    fn a_lost_conversation_is_a_step_of_work_that_goes_on() {
        let mut log = Log::default();
        log.you("Hello", AT);
        log.think();
        log.begins_anew("Claude Code");
        let step = Item::Step {
            seq: 2,
            icon: Icon::Read,
            text: "Read this chat again".into(),
            detail: Some("Claude Code no longer has the earlier part".into()),
            state: Progress::Done,
        };
        assert_eq!(log.items()[1], step);
        // The page has something to count the time on.
        assert!(log.items()[2].is_thinking());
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

    fn answers(log: &Log) -> Vec<(u32, &str, bool)> {
        let answer = |item| match item {
            &Item::Agent {
                seq,
                ref text,
                done,
                ..
            } => Some((seq, text.as_str(), done)),
            _ => None,
        };
        log.items().iter().filter_map(answer).collect()
    }

    #[test]
    fn an_answer_grows_under_one_number_until_it_is_whole() {
        let mut log = Log::default();
        log.answer_begins();
        log.answer_grows("\n", AT);
        assert!(log.items().is_empty(), "nothing to show yet");
        log.answer_grows("Hel", AT);
        log.answer_grows("lo\n", AT);
        assert_eq!(answers(&log), [(1, "Hello\n", false)]);
        log.answer("Hello there", AT);
        assert_eq!(answers(&log), [(1, "Hello there", true)]);
        // The program says the end twice, in this order or the other.
        log.answer_ends();
        log.answer("Hello there\n", AT);
        assert_eq!(answers(&log), [(1, "Hello there", true)]);
        log.answer_grows("Next", AT);
        log.answer_ends();
        assert_eq!(answers(&log)[1], (2, "Next", true));
    }

    #[test]
    fn an_answer_that_broke_off_begins_again_in_its_place() {
        let mut log = Log::default();
        log.answer_grows("The first half of", AT);
        log.answer_begins();
        assert_eq!(answers(&log), [(1, "The first half of", false)]);
        log.answer_grows("The", AT);
        log.answer_grows(" whole", AT);
        assert_eq!(answers(&log), [(1, "The whole", false)]);
        // Without another try, what is there stays.
        log.answer_begins();
        log.note(Tone::Problem, "It stopped.", None);
        assert_eq!(answers(&log), [(1, "The whole", true)]);
    }

    #[test]
    fn a_very_long_answer_is_cut() {
        for piecewise in [true, false] {
            let mut log = Log::default();
            let text = "ă".repeat(MOST_ANSWER);
            if piecewise {
                for piece in text.as_bytes().chunks(1000) {
                    log.answer_grows(std::str::from_utf8(piece).unwrap(), AT);
                }
                log.answer_ends();
            } else {
                log.answer(&text, AT);
            }
            let (_, kept, done) = answers(&log)[0];
            assert!(done && kept.len() <= MOST_ANSWER && kept.ends_with("ă…"));
        }
    }

    #[test]
    fn nothing_runs_in_a_chat_that_has_stopped() {
        let mut log = Log::default();
        log.step(
            None,
            Icon::Run,
            "Running a test".into(),
            None,
            Progress::Running,
        );
        log.step(None, Icon::Read, "Read a.css".into(), None, Progress::Done);
        log.answer_grows("I was about to", AT);
        log.take_changed();
        log.stops();
        let changed = log.take_changed();
        assert!(matches!(
            &changed[..],
            [
                Item::Step {
                    seq: 1,
                    state: Progress::Failed,
                    ..
                },
                Item::Agent {
                    seq: 3,
                    done: true,
                    ..
                }
            ]
        ));
        // Its place is for the note that says why.
        log.think();
        log.stops();
        log.note(Tone::Info, "Stopped.", None);
        assert_eq!(log.items().len(), 4);
    }

    #[test]
    fn a_long_chat_loses_its_oldest_items() {
        let mut log = Log::default();
        for _ in 0..MOST_ITEMS + 5 {
            log.you("Next", AT);
        }
        assert_eq!(log.items().len(), MOST_ITEMS);
        assert_eq!(log.items()[0].seq(), 6);

        let mut log = Log::default();
        let long = "a".repeat(MOST_ANSWER);
        for _ in 0..20 {
            log.you("Next", AT);
            log.answer(&long, AT);
        }
        let bytes: usize = log.items().iter().map(Item::bytes).sum();
        assert!(bytes <= MOST_BYTES && bytes > MOST_BYTES - 2 * MOST_ANSWER);
        assert_eq!(log.items().last().unwrap().seq(), 40);
    }

    #[test]
    fn the_last_message_of_the_person_stays_however_much_comes_after_it() {
        let long = "a".repeat(MOST_ANSWER);
        for (answers, answer) in [(MOST_ITEMS + 5, "Fine."), (20, &long)] {
            let mut log = Log::default();
            log.you("Hello", AT);
            log.you("Look at every file", AT);
            for n in 0..answers {
                log.answer(&format!("{n} {answer}"), AT);
            }
            let seqs: Vec<_> = log.items().iter().map(Item::seq).collect();
            let last = answers as u32 + 2;
            assert_eq!((seqs[0], seqs[seqs.len() - 1]), (2, last));
            // Between the two only the oldest are gone.
            assert!(seqs[1] > 3 && seqs[1..].windows(2).all(|two| two[0] + 1 == two[1]));
            let bytes: usize = log.items().iter().map(Item::bytes).sum();
            assert!(seqs.len() <= MOST_ITEMS && bytes <= MOST_BYTES);
            assert!(recap(log.items()).unwrap().contains("Look at every file"));
        }
    }

    #[test]
    fn a_chat_is_called_after_its_first_words() {
        for (message, called) in [
            ("\n make the pill calmer.\nAnd more", "Make the pill calmer"),
            ("## **Plan** for `main.rs`:", "Plan for main.rs"),
            ("- ăsta e un plan", "Ăsta e un plan"),
            (" \n", "New chat"),
            ("What is this?", "What is this?"),
        ] {
            assert_eq!(title(message), called);
        }
        let long = title(&"word ".repeat(100));
        assert!(long.ends_with("word…") && long.chars().count() <= MOST_TITLE);
        let long = title(&format!("https://example.com/{}", "a".repeat(200)));
        assert!(long.ends_with('…') && long.chars().count() == MOST_TITLE);
    }

    #[test]
    fn a_new_conversation_begins_with_what_was_said() {
        let mut log = Log::default();
        assert_eq!(recap(log.items()), None);
        log.you("Make it calmer", AT);
        log.think();
        assert_eq!(recap(log.items()).as_deref(), Some("Make it calmer"));
        log.answer("I changed the blue.", AT);
        log.note(Tone::Problem, "At a limit.", None);
        log.you("And the red?", AT);
        log.answer("I began with", AT);
        let text = recap(log.items()).unwrap();
        let place = |part: &str| text.find(part).unwrap_or(usize::MAX);
        let order = [
            place("The person wrote:\nMake it calmer"),
            place("You answered:\nI changed the blue."),
            place("You answered:\nI began with"),
            place("The last message of the person:\n\nAnd the red?"),
        ];
        assert!(order.is_sorted() && order[3] < text.len(), "{text}");
        assert!(!text.contains("At a limit") && text.ends_with("And the red?"));
        assert!(!text.contains("is missing"));
    }

    #[test]
    fn an_answer_that_lost_its_end_says_so_once() {
        let long = "Отчёт. ".repeat(6_000);
        for whole in [true, false] {
            let mut log = Log::default();
            log.you("Translate the report", AT);
            log.answer_begins();
            for piece in long.split_inclusive(' ') {
                log.answer_grows(piece, AT);
            }
            if whole {
                log.answer(&long, AT);
                log.answer(&long, AT);
            }
            log.stops();
            log.stops();
            let [_, Item::Agent { text, .. }, Item::Note { text: note, .. }] = log.items() else {
                panic!("{:?}", log.items().len());
            };
            assert!(text.ends_with('…') && note.contains("end is missing"));
        }
        let mut log = Log::default();
        log.answer(&"a".repeat(MOST_ANSWER), AT);
        log.stops();
        assert_eq!(log.items().len(), 1);
    }

    #[test]
    fn a_new_conversation_gets_the_newest_texts_whole_and_hears_what_is_missing() {
        let mut log = Log::default();
        log.you("Write to the landlord", AT);
        let letter = format!("{}Yours, Ana", "It is cold again. ".repeat(3_500));
        log.answer(&letter, AT);
        log.you("Make the last paragraph shorter", AT);
        let text = recap(log.items()).unwrap();
        assert!(letter.len() < MOST_ANSWER && text.contains(&letter));
        assert!(text.contains("Write to the landlord") && !text.contains("is missing"));

        for n in 0..30 {
            log.answer(&format!("{n}. {letter}"), AT);
            log.you(&format!("Next after {n}"), AT);
        }
        let text = recap(log.items()).unwrap();
        assert!(text.contains(&format!("29. {letter}")) && text.contains("Next after 28"));
        assert!(text.contains("is missing") && !text.contains("landlord"));
        assert!(text.len() < MOST_RECAP + 1024);

        // The chat itself has lost its oldest words.
        let mut log = Log::default();
        for n in 0..MOST_ITEMS {
            log.answer(&format!("{n}"), AT);
            log.you("Next", AT);
        }
        assert!(recap(log.items()).unwrap().contains("is missing"));
    }
}
