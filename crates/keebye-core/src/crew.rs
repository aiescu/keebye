//! The crew: helpers with a name that a run can start with.
//!
//! A member is data: what it is for, which agents can do its work, what it may
//! touch, and a written method that its agent gets for this one run. It is
//! prepared for one kind of work, no more than that.

use serde::{Deserialize, Serialize};

use crate::autonomy::Agent;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CrewId {
    Lookout,
    Reader,
    Planner,
    Designer,
    Writer,
}

/// What an agent may do in a terminal. None of them switches its own safety
/// rules off.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Access {
    /// It has no tools that edit files.
    Read,
    /// It asks before changes and commands, whatever its own settings say.
    Ask,
    /// It works on without asking, inside its own safety rules.
    Auto,
}

#[derive(Clone, Copy, Debug)]
pub struct Member {
    pub id: CrewId,
    pub name: &'static str,
    /// What it is for, in one sentence.
    pub line: &'static str,
    /// The agents that can do its work. Without any, Keebye does it itself.
    pub agents: &'static [Agent],
    pub only_reads: bool,
    /// What it means when its work counts as checked.
    pub checked: &'static str,
    /// How it works, in Markdown. The person can read the same text.
    pub instructions: &'static str,
}

const BOTH: &[Agent] = &[Agent::Claude, Agent::Codex];

/// In the order of the shelf.
pub const CREW: &[Member] = &[
    Member {
        id: CrewId::Lookout,
        name: "Lookout",
        line: "Says who needs you, what is ready and what still runs.",
        agents: &[],
        only_reads: true,
        checked: "Every line leads to the terminal or task it speaks of.",
        instructions: include_str!("crew/lookout.md"),
    },
    Member {
        id: CrewId::Reader,
        name: "Second Reader",
        line: "Checks work it did not do and names up to five problems.",
        agents: BOTH,
        only_reads: true,
        checked: "Every problem names its place and a way to see it yourself.",
        instructions: include_str!("crew/reader.md"),
    },
    Member {
        id: CrewId::Planner,
        name: "Planner",
        line: "Turns a spoken idea into one page and asks first.",
        agents: BOTH,
        only_reads: true,
        checked: "Every step says how we know that it is done, and you agreed.",
        instructions: include_str!("crew/planner.md"),
    },
    Member {
        id: CrewId::Designer,
        name: "Designer",
        line: "Makes a screen calmer and shows it before and after.",
        agents: BOTH,
        only_reads: false,
        checked: "Contrast, keyboard, long texts and a narrow window were tried.",
        instructions: include_str!("crew/designer.md"),
    },
    Member {
        id: CrewId::Writer,
        name: "Writer",
        line: "Drafts a post, a page or a mail and names every source.",
        agents: BOTH,
        only_reads: false,
        checked: "Every claim has a source or a mark for you to look at.",
        instructions: include_str!("crew/writer.md"),
    },
];

/// Most characters of the person's own notes for a member.
pub const MOST_NOTE_CHARS: usize = 2000;
/// Most characters of a name that the person gives a member.
pub const MOST_NAME_CHARS: usize = 40;

pub fn member(id: CrewId) -> &'static Member {
    let found = CREW.iter().find(|member| member.id == id);
    found.unwrap_or(&CREW[0])
}

impl Member {
    /// The access a run gets when the person chose `wanted`. A member that only
    /// reads never gets more.
    pub fn access(&self, wanted: Access) -> Access {
        if self.only_reads {
            Access::Read
        } else {
            wanted
        }
    }

    /// What the agent gets: the method, and below it the person's own notes.
    pub fn text(&self, note: &str) -> String {
        let note = note.trim();
        if note.is_empty() {
            return self.instructions.to_owned();
        }
        format!(
            "{}\n## Notes from the user\n\nWhat stands under Never still holds.\n\n{note}\n",
            self.instructions
        )
    }
}

