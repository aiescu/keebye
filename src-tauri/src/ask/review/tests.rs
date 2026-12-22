use super::super::Host;
use super::*;
use keebye_core::ask::{Expiry, QuestionId, HOLD_LIMIT_MS};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};
use tokio::sync::oneshot::{error::TryRecvError, Receiver};

#[derive(Default)]
struct TestHost {
    epoch: AtomicU64,
}

impl Host for TestHost {
    fn enabled(&self) -> bool {
        true
    }
    fn question_epoch(&self) -> Option<u64> {
        Some(self.epoch.load(Ordering::SeqCst))
    }
    fn secure_input(&self) -> bool {
        false
    }
    fn show(&self, _: Option<&str>) {}
}

fn start() -> (Arc<TestHost>, Arc<Desk>, QuestionId, Receiver<Outcome>) {
    let host = Arc::new(TestHost::default());
    let desk = Desk::new(host.clone());
    let (id, reply) = desk.ask("How many?".into()).unwrap();
    assert!(desk.set_visible(id, true));
    assert!(desk.hold(id));
    (host, desk, id, reply)
}

fn source() -> Recognition {
    Recognition {
        engine: "canary",
        language: "ro".to_string(),
        translated: true,
    }
}

fn reject_save(_: Recognition, _: &str) {
    panic!("no unapproved history");
}

#[test]
fn translated_answer_waits_for_the_edited_reply_and_records_only_that_reply() {
    let (_, desk, id, mut reply) = start();
    assert!(desk.stage_review(id, "100", Some(source()), || true));
    desk.release(id);
    assert_eq!(reply.try_recv(), Err(TryRecvError::Empty));
    let draft = desk.review().unwrap();
    assert_eq!(draft.text, "100");
    assert_eq!(
        serde_json::to_value(&draft).unwrap(),
        serde_json::json!({"id":draft.id,"text":"100"})
    );
    assert!(desk.card().unwrap().review);
    assert!(!desk.set_visible(id, true));
    assert!(desk.waiting().is_none());
    assert!(!desk.hold(id));
    assert!(!desk.answer(id, "unreviewed"));
    assert!(!desk.stage_review(id, "200", None, || true));
    assert_eq!(desk.review().unwrap().id, draft.id);
    let mut saved = None;
    assert!(desk
        .resolve_review(&draft.id, Action::Send, Some(" 1000 "), |origin, text| {
            assert!(origin.translated);
            assert_eq!(origin.language, "ro");
            saved = Some(text.to_owned());
        })
        .unwrap());
    assert_eq!(reply.try_recv().unwrap(), Outcome::Answered("1000".into()));
    assert_eq!(saved.as_deref(), Some("1000"));
    assert!(desk.review().is_none());
    assert!(desk.pending().is_none());
    assert!(!desk
        .resolve_review(&draft.id, Action::Send, Some("twice"), reject_save)
        .unwrap());
}

#[test]
fn retry_keeps_question_but_requires_a_fresh_card_and_review_id() {
    let (_, desk, id, mut reply) = start();
    assert!(desk.stage_review(id, "first", None, || true));
    desk.release(id);
    let first = desk.review().unwrap().id;
    assert!(desk
        .resolve_review(&first, Action::Retry, None, reject_save)
        .unwrap());
    assert!(desk.review().is_none());
    assert!(desk.waiting().is_none());
    assert!(!desk.card().unwrap().review);
    assert!(desk.set_visible(id, true));
    assert_eq!(desk.waiting().unwrap().id, id);
    assert!(desk.hold(id));
    assert!(desk.stage_review(id, "second", None, || true));
    let second = desk.review().unwrap().id;
    assert_ne!(first, second);
    for action in [Action::Send, Action::Retry, Action::Dismiss] {
        assert!(!desk
            .resolve_review(&first, action, Some("stale"), reject_save)
            .unwrap());
    }
    assert_eq!(reply.try_recv(), Err(TryRecvError::Empty));
    assert!(desk
        .resolve_review(&second, Action::Send, Some("second"), reject_save)
        .unwrap());
    assert_eq!(
        reply.try_recv().unwrap(),
        Outcome::Answered("second".into())
    );
}

