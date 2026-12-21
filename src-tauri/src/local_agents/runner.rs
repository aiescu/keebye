//! One supervisor owns a job until its requested turns settle. No prompt is
//! written until the process is registered for cancellation and access is
//! rechecked. Only the supervisor can publish a final result.
use super::{
    activity_for, command, event_for,
    process::Process,
    settle, shorten, store, touch,
    verification::{asks_for_input, Evidence},
    Activity, Agent, Event, JobState, Repository, Run, Scope, Verification, MAX_SHOWN,
    VOICE_ALERTS,
};
use serde_json::Value;
use std::io::{BufReader, Write};
use std::sync::{atomic::Ordering, Arc};
use std::thread;
use std::time::Duration;

const STOPPED: &str = "The task was stopped before the agent could continue.";
const IO_FAILED: &str = "Keebye couldn't read the agent's response.";
const REVIEW_LIMIT: Duration = Duration::from_secs(10 * 60);

pub struct Context {
    pub scope: Scope,
    pub permitted: Box<dyn Fn() -> bool + Send + Sync>,
    pub changed: Box<dyn Fn() + Send + Sync>,
    pub alert: fn(String),
}

struct Ticket {
    id: String,
    generation: u64,
    context: Context,
}

pub(super) fn launch(context: Context, id: &str, prompt: String) -> Result<(), String> {
    let generation = {
        let mut store = store();
        let run = store
            .runs
            .iter_mut()
            .find(|r| r.scope == context.scope && r.job.id == id)
            .ok_or(STOPPED)?;
        run.generation += 1;
        run.generation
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
            let result =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| worker.run(&prompt)));
            worker.finish(result.unwrap_or_else(|_| Err(IO_FAILED.into())));
        })
        .is_err()
    {
        let reason = "Keebye couldn't start the agent worker.".to_string();
        ticket.finish(Err(reason.clone()));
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
        if !(self.context.permitted)() || self.with_run(|r| !r.cancelled) != Some(true) {
            return Err(STOPPED.into());
        }
        Ok(())
    }

    /// There is exactly one call site for an automatic second turn and no
    /// retry loop. Replies clear verification before launching.
    fn run(&self, prompt: &str) -> Result<Outcome, String> {
        let mut first = self.turn(Some(prompt), Evidence::default())?;
        if first.session.is_none()
            || first.evidence.blocked
            || first.evidence.incomplete
            || first.text.contains(['?', '？', '؟'])
            || asks_for_input(&first.text)
            || self.check().is_err()
        {
            return Ok(first);
        }
        let review = self.with_run(|run| {
            if run.cancelled || run.job.verification != Some(Verification::Pending) {
                return false;
            }
            run.child = None;
            run.session = first.session.clone();
            run.job.verification = Some(Verification::Running);
            run.job.summary = Some("Reviewing the completed task…".into());
            run.info("Started one verification pass in the same session");
            touch(&mut run.job);
            true
        });
        if review != Some(true) {
            return Ok(first);
        }
        (self.context.changed)();
        first.evidence.begin_review();
        self.turn(None, first.evidence)
    }

    fn turn(&self, prompt: Option<&str>, mut evidence: Evidence) -> Result<Outcome, String> {
        self.check()?;
        let (agent, project, autonomy, expected, cmd) = self
            .with_run(|r| {
                (
                    r.agent,
                    r.project.clone(),
                    r.autonomy.clone(),
                    r.session.clone(),
                    command::command_for(r, &r.binary),
                )
            })
            .ok_or(STOPPED)?;
        let mut cmd = cmd?;
        if prompt.is_none() && expected.is_none() {
            return Err("The agent did not provide a session for review.".into());
        }
        project.check()?;
        self.check()?;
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
        let budget = if prompt.is_none() {
            Some(process.limit(REVIEW_LIMIT).map_err(|_| IO_FAILED)?)
        } else {
            None
        };
        let (mut stdin, stdout, stderr) = process.pipes().ok_or(IO_FAILED)?;
        let diagnostics = thread::Builder::new()
            .name("keebye-agent-err".into())
            .spawn(move || command::failure_hint(stderr))
            .map_err(|_| IO_FAILED)?;
        self.check()?;
        let input = match prompt {
            Some(text) => command::input(&autonomy, text),
            None => command::review_input(agent, &autonomy),
        };
        // Keep draining both output streams even when the prompt exceeds
        // the OS pipe buffer. The process guard reaps on every early return.
        let writer = thread::Builder::new()
            .name("keebye-agent-in".into())
            .spawn(move || stdin.write_all(input.as_bytes()))
            .map_err(|_| IO_FAILED)?;
        let mut transcript = Transcript::default();
        let mut reader = BufReader::new(stdout);
        let mut scratch = Vec::new();
        while command::next_event(&mut reader, &mut scratch, &mut evidence.incomplete)
            .map_err(|_| IO_FAILED)?
        {
            let Ok(mut value) = serde_json::from_slice::<Value>(&scratch) else {
                evidence.incomplete = true;
                continue;
            };
            check_edits(&value, agent, &project, &autonomy)?;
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
            transcript.observe(event, expected.as_deref())?;
        }
        let status = process.wait().map_err(|_| IO_FAILED)?;
        let written = writer.join().is_ok_and(|written| written.is_ok());
        let failure = diagnostics.join().unwrap_or(IO_FAILED);
        if budget.is_some_and(|budget| budget.expired()) {
            return Err("The extra review reached its ten-minute limit.".into());
        }
        if !status.success() || !written {
            return Err(failure.into());
        }
        transcript.outcome(expected.as_deref(), failure, evidence)
    }

    fn finish(&self, result: Result<Outcome, String>) {
        let (text, session, failed, passed) = match result {
            Ok(outcome) => (
                outcome.text,
                outcome.session,
                false,
                outcome.evidence.passed(),
            ),
            Err(error) => (error, None, true, false),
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
                &keebye_core::task_alerts::spoken_name(run.job.project.as_deref(), &run.job.label),
            );
            run.session = session;
            run.job.state = state;
            run.job.question = question;
            run.job.summary = summary;
            touch(&mut run.job);
            alert
        });
        (self.context.changed)();
        if let Some(line) = alert
            .flatten()
            .filter(|_| VOICE_ALERTS.load(Ordering::SeqCst) && (self.context.permitted)())
        {
            (self.context.alert)(line);
        }
    }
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

    fn outcome(
        self,
        expected: Option<&str>,
        failure: &str,
        evidence: Evidence,
    ) -> Result<Outcome, String> {
        if self.failed || (expected.is_some() && self.session.as_deref() != expected) {
            return Err(failure.into());
        }
        // Neither exit code zero nor a partial message is a completed turn.
        let text = self
            .completed
            .filter(|value| !value.trim().is_empty())
            .ok_or(failure)?;
        let session = if self.invalid_session {
            None
        } else {
            self.session
        };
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
