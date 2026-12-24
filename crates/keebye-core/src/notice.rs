//! Which notice stands beside the pill, and when.
//!
//! One small card speaks for all terminals, tasks and chats together. What needs the
//! person comes before what is ready, and several of a kind share the card.
//! The card names who and which project. What an agent wrote stays off it
//! unless the person allowed its questions there.
//!
//! Dictation and a question by voice come first: while Keebye records or
//! writes, no card stands there, and what happened meanwhile is shown after.
//!
//! How often it may appear follows the rules for questions by voice, see
//! [`Limiter`]: quiet for a while after "Later",
//! six cards in ten minutes, and silence after two in a row were put away. That
//! silence ends when the person comes to the Factory.
//!
//! Nothing here has a clock. Every time is in milliseconds on one steady clock.

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};

use crate::ask::{Ending, Limiter, Refusal};
use crate::crew::CrewId;
use crate::run_state::{Report, RunKind, RunState, Why};

/// Most terminals, tasks and chats that a card names. The others are a number.
const NAMED: usize = 3;
/// After a dictation the pill still says what became of the words.
const AFTER_HOLD: u64 = 1_000;
/// How long a card stays that only says that something is ready.
const READY_MS: u64 = 8_000;
/// How long the card says that it will be quiet now.
const QUIET_MS: u64 = 4_000;
/// A question that is gone for less than this was only drawn again.
const REDRAWN: u64 = 3_000;
/// Between two tones.
const TONE_EVERY: u64 = 30_000;

/// Which notices the person wants.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    #[default]
    Everything,
    /// Nothing about what is ready.
    NeedsMe,
    Off,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    NeedsYou,
    Ready,
    /// Two cards in a row were put away. It says so and leaves.
    Quiet,
}

/// A terminal, task or chat on the card.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Named {
    pub id: String,
    pub name: String,
    pub project: String,
    pub kind: RunKind,
    pub crew: Option<CrewId>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Card {
    /// A press counts only for the card it was meant for.
    pub id: u64,
    pub kind: Kind,
    /// "Claude Code needs an answer"
    pub title: String,
    pub runs: Vec<Named>,
    /// How many there are besides `runs`.
    pub more: usize,
    /// The agent's question, if the person allowed it on the card.
    pub question: Option<String>,
    /// It comes with a soft tone, once.
    pub tone: bool,
}

/// What goes on around the card.
#[derive(Clone, Copy, Debug, Default)]
pub struct Around<'a> {
    /// Keebye records or writes, or a question by voice is open.
    pub held: bool,
    /// The terminal, task or chat that has the keyboard.
    pub focused: Option<&'a str>,
    /// The pointer is over the card.
    pub pointed: bool,
}

/// Whether the person dictates or speaks, and the moment after it.
#[derive(Debug, Default)]
struct Hold {
    on: bool,
    until: u64,
    /// What [`Hold::look`] found last.
    back: bool,
}

impl Hold {
    /// Whether to stand back at `now`.
    fn look(&mut self, now: u64, on: bool) -> bool {
        if self.on && !on {
            self.until = now + AFTER_HOLD;
        }
        self.on = on;
        self.back = on || now < self.until;
        self.back
    }
}

/// The card that is open.
#[derive(Clone, Copy, Debug)]
struct Open {
    id: u64,
    kind: Kind,
    /// How long it still stays, unless something needs the person. `None` is
    /// its whole time, from the next look on.
    left: Option<u64>,
    tone: bool,
}

/// Something the person has been told.
#[derive(Debug)]
struct Told {
    id: String,
    state: RunState,
    line: Option<String>,
    /// When it was no longer so.
    gone: Option<u64>,
}

#[derive(Debug, Default)]
pub struct Queue {
    /// What the person has not been told yet, the oldest first.
    news: Vec<Report>,
    open: Option<Open>,
    cards: u64,
    hold: Hold,
    looked: u64,
    /// The time of the open card has run since then.
    counts: bool,
    limiter: Limiter,
    level: Level,
    questions: bool,
    told: Vec<Told>,
    sound: bool,
    last_tone: Option<u64>,
}

