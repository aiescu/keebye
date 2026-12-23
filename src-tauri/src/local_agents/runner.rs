//! One supervisor owns a job until its requested turns settle. No prompt is
//! written until the process is registered for cancellation and access is
//! rechecked. Only the supervisor can publish a final result.
use super::{
    activity_for, command, event_for,
    process::{Cancellation, Process},
    settle, shorten, store, touch,
    verification::Evidence,
    Activity, Agent, Event, JobState, Repository, Run, Scope, Verification, MAX_SHOWN,
    VOICE_ALERTS,
};
use keebye_core::questions::asks_for_input;
use keebye_core::task_limit::{
    explain, next_round, resume_prompt, stays_awake, Limit, Next, Watch,
};
use serde_json::Value;
use std::io::{BufReader, Write};
use std::sync::{atomic::Ordering, mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

const STOPPED: &str = "The task was stopped before the agent could continue.";
const IO_FAILED: &str = "Keebye couldn't read the agent's response.";
const REVIEW_LIMIT: Duration = Duration::from_secs(10 * 60);

/// How often a wait looks at the clock. A computer that slept through the
/// reset goes on this soon after it wakes.
const WAIT_STEP: Duration = Duration::from_secs(5);
const REPAIR_LIMIT: u8 = 2;
pub(super) const CHECK_DUE: &str =
    "Waiting until Keebye has checked your account. Connect to the internet.";
const REVIEW_EXPIRED: &str = "The extra review reached its ten-minute limit.";

enum Turn<'a> {
    Task(&'a str),
    Review { deadline: Instant, repair: bool },
}

impl Turn<'_> {
    fn remaining(&self) -> Result<Option<Duration>, String> {
        match self {
            Self::Task(_) => Ok(None),
            Self::Review { deadline, .. } => deadline
                .checked_duration_since(Instant::now())
                .filter(|t| !t.is_zero())
                .map(Some)
                .ok_or_else(|| REVIEW_EXPIRED.to_owned()),
        }
    }
}

/// Why a turn gave no outcome. A review the agent could not finish leaves the
/// completed task standing. Anything Keebye refused fails the whole task. At
/// the account's usage limit the conversation is kept to go on with.
#[derive(Debug, PartialEq)]
enum Halt {
    Unfinished(String),
    Refused(String),
    Limited(AtLimit),
}

/// A turn that ended at the account's usage limit.
#[derive(Debug, PartialEq)]
struct AtLimit {
    limit: Limit,
    /// The turn had finished at least one step.
    progress: bool,
    reason: String,
}

impl<T: Into<String>> From<T> for Halt {
    fn from(reason: T) -> Self {
        Self::Unfinished(reason.into())
    }
}

impl Halt {
    fn reason(self) -> String {
        match self {
            Self::Unfinished(reason)
            | Self::Refused(reason)
            | Self::Limited(AtLimit { reason, .. }) => reason,
        }
    }
}

impl Outcome {
    fn can_continue(&self) -> bool {
        self.session.is_some() && self.evidence.ready() && !asks_for_input(&self.text)
    }
}

/// Whether the account behind a task may still work with agents.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Permit {
    Open,
    /// The same person. Their login or their Pro has to be checked first.
    Paused,
    /// For this reason nothing more may start.
    Closed(&'static str),
}

pub struct Context {
    pub scope: Scope,
    pub permit: Box<dyn Fn() -> Permit + Send + Sync>,
    pub changed: Box<dyn Fn() + Send + Sync>,
    pub alert: Box<dyn Fn(String) + Send + Sync>,
    /// Seconds since 1970.
    pub now: Box<dyn Fn() -> i64 + Send + Sync>,
    /// Sleep for this long, or until the thread is unparked.
    pub pause: Box<dyn Fn(Duration) + Send + Sync>,
    /// Keep the computer awake, or let it sleep. It may sleep again once the
    /// context is dropped.
    pub keep_awake: Box<dyn Fn(bool) + Send + Sync>,
}

struct Ticket {
    id: String,
    generation: u64,
    context: Context,
}

