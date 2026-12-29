//! Where a recording's transcript goes while a local agent's question is
//! waiting, driven through the real [`Session`] with fake ports.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use keebye_core::ask::{self, QuestionId};
use keebye_core::devtext;
use keebye_core::gesture::Gesture;
use keebye_core::hotkey::Cmd;
use keebye_core::languages::Languages;
use keebye_core::metrics::DictationMetrics;
use keebye_core::session::{
    Answerer, CapturedAudio, Dispatcher, Injector, PillState, PipelineContext, Policy, Recorder,
    RuleBasedPolisher, Session, Start, Stt, Ui,
};

/// Everything the fakes saw, shared with the test.
#[derive(Default)]
struct Seen {
    /// The question waiting right now.
    pending: Option<QuestionId>,
    /// When it was shown, and the time now.
    asked_ms: u64,
    now_ms: u64,
    /// Every hold and release the session asked for, in order.
    holds: Vec<(&'static str, QuestionId)>,
    /// Makes the next delivery fail with this reason.
    refuse: Option<String>,
    answers: Vec<(QuestionId, String, bool)>,
    /// Replies kept until the user approves them.
    reviews: Vec<(QuestionId, String, bool)>,
    pasted: Vec<String>,
    sent_to_factory: Vec<String>,
    factory_history: Vec<bool>,
    notices: Vec<String>,
    errors: Vec<String>,
    states: Vec<PillState>,
    history_off: bool,
    incomplete: bool,
    /// How long the start waited for the microphone. Every recording here
    /// begins in the middle of a voice, or else with half a second of quiet.
    waited_ms: u64,
    quiet_start: bool,
    /// Opening the microphone fails.
    no_microphone: bool,
    /// The questions held by the time the microphone was asked to open.
    held_at_open: Vec<QuestionId>,
    translated: bool,
    terminal: Option<devtext::Context>,
}

type Shared = Rc<RefCell<Seen>>;

struct Mic(Shared, bool);
impl Recorder for Mic {
    fn start(&mut self) -> anyhow::Result<()> {
        let mut seen = self.0.borrow_mut();
        self.1 = !seen.history_off;
        seen.held_at_open = seen.holds.iter().map(|&(_, id)| id).collect();
        anyhow::ensure!(!seen.no_microphone, "No microphone");
        Ok(())
    }
    fn stop_and_take(&mut self) -> CapturedAudio {
        let mut capture = CapturedAudio {
            samples: vec![900; 16_000], // loud enough to count as speech
            complete: !self.0.borrow().incomplete,
            start: Start::Whole,
            history_enabled_at_start: self.1,
            open_ms: 1_000,
            chorded: false,
        };
        if self.0.borrow().quiet_start {
            capture.samples[..8_000].fill(20);
        }
        capture.check_start(Duration::from_millis(self.0.borrow().waited_ms));
        capture
    }
}

struct Engine(&'static str, Shared);
impl Stt for Engine {
    fn transcribe(&mut self, _samples: &[i16]) -> anyhow::Result<String> {
        Ok(self.0.to_string())
    }
    fn translated(&self) -> bool {
        self.1.borrow().translated
    }
}

struct Paste(Shared);
impl Injector for Paste {
    fn inject(&mut self, text: &str, _: Option<DictationMetrics>, _: bool) {
        self.0.borrow_mut().pasted.push(text.to_string());
    }
}

struct Pill(Shared);
impl Ui for Pill {
    fn set_state(&mut self, s: PillState) {
        self.0.borrow_mut().states.push(s);
    }
    fn error(&mut self, msg: &str) {
        self.0.borrow_mut().errors.push(msg.to_string());
    }
    fn notice(&mut self, msg: &str) {
        self.0.borrow_mut().notices.push(msg.to_string());
    }
}

struct Plain(Shared);
impl Policy for Plain {
    fn context(&mut self) -> PipelineContext {
        PipelineContext {
            enhancement_enabled: false,
            dictionary: Vec::new(),
            voice_snippets: Vec::new(),
            terminal: self.0.borrow().terminal.clone(),
            command_target: self.0.borrow().terminal.as_ref().map(|t| t.target),
            names: Vec::new(),
            languages: Languages::default(),
        }
    }
}

struct Factory(Shared);
impl Dispatcher for Factory {
    fn dispatch(&mut self, text: &str, history_enabled_at_start: bool) -> Result<String, String> {
        self.0
            .borrow_mut()
            .factory_history
            .push(history_enabled_at_start);
        self.0.borrow_mut().sent_to_factory.push(text.to_string());
        Ok("Sent to Factory".to_string())
    }
}

/// Like the app's answerer: a delivered answer ends the question. One whose
/// start had to wait is kept for review, and the question stays.
struct Desk(Shared);
impl Answerer for Desk {
    fn pending(&mut self) -> Option<ask::Pending> {
        let seen = self.0.borrow();
        seen.pending.map(|id| ask::Pending {
            id,
            since_ms: seen.asked_ms,
        })
    }
    fn now_ms(&mut self) -> u64 {
        self.0.borrow().now_ms
    }
    fn hold(&mut self, question: QuestionId) {
        self.0.borrow_mut().holds.push(("hold", question));
    }
    fn release(&mut self, question: QuestionId) {
        self.0.borrow_mut().holds.push(("release", question));
    }
    fn answer(
        &mut self,
        question: QuestionId,
        text: &str,
        history_enabled_at_start: bool,
        start: Start,
    ) -> Result<String, String> {
        let mut seen = self.0.borrow_mut();
        if let Some(reason) = seen.refuse.take() {
            return Err(reason);
        }
        if seen.pending != Some(question) {
            return Err("That question is no longer waiting".to_string());
        }
        if start != Start::Whole {
            seen.reviews
                .push((question, text.to_string(), history_enabled_at_start));
            return Ok("Review your reply in Keebye".to_string());
        }
        seen.pending = None;
        seen.answers
            .push((question, text.to_string(), history_enabled_at_start));
        Ok("Answer sent".to_string())
    }
}

type TestSession = Session<Mic, Engine, Paste, Pill, Plain>;

fn session(heard: &'static str) -> (TestSession, Shared) {
    let seen = Shared::default();
    // Any question in these tests has been showing for a minute.
    seen.borrow_mut().now_ms = 60_000;
    let session = Session::new(
        Mic(Rc::clone(&seen), false),
        Engine(heard, Rc::clone(&seen)),
        Paste(Rc::clone(&seen)),
        Pill(Rc::clone(&seen)),
        Plain(Rc::clone(&seen)),
        RuleBasedPolisher,
    )
    .with_dispatcher(Factory(Rc::clone(&seen)))
    .with_answerer(Desk(Rc::clone(&seen)));
    (session, seen)
}

fn dictate(s: &mut TestSession) {
    s.handle(Cmd::StartRecording);
    s.handle(Cmd::StopAndInsert);
}

#[test]
fn a_dictation_answers_the_waiting_question_and_is_not_pasted() {
    let (mut s, seen) = session("use the staging branch");
    seen.borrow_mut().pending = Some(QuestionId(4));

    dictate(&mut s);

    let seen = seen.borrow();
    assert_eq!(
        seen.answers,
        vec![(QuestionId(4), "use the staging branch".to_string(), true)]
    );
    assert!(seen.pasted.is_empty(), "an answer is never pasted");
    assert!(seen.sent_to_factory.is_empty());
    assert_eq!(seen.notices, vec!["Answer sent"]);
    assert!(seen.errors.is_empty());
    assert_eq!(s.state(), PillState::Idle);
    assert!(
        !seen.states.contains(&PillState::Injecting),
        "the injecting state is never shown for an answer"
    );
}

#[test]
fn with_no_question_waiting_a_dictation_is_pasted() {
    let (mut s, seen) = session("hello world");

    dictate(&mut s);

    let seen = seen.borrow();
    assert_eq!(seen.pasted, vec!["hello world"]);
    assert!(seen.answers.is_empty());
}

#[test]
fn only_the_next_dictation_answers_and_the_one_after_is_pasted() {
    let (mut s, seen) = session("yes");
    seen.borrow_mut().pending = Some(QuestionId(1));

    dictate(&mut s);
    dictate(&mut s);

    let seen = seen.borrow();
    assert_eq!(seen.answers.len(), 1);
    assert_eq!(seen.pasted, vec!["yes"]);
}

#[test]
fn send_to_factory_is_never_routed_into_an_answer() {
    let (mut s, seen) = session("an idea for later");
    seen.borrow_mut().pending = Some(QuestionId(2));

    s.handle_for(Cmd::StartRecording, Gesture::SendToFactory);
    s.handle(Cmd::StopAndInsert);

    let seen = seen.borrow();
    assert_eq!(seen.sent_to_factory, vec!["an idea for later"]);
    assert!(seen.answers.is_empty());
    assert!(seen.pasted.is_empty());
    assert_eq!(
        seen.pending,
        Some(QuestionId(2)),
        "the question still waits"
    );
}

#[test]
fn task_like_words_never_choose_the_destination() {
    // The destination is locked in at key-down. Neither a spoken address
    // nor an apparent approval may claim the transcript after recognition.
    for (heard, expected) in [
        (
            "Yes, tell demo repo to use a factory.",
            "Yes, tell demo repo to use a factory.",
        ),
        (
            "Tell demo repo, keep A factory.",
            "Tell demo repo, keep A factory.",
        ),
        (
            "New task: ask chat G P T to review it.",
            "New task: ask ChatGPT to review it.",
        ),
        (
            "Hey Factory, ask Cloud Code.",
            "Hey Factory, ask Claude Code.",
        ),
    ] {
        let (mut s, seen) = session(heard);
        dictate(&mut s);
        seen.borrow_mut().pending = Some(QuestionId(42));
        s.handle_for(Cmd::StartRecording, Gesture::SendToFactory);
        s.handle(Cmd::StopAndInsert);
        assert_eq!(seen.borrow().pending, Some(QuestionId(42)));
        dictate(&mut s);

        let seen = seen.borrow();
        assert_eq!(seen.pasted, [expected]);
        assert_eq!(seen.sent_to_factory, [expected]);
        assert_eq!(seen.answers, [(QuestionId(42), expected.to_owned(), true)]);
        assert!(seen.errors.is_empty());
    }
}

#[test]
fn cancelling_the_recording_leaves_the_question_waiting() {
    let (mut s, seen) = session("never mind");
    seen.borrow_mut().pending = Some(QuestionId(3));

    s.handle(Cmd::StartRecording);
    s.handle(Cmd::Cancel);

    assert_eq!(s.state(), PillState::Idle);
    {
        let seen = seen.borrow();
        assert_eq!(seen.pending, Some(QuestionId(3)));
        assert!(seen.answers.is_empty());
        assert!(seen.pasted.is_empty());
        assert!(seen.errors.is_empty());
    }

    // The dictation after the cancelled one still answers it.
    dictate(&mut s);
    assert_eq!(seen.borrow().answers.len(), 1);
    assert!(seen.borrow().pasted.is_empty());
}

#[test]
fn the_destination_is_latched_when_the_recording_starts() {
    // A question that arrives mid-recording waits for the next dictation.
    let (mut s, seen) = session("typing a sentence");
    s.handle(Cmd::StartRecording);
    seen.borrow_mut().pending = Some(QuestionId(5));
    s.handle(Cmd::StopAndInsert);
    assert_eq!(seen.borrow().pasted, vec!["typing a sentence"]);
    assert!(seen.borrow().answers.is_empty());
    assert_eq!(seen.borrow().pending, Some(QuestionId(5)));
}

#[test]
fn an_answer_to_a_question_that_ended_meanwhile_is_dropped_not_pasted() {
    // Timed out (or dismissed) while the user was still speaking, and another
    // question took its place: the late answer reaches neither.
    let (mut s, seen) = session("too late");
    seen.borrow_mut().pending = Some(QuestionId(6));
    s.handle(Cmd::StartRecording);
    seen.borrow_mut().pending = Some(QuestionId(7));
    s.handle(Cmd::StopAndInsert);

    let seen = seen.borrow();
    assert!(seen.answers.is_empty());
    assert!(seen.pasted.is_empty());
    assert_eq!(seen.errors, vec!["That question is no longer waiting"]);
    assert_eq!(seen.pending, Some(QuestionId(7)));
    assert_eq!(s.state(), PillState::Idle);
}

#[test]
fn a_refused_delivery_shows_the_reason_and_pastes_nothing() {
    let (mut s, seen) = session("an answer");
    seen.borrow_mut().pending = Some(QuestionId(8));
    seen.borrow_mut().refuse = Some("Not answered: secure input is on".to_string());

    dictate(&mut s);

    let seen = seen.borrow();
    assert_eq!(seen.errors, vec!["Not answered: secure input is on"]);
    assert!(seen.pasted.is_empty());
    assert_eq!(seen.pending, Some(QuestionId(8)));
}

#[test]
fn factory_carries_the_history_choice_at_capture_even_if_it_changes() {
    for enabled in [false, true] {
        let (mut s, seen) = session("Review the tests");
        seen.borrow_mut().history_off = !enabled;
        s.handle_for(Cmd::StartRecording, Gesture::SendToFactory);
        seen.borrow_mut().history_off = enabled;
        s.handle(Cmd::StopAndInsert);
        assert_eq!(seen.borrow().factory_history, vec![enabled]);
    }
}

#[test]
fn the_answer_carries_whether_history_was_on_at_the_start() {
    let (mut s, seen) = session("private");
    seen.borrow_mut().pending = Some(QuestionId(9));
    seen.borrow_mut().history_off = true;

    dictate(&mut s);

    assert_eq!(
        seen.borrow().answers,
        vec![(QuestionId(9), "private".to_string(), false)]
    );
}

#[test]
fn an_answer_spoken_over_a_terminal_is_not_shaped_into_a_command() {
    let shell = devtext::Context {
        target: devtext::Target::Shell,
        files: Vec::new(),
    };
    let (mut s, seen) = session("git push dash dash force");
    seen.borrow_mut().terminal = Some(shell.clone());
    seen.borrow_mut().pending = Some(QuestionId(10));
    dictate(&mut s);
    assert_eq!(seen.borrow().answers[0].1, "git push dash dash force");

    // The same words with no question waiting are typed as the command.
    let (mut s, seen) = session("git push dash dash force");
    seen.borrow_mut().terminal = Some(shell);
    dictate(&mut s);
    assert_eq!(seen.borrow().pasted, vec!["git push --force"]);
}

#[test]
fn a_question_that_just_appeared_does_not_capture_the_dictation() {
    // The key went down inside the time it takes to see the question.
    let (mut s, seen) = session("meet at noon");
    seen.borrow_mut().pending = Some(QuestionId(11));
    seen.borrow_mut().asked_ms = 59_200;

    dictate(&mut s);

    {
        let seen = seen.borrow();
        assert_eq!(seen.pasted, vec!["meet at noon"]);
        assert!(seen.answers.is_empty());
        assert!(seen.holds.is_empty(), "a dictation holds no question");
        assert_eq!(seen.pending, Some(QuestionId(11)), "it still waits");
    }

    // Once it has been showing long enough, the next one answers it.
    seen.borrow_mut().now_ms = 59_200 + ask::MIN_SHOWN_MS;
    dictate(&mut s);
    assert_eq!(seen.borrow().answers.len(), 1);
}

#[test]
fn the_question_is_held_for_as_long_as_its_answer_is_being_recorded() {
    let id = QuestionId(12);
    let (mut s, seen) = session("the second one");
    seen.borrow_mut().pending = Some(id);

    s.handle(Cmd::StartRecording);
    assert_eq!(seen.borrow().holds, vec![("hold", id)]);
    s.handle(Cmd::StopAndInsert);
    assert_eq!(seen.borrow().holds, vec![("hold", id), ("release", id)]);
    assert_eq!(seen.borrow().answers.len(), 1);
}

#[test]
fn the_question_is_held_before_the_microphone_opens() {
    // Opening it can take seconds, and the question's time could run out.
    let id = QuestionId(14);
    for no_microphone in [false, true] {
        let (mut s, seen) = session("the second one");
        seen.borrow_mut().pending = Some(id);
        seen.borrow_mut().no_microphone = no_microphone;

        dictate(&mut s);

        let seen = seen.borrow();
        assert_eq!(seen.held_at_open, [id], "no microphone: {no_microphone}");
        assert_eq!(seen.holds, [("hold", id), ("release", id)]);
        assert_eq!(seen.answers.len(), usize::from(!no_microphone));
    }
}

#[test]
fn every_way_out_of_an_answer_recording_gives_the_hold_back() {
    let id = QuestionId(13);
    // Cancelled.
    let (mut s, seen) = session("never mind");
    seen.borrow_mut().pending = Some(id);
    s.handle(Cmd::StartRecording);
    s.handle(Cmd::Cancel);
    assert_eq!(seen.borrow().holds, vec![("hold", id), ("release", id)]);

    // Nothing recognised.
    let (mut s, seen) = session("");
    seen.borrow_mut().pending = Some(id);
    dictate(&mut s);
    assert_eq!(seen.borrow().holds, vec![("hold", id), ("release", id)]);
    assert!(seen.borrow().answers.is_empty());

    // Refused at delivery.
    let (mut s, seen) = session("an answer");
    seen.borrow_mut().pending = Some(id);
    seen.borrow_mut().refuse = Some("Not answered".to_string());
    dictate(&mut s);
    assert_eq!(seen.borrow().holds, vec![("hold", id), ("release", id)]);

    // The host reset the session after a panic.
    let (mut s, seen) = session("an answer");
    seen.borrow_mut().pending = Some(id);
    s.handle(Cmd::StartRecording);
    s.reset();
    assert_eq!(seen.borrow().holds, vec![("hold", id), ("release", id)]);

    // A Send to Factory recording never held it.
    let (mut s, seen) = session("an idea");
    seen.borrow_mut().pending = Some(id);
    s.handle_for(Cmd::StartRecording, Gesture::SendToFactory);
    s.handle(Cmd::StopAndInsert);
    assert!(seen.borrow().holds.is_empty());
}

#[test]
fn a_damaged_answer_or_task_is_never_delivered_or_redirected() {
    // Losing the first two words of "do not approve" reverses the instruction.
    for gesture in [Gesture::Dictate, Gesture::SendToFactory] {
        let (mut s, seen) = session("approve");
        let question = QuestionId(19);
        seen.borrow_mut().pending = Some(question);
        seen.borrow_mut().incomplete = true;
        s.handle_for(Cmd::StartRecording, gesture);
        s.handle(Cmd::StopAndInsert);

        {
            let seen = seen.borrow();
            assert!(seen.answers.is_empty());
            assert!(seen.sent_to_factory.is_empty());
            assert!(seen.pasted.is_empty());
            assert!(seen.notices.is_empty());
            assert_eq!(seen.errors.len(), 1);
            assert!(seen.errors[0].contains("Try again"));
            assert!(!seen.states.contains(&PillState::Transcribing));
            assert_eq!(seen.pending, Some(question));
            if gesture == Gesture::Dictate {
                assert_eq!(seen.holds, vec![("hold", question), ("release", question)]);
            } else {
                assert!(seen.holds.is_empty());
            }
        }
        assert_eq!(s.state(), PillState::Idle);
        seen.borrow_mut().incomplete = false;
        dictate(&mut s);
        assert_eq!(seen.borrow().answers.len(), 1);
    }
}

#[test]
fn a_reply_that_may_lack_its_first_words_is_kept_for_review_and_never_sent() {
    // "Do not approve" can have become "approve".
    for translated in [false, true] {
        let (mut s, seen) = session("approve");
        let question = QuestionId(20);
        seen.borrow_mut().pending = Some(question);
        seen.borrow_mut().translated = translated;
        seen.borrow_mut().waited_ms = 600;
        dictate(&mut s);

        {
            let seen = seen.borrow();
            assert!(seen.errors.is_empty(), "{:?}", seen.errors);
            assert!(seen.answers.is_empty(), "{:?}", seen.answers);
            assert_eq!(seen.reviews, [(question, "approve".to_string(), true)]);
            assert_eq!(seen.pending, Some(question), "the question stays open");
            assert_eq!(
                seen.notices,
                ["Review your reply in Keebye. The first words may be missing."]
            );
            assert!(seen.pasted.is_empty());
            assert_eq!(seen.holds, [("hold", question), ("release", question)]);
        }

        // The microphone is running by now, so the next reply is whole.
        seen.borrow_mut().waited_ms = 0;
        dictate(&mut s);
        assert_eq!(
            seen.borrow().answers,
            [(question, "approve".to_string(), true)]
        );
        assert_eq!(seen.borrow().notices[1..], ["Answer sent"]);
    }
}

#[test]
fn a_reply_that_had_to_wait_for_its_microphone_is_never_sent_unseen() {
    // Nothing seems to be missing here. Some cut starts look just like that.
    for (waited_ms, reviewed) in [(600, true), (101, true), (100, false), (0, false)] {
        let (mut s, seen) = session("approve");
        let question = QuestionId(23);
        seen.borrow_mut().pending = Some(question);
        seen.borrow_mut().quiet_start = true;
        seen.borrow_mut().waited_ms = waited_ms;
        dictate(&mut s);

        let seen = seen.borrow();
        assert_eq!(seen.answers.is_empty(), reviewed, "{waited_ms} ms");
        assert_eq!(seen.reviews.len(), usize::from(reviewed), "{waited_ms} ms");
        // It must not claim that words may be missing.
        let said = if reviewed {
            "Review your reply in Keebye"
        } else {
            "Answer sent"
        };
        assert_eq!(seen.notices, [said], "{waited_ms} ms");
        assert!(seen.errors.is_empty(), "{:?}", seen.errors);
    }
}

#[test]
fn a_dropped_chunk_is_refused_even_if_the_start_is_in_doubt_as_well() {
    let (mut s, seen) = session("approve");
    let question = QuestionId(21);
    seen.borrow_mut().pending = Some(question);
    seen.borrow_mut().incomplete = true;
    seen.borrow_mut().waited_ms = 600;
    dictate(&mut s);

    let seen = seen.borrow();
    assert!(seen.answers.is_empty());
    assert!(seen.reviews.is_empty());
    assert!(seen.notices.is_empty());
    assert_eq!(seen.errors, ["Audio cut out. Nothing was sent. Try again."]);
    assert_eq!(seen.pending, Some(question));
}

#[test]
fn a_doubt_about_the_start_ends_with_its_recording() {
    let (mut s, seen) = session("approve");
    let question = QuestionId(22);
    seen.borrow_mut().pending = Some(question);
    seen.borrow_mut().waited_ms = 600;
    dictate(&mut s);
    assert_eq!(seen.borrow().reviews.len(), 1);
    s.handle(Cmd::StartRecording);
    s.handle(Cmd::Cancel);
    s.handle(Cmd::StartRecording);
    s.reset();
    seen.borrow_mut().waited_ms = 0;
    dictate(&mut s);

    let seen = seen.borrow();
    assert_eq!(seen.reviews.len(), 1);
    assert_eq!(seen.answers.len(), 1);
    assert_eq!(seen.notices[1..], ["Answer sent"]);
}