fn kind(state: RunState) -> Option<Kind> {
    match state {
        RunState::NeedsYou => Some(Kind::NeedsYou),
        RunState::Ready => Some(Kind::Ready),
        RunState::Working | RunState::Waiting | RunState::Resting => None,
    }
}

/// How long a card stays that nobody has to answer.
fn stays(kind: Kind) -> u64 {
    match kind {
        Kind::Quiet => QUIET_MS,
        Kind::NeedsYou | Kind::Ready => READY_MS,
    }
}

/// What the card says after the name.
fn says(report: &Report) -> &'static str {
    match (report.state, report.why) {
        (_, Some(Why::Question)) => "needs an answer",
        (_, Some(Why::Limit)) => "stopped at its usage limit",
        (_, Some(Why::Unfinished)) => "did not finish",
        (RunState::NeedsYou, Some(Why::CheckFailed)) => "stopped at your check",
        (_, Some(Why::CheckFailed)) => "is done, but a check failed",
        (_, Some(Why::Checked)) => "is done, and your check passed",
        (RunState::NeedsYou, _) => "needs you",
        _ => "is ready",
    }
}

impl Queue {
    /// Something stands differently now.
    pub fn news(&mut self, report: Report, now: u64) {
        if self.knows(&report, now) {
            return;
        }
        let known = self.news.iter().position(|news| news.id == report.id);
        let kept = known.is_some_and(|at| self.news[at].state == report.state);
        match (known, kind(report.state)) {
            // A card about it stays and says what is new.
            (Some(at), _) if kept => self.news[at] = report,
            (known, wanted) => {
                if let Some(at) = known {
                    self.news.remove(at);
                }
                if wanted.is_some_and(|kind| self.wants(kind)) {
                    self.news.push(report);
                    if let Some(open) = self.open.as_mut().filter(|open| Some(open.kind) == wanted)
                    {
                        // It has one more to read.
                        open.left = None;
                    }
                }
            }
        }
        self.settle();
    }

    /// It was closed.
    pub fn remove(&mut self, id: &str) {
        self.news.retain(|news| news.id != id);
        self.told.retain(|told| told.id != id);
        self.settle();
    }

    /// Another account: nothing of the last one is told any more.
    pub fn clear(&mut self) {
        let fresh = Self {
            cards: self.cards,
            level: self.level,
            questions: self.questions,
            sound: self.sound,
            ..Self::default()
        };
        *self = fresh;
    }

    /// The person chose this in Settings. That also ends a silence.
    pub fn set_level(&mut self, level: Level) {
        if level != self.level {
            self.level = level;
            self.limiter.reset();
            let wanted = |news: &Report| kind(news.state).is_some_and(|kind| wants(level, kind));
            self.news.retain(wanted);
            self.settle();
        }
    }

    fn wants(&self, kind: Kind) -> bool {
        wants(self.level, kind)
    }

    /// Whether an agent's question may stand on the card.
    pub fn show_questions(&mut self, on: bool) {
        self.questions = on;
    }

    pub fn set_sound(&mut self, on: bool) {
        self.sound = on;
    }

    /// Whether the person was told this and it is still the same. An agent that
    /// draws its question again does not ask a second time.
    fn knows(&mut self, report: &Report, now: u64) -> bool {
        let Some(at) = self.told.iter().position(|told| told.id == report.id) else {
            return false;
        };
        let told = &mut self.told[at];
        if (told.state, &told.line) != (report.state, &report.line) {
            told.gone.get_or_insert(now);
            return false;
        }
        let gone = told.gone.take();
        let same = gone.is_none_or(|gone| now.saturating_sub(gone) < REDRAWN);
        if !same {
            self.told.remove(at);
        }
        same
    }

