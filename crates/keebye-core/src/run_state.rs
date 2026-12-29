//! How a terminal, a coding task or a chat stands: it needs the person, a
//! result is ready, it works, it waits for a usage limit, or it rests.
//!
//! Nothing here has a clock. Every time is passed in, in milliseconds on any
//! steady clock.
//!
//! The rule is careful. An agent that pauses is not ready: it has to wait at
//! its input line as well, with nothing on the screen that says it works. What
//! nobody can tell stays open, and [`Standing::silent_ms`] says for how long.

use serde::Serialize;

use crate::autonomy::{open_question, without_status, Agent, Phase, Seen, Signs, Stop};
use crate::chat::record::Row;
use crate::chat::standing::State;
use crate::insights::days_from_civil;
use crate::questions::last_question;
use crate::tasks::{Job, JobState, Verification};

/// In the order of the Factory's list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RunState {
    /// It asks something, or cannot go on alone.
    NeedsYou,
    /// It has finished, and the person has not gone on since.
    Ready,
    Working,
    /// For a usage limit to reset. It goes on by itself.
    Waiting,
    /// It has ended, or was given nothing to do.
    Resting,
}

/// Output this soon after a key is its echo, not work.
const ECHO: u64 = 400;
/// Output has to go on for this long to count as work. One redraw does not.
const WORK: u64 = 1_500;
/// Both agents move something on the screen every second while they work.
const QUIET: u64 = 4_000;

/// What the output alone tells about an agent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Doing {
    /// Nothing since it started, or since the person went on.
    Nothing,
    Working,
    /// It has worked, and prints nothing now. That can also be a pause.
    Quiet,
}

/// Whether an agent works, told from when it prints.
#[derive(Clone, Debug, Default)]
pub struct Activity {
    typed: Option<u64>,
    since: u64,
    last: Option<u64>,
    worked: bool,
}

impl Activity {
    /// The program printed something at `now`.
    pub fn output(&mut self, now: u64) {
        if self.typed.is_some_and(|at| now.saturating_sub(at) < ECHO) {
            return;
        }
        if self.last.is_none_or(|at| now.saturating_sub(at) > QUIET) {
            self.since = now;
        }
        self.last = Some(now);
        self.worked |= now.saturating_sub(self.since) >= WORK;
    }

    /// The person typed something at `now`.
    pub fn typed(&mut self, now: u64) {
        self.typed = Some(now);
        // They have seen the result and go on.
        if self.at(now) == Doing::Quiet {
            self.worked = false;
        }
    }

    pub fn at(&self, now: u64) -> Doing {
        // A program that only draws its screen again, after a click or a new
        // size, has not gone back to work.
        let works = self.last.is_some_and(|last| {
            now.saturating_sub(last) < QUIET && last.saturating_sub(self.since) >= WORK
        });
        match (works, self.worked) {
            (true, _) => Doing::Working,
            (false, true) => Doing::Quiet,
            (false, false) => Doing::Nothing,
        }
    }
}

/// Without a move for this long an agent at its input line has finished. The
/// same as in `autonomy`, so that a repeated prompt and "ready" agree.
const PAUSE: u64 = 10_000;
/// A limit counts once the screen stands still.
const REST: u64 = 5_000;
/// After this long without a move nobody can say what it does.
const NO_NEWS: u64 = 4 * MINUTE;
const MINUTE: u64 = 60_000;
const HOUR: u64 = 60 * MINUTE;

/// What Keebye does by itself once the agent has finished.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Then {
    #[default]
    Nothing,
    /// The check of the person runs.
    Check,
    /// The next prompt is on its way.
    Prompt,
    /// Nothing more: the check has passed.
    Checked,
}

/// One look at a terminal.
#[derive(Clone, Copy, Debug)]
pub struct Look<'a> {
    pub agent: Agent,
    pub running: bool,
    /// What autonomous mode knows, also while it is switched off.
    pub phase: &'a Phase,
    /// `Screen::text`.
    pub screen: &'a str,
    /// A prompt that the person gave to Keebye did not arrive, or perhaps not.
    pub unsent: bool,
    pub then: Then,
    pub now: u64,
    /// When the program last printed something.
    pub last_output: u64,
    /// The time of day, as [`Seen`] has it.
    pub unix: i64,
    pub utc_offset: i32,
}

/// Why it needs the person, or what is wrong with its result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// It asks something.
    Question,
    /// It stopped at a usage or spending limit.
    Limit,
    /// They have to decide about a prompt that Keebye could not send.
    Unsent,
    Other,
    /// A task broke off.
    Unfinished,
    /// A check failed after the work. A terminal does not go on alone then, a
    /// task is done all the same.
    CheckFailed,
    /// The check of the person passed.
    Checked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Standing {
    pub state: RunState,
    /// Only with [`RunState::NeedsYou`] and [`RunState::Ready`].
    pub why: Option<Why>,
    /// When it goes on, in Unix seconds. Only with [`RunState::Waiting`].
    pub until: Option<i64>,
    /// Nothing has moved for this long, and the screen does not say why. The
    /// state is the last one that was sure.
    pub silent_ms: Option<u64>,
}

