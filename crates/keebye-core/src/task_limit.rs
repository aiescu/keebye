//! A coding task at its account's usage limit, and the same prompt again.
//!
//! **Was it a limit** ([`Watch`]). Only the agent program's own error fields
//! count: Claude Code's `rate_limit_event` and a `result` with `is_error`,
//! Codex's `turn.failed`, and the last line of standard error when neither
//! came. What the agent writes and what a tool prints are never read, so a
//! task that is about usage limits cannot look like one. The runner asks only
//! after a turn has failed: a warning alone changes nothing.
//!
//! **What next** ([`Tries::next`], [`next_round`]). Wait until a time, or stop
//! and say why. The time is always passed in; nothing here has a clock.

use serde_json::Value;

use crate::autonomy::{limit_in, reset_in, LimitKind};

/// What a resumed conversation is told.
const CONTINUE: &str =
    "Continue the task from exactly where you left off. Do not redo finished steps.";
/// Before the task's text when there is no conversation to resume.
const AFRESH: &str = "An earlier run of this task stopped at a usage limit. Check first what is already done, do not redo finished steps, then finish the task.";

/// After the task's text when another agent takes it over.
const HANDOVER: &str = "Another coding agent worked on this task in the same folder until it reached its usage limit, so look at the current state first and do not redo finished steps.";

/// The limit that ended a turn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Limit {
    pub kind: LimitKind,
    /// Unix seconds, `None` when the program named no time.
    pub resets_at: Option<i64>,
}

/// What one turn's events say about the limit.
#[derive(Clone, Debug, Default)]
pub struct Watch {
    /// From `rate_limit_event`. It has the exact time.
    event: Option<Limit>,
    /// From the failed result. It says which kind of limit.
    error: Option<Limit>,
    failed: bool,
    /// The agent finished at least one step.
    pub progress: bool,
}

impl Watch {
    /// Look at one line of the program's event stream.
    pub fn observe(&mut self, event: &Value, now: i64, utc_offset: i32) {
        match event["type"].as_str() {
            Some("rate_limit_event") => self.event = rejected(&event["rate_limit_info"]),
            // At a limit the subtype still says "success".
            Some("result") if event["is_error"] == true => {
                self.fail(event["result"].as_str(), now, utc_offset);
            }
            Some("turn.failed") => {
                self.fail(event["error"]["message"].as_str(), now, utc_offset);
            }
            Some("user") => {
                self.progress |= event["message"]["content"]
                    .as_array()
                    .is_some_and(|items| items.iter().any(|item| item["type"] == "tool_result"));
            }
            Some("item.completed") => {
                self.progress |= matches!(
                    event["item"]["type"].as_str(),
                    Some("command_execution" | "file_change" | "mcp_tool_call" | "web_search")
                );
            }
            _ => {}
        }
    }

    fn fail(&mut self, message: Option<&str>, now: i64, utc_offset: i32) {
        self.failed = true;
        self.error = message.and_then(|message| from_message(message, now, utc_offset));
    }

    /// The limit behind a failed turn. `complaint` is the last line of the
    /// program's standard error.
    pub fn limit(&self, complaint: &str, now: i64, utc_offset: i32) -> Option<Limit> {
        let error = match &self.error {
            None if !self.failed => from_message(complaint, now, utc_offset),
            error => error.clone(),
        };
        let (Some(event), Some(error)) = (&self.event, &error) else {
            return error.or_else(|| self.event.clone());
        };
        let kind = if event.kind == LimitKind::Pay {
            LimitKind::Pay
        } else {
            error.kind
        };
        Some(Limit {
            kind,
            resets_at: event.resets_at.or(error.resets_at),
        })
    }
}

/// `rate_limit_info` when the request was refused.
fn rejected(info: &Value) -> Option<Limit> {
    (info["status"] == "rejected").then(|| Limit {
        // The included usage is spent and only bought credits would help.
        kind: if info["errorCode"] == "credits_required" {
            LimitKind::Pay
        } else {
            LimitKind::Account
        },
        resets_at: unix_seconds(&info["resetsAt"]),
    })
}