pub(super) fn launch(context: Context, id: &str, prompt: String) -> Result<(), String> {
    let (generation, unattended) = {
        let mut store = store();
        let run = store
            .runs
            .iter_mut()
            .find(|r| r.scope == context.scope && r.job.id == id)
            .ok_or(STOPPED)?;
        run.generation += 1;
        let unattended = run.keep_going || run.job.rounds.is_some();
        (run.generation, unattended)
    };
    let ticket = Arc::new(Ticket {
        id: id.into(),
        generation,
        context,
    });
    (ticket.context.changed)();
    let worker = Arc::clone(&ticket);
    // Create the supervisor first. A thread creation failure cannot orphan a CLI.
    if thread::Builder::new()
        .name("keebye-agent-run".into())
        .spawn(move || {
            // Nobody may be there to touch a key for hours.
            if unattended {
                (worker.context.keep_awake)(true);
            }
            let result =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| worker.run(&prompt)));
            worker.finish(result.unwrap_or_else(|_| Err(IO_FAILED.into())));
        })
        .is_err()
    {
        let reason = "Keebye couldn't start the agent worker.".to_string();
        ticket.finish(Err(reason.clone().into()));
        return Err(reason);
    }
    Ok(())
}

impl Ticket {
    fn with_run<T>(&self, f: impl FnOnce(&mut Run) -> T) -> Option<T> {
        let mut store = store();
        let run = store.runs.iter_mut().find(|r| {
            r.scope == self.context.scope
                && r.job.id == self.id
                && r.generation == self.generation
                && r.alive
        })?;
        Some(f(run))
    }

    fn check(&self) -> Result<(), String> {
        // Both callbacks can call into Tauri and read the store. Invoke
        // them outside the store lock, even on error and cancellation paths.
        if let Permit::Closed(why) = (self.context.permit)() {
            return Err(why.into());
        }
        if self.with_run(|r| !r.cancelled) != Some(true) {
            return Err(STOPPED.into());
        }
        Ok(())
    }

    /// Waits until the account has been checked, if that is due. The computer
    /// may have slept or been offline for longer than the login lasts.
    fn until_open(&self) -> Result<(), String> {
        self.check()?;
        if (self.context.permit)() == Permit::Open {
            return Ok(());
        }
        (self.context.keep_awake)(false);
        self.say(CHECK_DUE, Some(Cancellation::waiting()));
        while (self.context.permit)() == Permit::Paused {
            self.check()?;
            (self.context.pause)(WAIT_STEP);
        }
        self.check()?;
        (self.context.keep_awake)(true);
        self.say("Going on with the task…", None);
        Ok(())
    }

    fn say(&self, line: &str, child: Option<Cancellation>) {
        self.with_run(|run| {
            if !run.cancelled {
                run.child = child;
                run.job.summary = Some(line.into());
                run.info(line);
                touch(&mut run.job);
            }
        });
        (self.context.changed)();
    }

    /// One review may follow the user's initial request. Only an explicit
    /// opt-in and a real failed check from the preceding turn authorize a
    /// repair. Every follow-up shares a single deadline and the same session.
    fn run(&self, prompt: &str) -> Result<Outcome, Halt> {
        let mut outcome = self.request(prompt)?;
        while let Some(prompt) = self.next_round(&outcome) {
            outcome = self.request(&prompt)?;
        }
        if !outcome.can_continue() || self.check().is_err() {
            return Ok(outcome);
        }
        let Some(Some(repair)) = self.with_run(|run| {
            if run.cancelled || run.job.verification != Some(Verification::Pending) {
                return None;
            }
            run.child = None;
            run.session = outcome.session.clone();
            run.job.verification = Some(Verification::Running);
            run.job.summary = Some("Reviewing the completed task…".into());
            run.info("Started one verification pass in the same session");
            touch(&mut run.job);
            Some(run.retry_failed_checks)
        }) else {
            return Ok(outcome);
        };
        let deadline = Instant::now() + REVIEW_LIMIT;
        (self.context.changed)();
        outcome = self.follow_up(outcome, deadline, false)?;
        if repair {
            for attempt in 1..=REPAIR_LIMIT {
                if !outcome.can_continue()
                    || !outcome.evidence.repair_requested()
                    || self.check().is_err()
                {
                    break;
                }
                let ready = self.with_run(|run| {
                    if run.cancelled
                        || run.session != outcome.session
                        || !run.retry_failed_checks
                        || run.job.verification != Some(Verification::Running)
                    {
                        return false;
                    }
                    run.child = None;
                    let message = format!("Repairing a failed check · {attempt} of {REPAIR_LIMIT}");
                    run.job.summary = Some(message.clone());
                    run.info(message);
                    touch(&mut run.job);
                    true
                });
                if ready != Some(true) {
                    break;
                }
                (self.context.changed)();
                outcome = self.follow_up(outcome, deadline, true)?;
            }
        }
        Ok(outcome)
    }

