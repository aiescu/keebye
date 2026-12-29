//! How a chat stands after a turn, and what Keebye says about it. Every
//! problem has a way on: a button that leads there.

use serde::{Deserialize, Serialize};

use super::turn::{End, Moment};
use super::{plain, Action, Item, Log, Tone, Works};
use crate::excerpt::{first_line, shorten};
use crate::questions::{asks_in_chat, last_question, wants_questions};
use crate::run_state::clock;
use crate::task_limit::{explain, Limit, Next, Tries};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// Nothing happens, and nothing is new.
    #[default]
    Resting,
    Working,
    /// An answer that the person has not seen.
    Ready,
    /// It asks something, or it cannot go on without the person.
    Needs,
    /// At a usage limit.
    Limit,
}

/// How a chat stands, and the one line about it in a list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Standing {
    pub state: State,
    pub line: String,
}

/// Most characters of that line.
const MOST_LINE: usize = 120;

impl Standing {
    fn new(state: State, line: &str) -> Self {
        Self {
            state,
            line: shorten(line, MOST_LINE),
        }
    }

    /// What a chat says while it works: the step it is at.
    pub fn working(log: &Log) -> Self {
        let step = log.items().iter().rev().find_map(|item| match item {
            Item::Step { text, .. } => Some(text.as_str()),
            _ => None,
        });
        let writes = matches!(log.items().last(), Some(Item::Agent { done: false, .. }));
        let line = match step {
            _ if writes => "Writing",
            Some(step) if log.items().last().is_some_and(is_step) => step,
            _ => "Thinking",
        };
        Self::new(State::Working, line)
    }
}

fn is_step(item: &Item) -> bool {
    matches!(item, Item::Step { .. })
}

/// Who works in the chat, for the words about it.
#[derive(Clone, Copy, Debug)]
pub struct Who<'a> {
    pub works: Works,
    /// What the person calls the agent.
    pub name: &'a str,
    /// The other program is on this computer too.
    pub other: bool,
}

/// The turn is over. `next` says what happens at a limit, where the person
/// wants to wait for its reset.
pub fn after(log: &mut Log, end: &End, next: Option<Next>, who: Who, now: &Moment) -> Standing {
    if matches!(end, End::Limit(_)) {
        // One began to wait, or called it off.
        log.take_back_limit();
    }
    log.stops();
    let agent = who.works.label();
    let mut problem = |text: &str, action| log.note(Tone::Problem, text, action);
    match end {
        End::Answered => return answered(log, who),
        End::Limit(limit) => return at_limit(log, limit, next, who, now),
        End::SignedOut => {
            let line = format!("{agent} is signed out");
            problem(
                &format!("{agent} is signed out on this computer."),
                Some(Action::SignIn),
            );
            log.note(
                Tone::Info,
                "When you have signed in, try again.",
                Some(Action::Retry),
            );
            return Standing::new(State::Needs, &line);
        }
        End::Lost => problem(
            &format!("{agent} could not open this conversation again."),
            Some(Action::Retry),
        ),
        End::TooOld => {
            let line = format!("{agent} needs an update");
            let text = format!("This {agent} is too old for Keebye.");
            problem(&text, Some(Action::Update));
            let then = "When you have updated it, try again.";
            log.note(Tone::Info, then, Some(Action::Retry));
            return Standing::new(State::Needs, &line);
        }
        End::Failed(None) => problem(
            &format!("{agent} stopped before it finished."),
            Some(Action::Retry),
        ),
        End::Failed(Some(said)) => problem(
            &format!("{agent} stopped before it finished. It said: {said}"),
            Some(Action::Retry),
        ),
        End::NotStarted(why) => {
            problem(why, Some(Action::Retry));
            return Standing::new(State::Needs, "Could not start");
        }
        End::NoPro(why) => {
            problem(why, Some(Action::Pro));
            return Standing::new(State::Needs, "Needs Keebye Pro");
        }
    }
    Standing::new(State::Needs, "Did not finish")
}

