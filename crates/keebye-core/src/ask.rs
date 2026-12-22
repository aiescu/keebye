//! Ask by voice: decisions for a question a local agent puts to the user.
//!
//! A coding agent calls the `ask_user_by_voice` tool; Keebye shows the question
//! and the user's next plain dictation is returned to the agent instead of
//! being typed into the focused app. The shell owns the socket, the pill and
//! the microphone; every yes/no lives here so it can be tested without them:
//!
//! - [`route`]: where a recording's transcript goes. It is called once, when
//!   the recording starts, and the session keeps the result: a plain dictation
//!   answers the question that was waiting at that moment, an explicit draft
//!   shortcut never does, and a question that arrives mid-recording has to wait
//!   for the next one. A question takes a recording only once it has been
//!   showing for [`MIN_SHOWN_MS`]: a key already on its way down when the
//!   question appeared was a dictation, and must not be captured by it.
//! - [`Slot`]: the one question that may be waiting. A second is refused while
//!   the first is there, and an answer or a timeout carrying the identifier of
//!   an earlier question can never touch a later one. A question whose answer
//!   is being recorded ([`Slot::hold`]) or reviewed ([`Slot::review`]) is held:
//!   its timeout waits ([`Slot::expire`]), up to [`HOLD_LIMIT_MS`] past its
//!   deadline.
//! - [`orphaned`]: what becomes of an answer whose question went away while
//!   it was being spoken (dismissed, or the agent hung up). It is not pasted,
//!   because it was not meant as dictation; it is kept in history when
//!   history is on, and the user is told.
//! - [`Limiter`]: how often an agent may ask. Without it a prompt-injected
//!   agent could ask again the moment a question timed out and take every
//!   dictation the user makes.
//! - [`clean_question`] and [`clamp_timeout`]: what an agent may ask for. The
//!   question is untrusted text; it is flattened to one line, and refused
//!   over [`MAX_QUESTION_CHARS`], before anything shows it.
//! - [`host_allowed`]: the loopback listener answers only requests addressed
//!   to `127.0.0.1:<its port>`, which keeps a web page that re-points a DNS
//!   name at this machine out.
//! - [`Outcome`]: how a question ended, with the one plain sentence the agent
//!   reads for each ending that is not an answer.

use crate::gesture::Gesture;

/// The tool agents call.
pub const TOOL_NAME: &str = "ask_user_by_voice";

/// Longest question shown, in characters. A longer one is refused: cut, it
/// would be answered for a part nobody saw.
pub const MAX_QUESTION_CHARS: usize = 500;

/// Shortest, longest and default wait for an answer, in seconds.
pub const MIN_TIMEOUT_SECS: u64 = 10;
pub const MAX_TIMEOUT_SECS: u64 = 600;
pub const DEFAULT_TIMEOUT_SECS: u64 = 120;

/// Largest request body the listener reads, in bytes (16 KB).
pub const MAX_BODY_BYTES: usize = 16 * 1024;

/// How long a question must have been showing before a recording that
/// starts is taken as its answer. The pill is told by an event, the window
/// grows and the webview paints: a few hundred milliseconds. Noticing that
/// something appeared takes a person another quarter of a second, and a
/// press decided before that is already under way. A second and a half
/// covers all of it with room to spare, and is still shorter than reading
/// the question takes, so no real answer starts sooner.
pub const MIN_SHOWN_MS: u64 = 1_500;

/// How far past its deadline a question waits for an answer that is being
/// recorded or reviewed: the longest recording there can be, and a minute to
/// transcribe it.
pub const HOLD_LIMIT_MS: u64 = crate::hotkey::MAX_UTTERANCE.as_millis() as u64 + 60_000;

/// Identifies one question for as long as the app runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuestionId(pub u64);

/// The waiting question as a recording's start sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pending {
    pub id: QuestionId,
    /// When it was shown, on the clock `route` is given `now_ms` from.
    pub since_ms: u64,
}

/// Where a recording's transcript goes.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Destination {
    /// Paste into the focused app.
    #[default]
    Paste,
    /// Hand the draft to the configured desktop app or coding task review.
    Factory,
    /// Return to the agent that asked this question. Nothing is pasted.
    Answer(QuestionId),
}

