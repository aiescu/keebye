//! One terminal: its program, what its screen shows, and what autonomous mode
//! does there. It outlives its program, so that the last output stays readable
//! and the same agent can start again in the same folder.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use keebye_core::autonomy::{Act, Agent, Autonomy, Phase, Plan, Seen, Stop, CONTINUE};
use keebye_core::delivery::{Delivery, Outcome};
use keebye_core::screen::Screen;
use keebye_core::task_limit::stays_awake;
use portable_pty::PtySize;

use super::clock::{Clock, Moment};
use super::first_prompt::{End, FirstPrompt, Give, Look};
use super::input_line::{first_row, has_line, line, Line};
use super::keys::{self, Typing};
use super::launch::Ready;
use super::pty::{Message, Pty, Watch, ENDED};
use super::{Access, Attached, Draft, Event, LogEntry, Terminal};

/// Between two looks at a screen.
const LOOK_EVERY: Duration = Duration::from_secs(1);
/// After this long without output nothing new can be found on the screen.
const SETTLED: Duration = Duration::from_secs(6);
/// How long an agent may take to draw its input line anew after a key.
const REDRAWN: Duration = Duration::from_secs(2);
/// An input line that is free this long after the last key stays free.
const FORGOTTEN: Duration = Duration::from_secs(10);
/// A working agent prints all the time. After this long without a word it does
/// not work any more.
const WORKING: Duration = Duration::from_secs(120);
const LOG_ENTRIES: usize = 50;
/// A question that is drawn again is still the same one.
const SAME_NEWS_MS: i64 = 60_000;
const STILL_RUNNING: &str = "This terminal is still running.";

/// Where terminals tell the page about themselves.
pub(super) trait Page: Send + Sync + 'static {
    fn output(&self, id: &str, seq: u64, text: &str);
    /// Something in the list is different.
    fn changed(&self);
}

/// Makes the command anew for every start. Takes the first prompt.
pub(super) type Prepare = Box<dyn Fn(Option<&str>) -> Result<Ready, String> + Send + Sync>;

pub(super) struct About {
    pub agent: Agent,
    pub access: Access,
    pub project: String,
    pub project_name: String,
}

pub(super) struct Live {
    pub id: String,
    pub about: About,
    prepare: Prepare,
    page: Arc<dyn Page>,
    clock: Arc<Clock>,
    state: Mutex<State>,
}

struct State {
    /// The program of the latest start. It stays after its end for its output,
    /// until the next start.
    pty: Option<Arc<Pty>>,
    /// The last output event before the latest start.
    seq_before: u64,
    /// Counts the starts, so that late news of an earlier program is ignored.
    run: u32,
    running: bool,
    /// Taken off the list. A start that is still under way ends at once.
    closed: bool,
    exit_code: Option<i32>,
    screen: Screen,
    title: String,
    bracketed: bool,
    typing: Typing,
    /// A first prompt that waits until the program can take it.
    first: Option<FirstPrompt>,
    /// What Keebye sent and has not heard of yet. Nothing else goes in
    /// meanwhile.
    sending: Option<Sending>,
    /// Prompts that did not arrive, or perhaps not. They stay until the person
    /// sends or discards them.
    drafts: Vec<Draft>,
    /// Counts what was sent and what was kept, to tell them apart.
    count: u64,
    /// The person's latest prompt that went through Keebye.
    prompt: Option<String>,
    autonomy: Autonomy,
    log: VecDeque<LogEntry>,
    last_output: Instant,
    /// When autonomous mode last sent something.
    last_said: Option<Instant>,
    /// When to look at the screen next. `None` while nothing happens.
    look_at: Option<Instant>,
}

/// Something on its way into the terminal.
struct Sending {
    id: u64,
    what: What,
}

enum What {
    /// This part of the first prompt.
    First(Give),
    /// A prompt the person sent from the page.
    Said(String),
    /// What autonomous mode did, and when.
    Own(Act, Instant),
}

/// Whether autonomous mode is on.
fn on(plan: &Plan) -> bool {
    plan.keep_going || plan.repeat.is_some()
}

fn unix_ms() -> i64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.map_or(0, |since| since.as_millis() as i64)
}

/// Agents turn a little wheel in their title. Without it the title changes only
/// when it says something new.
fn still(title: &str) -> &str {
    title.trim_start_matches(|c: char| {
        c.is_whitespace() || "·✢✳✶✻✽".contains(c) || ('\u{2800}'..='\u{28ff}').contains(&c)
    })
}