    /// The prompt once more in the same conversation, when the person asked for
    /// another round and the last one leaves nothing to decide.
    fn next_round(&self, last: &Outcome) -> Option<String> {
        self.check().ok()?;
        let prompt = self
            .with_run(|run| {
                let (round, rounds) = (run.job.round?, run.job.rounds?);
                let asks = asks_for_input(&last.text);
                let round = next_round(round, rounds, asks, last.session.is_some())
                    .filter(|_| !run.cancelled)?;
                run.child = None;
                run.session = last.session.clone();
                run.job.round = Some(round);
                run.job.summary = Some(format!("Starting round {round} of {rounds}…"));
                run.info(format!("Started round {round} of {rounds}"));
                touch(&mut run.job);
                Some(run.job.task.clone())
            })
            .flatten()?;
        (self.context.changed)();
        Some(prompt)
    }

    /// One turn with the person's words, continued across usage limits for as
    /// long as the task may keep going.
    fn request(&self, prompt: &str) -> Result<Outcome, Halt> {
        let mut result = self.turn(Turn::Task(prompt), Evidence::default());
        loop {
            match result {
                Err(Halt::Limited(at)) => {
                    let prompt = self.wait_out(at)?;
                    result = self.turn(Turn::Task(&prompt), Evidence::default());
                }
                Ok(_) => {
                    self.with_run(|run| run.tries.finished());
                    return result;
                }
                halt => return halt,
            }
        }
    }

    /// Wait until the limit has reset or the person says to go on. Answers
    /// with what to send then. The clock is read again and again instead of
    /// sleeping for the whole time, which a sleeping computer would stretch.
    fn wait_out(&self, at: AtLimit) -> Result<String, Halt> {
        self.check()?;
        let now = (self.context.now)();
        let until = self
            .with_run(|run| {
                if run.cancelled || !run.keep_going {
                    return Err(at.reason.clone());
                }
                match run.tries.next(&at.limit, now, at.progress) {
                    Next::GiveUp(why) => Err(explain(&at.limit, Some(why), run.agent.label())),
                    Next::WaitUntil(until) => {
                        run.child = Some(Cancellation::waiting());
                        run.job.limit = Some(run.limited(&at.limit, Some(until)));
                        run.job.summary = None;
                        run.info("Waiting for the usage limit to reset");
                        touch(&mut run.job);
                        Ok(until)
                    }
                }
            })
            .ok_or(STOPPED)?
            .map_err(|reason| Halt::Limited(AtLimit { reason, ..at }))?;
        (self.context.changed)();
        loop {
            self.check()?;
            let now = (self.context.now)();
            let time = now >= until;
            let ready = self.with_run(|run| {
                if time && run.job.limit.is_some() {
                    run.go_on();
                }
                // "Continue now" takes the limit off as well.
                let ready = run.job.limit.is_none();
                ready.then(|| resume_prompt(&run.job.task, run.session.is_some()))
            });
            let ready = ready.flatten();
            (self.context.keep_awake)(ready.is_some() || stays_awake(now, until));
            if let Some(prompt) = ready {
                (self.context.changed)();
                return Ok(prompt);
            }
            (self.context.pause)(WAIT_STEP);
        }
    }

