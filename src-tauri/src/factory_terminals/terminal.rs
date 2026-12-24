//! One terminal: its program, what its screen shows, and what autonomous mode
//! does there. It outlives its program, so that the last output stays readable
//! and the same agent can start again in the same folder.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use keebye_core::autonomy::{Act, Agent, Autonomy, Phase, Plan, Seen, Stop, Verdict, CONTINUE};
use keebye_core::crew::CrewId;
use keebye_core::delivery::{Delivery, Outcome};
use keebye_core::owner::{may_read, Account, Standing};
use keebye_core::run_limits::{self, Work};
use keebye_core::run_record::{codex_farewell, Record};
use keebye_core::run_state::{self, Report, RunKind, Then};
use keebye_core::screen::Screen;
use keebye_core::task_limit::stays_awake;
use portable_pty::PtySize;

use super::clock::{Clock, Moment};
use super::first_prompt::{End, FirstPrompt, Give, Look};
use super::input_line::{first_row, has_line, holds, line, Line};
use super::keys::{self, Typing};
use super::launch::Ready;
use super::pty::{Message, Pty, Watch, ENDED};
use super::run::{self, Run};
use super::{Access, Attached, Draft, Event, LogEntry, Terminal};
use crate::factory_runs::check::{self, Ticket};
use crate::factory_runs::instructions::Paper;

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
const NO_DRAFT: &str = "This prompt is not waiting any more.";
const START_FIRST: &str = "This terminal has ended. Start it again first.";
const LINE_TAKEN: &str = "The terminal cannot take a prompt right now. Answer its question, or send or delete what is in its input line.";
const CHANGED: &str = "Your account or its plan has changed meanwhile, so nothing was started.";

/// Where terminals tell the page about themselves.
pub(super) trait Page: Send + Sync + 'static {
    fn output(&self, id: &str, seq: u64, text: &str);
    /// Something in the list is different.
    fn changed(&self);
    /// Keeps a run for later. Returns at once.
    fn remember(&self, owner: &Account, record: Record);
    /// The person closed that run.
    fn forget(&self, owner: &Account, id: &str);
    /// How a terminal stands now, which may be the same as before.
    fn stands(&self, report: Report);
    /// It is closed, or belongs to somebody else than who is signed in.
    fn gone(&self, id: &str);
}

/// The account behind the terminals. Both can wait for a question of the
/// keychain, so nobody asks while holding a terminal.
pub(super) trait Accounts: Send + Sync + 'static {
    fn who(&self) -> Option<Account>;
    /// Whether it may work with agents.
    fn may_work(&self) -> bool;
}

/// Whether what `owner` started may go on. Without an owner nobody was signed
/// in, and that has to be so still.
fn standing(accounts: &dyn Accounts, owner: Option<&Account>) -> Standing {
    // In this order: what was true of an account that has left meanwhile does
    // not count for the next one.
    let may_work = accounts.may_work();
    let now = accounts.who();
    match owner {
        Some(owner) => owner.standing(now.as_ref(), may_work),
        None if now.is_none() => Standing::Hold,
        None => Standing::Other,
    }
}

/// Makes the command anew for every start. Takes the first prompt.
pub(super) type Prepare = Box<dyn Fn(Option<&str>) -> Result<Ready, String> + Send + Sync>;

pub(super) struct About {
    pub agent: Agent,
    pub access: Access,
    pub crew: Option<CrewId>,
    pub project: String,
    pub project_name: String,
}

pub(super) struct Live {
    pub id: String,
    pub about: About,
    prepare: Prepare,
    page: Arc<dyn Page>,
    accounts: Arc<dyn Accounts>,
    clock: Arc<Clock>,
    state: Mutex<State>,
}

struct State {
    /// The program of the latest start. It stays after its end for its output,
    /// until the next start.
    pty: Option<Arc<Pty>>,
    /// The last output event before the latest start.
    seq_before: u64,
    /// What the person who started it calls this member of the crew.
    name: Option<String>,
    /// The instructions that the program reads.
    paper: Option<Paper>,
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
    /// Who started the program. A first prompt is theirs.
    owner: Option<Account>,
    /// A first prompt that waits until the program can take it.
    first: Option<FirstPrompt>,
    /// What Keebye sent and has not heard of yet. Nothing else goes in
    /// meanwhile.
    sending: Option<Sending>,
    /// Prompts that did not arrive, or perhaps not. They stay until the person
    /// sends or discards them.
    drafts: Vec<(Draft, Option<Account>)>,
    /// Counts what was sent and what was kept, to tell them apart.
    count: u64,
    /// The person's latest prompt that went through Keebye.
    prompt: Option<(String, Option<Account>)>,
    /// Who switched autonomous mode on.
    planner: Option<Account>,
    autonomy: Autonomy,
    /// The check that runs for it.
    check: Option<Arc<Ticket>>,
    /// Why the check could not run.
    problem: Option<String>,
    log: VecDeque<LogEntry>,
    /// What is kept of it for the time after Keebye was closed.
    kept: Run,
    last_output: Instant,
    /// When autonomous mode last sent something.
    last_said: Option<Instant>,
    /// When to look at the screen next. `None` while nothing happens.
    look_at: Option<Instant>,
    /// Follows how the agent stands since the latest start.
    watch: run_state::Watch,
    started: Instant,
    /// When to tell that next. `None` while it cannot have changed.
    tell_at: Option<Instant>,
}