    /// Takes off the list what the person knows now.
    fn tell(&mut self, known: impl Fn(&Report) -> bool) {
        let (told, news) = std::mem::take(&mut self.news).into_iter().partition(known);
        self.news = news;
        let told: Vec<Report> = told;
        for report in told {
            self.told.retain(|told| told.id != report.id);
            self.told.push(Told {
                id: report.id,
                state: report.state,
                line: report.line,
                gone: None,
            });
        }
        self.settle();
    }

    fn count(&self, of: Kind) -> usize {
        let same = |news: &&Report| kind(news.state) == Some(of);
        self.news.iter().filter(same).count()
    }

    /// A card with nothing left on it closes.
    fn settle(&mut self) {
        let open = self.open;
        self.open = open.filter(|open| open.kind == Kind::Quiet || self.count(open.kind) > 0);
    }

    /// Opens the next card and closes one whose time is over. Returns when to
    /// look again although nothing has happened.
    pub fn look(&mut self, now: u64, around: &Around) -> Option<u64> {
        let passed = now.saturating_sub(std::mem::replace(&mut self.looked, now));
        if let Some(focused) = around.focused {
            self.tell(|news| news.id == focused);
        }
        if self.hold.look(now, around.held) {
            if let Some(open) = &mut self.open {
                // Nobody sees it meanwhile.
                open.left = None;
            }
            return (!around.held).then_some(self.hold.until);
        }
        if let Some(open) = self
            .open
            .as_mut()
            .filter(|open| open.kind != Kind::NeedsYou)
        {
            let left = match open.left {
                Some(left) if self.counts => left.saturating_sub(passed),
                Some(left) => left,
                None => stays(open.kind),
            };
            open.left = Some(left);
            if left == 0 {
                let over = open.kind;
                self.open = None;
                self.tell(|news| kind(news.state) == Some(over));
            }
        }
        self.counts = !around.pointed;
        let next = [Kind::NeedsYou, Kind::Ready]
            .into_iter()
            .find(|kind| self.count(*kind) > 0);
        let urgent = next == Some(Kind::NeedsYou);
        let same = self.open.is_some_and(|open| Some(open.kind) == next);
        if let Some(kind) = next.filter(|_| !same && (urgent || self.open.is_none())) {
            match self.limiter.check(now) {
                Ok(()) => self.show(kind, now),
                Err(Refusal::CoolingDown { secs } | Refusal::TooMany { secs })
                    if self.open.is_none() =>
                {
                    return Some(now + secs * 1_000);
                }
                Err(_) => {}
            }
        }
        let open = self.open.filter(|open| open.kind != Kind::NeedsYou)?;
        (!around.pointed).then_some(now + open.left?)
    }

    fn show(&mut self, kind: Kind, now: u64) {
        self.limiter.shown(now);
        let quiet = self
            .last_tone
            .is_none_or(|at| now.saturating_sub(at) >= TONE_EVERY);
        let tone = kind == Kind::NeedsYou && quiet;
        if tone {
            self.last_tone = Some(now);
        }
        self.cards += 1;
        self.open = Some(Open {
            id: self.cards,
            kind,
            left: Some(READY_MS),
            tone,
        });
    }

    /// "Later" on this card.
    pub fn later(&mut self, card: u64, now: u64) {
        let Some(open) = self.open.filter(|open| open.id == card) else {
            return;
        };
        if open.kind == Kind::Quiet {
            self.open = None;
            return;
        }
        self.open = None;
        self.tell(|news| kind(news.state) == Some(open.kind));
        if self.limiter.ended(Ending::Dismissed, now) {
            self.cards += 1;
            self.open = Some(Open {
                id: self.cards,
                kind: Kind::Quiet,
                left: None,
                tone: false,
            });
        }
    }

    /// "Open" on this card, for one that it names. Returns where to lead the
    /// person. The Factory shows them the others.
    pub fn open(&mut self, card: u64, id: &str, now: u64) -> Option<(RunKind, String)> {
        let open = self.open.filter(|open| open.id == card)?;
        let named = |news: &&Report| news.id == id && kind(news.state) == Some(open.kind);
        let found = self.news.iter().find(named)?;
        let found = (found.kind, found.id.clone());
        self.open = None;
        self.tell(|news| kind(news.state) == Some(open.kind));
        self.limiter.ended(Ending::Answered, now);
        Some(found)
    }