/// Pick the destination of a recording that is starting at `now_ms`.
/// `pending` is the question waiting at this moment, if any; it takes the
/// recording only if it has been showing for [`MIN_SHOWN_MS`].
pub fn route(gesture: Gesture, pending: Option<Pending>, now_ms: u64) -> Destination {
    match (gesture, pending) {
        (Gesture::SendToFactory, _) => Destination::Factory,
        (Gesture::Dictate, Some(shown))
            if now_ms.saturating_sub(shown.since_ms) >= MIN_SHOWN_MS =>
        {
            Destination::Answer(shown.id)
        }
        (Gesture::Dictate, _) => Destination::Paste,
    }
}

/// What a timeout finds when it comes for a question ([`Slot::expire`]).
#[derive(Debug, PartialEq, Eq)]
pub enum Expiry<T> {
    /// The question already ended.
    Gone,
    /// An answer to it is being recorded or reviewed: ask again shortly.
    Held,
    /// It was waiting and is now ended.
    Expired(T),
}

/// An answer was dictated, and by the time it was transcribed its question
/// had been dismissed or its agent had hung up. It is never pasted: the user
/// was answering an agent, not typing into the app in front. With history on
/// (at the recording's start and still) `save` keeps the words there and
/// reports whether they were really written. Returns what the user is told.
pub fn orphaned(
    history_at_start: bool,
    history_now: bool,
    save: impl FnOnce() -> bool,
) -> &'static str {
    if !(history_at_start && history_now) {
        "That question is no longer waiting. Your answer was not sent."
    } else if save() {
        "That question is no longer waiting. Your answer was saved to history."
    } else {
        "That question is no longer waiting. Your answer was not sent and could not be saved."
    }
}

/// The single waiting question, with whatever the shell needs to answer it
/// (`T`: the question text and the channel back to the caller).
pub struct Slot<T> {
    next: u64,
    pending: Option<(QuestionId, T)>,
    /// First paint of the current card, as acknowledged by the pill.
    shown_at: Option<u64>,
    /// An answer to the waiting question is being recorded.
    held: bool,
    /// The user is checking an answer to it before it is sent.
    in_review: bool,
}

impl<T> Default for Slot<T> {
    fn default() -> Self {
        Slot {
            next: 1,
            pending: None,
            shown_at: None,
            held: false,
            in_review: false,
        }
    }
}

impl<T> Slot<T> {
    /// Take a new question, or hand it back when one is already
    /// waiting.
    pub fn admit(&mut self, question: T) -> Result<QuestionId, T> {
        if self.pending.is_some() {
            return Err(question);
        }
        let id = QuestionId(self.next);
        self.next += 1;
        self.pending = Some((id, question));
        self.shown_at = None;
        (self.held, self.in_review) = (false, false);
        Ok(id)
    }

    /// Only the matching card can arm answer routing. Repainting it does
    /// not move the deadline. After hiding it must earn a new grace period.
    pub fn set_visible(&mut self, id: QuestionId, visible: bool, now_ms: u64) -> bool {
        if self.pending() != Some(id) {
            return false;
        }
        if visible {
            self.shown_at.get_or_insert(now_ms);
        } else {
            self.shown_at = None;
        }
        true
    }

    /// An admitted but unseen question can never claim a dictation.
    pub fn waiting(&self) -> Option<Pending> {
        Some(Pending {
            id: self.pending()?,
            since_ms: self.shown_at?,
        })
    }

    /// A recording that answers `id` has started: its timeout now waits.
    /// False when that question is no longer the one waiting.
    pub fn hold(&mut self, id: QuestionId) -> bool {
        let waiting = self.pending() == Some(id);
        if waiting {
            self.held = true;
        }
        waiting
    }

    /// The recording that was answering `id` ended without an answer (it was
    /// cancelled, or nothing was heard): the question waits again and its
    /// timeout applies.
    pub fn release(&mut self, id: QuestionId) {
        if self.pending() == Some(id) {
            self.held = false;
        }
    }

    /// The user started or stopped checking an answer to `id`. Its timeout
    /// waits for that as well, also once the recording is over.
    pub fn review(&mut self, id: QuestionId, open: bool) {
        if self.pending() == Some(id) {
            self.in_review = open;
        }
    }

    /// `id` is `overdue_ms` past its deadline. It ends, unless an answer is
    /// being recorded or reviewed and it is not yet [`HOLD_LIMIT_MS`] over.
    pub fn expire(&mut self, id: QuestionId, overdue_ms: u64) -> Expiry<T> {
        if self.pending() != Some(id) {
            return Expiry::Gone;
        }
        if (self.held || self.in_review) && overdue_ms <= HOLD_LIMIT_MS {
            return Expiry::Held;
        }
        self.take(id).map_or(Expiry::Gone, Expiry::Expired)
    }