fn answered(log: &mut Log, who: Who) -> Standing {
    let last = log.items().iter().rev().find_map(|item| match item {
        Item::Agent { text, .. } => Some(Some(text.clone())),
        Item::You { .. } => Some(None),
        _ => None,
    });
    let Some(answer) = last.flatten() else {
        let line = format!("{} finished without an answer.", who.name);
        log.note(Tone::Info, &line, Some(Action::Retry));
        return Standing::new(State::Ready, "Finished without an answer");
    };
    // "Shorter, please" is still about the questions of the message before it.
    let said = log.items().iter().rev().filter_map(|item| match item {
        Item::You { text, .. } => Some(text),
        _ => None,
    });
    let wanted = said.take(2).any(|text| wants_questions(text));
    if asks_in_chat(&answer, wanted) {
        let question = last_question(&answer);
        let line = question.as_deref().unwrap_or("Has a question");
        return Standing::new(State::Needs, line);
    }
    Standing::new(State::Ready, &plain(first_line(&answer)))
}

fn at_limit(log: &mut Log, limit: &Limit, next: Option<Next>, who: Who, now: &Moment) -> Standing {
    let agent = who.works.label();
    let at = |unix| clock(unix, now.unix, now.utc_offset);
    let reason = match next {
        Some(Next::GiveUp(reason)) => Some(reason),
        _ => None,
    };
    let mut text = explain(limit, reason, agent);
    let line = if let Some(Next::WaitUntil(until)) = next {
        let on = format!(" {} goes on {}.", who.name, at(until));
        text.push_str(&on);
        // The way to call it off.
        log.note(Tone::Info, &text, Some(Action::KeepGoing));
        format!("Goes on {}", at(until))
    } else {
        if let Some(reset) = limit.resets_at {
            text.push_str(&format!(" It resets {}.", at(reset)));
        }
        // Only where waiting would lead somewhere.
        let helps = || {
            matches!(
                Tries::default().next(limit, now.unix, false),
                Next::WaitUntil(_)
            )
        };
        let wait = (next.is_none() && helps()).then_some(Action::KeepGoing);
        log.note(Tone::Problem, &text, wait);
        format!("{agent} is at its usage limit")
    };
    if who.other {
        let other = who.works.other().label();
        let text = format!("{other} can go on with this chat on its own account.");
        log.note(Tone::Info, &text, Some(Action::OtherAgent));
    }
    Standing::new(State::Limit, &line)
}

/// The person pressed Stop.
pub fn stopped(log: &mut Log, name: &str) -> Standing {
    log.stops();
    log.note(Tone::Info, &format!("You stopped {name}."), None);
    Standing::new(State::Resting, "Stopped")
}

/// Why Keebye itself ended the work in a chat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cut {
    Closed,
    /// It closed while the chat was at a limit until its reset.
    ClosedWaiting,
    /// The person signed out, or their login ran out.
    SignedOut,
}