    /// Review or repair a task that has already finished. When that turn
    /// breaks off, keep the last completed answer and say what is missing.
    fn follow_up(&self, last: Outcome, deadline: Instant, repair: bool) -> Result<Outcome, Halt> {
        let Outcome {
            text,
            session,
            mut evidence,
        } = last;
        evidence.begin_review();
        match self.turn(Turn::Review { deadline, repair }, evidence) {
            Err(Halt::Unfinished(reason) | Halt::Limited(AtLimit { reason, .. }))
                if self.check().is_ok() =>
            {
                // A repair starts on a recorded failing check. Until a repair
                // finishes, that result stands.
                let (verification, title) = if repair {
                    (Verification::ChecksFailed, "The repair did not finish.")
                } else {
                    (Verification::Unfinished, "The extra review did not finish.")
                };
                self.with_run(|run| {
                    if !run.cancelled {
                        run.job.verification = Some(verification);
                        run.log(Activity::new("error", title, Some(reason)));
                    }
                });
                Ok(Outcome {
                    text,
                    session,
                    evidence: Evidence::default(),
                })
            }
            result => result,
        }
    }

    fn turn(&self, turn: Turn<'_>, mut evidence: Evidence) -> Result<Outcome, Halt> {
        self.until_open()?;
        let (agent, project, autonomy, expected, allow_repair, cmd) = self
            .with_run(|r| {
                (
                    r.agent,
                    r.project.clone(),
                    r.autonomy.clone(),
                    r.session.clone(),
                    r.retry_failed_checks,
                    command::command_for(r, &r.binary),
                )
            })
            .ok_or(STOPPED)?;
        let mut cmd = cmd?;
        if matches!(turn, Turn::Review { .. }) && expected.is_none() {
            return Err("The agent did not provide a session for review.".into());
        }
        project.check().map_err(Halt::Refused)?;
        self.check()?;
        turn.remaining()?;
        let process = Process::spawn(&mut cmd).map_err(|_| {
            format!(
                "Couldn't start {}. Check the installation and try again.",
                agent.label()
            )
        })?;
        let registered = self.with_run(|r| {
            if r.cancelled {
                return false;
            }
            r.child = Some(process.cancellation());
            true
        });
        if registered != Some(true) {
            return Err(STOPPED.into());
        }
        let input = || {
            self.check()?;
            Ok(match turn {
                Turn::Task(text) => command::input(&autonomy, text),
                Turn::Review { repair, .. } => {
                    let mut input = command::review_input(agent, &autonomy, allow_repair);
                    if repair {
                        input.push_str("Address only the failed check from the last review. Rerun that same check after the fix. Stop if a decision, permissions or an external dependency are required.\n");
                    }
                    input
                }
            })
        };
        // A turn can last for hours, and "resets in 2h" counts from its message.
        let clock = || {
            let now = (self.context.now)();
            (now, crate::insights::utc_offset(now))
        };
        let mut watch = Watch::default();
        let mut transcript = Transcript::default();
        let end = exchange(process, &turn, input, |line| {
            let Ok(mut value) = serde_json::from_slice::<Value>(line) else {
                evidence.incomplete = true;
                return Ok(());
            };
            check_edits(&value, agent, &project, &autonomy).map_err(Halt::Refused)?;
            let (now, offset) = clock();
            watch.observe(&value, now, offset);
            evidence.observe(agent, &mut value);
            let event = event_for(agent, &value);
            let activity = activity_for(agent, &value, &project.dir);
            if self.with_run(|run| {
                if run.cancelled {
                    return false;
                }
                for line in activity {
                    run.log(line);
                }
                if let Event::Step(text) | Event::Message(text) = &event {
                    run.job.summary = Some(shorten(text, MAX_SHOWN));
                }
                touch(&mut run.job);
                true
            }) != Some(true)
            {
                return Err(STOPPED.into());
            }
            transcript
                .observe(event, expected.as_deref())
                .map_err(Halt::Refused)
        })?;
        evidence.incomplete |= end.incomplete;
        let session = transcript.session(expected.as_deref());
        let reason = if end.finished {
            match transcript.outcome(expected.as_deref(), end.failure, evidence) {
                Ok(outcome) => return Ok(outcome),
                Err(reason) => reason,
            }
        } else {
            end.failure.into()
        };
        // Only now that the turn has failed can a limit be the cause.
        let (now, offset) = clock();
        let Some(limit) = watch.limit(&end.complaint, now, offset) else {
            return Err(reason.into());
        };
        self.with_run(|run| run.session = session);
        Err(Halt::Limited(AtLimit {
            reason: explain(&limit, None, agent.label()),
            progress: watch.progress,
            limit,
        }))
    }