    /// The waiting question's identifier.
    pub fn pending(&self) -> Option<QuestionId> {
        self.pending.as_ref().map(|(id, _)| *id)
    }

    /// The waiting question itself.
    pub fn peek(&self) -> Option<&T> {
        self.pending.as_ref().map(|(_, question)| question)
    }

    /// Edit only the same waiting question, even when a late reply arrives.
    pub fn get_mut(&mut self, id: QuestionId) -> Option<&mut T> {
        self.pending
            .as_mut()
            .filter(|(current, _)| *current == id)
            .map(|(_, question)| question)
    }

    /// End the question `id`. `None` when it already ended, including when a
    /// later question has taken its place.
    pub fn take(&mut self, id: QuestionId) -> Option<T> {
        if self.pending() != Some(id) {
            return None;
        }
        self.take_any()
    }

    /// End whichever question is waiting (the user dismissed it).
    pub fn take_any(&mut self) -> Option<T> {
        (self.held, self.in_review) = (false, false);
        self.pending.take().map(|(_, question)| question)
    }
}

/// After a question is dismissed or times out, none is shown for this long.
pub const COOLDOWN_MS: u64 = 30_000;
/// The window questions are counted over: ten minutes.
pub const WINDOW_MS: u64 = 600_000;
/// Most questions shown in one [`WINDOW_MS`].
pub const MAX_PER_WINDOW: usize = 6;

/// What the user is told when two dismissals turn asking off.
pub const MUTED_NOTICE: &str = "Agents' questions are off after two dismissals. \
    To allow them again, switch \"Ask by voice\" off and on in Integrations, or restart Keebye.";

/// How a shown question ended, as far as [`Limiter`] cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ending {
    Answered,
    /// The user dismissed it from the pill.
    Dismissed,
    TimedOut,
    /// The agent hung up, or the setting was turned off.
    Withdrawn,
}

/// Why a question is not shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The last question was dismissed or timed out this recently.
    CoolingDown { secs: u64 },
    /// [`MAX_PER_WINDOW`] questions were shown in the last [`WINDOW_MS`].
    TooMany { secs: u64 },
    /// The user dismissed two in a row: off until they turn it back on.
    Muted,
}

impl Refusal {
    /// The sentence the agent reads.
    pub fn sentence(self) -> String {
        match self {
            Refusal::CoolingDown { secs } => format!(
                "The user did not answer the last question. Keebye will not show another \
                 for {secs} more seconds; carry on without asking."
            ),
            Refusal::TooMany { secs } => format!(
                "Keebye has shown the user {MAX_PER_WINDOW} questions in ten minutes and will \
                 not show another for {secs} more seconds; carry on without asking."
            ),
            Refusal::Muted => "The user dismissed two questions in a row, so Keebye has \
                stopped taking questions until the user allows them again. Do not ask again."
                .to_string(),
        }
    }
}

/// How often questions may be shown. Time is passed in, in milliseconds on
/// any steady clock.
///
/// Three rules, each against an agent that keeps asking so as to capture
/// what the user dictates:
///
/// - after a question is dismissed or times out, none is shown for
///   [`COOLDOWN_MS`];
/// - at most [`MAX_PER_WINDOW`] questions are shown in any [`WINDOW_MS`];
/// - two dismissals in a row inside one window turn asking off until
///   [`Limiter::reset`] (the user switches the setting off and on, or
///   restarts). The saved setting is not changed. An answer between the two
///   dismissals starts the count again; a timeout does not.
#[derive(Debug, Default)]
pub struct Limiter {
    /// When each question of the current window was shown.
    shown: Vec<u64>,
    /// No question before this time.
    quiet_until: Option<u64>,
    /// The last dismissal with no answer since.
    dismissed_at: Option<u64>,
    muted: bool,
}

impl Limiter {
    /// Whether a question may be shown at `now_ms`.
    pub fn check(&mut self, now_ms: u64) -> Result<(), Refusal> {
        if self.muted {
            return Err(Refusal::Muted);
        }
        let secs = |until: u64| until.saturating_sub(now_ms).div_ceil(1_000).max(1);
        if let Some(until) = self.quiet_until.filter(|&until| now_ms < until) {
            return Err(Refusal::CoolingDown { secs: secs(until) });
        }
        self.shown
            .retain(|&at| now_ms.saturating_sub(at) < WINDOW_MS);
        if self.shown.len() >= MAX_PER_WINDOW {
            return Err(Refusal::TooMany {
                secs: secs(self.shown[0] + WINDOW_MS),
            });
        }
        Ok(())
    }