/// The work was cut off. Nothing starts again by itself.
pub fn interrupted(log: &mut Log, name: &str, cut: Cut) -> Standing {
    log.stops();
    let text = match cut {
        Cut::Closed => format!("Keebye closed while {name} was working."),
        Cut::ClosedWaiting => {
            format!("Keebye closed while {name} was waiting for the limit to reset.")
        }
        Cut::SignedOut => format!("{name} stopped because Keebye was signed out."),
    };
    log.note(Tone::Info, &text, Some(Action::Retry));
    let line = match cut {
        Cut::SignedOut => "Stopped when you were signed out",
        _ => "Stopped when Keebye closed",
    };
    Standing::new(State::Resting, line)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::autonomy::LimitKind;
    use crate::chat::{Icon, Progress};
    use crate::task_limit::Reason;

    const WHO: Who = Who {
        works: Works::Claude,
        name: "Kee",
        other: true,
    };

    /// 24 December 2026, 09:00 UTC.
    fn now() -> Moment {
        Moment {
            unix: 1_798_102_800,
            utc_offset: 2 * 3_600,
            iso: "2026-12-24T09:00:00Z".into(),
        }
    }

    #[test]
    fn a_list_of_questions_that_somebody_asked_for_is_an_answer() {
        let mut log = Log::default();
        log.you("What should I ask the landlord?", &now().iso);
        log.you("Shorter, please", &now().iso);
        let answer = "Ask the landlord this before you sign:\n\n- Who pays for repairs?\n- How long is the notice?\n- Are pets allowed?\n\nTake the answers in writing.";
        log.answer(answer, &now().iso);
        let stands = after(&mut log, &End::Answered, None, WHO, &now());
        assert_eq!(stands.state, State::Ready, "{stands:?}");
    }

    fn asked() -> Log {
        let mut log = Log::default();
        log.you("Please", &now().iso);
        log.think();
        log
    }

    /// The notes at the end, with their buttons.
    fn notes(log: &Log) -> Vec<(&str, Option<Action>)> {
        let note = |item| match item {
            &Item::Note {
                ref text, action, ..
            } => Some((text.as_str(), action)),
            _ => None,
        };
        log.items().iter().filter_map(note).collect()
    }

    fn standing(state: State, line: &str) -> Standing {
        Standing {
            state,
            line: line.into(),
        }
    }

    #[test]
    fn an_answer_is_ready_and_a_question_needs_the_person() {
        for (answer, stands) in [
            (
                "**Done.** The pill is calmer.\n\nI changed one file.",
                standing(State::Ready, "Done. The pill is calmer."),
            ),
            (
                "I found two pills.\n\nWhich one do you mean?",
                standing(State::Needs, "Which one do you mean?"),
            ),
        ] {
            let mut log = asked();
            log.answer(answer, &now().iso);
            assert_eq!(after(&mut log, &End::Answered, None, WHO, &now()), stands);
            assert!(notes(&log).is_empty());
        }
    }

    #[test]
    fn a_turn_without_words_says_so() {
        let mut log = asked();
        log.answer("From before", &now().iso);
        log.you("Again", &now().iso);
        let stands = after(&mut log, &End::Answered, None, WHO, &now());
        assert_eq!(stands.state, State::Ready);
        let note = ("Kee finished without an answer.", Some(Action::Retry));
        assert_eq!(notes(&log), [note]);
    }

    #[test]
    fn a_limit_offers_to_wait_or_the_other_agent() {
        let limit = Limit {
            kind: LimitKind::Account,
            resets_at: Some(now().unix + 3_600),
        };
        let mut log = asked();
        let stands = after(&mut log, &End::Limit(limit.clone()), None, WHO, &now());
        let line = "Claude Code is at its usage limit";
        assert_eq!(stands, standing(State::Limit, line));
        assert_eq!(
            notes(&log),
            [
                (
                    "Claude Code reached its usage limit. It resets at 12:00.",
                    Some(Action::KeepGoing)
                ),
                (
                    "Codex can go on with this chat on its own account.",
                    Some(Action::OtherAgent)
                ),
            ]
        );

        // The person had chosen to wait.
        let mut log = asked();
        let next = Some(Next::WaitUntil(now().unix + 3_660));
        let stands = after(&mut log, &End::Limit(limit.clone()), next, WHO, &now());
        assert_eq!(stands, standing(State::Limit, "Goes on at 12:01"));
        let text = "Claude Code reached its usage limit. Kee goes on at 12:01.";
        let other = "Codex can go on with this chat on its own account.";
        let waits = [
            (text, Some(Action::KeepGoing)),
            (other, Some(Action::OtherAgent)),
        ];
        assert_eq!(notes(&log), waits);
        // That can be called off for as long as it waits.
        for ends in [
            |log: &mut Log| stopped(log, "Kee"),
            |log: &mut Log| interrupted(log, "Kee", Cut::ClosedWaiting),
            |log: &mut Log| after(log, &End::NoPro("No.".into()), None, WHO, &now()),
        ] {
            let mut log = log.clone();
            ends(&mut log);
            assert_eq!(notes(&log)[0], (text, None));
        }

        // Waiting does not help, and there is no other agent.
        for next in [None, Some(Next::GiveUp(Reason::Spending))] {
            let mut log = asked();
            let alone = Who {
                other: false,
                ..WHO
            };
            let pay = Limit {
                kind: LimitKind::Pay,
                resets_at: None,
            };
            after(&mut log, &End::Limit(pay), next, alone, &now());
            let text = "Claude Code reached its spending limit. Waiting does not help.";
            assert_eq!(notes(&log), [(text, None)]);
        }
    }

    #[test]
    fn what_is_said_of_a_limit_takes_the_place_of_what_was_said_before() {
        let limit = End::Limit(Limit {
            kind: LimitKind::Account,
            resets_at: Some(now().unix + 3_600),
        });
        let waits = Some(Next::WaitUntil(now().unix + 3_660));
        let mut log = asked();
        after(&mut log, &limit, None, WHO, &now());
        let at_first = log.items().to_vec();
        after(&mut log, &limit, waits, WHO, &now());
        let said = notes(&log);
        assert!(said[0].0.ends_with("Kee goes on at 12:01."));
        assert_eq!(said.len(), 2);
        // Called off, nothing says any more that it goes on.
        log.take_changed();
        after(&mut log, &limit, None, WHO, &now());
        assert_eq!(log.items(), at_first);
        // The page replaces what has the same number.
        assert_eq!(log.take_changed(), at_first[1..]);

        // Once it went on, the wait is a part of what happened.
        after(&mut log, &limit, waits, WHO, &now());
        log.retire_actions();
        log.think();
        after(&mut log, &limit, None, WHO, &now());
        let said: Vec<_> = notes(&log).into_iter().map(|(text, _)| text).collect();
        assert_eq!(said.len(), 4);
        assert!(said[0].ends_with("Kee goes on at 12:01."));
    }

    #[test]
    fn every_problem_has_a_way_on() {
        for (end, line, first, actions) in [
            (
                End::SignedOut,
                "Claude Code is signed out",
                "Claude Code is signed out on this computer.",
                &[Action::SignIn, Action::Retry][..],
            ),
            (
                End::Lost,
                "Did not finish",
                "Claude Code could not open this conversation again.",
                &[Action::Retry],
            ),
            (
                End::NotStarted("The folder is gone.".into()),
                "Could not start",
                "The folder is gone.",
                &[Action::Retry],
            ),
            (
                End::NoPro("Kee is part of Keebye Pro.".into()),
                "Needs Keebye Pro",
                "Kee is part of Keebye Pro.",
                &[Action::Pro],
            ),
            (
                End::TooOld,
                "Claude Code needs an update",
                "This Claude Code is too old for Keebye.",
                &[Action::Update, Action::Retry],
            ),
            (
                End::Failed(None),
                "Did not finish",
                "Claude Code stopped before it finished.",
                &[Action::Retry],
            ),
            (
                End::Failed(Some("The service is busy.".into())),
                "Did not finish",
                "Claude Code stopped before it finished. It said: The service is busy.",
                &[Action::Retry],
            ),
        ] {
            let mut log = asked();
            let stands = after(&mut log, &end, None, WHO, &now());
            assert_eq!(stands, standing(State::Needs, line));
            assert_eq!(notes(&log)[0].0, first);
            let offered: Vec<_> = notes(&log).iter().filter_map(|note| note.1).collect();
            assert_eq!(offered, actions);
            // Nothing says any more that it thinks.
            assert!(!log.items().iter().any(is_step));
        }
    }

    #[test]
    fn a_turn_that_ended_early_rests() {
        let mut log = asked();
        assert_eq!(stopped(&mut log, "Kee").state, State::Resting);
        assert_eq!(notes(&log), [("You stopped Kee.", None)]);
        for (cut, text) in [
            (Cut::Closed, "Keebye closed while Kee was working."),
            (Cut::SignedOut, "Kee stopped because Keebye was signed out."),
        ] {
            let mut log = asked();
            assert_eq!(interrupted(&mut log, "Kee", cut).state, State::Resting);
            assert_eq!(notes(&log), [(text, Some(Action::Retry))]);
        }
    }

    #[test]
    fn a_working_chat_says_what_it_does() {
        let mut log = asked();
        assert_eq!(Standing::working(&log).line, "Thinking");
        log.step(
            None,
            Icon::Read,
            "Reading a.css".into(),
            None,
            Progress::Running,
        );
        assert_eq!(Standing::working(&log).line, "Reading a.css");
        log.answer_grows("I", &now().iso);
        assert_eq!(Standing::working(&log).line, "Writing");
        log.answer_ends();
        assert_eq!(
            Standing::working(&log),
            standing(State::Working, "Thinking")
        );
    }
}