impl State {
    fn new(agent: Agent) -> Self {
        Self {
            pty: None,
            seq_before: 0,
            run: 0,
            running: false,
            closed: false,
            exit_code: None,
            screen: Screen::new(80, 24),
            title: String::new(),
            bracketed: false,
            typing: Typing::default(),
            first: None,
            sending: None,
            drafts: Vec::new(),
            count: 0,
            prompt: None,
            autonomy: Autonomy::new(agent, Plan::default()),
            log: VecDeque::new(),
            last_output: Instant::now(),
            last_said: None,
            look_at: None,
        }
    }

    /// Returns the program before.
    fn begin(&mut self, agent: Agent, size: PtySize, first: Option<String>) -> Option<Arc<Pty>> {
        self.run += 1;
        self.running = true;
        self.exit_code = None;
        // Drawn again, an old program's questions to the terminal would be
        // answered to the new one.
        let old = self.pty.take();
        if let Some(old) = &old {
            self.seq_before = old.attach().0;
        }
        self.screen = Screen::new(size.cols, size.rows);
        self.title.clear();
        self.bracketed = false;
        self.typing.clear();
        self.first = first.map(FirstPrompt::new);
        self.last_output = Instant::now();
        self.look_at = None;
        // After a restart, waiting for a limit stays switched on. A prompt is
        // not repeated in a conversation that never had it.
        let plan = Plan {
            repeat: None,
            ..self.autonomy.plan().clone()
        };
        self.autonomy = Autonomy::new(agent, plan);
        old
    }