    /// A question was shown at `now_ms`.
    pub fn shown(&mut self, now_ms: u64) {
        self.shown.push(now_ms);
    }

    /// A shown question ended at `now_ms`. True when this ending turned
    /// asking off (the second dismissal in a row).
    pub fn ended(&mut self, ending: Ending, now_ms: u64) -> bool {
        match ending {
            Ending::Answered => self.dismissed_at = None,
            Ending::Withdrawn => {}
            Ending::TimedOut => self.quiet_until = Some(now_ms + COOLDOWN_MS),
            Ending::Dismissed => {
                self.quiet_until = Some(now_ms + COOLDOWN_MS);
                let again = self
                    .dismissed_at
                    .is_some_and(|before| now_ms.saturating_sub(before) < WINDOW_MS);
                self.dismissed_at = Some(now_ms);
                if again && !self.muted {
                    self.muted = true;
                    return true;
                }
            }
        }
        false
    }

    /// Whether two dismissals have turned asking off.
    pub fn muted(&self) -> bool {
        self.muted
    }

    /// The user allowed questions again: forget everything.
    pub fn reset(&mut self) {
        *self = Limiter::default();
    }
}

/// The question as it will be shown, on one line. `None` when nothing
/// readable is left or it is longer than [`MAX_QUESTION_CHARS`].
pub fn clean_question(raw: &str) -> Option<String> {
    let flat: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let mut words = flat.split_whitespace();
    let mut line = String::new();
    if let Some(first) = words.next() {
        line.push_str(first);
    }
    for word in words {
        line.push(' ');
        line.push_str(word);
    }
    (1..=MAX_QUESTION_CHARS)
        .contains(&line.chars().count())
        .then_some(line)
}

/// The wait for an answer, in seconds: the default when not given, otherwise
/// held between [`MIN_TIMEOUT_SECS`] and [`MAX_TIMEOUT_SECS`].
pub fn clamp_timeout(requested: Option<i64>) -> u64 {
    match requested {
        None => DEFAULT_TIMEOUT_SECS,
        Some(secs) if secs <= MIN_TIMEOUT_SECS as i64 => MIN_TIMEOUT_SECS,
        Some(secs) => (secs as u64).min(MAX_TIMEOUT_SECS),
    }
}

/// Whether a `Host` header names exactly this listener.
pub fn host_allowed(header: Option<&str>, port: u16) -> bool {
    header.is_some_and(|host| host == format!("127.0.0.1:{port}"))
}

/// How a question ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The user dictated this.
    Answered(String),
    /// The user dismissed the question from the pill.
    Dismissed,
    /// Nobody answered in time.
    TimedOut,
    /// Another question was already waiting.
    Busy,
    /// The `agents_can_ask` setting is off.
    TurnedOff,
    /// Secure input is on, so the hotkey cannot be heard.
    SecureInput,
    /// Keebye could not be reached at all (decided by the stdio bridge).
    NotRunning,
    /// Anything else, with its own sentence.
    Failed(String),
}