/// Something on its way into the terminal.
struct Sending {
    id: u64,
    what: What,
    /// Who wanted it.
    owner: Option<Account>,
    /// Nobody wants it any more.
    cancelled: bool,
}

enum What {
    /// This part of the first prompt, and how that was before.
    First(FirstPrompt, Give),
    /// A prompt the person sent from the page.
    Said(String),
    /// What autonomous mode did, and when. `again` for the prompt of the plan.
    Own { act: Act, again: bool, at: Instant },
}

fn name(agent: Agent) -> &'static str {
    match agent {
        Agent::Claude => "Claude Code",
        Agent::Codex => "Codex",
        Agent::Shell => "Shell",
    }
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
            name: None,
            paper: None,
            run: 0,
            running: false,
            closed: false,
            exit_code: None,
            screen: Screen::new(80, 24),
            title: String::new(),
            bracketed: false,
            typing: Typing::default(),
            owner: None,
            first: None,
            sending: None,
            drafts: Vec::new(),
            count: 0,
            prompt: None,
            planner: None,
            autonomy: Autonomy::new(agent, Plan::default()),
            check: None,
            problem: None,
            log: VecDeque::new(),
            kept: Run::new(unix_ms()),
            last_output: Instant::now(),
            last_said: None,
            look_at: None,
            watch: run_state::Watch::default(),
            started: Instant::now(),
            tell_at: None,
        }
    }

    /// Returns the program before.
    fn begin(
        &mut self,
        agent: Agent,
        size: PtySize,
        first: Option<String>,
        owner: Account,
    ) -> Option<Arc<Pty>> {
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
        self.watch = run_state::Watch::default();
        self.started = self.last_output;
        self.tell_at = Some(self.started);
        // After a restart, waiting for a limit stays switched on for the person
        // who wanted it. A prompt is not repeated in a conversation that never
        // had it.
        self.planner.take_if(|planner| !planner.is(&owner));
        if self.owner.as_ref().is_some_and(|before| !before.is(&owner)) {
            self.kept.prompt = None;
        }
        let mut autonomy = Autonomy::new(agent, Plan::default());
        if self.planner.is_some() {
            autonomy.set_plan(Plan {
                keep_going: self.autonomy.plan().keep_going,
                repeat: None,
            });
            autonomy.set_limits(self.autonomy.work().cloned());
        }
        self.autonomy = autonomy;
        self.owner = Some(owner);
        old
    }

    /// `at` on the clock of [`run_state`], which starts with the program.
    fn ms(&self, at: Instant) -> u64 {
        at.saturating_duration_since(self.started).as_millis() as u64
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
        if phase == *before || !self.autonomy.is_on() && !stopped {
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
            Phase::Stopped {
                reason: Stop::TimeUp,
            } => self.note(Event::TimeUp, None),
            Phase::Stopped { .. } => self.note(Event::Stopped, None),
            Phase::Off | Phase::Watching => {}
        }
    }

    fn carry_out(&mut self, live: &Arc<Live>, act: Act, now: &Moment) {
        let (bytes, then_return) = match &act {
            // The look that asked for the check starts it.
            Act::Nothing | Act::Check => return,
            Act::Say(text) => (keys::paste(text, self.bracketed), true),
            Act::Press(keys) => (keys.as_bytes().to_vec(), false),
        };
        let repeat = self.autonomy.plan().repeat.as_ref();
        let again =
            matches!(&act, Act::Say(text) if repeat.is_some_and(|repeat| repeat.prompt == *text));
        let at = now.instant;
        let what = What::Own {
            act: act.clone(),
            again,
            at,
        };
        let owner = self.planner.clone();
        if self
            .send(live, what, owner.clone(), bytes, then_return)
            .is_err()
        {
            self.told_own(act, again, at, owner, Outcome::Unsent);
        }
    }

    /// Only what the terminal took is written down as done.
    fn told_own(
        &mut self,
        act: Act,
        again: bool,
        at: Instant,
        owner: Option<Account>,
        outcome: Outcome,
    ) {
        let before = self.autonomy.phase().clone();
        self.autonomy.told(outcome);
        match (outcome, act) {
            (Outcome::Written, Act::Say(text)) => {
                self.last_said = Some(at);
                if again {
                    self.note(Event::Repeated, None);
                    self.prompt = Some((text, owner));
                } else if text == CONTINUE {
                    self.note(Event::Continued, None);
                } else {
                    self.note(Event::Repair, None);
                }
            }
            (Outcome::Written, _) => {}
            // As if it had not been tried.
            (Outcome::HeldBack, _) => return,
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
        owner: Option<Account>,
        bytes: Vec<u8>,
        then_return: bool,
    ) -> Result<(), &'static str> {
        let program = self.program()?.clone();
        self.count += 1;
        let id = self.count;
        let weak = Arc::downgrade(live);
        let told = move |outcome| {
            if let Some(live) = weak.upgrade() {
                live.told(id, outcome);
            }
        };
        let weak = Arc::downgrade(live);
        let from = owner.clone();
        // The person can send a prompt without Pro, as they can type one.
        let needs_pro = !matches!(what, What::Said(_));
        let may = move || {
            weak.upgrade()
                .is_some_and(|live| live.may_send(id, from.as_ref(), needs_pro))
        };
        program.send(Message {
            bytes,
            then_return,
            may: Box::new(may),
            told: Box::new(told),
        })?;
        self.sending = Some(Sending {
            id,
            what,
            owner,
            cancelled: false,
        });
        Ok(())
    }

    /// Hears what became of something it sent.
    fn told(&mut self, id: u64, outcome: Outcome) {
        // The program can have ended before this came.
        let Some(sending) = self.sending.take_if(|sending| sending.id == id) else {
            return;
        };
        let owner = sending.owner;
        match sending.what {
            // The next look decides whether it still waits for its moment.
            What::First(before, _) if outcome == Outcome::HeldBack => self.first = Some(before),
            What::First(_, give) => self.told_first(give, outcome),
            What::Said(text) => {
                // "Continue now" is nothing another agent could go on with.
                if outcome == Outcome::Written && text != CONTINUE {
                    if owner.is_some() && owner == self.owner {
                        self.kept.prompt.get_or_insert(text.clone());
                    }
                    self.prompt = Some((text.clone(), owner.clone()));
                }
                self.settle(text, owner, Delivery::after(outcome, false));
            }
            What::Own { act, again, at } => self.told_own(act, again, at, owner, outcome),
        }
    }

    /// The run as it is now, and whose it is. A shell has none, and neither has
    /// an agent without a project: the person only signs in there.
    fn record(&self, live: &Live) -> Option<(Account, Record)> {
        let about = &live.about;
        let is_run = about.agent != Agent::Shell && !about.project.is_empty();
        let owner = self.owner.clone().filter(|_| is_run)?;
        let mut plan = Plan::default();
        let mut work = None;
        if self
            .planner
            .as_ref()
            .is_some_and(|planner| planner.is(&owner))
        {
            plan = self.autonomy.plan().clone();
            let gone = self.autonomy.repeats_gone();
            plan.repeat = plan.repeat.and_then(|mut repeat| {
                repeat.times = repeat.times.saturating_sub(gone);
                (repeat.times > 0).then_some(repeat)
            });
            work = self.autonomy.work();
        }
        // To the minute, because every change is written down. Without a number
        // of hours nobody counts them.
        let hours = work.is_some_and(|work| work.ends_at().is_some());
        let (used, sent) = work.map_or((0, 0), |work| work.used(Moment::now().unix));
        // One that is on its way may arrive after this is written down.
        let sent = sent + u32::from(work.is_some() && self.autonomy.is_prompting());
        let run = &self.kept;
        let record = Record {
            id: live.id.clone(),
            crew: about.crew,
            agent: about.agent,
            access: about.access,
            project: about.project.clone(),
            project_name: about.project_name.clone(),
            conversation: run.conversation.clone(),
            began: run.began,
            prompt: run.prompt.clone(),
            plan,
            limits: work.map(|work| work.limits().clone()),
            used: if hours { used / 60 * 60 } else { 0 },
            sent,
            state: run::state(self.running, &self.phase(), &self.autonomy),
            journal: self.log.iter().cloned().collect(),
            opened_at: run.opened_at,
            last_at: unix_ms(),
        };
        Some((owner, record))
    }

    fn told_first(&mut self, give: Give, outcome: Outcome) {
        if give == Give::Paste && outcome == Outcome::Written {
            // The Return follows once the agent shows the text.
            return;
        }
        if let Some(first) = self.first.take() {
            let in_line = give == Give::Return;
            let owner = self.owner.clone();
            self.settle(first.text, owner, Delivery::after(outcome, in_line));
        }
    }

    /// Its account is gone. It takes a new yes to send it.
    fn withdraw_first(&mut self) {
        if self.sending.is_some() {
            // That is asked about before anything goes in.
            return;
        }
        if let Some(first) = self.first.take() {
            let state = Delivery::Waiting.given_up(first.pasted());
            self.settle(first.text, self.owner.clone(), state);
        }
    }

    /// Takes a plan of `planner`.
    fn set_plan(&mut self, plan: Plan, planner: Option<Account>) {
        let same = plan.repeat == self.autonomy.plan().repeat && plan != Plan::default();
        if let Some(sending) = &mut self.sending {
            // What the old plan wanted is stopped, if there is still time.
            let own = matches!(sending.what, What::Own { .. });
            sending.cancelled |= own && !same;
        }
        self.leave_to(planner.as_ref());
        self.autonomy.set_plan(plan);
        self.planner = planner.filter(|_| self.autonomy.is_on());
    }

    /// Takes limits of `planner`, or none, which anybody may ask for.
    fn set_limits(&mut self, work: Option<Work>, planner: Option<Account>) {
        self.stop_check();
        self.problem = None;
        if work.is_some() {
            self.leave_to(planner.as_ref());
            self.planner = planner;
        }
        self.autonomy.set_limits(work);
        self.planner.take_if(|_| !self.autonomy.is_on());
    }

    /// Starts the check that autonomous mode waits for, and ends one that nobody
    /// waits for any more.
    fn follow_check(&mut self, live: &Arc<Live>, may: bool) {
        if !may || !self.autonomy.checking() {
            self.stop_check();
            return;
        }
        let command = self
            .autonomy
            .work()
            .and_then(|work| work.limits().check.clone());
        let (Some(command), None) = (command, &self.check) else {
            return;
        };
        self.problem = None;
        let weak = Arc::downgrade(live);
        let ended = move |ticket: &Arc<Ticket>, outcome| {
            if let Some(live) = weak.upgrade() {
                live.check_ended(ticket, outcome);
            }
        };
        match check::start(command, PathBuf::from(&live.about.project), ended) {
            Ok(ticket) => self.check = Some(ticket),
            Err(error) => self.checked(check::Outcome::NotRun(format!(
                "The check did not start: {error}"
            ))),
        }
    }

    /// Whatever it would have said does not count any more.
    fn stop_check(&mut self) {
        if let Some(check) = self.check.take() {
            // Ending a program takes up to a second.
            std::thread::spawn(move || check.stop());
        }
    }

    fn checked(&mut self, outcome: check::Outcome) {
        let before = self.autonomy.phase().clone();
        let limits = self.autonomy.work().map(|work| work.limits().clone());
        let limits = limits.unwrap_or_default();
        let now = Moment::now().unix;
        match outcome {
            check::Outcome::Passed => {
                self.note(Event::CheckPassed, None);
                self.autonomy.checked(true, String::new(), now);
            }
            check::Outcome::Failed { how, output } => {
                self.note(Event::CheckFailed, None);
                let command = limits.check.unwrap_or_default();
                let output = limits.tell_agent.then_some(output.as_str());
                let repair = run_limits::repair(&command, &how, output);
                self.autonomy.checked(false, repair, now);
            }
            check::Outcome::NotRun(why) => {
                self.problem = Some(why);
                self.autonomy.cannot_check();
            }
            // Something else ended it. The next look asks for it again.
            check::Outcome::Stopped => {}
        }
        self.note_phase(&before);
    }

    /// Nobody goes on with the plan or the limits of somebody else.
    fn leave_to(&mut self, planner: Option<&Account>) {
        let other = |old: &Account| planner.is_some_and(|planner| !old.is(planner));
        if self.planner.as_ref().is_some_and(other) {
            self.autonomy.set_plan(Plan::default());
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
            self.settle(first.text, self.owner.clone(), delivery.given_up(pasted));
            return;
        }
        let Some(Sending { what, owner, .. }) = sending else {
            return;
        };
        match what {
            What::Said(text) => self.settle(text, owner, Delivery::Queued.given_up(false)),
            What::Own { .. } => {
                self.autonomy.told(Outcome::Uncertain);
                self.note(Event::Uncertain, None);
            }
            What::First(..) => {}
        }
    }

    /// The screen of an agent will tell whether it does.
    fn may_stand_in_line(&mut self) {
        self.typing.shown();
        self.typing.pressed();
    }

    /// A prompt has come as far as it will by itself.
    fn settle(&mut self, text: String, owner: Option<Account>, state: Delivery) {
        if state == Delivery::Written {
            self.typing.sent();
        }
        if state == Delivery::Uncertain {
            self.may_stand_in_line();
        }
        if state.needs_review() {
            self.count += 1;
            let draft = Draft {
                id: self.count,
                state,
                text,
            };
            self.drafts.push((draft, owner));
        }
    }

    /// The prompts of `viewer` that did not arrive, or perhaps not.
    fn drafts_of<'a>(&'a self, viewer: Option<&'a Account>) -> impl Iterator<Item = &'a Draft> {
        let own = move |owner: &Option<Account>| may_read(owner.as_ref(), viewer);
        self.drafts
            .iter()
            .filter(move |(_, owner)| own(owner))
            .map(|(draft, _)| draft)
    }

    /// The prompt of `viewer` that is not settled, the newest one first.
    fn draft(&self, viewer: Option<&Account>) -> Option<Draft> {
        if let Some(known) = self.drafts_of(viewer).last() {
            return Some(known.clone());
        }
        let (state, text, owner) = match (&self.first, &self.sending) {
            (Some(first), None) => (Delivery::Waiting, &first.text, &self.owner),
            (Some(first), Some(_)) => (Delivery::Queued, &first.text, &self.owner),
            (
                None,
                Some(Sending {
                    what: What::Said(text),
                    owner,
                    ..
                }),
            ) => (Delivery::Queued, text, owner),
            _ => return None,
        };
        may_read(owner.as_ref(), viewer).then(|| Draft {
            id: 0,
            state,
            text: text.clone(),
        })
    }

    /// The plan as `viewer` may see it. The prompt in it belongs to its writer.
    fn plan_for(&self, viewer: Option<&Account>) -> Plan {
        let mut plan = self.autonomy.plan().clone();
        if !may_read(self.planner.as_ref(), viewer) {
            if let Some(repeat) = &mut plan.repeat {
                repeat.prompt.clear();
            }
        }
        plan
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

    /// The same, while `text` may stand in the input line. A list looks like a
    /// menu there.
    fn asks_beside(&self, text: &str, agent: Agent, now: &Moment) -> bool {
        self.asks(agent, now) && !holds(agent, &self.screen.text(), text)
    }

    /// Gives a waiting first prompt to a program that is ready for it.
    fn give_prompt(&mut self, live: &Arc<Live>, now: &Moment) {
        let agent = live.about.agent;
        let asks = match &self.first {
            Some(first) if self.sending.is_none() => self.asks_beside(&first.text, agent, now),
            _ => return,
        };
        let Some(first) = &mut self.first else {
            return;
        };
        let before = first.clone();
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
        let what = What::First(before, give);
        let owner = self.owner.clone();
        if self.send(live, what, owner, bytes, then_return).is_err() {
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

    /// What Keebye does after the work of the agent.
    fn then(&self) -> Then {
        if self.autonomy.checking() {
            Then::Check
        } else if self.autonomy.follows() || self.sending.is_some() {
            Then::Prompt
        } else if self.autonomy.verdict() == Some(Verdict::Checked) {
            Then::Checked
        } else {
            Then::Nothing
        }
    }

    /// Everything a look can change for the page.
    fn shown(
        &self,
    ) -> (
        Phase,
        u32,
        Option<LogEntry>,
        Option<Delivery>,
        Option<Verdict>,
        bool,
    ) {
        let news = self.log.back().cloned();
        let owner = self.owner.as_ref();
        let draft = self.draft(owner).map(|draft| draft.state);
        let sent = self.autonomy.sent();
        let result = self.autonomy.verdict();
        let checking = self.check.is_some();
        (self.phase(), sent, news, draft, result, checking)
    }
}

impl Live {
    pub fn new(
        about: About,
        prepare: Prepare,
        page: Arc<dyn Page>,
        accounts: Arc<dyn Accounts>,
        clock: Arc<Clock>,
    ) -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            state: Mutex::new(State::new(about.agent)),
            about,
            prepare,
            page,
            accounts,
            clock,
        }
    }

    /// The terminal of a run that was open when Keebye closed. It does not run
    /// yet.
    pub fn again(
        run: Record,
        prepare: Prepare,
        page: Arc<dyn Page>,
        accounts: Arc<dyn Accounts>,
        clock: Arc<Clock>,
    ) -> Self {
        let kept = Run::earlier(&run);
        let about = About {
            agent: run.agent,
            access: run.access,
            crew: run.crew,
            project: run.project,
            project_name: run.project_name,
        };
        let mut live = Self::new(about, prepare, page, accounts, clock);
        live.id = run.id;
        let state = live.state.get_mut().unwrap_or_else(|p| p.into_inner());
        state.kept = kept;
        state.log = run.journal.into();
        state.note(Event::Resumed, None);
        live
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn may_start(&self, owner: &Account) -> Result<(), String> {
        match standing(&*self.accounts, Some(owner)) {
            Standing::Go => Ok(()),
            Standing::Hold | Standing::Away | Standing::Other => Err(CHANGED.into()),
        }
    }

    /// Starts the program for `owner`, also again after it ended. Blocks while
    /// Git checks the folder.
    pub fn start(
        self: &Arc<Self>,
        size: PtySize,
        prompt: Option<&str>,
        owner: Account,
    ) -> Result<(), String> {
        if self.running() {
            return Err(STILL_RUNNING.into());
        }
        let ready = (self.prepare)(prompt)?;
        // That took its time. What the terminal shows is still there now.
        self.may_start(&owner)?;
        let (run, after, old) = {
            let mut state = self.state();
            if state.running {
                return Err(STILL_RUNNING.into());
            }
            let old = state.begin(self.about.agent, size, ready.paste, owner.clone());
            state.name = ready.name;
            state.paper = ready.paper;
            state.kept.begin(ready.conversation);
            // "Continue" is nothing another agent could go on with.
            let own = |text: &String| !text.is_empty() && text != CONTINUE;
            if let Some(prompt) = prompt.map(keys::prompt).filter(own) {
                state.kept.prompt.get_or_insert(prompt.clone());
                state.prompt = Some((prompt, Some(owner.clone())));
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
        // Ending the old one took time as well.
        let started = self.may_start(&owner).and_then(|()| {
            Pty::start(ready.command, size, after, Arc::new(feed)).map_err(Into::into)
        });
        let mut state = self.state();
        let pty = match started {
            Ok(pty) => pty,
            Err(problem) => {
                state.running = false;
                state.paper = None;
                state.give_up();
                state.autonomy.closed();
                return Err(problem);
            }
        };
        state.pty = Some(pty.clone());
        self.remember(&mut state);
        let closed = state.closed;
        drop(state);
        if closed {
            pty.stop();
            return Err(ENDED.into());
        }
        Ok(())
    }

    /// Has the run written down if there is news. A write can wait for the
    /// disk, so nobody waits for it here.
    fn remember(&self, state: &mut State) {
        if state.closed {
            return;
        }
        let Some((owner, record)) = state.record(self) else {
            return;
        };
        if let Some(record) = state.kept.news(record) {
            self.page.remember(&owner, record);
        }
    }

    /// Has the run written down as it is right now.
    pub fn keep(&self) {
        let mut state = self.state();
        state.kept.write_again();
        self.remember(&mut state);
    }

    /// The person is done with it. Nothing is written down from now on.
    pub fn forget(&self) {
        let mut state = self.state();
        state.closed = true;
        if let Some(owner) = &state.owner {
            self.page.forget(owner, &self.id);
        }
    }

    /// The same agent in the same folder, without its first prompt.
    pub fn restart(self: &Arc<Self>, size: PtySize, owner: Account) -> Result<(), String> {
        let started = self.start(size, None, owner);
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

    /// Whether what is on its way may go in now.
    fn may_send(&self, id: u64, owner: Option<&Account>, needs_pro: bool) -> bool {
        let standing = standing(&*self.accounts, owner);
        let allowed = standing == Standing::Go || standing == Standing::Hold && !needs_pro;
        let state = self.state();
        let sending = state.sending.as_ref();
        let Some(sending) = sending.filter(|sending| sending.id == id && !sending.cancelled) else {
            return false;
        };
        // A question can open after the last look, and Return would answer it.
        let text = match &sending.what {
            What::First(first, _) => Some(&first.text),
            What::Said(text) => Some(text),
            What::Own { act, .. } => match act {
                Act::Say(text) => Some(text),
                // Closes the menu of a limit.
                Act::Press(_) | Act::Nothing | Act::Check => None,
            },
        };
        let agent = self.about.agent;
        let asks = text.is_some_and(|text| state.asks_beside(text, agent, &Moment::now()));
        allowed && !asks && state.running && !state.closed
    }

    /// Lets go of a prompt that did not arrive. With `text`, which the person
    /// may have changed, only once that is on its way. It comes back if it does
    /// not arrive either.
    pub fn settle_draft(
        self: &Arc<Self>,
        draft: u64,
        text: Option<&str>,
        viewer: Option<&Account>,
    ) -> Result<(), &'static str> {
        // Taken out first, so that nobody can send it a second time meanwhile.
        let (at, kept) = {
            let mut state = self.state();
            let own = state.drafts_of(viewer).any(|one| one.id == draft);
            let at = state.drafts.iter().position(|(one, _)| one.id == draft);
            let at = at.filter(|_| own).ok_or(NO_DRAFT)?;
            (at, state.drafts.remove(at))
        };
        let done = match text {
            None => Ok(()),
            Some(_) if !self.running() => Err(START_FIRST),
            Some(text) if self.say(text, viewer) => Ok(()),
            Some(_) => Err(LINE_TAKEN),
        };
        if done.is_err() {
            let mut state = self.state();
            let at = at.min(state.drafts.len());
            state.drafts.insert(at, kept);
        }
        self.page.changed();
        done
    }

    /// Hears what became of something it sent, from the thread that writes.
    fn told(&self, id: u64, outcome: Outcome) {
        let mut state = self.state();
        state.told(id, outcome);
        state.tell_at = Some(Instant::now());
        self.remember(&mut state);
        drop(state);
        self.clock.wake();
        self.page.changed();
    }

    /// Hears how the check went, from the thread that waited for it.
    fn check_ended(&self, ticket: &Arc<Ticket>, outcome: check::Outcome) {
        let mut state = self.state();
        if !state
            .check
            .as_ref()
            .is_some_and(|own| Arc::ptr_eq(own, ticket))
        {
            return;
        }
        state.check = None;
        state.checked(outcome);
        state.look_at = state.running.then(Instant::now);
        self.remember(&mut state);
        drop(state);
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

    /// As the page shows it to `viewer`.
    pub fn view(&self, viewer: Option<&Account>) -> Terminal {
        let state = self.state();
        let own = may_read(state.planner.as_ref(), viewer);
        let work = state.autonomy.work().filter(|_| own);
        Terminal {
            id: self.id.clone(),
            agent: self.about.agent,
            crew: self.about.crew,
            name: state.name.clone(),
            title: state.title.clone(),
            project: self.about.project.clone(),
            project_name: self.about.project_name.clone(),
            access: self.about.access,
            running: state.running,
            exit_code: state.exit_code,
            plan: state.plan_for(viewer),
            phase: state.phase(),
            repeats: state.autonomy.repeats(),
            limits: work.map(|work| work.limits().clone()),
            rounds: work.map_or(0, Work::rounds),
            ends_at: work.and_then(Work::ends_at).map(|at| at * 1000),
            result: state.autonomy.verdict(),
            checking: state.check.is_some(),
            problem: state.problem.clone().filter(|_| own),
            prompt: state
                .prompt
                .as_ref()
                .filter(|(_, owner)| may_read(owner.as_ref(), viewer))
                .map(|(text, _)| text.clone()),
            draft: state.draft(viewer),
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
        let now = state.ms(Instant::now());
        state.watch.typed(now);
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

    /// Sends a prompt for `owner`, but only into an input line. Return would
    /// answer an open question, and something half typed would go with it.
    /// Says whether it is on its way.
    pub fn say(self: &Arc<Self>, text: &str, owner: Option<&Account>) -> bool {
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
        let what = What::Said(prompt);
        state.send(self, what, owner.cloned(), pasted, true).is_ok()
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

    pub fn set_plan(&self, plan: Plan, planner: Option<&Account>) {
        self.change(|state| state.set_plan(plan, planner.cloned()));
    }

    /// How far autonomous mode may go from now on.
    pub fn set_limits(&self, work: Option<Work>, planner: Option<&Account>) {
        self.change(|state| state.set_limits(work, planner.cloned()));
    }

    /// Changes autonomous mode, and has it look at once.
    fn change(&self, change: impl FnOnce(&mut State)) {
        let mut state = self.state();
        change(&mut state);
        self.remember(&mut state);
        state.look_at = state.running.then(Instant::now);
        drop(state);
        self.clock.wake();
        self.page.changed();
    }

    /// Ends the program and everything it started. Blocks for up to a second.
    pub fn stop(&self) {
        let (pty, check) = {
            let mut state = self.state();
            state.closed = true;
            state.look_at = None;
            (state.pty.clone(), state.check.take())
        };
        if let Some(check) = check {
            check.stop();
        }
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

    /// Whatever was found at the last look, the next one is due.
    pub fn look_next(&self) {
        let mut state = self.state();
        state.look_at = state.running.then(Instant::now);
    }

    /// Whatever was told, how it stands is told again.
    pub fn tell_next(&self) {
        self.state().tell_at = Some(Instant::now());
    }

    /// Tells the page how it stands, if that can have changed. Returns when to
    /// ask again although nothing happens.
    pub fn tell(&self, now: &Moment, viewer: Option<&Account>) -> Option<Instant> {
        let mut state = self.state();
        let at = state.tell_at?;
        if at > now.instant {
            return Some(at);
        }
        if !may_read(state.owner.as_ref(), viewer) {
            state.tell_at = None;
            drop(state);
            self.page.gone(&self.id);
            return None;
        }
        let (ms, last_output) = (state.ms(now.instant), state.ms(state.last_output));
        let (phase, screen) = (state.phase(), state.screen.text());
        let look = run_state::Look {
            agent: self.about.agent,
            running: state.running,
            phase: &phase,
            screen: &screen,
            unsent: state.drafts_of(viewer).next().is_some(),
            then: state.then(),
            now: ms,
            last_output,
            unix: now.unix,
            utc_offset: now.utc_offset,
        };
        let standing = state.watch.look(&look);
        let about = &self.about;
        let report = Report {
            id: self.id.clone(),
            kind: RunKind::Terminal,
            name: state
                .name
                .clone()
                .unwrap_or_else(|| name(about.agent).into()),
            project: about.project_name.clone(),
            crew: about.crew,
            state: standing.state,
            line: run_state::line(&standing, &look, &state.title),
            since_ms: unix_ms(),
            why: standing.why,
        };
        let again = state.watch.look_again(ms);
        state.tell_at = again.map(|ms| now.instant + Duration::from_millis(ms));
        let next = state.tell_at;
        drop(state);
        self.page.stands(report);
        next
    }

    /// Looks at the screen if it is time, and does what autonomous mode asks
    /// for. Returns when to look again.
    pub fn look(self: &Arc<Self>, now: &Moment) -> Option<Instant> {
        let mut state = self.state();
        let at = state.look_at.filter(|_| state.running)?;
        if at > now.instant {
            return Some(at);
        }
        let run = state.run;
        let watched = state.autonomy.is_on();
        let planner = state.planner.clone();
        let first = state.first.is_some();
        let owner = state.owner.clone();
        drop(state);
        // Asking the account can take as long as a question of the keychain is
        // open, and every key the person types needs the state.
        let ask = |needed: bool, owner: &Option<Account>| {
            needed.then(|| standing(&*self.accounts, owner.as_ref()))
        };
        let of_plan = ask(watched, &planner);
        let of_first = ask(first, &owner);
        state = self.state();
        if !state.running || state.run != run {
            return None;
        }
        let before = state.shown();
        if of_plan == Some(Standing::Other) && state.planner == planner {
            // Nobody else's prompts are sent in the name of this account.
            state.set_plan(Plan::default(), None);
            state.note(Event::Stopped, None);
        }
        let watched = watched && state.autonomy.is_on();
        // Without an account that may use it, autonomous mode does not even
        // count: it goes on where it was.
        let paused = watched && of_plan != Some(Standing::Go);
        let too_early = state.read_line(self.about.agent, now.instant);
        if self.about.agent != Agent::Shell && !paused {
            state.observe(self, now);
            let State { kept, autonomy, .. } = &mut *state;
            kept.follow(autonomy);
        }
        state.follow_check(self, !paused);
        match of_first {
            Some(Standing::Go) => state.give_prompt(self, now),
            Some(Standing::Away | Standing::Other) => state.withdraw_first(),
            Some(Standing::Hold) | None => {}
        }
        let changed = state.shown() != before;
        let settled = now.instant.duration_since(state.last_output) >= SETTLED;
        let stopped = matches!(state.autonomy.phase(), Phase::Stopped { .. });
        let held = of_first == Some(Standing::Hold);
        let waits = state.sending.is_some()
            || state
                .first
                .as_ref()
                .is_some_and(|first| held || first.look_again());
        let idle = settled && !waits && !too_early && (!watched || stopped);
        state.look_at = (!idle).then(|| now.instant + LOOK_EVERY);
        let next = state.look_at;
        if changed || !idle {
            state.tell_at = Some(now.instant);
        }
        self.remember(&mut state);
        drop(state);
        if changed {
            self.page.changed();
        }
        next
    }

    /// Leaves the screen alone until then, whoever wakes the clock.
    pub fn look_later(&self, at: Instant) -> Instant {
        let mut state = self.state();
        (state.look_at, state.tell_at) = (Some(at), Some(at));
        at
    }

    /// Whether the computer has to stay awake for this terminal.
    pub fn needs_computer(&self, now: &Moment) -> bool {
        let state = self.state();
        if !state.running {
            return false;
        }
        if state.check.is_some() {
            return true;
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
        state.tell_at = Some(state.last_output);
        let wake = observed && state.look_at.is_none();
        if wake {
            state.look_at = Some(state.last_output + LOOK_EVERY);
        }
        drop(state);
        self.page.output(&self.id, seq, text);
        if wake || changed {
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
        state.paper = None;
        state.exit_code = code;
        state.give_up();
        state.stop_check();
        state.look_at = None;
        state.tell_at = Some(Instant::now());
        let before = state.autonomy.phase().clone();
        state.autonomy.closed();
        state.note_phase(&before);
        if self.about.agent == Agent::Codex {
            // It names its conversation when the person leaves it.
            if let Some(id) = codex_farewell(&state.screen.text()) {
                state.kept.conversation = Some(id);
                state.kept.began = true;
            }
        }
        self.remember(&mut state);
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