impl From<RunState> for Standing {
    fn from(state: RunState) -> Self {
        Self {
            state,
            why: None,
            until: None,
            silent_ms: None,
        }
    }
}

impl Standing {
    fn needs(why: Why) -> Self {
        Self {
            why: Some(why),
            ..RunState::NeedsYou.into()
        }
    }

    fn ends(why: Why) -> Self {
        Self {
            why: Some(why),
            ..RunState::Ready.into()
        }
    }

    fn waits(until: Option<i64>) -> Self {
        Self {
            until,
            ..RunState::Waiting.into()
        }
    }
}

/// Follows one program from its start to its end. After a restart make a new
/// one.
#[derive(Clone, Debug, Default)]
pub struct Watch {
    activity: Activity,
    /// Codex blinks its title while it waits, and a status line can hold a
    /// clock, so only what is on the screen above that counts as output.
    screen: String,
    /// It was given something to do. What it prints before that is its start.
    prompted: bool,
    pausing: bool,
}

impl Watch {
    /// The person typed something at `now`.
    pub fn typed(&mut self, now: u64) {
        let worked = self.activity.worked;
        self.activity.typed(now);
        // A next prompt written during a pause does not end the work.
        self.activity.worked |= worked && self.pausing;
    }

    pub fn look(&mut self, look: &Look) -> Standing {
        let shown = without_status(look.screen);
        if self.screen != shown {
            self.screen = shown.to_owned();
            self.activity.output(look.last_output);
        }
        let standing = self.standing(look);
        self.pausing = standing.state == RunState::Working;
        if look.unsent && standing.state != RunState::NeedsYou {
            return Standing::needs(Why::Unsent);
        }
        standing
    }

    /// When the next look can find something new although the program prints
    /// nothing, in milliseconds from `now`.
    pub fn look_again(&self, now: u64) -> Option<u64> {
        let quiet = self.quiet(now);
        let next = match quiet {
            _ if !self.pausing => return None,
            ..PAUSE => PAUSE,
            PAUSE..NO_NEWS => NO_NEWS,
            NO_NEWS..HOUR => (quiet / MINUTE + 1) * MINUTE,
            HOUR.. => (quiet / HOUR + 1) * HOUR,
        };
        Some(next - quiet)
    }

    fn quiet(&self, now: u64) -> u64 {
        now.saturating_sub(self.activity.last.unwrap_or(0))
    }

    fn standing(&mut self, look: &Look) -> Standing {
        if !look.running || look.agent == Agent::Shell {
            return RunState::Resting.into();
        }
        let quiet = self.quiet(look.now);
        let signs = Signs::read(
            look.agent,
            &Seen {
                now: look.unix,
                utc_offset: look.utc_offset,
                screen: look.screen,
                quiet_ms: quiet,
                drafting: false,
                sent: false,
            },
        );
        self.prompted = !signs.cleared && (self.prompted || signs.sent);
        match look.phase {
            Phase::NeedsYou if signs.menu || signs.asks => return Standing::needs(Why::Question),
            Phase::NeedsYou if signs.limit.is_some() => return Standing::needs(Why::Limit),
            Phase::NeedsYou => return Standing::needs(Why::Other),
            Phase::Waiting { until } => return Standing::waits(*until),
            Phase::Off | Phase::Watching | Phase::Stopped { .. } => {}
        }
        let doing = self.activity.at(look.now);
        if self.prompted && doing == Doing::Working {
            return RunState::Working.into();
        }
        let gave_up = Stop::TooManyLimits;
        let unpaid = Stop::AccountProblem;
        match look.phase {
            Phase::Stopped { reason } if [gave_up, unpaid].contains(reason) => {
                return Standing::needs(Why::Limit);
            }
            Phase::Stopped {
                reason: Stop::CheckFailed,
            } => return Standing::needs(Why::CheckFailed),
            _ => {}
        }
        if let Some(limit) = signs.limit.filter(|_| quiet >= REST && !signs.working) {
            return if limit.automatic {
                Standing::waits(limit.until)
            } else {
                Standing::needs(Why::Limit)
            };
        }
        let busy = signs.working || doing == Doing::Quiet;
        if !self.prompted || signs.interrupted || !busy {
            return RunState::Resting.into();
        }
        if signs.working || !signs.prompt || quiet < PAUSE {
            return Standing {
                silent_ms: Some(quiet).filter(|quiet| *quiet >= NO_NEWS),
                ..RunState::Working.into()
            };
        }
        if signs.asks {
            return Standing::needs(Why::Question);
        }
        match look.then {
            Then::Nothing => RunState::Ready.into(),
            Then::Check | Then::Prompt => RunState::Working.into(),
            Then::Checked => Standing::ends(Why::Checked),
        }
    }
}

/// Seconds of a day.
const DAY: i64 = 86_400;
/// A time further ahead than this needs its day.
const FAR: i64 = 18 * 3_600;

/// "Continues at 15:45", with the day in front when it is neither today nor
/// within the next 18 hours. `unix` is now, both in Unix seconds.
pub fn continues(until: Option<i64>, unix: i64, utc_offset: i32) -> String {
    match until {
        None => "Waits for its limit to reset".into(),
        Some(until) => format!("Continues {}", clock(until, unix, utc_offset)),
    }
}