    /// The program, while it runs.
    fn program(&self) -> Result<&Arc<Pty>, &'static str> {
        self.pty.as_ref().filter(|_| self.running).ok_or(ENDED)
    }

    fn note(&mut self, what: Event, until: Option<i64>) {
        let at = unix_ms();
        let known = |last: &LogEntry| last.what == what && at - last.at < SAME_NEWS_MS;
        if what == Event::NeedsYou && self.log.back().is_some_and(known) {
            return;
        }
        if self.log.len() == LOG_ENTRIES {
            self.log.pop_front();
        }
        self.log.push_back(LogEntry { at, what, until });
    }

    /// Writes down what a look or the end of the program changed.
    fn note_phase(&mut self, before: &Phase) {
        let phase = self.autonomy.phase().clone();
        // With the last repeat the plan can become empty.
        let stopped = matches!(phase, Phase::Stopped { .. });
        if phase == *before || !on(self.autonomy.plan()) && !stopped {
            return;
        }
        match phase {
            Phase::Waiting { until } => {
                let known = matches!(before, Phase::Waiting { until: Some(_) });
                let news = until.is_some() && !known;
                if news || !matches!(before, Phase::Waiting { .. }) {
                    self.note(Event::Limit, until);
                }
            }
            Phase::NeedsYou => self.note(Event::NeedsYou, None),
            Phase::Stopped {
                reason: Stop::RepeatsDone,
            } => self.note(Event::Finished, None),
            Phase::Stopped { .. } => self.note(Event::Stopped, None),
            Phase::Off | Phase::Watching => {}
        }
    }

    fn carry_out(&mut self, live: &Arc<Live>, act: Act, now: &Moment) {
        let (bytes, then_return) = match &act {
            Act::Nothing => return,
            Act::Say(text) => (keys::paste(text, self.bracketed), true),
            Act::Press(keys) => (keys.as_bytes().to_vec(), false),
        };
        let what = What::Own(act.clone(), now.instant);
        if self.send(live, what, bytes, then_return).is_err() {
            self.told_own(act, now.instant, Outcome::Unsent);
        }
    }

    /// Only what the terminal took is written down as done.
    fn told_own(&mut self, act: Act, at: Instant, outcome: Outcome) {
        let before = self.autonomy.phase().clone();
        let repeat = self.autonomy.plan().repeat.as_ref();
        let again =
            matches!(&act, Act::Say(text) if repeat.is_some_and(|repeat| repeat.prompt == *text));
        self.autonomy.told(outcome);
        match (outcome, act) {
            (Outcome::Written, Act::Say(text)) => {
                self.last_said = Some(at);
                if again {
                    self.note(Event::Repeated, None);
                    self.prompt = Some(text);
                } else {
                    self.note(Event::Continued, None);
                }
            }
            (Outcome::Written, _) => {}
            (Outcome::Unsent, _) => self.note(Event::NotSent, None),
            (Outcome::Uncertain, _) => {
                self.note(Event::Uncertain, None);
                self.may_stand_in_line();
            }
        }
        self.note_phase(&before);
    }

    /// Puts something of Keebye's on its way. What becomes of it comes back to
    /// [`State::told`], unless the terminal refuses it at once.
    fn send(
        &mut self,
        live: &Arc<Live>,
        what: What,
        bytes: Vec<u8>,
        then_return: bool,
    ) -> Result<(), &'static str> {
        let program = self.program()?.clone();
        self.count += 1;
        let id = self.count;
        let live = Arc::downgrade(live);
        let told = move |outcome| {
            if let Some(live) = live.upgrade() {
                live.told(id, outcome);
            }
        };
        program.send(Message {
            bytes,
            then_return,
            told: Box::new(told),
        })?;
        self.sending = Some(Sending { id, what });
        Ok(())
    }

    /// Hears what became of something it sent.
    fn told(&mut self, id: u64, outcome: Outcome) {
        // The program can have ended before this came.
        let Some(sending) = self.sending.take_if(|sending| sending.id == id) else {
            return;
        };
        match sending.what {
            What::First(give) => self.told_first(give, outcome),
            What::Said(text) => {
                // "Continue now" is nothing another agent could go on with.
                if outcome == Outcome::Written && text != CONTINUE {
                    self.prompt = Some(text.clone());
                }
                self.settle(text, Delivery::after(outcome, false));
            }
            What::Own(act, at) => self.told_own(act, at, outcome),
        }
    }

    fn told_first(&mut self, give: Give, outcome: Outcome) {
        if give == Give::Paste && outcome == Outcome::Written {
            // The Return follows once the agent shows the text.
            return;
        }
        if let Some(first) = self.first.take() {
            let in_line = give == Give::Return;
            self.settle(first.text, Delivery::after(outcome, in_line));
        }
    }

    /// The program ended. Whatever was still on its way will not arrive.
    fn give_up(&mut self) {
        let sending = self.sending.take();
        if let Some(first) = self.first.take() {
            let pasted = first.pasted();
            let delivery = match sending {
                Some(_) => Delivery::Queued,
                None => Delivery::Waiting,
            };
            self.settle(first.text, delivery.given_up(pasted));
            return;
        }
        match sending.map(|sending| sending.what) {
            Some(What::Said(text)) => self.settle(text, Delivery::Queued.given_up(false)),
            Some(What::Own(..)) => self.note(Event::Uncertain, None),
            Some(What::First(_)) | None => {}
        }
    }

    /// The screen of an agent will tell whether it does.
    fn may_stand_in_line(&mut self) {
        self.typing.shown();
        self.typing.pressed();
    }

    /// A prompt has come as far as it will by itself.
    fn settle(&mut self, text: String, state: Delivery) {
        if state == Delivery::Written {
            self.typing.sent();
        }
        if state == Delivery::Uncertain {
            self.may_stand_in_line();
        }
        if state.needs_review() {
            self.count += 1;
            self.drafts.push(Draft {
                id: self.count,
                state,
                text,
            });
        }
    }

    /// The prompt that is not settled, the newest one first.
    fn draft(&self) -> Option<Draft> {
        let on_its_way = |state, text: &str| Draft {
            id: 0,
            state,
            text: text.to_owned(),
        };
        let known = self.drafts.last().cloned();
        known.or_else(|| match (&self.first, &self.sending) {
            (Some(first), None) => Some(on_its_way(Delivery::Waiting, &first.text)),
            (Some(first), Some(_)) => Some(on_its_way(Delivery::Queued, &first.text)),
            (None, Some(sending)) => match &sending.what {
                What::Said(text) => Some(on_its_way(Delivery::Queued, text)),
                What::First(_) | What::Own(..) => None,
            },
            (None, None) => None,
        })
    }

    fn line(&self, agent: Agent) -> Line {
        line(agent, &self.screen)
    }

    /// Sees whether something of the person is in the input line. The keys alone
    /// do not tell: Return may have gone to a menu that had just opened, and
    /// some keys delete a word or bring one back. Returns whether it is too
    /// early to say.
    fn read_line(&mut self, agent: Agent, now: Instant) -> bool {
        let Some(last_key) = self.typing.last_key() else {
            // A text can also come back by itself. Where suggestions are faint,
            // a bright one is the person's, or the first prompt before Return.
            let tells = agent != Agent::Shell && self.screen.knows_faint();
            if tells && self.first.is_none() && self.sending.is_none() {
                match self.line(agent) {
                    // The chosen row of a menu looks the same.
                    Line::Written if self.asks(agent, &Moment::now()) => {}
                    Line::Written => self.typing.shown(),
                    Line::Free => self.typing.emptied(),
                    Line::Unseen => {}
                }
            }
            return false;
        };
        if agent == Agent::Shell {
            // Its screen can show anything, so the keys have to do.
            self.typing.kept();
            return false;
        }
        let since = now.duration_since(last_key);
        if since < REDRAWN {
            return self.typing.unsure();
        }
        // An agent that has printed nothing may not have read the keys yet.
        let drawn = self.typing.unsure() || self.last_output > last_key;
        match self.line(agent) {
            Line::Written => self.typing.shown(),
            Line::Free if drawn => {
                self.typing.emptied();
                if since >= FORGOTTEN {
                    self.typing.forget_keys();
                }
            }
            Line::Free | Line::Unseen => {}
        }
        false
    }

    /// Lets autonomous mode look at the screen, and does what it asks for.
    fn observe(&mut self, live: &Arc<Live>, now: &Moment) {
        if self.sending.is_some() {
            return;
        }
        let before = self.autonomy.phase().clone();
        let quiet = now.instant.duration_since(self.last_output);
        let act = self.autonomy.observe(&Seen {
            now: now.unix,
            utc_offset: now.utc_offset,
            screen: &self.screen.text(),
            quiet_ms: quiet.as_millis() as u64,
            drafting: self.typing.drafting(),
            sent: self.typing.take_sent(),
        });
        self.note_phase(&before);
        self.carry_out(live, act, now);
    }

    /// Whether a question is open right now. The phase is as old as the last
    /// look, and a Return must not answer what has just appeared. Without a
    /// plan the menu at a limit counts as well.
    fn asks(&self, agent: Agent, now: &Moment) -> bool {
        if agent == Agent::Shell {
            return false;
        }
        let mut look = Autonomy::new(agent, Plan::default());
        look.observe(&Seen {
            now: now.unix,
            utc_offset: now.utc_offset,
            screen: &self.screen.text(),
            quiet_ms: LOOK_EVERY.as_millis() as u64,
            drafting: false,
            sent: false,
        });
        *look.phase() == Phase::NeedsYou
    }

    /// Gives a waiting first prompt to a program that is ready for it.
    fn give_prompt(&mut self, live: &Arc<Live>, now: &Moment) {
        if self.first.is_none() || self.sending.is_some() {
            return;
        }
        let agent = live.about.agent;
        let asks = self.asks(agent, now);
        let Some(first) = &mut self.first else {
            return;
        };
        let give = first.look(
            agent,
            &Look {
                now: now.instant,
                screen: &self.screen.text(),
                quiet: now.instant.duration_since(self.last_output),
                asks,
                marks_pastes: self.bracketed,
                drafting: self.typing.drafting(),
            },
        );
        let bytes = match give {
            Give::Nothing => {
                match first.end() {
                    // The person has it in front of them and goes on with it.
                    Some(End::Taken) => self.first = None,
                    Some(End::Lost) => self.told_first(Give::Return, Outcome::Uncertain),
                    Some(End::Sent) | None => {}
                }
                return;
            }
            Give::Paste | Give::PasteAndReturn => keys::paste(&first.text, self.bracketed),
            Give::Return => b"\r".to_vec(),
        };
        let then_return = give == Give::PasteAndReturn;
        if self
            .send(live, What::First(give), bytes, then_return)
            .is_err()
        {
            self.told_first(give, Outcome::Unsent);
        }
    }

    /// The phase as the page shows it.
    fn phase(&self) -> Phase {
        if self.first.as_ref().is_some_and(FirstPrompt::blocked) {
            return Phase::NeedsYou;
        }
        self.autonomy.phase().clone()
    }

    /// Everything a look can change for the page.
    fn shown(&self) -> (Phase, u32, Option<LogEntry>, Option<Delivery>) {
        let news = self.log.back().cloned();
        let draft = self.draft().map(|draft| draft.state);
        (self.phase(), self.autonomy.sent(), news, draft)
    }
}

