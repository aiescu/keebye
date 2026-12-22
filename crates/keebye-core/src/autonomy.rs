//! What autonomous mode does next in an agent's terminal.
//!
//! Everything is read from the text on the screen. Nothing here has a clock:
//! the time, the local offset and how long the screen has been quiet are
//! passed in with every look.

use serde::{Deserialize, Serialize};

/// The program in the terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Agent {
    Claude,
    Codex,
    Shell,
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
    /// Hand over to the next account first, when there is one.
    pub switch_account: bool,
}

/// Why autonomous mode ended by itself.
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Stop {
    /// The prompt was sent as often as the person asked for.
    RepeatsDone,
    /// Three limits in a row, or six continuations, without finished work.
    TooManyLimits,
    /// The agent's program ended.
    AgentClosed,
    /// A spending limit or empty credits: waiting does not help.
    AccountProblem,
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
    /// The person typed something here and has not pressed Return yet.
    pub drafting: bool,
    /// Another account of the person is ready to take over.
    pub other_account: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Act {
    Nothing,
    /// Paste the text, then press Return.
    Say(String),
    /// Write these characters as they are: a key press.
    Press(&'static str),
    /// Go on with the same conversation under the next account.
    SwitchAccount,
}

/// Autonomous mode for one terminal.
#[derive(Clone, Debug)]
pub struct Autonomy {
    agent: Agent,
    plan: Plan,
    phase: Phase,
    sent: u32,
}

impl Autonomy {
    pub fn new(agent: Agent, plan: Plan) -> Self {
        let mut autonomy = Self {
            agent,
            plan: Plan::default(),
            phase: Phase::Off,
            sent: 0,
        };
        autonomy.set_plan(plan);
        autonomy
    }

    /// Takes a new plan and starts counting from zero.
    pub fn set_plan(&mut self, plan: Plan) {
        let wanted = plan.keep_going || plan.repeat.is_some() || plan.switch_account;
        let on = wanted && self.agent != Agent::Shell;
        self.plan = plan;
        self.phase = if on { Phase::Watching } else { Phase::Off };
        self.sent = 0;
    }

    pub fn plan(&self) -> &Plan {
        &self.plan
    }

    pub fn phase(&self) -> &Phase {
        &self.phase
    }

    /// How many prompts Keebye sent on its own under this plan.
    pub fn sent(&self) -> u32 {
        self.sent
    }

    /// The program in the terminal ended.
    pub fn closed(&mut self) {
        if self.phase != Phase::Off {
            self.phase = Phase::Stopped {
                reason: Stop::AgentClosed,
            };
        }
    }

    /// Looks at the terminal and says what to do now. Call it about once a
    /// second; it answers `Nothing` nearly always.
    pub fn observe(&mut self, _seen: &Seen) -> Act {
        Act::Nothing
    }
}