fn from_message(message: &str, now: i64, utc_offset: i32) -> Option<Limit> {
    // Codex may pass on the service's answer as JSON.
    let answer: Value = serde_json::from_str(message).unwrap_or_default();
    let error = &answer["error"];
    let text = error["message"].as_str().unwrap_or(message);
    let kind = limit_in(text)
        .or_else(|| (error["type"] == "usage_limit_reached").then_some(LimitKind::Account))?;
    let resets_at = unix_seconds(&error["resets_at"])
        .or_else(|| Some(now.saturating_add(error["resets_in_seconds"].as_i64()?)))
        .or_else(|| reset_in(text, now, utc_offset));
    Some(Limit { kind, resets_at })
}

/// A Unix time in seconds. A value too large for that is in milliseconds.
fn unix_seconds(value: &Value) -> Option<i64> {
    let number = value.as_i64().or_else(|| Some(value.as_f64()? as i64))?;
    match number {
        ..=0 => None,
        100_000_000_000.. => Some(number / 1000),
        seconds => Some(seconds),
    }
}

const MINUTE: i64 = 60;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;
/// After the reset, in case the service's clock is a little behind.
const GRACE: i64 = MINUTE;
/// Longer than the longest usage window, a week.
const LONGEST_DAYS: i64 = 8;
/// Continuations for one task. A day has about five usage windows.
const MOST: u32 = 20;
/// Limits in a row with nothing done between them, when the reset was known.
const STUCK: u32 = 3;
/// The same without a known reset. That outlasts a five-hour window.
const STUCK_UNKNOWN: u32 = 12;
/// A five-hour window or a night fits in, the rest of a week does not.
const LONGEST_AWAKE: i64 = 12 * HOUR;

/// Whether the computer stays awake at `now` for work that goes on by itself
/// at `next`, in a task or in a terminal. Both are Unix seconds. Before a
/// longer wait it may sleep, and the work goes on once somebody wakes it.
pub fn stays_awake(now: i64, next: i64) -> bool {
    next.saturating_sub(now) <= LONGEST_AWAKE
}

/// How often a task was continued since the person last had a hand in it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tries {
    continued: u32,
    /// Limits in a row with no finished step between them.
    stuck: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    /// Continue at this time, in Unix seconds.
    WaitUntil(i64),
    GiveUp(Reason),
}

/// Why Keebye does not wait.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    /// Only money lifts this limit.
    Spending,
    /// One model's limit, without a time.
    Model,
    TooFar,
    Stuck,
    TooOften,
}

impl Tries {
    /// The turn ended at `limit`. `progress`: a step was finished in it.
    pub fn next(&mut self, limit: &Limit, now: i64, progress: bool) -> Next {
        self.stuck = if progress { 1 } else { self.stuck + 1 };
        let most = if limit.resets_at.is_some() {
            STUCK
        } else {
            STUCK_UNKNOWN
        };
        let until = match (limit.kind, limit.resets_at) {
            (LimitKind::Pay, _) => return Next::GiveUp(Reason::Spending),
            (LimitKind::Model, None) => return Next::GiveUp(Reason::Model),
            (_, Some(at)) if at > now.saturating_add(LONGEST_DAYS * DAY) => {
                return Next::GiveUp(Reason::TooFar)
            }
            (_, Some(at)) => at.max(now) + GRACE,
            (_, None) if self.stuck == 1 => now + 30 * MINUTE,
            (_, None) => now + HOUR,
        };
        if self.stuck >= most {
            return Next::GiveUp(Reason::Stuck);
        }
        if self.continued >= MOST {
            return Next::GiveUp(Reason::TooOften);
        }
        self.continued += 1;
        Next::WaitUntil(until)
    }

