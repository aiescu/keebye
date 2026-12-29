//! What autonomous mode does next in an agent's terminal.
//!
//! Everything is read from the text on the screen. Nothing here has a clock:
//! the time, the local offset and how long the screen has been quiet are
//! passed in with every look.

use serde::{Deserialize, Serialize};

use crate::delivery::Outcome;
use crate::questions::{asks_for_input, last_question, marks_list};
use crate::run_limits::{After, End, Work};

/// The program in the terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Agent {
    Claude,
    Codex,
    Shell,
}

/// What an agent may do in a terminal. None of them switches its own safety
/// rules off.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Access {
    /// It has no tools that edit files.
    Read,
    /// It asks before it changes a file. What the person allowed in the agent
    /// itself runs without a question, and Codex runs commands that only read.
    Ask,
    /// It works on without asking, inside its own safety rules.
    Auto,
}

/// The same prompt again, after each finished piece of work.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct Repeat {
    pub prompt: String,
    /// How often Keebye sends it, 1 to 50.
    pub times: u32,
}

/// What the person switched on for one terminal.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    /// Wait for the limit to reset, then continue.
    pub keep_going: bool,
    pub repeat: Option<Repeat>,
}

/// Why autonomous mode ended by itself.
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Stop {
    /// The prompt was sent as often as the person asked for.
    RepeatsDone,
    /// Limits in a row with no work in between, or many continuations
    /// without finished work.
    TooManyLimits,
    /// The agent's program ended.
    AgentClosed,
    /// A spending limit or empty credits: waiting does not help.
    AccountProblem,
    /// The terminal did not take a prompt, or perhaps only a part of it.
    NotSent,
    /// The hours that the person gave are over.
    TimeUp,
    /// So are the prompts.
    RoundsDone,
    /// The same check failed again and again.
    CheckFailed,
}

