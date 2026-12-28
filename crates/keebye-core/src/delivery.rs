//! What became of a prompt on its way into a terminal.
//!
//! Nobody can see whether an agent acts on what it is given. So a prompt is
//! never called more than "written", and one that may have arrived is never
//! sent a second time without the person.

use serde::Serialize;

/// What the terminal made of one text or key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// All of it went in.
    Written,
    /// Nothing went in, and nothing will.
    Unsent,
    /// Keebye kept it back at the last moment, before anything went in.
    HeldBack,
    /// Some of it may have gone in, or all of it without its Return.
    Uncertain,
}

/// How far a prompt has come.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Delivery {
    /// The program cannot take it yet.
    Waiting,
    /// On its way into the terminal.
    Queued,
    Written,
    /// It may have arrived. Only the person can tell, from the screen.
    Uncertain,
    /// It has not arrived.
    Unsent,
}

impl Delivery {
    /// After the last part of the prompt had this outcome. `in_line` says that
    /// its text already stood in the input line, so only the Return is missing.
    pub fn after(outcome: Outcome, in_line: bool) -> Self {
        match outcome {
            Outcome::Written => Self::Written,
            Outcome::Unsent | Outcome::HeldBack if !in_line => Self::Unsent,
            Outcome::Unsent | Outcome::HeldBack | Outcome::Uncertain => Self::Uncertain,
        }
    }

    /// Nothing more will be done for it: the program ended, or it never said a
    /// word about the prompt.
    pub fn given_up(self, in_line: bool) -> Self {
        match self {
            Self::Waiting if !in_line => Self::Unsent,
            Self::Waiting | Self::Queued => Self::Uncertain,
            known => known,
        }
    }

    /// The person has to look at it: it is kept until they send or discard it.
    pub fn needs_review(self) -> bool {
        matches!(self, Self::Uncertain | Self::Unsent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_prompt_that_went_in_whole_counts_as_written() {
        for (outcome, in_line, delivery) in [
            (Outcome::Written, false, Delivery::Written),
            (Outcome::Written, true, Delivery::Written),
            (Outcome::Unsent, false, Delivery::Unsent),
            // The text stands there without its Return.
            (Outcome::Unsent, true, Delivery::Uncertain),
            (Outcome::HeldBack, false, Delivery::Unsent),
            (Outcome::HeldBack, true, Delivery::Uncertain),
            (Outcome::Uncertain, false, Delivery::Uncertain),
            (Outcome::Uncertain, true, Delivery::Uncertain),
        ] {
            assert_eq!(Delivery::after(outcome, in_line), delivery);
            assert_eq!(delivery.needs_review(), outcome != Outcome::Written);
        }
    }

    #[test]
    fn a_program_that_ends_leaves_no_prompt_undecided() {
        assert_eq!(Delivery::Waiting.given_up(false), Delivery::Unsent);
        assert_eq!(Delivery::Waiting.given_up(true), Delivery::Uncertain);
        for in_line in [false, true] {
            assert_eq!(Delivery::Queued.given_up(in_line), Delivery::Uncertain);
            for known in [Delivery::Written, Delivery::Uncertain, Delivery::Unsent] {
                assert_eq!(known.given_up(in_line), known);
            }
        }
    }

    #[test]
    fn the_page_reads_each_state_by_its_name() {
        let names = [
            (Delivery::Waiting, "waiting"),
            (Delivery::Queued, "queued"),
            (Delivery::Written, "written"),
            (Delivery::Uncertain, "uncertain"),
            (Delivery::Unsent, "unsent"),
        ];
        for (delivery, name) in names {
            assert_eq!(serde_json::to_value(delivery).unwrap(), name);
        }
    }
}