    /// A whole turn was finished, so the next limit is the first in a row.
    pub fn finished(&mut self) {
        self.stuck = 0;
    }
}

/// What the task says when it stops at `limit`. The page adds a known reset
/// in local time.
pub fn explain(limit: &Limit, reason: Option<Reason>, agent: &str) -> String {
    let mut what = match limit.kind {
        LimitKind::Account => format!("{agent} reached its usage limit."),
        LimitKind::Model => format!("{agent} reached the limit of the model it uses."),
        LimitKind::Pay => {
            return format!("{agent} reached its spending limit. Waiting does not help.")
        }
    };
    if limit.resets_at.is_none() {
        what.push_str(" It did not say when the limit resets.");
    }
    match reason {
        None | Some(Reason::Spending | Reason::Model) => what,
        Some(Reason::TooFar) => {
            format!("{what} Keebye does not wait longer than {LONGEST_DAYS} days.")
        }
        Some(Reason::Stuck) => {
            format!("{what} Keebye stopped trying because the limit did not lift.")
        }
        Some(Reason::TooOften) => {
            format!("{what} Keebye stopped after continuing this task {MOST} times.")
        }
    }
}

/// What to send after a limit. `task` is what the stopped turn was asked.
pub fn resume_prompt(task: &str, same_conversation: bool) -> String {
    if same_conversation {
        CONTINUE.into()
    } else {
        format!("{AFRESH}\n\n{task}")
    }
}

/// The text of a new draft for the other agent, which knows nothing of the
/// conversation so far.
pub fn handover(task: &str) -> String {
    if task.ends_with(HANDOVER) {
        return task.into();
    }
    format!("{task}\n\n{HANDOVER}")
}

/// How often a prompt can be sent.
pub const ROUNDS: [u32; 5] = [1, 2, 3, 5, 10];