    fn finish(&self, result: Result<Outcome, Halt>) {
        let mut limit = None;
        let (text, session, failed, passed, checks_failed) = match result {
            Ok(outcome) => (
                outcome.text,
                outcome.session,
                false,
                outcome.evidence.passed(),
                outcome.evidence.retryable_failure(),
            ),
            Err(Halt::Limited(at)) => {
                let session = self
                    .with_run(|run| {
                        limit = Some(run.limited(&at.limit, None));
                        run.session.take()
                    })
                    .flatten();
                (at.reason, session, true, false, false)
            }
            Err(halt) => (halt.reason(), None, true, false, false),
        };
        let (state, question, summary) = settle(Some(&text), failed);
        let alert = self.with_run(|run| {
            run.child = None;
            run.alive = false;
            if run.cancelled {
                return None;
            }
            match run.job.verification {
                Some(Verification::Pending) => {
                    run.job.verification = Some(Verification::Skipped);
                    run.info("Extra review skipped");
                }
                Some(Verification::Running) if passed && state == JobState::Done => {
                    run.job.verification = Some(Verification::ReportedPass);
                    run.info("Agent reported passing checks");
                }
                Some(Verification::Running) if checks_failed && state == JobState::Done => {
                    run.job.verification = Some(Verification::ChecksFailed);
                    run.info("A local check still failed");
                }
                Some(Verification::Running) => {
                    run.job.verification = Some(Verification::Unverified);
                    run.info("Checks remain unverified");
                }
                _ => {}
            }
            match state {
                JobState::NeedsYou => run.info("Waiting for your answer"),
                JobState::Failed => run.log(Activity::new("error", &text, None)),
                _ => run.info("Finished"),
            }
            let alert = keebye_core::task_alerts::alert_line(
                run.job.state,
                state,
                run.job.verification,
                &keebye_core::task_alerts::spoken_name(run.job.project.as_deref(), &run.job.label),
            );
            run.session = session;
            run.job.state = state;
            run.job.question = question;
            run.job.summary = summary;
            run.job.limit = limit;
            touch(&mut run.job);
            alert
        });
        (self.context.changed)();
        if let Some(line) = alert.flatten().filter(|_| {
            VOICE_ALERTS.load(Ordering::SeqCst) && (self.context.permit)() == Permit::Open
        }) {
            (self.context.alert)(line);
        }
    }
}

/// How the program ended once it had nothing more to say.
#[derive(Debug)]
struct End {
    /// It read its input and left without an error.
    finished: bool,
    /// Part of its output was lost.
    incomplete: bool,
    /// What to tell the person if the turn failed.
    failure: &'static str,
    /// The last line of its standard error, only to look for a usage limit.
    complaint: String,
}