    /// The person came to the Factory, where all of it is on the list.
    pub fn came(&mut self) {
        self.open = None;
        self.tell(|_| true);
        if self.limiter.muted() {
            self.limiter.reset();
        }
    }

    /// The card to show right now.
    pub fn card(&self) -> Option<Card> {
        let open = self.open.filter(|_| !self.hold.back)?;
        if open.kind == Kind::Quiet {
            return Some(Card {
                id: open.id,
                kind: open.kind,
                title: "Quiet until you open the Factory".into(),
                runs: Vec::new(),
                more: 0,
                question: None,
                tone: false,
            });
        }
        let news = self.news.iter();
        let all: Vec<&Report> = news
            .filter(|news| kind(news.state) == Some(open.kind))
            .collect();
        // One agent works in all the chats.
        let chats = all.iter().all(|news| news.kind == RunKind::Chat);
        let who = if chats { "chats" } else { "agents" };
        let title = match (&all[..], open.kind) {
            ([one], _) => format!("{} {}", one.name, says(one)),
            (_, Kind::Ready) => format!("{} {who} are ready", all.len()),
            _ => format!("{} {who} need you", all.len()),
        };
        let question = match &all[..] {
            [one] if self.questions && one.why == Some(Why::Question) => one.line.clone(),
            _ => None,
        };
        let named = |news: &&Report| Named {
            id: news.id.clone(),
            name: news.name.clone(),
            project: news.project.clone(),
            kind: news.kind,
            crew: news.crew,
        };
        Some(Card {
            id: open.id,
            kind: open.kind,
            title,
            runs: all.iter().take(NAMED).map(named).collect(),
            more: all.len().saturating_sub(NAMED),
            question,
            tone: open.tone && self.sound,
        })
    }
}

fn wants(level: Level, kind: Kind) -> bool {
    match level {
        Level::Everything => true,
        Level::NeedsMe => kind != Kind::Ready,
        Level::Off => false,
    }
}

/// What the system voice still has to say. It follows the same rule as the
/// card: a microphone that listens would write it down.
#[derive(Debug, Default)]
pub struct Spoken {
    lines: VecDeque<String>,
    hold: Hold,
}

impl Spoken {
    pub fn add(&mut self, line: String) {
        self.lines.push_back(line);
    }

    /// A recording started while it was said, so it is said again after it.
    pub fn cut_off(&mut self, line: String) {
        self.lines.push_front(line);
    }

    /// The line to say now, if there is one.
    pub fn next(&mut self, now: u64, held: bool) -> Option<String> {
        (!self.hold.look(now, held)).then(|| self.lines.pop_front())?
    }

    /// When to ask again although nothing has happened.
    pub fn again(&self, now: u64) -> Option<u64> {
        let waits = !self.lines.is_empty() && !self.hold.on && now < self.hold.until;
        waits.then_some(self.hold.until)
    }