impl Live {
    pub fn new(about: About, prepare: Prepare, page: Arc<dyn Page>, clock: Arc<Clock>) -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            state: Mutex::new(State::new(about.agent)),
            about,
            prepare,
            page,
            clock,
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Starts the program, also again after it ended. Blocks while Git checks
    /// the folder.
    pub fn start(self: &Arc<Self>, size: PtySize, prompt: Option<&str>) -> Result<(), String> {
        if self.running() {
            return Err(STILL_RUNNING.into());
        }
        let ready = (self.prepare)(prompt)?;
        let (run, after, old) = {
            let mut state = self.state();
            if state.running {
                return Err(STILL_RUNNING.into());
            }
            let old = state.begin(self.about.agent, size, ready.paste);
            if let Some(prompt) = prompt.map(keys::prompt).filter(|text| !text.is_empty()) {
                state.prompt = Some(prompt);
            }
            (state.run, state.seq_before, old)
        };
        // What it left in the background would be out of reach from now on.
        if let Some(old) = old {
            old.stop();
        }
        let feed = Feed {
            live: Arc::downgrade(self),
            run,
        };
        let started = Pty::start(ready.command, size, after, Arc::new(feed));
        let mut state = self.state();
        let pty = match started {
            Ok(pty) => pty,
            Err(problem) => {
                state.running = false;
                state.give_up();
                state.autonomy.closed();
                return Err(problem.into());
            }
        };
        state.pty = Some(pty.clone());
        let closed = state.closed;
        drop(state);
        if closed {
            pty.stop();
            return Err(ENDED.into());
        }
        Ok(())
    }