/// How the latest work ended.
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Verdict {
    /// The agent rests at its prompt and asks nothing.
    Finished,
    /// The check of the person passed after that.
    Checked,
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum Phase {
    Off,
    /// The agent works or sits at its prompt.
    Watching,
    /// At the limit. Unix seconds, `None` when the screen names no time.
    Waiting {
        until: Option<i64>,
    },
    /// A question or permission prompt is open.
    NeedsYou,
    Stopped {
        reason: Stop,
    },
}

/// One look at the terminal.
#[derive(Clone, Copy, Debug)]
pub struct Seen<'a> {
    /// Unix seconds.
    pub now: i64,
    /// Seconds east of UTC, for the times on the screen.
    pub utc_offset: i32,
    /// `Screen::text`.
    pub screen: &'a str,
    /// Milliseconds since the program last wrote something.
    pub quiet_ms: u64,
    /// A text of the person stands in the input line.
    pub drafting: bool,
    /// They sent something since the last look.
    pub sent: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Act {
    Nothing,
    /// Paste the text, then press Return.
    Say(String),
    /// Write these characters as they are: a key press.
    Press(&'static str),
    /// Run the check of the person and tell [`Autonomy::checked`].
    Check,
}

/// What follows a check, once the input line is free.
#[derive(Clone, Debug)]
enum Follow {
    Repeat,
    Repair(String),
}

/// What Keebye tells the agent when its limit has reset.
pub const CONTINUE: &str = "Continue exactly where you left off. Do not redo finished steps.";
const ESCAPE: &str = "\x1b";
const MOST_REPEATS: u32 = 50;

/// A question is on the screen for good when nothing moved for this long.
const SETTLED_MS: u64 = 500;
/// The agent rests: it may be at a limit.
const REST_MS: u64 = 5_000;
/// The agent has finished.
const DONE_MS: u64 = 10_000;
/// Output younger than this means that the agent is writing.
const WRITING_MS: u64 = 2_000;

// All of these are seconds.
/// Between the reset and the continue text, and after the computer woke.
const AFTER_RESET: i64 = 60;
/// The same for an agent that continues by itself, so that only one does.
const AFTER_ITS_OWN_RESET: i64 = 180;
const FIRST_TRY: i64 = 30 * 60;
const NEXT_TRY: i64 = 60 * 60;
/// After the person typed, in case more follows.
const AFTER_TYPING: i64 = 10;
/// Output for this long after a prompt is work, whatever the screen says.
const WRITING: i64 = 3;
/// Less work than this between two limits is none.
const REAL_WORK: i64 = 20;
/// A prompt that starts nothing for this long has gone wrong, or it was a
/// command like `/model`.
const NO_REACTION: i64 = 180;
/// An agent needs a moment to close its menu after Escape.
const MENU_CLOSES: i64 = 10;
/// A longer gap between two looks means that the computer slept.
const SLEPT: i64 = 300;

const MOST_CONTINUES: u32 = 20;
const MOST_LIMITS: u32 = 3;
const MOST_LIMITS_WITHOUT_TIME: u32 = 12;

/// The wait at a limit.
#[derive(Clone, Debug)]
struct Wait {
    until: Option<i64>,
    /// See [`Limit`].
    message: String,
    place: String,
    automatic: bool,
    since: i64,
    /// When Escape was pressed to close the menu of the limit.
    escaped: Option<i64>,
    /// The person does not want to wait any longer.
    now: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Acting {
    Key,
    Continue,
    Repeat,
    /// Tells the agent that a check failed, or repeats what is no longer in the
    /// plan.
    Prompt,
}

/// Autonomous mode for one terminal.
///
/// It sends only while the agent rests at its prompt, and it never answers a
/// question. After every act it waits to be [told](Autonomy::told) what became
/// of it. After a restart of the program make a new one.
#[derive(Clone, Debug)]
pub struct Autonomy {
    agent: Agent,
    plan: Plan,
    phase: Phase,
    /// Prompts it wanted to send, whatever became of them.
    attempts: u32,
    sent: u32,
    repeats: u32,
    /// Repeats that may have arrived. They count for the limit of the plan.
    unsure: u32,
    /// The act nobody has told the outcome of yet.
    acting: Option<Acting>,
    /// How it was before that act.
    before: Option<Box<Autonomy>>,
    /// Seconds watched so far. Unlike the clock it never goes back.
    time: i64,
    last_look: Option<i64>,
    /// The screen at the last look, and since when it shows that.
    screen: String,
    screen_since: i64,
    /// The agent's last words on it ask something.
    asks: bool,
    woke: Option<i64>,
    typed: Option<i64>,
    /// A draft of the person is in the way of the next prompt.
    held: bool,
    /// A prompt was sent. What the program writes before that is no work.
    prompted: bool,
    writing_since: Option<i64>,
    /// The agent worked since the last prompt, and from when on.
    worked: Option<i64>,
    /// It finished that work, and nothing was sent since.
    finished: bool,
    /// When the person sent something after finished work. If that starts
    /// nothing, the work is finished all the same.
    sent_after_work: Option<i64>,
    /// When the person sent something although there was something to answer.
    /// If that starts nothing, it is still theirs.
    left_open: Option<i64>,
    /// At the last look the person had something to answer.
    unanswered: bool,
    /// It did more than run into the next limit.
    progress: bool,
    /// When Keebye sent a prompt that has not started anything yet.
    asked: Option<i64>,
    wait: Option<Wait>,
    /// The limit it stopped at, until it works again. What the person sent
    /// since then may stand below it.
    stopped_at: Option<Limit>,
    /// The person sent something since it was seen, so the same words can be
    /// the next limit.
    sent_since: bool,
    /// Where the limit stood that was last answered.
    answered: Option<String>,
    /// Continue texts since the last finished work.
    continues: u32,
    /// Limits in a row without work in between.
    limits: u32,
    /// How far the person lets it go.
    work: Option<Work>,
    /// The check runs. What the agent does next makes it worthless.
    checking: bool,
    follow: Option<Follow>,
    /// The check passed, and nothing was sent since.
    checked: bool,
    /// At the last look the agent worked.
    working: bool,
    /// At the last look the agent had begun another conversation.
    cleared: bool,
}

impl Autonomy {
    pub fn new(agent: Agent, plan: Plan) -> Self {
        let mut autonomy = Self {
            agent,
            plan: Plan::default(),
            phase: Phase::Off,
            attempts: 0,
            sent: 0,
            repeats: 0,
            unsure: 0,
            acting: None,
            before: None,
            time: 0,
            last_look: None,
            screen: String::new(),
            screen_since: 0,
            asks: false,
            woke: None,
            typed: None,
            held: false,
            prompted: false,
            writing_since: None,
            worked: None,
            finished: false,
            sent_after_work: None,
            left_open: None,
            unanswered: false,
            progress: false,
            asked: None,
            wait: None,
            stopped_at: None,
            sent_since: false,
            answered: None,
            continues: 0,
            limits: 0,
            work: None,
            checking: false,
            follow: None,
            checked: false,
            working: false,
            cleared: false,
        };
        autonomy.set_plan(plan);
        autonomy
    }

    /// Takes a new plan. Counting starts again when the mode was off or
    /// stopped, and for a new prompt. An agent that has already finished gets
    /// that prompt at once. Without anything in the plan the limits go as well:
    /// then the mode is off.
    pub fn set_plan(&mut self, mut plan: Plan) {
        plan.repeat = plan
            .repeat
            .filter(|repeat| repeat.times > 0 && !repeat.prompt.trim().is_empty());
        self.begin_again();
        if plan == Plan::default() {
            self.set_limits(None);
        }
        if plan.repeat != self.plan.repeat {
            self.repeats = 0;
            self.unsure = 0;
            // What is on its way still belongs to the old plan.
            if self.acting == Some(Acting::Repeat) {
                self.acting = Some(Acting::Prompt);
            }
            if self.finished && plan.repeat.is_some() {
                // That was the first of the times it has finished.
                self.worked = Some(self.time);
            }
        }
        self.plan = plan;
        self.held = false;
        self.phase = self.phase_at_rest();
    }

    /// Takes new limits, or none. Work that has already finished is checked at
    /// once.
    pub fn set_limits(&mut self, work: Option<Work>) {
        if let Some(before) = &mut self.before {
            before.set_limits(work.clone());
        }
        self.begin_again();
        self.checking = false;
        self.follow = None;
        let checks = work.as_ref().is_some_and(Work::checks);
        if checks && self.finished && !self.checked {
            self.worked = Some(self.time);
        }
        self.work = work;
        self.phase = self.phase_at_rest();
    }

    /// Counting starts again when the mode was off or stopped.
    fn begin_again(&mut self) {
        if !self.is_on() || matches!(self.phase, Phase::Stopped { .. }) {
            self.attempts = 0;
            self.sent = 0;
            self.repeats = 0;
            self.unsure = 0;
            self.last_look = None;
            self.asked = None;
            self.wait = None;
            self.answered = None;
            self.forget_limits();
        }
    }

    pub fn plan(&self) -> &Plan {
        &self.plan
    }

    pub fn work(&self) -> Option<&Work> {
        self.work.as_ref()
    }

    /// Whether the check that [`Act::Check`] asked for is still wanted.
    pub fn checking(&self) -> bool {
        self.checking
    }

    /// Whether a prompt follows that check, as soon as nothing is in its way.
    pub fn follows(&self) -> bool {
        self.follow.is_some()
    }

    pub fn verdict(&self) -> Option<Verdict> {
        if self.checked {
            Some(Verdict::Checked)
        } else {
            self.finished.then_some(Verdict::Finished)
        }
    }

    /// Whether the agent worked at the last look.
    pub fn working(&self) -> bool {
        self.working
    }

    /// Whether the agent has begun another conversation, or has not begun any.
    pub fn cleared(&self) -> bool {
        self.cleared
    }

    /// The check has ended. `repair` is what the agent gets to hear when it
    /// failed. A check that nobody waits for any more changes nothing.
    pub fn checked(&mut self, passed: bool, repair: String, now: i64) {
        if !std::mem::take(&mut self.checking) {
            return;
        }
        let more = self.repeats_left();
        let Some(work) = &mut self.work else {
            return;
        };
        self.checked = passed;
        match work.checked(passed, now, more) {
            After::GoOn => self.follow = Some(Follow::Repeat),
            After::Repair => self.follow = Some(Follow::Repair(repair)),
            After::Stop(end) => self.end(end),
            After::Check | After::Rest => {}
        }
    }

    /// The check could not run at all, so another round would tell no more.
    pub fn cannot_check(&mut self) {
        if std::mem::take(&mut self.checking) {
            self.end(End::CheckFailed);
        }
    }

    pub fn phase(&self) -> &Phase {
        &self.phase
    }

    /// How many prompts Keebye tried to send on its own under this plan.
    pub fn attempts(&self) -> u32 {
        self.attempts
    }

    /// How many of them the terminal took.
    pub fn sent(&self) -> u32 {
        self.sent
    }

    /// How often the terminal took the prompt of the plan.
    pub fn repeats(&self) -> u32 {
        self.repeats
    }

    /// Those, and the ones that may have arrived or are on their way. They do
    /// not come again.
    pub fn repeats_gone(&self) -> u32 {
        self.repeats + self.unsure + u32::from(matches!(self.acting, Some(Acting::Repeat)))
    }

    /// The person does not want to wait for the reset any longer: the next
    /// looks close the menu of the limit and continue. `false` when nothing
    /// waits.
    pub fn continue_now(&mut self) -> bool {
        let waits = matches!(self.phase, Phase::Waiting { .. });
        let Some(wait) = self.wait.as_mut().filter(|_| waits) else {
            return false;
        };
        wait.now = true;
        self.forget_limits();
        true
    }

    /// Whether it still has to be [told](Autonomy::told) about its last act.
    pub fn is_acting(&self) -> bool {
        self.acting.is_some()
    }

    /// Whether a prompt that counts towards the limits is on its way.
    pub fn is_prompting(&self) -> bool {
        matches!(self.acting, Some(Acting::Repeat | Acting::Prompt))
    }

    /// What became of its last act. One that failed is never tried again by
    /// itself: the agent may have received a part of it, and a terminal that
    /// refused it once needs a look of the person.
    pub fn told(&mut self, outcome: Outcome) {
        let counts = self.is_prompting();
        let Some(act) = self.acting.take() else {
            return;
        };
        let before = self.before.take();
        if let (Outcome::HeldBack, Some(before)) = (outcome, before) {
            // It never happened. The plan can be another one by now.
            let plan = std::mem::replace(self, *before).plan;
            if plan != self.plan {
                self.set_plan(plan);
            }
            return;
        }
        if let Some(work) = self
            .work
            .as_mut()
            .filter(|_| counts && outcome != Outcome::Unsent)
        {
            work.sent();
        }
        if outcome == Outcome::Written {
            self.sent += u32::from(act != Acting::Key);
            self.repeats += u32::from(act == Acting::Repeat);
            return;
        }
        let maybe = act == Acting::Repeat && outcome == Outcome::Uncertain;
        self.unsure += u32::from(maybe);
        self.wait = None;
        self.asked = None;
        self.start_turn();
        if self.is_on() {
            self.phase = Phase::Stopped {
                reason: Stop::NotSent,
            };
        }
    }

    /// The program in the terminal ended.
    pub fn closed(&mut self) {
        self.acting = None;
        self.before = None;
        self.worked = None;
        self.phase = if self.is_on() {
            Phase::Stopped {
                reason: Stop::AgentClosed,
            }
        } else {
            Phase::Off
        };
    }

    /// Looks at the terminal and says what to do now. Call it about once a
    /// second; it answers `Nothing` nearly always.
    pub fn observe(&mut self, seen: &Seen) -> Act {
        // Nothing is known while something is on its way.
        if self.agent == Agent::Shell || self.is_acting() {
            return Act::Nothing;
        }
        let before = Box::new(self.clone());
        let act = self.decide(seen);
        self.before = self.is_acting().then_some(before);
        act
    }

    fn decide(&mut self, seen: &Seen) -> Act {
        self.pass_time(seen.now);
        // The agent wrote something after Keebye's last prompt.
        let wrote = self
            .asked
            .is_some_and(|at| self.time - at >= whole_seconds(seen.quiet_ms));
        let seen = &Seen {
            quiet_ms: seen.quiet_ms.max(self.still_ms(seen.screen)),
            ..*seen
        };
        let view = View::read(self.agent, seen);
        self.working = view.working;
        self.cleared = view.cleared;
        self.follow_person(seen);
        self.follow_work(seen, &view);
        self.unanswered = view.question || self.asks || view.interrupted;
        let old = |limit: &Limit| self.is_answered(limit) && !(limit.answers_continue && wrote);
        if !view.limit.as_ref().is_some_and(old) {
            self.answered = None;
        }
        if view.cleared {
            // Nothing is left to go on with, and nothing was asked yet.
            self.start_turn();
            self.prompted = false;
            self.wait = None;
            self.stopped_at = None;
        } else if !view.working && seen.quiet_ms >= REST_MS {
            self.remember_limit(view.limit.as_ref());
        }
        // Something that says "esc to interrupt" and stands still is not at work.
        let settled = if view.working { REST_MS } else { SETTLED_MS };
        let asks = view.question && seen.quiet_ms >= settled;
        if !self.is_on() {
            self.phase = if asks { Phase::NeedsYou } else { Phase::Off };
            return Act::Nothing;
        }
        let stopped = match self.phase {
            // Only the repeats are over.
            Phase::Stopped { reason } => reason != Stop::RepeatsDone,
            _ => false,
        };
        // The person got it to work again.
        if stopped && self.worked.is_none() {
            return Act::Nothing;
        }
        self.phase = self.phase_at_rest();
        let limit_menu = view.limit.as_ref().is_some_and(|limit| limit.menu);
        // Keebye's own Escape at the menu of the limit is no stop.
        let escaped = self.wait.as_ref().and_then(|wait| wait.escaped).is_some();
        let interrupted = view.interrupted && !escaped && seen.quiet_ms >= settled;
        if interrupted || asks && !(limit_menu && self.plan.keep_going) {
            self.phase = Phase::NeedsYou;
        } else if !view.working && seen.quiet_ms >= REST_MS {
            return self.at_rest(seen, &view);
        } else if view.working && whole_seconds(seen.quiet_ms) >= NO_REACTION {
            // Both agents count the seconds while they work, so an answer names
            // the sign, or the agent hangs.
            if self.has_more_to_do() || view.limit.is_some() {
                self.phase = Phase::NeedsYou;
            }
        }
        Act::Nothing
    }

    /// Whether autonomous mode is on.
    pub fn is_on(&self) -> bool {
        let wanted = self.plan.keep_going || self.plan.repeat.is_some() || self.work.is_some();
        self.agent != Agent::Shell && wanted
    }

    fn phase_at_rest(&self) -> Phase {
        match &self.wait {
            _ if !self.is_on() => Phase::Off,
            _ if self.held => Phase::NeedsYou,
            Some(wait) if self.plan.keep_going => Phase::Waiting { until: wait.until },
            Some(_) => Phase::NeedsYou,
            None if self.asked.is_some_and(|at| self.nothing_came(at)) => Phase::NeedsYou,
            None if self.left_open.is_some_and(|at| self.nothing_came(at)) => Phase::NeedsYou,
            None => Phase::Watching,
        }
    }

    fn pass_time(&mut self, now: i64) {
        let gap = now.saturating_sub(self.last_look.unwrap_or(now));
        self.last_look = Some(now);
        self.time = self.time.saturating_add(gap.max(0));
        if gap > SLEPT {
            self.woke = Some(self.time);
        }
        if gap < -AFTER_RESET {
            // The clock was wrong, so the reset time has to be read again.
            if let Some(wait) = &mut self.wait {
                wait.message.clear();
            }
            self.stopped_at = None;
        }
    }

    /// How long the screen has shown the same. Codex blinks its window title
    /// while it waits for the person, so output alone does not mean work.
    fn still_ms(&mut self, screen: &str) -> u64 {
        let shown = without_status(screen);
        if self.screen != shown {
            self.screen = shown.to_owned();
            self.screen_since = self.time;
            self.asks = asks(self.agent, screen);
        }
        self.still().saturating_mul(1000)
    }

    /// For how many seconds the agent had shown nothing new at the last look.
    pub fn still(&self) -> u64 {
        u64::try_from(self.time - self.screen_since).unwrap_or(0)
    }

    /// Seconds since a moment. The time asleep does not count: agents need a
    /// moment after waking as well.
    fn since(&self, moment: i64) -> i64 {
        self.time - moment.max(self.woke.unwrap_or(0))
    }

    /// What was sent at that moment has started no work.
    fn nothing_came(&self, sent: i64) -> bool {
        self.since(sent) >= NO_REACTION
    }

    fn follow_person(&mut self, seen: &Seen) {
        if seen.drafting || seen.sent {
            self.typed = Some(self.time);
        }
        self.held &= seen.drafting;
        if seen.sent {
            let worked = self.worked.is_some() || self.finished || self.sent_after_work.is_some();
            let open =
                worked && self.unanswered || self.asked.is_some() || self.left_open.is_some();
            self.start_turn();
            if let Some(work) = &mut self.work {
                work.person();
            }
            self.sent_after_work = (worked && !open).then_some(self.time);
            self.left_open = open.then_some(self.time);
            self.asked = None;
            self.forget_limits();
            self.sent_since = true;
            if let Some(wait) = &mut self.wait {
                // It may run into the next limit, with a menu of its own.
                wait.escaped = None;
            }
        }
    }

    fn follow_work(&mut self, seen: &Seen, view: &View) {
        // It may have come with the start of the program.
        self.prompted |= view.sent;
        let writes = self.prompted && !seen.drafting && view.limit.is_none();
        if seen.quiet_ms >= WRITING_MS {
            self.writing_since = None;
        } else if writes {
            self.writing_since.get_or_insert(self.time);
        }
        let writing = self
            .writing_since
            .is_some_and(|at| self.time - at >= WRITING);
        if view.working || writing {
            // Codex starts its tools before any prompt and says that this can
            // be interrupted.
            if self.prompted {
                let began = *self.worked.get_or_insert(self.time);
                self.finished = false;
                self.forget_check();
                self.progress |= self.time - began >= REAL_WORK;
            }
            self.sent_after_work = None;
            self.left_open = None;
            self.asked = None;
            self.wait = None;
            self.stopped_at = None;
            self.held = false;
        }
        if self.sent_after_work.is_some_and(|at| self.nothing_came(at)) {
            self.sent_after_work = None;
            self.worked = Some(self.time);
        }
    }

    fn forget_limits(&mut self) {
        self.continues = 0;
        self.limits = 0;
    }

    fn remember_limit(&mut self, limit: Option<&Limit>) {
        let old = |limit: &Limit| self.is_answered(limit) || self.is_known(limit);
        // The time was read when it was new: "3pm" can mean tomorrow by now.
        if let Some(limit) = limit.filter(|limit| limit.kind == LimitKind::Account && !old(limit)) {
            self.stopped_at = Some(limit.clone());
            self.sent_since = false;
        }
    }

    /// Whether this is the limit it stopped at. Below a prompt that was sent
    /// since then the same words are a new one, but a command like `! git
    /// status` leaves it where it stood.
    fn is_known(&self, limit: &Limit) -> bool {
        self.stopped_at.as_ref().is_some_and(|known| {
            // Its menu may have been closed.
            let [was, is] = [known, limit]
                .map(|limit| limit.place.trim_end_matches(LIMIT_MENU_TITLE).trim_end());
            known.message == limit.message && (!self.sent_since || same_place(was, is))
        })
    }

    fn at_rest(&mut self, seen: &Seen, view: &View) -> Act {
        let new = view.limit.as_ref().filter(|limit| !self.is_answered(limit));
        let above = self.stopped_at.as_ref().filter(|_| self.wait.is_none());
        let mut new = new.or(above).cloned();
        if let (Some(limit), Some(known)) = (&mut new, &self.stopped_at) {
            // "3am" was meant for the night it was said in.
            if self.is_known(limit) {
                limit.until = known.until.or(limit.until);
            }
        }
        match &new {
            Some(limit) if limit.kind == LimitKind::Pay => {
                return self.stop_at(Some(limit.place.clone()), Stop::AccountProblem);
            }
            Some(limit) if limit.kind == LimitKind::Account && !self.start_waiting(limit, seen) => {
                return self.stop_at(Some(limit.place.clone()), Stop::TooManyLimits);
            }
            // Something like the answer to `/usage` may stand below the limit
            // now. Only work ends the wait.
            _ => {}
        }
        self.phase = self.phase_at_rest();
        if self.wait.is_some() {
            return self.go_on(seen, view);
        }
        if new.is_some() {
            // One model has run out: another one can go on, so the person picks.
            self.phase = Phase::NeedsYou;
            return Act::Nothing;
        }
        if self.follow.is_some() {
            return self.follow_check(seen, view);
        }
        let stopped_early = view.limit.is_some() || view.wrapping_up;
        let done = self.worked.is_some() && seen.quiet_ms >= DONE_MS && !stopped_early;
        if done && seen.drafting && self.has_more_to_do() {
            self.hold();
        } else if done && self.may_send(seen) {
            if (self.asks || !view.prompt) && self.has_more_to_do() {
                // The next prompt would be read as the answer, or go into a
                // panel that was left open.
                self.phase = Phase::NeedsYou;
            } else if view.prompt {
                return self.finish(seen.now);
            }
        }
        Act::Nothing
    }

    fn is_answered(&self, limit: &Limit) -> bool {
        let answered = self.answered.as_ref();
        answered.is_some_and(|place| same_place(place, &limit.place))
    }

    /// Notes a limit, and says whether waiting for it still makes sense.
    fn start_waiting(&mut self, limit: &Limit, seen: &Seen) -> bool {
        // Keebye has continued after this time, and the limit was still there.
        let wrong = |until: &i64| self.limits > 0 && !self.progress && *until <= seen.now;
        let until = limit.until.filter(|until| !wrong(until));
        if let Some(wait) = &mut self.wait {
            if wait.message != limit.message {
                wait.until = until.or(wait.until);
                wait.message.clone_from(&limit.message);
            }
            wait.automatic = limit.automatic;
            wait.place.clone_from(&limit.place);
            return true;
        }
        self.limits = if self.progress { 1 } else { self.limits + 1 };
        let most = if until.is_some() {
            MOST_LIMITS
        } else {
            MOST_LIMITS_WITHOUT_TIME
        };
        if self.limits >= most || self.continues >= MOST_CONTINUES {
            return false;
        }
        self.asked = None;
        self.wait = Some(Wait {
            until,
            message: limit.message.clone(),
            place: limit.place.clone(),
            automatic: limit.automatic,
            since: self.time,
            escaped: None,
            now: false,
        });
        true
    }

    /// Sends what a check has led to.
    fn follow_check(&mut self, seen: &Seen, view: &View) -> Act {
        if seen.drafting {
            self.hold();
        } else if self.is_time_up(seen.now) {
            self.end(End::TimeUp);
        } else if self.may_send(seen) {
            if self.asks || !view.prompt {
                self.phase = Phase::NeedsYou;
                return Act::Nothing;
            }
            return match self.follow.take() {
                Some(Follow::Repair(prompt)) => self.say(Acting::Prompt, prompt),
                _ => self.repeat(),
            };
        }
        Act::Nothing
    }

    /// Continues when the limit has reset.
    fn go_on(&mut self, seen: &Seen, view: &View) -> Act {
        if self.is_time_up(seen.now) {
            self.end(End::TimeUp);
            return Act::Nothing;
        }
        let due = self
            .wait
            .as_ref()
            .is_some_and(|wait| self.is_due(wait, seen));
        if !self.plan.keep_going || !due {
            return Act::Nothing;
        }
        if !self.may_send(seen) {
            if seen.drafting {
                self.hold();
            }
            return Act::Nothing;
        }
        let Some(wait) = &mut self.wait else {
            return Act::Nothing;
        };
        let menu = view.limit.as_ref().is_some_and(|limit| limit.menu);
        if menu && wait.escaped.is_none() {
            wait.escaped = Some(self.time);
            self.acting = Some(Acting::Key);
            return Act::Press(ESCAPE);
        }
        if menu || !view.prompt {
            if wait.escaped.is_none_or(|at| self.time - at >= MENU_CLOSES) {
                self.phase = Phase::NeedsYou;
            }
            return Act::Nothing;
        }
        self.answered = self.wait.take().map(|wait| wait.place);
        self.continues += 1;
        self.say(Acting::Continue, CONTINUE.to_owned())
    }

    /// Only the person can say what becomes of their text.
    fn hold(&mut self) {
        self.held = true;
        self.phase = Phase::NeedsYou;
    }

    fn is_due(&self, wait: &Wait, seen: &Seen) -> bool {
        if wait.now {
            return true;
        }
        let patience = if wait.automatic {
            AFTER_ITS_OWN_RESET
        } else {
            AFTER_RESET
        };
        let pause = if self.limits > 1 { NEXT_TRY } else { FIRST_TRY };
        let reset = match wait.until {
            Some(until) => seen.now >= until.saturating_add(patience),
            None => self.time - wait.since >= pause,
        };
        let still = seen.quiet_ms / 1000 >= AFTER_ITS_OWN_RESET.unsigned_abs();
        reset && self.since(wait.since) >= patience.min(pause) && (still || !wait.automatic)
    }

    fn may_send(&self, seen: &Seen) -> bool {
        let typed = self.typed.is_some_and(|at| self.time - at < AFTER_TYPING);
        let woke = self.woke.is_some_and(|at| self.time - at < AFTER_RESET);
        !seen.drafting && !typed && !woke
    }

    fn repeats_left(&self) -> bool {
        let repeat = self.plan.repeat.as_ref();
        repeat.is_some_and(|repeat| self.repeats_gone() < repeat.times.min(MOST_REPEATS))
    }

    /// Whether something of the plan follows once the agent has finished.
    fn has_more_to_do(&self) -> bool {
        self.repeats_left() || self.work.as_ref().is_some_and(Work::checks)
    }

    fn is_time_up(&self, now: i64) -> bool {
        self.work.as_ref().is_some_and(|work| work.time_up(now))
    }

    fn finish(&mut self, now: i64) -> Act {
        self.forget_limits();
        self.worked = None;
        self.finished = true;
        let more = self.repeats_left();
        let after = self.work.as_mut().map(|work| work.round(now, more));
        match after {
            Some(After::Check) => {
                self.checking = true;
                Act::Check
            }
            Some(After::Stop(end)) => {
                self.end(end);
                Act::Nothing
            }
            _ => self.repeat(),
        }
    }

    /// The next prompt of the plan, if there is one.
    fn repeat(&mut self) -> Act {
        let Some(repeat) = &self.plan.repeat else {
            return Act::Nothing;
        };
        if !self.repeats_left() {
            self.plan.repeat = None;
            self.phase = Phase::Stopped {
                reason: Stop::RepeatsDone,
            };
            return Act::Nothing;
        }
        let prompt = repeat.prompt.clone();
        self.say(Acting::Repeat, prompt)
    }

    /// Nothing more is sent, until the person gets the agent to work again.
    fn end(&mut self, end: End) {
        let reason = match end {
            End::Checked => {
                // The repeats are over, as they are without a check.
                self.plan.repeat = None;
                return;
            }
            End::TimeUp => Stop::TimeUp,
            End::RoundsDone => Stop::RoundsDone,
            End::CheckFailed => Stop::CheckFailed,
        };
        let (finished, checked) = (self.finished, self.checked);
        let place = self.wait.take().map(|wait| wait.place);
        self.stop_at(place, reason);
        (self.finished, self.checked) = (finished, checked);
    }

    /// What was checked is no longer what is there.
    fn forget_check(&mut self) {
        self.checking = false;
        self.checked = false;
        self.follow = None;
    }

    fn say(&mut self, act: Acting, text: String) -> Act {
        self.attempts += 1;
        self.acting = Some(act);
        self.start_turn();
        self.stopped_at = None;
        self.asked = Some(self.time);
        self.phase = Phase::Watching;
        Act::Say(text)
    }

    /// A prompt was sent: what the agent did before no longer counts.
    fn start_turn(&mut self) {
        self.prompted = true;
        self.writing_since = None;
        self.worked = None;
        self.finished = false;
        self.sent_after_work = None;
        self.left_open = None;
        self.progress = false;
        self.forget_check();
    }

    /// Until the person gets the agent to work again.
    fn stop_at(&mut self, limit: Option<String>, reason: Stop) -> Act {
        self.wait = None;
        self.worked = None;
        self.finished = false;
        self.sent_after_work = None;
        self.left_open = None;
        self.forget_check();
        // The message may stay on the screen, above what comes next.
        self.answered = limit.or(self.answered.take());
        self.phase = Phase::Stopped { reason };
        Act::Nothing
    }
}

/// What an agent's message says ran out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LimitKind {
    /// The account's usage. It comes back at the reset time.
    Account,
    /// One model only. The account still works.
    Model,
    /// Money or credits. Waiting does not help.
    Pay,
}

const MODELS: [&str; 4] = ["opus", "sonnet", "haiku", "fable"];

const ACCOUNT_LIMITS: [&str; 12] = [
    "you've hit your limit",
    "you've hit your usage limit",
    "you've hit your 5-hour limit",
    "you've hit your session limit",
    "you've hit your weekly limit",
    "you've reached your usage limit",
    "usage limit reached",
    "5-hour limit reached",
    "session limit reached",
    "weekly limit reached",
    "new messages wait for your usage limit to reset",
    "/upgrade to increase your usage limit",
];

const PAY_LIMITS: [&str; 10] = [
    "spend limit",
    "out of extra usage",
    "out of usage credits",
    "out of credits",
    "monthly limit",
    "monthly usage limit",
    "credit balance is too low",
    "shared budget",
    "individual usage limit",
    "usage credit limit",
];

/// The limit a message names. Only for text that is known to be the agent's
/// own report, such as the text of an error result: a sentence that merely
/// mentions a limit looks the same.
pub fn limit_in(text: &str) -> Option<LimitKind> {
    let text = plain(text);
    if text.contains("usage limit reached · wrapping up") {
        return None;
    }
    let rest = without_model_limits(&text);
    let names = |limits: &[&str]| limits.iter().any(|limit| rest.contains(limit));
    if names(&ACCOUNT_LIMITS) || has_limit_menu(&rest) {
        Some(LimitKind::Account)
    } else if rest != text {
        Some(LimitKind::Model)
    } else if names(&PAY_LIMITS) {
        Some(LimitKind::Pay)
    } else {
        None
    }
}

/// "Weekly limit reached" is about the account, "Opus weekly limit reached"
/// is not, so the second kind has to go before anyone looks for the first.
fn without_model_limits(text: &str) -> String {
    let mut text = text.to_owned();
    for model in MODELS {
        for phrase in [
            format!("you've hit your {model} limit"),
            format!("you've reached your {model} limit"),
            format!("{model} limit reached"),
            format!("{model} weekly limit reached"),
        ] {
            text = text.replace(&phrase, "");
        }
    }
    const FROM: &str = "usage limit for ";
    const TO: &str = "switch to another model";
    if let Some((before, after)) = text.split_once(FROM) {
        if let Some((name, after)) = after.split_once(TO) {
            if name.chars().count() <= 60 {
                return format!("{before}{after}");
            }
        }
    }
    text
}

const LIMIT_MENU_TITLE: &str = "what do you want to do?";

/// The menu Claude Code opens at the limit. It can be the only sign of it.
fn has_limit_menu(text: &str) -> bool {
    text.split(LIMIT_MENU_TITLE).skip(1).any(|after| {
        let options: String = after.chars().take(240).collect();
        let options = options.split('?').next().unwrap_or_default();
        options.contains("wait for limit to reset") || options.contains("continue automatically")
    })
}

/// One line in lower case, without escape sequences and with one spelling for
/// the quotes and dots that differ between versions of the agents.
fn plain(text: &str) -> String {
    let mut line = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => skip_escape(&mut chars),
            '’' => line.push('\''),
            '∙' | '•' => line.push('·'),
            _ if c.is_ascii() => line.push(c.to_ascii_lowercase()),
            _ => line.extend(c.to_lowercase()),
        }
    }
    line.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn skip_escape(chars: &mut std::str::Chars) {
    match chars.next() {
        Some('[') => {
            chars.find(|c| ('@'..='~').contains(c));
        }
        Some(']') => {
            if chars.find(|c| matches!(c, '\x07' | '\x1b')) == Some('\x1b') {
                chars.next();
            }
        }
        Some(' '..='/') => {
            chars.next();
        }
        _ => {}
    }
}

const HOUR: i64 = 3600;
const DAY: i64 = 24 * HOUR;
/// The last second of the year 9999, so that no sum below can overflow.
const LAST_SECOND: i64 = 253_402_300_799;

/// When the limit in a message resets, in unix seconds. Agents print the
/// local time, so a zone in brackets is ignored. The answer lies in the past
/// when the time on the screen has just gone by.
pub fn reset_in(text: &str, now: i64, utc_offset: i32) -> Option<i64> {
    let now = now.clamp(0, LAST_SECOND);
    let offset = i64::from(utc_offset).clamp(-DAY, DAY);
    let text = plain(text);
    if let Some(at) = unix_time(&text) {
        return Some(at);
    }
    let words: Vec<&str> = text
        .split([' ', ',', '('])
        .filter(|word| !word.is_empty())
        .collect();
    let named: Vec<&[&str]> = (0..words.len())
        .filter_map(|i| after_cue(&words, i))
        .collect();
    let wait = named.iter().find_map(|words| duration(words));
    let time = || named.iter().find_map(|words| moment(words, now + offset));
    wait.map(|wait| now + wait)
        .or_else(|| time().map(|local| local - offset))
}

/// `usage limit reached|1730000000`
fn unix_time(text: &str) -> Option<i64> {
    let (_, after) = text.split_once("limit reached|")?;
    let digits = after.split(|c: char| !c.is_ascii_digit()).next()?;
    (digits.len() == 10).then(|| digits.parse().ok()).flatten()
}

/// The words after "resets", "automatically at" or "try again at".
fn after_cue<'a>(words: &'a [&'a str], at: usize) -> Option<&'a [&'a str]> {
    let rest = &words[at + 1..];
    let next = rest.first().copied().unwrap_or_default();
    match words[at] {
        "reset" | "resets" => {}
        "automatically" if next == "at" || next == "in" => {}
        "again" if at > 0 && words[at - 1] == "try" && (next == "at" || next == "in") => {}
        _ => return None,
    }
    Some(if next == "at" { &rest[1..] } else { rest })
}

/// `in 1d 2h 30m`, also with the units written out.
fn duration(words: &[&str]) -> Option<i64> {
    let mut words = words.strip_prefix(&["in"])?.iter().copied();
    let mut total = 0;
    while let Some(word) = words.next() {
        let word = word.trim_end_matches(['.', ')']);
        let digits = word.len() - word.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let (count, unit) = word.split_at(digits);
        let unit = if unit.is_empty() {
            words.next().unwrap_or_default()
        } else {
            unit
        };
        let seconds = match unit.trim_end_matches(['.', ')']) {
            "d" | "day" | "days" => DAY,
            "h" | "hr" | "hrs" | "hour" | "hours" => HOUR,
            "m" | "min" | "mins" | "minute" | "minutes" => 60,
            _ => break,
        };
        // Four digits are plenty; more is not a waiting time.
        let Some(count) = count.parse::<i64>().ok().filter(|count| *count <= 9999) else {
            break;
        };
        total += count * seconds;
    }
    (total > 0).then_some(total)
}

const WEEKDAYS: [&str; 7] = [
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
];
const MONTHS: [&str; 12] = [
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];

/// Where a name stands in the list, written out or cut to three letters or more.
fn named(word: &str, names: &[&str]) -> Option<i64> {
    let index = names
        .iter()
        .position(|name| word.len() >= 3 && name.starts_with(word))?;
    i64::try_from(index).ok()
}

/// `3pm`, `Mon 9am`, `1 Nov`, `Dec 24th, 2026 3:14 PM` as local seconds.
fn moment(words: &[&str], local: i64) -> Option<i64> {
    let (mut weekday, mut month, mut day, mut year, mut time) = (None, None, None, None, None);
    for (i, raw) in words.iter().enumerate() {
        let word = raw.trim_end_matches(['.', ';', ')']);
        if let Some(clock) = clock_time(word, words.get(i + 1).copied().unwrap_or_default()) {
            time = Some(clock);
            break;
        } else if let Some(found) = named(word, &WEEKDAYS) {
            weekday = Some(found);
        } else if let Some(found) = named(word, &MONTHS) {
            month = Some(found + 1);
        } else if let Some(number) = day_or_year(word) {
            if number > 31 {
                year = Some(number);
            } else {
                day = Some(number);
            }
        } else if word != "at" {
            break;
        }
        if word != *raw {
            break;
        }
    }
    let today = local.div_euclid(DAY);
    let midnight = time.unwrap_or(0);
    match (month, day) {
        (Some(month), Some(day)) => Some(on_date(year, month, day, local) * DAY + midnight),
        (None, None) => match weekday {
            Some(weekday) => {
                // 1 January 1970 was a Thursday.
                let ahead = (weekday - (today + 3)).rem_euclid(7);
                let at = (today + ahead) * DAY + midnight;
                Some(if at <= local { at + 7 * DAY } else { at })
            }
            None => Some(next_time(local, time?)),
        },
        _ => None,
    }
}

/// The next such time of day. One that is almost a day away has just gone by.
/// Agents leave out the day for up to 24 hours, so 11 PM can be 22 hours ahead.
fn next_time(local: i64, time: i64) -> i64 {
    let today = local.div_euclid(DAY) * DAY + time;
    let next = if today <= local { today + DAY } else { today };
    if next - local > 23 * HOUR {
        next - DAY
    } else {
        next
    }
}

/// Seconds since midnight for `3pm`, `3:45 pm` and `15:45`.
fn clock_time(word: &str, next: &str) -> Option<i64> {
    let half = |text: &str| match text.trim_end_matches(['.', ';', ')']) {
        "am" => Some(0),
        "pm" => Some(12),
        _ => None,
    };
    let digits = word.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    let after = &word[digits.len()..];
    let half = if after.is_empty() {
        half(next)
    } else {
        Some(half(after)?)
    };
    let (hour, minute) = match digits.split_once(':') {
        Some((hour, minute)) if minute.len() == 2 => (hour, minute.parse::<i64>().ok()?),
        Some(_) => return None,
        None if half.is_none() => return None,
        None => (digits, 0),
    };
    let hour: i64 = hour.parse().ok()?;
    let hour = match half {
        Some(half) if (1..=12).contains(&hour) => hour % 12 + half,
        None if (0..24).contains(&hour) => hour,
        _ => return None,
    };
    (0..60)
        .contains(&minute)
        .then_some(hour * HOUR + minute * 60)
}

/// `24`, `24th` or `2026`.
fn day_or_year(word: &str) -> Option<i64> {
    let digits = ["st", "nd", "rd", "th"]
        .iter()
        .find_map(|end| word.strip_suffix(end))
        .unwrap_or(word);
    let number = digits.parse().ok()?;
    matches!(number, 1..=31 | 1970..=9998).then_some(number)
}

/// The day number of a date. Without a year it is the next such date, or
/// yesterday's, which has only just passed.
fn on_date(year: Option<i64>, month: i64, day: i64, local: i64) -> i64 {
    if let Some(year) = year {
        return day_number(year, month, day);
    }
    let yesterday = local.div_euclid(DAY) - 1;
    let about_now = 1970 + yesterday * 400 / 146_097;
    let mut dates = (about_now - 1..).map(|year| day_number(year, month, day));
    dates.find(|date| *date >= yesterday).unwrap_or(yesterday)
}

/// Days from 1 January 1970 to a date of the Gregorian calendar.
fn day_number(year: i64, month: i64, day: i64) -> i64 {
    // Counting from March puts the leap day at the end of the year.
    let (year, month) = if month > 2 {
        (year, month - 3)
    } else {
        (year - 1, month + 9)
    };
    let leap_days = year.div_euclid(4) - year.div_euclid(100) + year.div_euclid(400);
    year * 365 + leap_days + (month * 153 + 2) / 5 + day - 1 - 719_468
}

/// Rows at the end of the screen that count. Older ones are history.
const RECENT_ROWS: usize = 14;

/// Shown by both agents while they work.
const WORKING: [&str; 3] = [
    "esc to interrupt",
    "enter to interrupt",
    "ctrl+c to interrupt",
];

/// Hints under a menu that waits for an answer.
const MENU_HINTS: [&str; 21] = [
    "enter to confirm",
    "enter to select",
    "enter to continue",
    "enter to submit",
    "esc to cancel",
    "esc to go back",
    "esc to exit",
    "tab to amend",
    "/↓ to navigate",
    "↑↓ to navigate",
    "/→ to navigate",
    "arrow keys to navigate",
    // Codex 0.179
    "enter confirm",
    "enter select",
    "enter continue",
    "esc skip",
    "esc dismiss",
    "esc close",
    "esc back",
    "esc cancel",
    "esc to close",
];

/// Questions of both agents that can stand without a menu.
const QUESTIONS: [&str; 10] = [
    "do you want to proceed?",
    "do you want to make this edit",
    "do you want to create",
    "do you trust the",
    "would you like to run the following command?",
    "would you like to make the following edits?",
    "would you like to grant these permissions?",
    "allow command?",
    "(y/n)",
    "[y/n]",
];

/// What the agents call themselves above a new conversation.
const NAMES: [&str; 2] = ["claude code v", "openai codex (v"];

/// What both agents print when the person stops them.
const INTERRUPTIONS: [&str; 2] = ["interrupted ·", "conversation interrupted"];

/// A row of the screen without its frame, marks and spaces.
struct Row {
    /// In lower case, see [`plain`].
    text: String,
    /// As it was written, for the check whether it asks something. A row of a
    /// table starts with `|`.
    words: String,
    /// Where they begin.
    column: usize,
    /// `>`, `❯`, `›` or `»` in front: the prompt, a sent prompt or a chosen
    /// option.
    pointer: bool,
    /// Not at the left edge.
    indented: bool,
    /// Something the agent said or did starts here.
    entry: bool,
    /// Another mark in front, such as the corner before a result.
    marked: bool,
    /// That corner of the one agent, or of the other: `⎿` or `└`.
    corner: Option<char>,
    /// The mark is that of a notice, which can come before anything is said.
    notice: bool,
    /// Nothing but space or a line above.
    apart: bool,
    /// Inside a box, or right under a line.
    framed: bool,
}

fn whole_seconds(ms: u64) -> i64 {
    i64::try_from(ms / 1000).unwrap_or(i64::MAX)
}

fn rows_of(screen: &str) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut apart = true;
    let mut framed = false;
    for line in screen.lines() {
        let side = |c: char| c.is_whitespace() || matches!(c, '│' | '┃');
        let drawn = |c: char| matches!(c, '─'..='╿' | '▀'..='▟');
        let inside = line.trim_matches(side);
        if inside.chars().all(|c| drawn(c) || c.is_whitespace()) {
            apart = true;
            framed = !inside.is_empty();
            continue;
        }
        let indent = line.chars().take_while(|c| side(*c)).count();
        let mut chars = inside.chars();
        let first = chars.next().unwrap_or_default();
        let alone = chars.next().is_none_or(char::is_whitespace);
        // Further in, `»` ends a quote.
        let codex = first == '»' && indent == 0;
        let pointer = alone && (codex || matches!(first, '>' | '❯' | '›'));
        let mark = |c: char| c.is_whitespace() || "⎿└●⏺•■⚠✻✳✶✢✽·∙".contains(c);
        let text = if pointer {
            &inside[first.len_utf8()..]
        } else {
            inside.trim_start_matches(mark)
        };
        let boxed = line.trim_start().starts_with(['│', '┃']);
        let list = match first {
            _ if boxed => "| ",
            '•' if indent > 0 => "• ",
            _ => "",
        };
        rows.push(Row {
            text: plain(text),
            words: format!("{list}{}", text.replace(drawn, " ")),
            column: indent + inside.chars().count() - text.chars().count(),
            pointer,
            indented: line.starts_with(char::is_whitespace),
            entry: alone && indent <= 2 && matches!(first, '●' | '⏺' | '•'),
            marked: !pointer && text.len() < inside.len(),
            corner: Some(first).filter(|first| matches!(first, '⎿' | '└')),
            notice: first == '⚠',
            apart,
            framed: framed || boxed,
        });
        apart = false;
        framed = false;
    }
    if let Some(survey) = survey_in(&rows) {
        rows.drain(survey);
    }
    rows
}

/// More rows than this below the input line are no status.
const STATUS_ROWS: usize = 4;

/// The screen down to the lower edge of the input line, where an agent shows
/// its work. The person can put a clock into the status below, and that is no
/// work. Without both edges, or with something else below, all of it counts.
pub(crate) fn without_status(screen: &str) -> &str {
    let edge = |row: &str| {
        let row = row.trim_start_matches(['╭', '╰', '┌', '└']);
        row.starts_with("──") || row.starts_with("━━")
    };
    let lines: Vec<&str> = screen.split_inclusive('\n').collect();
    let mut edges = (0..lines.len()).rev().filter(|at| edge(lines[*at]));
    let (Some(lower), Some(upper)) = (edges.next(), edges.next()) else {
        return screen;
    };
    let input = rows_of(&lines[upper + 1..lower].concat());
    let below = rows_of(&lines[lower + 1..].concat());
    // The helpers of an agent can stand there, each with how long it works.
    let helper = |row: &Row| row.text.starts_with(['○', '◯']) || counts_seconds(&row.text);
    let other = |row: &Row| row.pointer || row.marked || helper(row);
    if !input.first().is_some_and(|row| row.pointer)
        || below.len() > STATUS_ROWS
        || below.iter().any(other)
    {
        return screen;
    }
    let shown = lines[..=lower].iter().map(|line| line.len()).sum();
    &screen[..shown]
}

/// `2m 13s`
fn counts_seconds(text: &str) -> bool {
    let words = text.split(|c: char| !c.is_alphanumeric());
    let mut numbers = words.filter_map(|word| word.strip_suffix('s'));
    numbers.any(|number| !number.is_empty() && number.chars().all(|c| c.is_ascii_digit()))
}

/// Where Claude Code asks how it is doing, if that is the last thing on the
/// screen. Nobody has to answer, and what the agent said stands above it.
fn survey_in(rows: &[Row]) -> Option<std::ops::Range<usize>> {
    let start = rows.iter().rposition(|row| row.entry)?;
    let more = rows[start + 1..].iter();
    let more = more.take_while(|row| !(row.pointer || row.marked || row.apart));
    let end = start + 1 + more.count();
    let asked = joined(&rows[start..end], " ");
    let (question, options) = asked.split_once("? (optional)")?;
    // The agent can end a question of its own like this.
    let of_claude = question.starts_with("how ") && question.contains(" claude ");
    let options = options.trim_start();
    // `1: Bad    2: Fine`
    let survey = options.is_empty() || options.starts_with(|c: char| c.is_ascii_digit());
    (of_claude && survey).then_some(start..end)
}

fn joined<'a>(rows: impl IntoIterator<Item = &'a Row>, separator: &str) -> String {
    let texts: Vec<&str> = rows.into_iter().map(|row| row.text.as_str()).collect();
    texts.join(separator)
}