/// Keep the group leader unreaped until every pipe has closed. A helper can
/// inherit any one of them after the CLI exits. Only the supervisor may update
/// a job, so a reader that outlives cancellation cannot publish a late result.
fn exchange(
    process: Process,
    turn: &Turn<'_>,
    input: impl FnOnce() -> Result<String, String>,
    mut observe: impl FnMut(&[u8]) -> Result<(), Halt>,
) -> Result<End, Halt> {
    enum Pipe {
        Line(Vec<u8>),
        End(std::io::Result<bool>),
        Written(bool),
        Diagnostics(&'static str, String),
    }

    let budget = turn
        .remaining()?
        .map(|left| process.limit(left))
        .transpose()
        .map_err(|_| IO_FAILED)?;
    let (mut stdin, stdout, stderr) = process.pipes().ok_or(IO_FAILED)?;
    // Backpressure keeps a chatty agent from buffering unbounded output.
    let (input_tx, rx) = mpsc::sync_channel(1);
    let diagnostics = input_tx.clone();
    thread::Builder::new()
        .name("keebye-agent-err".into())
        .spawn(move || {
            let (hint, complaint) = command::failure_hint(stderr);
            let _ = diagnostics.send(Pipe::Diagnostics(hint, complaint));
        })
        .map_err(|_| IO_FAILED)?;
    let output = input_tx.clone();
    thread::Builder::new()
        .name("keebye-agent-out".into())
        .spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut incomplete = false;
            loop {
                let mut line = Vec::new();
                match command::next_event(&mut reader, &mut line, &mut incomplete) {
                    Ok(true) => {
                        if output.send(Pipe::Line(line)).is_err() {
                            break;
                        }
                    }
                    end => {
                        let _ = output.send(Pipe::End(end.map(|_| incomplete)));
                        break;
                    }
                }
            }
        })
        .map_err(|_| IO_FAILED)?;
    let input = input()?;
    turn.remaining()?;
    thread::Builder::new()
        .name("keebye-agent-in".into())
        .spawn(move || {
            let written = stdin.write_all(input.as_bytes()).is_ok();
            drop(stdin);
            let _ = input_tx.send(Pipe::Written(written));
        })
        .map_err(|_| IO_FAILED)?;

    let mut written = false;
    let mut failure = None;
    let mut incomplete = None;
    loop {
        // A pipe may even escape the process group. Never join a blocked
        // reader or writer on the cancellation or deadline path.
        let interval = Duration::from_millis(100);
        let stopped = process.stopped();
        let wait = turn.remaining()?.unwrap_or(interval).min(interval);
        if stopped {
            return Err(STOPPED.into());
        }
        match rx.recv_timeout(wait) {
            Ok(Pipe::Line(line)) => observe(&line)?,
            Ok(Pipe::End(result)) => incomplete = Some(result.map_err(|_| IO_FAILED)?),
            Ok(Pipe::Diagnostics(hint, complaint)) => failure = Some((hint, complaint)),
            Ok(Pipe::Written(ok)) => written = ok,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    let status = process.wait().map_err(|_| IO_FAILED)?;
    if budget.is_some_and(|budget| budget.expired()) {
        return Err(REVIEW_EXPIRED.into());
    }
    turn.remaining()?;
    if process.stopped() {
        return Err(STOPPED.into());
    }
    let (failure, complaint) = failure.ok_or(IO_FAILED)?;
    Ok(End {
        finished: status.success() && written,
        incomplete: incomplete.ok_or(IO_FAILED)?,
        failure,
        complaint,
    })
}

struct Outcome {
    text: String,
    session: Option<String>,
    evidence: Evidence,
}

#[derive(Default)]
struct Transcript {
    session: Option<String>,
    invalid_session: bool,
    last_message: Option<String>,
    completed: Option<String>,
    failed: bool,
}

impl Transcript {
    fn observe(&mut self, event: Event, expected: Option<&str>) -> Result<(), String> {
        if self.completed.is_some() && !matches!(event, Event::Nothing) {
            return Err("The agent sent an unexpected event after completion.".into());
        }
        match event {
            Event::Session(id) => {
                if expected.is_some_and(|expected| id != expected)
                    || self.session.as_ref().is_some_and(|seen| seen != &id)
                {
                    return Err("The agent returned a different session. Start a new task.".into());
                }
                if command::session_id(&id) {
                    self.session = Some(id);
                } else {
                    self.invalid_session = true;
                }
            }
            Event::Message(message) => self.last_message = Some(message),
            Event::Finished { text, error } => {
                if error {
                    self.failed = true;
                }
                self.completed = text.or_else(|| self.last_message.take());
            }
            _ => {}
        }
        Ok(())
    }

    /// The conversation to go on with, if the agent named a usable one. A turn
    /// that ended before it could name one still belongs to `expected`.
    fn session(&self, expected: Option<&str>) -> Option<String> {
        let session = self.session.as_deref().or(expected);
        session.filter(|_| !self.invalid_session).map(str::to_owned)
    }

    fn outcome(
        self,
        expected: Option<&str>,
        failure: &str,
        evidence: Evidence,
    ) -> Result<Outcome, String> {
        if self.failed || (expected.is_some() && self.session.as_deref() != expected) {
            return Err(failure.into());
        }
        let session = self.session(expected);
        // Neither exit code zero nor a partial message is a completed turn.
        let text = self
            .completed
            .filter(|value| !value.trim().is_empty())
            .ok_or(failure)?;
        if session.is_none() && asks_for_input(&text) {
            return Err(
                "The agent asked a question without a resumable session. Start a new task.".into(),
            );
        }
        Ok(Outcome {
            text,
            session,
            evidence,
        })
    }
}

/// Fail closed on reported writes beyond the reviewed permission or project.
/// The CLI's own sandbox is still the enforcement boundary for tool execution.
fn check_edits(
    value: &Value,
    agent: Agent,
    project: &Repository,
    autonomy: &str,
) -> Result<(), String> {
    let check = |path: Option<&str>| {
        if autonomy != "edit" || !path.is_some_and(|path| project.contains_change(path)) {
            return Err("The agent reported an edit outside this task's permissions.".to_string());
        }
        Ok(())
    };
    match agent {
        Agent::Codex
            if value.pointer("/item/type").and_then(Value::as_str) == Some("file_change") =>
        {
            if let Some(changes) = value
                .pointer("/item/changes")
                .and_then(Value::as_array)
                .filter(|changes| !changes.is_empty())
            {
                for change in changes {
                    check(change["path"].as_str())?;
                }
            } else if value["type"] == "item.completed" {
                return Err("Keebye couldn't confirm the changed files.".into());
            }
        }
        Agent::Claude if value["type"] == "assistant" => {
            for item in value
                .pointer("/message/content")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                if item["type"] == "tool_use"
                    && matches!(
                        item["name"].as_str(),
                        Some("Edit" | "Write" | "MultiEdit" | "NotebookEdit")
                    )
                {
                    check(item.pointer("/input/file_path").and_then(Value::as_str))?;
                }
            }
        }
        _ => {}
    }
    Ok(())
}

