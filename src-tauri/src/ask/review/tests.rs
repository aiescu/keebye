use super::super::Host;
use super::*;
use keebye_core::ask::{Expiry, QuestionId, HOLD_LIMIT_MS, MIN_SHOWN_MS};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, Mutex,
};
use tokio::sync::oneshot::{error::TryRecvError, Receiver};

#[derive(Default)]
struct TestHost {
    epoch: AtomicU64,
    /// The words of every reply whose question ended first, whether they
    /// count as a translation, and what the user was told.
    unsent: Mutex<Vec<(String, bool, &'static str)>>,
    /// Whether the next dictation goes to the question, as last told.
    takes: Mutex<bool>,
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
    fn takes_dictation(&self, takes: bool) {
        *self.takes.lock().unwrap() = takes;
    }
    fn unsent(&self, review: Review) {
        self.unsent.lock().unwrap().push(kept(review));
    }
}

/// What reaches history when it is on, as the app would save it.
fn kept(review: Review) -> (String, bool, &'static str) {
    let mut saved = None;
    let told = review.orphaned(true, |source, text| {
        saved = Some((text.to_owned(), source.translated));
        true
    });
    let (text, translated) = saved.expect("the words are gone");
    (text, translated, told)
}

const SAVED: &str = "That question is no longer waiting. Your answer was saved to history.";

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

/// The same recording without a translation.
fn spoken() -> Recognition {
    Recognition {
        translated: false,
        ..source()
    }
}

fn translated(text: &str) -> Draft {
    Draft::needed(text, true, Start::Whole).unwrap()
}

/// Said in the user's own words, after a start that waited for its microphone.
fn in_doubt(text: &str) -> Draft {
    Draft::needed(text, false, Start::InDoubt).unwrap()
}

fn reject_save(_: Recognition, _: &str) {
    panic!("no unapproved history");
}

#[test]
fn translated_answer_waits_for_the_edited_reply_and_records_only_that_reply() {
    let (_, desk, id, mut reply) = start();
    assert!(desk
        .stage_review(id, translated("100"), Some(source()), || true)
        .is_ok());
    desk.release(id);
    assert_eq!(reply.try_recv(), Err(TryRecvError::Empty));
    let draft = desk.review().unwrap();
    assert_eq!(draft.text, "100");
    assert_eq!(
        serde_json::to_value(&draft).unwrap(),
        serde_json::json!({
            "id": draft.id,
            "text": "100",
            "translated": true,
            "start_in_doubt": false,
        })
    );
    assert!(desk.card().unwrap().review);
    assert!(!desk.set_visible(id, true));
    assert!(desk.waiting().is_none());
    assert!(!desk.hold(id));
    assert!(!desk.answer(id, "unreviewed"));
    assert!(desk
        .stage_review(id, translated("200"), None, || true)
        .is_err());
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
fn only_a_whole_reply_in_the_users_own_words_goes_out_without_approval() {
    assert!(Draft::needed("yes", false, Start::Whole).is_none());
    let english = "Review your English reply in Keebye";
    for (translated, start, confirmation) in [
        (true, Start::Whole, english),
        (true, Start::Waited, english),
        (true, Start::InDoubt, english),
        (false, Start::InDoubt, "Review your reply in Keebye"),
        // Nothing seems to be missing, so this must not sound as if it were.
        (
            false,
            Start::Waited,
            "Check your reply in Keebye before it is sent",
        ),
    ] {
        let case = format!("{translated}, {start:?}");
        let draft = Draft::needed("yes", translated, start).expect(&case);
        assert_eq!(draft.text, "yes");
        assert_eq!(draft.translated, translated, "{case}");
        assert_eq!(draft.start_in_doubt, start == Start::InDoubt, "{case}");
        assert_eq!(draft.confirmation(), confirmation, "{case}");
    }
}

#[test]
fn a_reply_whose_question_ended_before_it_was_heard_keeps_its_words() {
    let ends: [fn(&Desk, QuestionId); 3] = [
        |desk, id| assert!(desk.expire(id)),
        |desk, id| assert!(desk.time_out(id, HOLD_LIMIT_MS + 1) == Expiry::Expired(())),
        |desk, _| assert!(desk.dismiss()),
    ];
    for end in ends {
        let (host, desk, id, _reply) = start();
        end(&desk, id);
        let lost = desk
            .stage_review(id, in_doubt("Do not approve."), Some(spoken()), || true)
            .expect_err("nothing to review");
        assert_eq!(kept(lost), ("Do not approve.".into(), false, SAVED));
        assert!(desk.review().is_none());
        // The desk had no draft to hand back when the question ended.
        assert!(host.unsent.lock().unwrap().is_empty());
    }
}

#[test]
fn with_history_off_an_unsent_reply_is_not_saved_and_not_called_saved() {
    let not_sent = "That question is no longer waiting. Your answer was not sent.";
    for (history, now) in [(None, true), (Some(spoken()), false), (None, false)] {
        let (_, desk, id, _reply) = start();
        assert!(desk.expire(id));
        let lost = desk
            .stage_review(id, in_doubt("private"), history, || true)
            .unwrap_err();
        assert_eq!(
            lost.orphaned(now, |_, _| panic!("history is off")),
            not_sent
        );
    }
}

#[test]
fn a_reply_that_may_lack_its_first_words_is_sent_only_after_approval() {
    let (_, desk, id, mut reply) = start();
    assert!(desk
        .stage_review(id, in_doubt("Approve."), Some(spoken()), || true)
        .is_ok());
    desk.release(id);
    // The question stays open. A second recording goes to the cursor.
    assert_eq!(reply.try_recv(), Err(TryRecvError::Empty));
    assert_eq!(desk.pending(), Some(id));
    assert!(desk.card().unwrap().review);
    assert!(!desk.set_visible(id, true));
    assert!(desk.waiting().is_none());
    assert!(!desk.hold(id));
    assert!(!desk.answer(id, "Approve."));
    assert!(desk
        .stage_review(id, in_doubt("Approve."), None, || true)
        .is_err());
    let draft = desk.review().unwrap();
    assert_eq!(
        serde_json::to_value(&draft).unwrap(),
        serde_json::json!({
            "id": draft.id,
            "text": "Approve.",
            "translated": false,
            "start_in_doubt": true,
        })
    );
    assert_eq!(reply.try_recv(), Err(TryRecvError::Empty));

    let mut saved = None;
    assert!(desk
        .resolve_review(
            &draft.id,
            Action::Send,
            Some("Do not approve."),
            |origin, text| {
                assert!(!origin.translated, "history must not call it a translation");
                saved = Some(text.to_owned());
            }
        )
        .unwrap());
    assert_eq!(
        reply.try_recv().unwrap(),
        Outcome::Answered("Do not approve.".into())
    );
    assert_eq!(saved.as_deref(), Some("Do not approve."));
}

#[test]
fn a_draft_never_reaches_the_question_that_comes_after_its_own() {
    let (_, desk, id, _reply) = start();
    assert!(desk
        .stage_review(id, in_doubt("Approve."), Some(source()), || true)
        .is_ok());
    desk.release(id);
    let old = desk.review().unwrap();
    // The agent hangs up and asks something else at once.
    assert!(desk.expire(id));
    let (next, mut reply) = desk.ask("Delete everything?".into()).unwrap();
    assert!(desk.review().is_none());
    assert!(!desk.card().unwrap().review);
    assert!(!desk
        .resolve_review(&old.id, Action::Send, Some("Approve."), reject_save)
        .unwrap());
    // Nor does a recording that was still being transcribed.
    assert!(desk
        .stage_review(id, in_doubt("Approve."), Some(source()), || true)
        .is_err());
    assert!(desk.review().is_none());
    assert_eq!(reply.try_recv(), Err(TryRecvError::Empty));
    assert_eq!(desk.pending(), Some(next));
}

#[test]
fn retry_keeps_question_but_requires_a_fresh_card_and_review_id() {
    let (_, desk, id, mut reply) = start();
    assert!(desk
        .stage_review(id, translated("first"), None, || true)
        .is_ok());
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
    assert!(desk
        .stage_review(id, translated("second"), None, || true)
        .is_ok());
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
fn stale_capture_expiry_access_loss_pause_and_disconnect_drop_unapproved_drafts() {
    for (case, kind) in
        (0..7).flat_map(|case| [(case, translated as fn(&str) -> Draft), (case, in_doubt)])
    {
        let (host, desk, id, mut reply) = start();
        assert!(desk
            .stage_review(id, kind("stale"), Some(source()), || false)
            .is_err());
        assert!(desk.review().is_none());
        assert!(desk
            .stage_review(id, kind("unapproved"), Some(source()), || true)
            .is_ok());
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
            5 => {
                host.epoch.fetch_add(1, Ordering::SeqCst);
                assert_eq!(desk.time_out(id, HOLD_LIMIT_MS + 1), Expiry::Expired(()));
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
        // The user did not want these words gone if only the time ran out or
        // the agent left.
        let unsent = host.unsent.lock().unwrap();
        match case {
            0 | 4 => assert_eq!(*unsent, [("unapproved".to_string(), true, SAVED)], "{case}"),
            _ => assert!(unsent.is_empty(), "{case}"),
        }
    }
}

#[test]
fn quitting_keeps_the_words_of_a_draft_but_not_those_of_a_lost_account() {
    for signed_out in [false, true] {
        let (host, desk, id, mut reply) = start();
        assert!(desk
            .stage_review(id, in_doubt("Do not approve."), Some(spoken()), || true)
            .is_ok());
        desk.release(id);
        host.epoch
            .fetch_add(u64::from(signed_out), Ordering::SeqCst);

        // As the app shuts down.
        desk.keep_review();
        desk.cancel_review();
        desk.close();

        assert_eq!(reply.try_recv().unwrap(), Outcome::TurnedOff);
        assert!(desk.pending().is_none());
        let unsent = host.unsent.lock().unwrap();
        let words = ("Do not approve.".to_string(), false, SAVED);
        assert_eq!(*unsent, Vec::from_iter((!signed_out).then_some(words)));
    }
}

#[test]
fn quitting_without_a_draft_leaves_the_question_to_the_shutdown() {
    let (host, desk, id, mut reply) = start();
    desk.keep_review();
    assert_eq!(desk.pending(), Some(id));
    assert_eq!(reply.try_recv(), Err(TryRecvError::Empty));
    assert!(host.unsent.lock().unwrap().is_empty());
}

#[test]
fn a_draft_in_the_users_own_words_is_not_kept_as_a_translation() {
    let (host, desk, id, _reply) = start();
    assert!(desk
        .stage_review(id, in_doubt("Do not approve."), Some(spoken()), || true)
        .is_ok());
    desk.release(id);
    assert!(desk.expire(id));
    let unsent = host.unsent.lock().unwrap();
    assert_eq!(*unsent, [("Do not approve.".to_string(), false, SAVED)]);
}

#[test]
fn a_draft_can_be_sent_after_the_time_ran_out() {
    let (_, desk, id, mut reply) = start();
    assert!(desk
        .stage_review(id, in_doubt("late"), None, || true)
        .is_ok());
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
fn a_discarded_draft_leaves_time_to_record_again() {
    let (host, desk, id, _reply) = start();
    assert!(desk
        .stage_review(id, translated("wrong"), Some(source()), || true)
        .is_ok());
    desk.release(id);
    let draft = desk.review().unwrap().id;
    assert!(desk
        .resolve_review(&draft, Action::Retry, None, reject_save)
        .unwrap());
    assert_eq!(desk.time_out(id, HOLD_LIMIT_MS), Expiry::Held);
    assert_eq!(desk.time_out(id, HOLD_LIMIT_MS + 1), Expiry::Expired(()));
    assert!(host.unsent.lock().unwrap().is_empty());
}

#[test]
fn invalid_edits_do_not_consume_a_live_review() {
    let (_, desk, id, mut reply) = start();
    assert!(desk
        .stage_review(id, translated("first"), None, || true)
        .is_ok());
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

#[test]
fn the_windows_hear_whether_the_next_dictation_goes_to_the_question() {
    let host = Arc::new(TestHost::default());
    let desk = Desk::new(host.clone());
    let told = |now: bool| {
        assert_eq!(*host.takes.lock().unwrap(), now);
        assert_eq!(desk.takes_dictation(), now);
    };
    // A press right after the card is painted still goes to the cursor.
    let seen = |id| {
        let painted = std::time::Instant::now();
        assert!(desk.set_visible(id, true));
        told(false);
        while !*host.takes.lock().unwrap() {
            assert!(painted.elapsed().as_secs() < 20);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(painted.elapsed().as_millis() >= MIN_SHOWN_MS.into());
        told(true);
    };
    let (id, _reply) = desk.ask("How many?".into()).unwrap();
    told(false);
    seen(id);
    desk.set_visible(id, false);
    told(false);
    seen(id);
    let draft = translated("Four");
    let review = draft.id.clone();
    assert!(desk.stage_review(id, draft, None, || true).is_ok());
    told(false);
    let again = desk.resolve_review(&review, Action::Retry, None, |_, _| {});
    assert!(again.unwrap());
    told(false);
    // One that ends too early is never announced.
    desk.set_visible(id, true);
    assert!(desk.dismiss());
    std::thread::sleep(std::time::Duration::from_millis(MIN_SHOWN_MS + 200));
    told(false);
}