/// The round after `round`, or `None` when the task is over: all rounds are
/// done, the agent asks something, or there is no conversation to go on with.
pub fn next_round(round: u32, rounds: u32, asks: bool, conversation: bool) -> Option<u32> {
    (round < rounds && !asks && conversation).then_some(round + 1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// 22 December 2026, 22:00 UTC.
    const NOW: i64 = 1_797_976_800;

    fn limit(kind: LimitKind, resets_at: Option<i64>) -> Limit {
        Limit { kind, resets_at }
    }

    /// The limit a failed turn with these events ended at.
    fn read(events: &[Value], complaint: &str) -> Option<Limit> {
        let mut watch = Watch::default();
        for event in events {
            watch.observe(event, NOW, 0);
        }
        watch.limit(complaint, NOW, 0)
    }

    fn refused(resets_at: Value) -> Value {
        json!({"type": "rate_limit_event",
            "rate_limit_info": {"status": "rejected", "resetsAt": resets_at}})
    }

    fn claude_error(text: &str) -> Value {
        json!({"type": "result", "subtype": "success", "is_error": true, "result": text})
    }

    fn codex_error(message: &str) -> Value {
        json!({"type": "turn.failed", "error": {"message": message}})
    }

    #[test]
    fn a_claude_limit_takes_its_time_from_the_event() {
        let text = "You've hit your limit · resets in 2h";
        let at = NOW + 3 * HOUR;
        let known = Some(limit(LimitKind::Account, Some(at)));
        assert_eq!(read(&[refused(json!(at)), claude_error(text)], ""), known);
        // Milliseconds, a fraction, and a text Keebye does not know.
        assert_eq!(read(&[refused(json!(at * 1000))], ""), known);
        assert_eq!(read(&[refused(json!(at as f64 + 0.5))], ""), known);
        assert_eq!(
            read(&[refused(json!(at)), claude_error("Something new")], ""),
            known
        );
        // No event, or one without a usable time: the text has it.
        let read_from_text = Some(limit(LimitKind::Account, Some(NOW + 2 * HOUR)));
        assert_eq!(read(&[claude_error(text)], ""), read_from_text);
        for nothing in [json!(null), json!(0), json!(-5), json!("soon")] {
            assert_eq!(
                read(&[refused(nothing), claude_error(text)], ""),
                read_from_text
            );
        }
    }

    #[test]
    fn a_handover_adds_one_sentence_once() {
        let text = handover("Fix the label.");
        assert_eq!(text, format!("Fix the label.\n\n{HANDOVER}"));
        assert_eq!(HANDOVER.matches('.').count(), 1);
        assert_eq!(handover(&text), text);
    }

    #[test]
    fn a_warning_or_a_limit_that_lifted_is_no_limit() {
        let warning = json!({"type": "rate_limit_event",
            "rate_limit_info": {"status": "allowed_warning", "resetsAt": NOW, "utilization": 0.9}});
        let allowed = json!({"type": "rate_limit_event", "rate_limit_info": {"status": "allowed"}});
        let other = claude_error("API Error: 500 Internal server error");
        assert_eq!(read(&[warning, other.clone()], ""), None);
        assert_eq!(read(&[refused(json!(NOW)), allowed, other], ""), None);
        assert_eq!(read(&[], ""), None);
    }

    #[test]
    fn a_codex_limit_is_read_from_the_failed_turn() {
        assert_eq!(
            read(
                &[codex_error(
                    "You’ve hit your usage limit. Try again at 11:30 PM."
                )],
                ""
            ),
            Some(limit(LimitKind::Account, Some(NOW + 90 * MINUTE)))
        );
        assert_eq!(
            read(&[codex_error("You've hit your usage limit.")], ""),
            Some(limit(LimitKind::Account, None))
        );
        // Later on the same day Codex leaves out the day.
        let late = codex_error("You've hit your usage limit. Try again at 9:00 PM.");
        assert_eq!(
            read(&[late], ""),
            Some(limit(LimitKind::Account, Some(NOW + 23 * HOUR)))
        );
        // The service's own answer, passed on.
        for (field, value) in [("resets_at", NOW + HOUR), ("resets_in_seconds", HOUR)] {
            let mut answer = json!({"error": {"type": "usage_limit_reached",
                "message": "The usage limit has been reached"}});
            answer["error"][field] = json!(value);
            assert_eq!(
                read(&[codex_error(&answer.to_string())], ""),
                Some(limit(LimitKind::Account, Some(NOW + HOUR))),
                "{field}"
            );
        }
        assert_eq!(
            read(&[codex_error("stream disconnected before completion")], ""),
            None
        );
    }

    #[test]
    fn spending_and_model_limits_are_told_apart() {
        let credits = json!({"type": "rate_limit_event", "rate_limit_info":
            {"status": "rejected", "errorCode": "credits_required"}});
        let text = claude_error("You've hit your limit · resets in 2h");
        assert_eq!(
            read(&[credits, text], "").map(|limit| limit.kind),
            Some(LimitKind::Pay)
        );
        assert_eq!(
            read(&[claude_error("You've hit your monthly spend limit.")], "").map(|l| l.kind),
            Some(LimitKind::Pay)
        );
        let model = claude_error("You've hit your Opus limit");
        assert_eq!(
            read(&[refused(json!(NOW + HOUR)), model], ""),
            Some(limit(LimitKind::Model, Some(NOW + HOUR)))
        );
    }

    #[test]
    fn standard_error_counts_only_when_no_result_came() {
        let complaint = "ERROR: You've hit your usage limit. Try again in 1h";
        assert_eq!(
            read(&[], complaint),
            Some(limit(LimitKind::Account, Some(NOW + HOUR)))
        );
        assert_eq!(read(&[codex_error("Not logged in")], complaint), None);
    }

    #[test]
    fn what_the_agent_writes_or_a_tool_prints_is_never_a_limit() {
        let words = "You've hit your usage limit · resets 3pm";
        let events = [
            json!({"type": "assistant", "message": {"content": [{"type": "text", "text": words}]}}),
            json!({"type": "user", "message": {"content":
                [{"type": "tool_result", "is_error": true, "content": words}]}}),
            json!({"type": "item.completed", "item": {"type": "agent_message", "text": words}}),
            json!({"type": "item.completed", "item":
                {"type": "command_execution", "exit_code": 1, "aggregated_output": words}}),
            json!({"type": "result", "subtype": "success", "is_error": false, "result": words}),
            json!({"type": "error", "message": words}),
        ];
        for event in &events {
            assert_eq!(read(std::slice::from_ref(event), ""), None, "{event}");
        }
        assert_eq!(read(&events, ""), None);
    }

    #[test]
    fn odd_events_are_ignored() {
        for event in [
            json!(null),
            json!([]),
            json!("rate_limit_event"),
            json!({"type": "rate_limit_event"}),
            json!({"type": "rate_limit_event", "rate_limit_info": "rejected"}),
            json!({"type": "result", "is_error": "true", "result": "Usage limit reached"}),
            json!({"type": "result", "is_error": true}),
            json!({"type": "turn.failed", "error": null}),
            json!({"type": "user", "message": {"content": "tool_result"}}),
        ] {
            assert_eq!(read(std::slice::from_ref(&event), ""), None, "{event}");
        }
    }

    #[test]
    fn a_finished_tool_step_is_progress_and_talking_is_not() {
        let progress = |event: Value| {
            let mut watch = Watch::default();
            watch.observe(&event, NOW, 0);
            watch.progress
        };
        assert!(progress(
            json!({"type": "user", "message": {"content": [{"type": "tool_result"}]}})
        ));
        assert!(progress(
            json!({"type": "item.completed", "item": {"type": "file_change"}})
        ));
        assert!(!progress(
            json!({"type": "item.started", "item": {"type": "command_execution"}})
        ));
        assert!(!progress(
            json!({"type": "item.completed", "item": {"type": "agent_message"}})
        ));
        assert!(!progress(
            json!({"type": "assistant", "message": {"content": [{"type": "tool_use"}]}})
        ));
    }

    #[test]
    fn it_continues_one_minute_after_a_known_reset() {
        let next = |at| Tries::default().next(&limit(LimitKind::Account, Some(at)), NOW, false);
        assert_eq!(next(NOW + HOUR), Next::WaitUntil(NOW + HOUR + 60));
        // Passed while the computer slept.
        assert_eq!(next(NOW - DAY), Next::WaitUntil(NOW + 60));
        // A week is waited for, a wrong number is not.
        assert_eq!(next(NOW + 7 * DAY), Next::WaitUntil(NOW + 7 * DAY + 60));
        assert_eq!(next(NOW + 9 * DAY), Next::GiveUp(Reason::TooFar));
        assert_eq!(next(i64::MAX), Next::GiveUp(Reason::TooFar));
    }

    #[test]
    fn the_computer_stays_awake_for_twelve_hours_at_most() {
        for (wait, awake) in [
            (-DAY, true),
            (0, true),
            (5 * HOUR + MINUTE, true),
            (12 * HOUR, true),
            (12 * HOUR + 1, false),
            (7 * DAY, false),
        ] {
            assert_eq!(stays_awake(NOW, NOW + wait), awake, "{wait}");
        }
        assert!(!stays_awake(i64::MIN, i64::MAX));
    }

    #[test]
    fn it_stops_at_the_third_known_limit_in_a_row() {
        let known = limit(LimitKind::Account, Some(NOW));
        let mut tries = Tries::default();
        assert!(matches!(tries.next(&known, NOW, false), Next::WaitUntil(_)));
        assert!(matches!(tries.next(&known, NOW, false), Next::WaitUntil(_)));
        let mut worked = tries;
        assert_eq!(tries.next(&known, NOW, false), Next::GiveUp(Reason::Stuck));
        // A finished step, or a finished turn, starts the count again.
        assert!(matches!(worked.next(&known, NOW, true), Next::WaitUntil(_)));
        assert!(matches!(
            worked.next(&known, NOW, false),
            Next::WaitUntil(_)
        ));
        worked.finished();
        for _ in 0..2 {
            assert!(matches!(
                worked.next(&known, NOW, false),
                Next::WaitUntil(_)
            ));
        }
        assert_eq!(worked.next(&known, NOW, false), Next::GiveUp(Reason::Stuck));
    }

    #[test]
    fn without_a_time_it_looks_again_after_half_an_hour_then_every_hour() {
        let unknown = limit(LimitKind::Account, None);
        let mut tries = Tries::default();
        let mut now = NOW;
        assert_eq!(
            tries.next(&unknown, now, false),
            Next::WaitUntil(now + 30 * MINUTE)
        );
        for _ in 0..10 {
            now += HOUR;
            assert_eq!(
                tries.next(&unknown, now, false),
                Next::WaitUntil(now + HOUR)
            );
        }
        assert!(now - NOW > 5 * HOUR);
        assert_eq!(
            tries.next(&unknown, now, false),
            Next::GiveUp(Reason::Stuck)
        );
    }

    #[test]
    fn a_task_is_continued_twenty_times_at_most() {
        let known = limit(LimitKind::Account, Some(NOW));
        let mut tries = Tries::default();
        for _ in 0..20 {
            assert!(matches!(tries.next(&known, NOW, true), Next::WaitUntil(_)));
        }
        assert_eq!(
            tries.next(&known, NOW, true),
            Next::GiveUp(Reason::TooOften)
        );
    }

    #[test]
    fn money_is_never_waited_for_and_a_model_only_with_a_time() {
        let next = |kind, at| Tries::default().next(&limit(kind, at), NOW, true);
        let later = Some(NOW + HOUR);
        assert_eq!(next(LimitKind::Pay, later), Next::GiveUp(Reason::Spending));
        assert_eq!(next(LimitKind::Model, None), Next::GiveUp(Reason::Model));
        assert_eq!(
            next(LimitKind::Model, later),
            Next::WaitUntil(NOW + HOUR + 60)
        );
    }

    #[test]
    fn the_task_names_the_agent_and_why_it_stopped() {
        let unknown = limit(LimitKind::Account, None);
        assert_eq!(
            explain(&unknown, None, "Codex"),
            "Codex reached its usage limit. It did not say when the limit resets."
        );
        let account = limit(LimitKind::Account, Some(NOW));
        assert_eq!(
            explain(&account, None, "Codex"),
            "Codex reached its usage limit."
        );
        assert_eq!(
            explain(&account, Some(Reason::TooOften), "Codex"),
            "Codex reached its usage limit. Keebye stopped after continuing this task 20 times."
        );
        let pay = limit(LimitKind::Pay, None);
        assert_eq!(
            explain(&pay, Some(Reason::Spending), "Claude Code"),
            explain(&pay, None, "Claude Code")
        );
    }

    #[test]
    fn without_a_conversation_the_task_is_sent_again_with_a_note() {
        assert_eq!(resume_prompt("Fix the form", true), CONTINUE);
        let afresh = resume_prompt("Fix the form", false);
        assert!(afresh.starts_with(AFRESH) && afresh.ends_with("\n\nFix the form"));
    }

    #[test]
    fn rounds_end_on_the_last_one_a_question_or_a_lost_conversation() {
        assert_eq!(next_round(1, 5, false, true), Some(2));
        assert_eq!(next_round(5, 5, false, true), None);
        assert_eq!(next_round(1, 1, false, true), None);
        assert_eq!(next_round(2, 5, true, true), None);
        assert_eq!(next_round(2, 5, false, false), None);
    }
}