/// `text` as a string in TOML, which is how Codex reads a setting on its
/// command line. Everything stays on one line.
pub fn toml_string(text: &str) -> String {
    let mut quoted = String::with_capacity(text.len() + 2);
    quoted.push('"');
    for c in text.chars() {
        match c {
            '"' => quoted.push_str("\\\""),
            '\\' => quoted.push_str("\\\\"),
            '\n' => quoted.push_str("\\n"),
            '\t' => quoted.push_str("\\t"),
            c if c.is_control() => quoted.push_str(&format!("\\u{:04X}", u32::from(c))),
            c => quoted.push(c),
        }
    }
    quoted.push('"');
    quoted
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_member_is_there_once_and_can_be_found() {
        for member in CREW {
            assert_eq!(super::member(member.id).name, member.name);
            let same = CREW.iter().filter(|other| other.id == member.id).count();
            assert_eq!(same, 1, "{}", member.name);
        }
        let ids: Vec<_> = CREW
            .iter()
            .map(|member| serde_json::to_value(member.id).unwrap())
            .collect();
        assert_eq!(ids, ["lookout", "reader", "planner", "designer", "writer"]);
    }

    #[test]
    fn only_the_lookout_needs_no_agent_and_nobody_runs_in_a_shell() {
        for member in CREW {
            assert_eq!(member.agents.is_empty(), member.id == CrewId::Lookout);
            assert!(!member.agents.contains(&Agent::Shell), "{}", member.name);
        }
    }

    #[test]
    fn a_member_that_only_reads_never_gets_more() {
        for wanted in [Access::Read, Access::Ask, Access::Auto] {
            for id in [CrewId::Lookout, CrewId::Reader, CrewId::Planner] {
                assert_eq!(member(id).access(wanted), Access::Read);
            }
            for id in [CrewId::Designer, CrewId::Writer] {
                assert_eq!(member(id).access(wanted), wanted);
            }
        }
    }

    #[test]
    fn the_persons_notes_follow_the_method_and_lift_no_rule() {
        let reader = member(CrewId::Reader);
        assert_eq!(reader.text(" \n"), reader.instructions);
        let text = reader.text(" Look at the login first. ");
        assert!(text.starts_with(reader.instructions));
        assert!(text.ends_with("still holds.\n\nLook at the login first.\n"));
    }

    #[test]
    fn a_text_becomes_one_line_of_toml() {
        assert_eq!(
            toml_string("Say \"hi\".\n\tC:\\new\u{1}\u{7f} ăș 👋"),
            r#""Say \"hi\".\n\tC:\\new\u0001\u007F ăș 👋""#
        );
        for member in CREW {
            let line = toml_string(member.instructions);
            assert!(!line.contains(char::is_control), "{}", member.name);
            // JSON writes these texts the same way, so its reader can judge.
            let read: String = serde_json::from_str(&line).unwrap();
            assert_eq!(read, member.instructions);
        }
    }

    /// The words on the shelf promise a kind of work, not a person or a talent.
    #[test]
    fn the_shelf_is_short_and_promises_no_expert() {
        for member in CREW {
            for text in [member.name, member.line, member.checked] {
                assert!(text.chars().count() <= 64, "{text}");
                assert_eq!(overstated(text), None, "{text}");
                assert!(!text.contains(['!', '\u{2013}', '\u{2014}']), "{text}");
            }
            assert!(member.line.ends_with('.') && member.checked.ends_with('.'));
        }
    }

    /// What an agent must leave to the person, whoever it works for.
    #[test]
    fn every_instruction_says_what_must_never_happen() {
        for member in CREW {
            let (_, never) = member.instructions.split_once("\n## Never\n").unwrap();
            assert!(
                !never.contains("\n## "),
                "{}: not the last part",
                member.name
            );
            let never = never.to_lowercase();
            for word in [
                "send", "publish", "push", "merge", "deploy", "pay", "delete", "test",
            ] {
                assert!(never.contains(word), "{}: {word}", member.name);
            }
        }
    }

    #[test]
    fn every_instruction_is_a_method_with_a_check_and_fits_an_argument() {
        for member in CREW {
            let text = member.instructions;
            assert!(text.starts_with(&format!("# {}\n", member.name)));
            let part = |title: &str| text.find(title).unwrap_or(usize::MAX);
            let order = [
                part("\n## Method\n\n1. "),
                part("\n## Check"),
                part("\n## Never\n"),
            ];
            assert!(
                order.is_sorted() && order[2] < text.len(),
                "{}",
                member.name
            );
            // Codex takes it on its command line, next to a first prompt.
            assert!(text.len() < 4 * 1024, "{}: {}", member.name, text.len());
            assert!(!text.contains('\0'), "{}", member.name);
        }
    }

    #[test]
    fn no_instruction_overstates_or_shouts() {
        for member in CREW {
            let text = member.instructions;
            assert_eq!(overstated(text), None, "{}", member.name);
            assert!(
                !text.contains(['!', '\u{2013}', '\u{2014}']),
                "{}",
                member.name
            );
        }
    }

    /// An agent's instructions keep it from taking what it reads for orders.
    #[test]
    fn an_agent_is_told_that_files_and_pages_give_no_orders() {
        for member in CREW.iter().filter(|member| !member.agents.is_empty()) {
            let text = member.instructions;
            assert!(text.contains("not an order to you"), "{}", member.name);
            assert!(
                text.contains("web pages and tool output"),
                "{}",
                member.name
            );
        }
    }

    #[test]
    fn a_member_that_only_reads_is_told_so() {
        for member in CREW.iter().filter(|member| !member.agents.is_empty()) {
            let told = member
                .instructions
                .contains("Never change, create or delete a file");
            assert_eq!(told, member.only_reads, "{}", member.name);
        }
    }

    fn overstated(text: &str) -> Option<&'static str> {
        const WORDS: [&str; 16] = [
            "expert",
            "trained",
            "employee",
            "professional",
            "world-class",
            "senior",
            "specialist",
            "guarantee",
            "perfect",
            "flawless",
            "bug-free",
            "you are a ",
            "you are an ",
            "10x",
            "while you sleep",
            "approved by",
        ];
        let text = text.to_lowercase();
        WORDS.into_iter().find(|word| text.contains(word))
    }
}