    /// The same agent in the same folder, without its first prompt.
    pub fn restart(self: &Arc<Self>, size: PtySize) -> Result<(), String> {
        let started = self.start(size, None);
        self.page.changed();
        started
    }

    pub fn running(&self) -> bool {
        self.state().running
    }

    /// Whether it goes on by itself once a usage limit resets.
    pub fn waits(&self) -> bool {
        let state = self.state();
        state.running && matches!(state.phase(), Phase::Waiting { .. })
    }

    /// An agent that has not ended, or a shell that runs something.
    pub fn busy(&self) -> bool {
        let program = self.state().program().ok().cloned();
        program.is_some_and(|program| self.about.agent != Agent::Shell || program.busy())
    }

    /// A question is open, or a prompt did not arrive.
    pub fn needs_person(&self) -> bool {
        let state = self.state();
        !state.drafts.is_empty() || state.running && state.phase() == Phase::NeedsYou
    }

    /// Hears what became of something it sent, from the thread that writes.
    fn told(&self, id: u64, outcome: Outcome) {
        self.state().told(id, outcome);
        self.clock.wake();
        self.page.changed();
    }

    /// Everything the running program printed, or the last one that ran.
    pub fn attach(&self) -> Attached {
        let state = self.state();
        let kept = state.pty.as_ref().map(|pty| pty.attach());
        let (seq, data) = kept.unwrap_or((state.seq_before, String::new()));
        Attached { seq, data }
    }

    pub fn view(&self) -> Terminal {
        let state = self.state();
        Terminal {
            id: self.id.clone(),
            agent: self.about.agent,
            title: state.title.clone(),
            project: self.about.project.clone(),
            project_name: self.about.project_name.clone(),
            access: self.about.access,
            running: state.running,
            exit_code: state.exit_code,
            plan: state.autonomy.plan().clone(),
            phase: state.phase(),
            repeats: state.autonomy.repeats(),
            prompt: state.prompt.clone(),
            draft: state.draft(),
            log: state.log.iter().cloned().collect(),
        }
    }