#[test]
fn stale_capture_expiry_access_loss_pause_and_disconnect_drop_translated_drafts() {
    for case in 0..6 {
        let (host, desk, id, mut reply) = start();
        assert!(!desk.stage_review(id, "stale", Some(source()), || false));
        assert!(desk.review().is_none());
        assert!(desk.stage_review(id, "unapproved", Some(source()), || true));
        let draft = desk.review().unwrap();
        desk.release(id);
        match case {
            0 => {
                assert_eq!(desk.time_out(id, HOLD_LIMIT_MS + 1), Expiry::Expired(()));
            }
            1 => {
                host.epoch.fetch_add(1, Ordering::SeqCst);
            }
            2 => {
                assert!(desk
                    .resolve_review(&draft.id, Action::Dismiss, None, reject_save)
                    .unwrap());
                assert_eq!(reply.try_recv().unwrap(), Outcome::Dismissed);
            }
            3 => {
                desk.cancel_review();
                assert_eq!(reply.try_recv().unwrap(), Outcome::TurnedOff);
            }
            4 => {
                assert!(desk.expire(id));
            }
            _ => {
                reply.close();
            }
        }
        assert!(!desk
            .resolve_review(&draft.id, Action::Send, Some("late"), reject_save)
            .unwrap());
        assert!(desk.review().is_none());
        assert!(desk.pending().is_none());
    }
}

#[test]
fn a_draft_can_be_sent_after_the_time_ran_out() {
    let (_, desk, id, mut reply) = start();
    assert!(desk.stage_review(id, "late", None, || true));
    // The recording is over. The question now waits for the review.
    desk.release(id);
    assert_eq!(desk.time_out(id, 0), Expiry::Held);
    assert_eq!(desk.time_out(id, HOLD_LIMIT_MS), Expiry::Held);
    let draft = desk.review().unwrap().id;
    assert!(desk
        .resolve_review(&draft, Action::Send, Some("late"), reject_save)
        .unwrap());
    assert_eq!(reply.try_recv().unwrap(), Outcome::Answered("late".into()));
}

#[test]
fn a_discarded_draft_lets_the_timeout_apply_again() {
    let (_, desk, id, _reply) = start();
    assert!(desk.stage_review(id, "wrong", None, || true));
    desk.release(id);
    let draft = desk.review().unwrap().id;
    assert!(desk
        .resolve_review(&draft, Action::Retry, None, reject_save)
        .unwrap());
    assert_eq!(desk.time_out(id, 0), Expiry::Expired(()));
}

#[test]
fn invalid_edits_do_not_consume_a_live_review() {
    let (_, desk, id, mut reply) = start();
    assert!(desk.stage_review(id, "first", None, || true));
    desk.release(id);
    let draft = desk.review().unwrap().id;
    let text = "ă".repeat(8192);
    for input in [None, Some(" \n "), Some("a\0b"), Some(&format!("{text}x"))] {
        assert!(desk
            .resolve_review(&draft, Action::Send, input, reject_save)
            .is_err());
        assert_eq!(reply.try_recv(), Err(TryRecvError::Empty));
    }
    assert!(desk
        .resolve_review(&draft, Action::Send, Some(&text), reject_save)
        .unwrap());
    assert_eq!(reply.try_recv().unwrap(), Outcome::Answered(text));
}

#[test]
fn suspension_without_a_review_leaves_normal_questions_unchanged() {
    let (_, desk, id, mut reply) = start();
    desk.cancel_review();
    assert!(desk.answer(id, "direct"));
    assert_eq!(
        reply.try_recv().unwrap(),
        Outcome::Answered("direct".into())
    );
}