    /// Another account.
    pub fn clear(&mut self) {
        self.lines.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `id` is also the project.
    fn report(id: &str, state: RunState, why: Option<Why>) -> Report {
        Report {
            id: id.into(),
            kind: RunKind::Terminal,
            name: "Claude Code".into(),
            project: format!("project-{id}"),
            crew: None,
            state,
            line: Some("Drop the table old_users?".into()),
            since_ms: 0,
            why,
        }
    }

    fn asks(id: &str) -> Report {
        report(id, RunState::NeedsYou, Some(Why::Question))
    }

    fn ready(id: &str) -> Report {
        report(id, RunState::Ready, None)
    }

    fn working(id: &str) -> Report {
        report(id, RunState::Working, None)
    }

    /// The queue with a clock that a test sets.
    #[derive(Default)]
    struct Desk {
        queue: Queue,
        now: u64,
        held: bool,
        focused: Option<&'static str>,
        pointed: bool,
    }

    impl Desk {
        fn news(&mut self, report: Report) {
            self.queue.news(report, self.now);
        }

        /// Looks at once, and then whenever the queue asks for it, for so long.
        fn after(&mut self, seconds: u64) -> Option<Card> {
            let end = self.now + seconds * 1_000;
            loop {
                let around = Around {
                    held: self.held,
                    focused: self.focused,
                    pointed: self.pointed,
                };
                let next = self.queue.look(self.now, &around);
                assert!(next.is_none_or(|at| at > self.now), "it would never sleep");
                match next.filter(|at| *at <= end) {
                    Some(at) => self.now = at,
                    None => break,
                }
            }
            self.now = end;
            self.queue.card()
        }

        fn shown(&mut self) -> Option<(Kind, Vec<String>)> {
            let card = self.after(0)?;
            Some((card.kind, card.runs.into_iter().map(|run| run.id).collect()))
        }
    }

    fn card(kind: Kind, ids: &[&str]) -> Option<(Kind, Vec<String>)> {
        Some((kind, ids.iter().map(|id| id.to_string()).collect()))
    }

    #[test]
    fn what_needs_the_person_comes_before_what_is_ready() {
        let mut desk = Desk::default();
        assert_eq!(desk.shown(), None);
        desk.news(ready("a"));
        assert_eq!(desk.shown(), card(Kind::Ready, &["a"]));
        desk.news(asks("b"));
        assert_eq!(desk.shown(), card(Kind::NeedsYou, &["b"]));
        // It got its answer.
        desk.news(working("b"));
        assert_eq!(desk.shown(), card(Kind::Ready, &["a"]));
        desk.queue.remove("a");
        assert_eq!(desk.shown(), None);
    }

    #[test]
    fn several_share_one_card_and_the_oldest_comes_first() {
        let mut desk = Desk::default();
        desk.news(asks("a"));
        let first = desk.after(0).unwrap();
        assert_eq!(
            (first.title.as_str(), first.more),
            ("Claude Code needs an answer", 0)
        );
        for id in ["b", "c", "d", "e"] {
            desk.news(asks(id));
        }
        let joined = desk.after(0).unwrap();
        assert_eq!((joined.id, joined.more), (first.id, 2));
        assert_eq!(joined.title, "5 agents need you");
        assert_eq!(desk.shown(), card(Kind::NeedsYou, &["a", "b", "c"]));
        desk.news(ready("a"));
        assert_eq!(desk.shown(), card(Kind::NeedsYou, &["b", "c", "d"]));
    }

    #[test]
    fn a_chat_is_named_after_its_agent_and_several_are_chats() {
        let chat = |id: &str| Report {
            kind: RunKind::Chat,
            name: "Kee".into(),
            ..asks(id)
        };
        let mut desk = Desk::default();
        desk.news(chat("a"));
        let one = desk.after(0).unwrap();
        assert_eq!(one.title, "Kee needs an answer");
        let named = serde_json::to_value(&one.runs[0]).unwrap();
        assert_eq!(
            (&named["kind"], &named["name"]),
            (&"chat".into(), &"Kee".into())
        );
        desk.news(chat("b"));
        assert_eq!(desk.after(0).unwrap().title, "2 chats need you");
        desk.news(asks("c"));
        assert_eq!(desk.after(0).unwrap().title, "3 agents need you");
    }

    #[test]
    fn the_card_says_who_and_what_and_nothing_of_the_agents_words() {
        for (state, why, title) in [
            (
                RunState::NeedsYou,
                Some(Why::Question),
                "Claude Code needs an answer",
            ),
            (
                RunState::NeedsYou,
                Some(Why::Limit),
                "Claude Code stopped at its usage limit",
            ),
            (
                RunState::NeedsYou,
                Some(Why::Other),
                "Claude Code needs you",
            ),
            (RunState::Ready, None, "Claude Code is ready"),
            (
                RunState::Ready,
                Some(Why::Unfinished),
                "Claude Code did not finish",
            ),
            (
                RunState::Ready,
                Some(Why::CheckFailed),
                "Claude Code is done, but a check failed",
            ),
            (
                RunState::NeedsYou,
                Some(Why::CheckFailed),
                "Claude Code stopped at your check",
            ),
            (
                RunState::Ready,
                Some(Why::Checked),
                "Claude Code is done, and your check passed",
            ),
        ] {
            let mut desk = Desk::default();
            desk.news(report("a", state, why));
            let card = desk.after(0).unwrap();
            assert_eq!(card.title, title);
            assert_eq!(card.runs[0].project, "project-a");
            let sent = serde_json::to_string(&card).unwrap();
            assert!(!sent.contains("old_users"), "{sent}");
        }
    }

    #[test]
    fn no_card_stands_there_while_the_person_dictates() {
        let mut desk = Desk {
            held: true,
            ..Desk::default()
        };
        desk.news(asks("a"));
        assert_eq!(desk.after(60), None);
        desk.held = false;
        // The pill still says what became of the words.
        assert_eq!(desk.after(0), None);
        let card = desk.after(1).unwrap();
        // The next dictation takes an open card away for as long.
        desk.held = true;
        assert_eq!(desk.after(60), None);
        desk.held = false;
        assert_eq!(desk.after(1).map(|again| again.id), Some(card.id));
    }

    #[test]
    fn what_the_person_looks_at_needs_no_card() {
        let mut desk = Desk {
            focused: Some("a"),
            ..Desk::default()
        };
        desk.news(asks("a"));
        assert_eq!(desk.shown(), None);
        desk.news(asks("b"));
        assert_eq!(desk.shown(), card(Kind::NeedsYou, &["b"]));
        desk.focused = Some("b");
        assert_eq!(desk.shown(), None);
        // They saw both, and going elsewhere does not bring them back.
        desk.focused = None;
        assert_eq!(desk.shown(), None);
    }

    #[test]
    fn what_is_ready_leaves_by_itself_and_what_needs_the_person_stays() {
        let mut desk = Desk::default();
        desk.news(ready("a"));
        assert!(desk.after(7).is_some());
        assert_eq!(desk.after(1), None);
        assert_eq!(desk.after(600), None);
        desk.news(asks("a"));
        assert!(desk.after(3_600).is_some());
    }

    #[test]
    fn nothing_leaves_under_the_pointer() {
        let mut desk = Desk::default();
        desk.news(ready("a"));
        desk.after(5);
        desk.pointed = true;
        assert!(desk.after(60).is_some());
        desk.pointed = false;
        assert!(desk.after(2).is_some());
        assert_eq!(desk.after(1), None);
    }

    #[test]
    fn a_card_that_was_held_or_got_another_name_has_its_whole_time() {
        let mut desk = Desk::default();
        desk.news(ready("a"));
        desk.after(6);
        desk.news(ready("b"));
        assert_eq!(desk.after(7).unwrap().title, "2 agents are ready");
        desk.held = true;
        desk.after(60);
        desk.held = false;
        assert!(desk.after(8).is_some());
        assert_eq!(desk.after(1), None);
    }

    #[test]
    fn later_puts_it_away_and_keeps_quiet_for_half_a_minute() {
        let mut desk = Desk::default();
        desk.news(asks("a"));
        let open = desk.after(0).unwrap();
        // A press that was meant for another card.
        desk.queue.later(open.id + 1, desk.now);
        assert!(desk.after(0).is_some());
        desk.queue.later(open.id, desk.now);
        assert_eq!(desk.after(0), None);
        desk.news(asks("b"));
        assert_eq!(desk.after(29), None);
        assert!(desk.after(1).is_some());
        assert_eq!(desk.shown(), card(Kind::NeedsYou, &["b"]));
    }

    #[test]
    fn open_leads_to_the_one_that_was_pressed() {
        let mut desk = Desk::default();
        desk.news(asks("a"));
        desk.news(asks("b"));
        let open = desk.after(0).unwrap();
        assert_eq!(desk.queue.open(open.id, "c", desk.now), None);
        assert_eq!(desk.queue.open(open.id + 1, "b", desk.now), None);
        let found = desk.queue.open(open.id, "b", desk.now);
        assert_eq!(found, Some((RunKind::Terminal, "b".into())));
        assert_eq!(desk.after(60), None);
        assert_eq!(desk.queue.open(open.id, "b", desk.now), None);
    }

    #[test]
    fn six_cards_in_ten_minutes_are_enough() {
        let mut desk = Desk::default();
        for n in 0..6 {
            desk.news(asks("a"));
            assert!(desk.after(10).is_some(), "{n}");
            desk.news(working("a"));
            assert_eq!(desk.after(10), None);
        }
        desk.news(asks("a"));
        assert_eq!(desk.after(479), None);
        assert!(desk.after(1).is_some());
    }

    /// Two cards in a row that the person does not want.
    fn muted() -> Desk {
        let mut desk = Desk::default();
        for id in ["a", "b"] {
            desk.news(asks(id));
            let open = desk.after(30).unwrap();
            desk.queue.later(open.id, desk.now);
        }
        desk
    }

    #[test]
    fn two_in_a_row_put_away_mean_silence() {
        let mut desk = muted();
        // It says so once.
        let last = desk.after(3).unwrap();
        assert_eq!((last.kind, last.runs.len()), (Kind::Quiet, 0));
        assert_eq!(last.title, "Quiet until you open the Factory");
        assert_eq!(desk.after(1), None);
        desk.news(asks("c"));
        assert_eq!(desk.after(3_600), None);
    }

    #[test]
    fn coming_to_the_factory_ends_the_silence_and_tells_everything() {
        let mut desk = muted();
        desk.news(asks("c"));
        desk.after(60);
        desk.queue.came();
        assert_eq!(desk.after(60), None);
        desk.news(asks("d"));
        assert_eq!(desk.shown(), card(Kind::NeedsYou, &["d"]));
        // The limit for ten minutes is not the person's silence, so it stays.
        for id in ["e", "f", "g"] {
            desk.queue.came();
            desk.news(asks(id));
            assert!(desk.after(1).is_some(), "{id}");
        }
    }

    #[test]
    fn one_that_was_opened_in_between_starts_the_count_again() {
        let mut desk = Desk::default();
        for id in ["a", "b", "c"] {
            desk.news(asks(id));
            let open = desk.after(30).unwrap();
            if id == "b" {
                desk.queue.open(open.id, id, desk.now);
            } else {
                desk.queue.later(open.id, desk.now);
            }
            assert_eq!(desk.after(0), None);
        }
    }

    #[test]
    fn the_person_chooses_what_they_are_told() {
        let mut desk = Desk::default();
        desk.queue.set_level(Level::NeedsMe);
        desk.news(ready("a"));
        assert_eq!(desk.shown(), None);
        desk.news(asks("b"));
        assert_eq!(desk.shown(), card(Kind::NeedsYou, &["b"]));
        desk.queue.set_level(Level::Off);
        assert_eq!(desk.shown(), None);
        desk.news(asks("c"));
        // What happened while it was off is no news later.
        desk.queue.set_level(Level::Everything);
        assert_eq!(desk.after(60), None);
        desk.news(ready("d"));
        assert_eq!(desk.shown(), card(Kind::Ready, &["d"]));
    }

    #[test]
    fn choosing_again_ends_the_silence() {
        let mut desk = muted();
        desk.after(60);
        desk.queue.set_level(Level::NeedsMe);
        desk.news(asks("c"));
        assert_eq!(desk.shown(), card(Kind::NeedsYou, &["c"]));
    }

    #[test]
    fn a_level_has_the_name_that_settings_keep() {
        let names = [Level::Everything, Level::NeedsMe, Level::Off].map(|level| {
            let name = serde_json::to_string(&level).unwrap();
            assert_eq!(serde_json::from_str::<Level>(&name).unwrap(), level);
            name
        });
        assert_eq!(names, [r#""everything""#, r#""needs_me""#, r#""off""#]);
    }

    #[test]
    fn a_question_stands_on_the_card_only_when_the_person_allowed_it() {
        let mut desk = Desk::default();
        desk.news(asks("a"));
        assert_eq!(desk.after(0).unwrap().question, None);
        desk.queue.show_questions(true);
        let question = desk.after(0).unwrap().question;
        assert_eq!(question.as_deref(), Some("Drop the table old_users?"));
        // Two questions are a number.
        desk.news(asks("b"));
        assert_eq!(desk.after(0).unwrap().question, None);
        // Only a question: the line of another state can be anything.
        let mut desk = Desk::default();
        desk.queue.show_questions(true);
        desk.news(report("a", RunState::NeedsYou, Some(Why::Limit)));
        assert_eq!(desk.after(0).unwrap().question, None);
    }

    #[test]
    fn another_account_hears_nothing_of_the_last_one() {
        let mut desk = muted();
        desk.queue.show_questions(true);
        desk.queue.set_level(Level::NeedsMe);
        desk.news(asks("c"));
        let old = desk.after(0).unwrap();
        desk.queue.clear();
        assert_eq!(desk.after(60), None);
        // Its own begin at once, with the same settings and a card of its own.
        desk.news(ready("d"));
        assert_eq!(desk.shown(), None);
        desk.news(asks("a"));
        let new = desk.after(0).unwrap();
        assert!(new.id > old.id && new.question.is_some());
    }

    #[test]
    fn a_question_that_is_drawn_again_is_the_same_one() {
        let mut desk = Desk::default();
        desk.news(asks("a"));
        let open = desk.after(0).unwrap();
        desk.queue.later(open.id, desk.now);
        desk.after(60);
        desk.news(working("a"));
        desk.after(1);
        desk.news(asks("a"));
        assert_eq!(desk.after(60), None);
        // It worked in between, so this one is new, though the words are not.
        desk.news(working("a"));
        desk.after(20);
        desk.news(asks("a"));
        assert!(desk.after(0).is_some());
    }

    #[test]
    fn another_question_is_news_at_once() {
        let mut desk = Desk {
            focused: Some("a"),
            ..Desk::default()
        };
        desk.news(asks("a"));
        desk.after(1);
        desk.focused = None;
        let other = Report {
            line: Some("And the other one?".into()),
            ..asks("a")
        };
        desk.news(other);
        assert!(desk.after(0).is_some());
    }

    #[test]
    fn a_tone_comes_only_with_what_needs_the_person_and_not_in_a_row() {
        let mut desk = Desk::default();
        desk.news(asks("a"));
        assert!(!desk.after(0).unwrap().tone, "off at first");
        let mut desk = Desk::default();
        desk.queue.set_sound(true);
        desk.news(ready("a"));
        assert!(!desk.after(0).unwrap().tone);
        for (id, seconds, tone) in [("b", 0, true), ("c", 10, false), ("d", 20, true)] {
            desk.after(seconds);
            desk.news(asks(id));
            assert_eq!(desk.after(0).unwrap().tone, tone, "{id}");
            desk.news(working(id));
        }
    }

    #[test]
    fn the_voice_does_not_speak_into_a_dictation() {
        let mut spoken = Spoken::default();
        spoken.add("Task in harbor-web: done.".into());
        spoken.add("Task in calc needs you.".into());
        assert_eq!(spoken.next(0, true), None);
        assert_eq!(spoken.again(0), None);
        assert_eq!(spoken.next(60_000, false), None);
        assert_eq!(spoken.again(60_000), Some(61_000));
        let first = spoken.next(61_000, false).unwrap();
        assert_eq!(first, "Task in harbor-web: done.");
        // A dictation began before the voice had finished.
        spoken.cut_off(first.clone());
        assert_eq!(spoken.next(62_000, true), None);
        assert_eq!(spoken.next(70_000, false), None);
        assert_eq!(spoken.next(71_000, false), Some(first));
        spoken.clear();
        assert_eq!(spoken.next(71_000, false), None);
        assert_eq!(spoken.again(71_000), None);
    }
}