/// "at 15:45" or "Fri at 15:45", as [`continues`] says it.
pub fn clock(at: i64, unix: i64, utc_offset: i32) -> String {
    let local = |at: i64| at + i64::from(utc_offset);
    let (day, second) = (local(at).div_euclid(DAY), local(at).rem_euclid(DAY));
    let time = format!("{:02}:{:02}", second / 3_600, second % 3_600 / 60);
    if day == local(unix).div_euclid(DAY) || (0..FAR).contains(&(at - unix)) {
        return format!("at {time}");
    }
    // 1 January 1970 was a Thursday.
    let days = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    format!("{} at {time}", days[day.rem_euclid(7) as usize])
}

/// "No news for 4 minutes"
fn no_news(silent_ms: u64) -> String {
    let (count, unit) = match silent_ms {
        ..HOUR => (silent_ms / MINUTE, "minute"),
        HOUR.. => (silent_ms / HOUR, "hour"),
    };
    let more = if count == 1 { "" } else { "s" };
    format!("No news for {count} {unit}{more}")
}

/// What Keebye says about a limit that nothing waits for.
const LIMIT: &str = "Stopped at its usage limit";

/// The one useful sentence under a terminal's name. `title` is what the program
/// calls its work, or "".
pub fn line(standing: &Standing, look: &Look, title: &str) -> Option<String> {
    match (standing.state, standing.silent_ms) {
        (RunState::NeedsYou, _) => match standing.why {
            Some(Why::Question) => open_question(look.agent, look.screen),
            Some(Why::Limit) => Some(LIMIT.into()),
            Some(Why::Unsent) => Some("A prompt may not have arrived".into()),
            Some(Why::CheckFailed) => Some("Stopped at your check".into()),
            _ => None,
        },
        (RunState::Ready, _) if standing.why == Some(Why::Checked) => {
            Some("Your check passed".into())
        }
        (RunState::Waiting, _) => Some(continues(standing.until, look.unix, look.utc_offset)),
        (RunState::Working, Some(silent)) => Some(no_news(silent)),
        (RunState::Working, None) if look.then == Then::Check => Some("Your check runs".into()),
        _ => Some(title.trim().to_owned()).filter(|title| !title.is_empty()),
    }
}

/// The Unix seconds of a time as a task carries it: "2026-12-22T13:45:00Z".
fn unix_seconds(time: &str) -> Option<i64> {
    let part = |from: usize, to: usize| time.get(from..to)?.parse::<u32>().ok();
    let day = days_from_civil(part(0, 4)? as i32, part(5, 7)?, part(8, 10)?);
    let second = part(11, 13)? * 3_600 + part(14, 16)? * 60 + part(17, 19)?;
    Some(day * DAY + i64::from(second))
}

/// The same for a coding task.
pub fn of_task(job: &Job, unix: i64, utc_offset: i32) -> (Standing, Option<String>) {
    let label = Some(job.label.trim().to_owned()).filter(|label| !label.is_empty());
    let own = |line: &str| Some(line.to_owned());
    match job.state {
        JobState::Queued | JobState::Running => match &job.limit {
            None => (RunState::Working.into(), label),
            Some(limit) => {
                let until = limit.retry_at.as_deref().and_then(unix_seconds);
                let line = continues(until, unix, utc_offset);
                (Standing::waits(until), Some(line))
            }
        },
        JobState::NeedsYou => {
            let question = job.question.as_deref().and_then(last_question);
            (Standing::needs(Why::Question), question)
        }
        JobState::Failed if job.limit.is_some() => (Standing::needs(Why::Limit), own(LIMIT)),
        // Nothing waits for an answer: it has ended, only not well.
        JobState::Failed => (Standing::ends(Why::Unfinished), own("It did not finish")),
        JobState::Done if job.verification == Some(Verification::ChecksFailed) => (
            Standing::ends(Why::CheckFailed),
            own("A local check still failed"),
        ),
        JobState::Done => (RunState::Ready.into(), label),
        JobState::Cancelled => (RunState::Resting.into(), label),
    }
}

