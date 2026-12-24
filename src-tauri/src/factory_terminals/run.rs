//! What is kept of the run in a terminal, and when that is worth writing down.
//! Never what the terminal showed.

use keebye_core::autonomy::{Autonomy, Phase, Stop, Verdict};
use keebye_core::run_record::{Record, State};

/// A run without news is written down again after this long. "Last seen" must
/// not be hours too early after a crash.
const SIGN_OF_LIFE_MS: i64 = 10 * 60_000;

#[derive(Default)]
pub(super) struct Run {
    /// The agent's own ID of the conversation, when Keebye knows it.
    pub conversation: Option<String>,
    /// Something was said in that conversation.
    pub began: bool,
    /// The agent has worked since its latest start.
    worked: bool,
    /// The first prompt.
    pub prompt: Option<String>,
    /// Unix milliseconds, of the first start.
    pub opened_at: i64,
    written: Option<Record>,
}

impl Run {
    pub fn new(opened_at: i64) -> Self {
        Self {
            opened_at,
            ..Self::default()
        }
    }

    /// A run of an earlier Keebye.
    pub fn earlier(run: &Record) -> Self {
        Self {
            conversation: run.conversation.clone(),
            began: run.began,
            prompt: run.prompt.clone(),
            ..Self::new(run.opened_at)
        }
    }

    /// The agent starts, in this conversation if Keebye knows it.
    pub fn begin(&mut self, conversation: Option<String>) {
        // The same one goes on with everything that was said in it.
        self.began &= conversation.is_some() && conversation == self.conversation;
        self.conversation = conversation;
        self.worked = false;
    }

    /// Follows what a look at the agent has found.
    pub fn follow(&mut self, autonomy: &Autonomy) {
        if autonomy.working() || autonomy.verdict().is_some() {
            self.began = true;
            self.worked = true;
        } else if self.worked && autonomy.cleared() {
            // The agent has begun another conversation and does not name it.
            self.begin(None);
        }
    }

    /// `record`, if it says more than what was written down last.
    pub fn news(&mut self, record: Record) -> Option<Record> {
        let old = self.written.as_ref().is_some_and(|written| {
            let last_at = written.last_at;
            record.last_at - last_at < SIGN_OF_LIFE_MS
                && *written
                    == Record {
                        last_at,
                        ..record.clone()
                    }
        });
        if old {
            return None;
        }
        self.written = Some(record.clone());
        Some(record)
    }

    /// Whatever comes next is news.
    pub fn write_again(&mut self) {
        self.written = None;
    }
}

/// How the run stands. "Finished" is what the agent says. Only a check of the
/// person makes it "checked".
pub(super) fn state(running: bool, phase: &Phase, autonomy: &Autonomy) -> State {
    let done = match autonomy.verdict() {
        Some(Verdict::Checked) => Some(State::Checked),
        Some(Verdict::Finished) => Some(State::Finished),
        None => None,
    };
    match phase {
        _ if !running => State::Ended,
        Phase::NeedsYou => State::NeedsYou,
        Phase::Waiting { .. } => State::Waiting,
        Phase::Stopped {
            reason: Stop::RepeatsDone,
        } => done.unwrap_or(State::Finished),
        Phase::Stopped { .. } => State::Stopped,
        Phase::Off | Phase::Watching if autonomy.working() => State::Working,
        Phase::Off | Phase::Watching => done.unwrap_or(State::Resting),
    }
}