/// `1. Yes`
fn is_option(text: &str) -> bool {
    let rest = text.trim_start_matches(|c: char| c.is_ascii_digit());
    rest.len() < text.len() && (rest.starts_with(". ") || rest.starts_with(") "))
}

/// A limit message found where the agent reports its own state.
#[derive(Clone, Debug)]
struct Limit {
    kind: LimitKind,
    until: Option<i64>,
    /// The message itself.
    message: String,
    /// The message with the text above it, to tell a new one from an old one
    /// with the same words.
    place: String,
    /// The agent says that it continues by itself.
    automatic: bool,
    /// The menu of the limit is open.
    menu: bool,
    /// It stands right under Keebye's own continue text. After some rounds
    /// such a screen looks the same each time.
    answers_continue: bool,
}

/// What the screen shows.
struct View {
    working: bool,
    /// A menu or a question is open, also the menu of the limit.
    question: bool,
    /// The person stopped the agent and has not said what to do instead.
    interrupted: bool,
    /// The agent waits at its prompt.
    prompt: bool,
    /// A prompt that was sent is still to be seen.
    sent: bool,
    limit: Option<Limit>,
    /// The agent is ending its work before a limit.
    wrapping_up: bool,
    /// The last thing the person did was to begin a new conversation.
    cleared: bool,
}

impl View {
    fn read(agent: Agent, seen: &Seen) -> Self {
        let rows = rows_of(seen.screen);
        let all = joined(&rows, " ");
        let start = start_of_last_part(&rows);
        let part = &rows[start..];
        let limit = find_limit(&rows, start, seen);
        let question = is_question(part);
        let fresh = limit.is_none() && seen.quiet_ms >= REST_MS && begins_anew(agent, &rows);
        Self {
            working: WORKING.iter().any(|sign| all.contains(sign)),
            prompt: !question && prompt_at(agent, part).is_some(),
            sent: !question && last_sent(agent, &rows).is_some(),
            cleared: last_sent(agent, &rows)
                .is_some_and(|text| ["/clear", "/new"].contains(&text.trim()))
                || fresh,
            question,
            interrupted: part
                .iter()
                .any(|row| INTERRUPTIONS.iter().any(|text| row.text.starts_with(text))),
            limit,
            wrapping_up: part
                .iter()
                .any(|row| row.text.contains("reached · wrapping up")),
        }
    }
}

/// A usage limit that the agent reports on its screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AtLimit {
    /// Unix seconds, `None` when the screen names no time.
    pub until: Option<i64>,
    /// The agent says that it continues by itself.
    pub automatic: bool,
}

/// What the screen of an agent tells about its work, for whoever only wants to
/// know and does nothing in the terminal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Signs {
    /// It says how to interrupt it.
    pub working: bool,
    /// It waits at its input line.
    pub prompt: bool,
    /// A menu or a question of the program itself is open.
    pub menu: bool,
    /// Its last words above the input line ask something.
    pub asks: bool,
    /// A prompt that was sent is still to be seen.
    pub sent: bool,
    /// The person began a new conversation.
    pub cleared: bool,
    /// The person stopped it and has not said what to do instead.
    pub interrupted: bool,
    pub limit: Option<AtLimit>,
}

impl Signs {
    pub fn read(agent: Agent, seen: &Seen) -> Self {
        if agent == Agent::Shell {
            return Self::default();
        }
        let view = View::read(agent, seen);
        Self {
            working: view.working,
            prompt: view.prompt,
            menu: view.question,
            asks: view.prompt && asks(agent, seen.screen),
            sent: view.sent,
            cleared: view.cleared,
            interrupted: view.interrupted,
            limit: view.limit.map(|limit| AtLimit {
                until: limit.until,
                automatic: limit.automatic,
            }),
        }
    }
}

fn start_of_last_part(rows: &[Row]) -> usize {
    let recent = rows.len().saturating_sub(RECENT_ROWS);
    recent + last_part(&rows[recent..])
}

/// Where the last thing said begins: what stands above it is over. A prompt
/// with another one below it has been sent.
fn last_part(rows: &[Row]) -> usize {
    let entry = rows.iter().rposition(|row| row.entry);
    let pointers = rows.iter().enumerate().rev().filter(|(_, row)| row.pointer);
    let sent = pointers.map(|(i, _)| i).nth(1);
    entry.max(sent).unwrap_or(0)
}

/// The prompt to write into, if the last one on the screen is that and not
/// one that was sent. It may hold a grey suggestion.
fn prompt_at(agent: Agent, rows: &[Row]) -> Option<usize> {
    // Codex draws it at the left edge, and indents a further row of the text.
    let inside = |row: &Row| agent == Agent::Codex && row.indented;
    let at = rows.iter().rposition(|row| row.pointer && !inside(row))?;
    // Codex draws no line around it, but only a gap and its status stand below.
    // Right below the chosen option of a menu stands the next one.
    let below = &rows[at + 1..];
    let alone = below.first().is_none_or(|row| row.apart);
    let last = agent == Agent::Codex && alone && ends_with_status(below);
    (rows[at].text.is_empty() || rows[at].framed || last).then_some(at)
}

/// Whether `screen` starts with the input line of Codex, and not with a sent
/// prompt or the chosen option of a menu.
pub fn starts_with_codex_input(screen: &str) -> bool {
    let rows = rows_of(screen);
    rows.first().is_some_and(|row| row.pointer) && ends_with_status(&rows[1..])
}

/// Whether nothing but the rest of the text, a gap and the status of Codex
/// stands below the first row of its input line. A narrow pane breaks the
/// status into several rows, and its parts stay apart by a dot. A panel that
/// takes the keys can look much the same, so in doubt it is no status.
fn ends_with_status(below: &[Row]) -> bool {
    let Some(gap) = below.iter().position(|row| row.apart) else {
        return below.is_empty();
    };
    let (text, status) = below.split_at(gap);
    let whole = !status[1..].iter().any(|row| row.apart);
    let said = |row: &Row| row.entry || row.marked && !row.notice;
    let said = text.iter().any(said) || said(&status[0]);
    let words = joined(status, " ");
    let menu = MENU_HINTS.iter().any(|hint| words.contains(hint));
    whole && !said && !menu && (status.len() <= 2 || words.contains(" · "))
}

/// Whether the agent's last words ask something, above a prompt to write into.
fn asks(agent: Agent, screen: &str) -> bool {
    let rows = rows_of(screen);
    let start = start_of_last_part(&rows);
    prompt_at(agent, &rows[start..])
        .is_some_and(|at| asks_for_input(&last_words(&rows[..start + at])))
}

/// The question that is open on the screen, in the program's own words: above
/// the options of a menu, or at the end of what the agent said last.
pub fn open_question(agent: Agent, screen: &str) -> Option<String> {
    let rows = rows_of(screen);
    let start = start_of_last_part(&rows);
    let part = &rows[start..];
    if agent == Agent::Shell {
        return None;
    }
    if !is_question(part) {
        let at = prompt_at(agent, part)?;
        return last_question(&last_words(&rows[..start + at]));
    }
    let options = part.iter().position(|row| is_option(&row.text));
    let above = &part[..options.unwrap_or(part.len())];
    let mut text = String::new();
    for row in above {
        text.push(if row.apart || row.marked { '\n' } else { ' ' });
        text.push_str(&row.words);
    }
    last_question(&text)
}

/// With this many rows below it, a paragraph of one row can be the title of a
/// report.
const TITLE_ROWS: usize = 8;

/// What the agent said last, as it may have written it: the pane has broken
/// its paragraphs and lists into rows.
fn last_words(rows: &[Row]) -> String {
    // Further in, the same marks belong to a list or a quote.
    let begins =
        |row: &Row| row.entry && !row.words.starts_with('•') || row.pointer && !row.indented;
    let mut said = &rows[rows.iter().rposition(begins).unwrap_or(0)..];
    if said.first().is_some_and(|row| row.pointer) {
        // The person said that.
        let more = said[1..].iter();
        let more = more.take_while(|row| !row.apart && !row.marked).count();
        said = &said[1 + more..];
    }
    let edge = said.iter().map(|row| row.column).min().unwrap_or(0);
    let alone = |i: usize| {
        let next = said.get(i + 1).is_some_and(|next| next.apart);
        said[i].apart && next && !marks_list(&said[i].words)
    };
    // Looks like a title, and not like a sentence or a command.
    let title = |i: usize| {
        let words = said[i].words.trim_end();
        alone(i)
            && !said[i].marked
            && words.starts_with(char::is_uppercase)
            && !words.ends_with(['.', ':', ',', ';', '!'])
    };
    let mut text = String::new();
    for (i, row) in said.iter().enumerate() {
        let item = marks_list(&row.words);
        if row.apart || row.marked || item {
            text.push_str(if row.apart { "\n\n" } else { "\n" });
            text.push_str(&" ".repeat(row.column - edge));
            // The screen shows a title without its marks. A question is only one
            // if the report has another below it. Nobody asks what changed.
            let report = || row.text.starts_with("what changed") || (i + 1..said.len()).any(title);
            if i + TITLE_ROWS < said.len() && alone(i) && report() {
                text.push_str("# ");
            }
        } else {
            text.push(' ');
        }
        text.push_str(&row.words);
    }
    text
}

fn last_sent(agent: Agent, rows: &[Row]) -> Option<&str> {
    let open = prompt_at(agent, rows);
    let sent = |i: usize, row: &Row| row.pointer && Some(i) != open && !is_option(&row.text);
    let mut rows = rows.iter().enumerate().rev();
    let (_, row) = rows.find(|(i, row)| sent(*i, row))?;
    Some(&row.text)
}

/// Whether the agent has cleared the screen, drawn its name and waits, with
/// nothing said below.
fn begins_anew(agent: Agent, rows: &[Row]) -> bool {
    let named = |row: &Row| NAMES.iter().any(|name| row.text.contains(name));
    let Some(open) = prompt_at(agent, rows).filter(|_| named(&rows[0])) else {
        return false;
    };
    // The card that an older Codex draws for `/status` names it as well.
    let card = |row: &Row| row.text.starts_with("session:");
    let mark = |row: &Row| row.marked && !row.notice;
    let said = |row: &Row| row.pointer || row.entry || mark(row) || card(row);
    !rows[..open].iter().any(said)
}

fn is_question(part: &[Row]) -> bool {
    let pointer = part.iter().rposition(|row| row.pointer);
    let options = part.iter().filter(|row| is_option(&row.text)).count();
    if pointer.is_some_and(|i| is_option(&part[i].text)) && options > 1 {
        return true;
    }
    let end = joined(&part[pointer.unwrap_or(0)..], " ");
    // An agent that waits for the reset by itself can be stopped with Escape.
    let waits = end.contains("automatically");
    let hint = |hint: &&str| end.contains(*hint) && !(waits && **hint == *"esc to cancel");
    MENU_HINTS.iter().any(hint) || QUESTIONS.iter().any(|text| end.contains(text))
}

fn find_limit(rows: &[Row], start: usize, seen: &Seen) -> Option<Limit> {
    let part = &rows[start..];
    let messages = (0..part.len()).filter_map(|i| {
        let message = message_at(rows, start + i)?;
        Some((i, limit_in(&message)?, message))
    });
    let menu = part.iter().any(|row| row.pointer && is_option(&row.text));
    let menu = part
        .iter()
        .position(|row| row.text.starts_with(LIMIT_MENU_TITLE))
        .filter(|i| menu && has_limit_menu(&joined(&part[*i..], " ")))
        .map(|i| (i, LimitKind::Account, part[i].text.clone()));
    let is_menu = menu.is_some();
    let found: Vec<_> = messages.chain(menu).collect();
    let rank = |kind: LimitKind| match kind {
        LimitKind::Account => 0,
        LimitKind::Pay => 1,
        LimitKind::Model => 2,
    };
    let (_, kind, message) = found.iter().min_by_key(|(_, kind, _)| rank(*kind))?.clone();
    let (first, last) = (found.first()?.0, found.last()?.0);
    let after = part[first..]
        .iter()
        .filter(|row| !row.pointer || is_option(&row.text));
    let after = joined(after, " ");
    let above = joined(&rows[..=start + last], " ");
    let skip = above.chars().count().saturating_sub(PLACE_CHARS);
    Some(Limit {
        kind,
        // The message was printed before the screen came to rest. A time in it
        // counts from then, however late this look is.
        until: reset_in(
            &after,
            seen.now.saturating_sub(whole_seconds(seen.quiet_ms)),
            seen.utc_offset,
        ),
        message,
        place: above.chars().skip(skip).collect(),
        automatic: ["continuing automatically", "set to continue automatically"]
            .iter()
            .any(|text| after.contains(text)),
        menu: is_menu,
        answers_continue: answers_continue(&rows[..start + last], &rows[start + last..]),
    })
}

/// Whether the last prompt above a limit was sent by [`Autonomy::go_on`], and
/// the next one does not still lie in the input line below. A narrow screen
/// may show only the start of it in its row.
fn answers_continue(above: &[Row], below: &[Row]) -> bool {
    let ours = |rows: &[Row]| {
        let prompt = rows.iter().rev().find(|row| row.pointer);
        prompt.is_some_and(|row| !row.text.is_empty() && plain(CONTINUE).starts_with(&row.text))
    };
    ours(above) && !ours(below)
}

const PLACE_CHARS: usize = 300;

/// Whether the same text stands above two limits. The top of a small screen
/// may cut one of them short.
fn same_place(one: &str, other: &str) -> bool {
    one.ends_with(other) || other.ends_with(one)
}

/// The paragraph that starts at a row, if it opens with a limit message. A
/// row in the middle of a text does not count, nor does a sentence that goes
/// on about a limit.
fn message_at(rows: &[Row], at: usize) -> Option<String> {
    let first = &rows[at];
    if first.pointer || !(first.marked || first.apart) {
        return None;
    }
    let more = rows[at + 1..]
        .iter()
        .take_while(|row| !(row.pointer || row.marked || row.apart));
    let next = at + 1 + more.clone().count();
    // Without a mark it may be an example in an answer that goes on below it.
    let above_prompt = rows[at..].iter().any(|row| row.pointer);
    if !first.marked && above_prompt {
        let ends = rows[next].pointer || rows[next].marked || message_at(rows, next).is_some();
        if !ends {
            return None;
        }
    }
    let text = joined(std::iter::once(first).chain(more), "\n");
    let line = text.replace('\n', " ");
    // Where a status of the agent stands is not known, so its words decide.
    let status = ["automatically", "new messages wait"];
    if is_quoted(rows, at) && !status.iter().any(|words| line.contains(words)) {
        return None;
    }
    let sentence = [". ", " ·", "|", " ("]
        .iter()
        .filter_map(|end| line.find(end))
        .min()
        .unwrap_or(line.len());
    // The message may also end with its row.
    let ends = text.match_indices('\n').map(|(i, _)| i);
    ends.filter(|end| *end < sentence)
        .chain([sentence])
        .any(|end| is_limit_message(line[..end].trim_end_matches('.')))
        .then_some(line)
}

/// Whether a row belongs to an answer or to the output of a command. The agent
/// marks its own notice, also right below them.
fn is_quoted(rows: &[Row], at: usize) -> bool {
    let row = &rows[at];
    let mark = |row: &Row| (row.marked || row.pointer) && !row.words.starts_with('•');
    let Some(above) = rows[..at].iter().rposition(mark) else {
        return false;
    };
    let first = &rows[above];
    let called = || shows_output(&joined(&rows[above..at], " "));
    match row.corner {
        Some('⎿') => first.entry && !row.apart && called(),
        Some(_) => first.entry && !row.apart,
        None if row.marked => false,
        None if first.corner.is_some() => row.column >= first.column && is_quoted(rows, above),
        // An example can stand further in. A frame or the other side of the
        // pane is no place for one.
        None => {
            let inside = first.column..=first.column + 8;
            first.entry && !row.framed && inside.contains(&row.column)
        }
    }
}

/// Whether Claude Code shows the output of this tool as it is. Below any other,
/// a limit can be its own: an agent that it started can reach it as well.
fn shows_output(call: &str) -> bool {
    call.starts_with("bash(") || call.starts_with("powershell(") || call.contains(" (mcp)(")
}