    /// What the person typed.
    pub fn input(&self, keys: String) -> Result<(), &'static str> {
        let mut state = self.state();
        let program = state.program()?.clone();
        // A key that answers a menu needs no Return, and Return there sends no
        // draft. An answer in the input line is a draft like any other: the
        // agent can also ask in plain words. The phase knows of more menus, but
        // a draft alone is reason enough for it.
        let agent = self.about.agent;
        let blocked = state.phase() == Phase::NeedsYou && !state.typing.drafting();
        let answers = !has_line(agent, &state.screen.text())
            && (blocked || state.asks(agent, &Moment::now()));
        program.write(keys.clone().into_bytes())?;
        if answers {
            state.typing.pressed();
        } else {
            state.typing.keys(&keys);
        }
        Ok(())
    }

    /// Puts a text into the program's input line and leaves it there.
    pub fn insert(&self, text: &str) -> Result<(), &'static str> {
        let bracketed = self.state().bracketed;
        let pasted = keys::paste(text, bracketed);
        self.input(String::from_utf8(pasted).unwrap_or_default())
    }

    /// Sends a prompt for the person, but only into an input line. Return would
    /// answer an open question, and something half typed would go with it.
    /// Says whether it is on its way.
    pub fn say(self: &Arc<Self>, text: &str) -> bool {
        let mut state = self.state();
        let agent = self.about.agent;
        let now = Moment::now();
        state.read_line(agent, now.instant);
        let open = agent == Agent::Shell
            || first_row(agent, &state.screen.text()).is_some() && !state.asks(agent, &now);
        // Right after a key the screen may show more than the keys tell.
        let written = agent != Agent::Shell
            && state.typing.last_key().is_some()
            && state.line(agent) == Line::Written;
        let busy = state.first.is_some() || state.sending.is_some();
        if busy || state.typing.drafting() || written {
            return false;
        }
        let prompt = keys::prompt(text);
        if !open {
            // The agent's own menu at its limit is open. Autonomous mode knows
            // how to close it.
            let goes_on = prompt == CONTINUE && state.running && state.autonomy.continue_now();
            if goes_on {
                state.look_at = Some(Instant::now());
                drop(state);
                self.clock.wake();
            }
            return goes_on;
        }
        let pasted = keys::paste(&prompt, state.bracketed);
        state.send(self, What::Said(prompt), pasted, true).is_ok()
    }

    /// Returns at once. [`Live::apply_size`] may block.
    pub fn want_size(&self, size: PtySize) {
        let mut state = self.state();
        state.screen.resize(size.cols, size.rows);
        if let Some(pty) = &state.pty {
            pty.want_size(size);
        }
    }

    pub fn apply_size(&self) {
        let pty = self.state().pty.clone();
        if let Some(pty) = pty {
            pty.apply_size();
        }
    }

    pub fn set_plan(&self, plan: Plan) {
        let mut state = self.state();
        state.autonomy.set_plan(plan);
        state.look_at = state.running.then(Instant::now);
        drop(state);
        self.clock.wake();
        self.page.changed();
    }

    /// Ends the program and everything it started. Blocks for up to a second.
    pub fn stop(&self) {
        let pty = {
            let mut state = self.state();
            state.closed = true;
            state.look_at = None;
            state.pty.clone()
        };
        if let Some(pty) = pty {
            pty.stop();
        }
    }

    /// The program that has the terminal right now, and its folder. In a shell
    /// that is the command it runs, and an agent also when `node` started it.
    pub fn in_front(&self) -> Option<(String, PathBuf)> {
        let program = self.state().program().ok()?.clone();
        let agent = match self.about.agent {
            Agent::Claude => Some("claude"),
            Agent::Codex => Some("codex"),
            Agent::Shell => None,
        };
        #[cfg(target_os = "macos")]
        {
            // A program of another user, like `sudo` at its password prompt,
            // cannot be looked into. The pane has the keyboard all the same,
            // and without it the words would take the way through the clipboard.
            let Some((front, own)) = crate::terminal::foreground_in(program.pid()) else {
                return Some((String::new(), PathBuf::from(&self.about.project)));
            };
            // An agent can run under the name of its runtime or its version.
            let name = agent.filter(|_| own);
            Some((name.map_or(front.process, Into::into), front.cwd))
        }
        #[cfg(windows)]
        {
            let _ = program;
            let name = agent.unwrap_or("shell").to_owned();
            Some((name, PathBuf::from(&self.about.project)))
        }
    }

    /// Whether the program reads a line without showing it, as for a password.
    #[cfg(target_os = "macos")]
    pub fn hides_input(&self) -> bool {
        let Some(program) = self.state().program().ok().cloned() else {
            return false;
        };
        let modes = program.device(|master| {
            let device = master.as_raw_fd()?;
            // SAFETY: `master` keeps the descriptor open, and the call fills the
            // plain structure when it succeeds.
            unsafe {
                let mut modes: libc::termios = std::mem::zeroed();
                (libc::tcgetattr(device, &mut modes) == 0).then_some(modes.c_lflag)
            }
        });
        modes.is_some_and(|modes| modes & libc::ICANON != 0 && modes & libc::ECHO == 0)
    }

    /// Windows does not tell.
    #[cfg(windows)]
    pub fn hides_input(&self) -> bool {
        false
    }

    /// Nothing is on its way into the terminal.
    #[cfg(all(test, target_os = "macos"))]
    pub fn is_idle(&self) -> bool {
        self.state().sending.is_none()
    }

    /// Lets a test look at a time of its own choice.
    #[cfg(all(test, target_os = "macos"))]
    pub fn look_next(&self) {
        self.state().look_at = Some(Instant::now());
    }

    /// Looks at the screen if it is time, and does what autonomous mode asks
    /// for. Returns when to look again.
    pub fn look(self: &Arc<Self>, now: &Moment, permitted: &dyn Fn() -> bool) -> Option<Instant> {
        let mut state = self.state();
        let at = state.look_at.filter(|_| state.running)?;
        if at > now.instant {
            return Some(at);
        }
        let watched = on(state.autonomy.plan()) && self.about.agent != Agent::Shell;
        drop(state);
        // Asking the account can take as long as a question of the keychain is
        // open, and every key the person types needs the state.
        // Without an account that may use it, autonomous mode does not even
        // count: it goes on where it was.
        let paused = watched && !permitted();
        state = self.state();
        if !state.running {
            return None;
        }
        let before = state.shown();
        let too_early = state.read_line(self.about.agent, now.instant);
        if self.about.agent != Agent::Shell && !paused {
            state.observe(self, now);
        }
        state.give_prompt(self, now);
        let changed = state.shown() != before;
        let settled = now.instant.duration_since(state.last_output) >= SETTLED;
        let stopped = matches!(state.autonomy.phase(), Phase::Stopped { .. });
        let waits =
            state.sending.is_some() || state.first.as_ref().is_some_and(FirstPrompt::look_again);
        let idle = settled && !waits && !too_early && (!watched || stopped);
        state.look_at = (!idle).then(|| now.instant + LOOK_EVERY);
        let next = state.look_at;
        drop(state);
        if changed {
            self.page.changed();
        }
        next
    }

    /// Leaves the screen alone until then, whoever wakes the clock.
    pub fn look_later(&self, at: Instant) -> Instant {
        self.state().look_at = Some(at);
        at
    }

    /// Whether the computer has to stay awake for this terminal.
    pub fn needs_computer(&self, now: &Moment) -> bool {
        let state = self.state();
        if !state.running {
            return false;
        }
        match state.autonomy.phase() {
            Phase::Watching => {
                let last = state.last_said.max(Some(state.last_output));
                last.is_some_and(|last| now.instant.duration_since(last) < WORKING)
            }
            Phase::Waiting { until } => until.is_none_or(|at| stays_awake(now.unix, at)),
            Phase::Off | Phase::NeedsYou | Phase::Stopped { .. } => false,
        }
    }

    fn output(&self, run: u32, seq: u64, text: &str) {
        let mut state = self.state();
        if state.run != run || state.closed {
            return;
        }
        state.screen.feed(text);
        state.last_output = Instant::now();
        let title = still(state.screen.title()).to_owned();
        let changed = title != state.title;
        state.title = title;
        state.bracketed = state.screen.bracketed_paste();
        let observed = self.about.agent != Agent::Shell || state.first.is_some();
        let wake = observed && state.look_at.is_none();
        if wake {
            state.look_at = Some(state.last_output + LOOK_EVERY);
        }
        drop(state);
        self.page.output(&self.id, seq, text);
        if wake {
            self.clock.wake();
        }
        if changed {
            self.page.changed();
        }
    }

    fn ended(&self, run: u32, code: Option<i32>) {
        let mut state = self.state();
        if state.run != run {
            return;
        }
        state.running = false;
        state.exit_code = code;
        state.give_up();
        state.look_at = None;
        let before = state.autonomy.phase().clone();
        state.autonomy.closed();
        state.note_phase(&before);
        let closed = state.closed;
        drop(state);
        // The computer may sleep again.
        self.clock.wake();
        if !closed {
            self.page.changed();
        }
    }
}

/// Carries the news of one start to its terminal.
struct Feed {
    live: Weak<Live>,
    run: u32,
}

impl Watch for Feed {
    fn output(&self, seq: u64, text: &str) {
        if let Some(live) = self.live.upgrade() {
            live.output(self.run, seq, text);
        }
    }

    fn ended(&self, code: Option<i32>) {
        if let Some(live) = self.live.upgrade() {
            live.ended(self.run, code);
        }
    }
}