/// The same for a chat. `asks`: the last word in it is a question of the agent.
///
/// A person can leave a chat without an answer, and it stays on the list for as
/// long as they like. So it needs them only until they have seen it.
pub fn of_chat(row: &Row, asks: bool, unix: i64, utc_offset: i32) -> (Standing, Option<String>) {
    let line = Some(row.line.clone()).filter(|line| !line.is_empty());
    match row.state {
        State::Working => (RunState::Working.into(), line),
        State::Limit if row.retry_at.is_some() => {
            let until = row.retry_at.as_deref().and_then(unix_seconds);
            let line = continues(until, unix, utc_offset);
            (Standing::waits(until), Some(line))
        }
        _ if row.seen => (RunState::Resting.into(), line),
        State::Limit => (Standing::needs(Why::Limit), line),
        State::Needs if asks => (Standing::needs(Why::Question), line),
        State::Needs => (Standing::needs(Why::Other), line),
        State::Ready => (RunState::Ready.into(), line),
        State::Resting => (RunState::Resting.into(), line),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RunKind {
    Terminal,
    Task,
    Chat,
}

/// How one terminal, task or chat stands: the event `factory-state`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Report {
    pub id: String,
    pub kind: RunKind,
    /// Who works there, like "Claude Code".
    pub name: String,
    pub project: String,
    pub state: RunState,
    pub line: Option<String>,
    /// Since when, in Unix milliseconds.
    pub since_ms: i64,
    /// For the notice, which has its own words.
    #[serde(skip)]
    pub why: Option<Why>,
}

/// While something works, its line changes at most this often.
const LINE_EVERY: u64 = 15_000;

/// The last report of every terminal, task and chat, so that only a change is
/// told.
#[derive(Debug, Default)]
pub struct Board {
    told: Vec<(Report, u64)>,
}

impl Board {
    /// Takes how something stands now, and returns the report to tell the
    /// pages if they do not know it yet.
    pub fn take(&mut self, mut report: Report, now: u64) -> Option<Report> {
        let known = self.told.iter_mut().find(|(told, _)| told.id == report.id);
        let Some((told, at)) = known else {
            self.told.push((report.clone(), now));
            return Some(report);
        };
        if told.state == report.state {
            report.since_ms = told.since_ms;
        }
        let only_line = Report {
            line: told.line.clone(),
            ..report.clone()
        } == *told;
        let soon = now.saturating_sub(*at) < LINE_EVERY;
        if *told == report || only_line && report.state == RunState::Working && soon {
            return None;
        }
        (*told, *at) = (report.clone(), now);
        Some(report)
    }

    /// It was closed. Returns whether it was known.
    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.told.len();
        self.told.retain(|(told, _)| told.id != id);
        self.told.len() < before
    }

    /// In the order they came.
    pub fn all(&self) -> Vec<Report> {
        self.told.iter().map(|(told, _)| told.clone()).collect()
    }

    /// How many need the person.
    pub fn needing(&self) -> usize {
        let needs = |(told, _): &&(Report, u64)| told.state == RunState::NeedsYou;
        self.told.iter().filter(needs).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::Access;
    use crate::chat::Works;

    const NOW: u64 = 1_000_000;

    /// An agent that printed every 100 ms for `length`, until `quiet` ago.
    fn worked(quiet: u64, length: u64) -> Activity {
        let mut activity = Activity::default();
        for at in (NOW - quiet - length..=NOW - quiet).step_by(100) {
            activity.output(at);
        }
        activity
    }

    #[test]
    fn steady_output_is_work_and_ends_with_silence() {
        assert_eq!(worked(100, 3_000).at(NOW), Doing::Working);
        assert_eq!(worked(5_000, 3_000).at(NOW), Doing::Quiet);
        assert_eq!(Activity::default().at(NOW), Doing::Nothing);
    }

    #[test]
    fn a_single_redraw_and_the_echo_of_typing_are_not_work() {
        assert_eq!(worked(100, 300).at(NOW), Doing::Nothing);
        let mut typing = Activity::default();
        for at in (NOW - 6_000..NOW).step_by(200) {
            typing.typed(at);
            typing.output(at + 20);
        }
        assert_eq!(typing.at(NOW), Doing::Nothing);
    }

    #[test]
    fn typing_after_the_work_takes_the_result_as_seen() {
        let mut activity = worked(5_000, 3_000);
        activity.typed(NOW);
        assert_eq!(activity.at(NOW + 10), Doing::Nothing);
    }

    #[test]
    fn an_agent_that_draws_its_screen_again_has_not_gone_back_to_work() {
        let mut activity = worked(60_000, 3_000);
        activity.output(NOW);
        activity.output(NOW + 300);
        assert_eq!(activity.at(NOW + 400), Doing::Quiet);
        for at in (NOW + 1_000..=NOW + 3_000).step_by(500) {
            activity.output(at);
        }
        assert_eq!(activity.at(NOW + 3_200), Doing::Working);
    }

    const AT_REST: &str = "────────────────\n❯ \n────────────────\n  ? for shortcuts\n";

    /// Claude Code with a prompt that was sent, and `said` below it.
    fn claude(said: &str) -> String {
        format!("❯ fix the login\n\n{said}\n\n{AT_REST}")
    }

    fn at_work(seconds: u64) -> String {
        format!("❯ fix the login\n\n● Reading src/login.ts\n\n✻ Thinking… ({seconds}s · esc to interrupt)\n")
    }

    /// A terminal that is looked at once a second, as the app does it.
    struct Terminal {
        watch: Watch,
        phase: Phase,
        agent: Agent,
        running: bool,
        screen: String,
        unsent: bool,
        then: Then,
        now: u64,
        last_output: u64,
    }

    impl Terminal {
        fn new() -> Self {
            Self {
                watch: Watch::default(),
                phase: Phase::Off,
                agent: Agent::Claude,
                running: true,
                screen: String::new(),
                unsent: false,
                then: Then::Nothing,
                now: 0,
                last_output: 0,
            }
        }

        fn look(&mut self) -> Standing {
            self.watch.look(&Look {
                agent: self.agent,
                running: self.running,
                phase: &self.phase,
                screen: &self.screen,
                unsent: self.unsent,
                then: self.then,
                now: self.now,
                last_output: self.last_output,
                unix: 1_797_940_800 + (self.now / 1_000) as i64,
                utc_offset: 7_200,
            })
        }

        /// It draws `screen` now. The look comes right after it.
        fn draws(&mut self, screen: &str) -> Standing {
            self.now += 1_000;
            self.screen = screen.to_owned();
            self.last_output = self.now;
            self.look()
        }

        fn works(&mut self, seconds: u64) -> Standing {
            let each = (1..=seconds).map(|second| self.draws(&at_work(second)));
            each.last().unwrap()
        }

        /// Nothing happens for so long.
        fn rests(&mut self, seconds: u64) -> Standing {
            let each = (0..seconds).map(|_| {
                self.now += 1_000;
                self.look()
            });
            each.last().unwrap()
        }

        /// An agent that has worked for a while and then said this.
        fn after_work(said: &str) -> Self {
            let mut terminal = Self::new();
            terminal.works(5);
            terminal.draws(&claude(said));
            terminal
        }
    }

    #[test]
    fn a_prompt_that_did_not_arrive_needs_the_person_and_hides_no_question() {
        let mut terminal = Terminal::after_work("● Done.");
        terminal.unsent = true;
        assert_eq!(terminal.rests(1), Standing::needs(Why::Unsent));
        let line = terminal.line();
        assert_eq!(line.as_deref(), Some("A prompt may not have arrived"));
        terminal.running = false;
        assert_eq!(terminal.rests(1), Standing::needs(Why::Unsent));
        terminal.running = true;
        terminal.draws(&claude("● Two files changed. Should I run the tests?"));
        assert_eq!(terminal.rests(10), Standing::needs(Why::Question));
        // The rule goes on underneath.
        terminal.unsent = false;
        assert_eq!(terminal.works(5), RunState::Working.into());
    }

    #[test]
    fn an_agent_at_its_input_line_is_ready_once_the_pause_is_over() {
        let mut terminal = Terminal::new();
        assert_eq!(terminal.works(5), RunState::Working.into());
        assert_eq!(terminal.draws(&claude("● Done.")), RunState::Working.into());
        assert_eq!(terminal.rests(9), RunState::Working.into());
        assert_eq!(terminal.rests(1), RunState::Ready.into());
        assert_eq!(terminal.rests(3_600), RunState::Ready.into());
    }

    #[test]
    fn a_pause_is_not_the_end() {
        // It still says how to interrupt it, or shows no input line.
        for screen in [
            at_work(6),
            "❯ fix the login\n\n● Bash(npm test)\n  ⎿  Running…\n".to_owned(),
        ] {
            let mut terminal = Terminal::new();
            terminal.works(5);
            terminal.draws(&screen);
            assert_eq!(terminal.rests(200), RunState::Working.into(), "{screen}");
        }
    }

    #[test]
    fn a_long_silence_is_said_and_not_explained() {
        let mut terminal = Terminal::new();
        terminal.works(5);
        assert_eq!(terminal.rests(239).silent_ms, None);
        let silent = terminal.rests(1);
        assert_eq!(silent.state, RunState::Working);
        assert_eq!(silent.silent_ms, Some(4 * MINUTE));
        // It moves again.
        assert_eq!(terminal.works(2), RunState::Working.into());
    }

    #[test]
    fn a_question_in_the_last_words_needs_the_person() {
        let mut terminal = Terminal::after_work("● Two files changed. Should I run the tests?");
        assert_eq!(terminal.rests(9), RunState::Working.into());
        assert_eq!(terminal.rests(1), Standing::needs(Why::Question));
        let mut terminal = Terminal::after_work("● Two files changed. Let me know how it goes.");
        assert_eq!(terminal.rests(20), RunState::Ready.into());
    }

    /// Claude Code asks this now and then once the work is done.
    #[test]
    fn the_agents_survey_is_no_question_for_the_person() {
        let mut terminal = Terminal::after_work(
            "● Done.\n\n● How is Claude doing this session? (optional)\n  1: Bad    2: Fine   3: Good   0: Dismiss",
        );
        assert_eq!(terminal.rests(20), RunState::Ready.into());
    }

    /// The status line of Claude Code can have a clock in it.
    #[test]
    fn a_clock_below_the_input_line_is_no_work() {
        let mut terminal = Terminal::new();
        terminal.works(5);
        let with_clock = |screen: String| {
            move |second: u64| {
                let clock = format!("  notes · 14:00:{second:02}\n");
                screen.replace("  ? for shortcuts\n", &clock)
            }
        };
        let done = with_clock(claude("● Done."));
        for second in 0..60 {
            let standing = terminal.draws(&done(second));
            let expected = if second < 10 {
                RunState::Working
            } else {
                RunState::Ready
            };
            assert_eq!(standing, expected.into(), "after {second} seconds");
        }
        // The next work is seen all the same.
        for second in 0..5 {
            let working = claude(&format!("✻ Thinking… ({second}s)"));
            terminal.draws(&with_clock(working)(second));
        }
        assert_eq!(terminal.look(), RunState::Working.into());
    }

    #[test]
    fn a_program_that_starts_has_done_nothing_yet() {
        let mut terminal = Terminal::new();
        for n in 0..6 {
            let start = format!("✻ Welcome back! {}\n\n{AT_REST}", "·".repeat(n));
            assert_eq!(terminal.draws(&start), RunState::Resting.into());
        }
        assert_eq!(terminal.rests(60), RunState::Resting.into());
    }

    #[test]
    fn a_blinking_title_is_no_work() {
        let mut terminal = Terminal::after_work("● Done.");
        for _ in 0..30 {
            terminal.now += 1_000;
            terminal.last_output = terminal.now;
            terminal.look();
        }
        assert_eq!(terminal.look(), RunState::Ready.into());
    }

    #[test]
    fn typing_ends_what_was_ready_and_not_what_pauses() {
        let mut terminal = Terminal::after_work("● Done.");
        terminal.rests(20);
        terminal.watch.typed(terminal.now);
        assert_eq!(terminal.look(), RunState::Resting.into());
        let mut terminal = Terminal::new();
        terminal.works(5);
        terminal.rests(5);
        terminal.watch.typed(terminal.now);
        assert_eq!(terminal.look(), RunState::Working.into());
    }

    #[test]
    fn who_stopped_the_agent_or_began_anew_knows_that_it_rests() {
        for said in [
            "● Reading\n  ⎿  Interrupted · What should Claude do instead?",
            "❯ /clear",
        ] {
            let mut terminal = Terminal::after_work(said);
            assert_eq!(terminal.rests(60), RunState::Resting.into(), "{said}");
        }
    }

    #[test]
    fn what_autonomous_mode_knows_comes_first() {
        let mut terminal = Terminal::after_work("● Done.");
        terminal.phase = Phase::NeedsYou;
        assert_eq!(terminal.look(), Standing::needs(Why::Other));
        terminal.screen = "❯ fix it\n\nDo you want to proceed?\n❯ 1. Yes\n  2. No\n".into();
        assert_eq!(terminal.look(), Standing::needs(Why::Question));
        terminal.phase = Phase::Waiting { until: Some(7) };
        assert_eq!(terminal.look(), Standing::waits(Some(7)));
        terminal.running = false;
        assert_eq!(terminal.look(), RunState::Resting.into());
    }

    #[test]
    fn a_limit_is_no_result() {
        let mut terminal =
            Terminal::after_work("● Reading\n  ⎿  You've hit your limit · resets 3pm");
        assert_eq!(terminal.rests(10), Standing::needs(Why::Limit));
        let own = "● Reading\n  ⎿  Usage limit reached · continuing automatically at 5:30am · esc to cancel";
        let waits = Terminal::after_work(own).rests(10);
        assert_eq!(
            (waits.state, waits.until.is_some()),
            (RunState::Waiting, true)
        );
        for (reason, state) in [
            (Stop::TooManyLimits, RunState::NeedsYou),
            (Stop::AccountProblem, RunState::NeedsYou),
            (Stop::RepeatsDone, RunState::Ready),
        ] {
            let mut terminal = Terminal::after_work("● Done.");
            terminal.phase = Phase::Stopped { reason };
            assert_eq!(terminal.rests(10).state, state, "{reason:?}");
            // The person got it to work again.
            assert_eq!(terminal.works(4).state, RunState::Working, "{reason:?}");
        }
    }

    #[test]
    fn nobody_can_tell_what_a_shell_does() {
        let mut terminal = Terminal::new();
        terminal.agent = Agent::Shell;
        assert_eq!(terminal.works(5), RunState::Resting.into());
    }

    #[test]
    fn the_next_look_comes_when_it_can_find_something_new() {
        let mut terminal = Terminal::after_work("● Done.");
        assert_eq!(terminal.watch.look_again(terminal.now), Some(PAUSE));
        terminal.rests(4);
        assert_eq!(terminal.watch.look_again(terminal.now), Some(6_000));
        terminal.rests(6);
        assert_eq!(terminal.watch.look_again(terminal.now), None);
        let mut terminal = Terminal::new();
        terminal.works(5);
        terminal.rests(10);
        assert_eq!(terminal.watch.look_again(terminal.now), Some(230_000));
        terminal.rests(230);
        assert_eq!(terminal.watch.look_again(terminal.now), Some(MINUTE));
        terminal.rests(3_600);
        assert_eq!(terminal.watch.look_again(terminal.now), Some(56 * MINUTE));
    }

    /// 22 December 2026, a Tuesday, 14:00 two hours east of Greenwich.
    const TUESDAY: i64 = 1_797_940_800;

    #[test]
    fn a_wait_names_the_time_and_the_day_once_it_is_not_tonight() {
        let words = |hours: i64| continues(Some(TUESDAY + hours * 3_600 + 2_700), TUESDAY, 7_200);
        assert_eq!(words(1), "Continues at 15:45");
        assert_eq!(words(13), "Continues at 03:45");
        assert_eq!(words(19), "Continues Wed at 09:45");
        assert_eq!(words(24 * 6), "Continues Mon at 14:45");
        assert_eq!(continues(None, TUESDAY, 0), "Waits for its limit to reset");
    }

    #[test]
    fn a_silence_is_counted_in_minutes_and_then_in_hours() {
        assert_eq!(no_news(NO_NEWS), "No news for 4 minutes");
        assert_eq!(no_news(HOUR - 1), "No news for 59 minutes");
        assert_eq!(no_news(HOUR), "No news for 1 hour");
        assert_eq!(no_news(2 * HOUR), "No news for 2 hours");
    }

    impl Terminal {
        fn line(&mut self) -> Option<String> {
            let standing = self.look();
            let look = Look {
                agent: self.agent,
                running: self.running,
                phase: &self.phase,
                screen: &self.screen,
                unsent: self.unsent,
                then: self.then,
                now: self.now,
                last_output: self.last_output,
                unix: TUESDAY,
                utc_offset: 7_200,
            };
            line(&standing, &look, " Fix the login ")
        }
    }

    #[test]
    fn a_terminal_says_one_useful_sentence() {
        let mut terminal = Terminal::new();
        terminal.works(5);
        assert_eq!(terminal.line().as_deref(), Some("Fix the login"));
        terminal.rests(240);
        assert_eq!(terminal.line().as_deref(), Some("No news for 4 minutes"));
        let mut terminal = Terminal::after_work("● Two files changed. Should I run the tests?");
        terminal.rests(10);
        assert_eq!(terminal.line().as_deref(), Some("Should I run the tests?"));
        terminal.phase = Phase::Waiting {
            until: Some(TUESDAY + 60),
        };
        assert_eq!(terminal.line().as_deref(), Some("Continues at 14:01"));
        let mut terminal =
            Terminal::after_work("● Reading\n  ⎿  You've hit your limit · resets 3pm");
        terminal.rests(10);
        assert_eq!(terminal.line().as_deref(), Some(LIMIT));
    }

    #[test]
    fn the_check_of_the_person_belongs_to_the_work() {
        let mut terminal = Terminal::after_work("● Done.");
        terminal.then = Then::Check;
        assert_eq!(terminal.rests(600), RunState::Working.into());
        assert_eq!(terminal.line().as_deref(), Some("Your check runs"));
        terminal.then = Then::Prompt;
        assert_eq!(terminal.rests(1), RunState::Working.into());
        assert_eq!(terminal.line().as_deref(), Some("Fix the login"));
        terminal.then = Then::Checked;
        assert_eq!(terminal.rests(1), Standing::ends(Why::Checked));
        assert_eq!(terminal.line().as_deref(), Some("Your check passed"));
        // A question is open all the same.
        let mut terminal = Terminal::after_work("● Two files changed. Should I run the tests?");
        terminal.then = Then::Check;
        assert_eq!(terminal.rests(10), Standing::needs(Why::Question));
    }

    #[test]
    fn only_a_failed_check_needs_the_person_at_the_end_of_a_run() {
        let mut terminal = Terminal::after_work("● Done.");
        for reason in [Stop::TimeUp, Stop::RoundsDone, Stop::RepeatsDone] {
            terminal.phase = Phase::Stopped { reason };
            assert_eq!(terminal.rests(10), RunState::Ready.into(), "{reason:?}");
        }
        let reason = Stop::CheckFailed;
        terminal.phase = Phase::Stopped { reason };
        assert_eq!(terminal.rests(1), Standing::needs(Why::CheckFailed));
        assert_eq!(terminal.line().as_deref(), Some("Stopped at your check"));
        // The person sent something, and it works on that.
        assert_eq!(terminal.works(5), RunState::Working.into());
    }

    fn job(state: &str, more: &str) -> Job {
        let json = format!(r#"{{"id":"j1","label":"Fix the login","state":"{state}"{more}}}"#);
        serde_json::from_str(&json).unwrap()
    }

    #[test]
    fn a_task_stands_like_a_terminal() {
        use RunState::*;
        let limit =
            r#","limit":{"resets_at":null,"retry_at":"2026-12-22T13:45:00Z","other_agent":null}"#;
        let failed_check = r#","verification":"checks_failed""#;
        let question = r#","question":"Two ways are possible.\n\nKeep the old one?""#;
        for (state, more, stands, why, line) in [
            ("queued", "", Working, None, "Fix the login"),
            ("running", "", Working, None, "Fix the login"),
            ("running", limit, Waiting, None, "Continues at 15:45"),
            (
                "needs_you",
                question,
                NeedsYou,
                Some(Why::Question),
                "Keep the old one?",
            ),
            ("done", "", Ready, None, "Fix the login"),
            (
                "done",
                failed_check,
                Ready,
                Some(Why::CheckFailed),
                "A local check still failed",
            ),
            (
                "failed",
                "",
                Ready,
                Some(Why::Unfinished),
                "It did not finish",
            ),
            ("failed", limit, NeedsYou, Some(Why::Limit), LIMIT),
            ("cancelled", "", Resting, None, "Fix the login"),
        ] {
            let (standing, said) = of_task(&job(state, more), TUESDAY, 7_200);
            assert_eq!(
                (standing.state, standing.why),
                (stands, why),
                "{state}{more}"
            );
            assert_eq!(said.as_deref(), Some(line), "{state}{more}");
        }
    }

    #[test]
    fn only_a_whole_time_of_a_task_counts() {
        assert_eq!(unix_seconds("2026-12-22T12:00:00Z"), Some(TUESDAY));
        assert_eq!(unix_seconds("2028-02-29T23:59:59Z"), Some(1_835_481_599));
        for broken in ["", "2026-12-22", "2026-12-22T1é:00:00Z", "soon"] {
            assert_eq!(unix_seconds(broken), None, "{broken:?}");
        }
    }

    fn report(state: RunState, line: &str) -> Report {
        Report {
            id: "a".into(),
            kind: RunKind::Terminal,
            name: "Claude Code".into(),
            project: "harbor-web".into(),
            state,
            line: Some(line.into()),
            since_ms: 0,
            why: None,
        }
    }

    #[test]
    fn terminals_and_tasks_that_need_the_person_are_counted_together() {
        let mut board = Board::default();
        assert_eq!(board.needing(), 0);
        let states = [
            ("a", RunKind::Terminal, RunState::NeedsYou),
            ("b", RunKind::Task, RunState::NeedsYou),
            ("c", RunKind::Task, RunState::Ready),
        ];
        for (id, kind, state) in states {
            let id = id.to_owned();
            let one = Report {
                id,
                kind,
                ..report(state, "")
            };
            board.take(one, 0);
        }
        assert_eq!(board.needing(), 2);
        board.take(report(RunState::Working, ""), 1);
        assert_eq!(board.needing(), 1);
        board.remove("b");
        assert_eq!(board.needing(), 0);
    }

    #[test]
    fn only_a_change_is_told() {
        let mut board = Board::default();
        let working = report(RunState::Working, "Reading");
        assert_eq!(board.take(working.clone(), 0), Some(working.clone()));
        let later = Report {
            since_ms: 9,
            ..working.clone()
        };
        assert_eq!(board.take(later, 60_000), None);
        let ready = Report {
            since_ms: 70,
            ..report(RunState::Ready, "Reading")
        };
        assert_eq!(board.take(ready.clone(), 70_000), Some(ready.clone()));
        assert_eq!(board.all(), [ready]);
        assert!(board.remove("a"));
        assert!(!board.remove("a"));
        assert!(board.all().is_empty());
    }

    #[test]
    fn the_line_of_work_changes_at_most_every_15_seconds() {
        let mut board = Board::default();
        board.take(report(RunState::Working, "Reading"), 0);
        assert_eq!(
            board.take(report(RunState::Working, "Writing"), 14_999),
            None
        );
        assert!(board
            .take(report(RunState::Working, "Writing"), 15_000)
            .is_some());
        // A question is news at once, and so is the next one.
        assert!(board
            .take(report(RunState::NeedsYou, "This one?"), 15_001)
            .is_some());
        assert!(board
            .take(report(RunState::NeedsYou, "And this?"), 15_002)
            .is_some());
    }

    #[test]
    fn a_chat_needs_the_person_until_they_have_seen_it() {
        let row = |state, line: &str, retry_at: Option<&str>| Row {
            id: "c-1".into(),
            title: "The form".into(),
            project: None,
            works: Works::Claude,
            access: Access::Read,
            state,
            line: line.into(),
            updated_at: String::new(),
            keep_going: false,
            retry_at: retry_at.map(Into::into),
            seen: false,
            change: 0,
        };
        let of = |row: &Row, asks, seen| {
            let row = Row {
                seen,
                ..row.clone()
            };
            let (standing, line) = of_chat(&row, asks, 1_797_940_800, 0);
            (standing.state, standing.why, line.unwrap_or_default())
        };
        let asks = row(State::Needs, "Which one?", None);
        let question = |state, why| (state, why, "Which one?".to_owned());
        assert_eq!(
            of(&asks, true, false),
            question(RunState::NeedsYou, Some(Why::Question))
        );
        assert_eq!(
            of(&asks, false, false),
            question(RunState::NeedsYou, Some(Why::Other))
        );
        assert_eq!(of(&asks, true, true), question(RunState::Resting, None));
        let ready = row(State::Ready, "Done.", None);
        assert_eq!(of(&ready, false, false).0, RunState::Ready);
        assert_eq!(of(&ready, false, true).0, RunState::Resting);
        let limit = row(State::Limit, "At its limit", None);
        assert_eq!(of(&limit, false, false).1, Some(Why::Limit));
        // It goes on by itself, whether somebody looks or not.
        let waits = row(State::Limit, "", Some("2026-12-22T13:45:00Z"));
        assert_eq!(
            of(&waits, false, true),
            (RunState::Waiting, None, "Continues at 13:45".into())
        );
        let works = row(State::Working, "Reading app.css", None);
        assert_eq!(of(&works, false, true).0, RunState::Working);
    }

    #[test]
    fn the_event_has_the_agreed_shape() {
        let told = Report {
            why: Some(Why::Question),
            since_ms: 1_797_940_800_000,
            ..report(RunState::NeedsYou, "This one?")
        };
        let agreed = serde_json::json!({
            "id": "a", "kind": "terminal", "name": "Claude Code", "project": "harbor-web",
            "state": "needs_you", "line": "This one?", "since_ms": 1_797_940_800_000_i64,
        });
        assert_eq!(serde_json::to_value(told).unwrap(), agreed);
    }
}