impl Outcome {
    /// The word for this ending in the listener's JSON reply.
    pub fn wire(&self) -> &'static str {
        match self {
            Outcome::Answered(_) => "answered",
            Outcome::Dismissed => "dismissed",
            Outcome::TimedOut => "timed_out",
            Outcome::Busy => "busy",
            Outcome::TurnedOff => "off",
            Outcome::SecureInput => "secure_input",
            Outcome::NotRunning => "not_running",
            Outcome::Failed(_) => "failed",
        }
    }

    /// Read a listener reply back. `text` is the answer, or the sentence of a
    /// failure.
    pub fn from_wire(word: &str, text: Option<&str>) -> Option<Outcome> {
        Some(match word {
            "answered" => Outcome::Answered(text?.to_string()),
            "dismissed" => Outcome::Dismissed,
            "timed_out" => Outcome::TimedOut,
            "busy" => Outcome::Busy,
            "off" => Outcome::TurnedOff,
            "secure_input" => Outcome::SecureInput,
            "not_running" => Outcome::NotRunning,
            "failed" => Outcome::Failed(text?.to_string()),
            _ => return None,
        })
    }

    /// The answer, or the one sentence the agent reads instead.
    pub fn into_result(self) -> Result<String, String> {
        let sentence = match self {
            Outcome::Answered(text) => return Ok(text),
            Outcome::Dismissed => "The user dismissed the question.",
            Outcome::TimedOut => "The question timed out before the user answered.",
            Outcome::Busy => "Keebye is busy with another question.",
            Outcome::TurnedOff => "Asking by voice is turned off in Keebye.",
            Outcome::SecureInput => {
                "Keebye cannot take a spoken answer while a password field or secure input is active."
            }
            Outcome::NotRunning => "Keebye is not running.",
            Outcome::Failed(sentence) => return Err(sentence),
        };
        Err(sentence.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Question `id`, shown at 10 s.
    fn shown(id: u64) -> Option<Pending> {
        Some(Pending {
            id: QuestionId(id),
            since_ms: 10_000,
        })
    }

    #[test]
    fn a_plain_dictation_answers_the_waiting_question() {
        assert_eq!(
            route(Gesture::Dictate, shown(7), 20_000),
            Destination::Answer(QuestionId(7))
        );
    }

    #[test]
    fn with_no_question_a_dictation_is_pasted() {
        assert_eq!(route(Gesture::Dictate, None, 20_000), Destination::Paste);
    }

    #[test]
    fn send_to_factory_never_becomes_an_answer() {
        assert_eq!(
            route(Gesture::SendToFactory, shown(1), 20_000),
            Destination::Factory
        );
        assert_eq!(
            route(Gesture::SendToFactory, None, 20_000),
            Destination::Factory
        );
    }

    #[test]
    fn a_question_that_only_just_appeared_does_not_take_the_dictation() {
        // The key was already going down as the question was shown.
        for now in [10_000, 10_040, 10_000 + MIN_SHOWN_MS - 1] {
            assert_eq!(
                route(Gesture::Dictate, shown(3), now),
                Destination::Paste,
                "{now}"
            );
        }
        assert_eq!(
            route(Gesture::Dictate, shown(3), 10_000 + MIN_SHOWN_MS),
            Destination::Answer(QuestionId(3))
        );
        // A clock that reads earlier than the question is not "long enough".
        assert_eq!(route(Gesture::Dictate, shown(3), 9_000), Destination::Paste);
    }

    #[test]
    fn only_a_confirmed_card_can_claim_a_recording_after_its_own_grace_period() {
        let mut slot = Slot::default();
        let id = slot.admit("first").unwrap();
        assert_eq!(slot.pending(), Some(id));
        // A missing event listener, or a pill that never got to draw it.
        assert_eq!(
            route(Gesture::Dictate, slot.waiting(), 60_000),
            Destination::Paste
        );
        assert!(slot.set_visible(id, true, 61_000));
        assert!(slot.set_visible(id, true, 61_100));
        assert_eq!(
            route(Gesture::Dictate, slot.waiting(), 61_000 + MIN_SHOWN_MS - 1),
            Destination::Paste
        );
        assert_eq!(
            route(Gesture::Dictate, slot.waiting(), 61_000 + MIN_SHOWN_MS),
            Destination::Answer(id)
        );
        assert!(slot.set_visible(id, false, 70_000));
        assert_eq!(slot.waiting(), None);
        assert!(slot.set_visible(id, true, 75_000));
        assert_eq!(
            route(Gesture::Dictate, slot.waiting(), 75_001),
            Destination::Paste
        );
        assert_eq!(slot.take(id), Some("first"));
        let next = slot.admit("second").unwrap();
        assert!(!slot.set_visible(id, true, 76_000));
        assert_eq!(slot.waiting(), None);
        assert!(slot.set_visible(next, true, 80_000));
        assert!(!slot.set_visible(id, false, 81_000));
        assert_eq!(slot.waiting().unwrap().id, next);
    }

    #[test]
    fn a_question_being_answered_does_not_time_out() {
        let mut slot = Slot::default();
        let id = slot.admit("q").unwrap();
        assert!(slot.set_visible(id, true, 5_000));
        assert_eq!(
            slot.waiting(),
            Some(Pending {
                id,
                since_ms: 5_000
            })
        );
        // The answer's recording starts; the deadline passes during it.
        assert!(slot.hold(id));
        assert_eq!(slot.expire(id, 0), Expiry::Held);
        assert_eq!(slot.expire(id, 90_000), Expiry::Held);
        assert_eq!(slot.pending(), Some(id));
        // The answer arrives late and is still delivered.
        assert_eq!(slot.take(id), Some("q"));
        assert_eq!(slot.expire(id, 90_000), Expiry::Gone);
    }

    #[test]
    fn a_cancelled_answer_lets_the_timeout_apply_again() {
        let mut slot = Slot::default();
        let id = slot.admit("q").unwrap();
        slot.hold(id);
        slot.release(id);
        assert_eq!(slot.expire(id, 10), Expiry::Expired("q"));
        assert_eq!(slot.pending(), None);
    }

    #[test]
    fn a_hold_ends_with_the_longest_recording_there_can_be() {
        let mut slot = Slot::default();
        let id = slot.admit("q").unwrap();
        slot.hold(id);
        assert_eq!(HOLD_LIMIT_MS, 360_000);
        assert_eq!(slot.expire(id, HOLD_LIMIT_MS), Expiry::Held);
        assert_eq!(slot.expire(id, HOLD_LIMIT_MS + 1), Expiry::Expired("q"));
    }

    #[test]
    fn a_review_holds_the_question_after_the_recording() {
        let mut slot = Slot::default();
        let id = slot.admit("q").unwrap();
        slot.hold(id);
        slot.review(id, true);
        slot.release(id);
        assert_eq!(slot.expire(id, HOLD_LIMIT_MS), Expiry::Held);
        slot.review(id, false);
        assert_eq!(slot.expire(id, 0), Expiry::Expired("q"));
        // Neither a review that ended with its question nor one of an earlier
        // question holds the next.
        let id = slot.admit("q").unwrap();
        slot.review(id, true);
        assert_eq!(slot.expire(id, HOLD_LIMIT_MS + 1), Expiry::Expired("q"));
        let next = slot.admit("next").unwrap();
        slot.review(id, true);
        assert_eq!(slot.expire(next, 0), Expiry::Expired("next"));
    }

    #[test]
    fn a_hold_belongs_to_one_question_only() {
        let mut slot = Slot::default();
        let first = slot.admit("first").unwrap();
        slot.hold(first);
        // Dismissed mid-recording, and another question arrives.
        assert_eq!(slot.take_any(), Some("first"));
        let second = slot.admit("second").unwrap();
        assert!(!slot.hold(first), "the old recording holds nothing");
        slot.release(first);
        assert_eq!(slot.expire(second, 0), Expiry::Expired("second"));
        assert_eq!(slot.expire(first, 0), Expiry::Gone);
    }

    #[test]
    fn an_answer_to_a_question_that_went_away_is_kept_only_in_history() {
        const GONE: &str = "That question is no longer waiting. ";
        let kept = orphaned(true, true, || true);
        assert_eq!(
            kept,
            format!("{GONE}Your answer was saved to history.").as_str()
        );
        for (at_start, now) in [(true, false), (false, true), (false, false)] {
            let dropped = orphaned(at_start, now, || panic!("history is off"));
            assert_eq!(
                dropped,
                format!("{GONE}Your answer was not sent.").as_str(),
                "{at_start} {now}"
            );
        }
    }

    #[test]
    fn an_answer_that_could_not_be_saved_is_not_reported_as_saved() {
        let lost = orphaned(true, true, || false);
        assert!(lost.starts_with("That question is no longer waiting. "));
        assert!(!lost.contains("saved to history"), "{lost}");
    }

    // -- how often an agent may ask -------------------------------------------

    #[test]
    fn a_dismissal_or_a_timeout_is_followed_by_a_cooldown() {
        for ending in [Ending::Dismissed, Ending::TimedOut] {
            let mut limiter = Limiter::default();
            assert_eq!(limiter.check(0), Ok(()));
            limiter.shown(0);
            assert!(!limiter.ended(ending, 10_000));
            assert_eq!(
                limiter.check(10_001),
                Err(Refusal::CoolingDown { secs: 30 }),
                "{ending:?}"
            );
            assert_eq!(limiter.check(39_500), Err(Refusal::CoolingDown { secs: 1 }));
            assert_eq!(limiter.check(40_000), Ok(()));
        }
    }

    #[test]
    fn an_answer_or_a_hang_up_is_followed_by_no_cooldown() {
        for ending in [Ending::Answered, Ending::Withdrawn] {
            let mut limiter = Limiter::default();
            limiter.shown(0);
            limiter.ended(ending, 5_000);
            assert_eq!(limiter.check(5_001), Ok(()), "{ending:?}");
        }
    }

    #[test]
    fn six_questions_in_ten_minutes_is_the_most() {
        let mut limiter = Limiter::default();
        // Asked and hung up at once, over and over: no cooldown to slow it.
        for n in 0..MAX_PER_WINDOW as u64 {
            let now = n * 1_000;
            assert_eq!(limiter.check(now), Ok(()), "question {n}");
            limiter.shown(now);
            limiter.ended(Ending::Withdrawn, now + 10);
        }
        assert_eq!(limiter.check(6_000), Err(Refusal::TooMany { secs: 594 }));
        assert_eq!(
            limiter.check(WINDOW_MS - 1),
            Err(Refusal::TooMany { secs: 1 })
        );
        // The first one leaves the window and makes room for one more.
        assert_eq!(limiter.check(WINDOW_MS), Ok(()));
        limiter.shown(WINDOW_MS);
        assert!(limiter.check(WINDOW_MS + 1).is_err());
        assert_eq!(limiter.check(WINDOW_MS + 1_000), Ok(()));
    }

    #[test]
    fn two_dismissals_in_a_row_turn_asking_off_until_reset() {
        let mut limiter = Limiter::default();
        limiter.shown(0);
        assert!(!limiter.ended(Ending::Dismissed, 1_000));
        // A timeout in between is not the user answering.
        limiter.shown(40_000);
        assert!(!limiter.ended(Ending::TimedOut, 50_000));
        limiter.shown(90_000);
        assert!(limiter.ended(Ending::Dismissed, 91_000), "the second one");
        assert!(limiter.muted());
        for later in [91_001, 200_000, 100 * WINDOW_MS] {
            assert_eq!(limiter.check(later), Err(Refusal::Muted));
        }
        limiter.reset();
        assert!(!limiter.muted());
        assert_eq!(limiter.check(91_002), Ok(()));
    }

    #[test]
    fn an_answer_between_two_dismissals_starts_the_count_again() {
        let mut limiter = Limiter::default();
        limiter.shown(0);
        limiter.ended(Ending::Dismissed, 1_000);
        limiter.shown(40_000);
        limiter.ended(Ending::Answered, 45_000);
        limiter.shown(50_000);
        assert!(!limiter.ended(Ending::Dismissed, 51_000));
        assert!(!limiter.muted());
    }

    #[test]
    fn dismissals_more_than_a_window_apart_are_not_in_a_row() {
        let mut limiter = Limiter::default();
        limiter.shown(0);
        limiter.ended(Ending::Dismissed, 1_000);
        limiter.shown(1_000 + WINDOW_MS);
        assert!(!limiter.ended(Ending::Dismissed, 1_000 + WINDOW_MS));
        assert!(!limiter.muted());
    }

    #[test]
    fn every_refusal_is_a_sentence_for_the_agent() {
        assert!(Refusal::CoolingDown { secs: 12 }
            .sentence()
            .contains("12 more seconds"));
        assert!(Refusal::TooMany { secs: 90 }
            .sentence()
            .contains("6 questions"));
        assert!(Refusal::Muted.sentence().contains("Do not ask again"));
    }

    #[test]
    fn the_muted_notice_uses_the_names_on_the_dashboard() {
        let html = include_str!("../../../settings.html");
        let named = |before: &str, after: &str| {
            let (_, rest) = html.split_once(before).expect(before);
            rest.split_once(after).expect(after).0
        };
        let switch = named("for=\"agents-can-ask\">", "</label>");
        let page = named("id=\"tab-integrations\" role=\"tab\" aria-label=\"", "\"");
        assert!(
            MUTED_NOTICE.contains(&format!("switch \"{switch}\" off and on in {page},")),
            "{switch}, {page}: {MUTED_NOTICE}"
        );
    }

    #[test]
    fn the_page_gives_codex_time_for_the_longest_answer() {
        let html = include_str!("../../../settings.html");
        let (_, rest) = html.split_once("tool_timeout_sec = ").unwrap();
        let secs = MAX_TIMEOUT_SECS + HOLD_LIMIT_MS / 1000 + 20;
        assert_eq!(rest.split_once('<').unwrap().0, secs.to_string());
    }

    #[test]
    fn only_one_question_waits_at_a_time() {
        let mut slot = Slot::default();
        let first = slot.admit("first").unwrap();
        assert_eq!(slot.admit("second"), Err("second"));
        assert_eq!(slot.pending(), Some(first));
        assert_eq!(slot.peek(), Some(&"first"));
        assert_eq!(slot.take(first), Some("first"));
        assert_eq!(slot.pending(), None);
        assert!(slot.admit("third").is_ok());
    }

    #[test]
    fn an_earlier_questions_id_cannot_end_a_later_one() {
        let mut slot = Slot::default();
        let first = slot.admit("first").unwrap();
        assert_eq!(slot.take_any(), Some("first"));
        let second = slot.admit("second").unwrap();
        assert_ne!(first, second);
        assert_eq!(slot.take(first), None, "a late answer or timeout");
        assert_eq!(slot.pending(), Some(second));
        assert_eq!(slot.take(second), Some("second"));
        assert_eq!(slot.take(second), None, "already ended");
        assert_eq!(slot.take_any(), None);
    }

    #[test]
    fn questions_are_flattened_to_one_line() {
        assert_eq!(
            clean_question("  Which\tbranch\r\n should I\u{0007} use? ").as_deref(),
            Some("Which branch should I use?")
        );
        assert_eq!(clean_question(""), None);
        assert_eq!(clean_question(" \n\t "), None);
    }

    #[test]
    fn markup_is_kept_as_the_characters_it_is() {
        // Shown with `textContent`, never parsed; nothing is stripped here.
        assert_eq!(
            clean_question("<img src=x onerror=alert(1)>").as_deref(),
            Some("<img src=x onerror=alert(1)>")
        );
    }

    #[test]
    fn a_question_over_500_characters_is_refused_not_cut() {
        assert_eq!(clean_question(&"é".repeat(MAX_QUESTION_CHARS + 1)), None);
        let exact = "é".repeat(MAX_QUESTION_CHARS);
        assert_eq!(clean_question(&exact).unwrap(), exact);
        // Only what would be shown is counted.
        let spaced = format!("{}\r\n\r\n", "a ".repeat(MAX_QUESTION_CHARS / 2));
        assert!(clean_question(&spaced).is_some());
    }

    #[test]
    fn timeouts_default_to_two_minutes_and_stay_in_range() {
        assert_eq!(clamp_timeout(None), 120);
        assert_eq!(clamp_timeout(Some(45)), 45);
        assert_eq!(clamp_timeout(Some(10)), 10);
        assert_eq!(clamp_timeout(Some(600)), 600);
        assert_eq!(clamp_timeout(Some(3)), 10);
        assert_eq!(clamp_timeout(Some(-5)), 10);
        assert_eq!(clamp_timeout(Some(i64::MIN)), 10);
        assert_eq!(clamp_timeout(Some(86_400)), 600);
        assert_eq!(clamp_timeout(Some(i64::MAX)), 600);
    }

    #[test]
    fn only_the_listeners_own_loopback_host_is_allowed() {
        assert!(host_allowed(Some("127.0.0.1:4821"), 4821));
        for host in [
            "localhost:4821",
            "127.0.0.1",
            "127.0.0.1:4822",
            "127.0.0.1:4821.evil.example",
            "evil.example:4821",
            "[::1]:4821",
            " 127.0.0.1:4821",
            "",
        ] {
            assert!(!host_allowed(Some(host), 4821), "{host}");
        }
        assert!(!host_allowed(None, 4821));
    }

    #[test]
    fn every_ending_survives_the_wire() {
        for outcome in [
            Outcome::Answered("use the staging branch".into()),
            Outcome::Dismissed,
            Outcome::TimedOut,
            Outcome::Busy,
            Outcome::TurnedOff,
            Outcome::SecureInput,
            Outcome::NotRunning,
            Outcome::Failed("Keebye could not take the question.".into()),
        ] {
            let text = match &outcome {
                Outcome::Answered(t) | Outcome::Failed(t) => Some(t.as_str()),
                _ => None,
            };
            assert_eq!(Outcome::from_wire(outcome.wire(), text), Some(outcome));
        }
        assert_eq!(Outcome::from_wire("answered", None), None);
        assert_eq!(Outcome::from_wire("something_else", None), None);
    }

    #[test]
    fn only_an_answer_is_a_success() {
        assert_eq!(
            Outcome::Answered("yes".into()).into_result(),
            Ok("yes".to_string())
        );
        assert_eq!(
            Outcome::Dismissed.into_result(),
            Err("The user dismissed the question.".to_string())
        );
        assert_eq!(
            Outcome::TimedOut.into_result(),
            Err("The question timed out before the user answered.".to_string())
        );
        assert_eq!(
            Outcome::Busy.into_result(),
            Err("Keebye is busy with another question.".to_string())
        );
        assert_eq!(
            Outcome::TurnedOff.into_result(),
            Err("Asking by voice is turned off in Keebye.".to_string())
        );
        assert_eq!(
            Outcome::NotRunning.into_result(),
            Err("Keebye is not running.".to_string())
        );
        assert!(Outcome::SecureInput.into_result().is_err());
        assert_eq!(
            Outcome::Failed("x".into()).into_result(),
            Err("x".to_string())
        );
    }
}
