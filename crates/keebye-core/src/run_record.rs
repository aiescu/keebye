//! What Keebye remembers of an agent's run, so that it can go on after Keebye
//! was closed: who, where, which conversation, how far it may go and what
//! happened when. Never what the terminal showed.

use serde::{Deserialize, Serialize};

use crate::autonomy::{Agent, Plan};
use crate::crew::{Access, CrewId};
use crate::run_limits::Limits;

/// Most bytes kept of the first prompt.
const MOST_PROMPT: usize = 8 * 1024;
/// A longer prompt that repeats is not kept, because half of it is another.
const MOST_REPEATED: usize = 16 * 1024;
/// Most lines of the journal. The oldest go first.
pub const MOST_ENTRIES: usize = 100;

/// One thing that happened in a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Event {
    /// Opened again after Keebye was closed.
    Resumed,
    Limit,
    Continued,
    Repeated,
    NeedsYou,
    Finished,
    CheckPassed,
    CheckFailed,
    TimeUp,
    Stopped,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// Unix milliseconds.
    pub at: i64,
    pub what: Event,
    /// When the limit resets, in Unix seconds.
    pub until: Option<i64>,
}

/// How a run stood when Keebye last looked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum State {
    Working,
    /// For a usage limit to reset.
    Waiting,
    NeedsYou,
    /// The agent says so.
    Finished,
    /// The check of the person passed.
    Checked,
    /// The agent sits at its prompt. Nobody has said that it is finished.
    Resting,
    Stopped,
    /// The agent's program has ended.
    Ended,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    pub id: String,
    pub crew: Option<CrewId>,
    pub agent: Agent,
    pub access: Access,
    pub project: String,
    pub project_name: String,
    /// The agent's own ID of the conversation, when Keebye knows it.
    pub conversation: Option<String>,
    /// Something was sent in that conversation. An empty one cannot be opened
    /// again.
    pub began: bool,
    /// The first prompt.
    pub prompt: Option<String>,
    pub plan: Plan,
    pub limits: Option<Limits>,
    /// Used of `limits`: seconds of the hours, and prompts of the rounds.
    pub used: i64,
    pub sent: u32,
    pub state: State,
    pub journal: Vec<Entry>,
    /// Both in Unix milliseconds.
    pub opened_at: i64,
    pub last_at: i64,
}

impl Record {
    /// Cuts it down to what is worth keeping.
    pub fn fit(mut self) -> Self {
        if let Some(prompt) = &mut self.prompt {
            let mut end = prompt.len().min(MOST_PROMPT);
            while !prompt.is_char_boundary(end) {
                end -= 1;
            }
            prompt.truncate(end);
        }
        let repeat = self.plan.repeat.take();
        self.plan.repeat = repeat.filter(|repeat| repeat.prompt.len() <= MOST_REPEATED);
        let extra = self.journal.len().saturating_sub(MOST_ENTRIES);
        self.journal.drain(..extra);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::autonomy::Repeat;

    const ID: &str = "019fe8f3-e859-7f6d-90fd-b72a079d5050";

    fn record() -> Record {
        Record {
            id: "run".into(),
            crew: Some(CrewId::Reader),
            agent: Agent::Claude,
            access: Access::Read,
            project: "/code/site".into(),
            project_name: "site".into(),
            conversation: Some(ID.into()),
            began: true,
            prompt: Some("Read the login".into()),
            plan: Plan::default(),
            limits: None,
            used: 0,
            sent: 0,
            state: State::Working,
            journal: Vec::new(),
            opened_at: 1,
            last_at: 2,
        }
    }

    #[test]
    fn a_record_is_cut_to_a_size_that_can_be_kept() {
        let entry = |at| Entry {
            at,
            what: Event::Continued,
            until: None,
        };
        let repeat = |bytes: usize| {
            Some(Repeat {
                prompt: "a".repeat(bytes),
                times: 2,
            })
        };
        let long = Record {
            prompt: Some("ă".repeat(MOST_PROMPT)),
            plan: Plan {
                keep_going: true,
                repeat: repeat(MOST_REPEATED + 1),
            },
            journal: (0..250).map(entry).collect(),
            ..record()
        }
        .fit();
        assert_eq!(long.prompt.as_ref().unwrap().len(), MOST_PROMPT);
        assert!(long.plan.keep_going && long.plan.repeat.is_none());
        assert_eq!(long.journal.len(), MOST_ENTRIES);
        assert_eq!(long.journal.last().unwrap().at, 249);
        let small = Record {
            plan: Plan {
                keep_going: false,
                repeat: repeat(MOST_REPEATED),
            },
            ..record()
        };
        assert_eq!(small.clone().fit(), small);
    }

    /// Later versions read what this one wrote.
    #[test]
    fn a_record_survives_the_way_to_the_disk() {
        let record = Record {
            limits: Some(Limits {
                hours: Some(3),
                check: Some("npm test".into()),
                ..Limits::default()
            }),
            journal: vec![Entry {
                at: 5,
                what: Event::Limit,
                until: Some(9),
            }],
            state: State::NeedsYou,
            ..record()
        };
        let text = serde_json::to_string(&record).unwrap();
        for part in [
            r#""crew":"reader""#,
            r#""agent":"claude""#,
            r#""access":"read""#,
            r#""state":"needsYou""#,
            r#""what":"limit""#,
            r#""projectName":"site""#,
        ] {
            assert!(text.contains(part), "{part} in {text}");
        }
        assert_eq!(serde_json::from_str::<Record>(&text).unwrap(), record);
    }
}