fn is_limit_message(sentence: &str) -> bool {
    const HIT: [&str; 2] = ["you've hit your ", "you've reached your "];
    const REACHED: [&str; 7] = [
        "claude", "ai", "usage", "5-hour", "session", "weekly", "credit",
    ];
    const OTHERS: [&str; 6] = [
        "you're out of extra usage",
        "you're out of usage credits",
        "you're out of credits",
        "credit balance is too low",
        "new messages wait for your usage limit to reset",
        "/upgrade to increase your usage limit",
    ];
    if HIT.iter().any(|start| sentence.starts_with(start)) {
        let short = sentence.split(' ').count() <= 8;
        return short && (sentence.ends_with(" limit") || sentence.contains(" usage limit for "));
    }
    let reached = sentence
        .trim_end_matches(" again")
        .strip_suffix(" limit reached");
    let known = |word: &str| REACHED.contains(&word) || MODELS.contains(&word);
    reached.is_some_and(|words| words.split(' ').all(known))
        || sentence.starts_with("your limit will reset at ")
        || OTHERS.contains(&sentence)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run_limits::Limits;

    /// 22 December 2026, a Tuesday, 14:00 in Bucharest.
    const EET: i32 = 2 * 3600;
    const NOW: i64 = 1_797_940_800;

    /// Local time in Bucharest as unix seconds.
    fn local(year: i64, month: i64, day: i64, hour: i64, minute: i64) -> i64 {
        day_number(year, month, day) * DAY + hour * HOUR + minute * 60 - i64::from(EET)
    }

    /// Month, day, hour and minute on the local clock of 2026.
    type Reset = Option<(i64, i64, i64, i64)>;

    /// What both agents print at the account's limit, and the reset it names.
    const ACCOUNT: &[(&str, Reset)] = &[
        ("You've hit your limit · resets in 2h", Some((12, 22, 16, 0))),
        ("You’ve hit your limit · resets 3pm (Europe/Bucharest)", Some((12, 22, 15, 0))),
        ("You've hit your usage limit", None),
        (
            "You've hit your 5-hour limit · resets 5:30am (Europe/Bucharest)",
            Some((12, 23, 5, 30)),
        ),
        ("You've hit your session limit · resets 3:45pm", Some((12, 22, 15, 45))),
        ("You've hit your weekly limit · resets Mon 12:00am", Some((12, 28, 0, 0))),
        (
            "Usage limit reached · continuing automatically at 5:30am · esc to cancel",
            Some((12, 23, 5, 30)),
        ),
        (
            "Usage limit reached · limit resets 3:45pm\nContinuing automatically at 3:45pm · esc to cancel",
            Some((12, 22, 15, 45)),
        ),
        (
            "Usage limit reached again · set to continue automatically at 9pm",
            Some((12, 22, 21, 0)),
        ),
        ("5-hour limit reached ∙ resets 3pm", Some((12, 22, 15, 0))),
        ("Session limit reached ∙ resets 3pm", Some((12, 22, 15, 0))),
        ("Weekly limit reached ∙ resets Mon 9am", Some((12, 28, 9, 0))),
        (
            "Your limit will reset at 3pm. New messages wait for your usage limit to reset.",
            Some((12, 22, 15, 0)),
        ),
        ("/upgrade to increase your usage limit.", None),
        (
            "\x1b[31mYou've hit your\x1b[0m\r\n  limit · resets in 2h",
            Some((12, 22, 16, 0)),
        ),
        (
            "What do you want to do?\n❯ 1. Stop and wait for limit to reset\n  2. Don’t continue automatically\n  3. Switch to usage credits\n  4. Upgrade your plan\nEnter to confirm · Esc to cancel",
            None,
        ),
        (
            "What do you want to do?\n❯ 1. Wait here, then continue automatically at 5:30am\n  2. Upgrade your plan",
            Some((12, 23, 5, 30)),
        ),
        (
            "What do you want to do?\n  1. Adjust monthly spend limit\n❯ 2. Wait for limit to reset\n  3. Upgrade to Max or Ultra for higher session limits every month",
            None,
        ),
        (
            "You’ve hit your usage limit. Upgrade to Plus to continue using Codex (https://chatgpt.com/explore/plus), or try again at 3:14 PM.",
            Some((12, 22, 15, 14)),
        ),
        (
            "You’ve hit your usage limit. Visit https://chatgpt.com/codex/settings/usage to purchase more credits or try again at Dec 24th, 2026 3:14 PM.",
            Some((12, 24, 15, 14)),
        ),
        (
            "You’ve hit your usage limit. To get more access now, send a request to your admin or try again at 3:14 PM.",
            Some((12, 22, 15, 14)),
        ),
        ("You’ve hit your usage limit. Try again at 3:14 PM.", Some((12, 22, 15, 14))),
        (
            "Usage limit reached. You've reached your usage limit. Increase your limits to continue using codex.",
            None,
        ),
    ];

    const MODEL: &[&str] = &[
        "You've hit your Opus limit · resets Mon 9am",
        "You've hit your Sonnet limit · resets 3:45pm",
        "You've reached your Fable limit.",
        "Fable limit reached · continuing on Sonnet 5",
        "Fable weekly limit reached ∙ resets Mon 9am",
        "Opus weekly limit reached ∙ resets Mon 9am",
        "Opus limit reached ∙ now using Sonnet",
        "You’ve hit your usage limit for gpt-5.3-codex. Switch to another model now, or try again at 3:14 PM.",
    ];

    const PAY: &[&str] = &[
        "You've hit your monthly spend limit. See Usage in Settings",
        "You've hit your org's monthly spend limit",
        "You're out of extra usage · resets 1 Nov",
        "Usage credit limit reached",
        "You're out of credits. Your workspace is out of credits. Add credits to continue using Codex.",
        "Credit balance is too low",
    ];

    const HARMLESS: &[&str] = &[
        "",
        "Usage limit reached · wrapping up · limit resets 3:45pm · clau.de/wrap-up",
        "You've hit your fast limit · resets in 2h",
        "Implemented the rate limit reached handler in src/api.ts",
        "Your Claude Code trial has ended.\nWhat do you want to do?\n❯ 1. Upgrade your plan\n  2. Exit",
        "What do you want to do? Tell me and I will wait for your answer.",
        "API Error: Server is temporarily limiting requests (not your usage limit)",
        "Your usage limit has reset",
        "Usage limit reset · Continuing automatically",
        "Usage limit available again · continuing now",
        "Approaching rate limits",
        "You've used 95% of your session limit · resets 3pm",
        "You're now using usage credits · Your session limit resets 3pm",
    ];

    #[test]
    fn a_message_names_the_limit_it_is_about() {
        for (text, _) in ACCOUNT {
            assert_eq!(limit_in(text), Some(LimitKind::Account), "{text}");
        }
        assert_eq!(
            limit_in("Claude AI usage limit reached|1730000000"),
            Some(LimitKind::Account)
        );
        for text in MODEL {
            assert_eq!(limit_in(text), Some(LimitKind::Model), "{text}");
        }
        for text in PAY {
            assert_eq!(limit_in(text), Some(LimitKind::Pay), "{text}");
        }
        for text in HARMLESS {
            assert_eq!(limit_in(text), None, "{text}");
        }
    }

    #[test]
    fn a_message_names_its_reset_time() {
        assert_eq!(NOW, local(2026, 12, 22, 14, 0));
        for (text, reset) in ACCOUNT {
            let reset =
                reset.map(|(month, day, hour, minute)| local(2026, month, day, hour, minute));
            assert_eq!(reset_in(text, NOW, EET), reset, "{text}");
        }
    }

    #[test]
    fn every_way_to_write_a_reset_time_is_read() {
        for (text, reset) in [
            ("usage limit reached|1730000000", Some(1_730_000_000)),
            ("usage limit reached|17300", None),
            ("resets in 45m", Some(NOW + 45 * 60)),
            ("resets in 1d 2h 30m", Some(NOW + 26 * HOUR + 30 * 60)),
            (
                "resets in 2 hours 5 minutes.",
                Some(NOW + 2 * HOUR + 5 * 60),
            ),
            ("try again in 3h", Some(NOW + 3 * HOUR)),
            ("resets in a moment", None),
            ("resets in 99999999999999999999h", None),
            ("resets 3 pm", Some(local(2026, 12, 22, 15, 0))),
            ("RESETS 3:45 PM", Some(local(2026, 12, 22, 15, 45))),
            ("resets at 15:45", Some(local(2026, 12, 22, 15, 45))),
            ("resets 12am", Some(local(2026, 12, 23, 0, 0))),
            ("resets 12:30am", Some(local(2026, 12, 23, 0, 30))),
            ("resets 1:05pm", Some(local(2026, 12, 22, 13, 5))),
            ("resets Friday at 9am", Some(local(2026, 12, 25, 9, 0))),
            ("resets Sat", Some(local(2026, 12, 26, 0, 0))),
            ("resets 24 Dec 9am", Some(local(2026, 12, 24, 9, 0))),
            (
                "resets December 24 at 9:15 am",
                Some(local(2026, 12, 24, 9, 15)),
            ),
            ("resets Jan 1st, 2027, 3pm", Some(local(2027, 1, 1, 15, 0))),
            ("resets Feb 29th, 2028", Some(local(2028, 2, 29, 0, 0))),
            ("resets 13pm", None),
            ("resets 0am", None),
            ("resets 3:75pm", None),
            ("resets 25:10", None),
            ("resets 24", None),
            ("resets Dec", None),
            ("resets soon", None),
            ("wait for limit to reset 2. don't continue", None),
            ("the test starts at 3pm", None),
        ] {
            assert_eq!(reset_in(text, NOW, EET), reset, "{text}");
        }
    }

    #[test]
    fn a_time_that_has_just_passed_is_not_tomorrow() {
        let reads = |text, now| reset_in(text, now, EET);
        let three = local(2026, 12, 22, 15, 0);
        assert_eq!(reads("resets 3pm", three - 1), Some(three));
        assert_eq!(reads("resets 3pm", three + 60), Some(three));
        assert_eq!(reads("resets 3pm", three + 50 * 60), Some(three));
        // Later it can only be the next one, even if that is 22 hours ahead.
        assert_eq!(reads("resets 3pm", three + 2 * HOUR), Some(three + DAY));
        // Just before midnight, just after it, and across it.
        let midnight = local(2026, 12, 23, 0, 0);
        assert_eq!(reads("resets 12am", midnight - 60), Some(midnight));
        assert_eq!(reads("resets 12am", midnight + 60), Some(midnight));
        assert_eq!(reads("resets 11:59pm", midnight + 60), Some(midnight - 60));
        assert_eq!(reads("resets 1am", midnight - 60), Some(midnight + HOUR));
    }

    #[test]
    fn a_day_of_the_week_or_a_date_is_the_next_such_day() {
        let tuesday = local(2026, 12, 22, 9, 0);
        assert_eq!(reset_in("resets Tue 9am", tuesday - 60, EET), Some(tuesday));
        assert_eq!(
            reset_in("resets Tue 9am", tuesday + 60, EET),
            Some(tuesday + 7 * DAY)
        );
        assert_eq!(
            reset_in("resets Mon 9am", NOW, EET),
            Some(local(2026, 12, 28, 9, 0))
        );
        assert_eq!(
            reset_in("resets 2 Jan 9am", NOW, EET),
            Some(local(2027, 1, 2, 9, 0))
        );
        assert_eq!(
            reset_in("resets 1 Nov", NOW, EET),
            Some(local(2027, 11, 1, 0, 0))
        );
        // The day itself: it has just begun, nobody means next year.
        assert_eq!(
            reset_in("resets 22 Dec", NOW, EET),
            Some(local(2026, 12, 22, 0, 0))
        );
    }

    #[test]
    fn the_local_offset_decides_which_moment_a_time_is() {
        let utc = |hour, minute| local(2026, 12, 22, hour, minute) + i64::from(EET);
        assert_eq!(reset_in("resets 3pm", NOW, 0), Some(utc(15, 0)));
        assert_eq!(
            reset_in("resets 6pm", NOW, 5 * 3600 + 1800),
            Some(utc(12, 30))
        );
        assert_eq!(reset_in("resets 11am", NOW, -5 * 3600), Some(utc(16, 0)));
        assert_eq!(
            reset_in("resets in 2h", NOW, -5 * 3600),
            Some(NOW + 2 * HOUR)
        );
    }

    #[test]
    fn dates_agree_with_the_calendar() {
        assert_eq!(day_number(1970, 1, 1), 0);
        assert_eq!(day_number(2000, 2, 29), 11_016);
        assert_eq!(day_number(2000, 3, 1), 11_017);
        assert_eq!(day_number(2100, 3, 1) - day_number(2100, 2, 28), 1);
        for (text, now) in [
            ("resets 31 Dec 11pm", day_number(2027, 1, 1) * DAY),
            ("resets 1 Jan 1am", day_number(2026, 12, 31) * DAY),
        ] {
            let at = reset_in(text, now, 0).unwrap();
            assert!((at - now).abs() <= 25 * HOUR, "{text}");
        }
    }

    #[test]
    fn a_strange_clock_or_text_does_no_harm() {
        for now in [i64::MIN, -1, 0, i64::MAX] {
            for offset in [i32::MIN, 0, i32::MAX] {
                for text in [
                    "resets 3pm",
                    "resets Mon 9am",
                    "resets 31 Dec 11:59pm",
                    "resets Dec 31 9998",
                    "resets in 9999d",
                    "limit reached|9999999999",
                    "resets é 3é pm in é2h",
                    "\x1b",
                    "\x1b[",
                    "\x1b]",
                ] {
                    let _ = (limit_in(text), reset_in(text, now, offset));
                }
            }
        }
    }

    /// A screen of Claude Code with something printed under its last answer.
    fn claude(text: &str) -> String {
        let text = text.replace('\n', "\n     ");
        format!(
            "╭─────────────────────────╮\n│ ✻ Welcome back!         │\n╰─────────────────────────╯\n\n\
             ❯ fix the login\n\n● I read src/login.ts and changed two lines.\n  ⎿  {text}\n\n\
             ────────────────────────\n❯ \n────────────────────────\n  ? for shortcuts\n"
        )
    }

    /// The same with the older prompt in a box.
    fn boxed(text: &str) -> String {
        let text = text.replace('\n', "\n    ");
        format!(
            "> fix the login\n\n⏺ I read src/login.ts and changed two lines.\n  ⎿ {text}\n\n\
             ╭─────────────────────────╮\n│ >                       │\n╰─────────────────────────╯\n\
             \u{20} ? for shortcuts\n"
        )
    }

    fn codex(text: &str) -> String {
        let text = text.replace('\n', "\n  ");
        format!(
            "› fix the login\n\n• I read src/login.ts and changed two lines.\n\n■ {text}\n\n\n\
             › Ask Codex to do anything\n\n  gpt-5.5 high · 80% context left · ~/notes\n"
        )
    }

    const SCREENS: [fn(&str) -> String; 3] = [claude, boxed, codex];

    /// An open menu takes the place of the prompt.
    fn shown(screen: fn(&str) -> String, text: &str) -> String {
        if text.contains("❯ ") {
            return format!("❯ fix the login\n\n● I read src/login.ts.\n\n{text}\n");
        }
        screen(text)
    }

    /// Breaks a text into rows at spaces, as the agents do.
    fn wrapped(text: &str, width: usize) -> String {
        let mut rows = Vec::new();
        for line in text.lines() {
            let mut row = String::new();
            for word in line.split(' ') {
                if !row.is_empty() && row.chars().count() + word.chars().count() >= width {
                    rows.push(std::mem::take(&mut row));
                }
                if !row.is_empty() {
                    row.push(' ');
                }
                row.push_str(word);
            }
            rows.push(row);
        }
        rows.join("\n")
    }

    fn keep_going() -> Plan {
        Plan {
            keep_going: true,
            repeat: None,
        }
    }

    fn repeating(times: u32) -> Plan {
        Plan {
            keep_going: true,
            repeat: Some(Repeat {
                prompt: "Check it again.".into(),
                times,
            }),
        }
    }

    /// What a new machine makes of a screen that has stood still.
    fn phase_of(screen: &str, quiet_ms: u64) -> Phase {
        let mut autonomy = Autonomy::new(Agent::Claude, keep_going());
        let act = autonomy.observe(&Seen {
            now: NOW + i64::try_from(quiet_ms / 1000).unwrap(),
            utc_offset: EET,
            screen,
            quiet_ms,
            drafting: false,
            sent: false,
        });
        assert_eq!(act, Act::Nothing);
        autonomy.phase().clone()
    }

    fn signs(agent: Agent, screen: &str) -> Signs {
        let seen = Seen {
            now: NOW,
            utc_offset: EET,
            screen,
            quiet_ms: 6_000,
            drafting: false,
            sent: false,
        };
        Signs::read(agent, &seen)
    }

    #[test]
    fn a_screen_tells_whether_the_agent_works_waits_or_asks() {
        let done = Signs {
            prompt: true,
            sent: true,
            ..Signs::default()
        };
        for (agent, screen) in [
            (Agent::Claude, claude("Done.")),
            (Agent::Claude, boxed("Done.")),
            (Agent::Codex, codex("Done.")),
        ] {
            assert_eq!(signs(agent, &screen), done, "{screen}");
        }
        let at_work = claude("Reading").replace("? for shortcuts", "esc to interrupt");
        assert!(signs(Agent::Claude, &at_work).working);
        let asked = claude_says("● Two files changed. Should I update the tests as well?");
        assert!(signs(Agent::Claude, &asked).asks, "{asked}");
        assert!(
            signs(
                Agent::Claude,
                &claude("Interrupted · What should Claude do instead?")
            )
            .interrupted
        );
        let menu = signs(Agent::Claude, &format!("❯ fix it\n\n● Edit\n\n{PROCEED}\n"));
        assert!(menu.menu && !menu.prompt && !menu.asks);
        let limit = |text: &str| signs(Agent::Claude, &claude(text)).limit;
        let until = Some(local(2026, 12, 22, 15, 0));
        let automatic = false;
        assert_eq!(limit(THREE), Some(AtLimit { until, automatic }));
        assert!(
            limit("Usage limit reached · continuing automatically at 5:30am · esc to cancel")
                .unwrap()
                .automatic
        );
        assert_eq!(signs(Agent::Shell, &at_work), Signs::default());
    }

    #[test]
    fn the_open_question_is_read_from_the_screen() {
        let asked = |agent, screen: &str| open_question(agent, screen);
        let menu = "❯ fix it\n\n● Edit\n\nDo you want to make this\nedit to total.ts?\n❯ 1. Yes\n  2. No\n";
        assert_eq!(
            asked(Agent::Claude, menu).as_deref(),
            Some("Do you want to make this edit to total.ts?")
        );
        let said = claude_says("● Two files changed. Should I update\n  the tests as well?");
        assert_eq!(
            asked(Agent::Claude, &said).as_deref(),
            Some("Should I update the tests as well?")
        );
        assert_eq!(asked(Agent::Claude, &claude("Done.")), None);
        assert_eq!(asked(Agent::Shell, menu), None);
    }

    #[test]
    fn a_limit_is_found_on_the_screen_of_each_agent() {
        for (text, reset) in ACCOUNT {
            let until =
                reset.map(|(month, day, hour, minute)| local(2026, month, day, hour, minute));
            for screen in SCREENS {
                for width in [200, 60, 34] {
                    let screen = shown(screen, &wrapped(&plain_rows(text), width));
                    assert_eq!(
                        phase_of(&screen, 6_000),
                        Phase::Waiting { until },
                        "{screen}"
                    );
                    assert_eq!(phase_of(&screen, 4_000), Phase::Watching, "{screen}");
                    let working = screen.replace("? for shortcuts", "esc to interrupt");
                    if working != screen && !text.contains("What do you") {
                        assert_eq!(phase_of(&working, 60_000), Phase::Watching, "{screen}");
                    }
                }
            }
        }
    }

    /// The terminal keeps no colours.
    fn plain_rows(text: &str) -> String {
        text.replace("\x1b[31m", "").replace("\x1b[0m\r\n ", "")
    }

    #[test]
    fn other_limits_are_no_reason_to_wait() {
        let stopped = Phase::Stopped {
            reason: Stop::AccountProblem,
        };
        for screen in SCREENS {
            for width in [200, 60, 34] {
                for text in MODEL {
                    let screen = screen(&wrapped(text, width));
                    assert_eq!(phase_of(&screen, 60_000), Phase::NeedsYou, "{screen}");
                }
                for text in PAY {
                    let screen = screen(&wrapped(text, width));
                    assert_eq!(phase_of(&screen, 60_000), stopped, "{screen}");
                }
                for text in HARMLESS {
                    let screen = shown(screen, &wrapped(text, width));
                    let phase = if text.contains("1. ") {
                        Phase::NeedsYou
                    } else {
                        Phase::Watching
                    };
                    assert_eq!(phase_of(&screen, 60_000), phase, "{screen}");
                }
            }
        }
    }

    #[test]
    fn a_mention_of_a_limit_does_nothing() {
        let texts = ACCOUNT.iter().map(|(text, _)| *text);
        for text in texts
            .chain(MODEL.iter().copied())
            .chain(PAY.iter().copied())
        {
            let text = plain(text.lines().next().unwrap());
            if text.contains("what do you want") {
                continue;
            }
            for mention in [
                // A chat.
                format!("The program then prints \"{text}\" and stops."),
                format!("When that happens it prints\n{text}\nand it stops there."),
                format!("The text is: {text}"),
                format!("It prints this:\n\n{text}\n\nThen it stops."),
                format!("`{text}` is what they see."),
                // A diff.
                format!("Updated limits.ts\n   12 + {text}\n   13 - {text}\n   14   {text}"),
                format!("+{text}\n-{text}\n+   \"{text}\","),
                // A file listing and a search.
                format!("limits/\n  notes - {text}.txt\n  \"{text}\".md"),
                format!("src/limits.ts:12: {text}\nsrc/limits.ts:13: // {text}"),
            ] {
                for screen in SCREENS {
                    let screen = screen(&mention);
                    assert_eq!(phase_of(&screen, 60_000), Phase::Watching, "{screen}");
                }
            }
        }
        for name in ["usage limit reached.txt", "Weekly limit reached is shown"] {
            assert_eq!(phase_of(&claude(name), 60_000), Phase::Watching, "{name}");
        }
    }

    #[test]
    fn a_limit_in_an_answer_or_in_the_output_of_a_command_is_not_the_agents_own() {
        let long = "  It is shown below the last answer, in red.\n".repeat(16);
        let screen = |agent, said: &str| match agent {
            Agent::Codex => ultra(&format!("› update the texts\n\n{said}")),
            _ => claude_says(said),
        };
        for text in ["You've hit your usage limit · resets 3pm", PAY[5]] {
            for (agent, said) in [
                (Agent::Claude, format!("● The dialog now says:\n\n  {text}")),
                (Agent::Codex, format!("• The dialog now says:\n\n  {text}")),
                (
                    Agent::Claude,
                    format!("● The dialog now says this.\n{long}\n  {text}"),
                ),
                (
                    Agent::Claude,
                    format!("● Bash(cat errors.txt)\n  ⎿  {text}"),
                ),
                (
                    Agent::Claude,
                    format!("● Bash(cat errors.txt && cat\n      more.txt)\n  ⎿  {text}"),
                ),
                (
                    Agent::Claude,
                    format!("● Bash(cat errors.txt)\n  ⎿  Errors:\n\n     {text}"),
                ),
                (Agent::Codex, format!("• Ran cat errors.txt\n  └ {text}")),
                (
                    Agent::Claude,
                    format!("● PowerShell(Get-Content errors.txt)\n  ⎿  {text}"),
                ),
                (
                    Agent::Claude,
                    format!("● docs - read_page (MCP)(id: \"4\")\n  ⎿  {text}"),
                ),
                (
                    Agent::Claude,
                    format!("● docs - read_page\n      (MCP)(id: \"4\")\n  ⎿  {text}"),
                ),
                // An example further in.
                (
                    Agent::Claude,
                    format!("● The dialog now says:\n\n    {text}"),
                ),
                (
                    Agent::Codex,
                    format!("• The dialog now says:\n\n      {text}"),
                ),
            ] {
                let mut autonomy = Autonomy::new(agent, repeating(1));
                let working = screen(agent, "✻ Thinking… (esc to interrupt)");
                moves(&mut autonomy, &working, NOW, 30);
                let sent = acts(&mut autonomy, &screen(agent, &said), NOW + 30, 60);
                assert_eq!(sent, [(10, say("Check it again."))], "{said}");
            }
            // The agent's own words below them count.
            for (agent, said) in [
                (Agent::Claude, format!("● {text}")),
                (Agent::Claude, format!("● Done.\n  ⎿  {text}")),
                (Agent::Claude, format!("● Done.\n\n  ⎿  {text}")),
                (
                    Agent::Claude,
                    format!("● Bash(cat errors.txt)\n  ⎿  None.\n  ⎿  {text}"),
                ),
                (
                    Agent::Claude,
                    format!("● Bash(cat errors.txt)\n  ⎿  {text}\n\n  ⎿  {text}"),
                ),
                (
                    Agent::Claude,
                    format!("● Bash(cat errors.txt)\n  ⎿  None.\n\n● {text}"),
                ),
                (
                    Agent::Codex,
                    format!("• Ran cat errors.txt\n  └ {text}\n\n■ {text}"),
                ),
                (Agent::Codex, format!("• Done.\n\n■ {text}")),
                // An agent that it started can reach the limit itself, and
                // other tools do not show what they have read.
                (Agent::Claude, format!("● Task(Read the log)\n  ⎿  {text}")),
                (Agent::Claude, format!("● Read(errors.txt)\n  ⎿  {text}")),
                (
                    Agent::Claude,
                    format!("● I asked the docs server (MCP).\n  ⎿  {text}"),
                ),
                // The person ran a command. What stands below it is not known.
                (
                    Agent::Claude,
                    format!("● Done.\n\n! cat errors.txt\n  ⎿  {text}"),
                ),
                // In a frame, or at the other side of the pane.
                (
                    Agent::Claude,
                    format!("● Done.\n\n  ╭──────╮\n  │ {text} │\n  ╰──────╯"),
                ),
                (
                    Agent::Claude,
                    format!("● Done.\n\n{}{text}", " ".repeat(40)),
                ),
                // Not drawn like the answer, so in doubt it is the agent's.
                (Agent::Claude, format!("● Done.\n\n{text}")),
            ] {
                let mut autonomy = Autonomy::new(agent, keep_going());
                acts(&mut autonomy, &screen(agent, &said), NOW, 60);
                assert_ne!(autonomy.phase(), &Phase::Watching, "{said}");
            }
        }
        let waits = "Usage limit reached · continuing automatically at 5:30am · esc to cancel";
        let screen = claude_says(&format!("● Done.\n\n  {waits}"));
        let until = Some(local(2026, 12, 23, 5, 30));
        assert_eq!(phase_of(&screen, 60_000), Phase::Waiting { until });
    }

    #[test]
    fn an_old_limit_above_newer_words_is_over() {
        let limit = "You've hit your limit · resets 3pm";
        for screen in SCREENS {
            let answered = format!("{limit}\n\n● The login works again.");
            let screen_after = screen(&answered)
                .replace("     ●", "●")
                .replace("    ●", "●");
            assert_eq!(
                phase_of(&screen_after.replace("  ●", "●"), 60_000),
                Phase::Watching
            );
            let sent = format!("{limit}\n\n> continue\n\nReading files.");
            assert_eq!(phase_of(&screen(&sent), 60_000), Phase::Watching);
        }
        let far = format!("⎿  {limit}\n{}❯ \n", "a row of a long answer\n".repeat(14));
        assert_eq!(phase_of(&far, 60_000), Phase::Watching);
    }

    const QUESTION_SCREENS: &[&str] = &[
        "● Bash(npm test)\n\n  Do you want to proceed?\n  ❯ 1. Yes\n    2. No, and tell Claude what to do differently (esc)\n",
        "│ Do you want to make this edit to login.ts? │\n│ ❯ 1. Yes │\n│   2. Yes, and don't ask again │\n│   3. No │",
        "☐ Database\n\nWhich one should I use?\n\n  1. SQLite\n❯ 2. Postgres\n\nEnter to select · ↑/↓ to navigate · Esc to cancel",
        "Do you trust the files in this folder?\n\n❯ Yes, proceed\n  No, exit\n\nEnter to confirm · Esc to exit",
        "  Would you like to run the following command?\n\n  $ npm test\n\n› 1. Yes, proceed (y)\n  2. No, and tell Codex what to do differently (esc)\n\n  Press enter to confirm or esc to cancel",
        "Overwrite the file? (y/n)",
        "  Your 2026 Codex Recap\n\n› Watch now\n  Don’t ask again for 2026\n\n  ↑↓ choose · enter select · esc dismiss\n",
    ];

    #[test]
    fn an_open_question_needs_the_person() {
        for screen in QUESTION_SCREENS {
            assert_eq!(phase_of(screen, 1_000), Phase::NeedsYou, "{screen}");
            assert_eq!(phase_of(screen, 100), Phase::Watching, "{screen}");
        }
        // Lists and questions in an answer are not menus.
        for text in [
            "Next steps:\n1. Run the tests\n2. Commit",
            "Should I also change the tests?",
            "I asked: do you want to proceed?\n\n● You said yes.",
        ] {
            let screen = claude(text).replace("     ●", "●");
            assert_eq!(phase_of(&screen, 60_000), Phase::Watching, "{screen}");
        }
    }

    #[test]
    fn a_question_in_words_is_not_answered_with_the_next_repeat() {
        for (said, sends) in [
            ("● Should I delete the old table?", false),
            (
                "● Which one do you want?\n\n  - Keep both\n  - Drop the old one",
                false,
            ),
            (
                "● **Should I delete it?**\n\n✻ Brewed for 3s · done 12:08 AM",
                false,
            ),
            ("● I fixed it. /check?name=joe works again.", true),
            ("● Should I delete it?\n\n❯ yes\n\n● Deleted.", true),
        ] {
            let mut terminal = Terminal::new(repeating(2));
            terminal.person("fix the login", 60);
            terminal.print(said);
            if !sends {
                terminal.pass(HOUR);
                assert_eq!(terminal.autonomy.phase(), &Phase::NeedsYou, "{said}");
                // The person answers, and the repeats go on.
                terminal.person("yes", 60);
                terminal.print("● Done.");
            }
            assert_ne!(terminal.next_act().1, Act::Nothing, "{said}");
        }
    }

    /// The phase ten minutes after the agent said this, with a prompt to repeat,
    /// and whether that was sent.
    fn ten_minutes_after(prompt: &str, said: &str) -> (Phase, bool) {
        let mut terminal = Terminal::new(repeating(1));
        terminal.rows = 60;
        terminal.person(prompt, 60);
        terminal.print(said);
        for _ in 0..600 {
            if terminal.wait(1) != Act::Nothing {
                return (terminal.autonomy.phase().clone(), true);
            }
        }
        (terminal.autonomy.phase().clone(), false)
    }

    #[test]
    fn an_agent_can_ask_in_many_ways() {
        let options = "\n  - One more way to do it";
        let long = "\n  - Keep both of them for one\n    release, then remove the\n    old one";
        for said in [
            "● Voulez-vous continuer ?",
            "● 旧的表要删除吗？",
            "● 古いテーブルを削除してもよろしいですか？",
            "● هل أحذف الجدول القديم؟",
            "● Should I run `rm -rf old?`",
            "● Should I run `rm -rf old`?`",
            "● Should I run rm -rf old?",
            "● I found two ways. Let me know which one you prefer and I'll implement it.",
            "● Tell me which one to use and I'll write the migration.",
            "● Here's the plan:\n\n  1. Refresh early.\n  2. Retry once.\n\n  Let me know what you think.",
            "● Where was the backup stored?\n\n  I could not find it in this project.",
            "● Where was the backup stored?\n\n✻ Brewed for 3s · done 12:08 AM",
            // One row, and a sentence with a list below it, but no other title.
            &format!(
                "● What was the old folder called?\n\n  I need it for the redirect. I see these:\n{}",
                "\n  - docs/".repeat(7)
            ),
            &format!("● What was the old folder called?\n{}", "\n  - docs/".repeat(9)),
            "● Please confirm that I may delete the old table.",
            "● I need your approval before I drop the table.",
            // The pane breaks the rows.
            "● I found two ways. Let me\n  know which one you\n  prefer and I'll do it.",
            "● Both ways work.\n\n  1. Refresh early, which costs\n     one more request.\n  2. Retry once.\n\n  Tell me\n  which.",
            // Options, short ones and long ones.
            &format!("● Which one do you want?\n{}", options.repeat(8)),
            &format!("● Which one do you want?\n{}", options.repeat(20)),
            &format!("● Which one do you want?\n{}", long.repeat(3)),
            &format!("● Which one do you want?\n{}", long.repeat(9)),
            &format!("● Which one do you want?\n{}", options.replace('-', "•").repeat(8)),
            &format!(
                "● Which one do you want?{}",
                "\n\n  - Keep both of them for one release, then remove the old one".repeat(20)
            ),
            &format!(
                "● Which one do you want?\n\n  ┌──────┬──────┐\n{}  └──────┴──────┘",
                "  │ Both │ Keeps the old one for one more release │\n  ├──────┼──────┤\n".repeat(9)
            ),
            "● Which one do you want?\n\n  1. Keep both.\n\n     Costs more space.\n  2. Drop it.\n\n✻ Brewed for 3s · done 12:08 AM",
        ] {
            let after = ten_minutes_after("fix the login", said);
            assert_eq!(after, (Phase::NeedsYou, false), "{said}");
        }
    }

    /// Claude Code asks this now and then above its input line, once the work is
    /// done.
    const SURVEY: &str = "● How is Claude doing this session? (optional)\n  1: Bad    2: Fine   3: Good   0: Dismiss";
    const NARROW_SURVEY: &str = "● How well is Claude following the instructions you\n  gave earlier in this conversation?\n  (optional)\n  1: Bad    2: Fine\n  3: Good   0: Dismiss";

    #[test]
    fn a_survey_is_no_question_and_hides_none() {
        for survey in [SURVEY, NARROW_SURVEY] {
            let said = format!("● Done, the login works.\n\n{survey}");
            let after = ten_minutes_after("fix the login", &said);
            assert_eq!(after, (Phase::Watching, true), "{said}");
            // What the agent itself asked is still open.
            let said = format!("● Should I delete the old table?\n\n{survey}");
            let after = ten_minutes_after("fix the login", &said);
            assert_eq!(after, (Phase::NeedsYou, false), "{said}");
            assert_eq!(
                open_question(Agent::Claude, &format!("{said}\n\n────\n❯ \n────")).as_deref(),
                Some("Should I delete the old table?")
            );
        }
    }

    #[test]
    fn an_optional_question_of_the_agent_itself_waits_for_the_person() {
        for said in [
            "● Which title should the page have? (optional)",
            "● Do you want a changelog? (optional)\n  1. Yes\n  2. No",
        ] {
            let after = ten_minutes_after("fix the login", said);
            assert_eq!(after, (Phase::NeedsYou, false), "{said}");
        }
    }

    #[test]
    fn a_survey_hides_neither_a_limit_nor_work() {
        let mut terminal = Terminal::new(keep_going());
        terminal.person("fix the login", 60);
        terminal.limit(THREE);
        terminal.print(SURVEY);
        assert_eq!(terminal.next_act().1, say(CONTINUE));
        assert_eq!(terminal.now, at_three() + 60);

        let mut terminal = Terminal::new(repeating(1));
        terminal.person("fix the login", 60);
        terminal.print(SURVEY);
        terminal.working = true;
        terminal.pass(HOUR);
    }

    #[test]
    fn a_report_that_mentions_a_question_is_finished() {
        let answered = "\n  The token is now renewed a minute before it expires.".repeat(14);
        for said in [
            "● I fixed it. The test 'is it empty?' passes now.",
            "● Changed the title to \"Delete this project?\" and updated its test.",
            "● The dialog now asks “Delete this project? You\n  can’t undo this.” before it removes one.",
            "● The queue is blocked until the worker drains it, so I raised\n  the count.",
            "● Set the empty field message to: Please provide a valid address.",
            "● Done. Let me know if you want me to change anything else.",
            "● All tests pass. Let me know\n  how it goes.",
            "● Step 2 is done.\n\n  Let me know when you want the next step.",
            "● The fix is in. Let me know whether you'd like anything else.",
            "● All done, the login works. Let me know what you think.",
            &format!("● Why did it fail? The token had expired.\n{answered}"),
            "● Shall I look? I will.\n\n● 1. I read the log.\n  2. I fixed the login.",
            // The screen does not show that these are titles.
            &format!("● What changed?\n{}", "\n  - One more file is read.".repeat(8)),
            &format!(
                "● Why did it fail?\n{answered}\n\n  What I did\n\n  - One more file is read.\n\n  Tests\n\n  They pass."
            ),
        ] {
            let after = ten_minutes_after("fix the login", said);
            assert_eq!(after, (Phase::Watching, true), "{said}");
        }
        // The words of the person ask the agent, not the other way round.
        let prompt = "check it again and\n  tell me which tests fail";
        let after = ten_minutes_after(prompt, "✻ Conversation compacted (ctrl+o for history)");
        assert_eq!(after, (Phase::Watching, true));
    }

    const THREE: &str = "You've hit your limit · resets 3pm";
    const NO_TIME: &str = "You've hit your usage limit.";
    const PROCEED: &str = "Do you want to proceed?\n❯ 1. Yes\n  2. No";
    const LIMIT_MENU: &str =
        "What do you want to do?\n❯ 1. Stop and wait for limit to reset\n  2. Upgrade your plan";

    /// An agent's terminal, watched once a second.
    #[derive(Clone)]
    struct Terminal {
        autonomy: Autonomy,
        now: i64,
        quiet_ms: u64,
        lines: Vec<String>,
        working: bool,
        menu: Option<&'static str>,
        drafting: bool,
        /// They sent something, and nobody has looked since.
        sent: bool,
        rows: usize,
        /// What becomes of the next act.
        outcome: Outcome,
    }

    impl Terminal {
        fn new(plan: Plan) -> Self {
            Self {
                autonomy: Autonomy::new(Agent::Claude, plan),
                now: NOW,
                quiet_ms: 0,
                lines: vec!["Welcome back!".into(), String::new()],
                working: false,
                menu: None,
                drafting: false,
                sent: false,
                rows: 24,
                outcome: Outcome::Written,
            }
        }

        fn screen(&self) -> String {
            let mut rows = self.lines.clone();
            if self.working {
                rows.push("✻ Thinking… (12s · esc to interrupt)".into());
            }
            match self.menu {
                Some(menu) => rows.push(format!("\n{menu}\n")),
                None => rows.push("\n────────\n❯ \n────────\n  ? for shortcuts".into()),
            }
            let text = rows.join("\n");
            let rows: Vec<&str> = text.lines().collect();
            rows[rows.len().saturating_sub(self.rows)..].join("\n")
        }

        fn look(&mut self) -> Act {
            let screen = self.screen();
            let act = self.autonomy.observe(&Seen {
                now: self.now,
                utc_offset: EET,
                screen: &screen,
                quiet_ms: self.quiet_ms,
                drafting: self.drafting,
                sent: std::mem::take(&mut self.sent),
            });
            if act != Act::Nothing {
                self.autonomy.told(self.outcome);
            }
            act
        }

        fn wait(&mut self, seconds: i64) -> Act {
            self.now += seconds;
            self.quiet_ms = if self.working {
                90
            } else {
                self.quiet_ms + seconds.unsigned_abs() * 1000
            };
            self.look()
        }

        /// Lets time pass in which nothing may be sent. The checks look less
        /// often in long pauses, or they would take minutes.
        fn pass(&mut self, seconds: i64) {
            let end = self.now + seconds;
            while self.now < end {
                let step = if self.quiet_ms > 400_000 { 240 } else { 1 };
                let act = self.wait(step.min(end - self.now));
                assert_eq!(act, Act::Nothing, "{}", self.screen());
            }
        }

        /// Seconds until the next act, and the act.
        fn next_act(&mut self) -> (i64, Act) {
            let start = self.now;
            while self.now < start + DAY {
                // A long step first, and second by second if it did something.
                let before = (self.autonomy.clone(), self.now, self.quiet_ms);
                if self.wait(60) == Act::Nothing {
                    continue;
                }
                (self.autonomy, self.now, self.quiet_ms) = before;
                for _ in 0..60 {
                    let act = self.wait(1);
                    if act != Act::Nothing {
                        return (self.now - start, act);
                    }
                }
            }
            panic!("nothing was sent in a day:\n{}", self.screen());
        }

        /// The terminal one second before the next act.
        fn clone_at_next_act(&mut self) -> Self {
            loop {
                let before = self.clone();
                if self.wait(1) != Act::Nothing {
                    return before;
                }
            }
        }

        fn print(&mut self, line: &str) {
            self.lines.push(line.into());
            self.quiet_ms = 0;
        }

        /// A prompt arrives, and the agent works on it.
        fn work(&mut self, prompt: &str, seconds: i64) {
            self.print(&format!("❯ {prompt}\n"));
            self.working = true;
            self.pass(seconds);
            self.working = false;
        }

        fn answer(&mut self) {
            self.print("● Done, the login works.\n");
        }

        /// The person writes a prompt and sends it.
        fn person(&mut self, prompt: &str, seconds: i64) {
            self.drafting = true;
            self.pass(5);
            self.send_draft(prompt, seconds);
        }

        fn send_draft(&mut self, prompt: &str, seconds: i64) {
            self.drafting = false;
            self.sent = true;
            self.work(prompt, seconds);
        }

        fn limit(&mut self, text: &str) {
            self.print(&format!("  ⎿  {text}\n"));
        }

        /// The person sends something like `/model` that starts no work.
        fn command(&mut self) {
            self.drafting = true;
            self.pass(5);
            self.drafting = false;
            self.sent = true;
            self.print("❯ /model\n  ⎿  Set model to Opus\n");
            self.pass(1);
        }
    }

    fn say(text: &str) -> Act {
        Act::Say(text.into())
    }

    fn at_three() -> i64 {
        local(2026, 12, 22, 15, 0)
    }

    fn stopped(reason: Stop) -> Phase {
        Phase::Stopped { reason }
    }

    #[test]
    fn a_whole_night_from_the_first_prompt_to_the_last_repeat() {
        let mut terminal = Terminal::new(repeating(2));
        // A fresh terminal has not finished anything.
        terminal.pass(600);
        terminal.person("fix the login", 60);
        terminal.limit(THREE);
        terminal.pass(4);
        assert_eq!(terminal.autonomy.phase(), &Phase::Watching);
        terminal.pass(1);
        let until = Some(at_three());
        assert_eq!(terminal.autonomy.phase(), &Phase::Waiting { until });

        assert_eq!(terminal.next_act().1, say(CONTINUE));
        assert_eq!(terminal.now, at_three() + 60);
        assert_eq!(terminal.autonomy.phase(), &Phase::Watching);
        terminal.work(CONTINUE, 300);
        for round in 0..2 {
            terminal.answer();
            assert_eq!(terminal.next_act(), (10, say("Check it again.")));
            assert_eq!(terminal.autonomy.sent(), 2 + round);
            assert_eq!(terminal.autonomy.repeats(), 1 + round);
            terminal.work("Check it again.", 100);
        }
        terminal.answer();
        terminal.pass(9);
        assert_eq!(terminal.autonomy.phase(), &Phase::Watching);
        terminal.pass(1);
        assert_eq!(terminal.autonomy.phase(), &stopped(Stop::RepeatsDone));
        terminal.pass(DAY);
        assert_eq!(terminal.autonomy.phase(), &Phase::Watching);
        assert_eq!(terminal.autonomy.sent(), 3);
    }

    #[test]
    fn nothing_is_sent_while_the_person_writes() {
        let mut terminal = Terminal::new(repeating(3));
        terminal.person("fix the login", 60);
        terminal.limit(THREE);
        terminal.pass(60);
        terminal.drafting = true;
        terminal.pass(3 * HOUR);
        assert_eq!(terminal.autonomy.phase(), &Phase::NeedsYou);
        // They sent it, and the agent works on that: the wait is over.
        terminal.send_draft("something else", 30);
        assert_eq!(terminal.autonomy.phase(), &Phase::Watching);
        // The same at the end of the work.
        terminal.answer();
        terminal.drafting = true;
        terminal.pass(HOUR);
        terminal.send_draft("and this", 30);
        terminal.answer();
        assert_eq!(terminal.next_act(), (10, say("Check it again.")));
    }

    #[test]
    fn a_draft_at_the_reset_needs_the_person() {
        let mut terminal = Terminal::new(keep_going());
        terminal.person("fix the login", 60);
        terminal.limit(THREE);
        terminal.pass(60);
        terminal.drafting = true;
        terminal.now = at_three() - 60;
        terminal.pass(60);
        assert!(matches!(terminal.autonomy.phase(), Phase::Waiting { .. }));
        terminal.pass(HOUR);
        assert_eq!(terminal.autonomy.phase(), &Phase::NeedsYou);
        // They take it back, and it goes on.
        terminal.drafting = false;
        assert_eq!(terminal.next_act().1, say(CONTINUE));
    }

    #[test]
    fn a_reset_late_on_the_same_day_is_waited_for() {
        // Codex leaves out the day when the reset is on the same one.
        let mut terminal = Terminal::new(keep_going());
        terminal.now = local(2026, 12, 22, 0, 30);
        terminal.person("fix the login", 60);
        terminal.limit("You've hit your usage limit. Try again at 11:00 PM.");
        assert_eq!(terminal.next_act().1, say(CONTINUE));
        assert_eq!(terminal.now, local(2026, 12, 22, 23, 1));
    }

    #[test]
    fn a_limit_first_seen_long_after_its_reset_is_over() {
        let mut terminal = Terminal::new(Plan::default());
        terminal.person("fix the login", 60);
        terminal.limit(THREE);
        terminal.pass(6 * HOUR);
        terminal.autonomy.set_plan(keep_going());
        let (seconds, act) = terminal.next_act();
        assert_eq!(act, say(CONTINUE));
        assert!(seconds <= 120, "{seconds}");
    }

    /// The limit came at ten in the evening, with the mode off. Nobody looks
    /// at a quiet terminal then. In the morning the person switches it on.
    fn on_in_the_morning(terminal: &mut Terminal, quiet_ms: u64) -> (i64, Act) {
        terminal.now = local(2026, 12, 23, 8, 0);
        terminal.quiet_ms = quiet_ms;
        terminal.autonomy.set_plan(keep_going());
        terminal.next_act()
    }

    #[test]
    fn a_limit_from_the_night_is_over_in_the_morning() {
        let mut terminal = Terminal::new(Plan::default());
        terminal.now = local(2026, 12, 22, 22, 0);
        terminal.person("fix the login", 60);
        terminal.limit("You've hit your limit · resets 3am");
        terminal.pass(10);
        // The clock of the output stands still while the computer sleeps, and
        // the agent draws itself anew when the person comes back.
        for quiet_ms in [10_000, 1_000] {
            let (seconds, act) = on_in_the_morning(&mut terminal.clone(), quiet_ms);
            assert_eq!(act, say(CONTINUE));
            assert!(seconds <= 120, "{} hours", seconds / HOUR);
        }
    }

    #[test]
    fn a_limit_from_the_night_is_over_when_its_menu_is_closed() {
        let mut terminal = Terminal::new(Plan::default());
        terminal.now = local(2026, 12, 22, 22, 0);
        terminal.person("fix the login", 60);
        terminal.limit("You've hit your limit · resets 3am");
        terminal.menu = Some(LIMIT_MENU);
        terminal.pass(10);
        terminal.menu = None;
        let (seconds, act) = on_in_the_morning(&mut terminal, 1_000);
        assert_eq!(act, say(CONTINUE));
        assert!(seconds <= 120, "{} hours", seconds / HOUR);
    }

    #[test]
    fn a_limit_from_the_night_is_over_after_a_command_of_the_shell() {
        for menu in [None, Some(LIMIT_MENU)] {
            let mut terminal = Terminal::new(Plan::default());
            terminal.now = local(2026, 12, 22, 22, 0);
            terminal.person("fix the login", 60);
            terminal.limit("You've hit your limit · resets 3am");
            terminal.menu = menu;
            terminal.pass(10);
            terminal.menu = None;
            terminal.now = local(2026, 12, 23, 7, 59);
            terminal.sent = true;
            terminal.print("! git status\n  ⎿  On branch main\n");
            terminal.pass(10);
            let (seconds, act) = on_in_the_morning(&mut terminal, 1_000);
            assert_eq!(act, say(CONTINUE));
            assert!(seconds <= 120, "{} hours", seconds / HOUR);
        }
    }

    #[test]
    fn the_same_words_after_another_prompt_are_a_new_limit() {
        let mut terminal = Terminal::new(Plan::default());
        terminal.now = local(2026, 12, 22, 22, 0);
        terminal.person("fix the login", 60);
        terminal.limit("You've hit your limit · resets 3am");
        terminal.pass(10);
        // The next evening the answer is there before anyone sees it work.
        terminal.now = local(2026, 12, 23, 22, 0);
        terminal.sent = true;
        terminal.print("❯ go on\n\n  ⎿  You've hit your limit · resets 3am\n");
        terminal.pass(10);
        terminal.autonomy.set_plan(keep_going());
        assert_eq!(terminal.next_act().1, say(CONTINUE));
        assert_eq!(terminal.now, local(2026, 12, 24, 3, 1));
    }

    #[test]
    fn a_draft_taken_back_does_not_end_the_wait() {
        let mut terminal = Terminal::new(keep_going());
        terminal.person("fix the login", 60);
        terminal.limit(THREE);
        terminal.pass(60);
        terminal.drafting = true;
        terminal.pass(2);
        terminal.drafting = false;
        assert_eq!(terminal.next_act().1, say(CONTINUE));
        assert_eq!(terminal.now, at_three() + 60);
    }

    #[test]
    fn a_command_at_the_limit_does_not_end_the_wait() {
        let mut terminal = Terminal::new(keep_going());
        terminal.person("fix the login", 60);
        terminal.limit(THREE);
        terminal.pass(60);
        terminal.command();
        terminal.pass(60);
        let until = Some(at_three());
        assert_eq!(terminal.autonomy.phase(), &Phase::Waiting { until });
        assert_eq!(terminal.next_act().1, say(CONTINUE));
        assert!(terminal.now >= at_three());
    }

    #[test]
    fn a_command_after_the_work_does_not_end_the_repeat() {
        for before in [true, false] {
            let mut terminal = Terminal::new(keep_going());
            terminal.person("fix the login", 60);
            terminal.answer();
            if before {
                terminal.autonomy.set_plan(repeating(2));
            } else {
                terminal.pass(60);
            }
            terminal.command();
            terminal.command();
            terminal.autonomy.set_plan(repeating(2));
            let (seconds, act) = terminal.next_act();
            assert_eq!(act, say("Check it again."), "{before}");
            assert!((NO_REACTION..=NO_REACTION + 10).contains(&seconds));
            // The next one waits for work again.
            terminal.pass(HOUR);
            assert_eq!(terminal.autonomy.phase(), &Phase::NeedsYou);
        }

        // Nothing was finished before it.
        let mut terminal = Terminal::new(repeating(2));
        terminal.command();
        terminal.pass(DAY);
        // The agent's question is still the person's to answer.
        let mut terminal = Terminal::new(repeating(2));
        terminal.person("fix the login", 60);
        terminal.print("● Which database should I use?\n");
        terminal.pass(60);
        terminal.command();
        terminal.pass(DAY);
    }

    #[test]
    fn a_command_leaves_an_open_question_to_the_person() {
        for (said, on_before) in [
            ("● Done. Want me to add tests as well?\n", true),
            ("● Done. Want me to add tests as well?\n", false),
            ("  ⎿  Interrupted · What should Claude do instead?\n", true),
        ] {
            let plan = if on_before {
                repeating(2)
            } else {
                Plan::default()
            };
            let mut terminal = Terminal::new(plan);
            terminal.person("fix the login", 60);
            terminal.print(said);
            terminal.pass(60);
            terminal.command();
            terminal.autonomy.set_plan(repeating(2));
            terminal.pass(HOUR);
            assert_eq!(terminal.autonomy.phase(), &Phase::NeedsYou, "{said}");
            // Once it works again, everything goes on.
            terminal.person("yes", 60);
            terminal.answer();
            assert_eq!(terminal.next_act().1, say("Check it again."), "{said}");
        }
    }

    #[test]
    fn a_command_after_a_prompt_that_started_nothing_leaves_it_open() {
        let mut terminal = Terminal::new(repeating(2));
        terminal.person("fix the login", 60);
        terminal.answer();
        assert_eq!(terminal.next_act().1, say("Check it again."));
        terminal.print("❯ Check it again.\n  ⎿  Please run /login\n");
        terminal.pass(HOUR);
        assert_eq!(terminal.autonomy.phase(), &Phase::NeedsYou);
        terminal.command();
        terminal.pass(HOUR);
        assert_eq!(terminal.autonomy.phase(), &Phase::NeedsYou);
    }

    /// The person stopped it so soon that no look saw it work.
    #[test]
    fn a_command_after_a_stop_does_not_bring_the_repeat_back() {
        let mut terminal = Terminal::new(repeating(2));
        terminal.person("fix the login", 60);
        terminal.answer();
        terminal.drafting = true;
        terminal.pass(5);
        terminal.drafting = false;
        terminal.sent = true;
        terminal.print("❯ and the logout\n  ⎿  Interrupted · What should Claude do instead?\n");
        terminal.pass(60);
        assert_eq!(terminal.autonomy.phase(), &Phase::NeedsYou);
        terminal.command();
        terminal.pass(HOUR);
        assert_eq!(terminal.autonomy.phase(), &Phase::NeedsYou);
    }

    #[test]
    fn a_conversation_that_was_cleared_at_the_limit_is_not_continued() {
        for command in ["/clear", "/new"] {
            let mut terminal = Terminal::new(keep_going());
            terminal.person("fix the login", 60);
            terminal.limit(THREE);
            terminal.pass(60);
            terminal.lines = vec!["Welcome back!".into(), String::new()];
            terminal.print(&format!("❯ {command}\n  ⎿  (no content)\n"));
            terminal.sent = true;
            terminal.pass(2 * HOUR);
            assert_eq!(terminal.autonomy.phase(), &Phase::Watching, "{command}");
        }
    }

    #[test]
    fn a_limit_above_a_command_still_counts_when_the_mode_is_switched_on() {
        for on_before in [true, false] {
            let plan = if on_before {
                keep_going()
            } else {
                Plan::default()
            };
            let mut terminal = Terminal::new(plan);
            terminal.person("fix the login", 60);
            terminal.limit(THREE);
            terminal.pass(60);
            terminal.command();
            terminal.pass(60);
            terminal.autonomy.set_plan(Plan::default());
            terminal.pass(5);
            terminal.autonomy.set_plan(keep_going());
            terminal.pass(60);
            let until = Some(at_three());
            assert_eq!(
                terminal.autonomy.phase(),
                &Phase::Waiting { until },
                "{on_before}"
            );
            assert_eq!(terminal.next_act().1, say(CONTINUE));
            assert!(terminal.now >= at_three());
            // It continues once.
            terminal.print("❯ Continue\n");
            terminal.pass(DAY);
        }

        // The person went on, or began a new conversation.
        for cleared in [true, false] {
            let mut terminal = Terminal::new(Plan::default());
            terminal.person("fix the login", 60);
            terminal.limit(THREE);
            terminal.pass(60);
            if cleared {
                terminal.lines = vec!["❯ /clear".into(), String::new()];
                terminal.sent = true;
                terminal.pass(60);
            } else {
                terminal.person("go on", 60);
                terminal.answer();
            }
            terminal.command();
            terminal.autonomy.set_plan(keep_going());
            terminal.pass(DAY);
        }
    }

    #[test]
    fn the_menu_of_the_next_limit_is_closed_as_well() {
        let mut terminal = Terminal::new(keep_going());
        terminal.person("fix the login", 60);
        terminal.limit(THREE);
        terminal.menu = Some(LIMIT_MENU);
        assert_eq!(terminal.next_act().1, Act::Press(ESCAPE));
        terminal.menu = None;
        terminal.quiet_ms = 0;
        terminal.pass(2);
        // The person is quicker than Keebye, and the limit still stands.
        terminal.drafting = true;
        terminal.pass(60);
        terminal.drafting = false;
        terminal.sent = true;
        terminal.print("❯ and the logout\n");
        terminal.limit("You've hit your limit · resets 5pm");
        terminal.menu = Some(LIMIT_MENU);
        terminal.pass(60);
        assert_eq!(terminal.next_act().1, Act::Press(ESCAPE));
    }

    #[test]
    fn a_draft_taken_back_lets_the_repeat_go_on() {
        for draft_during_the_work in [true, false] {
            let mut terminal = Terminal::new(repeating(3));
            terminal.person("fix the login", 60);
            if draft_during_the_work {
                terminal.working = true;
                terminal.drafting = true;
                terminal.pass(5);
                terminal.drafting = false;
                terminal.pass(60);
                terminal.working = false;
                terminal.answer();
            } else {
                terminal.answer();
                terminal.pass(3);
                terminal.drafting = true;
                terminal.pass(HOUR);
                terminal.drafting = false;
            }
            assert_eq!(terminal.next_act(), (10, say("Check it again.")));
        }
    }

    #[test]
    fn a_draft_in_the_way_of_the_repeat_needs_the_person() {
        let mut terminal = Terminal::new(repeating(1));
        terminal.person("fix the login", 60);
        terminal.answer();
        terminal.drafting = true;
        terminal.pass(5);
        assert_eq!(terminal.autonomy.phase(), &Phase::Watching);
        terminal.pass(HOUR);
        assert_eq!(terminal.autonomy.phase(), &Phase::NeedsYou);
        // They send it, and the agent works on that.
        terminal.send_draft("and the logout", 60);
        assert_eq!(terminal.autonomy.phase(), &Phase::Watching);
        terminal.answer();
        assert_eq!(terminal.next_act().1, say("Check it again."));
        // Nothing is left that a draft could hold back.
        terminal.work("Check it again.", 60);
        terminal.answer();
        terminal.drafting = true;
        terminal.pass(HOUR);
        assert_eq!(terminal.autonomy.phase(), &Phase::Watching);
    }

    #[test]
    fn a_draft_in_the_way_stays_the_same_news_while_it_grows() {
        let mut terminal = Terminal::new(Plan {
            keep_going: true,
            ..repeating(3)
        });
        let grows = |terminal: &mut Terminal| {
            for _ in 0..5 {
                terminal.quiet_ms = 0;
                terminal.pass(20);
                assert_eq!(terminal.autonomy.phase(), &Phase::NeedsYou);
                terminal.quiet_ms = 0;
                terminal.pass(1);
                assert_eq!(terminal.autonomy.phase(), &Phase::NeedsYou);
            }
        };
        terminal.person("fix the login", 60);
        terminal.answer();
        terminal.drafting = true;
        terminal.pass(20);
        grows(&mut terminal);
        // The same at a limit, once its reset is due.
        terminal.send_draft("and the logout", 60);
        terminal.limit(THREE);
        terminal.pass(60);
        terminal.drafting = true;
        terminal.now = at_three() - 60;
        terminal.pass(60);
        assert!(matches!(terminal.autonomy.phase(), Phase::Waiting { .. }));
        terminal.pass(120);
        grows(&mut terminal);
        // Without the plan it holds nothing back.
        terminal.autonomy.set_plan(Plan::default());
        assert_eq!(terminal.autonomy.phase(), &Phase::Off);
    }

    #[test]
    fn a_question_is_left_to_the_person_at_every_point() {
        let mut terminal = Terminal::new(repeating(1));
        let ask = |terminal: &mut Terminal, seconds| {
            terminal.quiet_ms = 0;
            terminal.menu = Some(PROCEED);
            terminal.pass(seconds);
            assert_eq!(terminal.autonomy.phase(), &Phase::NeedsYou);
            terminal.menu = None;
        };
        ask(&mut terminal, HOUR);
        terminal.person("fix the login", 60);
        ask(&mut terminal, 2 * DAY);
        terminal.work("go on", 60);
        terminal.now = NOW;
        terminal.limit(THREE);
        terminal.pass(60);
        ask(&mut terminal, 2 * HOUR);
        assert_eq!(terminal.next_act().1, say(CONTINUE));
        ask(&mut terminal, HOUR);
        terminal.work(CONTINUE, 60);
        terminal.answer();
        terminal.pass(9);
        ask(&mut terminal, HOUR);
        assert_eq!(terminal.next_act().1, say("Check it again."));
    }

    /// Between the limit and its reset something happens that is the person's.
    fn at_the_limit() -> Terminal {
        let mut terminal = Terminal::new(Plan {
            keep_going: true,
            ..repeating(3)
        });
        terminal.person("fix the login", 60);
        terminal.limit(THREE);
        terminal.pass(60);
        let until = Some(at_three());
        assert_eq!(terminal.autonomy.phase(), &Phase::Waiting { until });
        terminal
    }

    #[test]
    fn a_question_or_a_consent_prompt_after_a_limit_is_never_answered() {
        for screen in QUESTION_SCREENS {
            let mut terminal = at_the_limit();
            terminal.quiet_ms = 0;
            terminal.menu = Some(screen);
            // Through the reset and the next one.
            terminal.pass(2 * DAY);
            assert_eq!(terminal.autonomy.phase(), &Phase::NeedsYou, "{screen}");
            assert_eq!(terminal.autonomy.attempts(), 0, "{screen}");
        }
        // It opens in the very moment Keebye would go on.
        let mut terminal = at_the_limit();
        let due = terminal.clone_at_next_act();
        for screen in QUESTION_SCREENS {
            let mut terminal = due.clone();
            terminal.menu = Some(screen);
            terminal.pass(DAY);
            assert_eq!(terminal.autonomy.attempts(), 0, "{screen}");
        }
    }

    #[test]
    fn nothing_is_sent_after_a_program_that_ended_at_its_limit() {
        let mut terminal = at_the_limit();
        terminal.autonomy.closed();
        terminal.pass(2 * DAY);
        let reason = Stop::AgentClosed;
        assert_eq!(terminal.autonomy.phase(), &stopped(reason));
        assert_eq!(terminal.autonomy.attempts(), 0);
    }

    #[test]
    fn a_stop_at_the_limit_lasts_until_the_person_goes_on() {
        // Autonomous mode is switched off.
        let mut terminal = at_the_limit();
        terminal.autonomy.set_plan(Plan::default());
        terminal.pass(2 * DAY);
        assert_eq!(terminal.autonomy.phase(), &Phase::Off);
        assert_eq!(terminal.autonomy.attempts(), 0);

        // The agent went on, and the person stops it with Escape.
        let mut terminal = at_the_limit();
        assert_eq!(terminal.next_act().1, say(CONTINUE));
        terminal.work(CONTINUE, 60);
        terminal.print("  ⎿  Interrupted · What should Claude do instead?\n");
        terminal.pass(2 * DAY);
        assert_eq!(terminal.autonomy.phase(), &Phase::NeedsYou);
        assert_eq!(terminal.autonomy.attempts(), 1);
    }

    #[test]
    fn an_agent_that_continues_by_itself_is_left_alone() {
        let text = "Usage limit reached · continuing automatically at 3pm · esc to cancel";
        let mut terminal = Terminal::new(keep_going());
        terminal.person("fix the login", 60);
        terminal.limit(text);
        terminal.pass(at_three() + 20 - terminal.now);
        let until = Some(at_three());
        assert_eq!(terminal.autonomy.phase(), &Phase::Waiting { until });
        terminal.working = true;
        terminal.pass(100);
        assert_eq!(terminal.autonomy.phase(), &Phase::Watching);
        terminal.working = false;
        terminal.answer();
        terminal.pass(DAY);
        assert_eq!(terminal.autonomy.sent(), 0);

        // Unless it does not.
        let mut terminal = Terminal::new(keep_going());
        terminal.person("fix the login", 60);
        terminal.limit(text);
        assert_eq!(terminal.next_act().1, say(CONTINUE));
        assert_eq!(terminal.now, at_three() + 180);
    }

    /// Continues until the machine stops, with this limit after so much work.
    fn limits_until_stopped(text: &str, work: i64) -> (Vec<i64>, Terminal) {
        let mut terminal = Terminal::new(keep_going());
        terminal.person("fix the login", 60);
        let mut waits = Vec::new();
        loop {
            terminal.limit(text);
            terminal.pass(5);
            if terminal.autonomy.phase() == &stopped(Stop::TooManyLimits) {
                terminal.pass(DAY);
                return (waits, terminal);
            }
            let (seconds, act) = terminal.next_act();
            assert_eq!(act, say(CONTINUE));
            waits.push(seconds + 5);
            terminal.work(CONTINUE, work);
        }
    }

    #[test]
    fn limits_in_a_row_stop_the_machine() {
        let (waits, _) = limits_until_stopped("You've hit your limit · resets in 9m", 2);
        assert_eq!(waits, [9 * 60 + 60; 2]);
        let (waits, _) = limits_until_stopped(NO_TIME, 2);
        assert_eq!(waits[0], 30 * 60 + 5);
        assert_eq!(waits[1..], [HOUR + 5; 10]);
        // Work in between makes them a new row, but not without an end.
        let (waits, terminal) = limits_until_stopped("You've hit your limit · resets in 9m", 60);
        assert_eq!(waits.len(), 20);
        assert_eq!(terminal.autonomy.sent(), 20);
    }

    #[test]
    fn limits_that_come_back_at_once_are_told_apart() {
        // The service refuses before the next look, and after a few rounds the
        // whole screen is the same as before.
        for rows in [24, 12] {
            let mut terminal = Terminal::new(keep_going());
            terminal.rows = rows;
            terminal.person("fix the login", 60);
            for _ in 0..11 {
                terminal.limit(NO_TIME);
                terminal.pass(5);
                assert_eq!(terminal.autonomy.phase(), &Phase::Waiting { until: None });
                assert_eq!(terminal.next_act().1, say(CONTINUE));
                terminal.print(&format!("❯ {CONTINUE}\n"));
            }
            terminal.limit(NO_TIME);
            terminal.pass(5);
            assert_eq!(terminal.autonomy.phase(), &stopped(Stop::TooManyLimits));
        }

        // A continue text that stays in the input line is not sent again.
        let mut terminal = Terminal::new(keep_going());
        terminal.person("fix the login", 60);
        for _ in 0..2 {
            terminal.limit(NO_TIME);
            assert_eq!(terminal.next_act().1, say(CONTINUE));
            terminal.print(&format!("❯ {CONTINUE}\n"));
        }
        terminal.lines.pop();
        terminal.menu = Some(
            "────────\n❯ Continue exactly where you left off. Do not redo finished steps.\n────────",
        );
        terminal.quiet_ms = 0;
        terminal.pass(DAY);
        assert_eq!(terminal.autonomy.phase(), &Phase::NeedsYou);
    }

    #[test]
    fn a_reset_time_that_was_wrong_is_not_tried_again_at_once() {
        let mut terminal = Terminal::new(keep_going());
        terminal.person("fix the login", 60);
        terminal.limit(THREE);
        terminal.next_act();
        terminal.work(CONTINUE, 2);
        terminal.limit(THREE);
        terminal.pass(5);
        assert_eq!(terminal.autonomy.phase(), &Phase::Waiting { until: None });
        assert_eq!(terminal.next_act(), (HOUR, say(CONTINUE)));
    }

    #[test]
    fn a_screen_that_never_changes_is_answered_once() {
        for text in [THREE, NO_TIME] {
            let mut terminal = Terminal::new(repeating(5));
            terminal.person("fix the login", 60);
            terminal.limit(text);
            assert_eq!(terminal.next_act().1, say(CONTINUE));
            terminal.pass(179);
            assert_eq!(terminal.autonomy.phase(), &Phase::Watching);
            terminal.pass(2 * DAY);
            assert_eq!(terminal.autonomy.phase(), &Phase::NeedsYou);
            // The person helps, and it goes on.
            terminal.person("continue", 60);
            assert_eq!(terminal.autonomy.phase(), &Phase::Watching);
            terminal.answer();
            assert_eq!(terminal.next_act(), (10, say("Check it again.")));
        }
    }

    #[test]
    fn a_clock_that_jumps_sends_nothing_early() {
        // The computer slept through the reset.
        let mut terminal = Terminal::new(keep_going());
        terminal.person("fix the login", 60);
        terminal.limit(THREE);
        terminal.pass(60);
        terminal.now += 8 * HOUR;
        terminal.pass(1);
        assert_eq!(terminal.next_act(), (60, say(CONTINUE)));

        // The clock was eight hours ahead and is put right.
        let mut terminal = Terminal::new(keep_going());
        terminal.now += 8 * HOUR;
        terminal.person("fix the login", 60);
        terminal.limit("You've hit your limit · resets in 2h");
        terminal.pass(60);
        terminal.now -= 8 * HOUR;
        let (seconds, act) = terminal.next_act();
        assert_eq!(act, say(CONTINUE));
        assert!((seconds - 2 * HOUR).abs() < 180, "{seconds}");

        // The same without a time on the screen.
        let mut terminal = Terminal::new(keep_going());
        terminal.person("fix the login", 60);
        terminal.limit(NO_TIME);
        terminal.pass(60);
        terminal.now -= 8 * HOUR;
        terminal.pass(1);
        let (seconds, _) = terminal.next_act();
        assert!((seconds - 29 * 60).abs() < 60, "{seconds}");
    }

    #[test]
    fn the_menu_of_the_limit_is_closed_before_going_on() {
        let mut terminal = Terminal::new(keep_going());
        terminal.person("fix the login", 60);
        terminal.limit(THREE);
        terminal.menu = Some(LIMIT_MENU);
        assert_eq!(terminal.next_act().1, Act::Press("\x1b"));
        assert_eq!(terminal.now, at_three() + 60);
        terminal.menu = None;
        terminal.quiet_ms = 0;
        assert_eq!(terminal.next_act(), (5, say(CONTINUE)));

        // A menu that stays is not answered.
        let mut terminal = Terminal::new(keep_going());
        terminal.person("fix the login", 60);
        terminal.menu = Some(LIMIT_MENU);
        assert_eq!(terminal.next_act().1, Act::Press("\x1b"));
        terminal.pass(DAY);
        assert_eq!(terminal.autonomy.phase(), &Phase::NeedsYou);

        // Without the plan for it the menu is a question like any other.
        let mut terminal = Terminal::new(Plan {
            keep_going: false,
            ..repeating(2)
        });
        terminal.person("fix the login", 60);
        terminal.menu = Some(LIMIT_MENU);
        terminal.pass(DAY);
        assert_eq!(terminal.autonomy.phase(), &Phase::NeedsYou);
    }

    #[test]
    fn a_person_who_does_not_want_to_wait_gets_past_the_menu_at_once() {
        let mut terminal = Terminal::new(keep_going());
        assert!(!terminal.autonomy.continue_now());
        terminal.person("fix the login", 60);
        terminal.limit(THREE);
        terminal.menu = Some(LIMIT_MENU);
        terminal.pass(600);
        assert!(terminal.autonomy.continue_now());
        assert_eq!(terminal.wait(1), Act::Press("\x1b"));
        terminal.menu = None;
        terminal.quiet_ms = 0;
        assert_eq!(terminal.next_act(), (5, say(CONTINUE)));
        assert!(!terminal.autonomy.continue_now());
        // The next limit waits for its own reset again.
        terminal.work(CONTINUE, 60);
        terminal.limit(THREE);
        terminal.pass(600);
        let until = Some(at_three());
        assert_eq!(terminal.autonomy.phase(), &Phase::Waiting { until });
    }

    #[test]
    fn an_agent_may_take_a_moment_to_close_the_menu_of_the_limit() {
        let mut terminal = Terminal::new(keep_going());
        terminal.person("fix the login", 60);
        terminal.limit(THREE);
        terminal.menu = Some(LIMIT_MENU);
        terminal.pass(600);
        assert!(terminal.autonomy.continue_now());
        assert_eq!(terminal.wait(1), Act::Press("\x1b"));
        let until = Some(at_three());
        for _ in 0..5 {
            // They can also click again.
            terminal.autonomy.continue_now();
            terminal.pass(1);
            assert_eq!(terminal.autonomy.phase(), &Phase::Waiting { until });
        }
        terminal.menu = None;
        terminal.quiet_ms = 0;
        assert_eq!(terminal.next_act(), (5, say(CONTINUE)));
    }

    #[test]
    fn a_limit_ends_the_repeats_unless_it_may_wait() {
        for (text, phase) in [
            (THREE, Phase::NeedsYou),
            (MODEL[0], Phase::NeedsYou),
            (PAY[0], stopped(Stop::AccountProblem)),
            (HARMLESS[1], Phase::Watching),
        ] {
            let mut terminal = Terminal::new(Plan {
                keep_going: false,
                ..repeating(2)
            });
            terminal.person("fix the login", 60);
            terminal.limit(text);
            terminal.pass(DAY);
            assert_eq!(terminal.autonomy.phase(), &phase, "{text}");
        }
    }

    #[test]
    fn without_a_plan_only_questions_are_noticed() {
        let mut terminal = Terminal::new(Plan::default());
        terminal.person("fix the login", 60);
        terminal.limit(THREE);
        terminal.pass(DAY);
        assert_eq!(terminal.autonomy.phase(), &Phase::Off);
        for menu in [PROCEED, LIMIT_MENU] {
            terminal.menu = Some(menu);
            terminal.quiet_ms = 0;
            terminal.pass(1);
            assert_eq!(terminal.autonomy.phase(), &Phase::NeedsYou);
            terminal.menu = None;
            terminal.pass(1);
            assert_eq!(terminal.autonomy.phase(), &Phase::Off);
        }
        terminal.autonomy.closed();
        assert_eq!(terminal.autonomy.phase(), &Phase::Off);

        terminal.autonomy = Autonomy::new(Agent::Shell, repeating(5));
        terminal.person("fix the login", 60);
        terminal.limit(THREE);
        terminal.pass(DAY);
        assert_eq!(terminal.autonomy.phase(), &Phase::Off);
    }

    #[test]
    fn a_new_plan_starts_the_count_again() {
        let mut terminal = Terminal::new(Plan::default());
        terminal.person("fix the login", 60);
        terminal.answer();
        terminal.pass(60);
        // Switched on after the agent has finished.
        terminal.autonomy.set_plan(repeating(1));
        assert_eq!(terminal.next_act().1, say("Check it again."));
        terminal.work("Check it again.", 60);
        // The same prompt with one more round keeps its count, a switch too.
        terminal.autonomy.set_plan(Plan {
            keep_going: false,
            ..repeating(1)
        });
        terminal.answer();
        terminal.pass(60);
        assert_eq!(terminal.autonomy.phase(), &Phase::Off);
        terminal.autonomy.set_plan(repeating(1));
        assert_eq!(terminal.autonomy.sent(), 0);
        assert_eq!(terminal.autonomy.phase(), &Phase::Watching);
        terminal.person("go on", 60);
        terminal.answer();
        assert_eq!(terminal.next_act().1, say("Check it again."));

        for (prompt, times) in [(" \n", 3), ("Again", 0)] {
            let repeat = Some(Repeat {
                prompt: prompt.into(),
                times,
            });
            let plan = Plan {
                keep_going: false,
                repeat,
            };
            assert_eq!(Autonomy::new(Agent::Codex, plan).phase(), &Phase::Off);
        }
    }

    #[test]
    fn a_repeat_added_after_the_agent_has_finished_starts_at_once() {
        // Whatever ended the turn: the work alone, a limit in between, or the
        // last repeat of an earlier plan.
        let finished = |plan: Plan, limit: bool, ends: usize| {
            let mut terminal = Terminal::new(plan);
            terminal.person("fix the login", 60);
            if limit {
                terminal.limit(THREE);
                assert_eq!(terminal.next_act().1, say(CONTINUE));
                terminal.work(CONTINUE, 60);
            }
            for _ in 0..ends {
                terminal.answer();
                assert_eq!(terminal.next_act().1, say("Check it again."));
                terminal.work("Check it again.", 60);
            }
            terminal.answer();
            terminal.pass(HOUR);
            terminal
        };
        for mut terminal in [
            finished(keep_going(), false, 0),
            finished(keep_going(), true, 0),
            finished(repeating(1), false, 1),
        ] {
            terminal.autonomy.set_plan(repeating(2));
            let before = terminal.now;
            assert_eq!(terminal.next_act().1, say("Check it again."));
            assert!(terminal.now - before < 60);
            assert_eq!(terminal.autonomy.repeats(), 1);
        }

        // Switching the other half off and on sends nothing.
        let mut terminal = finished(keep_going(), false, 0);
        terminal.autonomy.set_plan(Plan::default());
        terminal.autonomy.set_plan(keep_going());
        terminal.pass(HOUR);
        // A question that is open stays with the person.
        let mut terminal = finished(keep_going(), false, 0);
        terminal.person("and the logout", 60);
        terminal.menu = Some(PROCEED);
        terminal.quiet_ms = 0;
        terminal.pass(60);
        terminal.autonomy.set_plan(repeating(2));
        terminal.pass(HOUR);
        assert_eq!(terminal.autonomy.repeats(), 0);
    }

    #[test]
    fn at_most_fifty_repeats_are_sent() {
        let mut terminal = Terminal::new(repeating(u32::MAX));
        terminal.person("fix the login", 5);
        while terminal.autonomy.phase() == &Phase::Watching {
            terminal.answer();
            for _ in 0..10 {
                if terminal.wait(1) != Act::Nothing {
                    terminal.work("Check it again.", 5);
                    break;
                }
            }
        }
        assert_eq!(terminal.autonomy.sent(), 50);
        assert_eq!(terminal.autonomy.phase(), &stopped(Stop::RepeatsDone));
    }

    #[test]
    fn the_rest_of_the_plan_goes_on_after_the_last_repeat() {
        let after_repeats = |keep_going| {
            let mut terminal = Terminal::new(Plan {
                keep_going,
                ..repeating(1)
            });
            terminal.person("fix the login", 60);
            terminal.answer();
            assert_eq!(terminal.next_act().1, say("Check it again."));
            terminal.work("Check it again.", 60);
            terminal.answer();
            terminal.pass(60);
            assert_eq!(terminal.autonomy.plan().repeat, None);
            terminal
        };
        for keep_going in [true, false] {
            let mut terminal = after_repeats(keep_going);
            let rest = terminal.autonomy.phase().clone();
            assert!(!matches!(rest, Phase::Stopped { .. }), "{rest:?}");
            terminal.person("and the logout", 60);
            terminal.menu = Some(PROCEED);
            terminal.quiet_ms = 0;
            terminal.pass(60);
            assert_eq!(terminal.autonomy.phase(), &Phase::NeedsYou);
        }
        let mut terminal = after_repeats(true);
        terminal.person("and the logout", 60);
        terminal.limit(THREE);
        assert_eq!(terminal.next_act().1, say(CONTINUE));
        assert_eq!(terminal.now, at_three() + 60);
    }

    #[test]
    fn a_new_prompt_after_a_stop_is_watched_again() {
        let mut spent = Terminal::new(keep_going());
        spent.person("fix the login", 60);
        spent.limit(PAY[0]);
        spent.pass(60);
        assert_eq!(spent.autonomy.phase(), &stopped(Stop::AccountProblem));
        // A draft that was taken back changes nothing.
        spent.drafting = true;
        spent.pass(5);
        spent.drafting = false;
        spent.pass(HOUR);
        assert_eq!(spent.autonomy.phase(), &stopped(Stop::AccountProblem));

        let (_, limited) = limits_until_stopped(NO_TIME, 2);
        for mut terminal in [spent, limited] {
            // The old message may still stand above the new answer.
            terminal.person("go on", 60);
            terminal.answer();
            terminal.pass(60);
            assert_eq!(terminal.autonomy.phase(), &Phase::Watching);
            terminal.person("and the logout", 60);
            terminal.menu = Some(PROCEED);
            terminal.quiet_ms = 0;
            terminal.pass(60);
            assert_eq!(terminal.autonomy.phase(), &Phase::NeedsYou);
            terminal.menu = None;
            terminal.work("yes", 60);
            terminal.limit("You've hit your limit · resets in 9m");
            assert_eq!(terminal.next_act(), (9 * 60 + 60, say(CONTINUE)));
            terminal.work(CONTINUE, 60);
            terminal.limit(PAY[0]);
            terminal.pass(60);
            assert_eq!(terminal.autonomy.phase(), &stopped(Stop::AccountProblem));
        }
    }

    const FAILED: [Outcome; 2] = [Outcome::Unsent, Outcome::Uncertain];

    #[test]
    fn a_continue_that_did_not_arrive_is_not_sent_again() {
        for outcome in FAILED {
            let mut terminal = Terminal::new(keep_going());
            terminal.person("fix the login", 60);
            terminal.limit(THREE);
            terminal.outcome = outcome;
            assert_eq!(terminal.next_act().1, say(CONTINUE));
            assert_eq!(terminal.autonomy.phase(), &stopped(Stop::NotSent));
            // An attempt is not a prompt that was sent.
            assert_eq!(terminal.autonomy.attempts(), 1);
            assert_eq!(terminal.autonomy.sent(), 0);
            // The limit still stands there, also after the next reset.
            terminal.outcome = Outcome::Written;
            terminal.pass(2 * DAY);
            assert_eq!(terminal.autonomy.phase(), &stopped(Stop::NotSent));
            // The person gets it to work, and the next limit counts again.
            terminal.now = NOW;
            terminal.person("go on", 60);
            assert_eq!(terminal.autonomy.phase(), &Phase::Watching);
            terminal.limit("You've hit your limit · resets 4pm");
            assert_eq!(terminal.next_act().1, say(CONTINUE));
            assert_eq!(terminal.autonomy.sent(), 1);
        }
    }

    #[test]
    fn a_repeat_that_did_not_arrive_waits_for_the_person() {
        for (outcome, left) in [(Outcome::Unsent, 2), (Outcome::Uncertain, 1)] {
            let mut terminal = Terminal::new(repeating(2));
            terminal.person("fix the login", 60);
            terminal.answer();
            terminal.outcome = outcome;
            assert_eq!(terminal.next_act().1, say("Check it again."));
            assert_eq!(terminal.autonomy.repeats(), 0);
            assert_eq!(terminal.autonomy.repeats_gone(), 2 - left);
            assert_eq!(terminal.autonomy.sent(), 0);
            terminal.outcome = Outcome::Written;
            terminal.pass(DAY);
            assert_eq!(terminal.autonomy.phase(), &stopped(Stop::NotSent));
            // It goes on after the person's next prompt. One that may have
            // arrived is not made up for.
            terminal.person("and this", 30);
            for _ in 0..left {
                terminal.answer();
                assert_eq!(terminal.next_act().1, say("Check it again."));
                terminal.work("Check it again.", 30);
            }
            terminal.answer();
            terminal.pass(DAY);
            assert_eq!(terminal.autonomy.repeats(), left);
            assert_eq!(terminal.autonomy.attempts(), 1 + left);
            assert_eq!(terminal.autonomy.plan().repeat, None);
        }
    }

    #[test]
    fn a_key_that_did_not_arrive_is_not_followed_by_a_prompt() {
        for outcome in FAILED {
            let mut terminal = Terminal::new(keep_going());
            terminal.person("fix the login", 60);
            terminal.limit(THREE);
            terminal.menu = Some(LIMIT_MENU);
            terminal.outcome = outcome;
            assert_eq!(terminal.next_act().1, Act::Press("\x1b"));
            assert_eq!(terminal.autonomy.phase(), &stopped(Stop::NotSent));
            assert_eq!(terminal.autonomy.attempts(), 0);
            terminal.pass(DAY);
            terminal.menu = None;
            terminal.pass(DAY);
            assert_eq!(terminal.autonomy.sent(), 0);
        }
    }

    #[test]
    fn nothing_is_done_while_an_act_is_on_its_way() {
        let mut terminal = Terminal::new(repeating(3));
        terminal.person("fix the login", 60);
        terminal.answer();
        let screen = terminal.screen();
        let look = |autonomy: &mut Autonomy, later: i64| {
            autonomy.observe(&Seen {
                now: terminal.now + later,
                utc_offset: EET,
                screen: &screen,
                quiet_ms: 1000 * later.unsigned_abs(),
                drafting: false,
                sent: false,
            })
        };
        let mut autonomy = terminal.autonomy.clone();
        assert_eq!(look(&mut autonomy, 12), say("Check it again."));
        assert!(autonomy.is_acting());
        for later in 13..600 {
            assert_eq!(look(&mut autonomy, later), Act::Nothing);
        }
        assert_eq!((autonomy.attempts(), autonomy.sent()), (1, 0));
        autonomy.told(Outcome::Written);
        // Only the first word counts.
        autonomy.told(Outcome::Unsent);
        assert!(!autonomy.is_acting());
        assert_eq!((autonomy.attempts(), autonomy.sent()), (1, 1));
        assert_eq!(autonomy.phase(), &Phase::Watching);
    }

    #[test]
    fn an_act_that_was_held_back_never_happened() {
        for plan in [keep_going(), repeating(1)] {
            let mut terminal = Terminal::new(plan.clone());
            terminal.person("fix the login", 60);
            let text = if plan.keep_going {
                terminal.limit(THREE);
                CONTINUE
            } else {
                terminal.answer();
                "Check it again."
            };
            terminal.outcome = Outcome::HeldBack;
            assert_eq!(terminal.next_act().1, say(text));
            // It tries as often as it takes, and none of it counts.
            assert_eq!(terminal.next_act().1, say(text));
            assert_eq!(terminal.autonomy.attempts(), 0);
            assert_eq!(terminal.autonomy.plan(), &plan);
            terminal.outcome = Outcome::Written;
            assert_eq!(terminal.next_act().1, say(text));
            assert_eq!(terminal.autonomy.attempts(), 1);
            assert_eq!(terminal.autonomy.sent(), 1);
            terminal.pass(DAY);
            assert_eq!(terminal.autonomy.sent(), 1);
        }
    }

    #[test]
    fn a_plan_that_changes_while_an_act_is_on_its_way_is_kept() {
        for (outcome, sent) in [
            (Outcome::HeldBack, 0),
            (Outcome::Unsent, 0),
            (Outcome::Written, 1),
        ] {
            let mut terminal = Terminal::new(repeating(3));
            terminal.person("fix the login", 60);
            terminal.answer();
            let screen = terminal.screen();
            let mut autonomy = terminal.autonomy.clone();
            let mut later: i64 = 0;
            while !autonomy.is_acting() {
                later += 1;
                autonomy.observe(&Seen {
                    now: terminal.now + later,
                    utc_offset: EET,
                    screen: &screen,
                    quiet_ms: 1000 * later.unsigned_abs(),
                    drafting: false,
                    sent: false,
                });
            }
            let mut off = autonomy.clone();
            off.set_plan(Plan::default());
            off.told(outcome);
            assert_eq!(off.phase(), &Phase::Off, "{outcome:?}");
            assert_eq!(off.plan(), &Plan::default());
            // The new prompt has not been sent yet.
            let mut other = repeating(3);
            other.repeat.as_mut().unwrap().prompt = "Something else.".into();
            autonomy.set_plan(other.clone());
            autonomy.told(outcome);
            assert_eq!(autonomy.plan(), &other);
            assert_eq!(autonomy.repeats(), 0);
            assert_eq!(autonomy.sent(), sent);
        }
    }

    #[test]
    fn a_closed_program_ends_the_plan() {
        let mut terminal = Terminal::new(keep_going());
        terminal.person("fix the login", 60);
        terminal.autonomy.closed();
        terminal.limit(THREE);
        terminal.pass(DAY);
        assert_eq!(terminal.autonomy.phase(), &stopped(Stop::AgentClosed));
    }

    #[test]
    fn without_a_prompt_to_write_into_nothing_is_sent() {
        for something in [
            "The program shows something else.",
            "Settings\n\n  Theme  dark",
        ] {
            let mut terminal = Terminal::new(repeating(2));
            terminal.person("fix the login", 60);
            terminal.menu = Some(something);
            terminal.pass(DAY);
            terminal.now = NOW;
            terminal.limit(THREE);
            terminal.pass(2 * HOUR);
            assert_eq!(terminal.autonomy.phase(), &Phase::NeedsYou);
        }
    }

    #[test]
    fn the_prompt_of_each_agent_is_found() {
        let has = |agent, screen: &str| {
            let rows = rows_of(screen);
            prompt_at(agent, &rows[last_part(&rows)..]).is_some()
        };
        for text in ["Done.", "Done.\n\n✻ Baked for 3m 2s"] {
            assert!(has(Agent::Claude, &claude(text)));
            assert!(has(Agent::Claude, &boxed(text)));
            assert!(has(Agent::Codex, &codex(text)));
            let suggestion = claude(text).replace("❯ \n", "❯ run the tests\n");
            assert!(has(Agent::Claude, &suggestion));
        }
        for sent in ["", "\nReading files.", "\n\n  Settings\n  Theme\n  Model"] {
            let screen = format!("❯ fix the login{sent}\n");
            assert!(!has(Agent::Claude, &screen), "{screen}");
        }
        assert!(!has(
            Agent::Codex,
            "› fix it\n\n  Settings\n  Theme\n  Model"
        ));
        assert!(!has(Agent::Codex, "● Done."));
    }

    #[test]
    fn work_is_noticed_without_any_sign_for_it() {
        // The prompt came with the start, and nothing says "esc to interrupt".
        let mut terminal = Terminal::new(repeating(1));
        for _ in 0..10 {
            terminal.print("Loading the settings.");
            terminal.pass(1);
        }
        terminal.pass(60);
        terminal.print("❯ fix the login\n");
        for _ in 0..10 {
            terminal.print("● Reading a file.");
            terminal.pass(1);
        }
        assert_eq!(terminal.next_act().1, say("Check it again."));
    }

    #[test]
    fn an_agent_that_only_started_has_finished_nothing() {
        let ready = codex("")
            .replace("› fix the login", "")
            .replace("• I read src/login.ts and changed two lines.", "")
            .replace('■', "");
        let starting = format!("• Booting MCP server: docs (3s • esc to interrupt)\n{ready}");
        let mut autonomy = Autonomy::new(Agent::Codex, repeating(3));
        let mut now = NOW;
        let mut look = |screen: &str, quiet_ms, sent| {
            now += 1;
            autonomy.observe(&Seen {
                now,
                utc_offset: EET,
                screen,
                quiet_ms,
                drafting: false,
                sent,
            })
        };
        for _ in 0..10 {
            look(&starting, 90, false);
        }
        for second in 1..600 {
            assert_eq!(look(&ready, second * 1_000, false), Act::Nothing);
        }
        // After a prompt the same words are work.
        look(&ready, 0, true);
        for _ in 0..10 {
            look(&starting, 90, false);
        }
        let sent = (1..60).find(|second| look(&ready, second * 1_000, false) != Act::Nothing);
        assert_eq!(sent, Some(10));
    }

    /// Screens of Claude Code 2.1.356 and Codex 0.179.0 after Escape.
    const INTERRUPTED: [(Agent, &str); 2] = [
        (
            Agent::Claude,
            "❯ Run this shell command: touch hello.txt\n\n⏺ Bash(touch hello.txt)\n  ⎿  Interrupted · What should Claude do instead?\n\n────────────────\n❯\n────────────────\n  ⏸ manual mode on · ? for shortcuts · ← 2 agents\n",
        ),
        (
            Agent::Codex,
            "› Run this shell command: touch hello.txt\n\n\n• I’ll run touch hello.txt in the current directory.\n\n✗ You canceled the request to run touch hello.txt\n    ▸ Ran touch hello.txt (exit 1)\n\n■ Conversation interrupted - use /feedback if something went wrong\n\n\n\n────────────────\n› Ask Codex to do anything\n────────────────\n  GPT-6.3-Astra low fast · ~/notes\n  ← for agents · ? for shortcuts\n",
        ),
    ];

    #[test]
    fn an_agent_the_person_stopped_waits_for_the_person() {
        for (agent, stopped) in INTERRUPTED {
            let mut autonomy = Autonomy::new(agent, repeating(3));
            let mut now = NOW;
            let mut look = |screen: &str, quiet_ms| {
                now += 1;
                let act = autonomy.observe(&Seen {
                    now,
                    utc_offset: EET,
                    screen,
                    quiet_ms,
                    drafting: false,
                    sent: false,
                });
                (act, autonomy.phase().clone())
            };
            let working = "❯ fix the login\n\n✻ Thinking… (esc to interrupt)\n";
            for _ in 0..30 {
                look(working, 90);
            }
            for second in 1..3_600 {
                let (act, phase) = look(stopped, second * 1_000);
                assert_eq!((act, phase), (Act::Nothing, Phase::NeedsYou), "{second}");
            }
            // The person says what to do, so the old stop is over.
            let pointer = if agent == Agent::Codex { '›' } else { '❯' };
            let answered = stopped.replacen(
                "────────────────\n",
                &format!("{pointer} only list the files\n\n⏺ README.md\n\n────────────────\n"),
                1,
            );
            for _ in 0..30 {
                look(&answered.replace("? for", "esc to interrupt"), 90);
            }
            let sent = (1..60).find(|second| look(&answered, second * 1_000).0 != Act::Nothing);
            assert!(sent.is_some(), "{answered}");
        }
    }

    /// Codex 0.179.0 with the effort "ultra".
    fn ultra(said: &str) -> String {
        format!(
            "  >_ OpenAI Codex (v0.179.0)\n     ~/notes\n\n{said}\n\n\
             ────────────────\n» Ask Codex to do anything\n────────────────\n\
             \u{20} GPT-6.3-Astra ultra fast · ~/a-long-name/\n  notes · Fix the login\n\
             \u{20} ← for agents · ? for shortcuts          ⚠ 5 warnings · f2 to view\n"
        )
    }

    /// In a narrow pane of a terminal that tells its colours.
    fn narrow(said: &str) -> String {
        format!(
            "  >_ OpenAI Codex (v0.179.0)\n     ~/notes\n\n{said}\n\n\n\
             » Ask Codex to do anything\n\n\u{20} GPT-6.3-Astra ultra fast · ~/a-long-name/\n\
             \u{20} another-long-name/notes ·\n  Fix the login\n\
             \u{20} ← for agents    ⚠ 5 warnings · f2 to view\n"
        )
    }

    /// The acts of the time after `screen` stands still, with the seconds.
    fn acts(autonomy: &mut Autonomy, screen: &str, from: i64, seconds: i64) -> Vec<(i64, Act)> {
        let look = |second: i64| {
            let act = autonomy.observe(&Seen {
                now: from + second,
                utc_offset: EET,
                screen,
                quiet_ms: second.unsigned_abs() * 1_000,
                drafting: false,
                sent: false,
            });
            (second, act)
        };
        let acts = (0..seconds).map(look);
        acts.filter(|(_, act)| *act != Act::Nothing).collect()
    }

    /// Something is sent, and the screen moves for some seconds.
    fn moves(autonomy: &mut Autonomy, screen: &str, from: i64, seconds: i64) {
        for second in 0..seconds {
            autonomy.observe(&Seen {
                now: from + second,
                utc_offset: EET,
                screen,
                quiet_ms: 90,
                drafting: false,
                sent: second == 0,
            });
        }
    }

    #[test]
    fn codex_at_its_highest_effort_goes_on_as_well() {
        codex_goes_on(ultra);
    }

    #[test]
    fn codex_goes_on_in_a_narrow_pane() {
        codex_goes_on(narrow);
        // Without its input line it is not ready for a prompt.
        let sent = "› fix the login\n\n• Done.\n\n  Worked for 30s • 11:20\n";
        assert!(!looks_ready(sent));
        assert!(looks_ready(&narrow(sent)));
        // A row of the text of the person can start like the input line.
        let quotes = narrow(sent).replace("Ask Codex to do anything", "one\n\n  > two");
        assert!(!looks_ready(&quotes));
    }

    fn looks_ready(screen: &str) -> bool {
        let seen = Seen {
            now: NOW,
            utc_offset: EET,
            screen,
            quiet_ms: 60_000,
            drafting: false,
            sent: false,
        };
        View::read(Agent::Codex, &seen).prompt
    }

    fn codex_goes_on(screen: fn(&str) -> String) {
        let prompt = "› fix the login";
        let working = screen(&format!("{prompt}\n\n• Working (3s • esc to interrupt)"));
        let mut autonomy = Autonomy::new(Agent::Codex, repeating(1));
        for second in 0..30 {
            acts(&mut autonomy, &working, NOW + second, 1);
        }
        let done = screen(&format!("{prompt}\n\n• Done.\n\n  Worked for 30s • 11:20"));
        let sent = acts(&mut autonomy, &done, NOW + 30, 60);
        assert_eq!(sent, [(10, say("Check it again."))]);

        let mut autonomy = Autonomy::new(Agent::Codex, keep_going());
        let limit = "■ You’ve hit your usage limit. Try again at 3:14 PM.";
        let limit = screen(&format!("{prompt}\n\n{limit}"));
        let sent = acts(&mut autonomy, &limit, NOW, 6 * HOUR);
        let after = local(2026, 12, 22, 15, 15) - NOW;
        assert_eq!(sent, [(after, say(CONTINUE))]);
    }

    /// Both agents take the command away with everything else and draw their
    /// name again.
    #[test]
    fn a_conversation_that_begins_anew_is_not_continued() {
        let claude = "  Claude Code v2.1.356\n  Opus 5.6 · ~/notes\n\n  Dream even bigger. /model to switch\n\n────────────────\n❯\n────────────────\n  ? for shortcuts · ← 2 agents\n";
        let limits = [
            (
                Agent::Codex,
                "■ You’ve hit your usage limit. Try again at 3:14 PM.",
            ),
            (Agent::Claude, "  ⎿  You've hit your limit · resets 3:14pm"),
        ];
        for (agent, limit) in limits {
            let pointer = if agent == Agent::Codex { '›' } else { '❯' };
            let fresh = match agent {
                Agent::Codex => ultra("  Local  ⌃x b cycle"),
                _ => claude.to_owned(),
            };
            let said = format!("{pointer} fix the login\n\n{limit}\n\n────────────────\n");
            let limited = fresh.replacen("────────────────\n", &said, 1);
            let mut autonomy = Autonomy::new(agent, keep_going());
            assert_eq!(acts(&mut autonomy, &limited, NOW, 60), []);
            let until = Some(local(2026, 12, 22, 15, 14));
            assert_eq!(autonomy.phase(), &Phase::Waiting { until });
            // While it draws everything again, the limit is gone for a moment.
            assert_eq!(acts(&mut autonomy, &fresh, NOW + 60, 2), []);
            assert_eq!(acts(&mut autonomy, &limited, NOW + 62, 60), []);
            assert_eq!(autonomy.phase(), &Phase::Waiting { until });

            assert!(!autonomy.cleared());
            assert_eq!(acts(&mut autonomy, &fresh, NOW + 122, 6 * HOUR), []);
            assert_eq!(autonomy.phase(), &Phase::Watching);
            assert!(autonomy.cleared());
        }
    }

    /// What Codex writes while it starts anew is no work, and there is nothing
    /// that a prompt like "Check it again" could mean.
    #[test]
    fn nothing_is_repeated_in_a_conversation_that_begins_anew() {
        let working = ultra("› fix the login\n\n• Working (3s • esc to interrupt)");
        let done = ultra("› fix the login\n\n• Done.");
        let starting = ultra("• Booting MCP server: docs (1s • esc to interrupt)");
        let fresh = ultra("  Local  ⌃x b cycle");
        for asked_before in [true, false] {
            let mut autonomy = Autonomy::new(Agent::Codex, repeating(3));
            if asked_before {
                moves(&mut autonomy, &working, NOW, 30);
                acts(&mut autonomy, &done, NOW + 30, 5);
            }
            moves(&mut autonomy, &starting, NOW + 35, 5);
            assert_eq!(acts(&mut autonomy, &fresh, NOW + 40, HOUR), []);
            assert_eq!(autonomy.phase(), &Phase::Watching);
            // The next prompt is repeated as usual.
            let next = NOW + 40 + HOUR;
            moves(&mut autonomy, &working, next, 30);
            let sent = acts(&mut autonomy, &done, next + 30, 30);
            assert_eq!(sent, [(10, say("Check it again."))], "{asked_before}");
        }
    }

    const CODEX_LIMITED: &str =
        "› fix the login\n\n■ You’ve hit your usage limit. Try again at 3:14 PM.";

    /// A notice is not something said.
    #[test]
    fn a_conversation_that_begins_with_a_notice_is_new_as_well() {
        let mut autonomy = Autonomy::new(Agent::Codex, keep_going());
        acts(&mut autonomy, &ultra(CODEX_LIMITED), NOW, 60);
        let fresh = ultra("⚠ MCP startup incomplete (failed: docs)");
        moves(&mut autonomy, &fresh, NOW + 60, 1);
        assert_eq!(acts(&mut autonomy, &fresh, NOW + 61, 6 * HOUR), []);
    }

    /// Codex 0.159 answers `/status` with a card that names it.
    #[test]
    fn the_answer_to_status_begins_nothing_anew() {
        let card = "/status\n\n╭────────────────╮\n│  >_ OpenAI Codex (v0.159.3)\n\
            │  Model:  gpt-6.3-astra\n│  Directory:  ~/notes\n│  Account:  me (Plus)\n\
            │  Session:  019b2c3d\n│  5h limit:  [░░░░] 0% left (resets 15:14)\n\
            │  Weekly limit:  [██░░] 52% left\n╰────────────────╯";
        let below = |said: &str| ultra(&format!("{said}\n\n{card}"));
        // The start of a long conversation is out of sight.
        let alone = below("").replacen("  >_ OpenAI Codex (v0.179.0)\n     ~/notes\n", "", 1);
        for limited in [below(CODEX_LIMITED), alone] {
            let mut autonomy = Autonomy::new(Agent::Codex, keep_going());
            acts(&mut autonomy, &ultra(CODEX_LIMITED), NOW, 60);
            moves(&mut autonomy, &limited, NOW + 60, 1);
            let sent = acts(&mut autonomy, &limited, NOW + 61, 6 * HOUR);
            assert_eq!(sent.len(), 1, "{:?} {limited}", autonomy.phase());
        }

        let done = below("› fix the login\n\n• Done.");
        let mut autonomy = Autonomy::new(Agent::Codex, keep_going());
        let working = ultra("› fix the login\n\n• Working (3s • esc to interrupt)");
        moves(&mut autonomy, &working, NOW, 30);
        moves(&mut autonomy, &done, NOW + 30, 1);
        assert_eq!(acts(&mut autonomy, &done, NOW + 31, 60), []);
        autonomy.set_plan(repeating(1));
        let sent = acts(&mut autonomy, &done, NOW + 91, 180);
        assert_eq!(sent.len(), 1, "{:?}", autonomy.phase());
    }

    /// Codex 0.179 opens a panel instead, which takes the keys.
    #[test]
    fn a_panel_left_open_needs_the_person() {
        let panel = |said: &str| {
            format!(
                "  >_ OpenAI Codex (v0.179.0)\n     ~/notes\n\n{said}\n\n\n\
                 \u{20} >_ Session status      v0.179.0\n\n   Overview   Configuration   Session\n\n\
                 \u{20} Model:         GPT-6.3-Astra (reasoning ultra)\n\
                 \u{20} 5h limit:      [░░░░░░░░░░] 0% left (resets 15:14)\n\
                 \u{20} Weekly limit:  [█████░░░░░] 52% left (resets 12:23 on 29 Dec)\n\n\
                 \u{20} ←→  ↑/↓/j/k  c all  u usage  esc\n"
            )
        };
        let open = panel(CODEX_LIMITED);
        let mut autonomy = Autonomy::new(Agent::Codex, keep_going());
        acts(&mut autonomy, &ultra(CODEX_LIMITED), NOW, 60);
        assert_eq!(acts(&mut autonomy, &open, NOW + 60, 6 * HOUR), []);
        assert_eq!(autonomy.phase(), &Phase::NeedsYou);
        let closed = ultra(CODEX_LIMITED);
        let sent = acts(&mut autonomy, &closed, NOW + 60 + 6 * HOUR, 60);
        assert_eq!(sent.len(), 1, "{:?}", autonomy.phase());

        let mut autonomy = Autonomy::new(Agent::Codex, repeating(1));
        let working = ultra("› fix the login\n\n• Working (3s • esc to interrupt)");
        moves(&mut autonomy, &working, NOW, 30);
        let done = "› fix the login\n\n• Done.\n\n  Worked for 30s • 11:20";
        assert_eq!(acts(&mut autonomy, &panel(done), NOW + 30, HOUR), []);
        assert_eq!(autonomy.phase(), &Phase::NeedsYou);
        let sent = acts(&mut autonomy, &ultra(done), NOW + 30 + HOUR, 60);
        assert_eq!(sent, [(10, say("Check it again."))]);
    }

    /// The next version can have hints that are not known here.
    #[test]
    fn a_menu_of_codex_with_new_hints_gets_no_prompt() {
        for hints in ["enter apply · esc leave", "enter apply · esc back"] {
            let menu = format!(
                "{CODEX_LIMITED}\n\n\n  Permissions\n\n› Read Only\n  Ask for approval\n\
                 \u{20} Full access\n\n  ↑↓ choose · {hints}\n"
            );
            let mut autonomy = Autonomy::new(Agent::Codex, keep_going());
            acts(&mut autonomy, &ultra(CODEX_LIMITED), NOW, 60);
            assert_eq!(acts(&mut autonomy, &menu, NOW + 60, 6 * HOUR), []);
            assert_eq!(autonomy.phase(), &Phase::NeedsYou);
        }
    }

    /// A text on the screen can look like the sign of work. Then nothing moves.
    #[test]
    fn a_sign_of_work_that_stands_still_needs_the_person() {
        let working = ultra("› fix the footer\n\n• Working (3s • esc to interrupt)");
        let named = "• The footer now says “esc to interrupt”.\n\n  Worked for 30s • 11:20";
        let done = ultra(&format!("› fix the footer\n\n{named}"));
        let mut autonomy = Autonomy::new(Agent::Codex, repeating(1));
        moves(&mut autonomy, &working, NOW, 30);
        assert_eq!(acts(&mut autonomy, &done, NOW + 30, 170), []);
        assert_eq!(autonomy.phase(), &Phase::Watching);
        assert_eq!(acts(&mut autonomy, &done, NOW + 200, 6 * HOUR), []);
        assert_eq!(autonomy.phase(), &Phase::NeedsYou);
        // Work moves, and with nothing left to send there is no need to say it.
        moves(&mut autonomy, &working, NOW + 200 + 6 * HOUR, 30);
        assert_eq!(autonomy.phase(), &Phase::Watching);
        let mut autonomy = Autonomy::new(Agent::Codex, keep_going());
        moves(&mut autonomy, &working, NOW, 30);
        acts(&mut autonomy, &done, NOW + 30, HOUR);
        assert_eq!(autonomy.phase(), &Phase::Watching);
    }

    fn claude_says(said: &str) -> String {
        format!(
            "❯ update it\n\n{said}\n\n────────────────\n❯\n────────────────\n  ? for shortcuts\n"
        )
    }

    #[test]
    fn an_answer_can_name_the_agent() {
        let mut autonomy = Autonomy::new(Agent::Claude, repeating(1));
        let working = claude_says("✻ Thinking… (esc to interrupt)");
        moves(&mut autonomy, &working, NOW, 30);
        let done = claude_says("● Updated README.md. It now needs\n  Claude Code v2.1 or later.");
        let sent = acts(&mut autonomy, &done, NOW + 30, 60);
        assert_eq!(sent, [(10, say("Check it again."))]);
    }

    /// Like the input line of Codex, but it stands in a text.
    #[test]
    fn a_quote_is_no_prompt() {
        let mut autonomy = Autonomy::new(Agent::Claude, repeating(1));
        let working = claude_says("✻ Thinking… (esc to interrupt)");
        moves(&mut autonomy, &working, NOW, 30);
        let asks = claude_says(
            "● Voulez-vous garder l'ancien texte ?\n  Je propose « Ouvrir une session\n  » pour le bouton.",
        );
        assert_eq!(acts(&mut autonomy, &asks, NOW + 30, 60), []);
        assert_eq!(autonomy.phase(), &Phase::NeedsYou);
    }

    #[test]
    fn a_conversation_that_was_shortened_goes_on() {
        let screen = |said: &str| {
            format!(
                "  Claude Code v2.1.356\n  Opus 5.6 · ~/notes\n\n{said}\n\n\
                 ────────────────\n❯\n────────────────\n  ? for shortcuts\n"
            )
        };
        let mut autonomy = Autonomy::new(Agent::Claude, repeating(1));
        let working = screen("❯ fix the login\n\n✻ Thinking… (esc to interrupt)");
        for second in 0..30 {
            acts(&mut autonomy, &working, NOW + second, 1);
        }
        let shortened = screen("✻ Conversation compacted (ctrl+o for history)");
        let sent = acts(&mut autonomy, &shortened, NOW + 30, 60);
        assert_eq!(sent, [(10, say("Check it again."))]);
    }

    /// One look a second for a minute at a terminal that never stops printing.
    fn watched(plan: Plan, screen: impl Fn(i64) -> String) -> (Autonomy, Vec<Act>) {
        let mut autonomy = Autonomy::new(Agent::Claude, plan);
        let looks = (0..60).map(|second| {
            let act = autonomy.observe(&Seen {
                now: NOW + second,
                utc_offset: EET,
                screen: &screen(second),
                quiet_ms: 200,
                drafting: false,
                sent: false,
            });
            if act != Act::Nothing {
                autonomy.told(Outcome::Written);
            }
            act
        });
        let acts = looks.filter(|act| *act != Act::Nothing).collect();
        (autonomy, acts)
    }

    /// An agent that works for so long, with `status` below its input line.
    fn done_after(seconds: i64, second: i64, status: &str) -> String {
        let work = if second < seconds {
            format!("✻ Thinking… ({second}s)")
        } else {
            "● Done.".into()
        };
        format!("❯ fix the login\n\n{work}\n\n────────\n❯\n────────\n{status}")
    }

    /// Claude Code can draw its status line again every second, for example
    /// with the time in it.
    #[test]
    fn a_clock_below_the_input_line_hides_neither_a_limit_nor_the_end() {
        let clock = |second: i64| format!("  notes · 14:00:{second:02}\n  ⏵⏵ auto mode on\n");
        let (autonomy, _) = watched(keep_going(), |second| {
            format!(
                "❯ fix the login\n\n  ⎿  {THREE}\n\n────────\n❯\n────────\n{}",
                clock(second)
            )
        });
        let until = Some(at_three());
        assert_eq!(autonomy.phase(), &Phase::Waiting { until });

        let screen = |second| done_after(20, second, &clock(second));
        assert_eq!(watched(repeating(1), screen).1, [say("Check it again.")]);
    }

    #[test]
    fn work_is_not_over_while_something_else_moves() {
        for screen in [
            // Above the input line.
            &(|second| done_after(60, second, "  notes\n")) as &dyn Fn(i64) -> String,
            // It says so below the line.
            &|second| {
                let status = format!("  14:00:{second:02} · esc to interrupt\n");
                done_after(20, second, &status)
            },
            // Its helpers go on, and it counts for how long.
            &|second| done_after(20, second, &format!("  Explore  Tests  {second}s\n")),
            &|second| done_after(20, second, &format!("  ◯ Explore  {second}.1k tokens\n")),
            &|second| done_after(20, second, &format!("  ● Explore  {second}.1k tokens\n")),
            // Nobody knows such a screen.
            &|second| done_after(20, second, &"  a row\n".repeat(5 + second as usize % 2)),
            // No input line, or none with an edge below it.
            &|second| format!("❯ fix the login\n\n● Reading\n\n  14:00:{second:02}\n"),
            &|second| format!("❯ fix the login\n\n● Done.\n\n❯\n\n  14:00:{second:02}\n"),
        ] {
            let (autonomy, acts) = watched(repeating(1), screen);
            assert_eq!(acts, [], "{}", screen(59));
            assert_eq!(autonomy.phase(), &Phase::Watching, "{}", screen(59));
        }
    }

    #[test]
    fn a_window_title_that_blinks_is_no_work() {
        // Codex writes "[ ! ] Action Required" into its title every second.
        let blinking = |screen: &str, seconds: u64| {
            let mut autonomy = Autonomy::new(Agent::Codex, repeating(3));
            let mut phases = Vec::new();
            for second in 0..seconds {
                let act = autonomy.observe(&Seen {
                    now: NOW + second as i64,
                    utc_offset: EET,
                    screen,
                    quiet_ms: second * 137 % 1_000,
                    drafting: false,
                    sent: false,
                });
                assert_eq!(act, Act::Nothing);
                phases.push(autonomy.phase().clone());
            }
            phases
        };
        let asks = blinking(QUESTION_SCREENS[4], 600);
        assert!(asks[2..].iter().all(|phase| *phase == Phase::NeedsYou));
        let limit = blinking(
            &codex("You’ve hit your usage limit. Try again at 3:14 PM."),
            600,
        );
        let until = Some(local(2026, 12, 22, 15, 14));
        assert_eq!(limit.last(), Some(&Phase::Waiting { until }));
    }

    #[test]
    fn a_limit_is_read_from_what_a_program_draws() {
        let mut screen = crate::screen::Screen::new(48, 20);
        screen.feed("\x1b[2J\x1b[H\x1b[1m❯ fix the login\x1b[0m\r\n\r\n");
        // A status line that is drawn, taken back, and replaced by the limit.
        screen.feed("\x1b[36m✻\x1b[39m Thinking… (esc to interrupt)\r\n");
        screen.feed(&format!("\r\n{0}\r\n❯ \r\n{0}\r\n", "─".repeat(48)));
        let mut autonomy = Autonomy::new(Agent::Claude, keep_going());
        let mut look = |screen: &str, quiet_ms| {
            autonomy.observe(&Seen {
                now: NOW,
                utc_offset: EET,
                screen,
                quiet_ms,
                drafting: false,
                sent: false,
            });
            autonomy.phase().clone()
        };
        assert_eq!(look(&screen.text(), 6_000), Phase::Watching);
        screen.feed("\x1b[5A\x1b[J● Reading.\r\n  ⎿ \u{a0}\x1b[31mYou've hit your session");
        screen.feed(" limit ·\r\n     resets 3:45pm\x1b[39m\r\n");
        screen.feed(&format!("\r\n{0}\r\n❯\u{a0}\r\n{0}\r\n", "─".repeat(48)));
        let until = Some(local(2026, 12, 22, 15, 45));
        assert_eq!(
            look(&screen.text(), 6_000),
            Phase::Waiting { until },
            "{}",
            screen.text()
        );
    }

    /// Always the same row of numbers, so that a failure can be repeated.
    struct Dice(u64);

    impl Dice {
        fn roll(&mut self, sides: u64) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            (self.0 >> 33) % sides
        }

        fn pick<T: Copy>(&mut self, from: &[T]) -> T {
            from[usize::try_from(self.roll(from.len() as u64)).unwrap()]
        }
    }

    /// What really happened in a random run, to check the machine against.
    #[derive(Default)]
    struct Truth {
        /// The number of the limit that stands on the screen.
        limit: Option<u32>,
        limits: u32,
        answered: Option<u32>,
        /// When it was printed, and the earliest moment to go on.
        due: i64,
        worked: bool,
        /// Seconds watched so far, and when the person sent something after
        /// finished work.
        time: i64,
        sent_after_work: Option<i64>,
        repeats: u32,
        continues: u32,
        sent: u32,
    }

    fn random_plan(dice: &mut Dice) -> Plan {
        Plan {
            keep_going: dice.roll(4) > 0,
            ..match dice.roll(3) {
                0 => Plan::default(),
                times => repeating(u32::try_from(times).unwrap() * 2),
            }
        }
    }

    fn check(terminal: &Terminal, truth: &mut Truth, act: &Act) {
        if *act == Act::Nothing {
            return;
        }
        let screen = terminal.screen();
        let plan = terminal.autonomy.plan();
        assert!(!terminal.drafting && !terminal.working, "{screen}");
        assert!(terminal.quiet_ms >= REST_MS, "{screen}");
        if *act == Act::Press("\x1b") {
            assert!(
                plan.keep_going && terminal.menu == Some(LIMIT_MENU),
                "{screen}"
            );
            return;
        }
        assert_eq!(terminal.menu, None, "{screen}");
        truth.sent += 1;
        if *act == say(CONTINUE) {
            assert!(plan.keep_going && truth.limit.is_some(), "{screen}");
            assert_ne!(truth.limit, truth.answered, "{screen}");
            assert!(terminal.now >= truth.due, "{screen}");
            truth.answered = truth.limit;
            truth.continues += 1;
        } else {
            let repeat = plan.repeat.as_ref().unwrap();
            assert_eq!(*act, say(&repeat.prompt));
            let nothing_came = |at| truth.time - at >= NO_REACTION;
            let finished = truth.worked || truth.sent_after_work.is_some_and(nothing_came);
            assert!(finished && truth.limit.is_none(), "{screen}");
            truth.repeats += 1;
            assert!(truth.repeats <= repeat.times, "{screen}");
        }
        truth.worked = false;
        truth.sent_after_work = None;
        assert!(truth.continues <= 20, "{screen}");
        assert_eq!(terminal.autonomy.sent(), truth.sent);
    }

    /// Something happens in the terminal.
    fn event(terminal: &mut Terminal, truth: &mut Truth, dice: &mut Dice, unlucky: bool) {
        match dice.roll(if unlucky { 6 } else { 12 }) {
            // The agent works, or stops working for one reason or another.
            0..=3 if !terminal.working && terminal.menu.is_none() && !terminal.drafting => {
                terminal.working = true;
                truth.worked = true;
                truth.sent_after_work = None;
                truth.limit = None;
                terminal.lines.push(
                    dice.pick(&["❯ go on\n", "● Reading.", "● Fixing it.\n"])
                        .into(),
                );
            }
            0..=3 if terminal.working => {
                terminal.working = false;
                match dice.roll(if unlucky { 3 } else { 6 }) {
                    0..=2 => {
                        let (text, wait) = dice.pick(&[
                            (NO_TIME, 30 * 60),
                            ("You've hit your limit · resets in 9m", 10 * 60),
                            ("5-hour limit reached ∙ resets in 5h", 5 * HOUR + 60),
                        ]);
                        terminal.limit(text);
                        truth.limits += 1;
                        truth.limit = Some(truth.limits);
                        truth.due = terminal.now + wait;
                        terminal.menu = (dice.roll(2) == 0).then_some(LIMIT_MENU);
                    }
                    3 => terminal.menu = Some(PROCEED),
                    _ => {
                        terminal.print("● It prints \"5-hour limit reached\" now.\n");
                        truth.continues = 0;
                    }
                }
                terminal.quiet_ms = 0;
            }
            0..=3 if terminal.menu.is_some() => {
                terminal.menu = None;
                terminal.quiet_ms = 0;
            }
            // The person writes, sends it or takes it back.
            6 | 7 => {
                terminal.drafting = !terminal.drafting;
                if !terminal.drafting && dice.roll(2) == 0 {
                    terminal.sent = true;
                    truth.continues = 0;
                    let after_work = truth.worked || truth.sent_after_work.is_some();
                    truth.sent_after_work = after_work.then_some(truth.time);
                    truth.worked = terminal.working;
                }
            }
            8 => {
                let jump = dice.pick(&[8 * HOUR, -8 * HOUR, 600, -600]);
                terminal.now += jump;
                // A moment on the old clock says nothing any more.
                truth.due = i64::MIN;
            }
            9 => {
                let plan = random_plan(dice);
                let old = terminal.autonomy.plan().clone();
                let ended = matches!(terminal.autonomy.phase(), Phase::Stopped { .. });
                if ended || old == Plan::default() {
                    truth.sent = 0;
                    truth.repeats = 0;
                    truth.continues = 0;
                    truth.answered = None;
                }
                if old.repeat != plan.repeat {
                    truth.repeats = 0;
                }
                terminal.autonomy.set_plan(plan);
            }
            _ => {}
        }
    }

    #[test]
    fn no_screen_makes_it_panic() {
        const PIECES: &[&str] = &[
            "\n",
            "\n",
            "\n\n",
            " ",
            "❯",
            "› ",
            "> ",
            "● ",
            "•",
            "⎿ ",
            "│",
            "────",
            "1. ",
            "2) ",
            "é",
            "本",
            "\u{a0}",
            "\x1b",
            "|",
            "·",
            "you've hit your ",
            "limit reached",
            "usage ",
            "opus ",
            "resets 3pm",
            "what do you want to do?",
            "wait for limit to reset",
            "esc to cancel",
        ];
        let mut dice = Dice(7);
        for _ in 0..1500 {
            let mut screen = String::new();
            for _ in 0..dice.roll(40) {
                screen.push_str(dice.pick(PIECES));
            }
            let mut autonomy =
                Autonomy::new(dice.pick(&[Agent::Claude, Agent::Codex]), repeating(1));
            for (now, quiet_ms) in [
                (i64::MIN, 0),
                (i64::MAX, 20_000),
                (NOW, u64::MAX),
                (i64::MIN, 9_000),
            ] {
                autonomy.observe(&Seen {
                    now,
                    utc_offset: i32::MIN,
                    screen: &screen,
                    quiet_ms,
                    drafting: false,
                    sent: false,
                });
            }
        }
    }

    #[test]
    fn whatever_happens_nothing_is_sent_that_should_not_be() {
        let mut acts = [0; 3];
        for seed in 0..2000 {
            let mut dice = Dice(seed);
            let unlucky = seed % 4 == 0;
            let mut terminal = Terminal::new(random_plan(&mut dice));
            terminal.person("fix the login", 5);
            terminal.working = true;
            let mut truth = Truth {
                worked: true,
                ..Truth::default()
            };
            for _ in 0..20 {
                let before = terminal.now;
                event(&mut terminal, &mut truth, &mut dice, unlucky);
                let step = dice.pick(&[1, 1, 3, 6, 11, 11, 61, 240, 240, HOUR]);
                let act = terminal.wait(step);
                truth.time += (terminal.now - before).max(0);
                check(&terminal, &mut truth, &act);
                match act {
                    Act::Nothing => {}
                    Act::Press(_) => {
                        acts[0] += 1;
                        terminal.menu = terminal.menu.filter(|_| dice.roll(4) == 0);
                        terminal.quiet_ms = 0;
                    }
                    Act::Say(text) => {
                        acts[if text == CONTINUE { 1 } else { 2 }] += 1;
                        // It arrives, or it gets lost.
                        if dice.roll(5) > 0 {
                            terminal.print(&format!("❯ {text}\n"));
                            truth.limit = None;
                        }
                    }
                    Act::Check => unreachable!("nobody has set one"),
                }
            }
        }
        assert!(acts.iter().all(|count| *count > 10), "{acts:?}");
    }

    const REPAIR: &str = "The check failed. Repair it.";

    fn limits(hours: Option<u32>, rounds: Option<u32>, check: bool) -> Limits {
        Limits {
            hours,
            rounds,
            check: check.then(|| "npm test".into()),
            tell_agent: false,
        }
    }

    impl Terminal {
        fn within(plan: Plan, limits: Limits) -> Self {
            let mut terminal = Self::new(plan);
            let work = Work::new(limits, terminal.now);
            terminal.autonomy.set_limits(Some(work));
            terminal
        }

        /// The agent finishes, and the check that follows takes a minute.
        fn finish_and_check(&mut self, passed: bool) {
            self.answer();
            assert_eq!(self.next_act(), (10, Act::Check));
            assert!(self.autonomy.checking());
            self.pass(60);
            let now = self.now;
            self.autonomy.checked(passed, REPAIR.into(), now);
            assert!(!self.autonomy.checking());
        }
    }

    #[test]
    fn work_that_was_checked_is_more_than_finished() {
        let mut terminal = Terminal::within(Plan::default(), limits(None, None, true));
        assert_eq!(terminal.autonomy.verdict(), None);
        terminal.person("fix the login", 60);
        assert!(terminal.autonomy.working());
        terminal.answer();
        assert_eq!(terminal.next_act(), (10, Act::Check));
        assert_eq!(terminal.autonomy.verdict(), Some(Verdict::Finished));
        terminal.pass(600);
        let now = terminal.now;
        terminal.autonomy.checked(true, REPAIR.into(), now);
        assert_eq!(terminal.autonomy.verdict(), Some(Verdict::Checked));
        // Nothing follows, and the next work is not checked yet.
        terminal.pass(DAY);
        assert_eq!(terminal.autonomy.phase(), &Phase::Watching);
        assert_eq!(terminal.autonomy.verdict(), Some(Verdict::Checked));
        terminal.person("and the logout", 60);
        assert_eq!(terminal.autonomy.verdict(), None);
        terminal.answer();
        assert_eq!(terminal.next_act(), (10, Act::Check));
    }

    #[test]
    fn a_failed_check_is_repaired_until_it_failed_three_times() {
        let mut terminal = Terminal::within(Plan::default(), limits(None, None, true));
        terminal.person("fix the login", 60);
        for _ in 0..2 {
            terminal.finish_and_check(false);
            assert_eq!(terminal.next_act(), (1, say(REPAIR)));
            terminal.work(REPAIR, 60);
        }
        terminal.finish_and_check(false);
        assert_eq!(terminal.autonomy.phase(), &stopped(Stop::CheckFailed));
        assert_eq!(terminal.autonomy.verdict(), Some(Verdict::Finished));
        terminal.pass(DAY);
        assert_eq!(terminal.autonomy.phase(), &stopped(Stop::CheckFailed));
        // The person takes a hand in it, and the count begins again.
        terminal.person("try the other way", 60);
        assert_eq!(terminal.autonomy.phase(), &Phase::Watching);
        terminal.finish_and_check(false);
        assert_eq!(terminal.next_act(), (1, say(REPAIR)));
    }

    #[test]
    fn a_check_that_cannot_run_ends_the_mode_at_once() {
        let mut terminal = Terminal::within(repeating(5), limits(None, None, true));
        // Nobody waits for one yet.
        terminal.autonomy.cannot_check();
        assert_eq!(terminal.autonomy.phase(), &Phase::Watching);
        terminal.person("fix the login", 60);
        terminal.answer();
        assert_eq!(terminal.next_act(), (10, Act::Check));
        terminal.autonomy.cannot_check();
        assert_eq!(terminal.autonomy.phase(), &stopped(Stop::CheckFailed));
        assert_eq!(terminal.autonomy.verdict(), Some(Verdict::Finished));
        terminal.pass(DAY);
        assert_eq!(terminal.autonomy.phase(), &stopped(Stop::CheckFailed));
    }

    #[test]
    fn repeats_go_on_only_after_a_check_that_passed() {
        let mut terminal = Terminal::within(repeating(1), limits(None, None, true));
        terminal.person("fix the login", 60);
        terminal.finish_and_check(false);
        assert_eq!(terminal.next_act(), (1, say(REPAIR)));
        assert_eq!(terminal.autonomy.repeats(), 0);
        terminal.work(REPAIR, 60);
        terminal.finish_and_check(true);
        assert_eq!(terminal.next_act(), (1, say("Check it again.")));
        assert_eq!(terminal.autonomy.repeats(), 1);
        terminal.work("Check it again.", 60);
        terminal.finish_and_check(true);
        assert_eq!(terminal.autonomy.verdict(), Some(Verdict::Checked));
        assert_eq!(terminal.autonomy.plan().repeat, None);
        terminal.pass(DAY);
    }

    #[test]
    fn a_question_stops_before_the_check() {
        let mut terminal = Terminal::within(Plan::default(), limits(None, None, true));
        terminal.person("fix the login", 60);
        terminal.print("● Should I delete the old table?");
        terminal.pass(HOUR);
        assert_eq!(terminal.autonomy.phase(), &Phase::NeedsYou);
        terminal.person("yes", 60);
        terminal.answer();
        assert_eq!(terminal.next_act(), (10, Act::Check));
    }

    #[test]
    fn whatever_the_person_does_makes_a_running_check_worthless() {
        let mut terminal = Terminal::within(Plan::default(), limits(None, None, true));
        terminal.person("fix the login", 60);
        terminal.answer();
        assert_eq!(terminal.next_act(), (10, Act::Check));
        terminal.person("and the logout", 60);
        assert!(!terminal.autonomy.checking());
        let now = terminal.now;
        terminal.autonomy.checked(false, REPAIR.into(), now);
        assert_eq!(terminal.autonomy.verdict(), None);
        // A draft holds the repair back, and sending it replaces it.
        terminal.finish_and_check(false);
        terminal.drafting = true;
        terminal.pass(HOUR);
        assert_eq!(terminal.autonomy.phase(), &Phase::NeedsYou);
        terminal.send_draft("leave it as it is", 60);
        terminal.answer();
        assert_eq!(terminal.next_act(), (10, Act::Check));
    }

    #[test]
    fn nothing_is_sent_after_the_hours_are_over() {
        // Between two repeats.
        let mut terminal = Terminal::new(repeating(9));
        let used = HOUR - 30;
        let work = Work::resume(limits(Some(1), None, false), NOW, used, 0);
        terminal.autonomy.set_limits(Some(work));
        terminal.person("fix the login", 60);
        assert_eq!(terminal.autonomy.phase(), &Phase::Watching);
        terminal.answer();
        terminal.pass(60);
        assert_eq!(terminal.autonomy.phase(), &stopped(Stop::TimeUp));
        assert_eq!(terminal.autonomy.verdict(), Some(Verdict::Finished));
        terminal.pass(DAY);
        // At a limit that resets later than that.
        let mut terminal = Terminal::within(keep_going(), limits(Some(1), None, false));
        terminal.now = at_three() - 2 * HOUR;
        let work = Work::new(limits(Some(1), None, false), terminal.now);
        terminal.autonomy.set_limits(Some(work));
        terminal.person("fix the login", 60);
        terminal.limit(THREE);
        terminal.pass(HOUR - 120);
        assert!(matches!(terminal.autonomy.phase(), Phase::Waiting { .. }));
        terminal.pass(300);
        assert_eq!(terminal.autonomy.phase(), &stopped(Stop::TimeUp));
        terminal.pass(DAY);
        // The person can go on all the same.
        terminal.person("go on", 60);
        assert_eq!(terminal.autonomy.phase(), &Phase::Watching);
    }

    #[test]
    fn the_rounds_end_the_repeats() {
        let mut terminal = Terminal::within(repeating(9), limits(None, Some(2), false));
        terminal.person("fix the login", 60);
        for _ in 0..2 {
            terminal.answer();
            assert_eq!(terminal.next_act().1, say("Check it again."));
            terminal.work("Check it again.", 60);
        }
        terminal.answer();
        terminal.pass(60);
        assert_eq!(terminal.autonomy.phase(), &stopped(Stop::RoundsDone));
        assert_eq!(terminal.autonomy.work().unwrap().rounds(), 3);
    }

    #[test]
    fn a_check_set_after_the_work_runs_at_once() {
        let mut terminal = Terminal::new(keep_going());
        terminal.person("fix the login", 60);
        terminal.answer();
        terminal.pass(HOUR);
        assert_eq!(terminal.autonomy.verdict(), Some(Verdict::Finished));
        let work = Work::new(limits(None, None, true), terminal.now);
        terminal.autonomy.set_limits(Some(work));
        assert_eq!(terminal.next_act(), (1, Act::Check));
        // Switched off, it asks for nothing and keeps nothing.
        terminal.autonomy.set_plan(Plan::default());
        assert!(terminal.autonomy.work().is_none() && !terminal.autonomy.checking());
        terminal.person("and the logout", 60);
        terminal.answer();
        terminal.pass(HOUR);
        assert_eq!(terminal.autonomy.phase(), &Phase::Off);
    }

    #[test]
    fn a_repair_that_did_not_arrive_waits_for_the_person() {
        for outcome in FAILED {
            let mut terminal = Terminal::within(Plan::default(), limits(None, Some(1), true));
            terminal.person("fix the login", 60);
            terminal.finish_and_check(false);
            terminal.outcome = outcome;
            assert_eq!(terminal.next_act(), (1, say(REPAIR)));
            assert_eq!(terminal.autonomy.phase(), &stopped(Stop::NotSent));
            terminal.outcome = Outcome::Written;
            terminal.pass(DAY);
            assert_eq!(terminal.autonomy.sent(), 0);
            // One that may have arrived is a round of the person's limit.
            terminal.person("go on", 60);
            terminal.finish_and_check(false);
            if outcome == Outcome::Unsent {
                assert_eq!(terminal.next_act(), (1, say(REPAIR)));
            } else {
                assert_eq!(terminal.autonomy.phase(), &stopped(Stop::RoundsDone));
            }
        }
    }

    #[test]
    fn a_repair_that_was_held_back_is_tried_again() {
        let mut terminal = Terminal::within(Plan::default(), limits(None, Some(1), true));
        terminal.person("fix the login", 60);
        terminal.finish_and_check(false);
        terminal.outcome = Outcome::HeldBack;
        for _ in 0..3 {
            assert_eq!(terminal.next_act().1, say(REPAIR));
            assert_eq!(terminal.autonomy.work().unwrap().used(terminal.now).1, 0);
        }
        terminal.outcome = Outcome::Written;
        assert_eq!(terminal.next_act().1, say(REPAIR));
        assert_eq!(terminal.autonomy.work().unwrap().used(terminal.now).1, 1);
        terminal.pass(DAY);
    }

    #[test]
    fn limits_that_change_while_an_act_is_on_its_way_are_kept() {
        for outcome in [Outcome::HeldBack, Outcome::Unsent, Outcome::Written] {
            let mut terminal = Terminal::within(repeating(3), limits(Some(1), None, false));
            terminal.person("fix the login", 60);
            terminal.answer();
            let screen = terminal.screen();
            while !terminal.autonomy.is_acting() {
                terminal.now += 1;
                terminal.quiet_ms += 1000;
                terminal.autonomy.observe(&Seen {
                    now: terminal.now,
                    utc_offset: EET,
                    screen: &screen,
                    quiet_ms: terminal.quiet_ms,
                    drafting: false,
                    sent: false,
                });
            }
            let mut off = terminal.autonomy.clone();
            off.set_plan(Plan::default());
            off.told(outcome);
            assert!(off.work().is_none() && !off.is_on(), "{outcome:?}");
            let other = limits(Some(5), Some(7), true);
            let work = Work::new(other.clone(), terminal.now);
            terminal.autonomy.set_limits(Some(work));
            terminal.autonomy.told(outcome);
            assert_eq!(terminal.autonomy.work().unwrap().limits(), &other);
        }
    }

    #[test]
    fn whatever_happens_the_limits_hold() {
        let (mut checks, mut repairs, mut repeats) = (0, 0, 0);
        for seed in 0..2000 {
            let mut dice = Dice(seed);
            let checked = dice.roll(4) > 0;
            let within = limits(Some(12), Some(3), checked);
            let mut terminal = Terminal::within(random_plan(&mut dice), within);
            let end = terminal.autonomy.work().unwrap().ends_at().unwrap();
            terminal.person("fix the login", 5);
            let mut truth = Truth::default();
            let mut verdict = None;
            let mut sent = 0;
            for _ in 0..30 {
                event(&mut terminal, &mut truth, &mut dice, false);
                if terminal.autonomy.checking() && dice.roll(3) > 0 {
                    let passed = dice.roll(2) == 0;
                    let now = terminal.now;
                    terminal.autonomy.checked(passed, REPAIR.into(), now);
                    verdict = Some(passed);
                }
                let act = terminal.wait(dice.pick(&[1, 3, 11, 11, 61, 240]));
                if act == Act::Nothing {
                    continue;
                }
                let screen = terminal.screen();
                assert!(!terminal.drafting && !terminal.working, "{screen}");
                match act {
                    Act::Check => {
                        assert!(checked && terminal.menu.is_none(), "{screen}");
                        assert!(terminal.autonomy.work().is_some());
                        checks += 1;
                        verdict = None;
                    }
                    Act::Say(text) if text == CONTINUE => {}
                    Act::Say(text) => {
                        // Switched off, the plan can be set without limits.
                        if terminal.autonomy.work().is_none() {
                            break;
                        }
                        assert!(terminal.now < end, "{screen}");
                        sent += 1;
                        assert!(sent <= 3, "{screen}");
                        if text == REPAIR {
                            assert_eq!(verdict.take(), Some(false));
                            repairs += 1;
                        } else {
                            assert!(!checked || verdict.take() == Some(true));
                            repeats += 1;
                        }
                    }
                    _ => {}
                }
            }
        }
        let counts = [checks, repairs, repeats];
        assert!(counts.iter().all(|count| *count > 10), "{counts:?}");
    }

    #[test]
    fn a_repair_is_not_sent_into_a_new_conversation() {
        let mut terminal = Terminal::within(Plan::default(), limits(None, None, true));
        terminal.person("fix the login", 60);
        terminal.finish_and_check(false);
        terminal.lines = vec!["Welcome back!".into(), String::new()];
        terminal.print("❯ /clear\n  ⎿  (no content)\n");
        terminal.sent = true;
        terminal.pass(DAY);
        assert_eq!(terminal.autonomy.sent(), 0);
    }
}
