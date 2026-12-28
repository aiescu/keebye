//! What Keebye remembers of an agent's run, so that it can go on after Keebye
//! was closed: who, where, which conversation, how far it may go and what
//! happened when. Never what the terminal showed.

use serde::{Deserialize, Serialize};

use crate::autonomy::{Access, Agent, Plan};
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
    /// The terminal did not take what it wanted to send.
    NotSent,
    /// It may have taken it, or a part of it.
    Uncertain,
    NeedsYou,
    Finished,
    CheckPassed,
    CheckFailed,
    /// The agent was told that the check failed.
    Repair,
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

    /// What "Continue" does with this run.
    pub fn next(&self, here: Here) -> Next {
        let agent = match self.agent {
            Agent::Claude => "Claude Code",
            Agent::Codex => "Codex",
            Agent::Shell => {
                return Next::Blocked("A shell cannot go on after it was closed.".into())
            }
        };
        if !here.folder {
            return Next::Blocked(format!(
                "The folder {} is not where it was. Put it back, or remove this run.",
                self.project_name
            ));
        }
        if !here.program {
            return Next::Blocked(format!(
                "{agent} is not installed or Keebye cannot find it."
            ));
        }
        match self.conversation.as_deref().filter(|id| is_id(id)) {
            Some(id) if self.began => Next::Resume(id.to_owned()),
            Some(_) => Next::Fresh(
                "Nothing was sent in this conversation yet. It opens a new one in the same folder."
                    .into(),
            ),
            None => Next::Fresh(format!(
                "Keebye does not know this {agent} conversation. It opens a new one in the same folder."
            )),
        }
    }

    /// Whether the agent is told to go on once its conversation is open again.
    /// Only work that was cut short does. Whoever had finished, asked or rested
    /// waits for the person.
    pub fn goes_on(&self) -> bool {
        matches!(self.state, State::Working | State::Waiting)
    }
}

/// What is there on this computer right now.
#[derive(Clone, Copy, Debug)]
pub struct Here {
    pub folder: bool,
    pub program: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Next {
    /// The same conversation, by its ID.
    Resume(String),
    /// A new conversation in the same folder, and why.
    Fresh(String),
    Blocked(String),
}

/// Whether this is a conversation's ID. Both programs also take names and
/// other words in its place.
pub fn is_id(id: &str) -> bool {
    let dashes = [8, 13, 18, 23];
    id.len() == 36
        && id.bytes().enumerate().all(|(at, byte)| {
            if dashes.contains(&at) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
        && id.bytes().any(|byte| !matches!(byte, b'0' | b'-'))
}

/// The conversation that Codex names when it ends. It has no way to be told an
/// ID at the start. Ask only once the program has ended: before that, the agent
/// can write the same words itself.
pub fn codex_farewell(screen: &str) -> Option<String> {
    let mut lines = screen.lines().map(str::trim).rev();
    lines.find_map(|line| {
        let (_, rest) = line.rsplit_once("codex resume ")?;
        let id = rest.split_whitespace().next()?.trim_end_matches('.');
        is_id(id).then(|| id.to_owned())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::autonomy::Repeat;

    const ID: &str = "019fe8f3-e859-7f6d-90fd-b72a079d5050";
    const READY: Here = Here {
        folder: true,
        program: true,
    };

    fn record() -> Record {
        Record {
            id: "run".into(),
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
    fn a_known_conversation_goes_on_and_an_unknown_one_says_so() {
        assert_eq!(record().next(READY), Next::Resume(ID.into()));
        let codex = Record {
            agent: Agent::Codex,
            ..record()
        };
        assert_eq!(codex.next(READY), Next::Resume(ID.into()));
        let unknown = Record {
            conversation: None,
            ..codex
        };
        let Next::Fresh(why) = unknown.next(READY) else {
            panic!("resumed without an ID");
        };
        assert!(why.contains("does not know this Codex conversation"));
        assert!(why.contains("a new one in the same folder"));
        // Claude Code would refuse to open an empty conversation.
        let empty = Record {
            began: false,
            ..record()
        };
        assert!(matches!(empty.next(READY), Next::Fresh(_)));
    }

    #[test]
    fn a_missing_folder_or_program_blocks_before_anything_opens() {
        let blocked = |record: Record, here| match record.next(here) {
            Next::Blocked(why) => why,
            other => panic!("{other:?}"),
        };
        let gone = Here {
            folder: false,
            ..READY
        };
        assert!(blocked(record(), gone).contains("folder site is not where it was"));
        let removed = Here {
            program: false,
            ..READY
        };
        assert!(blocked(record(), removed).starts_with("Claude Code is not installed"));
        let shell = Record {
            agent: Agent::Shell,
            ..record()
        };
        blocked(shell, READY);
    }

    #[test]
    fn only_interrupted_work_is_told_to_go_on() {
        use State::*;
        for (state, goes_on) in [
            (Working, true),
            (Waiting, true),
            (NeedsYou, false),
            (Finished, false),
            (Checked, false),
            (Resting, false),
            (Stopped, false),
            (Ended, false),
        ] {
            let record = Record { state, ..record() };
            assert_eq!(record.goes_on(), goes_on, "{state:?}");
        }
    }

    /// Both programs would take a name or an option in its place.
    #[test]
    fn only_a_whole_id_names_a_conversation() {
        assert!(is_id(ID));
        for bad in [
            "",
            "--last",
            "my-feature",
            "019fe8f3e8597f6d90fdb72a079d5050",
            "00000000-0000-0000-0000-000000000000",
            "019fe8f3-e859-7f6d-90fd-b72a079d505",
            "019fe8f3-e859-7f6d-90fd-b72a079d505g",
            "019fe8f3-e859-7f6d-90fd-b72a079d50500",
        ] {
            assert!(!is_id(bad), "{bad}");
            let record = Record {
                conversation: Some(bad.into()),
                ..record()
            };
            assert!(matches!(record.next(READY), Next::Fresh(_)), "{bad}");
        }
    }

    #[test]
    fn codex_names_its_conversation_when_it_ends() {
        let other = "123e4567-e89b-12d3-a456-426614174000";
        for screen in [
            format!("Token usage: total=2\nTo continue this session, run:\n  codex resume {ID}\n\n"),
            format!("To continue this session, run codex resume {ID}\n"),
            format!("codex resume {other}\nTo continue this session, run:\n  codex resume {ID}\nOr run codex resume --all and select my-thread."),
        ] {
            assert_eq!(codex_farewell(&screen).as_deref(), Some(ID), "{screen}");
        }
        for screen in ["", "codex resume --last", "codex resume my-thread", ID] {
            assert_eq!(codex_farewell(screen), None, "{screen}");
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
            r#""agent":"claude""#,
            r#""access":"read""#,
            r#""state":"needsYou""#,
            r#""what":"limit""#,
            r#""projectName":"site""#,
        ] {
            assert!(text.contains(part), "{part} in {text}");
        }
        assert_eq!(serde_json::from_str::<Record>(&text).unwrap(), record);
        // An earlier version wrote down who of the crew worked there.
        let earlier = text.replacen('{', r#"{"crew":"reader","#, 1);
        assert_eq!(serde_json::from_str::<Record>(&earlier).unwrap(), record);
    }
}