#[test]
fn retry_failed_checks_spends_only_the_time_left_in_the_original_review() {
    let deadline = Instant::now() + Duration::from_secs(3);
    let review = Turn::Review {
        deadline,
        repair: false,
    };
    let retry = Turn::Review {
        deadline,
        repair: true,
    };
    let left = review.remaining().unwrap().unwrap();
    assert!(left <= Duration::from_secs(3));
    assert!(retry.remaining().unwrap().unwrap() <= left);
    let expired = Turn::Review {
        deadline: Instant::now(),
        repair: true,
    };
    assert_eq!(expired.remaining().unwrap_err(), REVIEW_EXPIRED);
    assert_eq!(Turn::Task("ordinary").remaining().unwrap(), None);
}

#[test]
fn follow_up_requires_settled_evidence_and_no_request_for_input() {
    let mut outcome = Outcome {
        text: "Updated /check?name=joe and verified it.".into(),
        session: Some("session".into()),
        evidence: Evidence::default(),
    };
    assert!(outcome.can_continue());
    outcome.text = "The dialog now asks \"Delete this project?\" first.".into();
    assert!(outcome.can_continue());
    outcome.text = "Which setting should I use? Let me know.".into();
    assert!(!outcome.can_continue());
    outcome.text = "Finished.".into();
    outcome.evidence.observe(
        Agent::Codex,
        &mut serde_json::json!({
            "type":"item.started",
            "item":{"type":"command_execution","id":"check","command":"cargo test"}
        }),
    );
    assert!(!outcome.can_continue());
}

#[cfg(test)]
#[path = "runner_io_tests.rs"]
mod io_tests;
