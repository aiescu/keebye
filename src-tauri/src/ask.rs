//! Ask by voice, app side: the waiting question and the loopback listener a
//! local agent's question arrives on.
//!
//! An agent does not talk to Keebye directly. It launches `keebye mcp`
//! ([`crate::mcp_stdio`]), a small stdio MCP server, and that process forwards
//! each `ask_user_by_voice` call here. While the `agents_can_ask` setting is
//! on, Keebye listens on `127.0.0.1` at a random free port and advertises it in
//! `<app support>/com.keebye.app/integrations/ask.json`, written 0600 inside a
//! 0700 folder. Its payload looks like this.
//!
//! ```json
//! {"version": 1, "url": "http://127.0.0.1:<port>/ask", "token": "…"}
//! ```
//!
//! The token is 32 random bytes, new for every listener. Turning the setting
//! off, or quitting, stops the listener, removes the file and ends a waiting
//! question.
//!
//! **A file left behind.** A crash leaves `ask.json` naming a port nobody
//! owns (the next launch rewrites or removes it, but until then it is
//! there). Any process can then bind that port and wait for a bridge to
//! post it the token and the question. So the bridge first asks whoever
//! listens to prove it is Keebye: `POST /hello` with a fresh random
//! `{"nonce": …}` and no token, answered by `{"proof": …}`, the SHA-256 of
//! the token, a colon and the nonce ([`proof`]). Only the process that
//! wrote the file knows the token, so only it can answer; anything else,
//! including a listener that says yes to everything, is "Keebye is not
//! running" and is sent neither the token nor the question. What is left:
//! the check and the question are two requests, so a process that takes
//! the port in the milliseconds between them (Keebye quitting exactly
//! then) receives the bearer token and the question; and a process that
//! binds a stale port learns that a bridge tried, and one random nonce.
//! The endpoint itself gives nothing away: a proof for a nonce of the
//! caller's choosing does not reveal a 32-byte random token.
//!
//! **How often.** [`Desk::ask`] puts every question past
//! `keebye_core::ask::Limiter` before showing it: a cooldown after a
//! dismissal or a timeout, at most six questions in ten minutes, and asking
//! switched off for the rest of the session after two dismissals in a row
//! (the user is told how to switch it back on; the saved setting is not
//! touched, and [`Desk::close`], which is what toggling the setting or
//! restarting does, forgets it). A question that is refused is not shown,
//! and its caller gets `failed` with the reason. Together with the minimum
//! time a question must show before a recording answers it, this is what
//! stops an agent that has been talked into it from asking in a loop and
//! collecting everything the user dictates.
//!
//! One request: `POST /ask` with `Authorization: Bearer <token>` and a JSON
//! body `{"question": "…", "timeout_seconds": 120}` of at most 16 KB. The
//! response is held open until the question ends and is always
//! `200 {"outcome": …}`: `answered` with the dictated `text`, or `dismissed`,
//! `timed_out`, `busy`, `off`, `secure_input` with a plain `message`. A request
//! that is not allowed to ask at all gets `{"error": …}` instead: 403 for a
//! `Host` other than `127.0.0.1:<port>` or any `Origin` header (a browser
//! always sends one on a cross-site POST, the bridge never does), 401 for a
//! missing or wrong token, 413 over 16 KB, 400 for a body that is not a
//! question. The checks are decisions in [`keebye_core::ask`].
//!
//! The waiting question is state of the app, not of a webview. [`Desk`] holds
//! at most one, with the channel back to the request that asked it, so an
//! answer can only ever reach its own caller. The session worker asks the desk
//! whether a card had been displayed long enough at key-down and, if so,
//! returns ordinary transcripts with [`Desk::answer`]. Translated replies,
//! and those whose start had to wait for the microphone, remain drafts until
//! approved in the dashboard
//! (see `Answerer` in `keebye_core::session`). A question ends when it is
//! answered, dismissed from the pill or tray, timed out, or when its caller hangs up;
//! cancelling a recording does not end it.
//!
//! **An answer in flight.** The destination is fixed when the recording
//! starts, but the answer exists only once it is transcribed. A timeout that
//! fell in between used to end the question, and the user's words then
//! reached neither the agent nor anything else. While the answer is being
//! recorded the session holds the question ([`Desk::hold`]) and the timeout
//! waits ([`Desk::time_out`]), checking again every [`HOLD_POLL`], for at
//! most the longest recording and a minute to transcribe it
//! (`keebye_core::ask::HOLD_LIMIT_MS`). An answer the user has to approve
//! first holds it as well (`review`). A hold does not stop the user
//! dismissing the question, or the agent hanging up; the answer then finds
//! no question, is saved to history if history is on, is not pasted, and the
//! user is told (`keebye_core::ask::orphaned`, carried out by `AppAnswerer`).
//! The same goes for a draft whose question times out or whose agent hangs up
//! ([`Host::unsent`]). One the user dismisses is dropped.
//!
//! What the user sees goes through [`Host`]: the app's implementation emits
//! `ask-question` to the pill and, while a question waits, enlarges the pill
//! window so all of the question can be read. The question is untrusted text
//! from an agent. It is on one line of at most 500 characters when it gets
//! here and the pill sets it with `textContent`.
//!
//! **Clicks.** The pill window is click-through, and the question card needs
//! one click: its dismiss button. The window API in use (Tauri's
//! `set_ignore_cursor_events`) is all or nothing for a window; there is no
//! per-region hit testing. If the whole enlarged window took clicks, a large
//! patch of mostly transparent screen would swallow them for as long as a
//! question waited, up to ten minutes. So while a question shows, a
//! `keebye-ask-hit` thread reads the cursor position every [`HIT_POLL`] and
//! the window takes clicks only while the cursor is over the card's own
//! rectangle ([`over_card`]); everywhere else it stays click-through. The
//! pill says where that is once it has painted the card; until then it may
//! be anywhere above the pill ([`ABOVE_PILL`]). If the cursor cannot be read
//! the whole window takes clicks: being able to dismiss matters more. The
//! enlarged window is never narrower than the pill's own
//! (`overlay::PILL_WIDTH`), which shows the live preview and error sentences
//! and would otherwise be clipped by a question.
//!
//! Privacy: the token, the question and the answer are never logged.

use std::io;
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use keebye_core::ask::{self, Ending, Limiter, Outcome, QuestionId, Slot};
use keebye_core::gesture::Gesture;
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

use crate::local_ipc;

pub(crate) mod review;

/// Discovery file inside the current profile’s integrations folder.
pub const DISCOVERY_FILE: &str = "ask.json";
/// Overrides the discovery file's path, for tests and probes.
pub const DISCOVERY_ENV: &str = "KEEBYE_ASK_FILE";
/// Event the pill listens to: `{ question: string | null }`.
pub const QUESTION_EVENT: &str = "ask-question";
/// Event for every window: whether the next dictation goes to a question.
const PENDING_EVENT: &str = "question-pending";

/// What the desk needs from the app around it. Implementations must not call
/// back into the [`Desk`]: [`Host::show`] runs while the desk is locked, so
/// that "shown" and "cleared" can never arrive out of order.
pub trait Host: Send + Sync + 'static {
    /// Whether the `agents_can_ask` setting is on right now.
    fn enabled(&self) -> bool;
    /// Current session generation, only while this account may use agent tools.
    fn question_epoch(&self) -> Option<u64>;
    /// What the agent is told while there is no such session.
    fn needs_pro(&self) -> &'static str {
        NEEDS_PRO
    }
    /// Whether secure input is active (the hotkey cannot be heard).
    fn secure_input(&self) -> bool;
    /// The waiting question changed: `Some` to show it, `None` when it ended.
    fn show(&self, question: Option<&str>);
    /// Whether the next dictation goes to the waiting question. It does not
    /// before the card has been seen for a moment ([`ask::MIN_SHOWN_MS`]) or
    /// while a reply is reviewed. Runs while the desk is locked, like
    /// [`Host::show`].
    fn takes_dictation(&self, _takes: bool) {}
    /// Only the settings window can read the reply. Never include it in events.
    fn review_changed(&self, _open: bool) {}
    /// The question ended before the user approved this reply: its time ran
    /// out or the agent hung up. Called with the desk unlocked.
    fn unsent(&self, _review: review::Review) {}
    /// Something the user should be told about asking itself (it was just
    /// switched off for the session).
    fn notice(&self, _message: &str) {}
}

/// What the agent is told when the account is not Pro.
pub const NEEDS_PRO: &str = "Asking by voice needs Keebye Pro.";

/// A question and the way back to the request that asked it.
struct Waiting {
    owner: u64,
    question: String,
    reply: oneshot::Sender<Outcome>,
    review: Option<review::Review>,
}

/// How often a timeout that found its question held looks again.
const HOLD_POLL: Duration = Duration::from_millis(250);

/// The waiting question and the record of how often one has been shown,
/// under one lock so "may it be shown" and "it is shown" are one step.
#[derive(Default)]
struct Asked {
    slot: Slot<Waiting>,
    limiter: Limiter,
}

/// The one question that may be waiting for a dictated answer.
pub struct Desk {
    host: Arc<dyn Host>,
    state: Mutex<Asked>,
    /// The desk's clock ([`Desk::now_ms`]).
    clock: Box<dyn Fn() -> u64 + Send + Sync>,
    /// Admission allows one gesture at a time. Stamp the real key-down
    /// before the recording worker can be delayed by other work.
    pressed_ms: std::sync::atomic::AtomicU64,
}

impl Desk {
    pub fn new(host: Arc<dyn Host>) -> Arc<Desk> {
        let anchor = std::time::Instant::now();
        Desk::with_clock(host, move || anchor.elapsed().as_millis() as u64)
    }

    /// A desk that reads the time, in milliseconds, from `clock`. For tests
    /// of what depends on minutes going by.
    pub fn with_clock(
        host: Arc<dyn Host>,
        clock: impl Fn() -> u64 + Send + Sync + 'static,
    ) -> Arc<Desk> {
        Arc::new(Desk {
            host,
            state: Mutex::new(Asked::default()),
            clock: Box::new(clock),
            pressed_ms: std::sync::atomic::AtomicU64::new(0),
        })
    }

    /// Milliseconds on the clock questions are stamped with.
    pub fn now_ms(&self) -> u64 {
        (self.clock)()
    }

    pub(crate) fn key_down(&self) {
        self.pressed_ms
            .store(self.now_ms(), std::sync::atomic::Ordering::Release);
    }

    pub(crate) fn pressed_ms(&self) -> u64 {
        self.pressed_ms.load(std::sync::atomic::Ordering::Acquire)
    }

    fn state(&self) -> std::sync::MutexGuard<'_, Asked> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn allowed(&self, owner: u64) -> bool {
        self.host.enabled() && self.host.question_epoch() == Some(owner)
    }

    // A card can outlive a login or plan change. Check at the point of use,
    // even if the notification hasn't arrived or the webview is asleep.
    fn current(&self) -> std::sync::MutexGuard<'_, Asked> {
        let mut state = self.state();
        if state.slot.peek().is_some_and(|q| !self.allowed(q.owner)) {
            if let Some(waiting) = state.slot.take_any() {
                state.limiter.ended(Ending::Withdrawn, self.now_ms());
                self.ended();
                let _ = waiting.reply.send(Outcome::TurnedOff);
            }
        }
        state
    }

    /// Runs while the desk is locked.
    fn ended(&self) {
        self.host.show(None);
        self.host.takes_dictation(false);
    }

    pub(crate) fn refresh_access(&self) {
        drop(self.current());
    }

    /// Put a question (already cleaned) to the user. `Err` is the reason it
    /// was not shown at all.
    pub fn ask(
        &self,
        question: String,
    ) -> Result<(QuestionId, oneshot::Receiver<Outcome>), Outcome> {
        // Before the setting: switching it on would not help a Free account.
        let owner = self
            .host
            .question_epoch()
            .ok_or_else(|| Outcome::Failed(self.host.needs_pro().to_string()))?;
        if !self.host.enabled() {
            return Err(Outcome::TurnedOff);
        }
        if self.host.secure_input() {
            return Err(Outcome::SecureInput);
        }
        let (reply, answer) = oneshot::channel();
        let now = self.now_ms();
        let mut state = self.current();
        if !self.allowed(owner) {
            return Err(Outcome::TurnedOff);
        }
        if state.slot.pending().is_some() {
            return Err(Outcome::Busy);
        }
        // Asked too soon or too often: not shown at all.
        state
            .limiter
            .check(now)
            .map_err(|refusal| Outcome::Failed(refusal.sentence()))?;
        let id = state
            .slot
            .admit(Waiting {
                owner,
                question,
                reply,
                review: None,
            })
            .map_err(|_| Outcome::Busy)?;
        state.limiter.shown(now);
        self.host
            .show(state.slot.peek().map(|waiting| waiting.question.as_str()));
        Ok((id, answer))
    }

    /// The waiting question's identifier (asked when a recording starts).
    pub fn pending(&self) -> Option<QuestionId> {
        self.current().slot.pending()
    }

    /// The waiting question and when it was shown (asked when a recording
    /// starts, to decide whether that recording answers it).
    pub fn waiting(&self) -> Option<ask::Pending> {
        self.current().slot.waiting()
    }

    fn card(&self) -> Option<QuestionCard> {
        let state = self.current();
        Some(QuestionCard {
            id: state.slot.pending()?.0,
            question: state.slot.peek()?.question.clone(),
            review: state.slot.peek()?.review.is_some(),
        })
    }

    fn set_visible(self: &Arc<Self>, id: QuestionId, visible: bool) -> bool {
        let mut state = self.current();
        if visible && state.slot.peek().is_some_and(|q| q.review.is_some()) {
            return false;
        }
        let current = state.slot.set_visible(id, visible, self.now_ms());
        if current && !visible {
            self.host.takes_dictation(false);
        } else if current {
            let desk = self.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(Duration::from_millis(ask::MIN_SHOWN_MS)).await;
                // It may have ended by now, or another one is on the screen.
                let state = desk.current();
                if desk.answers_now(&state) {
                    desk.host.takes_dictation(true);
                }
            });
        }
        current
    }

    fn answers_now(&self, state: &Asked) -> bool {
        let press = ask::route(Gesture::Dictate, state.slot.waiting(), self.now_ms());
        press != ask::Destination::Paste
    }

    /// Whether a dictation that starts now answers the waiting question.
    pub fn takes_dictation(&self) -> bool {
        self.answers_now(&self.current())
    }

    /// A recording that answers `id` has started: `id` does not time out
    /// until [`Desk::release`].
    pub fn hold(&self, id: QuestionId) -> bool {
        let mut state = self.current();
        !state.slot.peek().is_some_and(|q| q.review.is_some()) && state.slot.hold(id)
    }

    /// The recording that was answering `id` is over.
    pub fn release(&self, id: QuestionId) {
        self.state().slot.release(id);
    }

    /// The waiting question's text (for a pill that booted late).
    pub fn question(&self) -> Option<String> {
        self.current()
            .slot
            .peek()
            .map(|waiting| waiting.question.clone())
    }

    /// Deliver the dictated answer to `id`'s caller; false when that question
    /// already ended, or has a draft to approve first.
    pub fn answer(&self, id: QuestionId, text: &str) -> bool {
        let mut state = self.current();
        if state.slot.get_mut(id).is_none_or(|q| q.review.is_some()) {
            return false;
        }
        let answered = Outcome::Answered(text.to_string());
        self.finish_locked(&mut state, Some(answered), Ending::Answered)
    }

    /// `id`'s caller hung up. Held or not: nobody is left to answer.
    pub fn expire(&self, id: QuestionId) -> bool {
        let mut state = self.current();
        let Some(waiting) = state.slot.get_mut(id) else {
            return false;
        };
        let review = waiting.review.take();
        self.finish_locked(&mut state, None, Ending::Withdrawn);
        drop(state);
        if let Some(review) = review {
            self.host.unsent(review);
        }
        true
    }

    /// `id` is `overdue_ms` past its deadline. It ends unless an answer to
    /// it is being recorded or reviewed (`Held`: come back in [`HOLD_POLL`]).
    pub fn time_out(&self, id: QuestionId, overdue_ms: u64) -> ask::Expiry<()> {
        let mut state = self.state();
        match state.slot.expire(id, overdue_ms) {
            ask::Expiry::Gone => ask::Expiry::Gone,
            ask::Expiry::Held => ask::Expiry::Held,
            // Dropping the reply is fine: the caller is the one timing out.
            ask::Expiry::Expired(waiting) => {
                state.limiter.ended(Ending::TimedOut, self.now_ms());
                self.ended();
                drop(state);
                // Losing access discards a draft, noticed yet or not.
                let review = waiting.review.filter(|_| self.allowed(waiting.owner));
                if let Some(review) = review {
                    self.host.unsent(review);
                }
                ask::Expiry::Expired(())
            }
        }
    }

    /// The user dismissed whichever question is waiting. The second
    /// dismissal in a row switches asking off for the session and says so.
    pub fn dismiss(&self) -> bool {
        self.finish(None, Outcome::Dismissed, Ending::Dismissed)
    }

    /// The setting was turned off (or the app is quitting). Whatever the
    /// limiter remembered goes with it: switching the setting off and on is
    /// how the user allows questions again.
    pub fn close(&self) -> bool {
        let ended = self.finish(None, Outcome::TurnedOff, Ending::Withdrawn);
        self.state().limiter.reset();
        ended
    }

    fn finish(&self, expected: Option<QuestionId>, outcome: Outcome, ending: Ending) -> bool {
        let mut state = self.state();
        if expected.is_some() && state.slot.pending() != expected {
            return false;
        }
        self.finish_locked(&mut state, Some(outcome), ending)
    }

    fn finish_locked(&self, state: &mut Asked, outcome: Option<Outcome>, ending: Ending) -> bool {
        let Some(waiting) = state.slot.take_any() else {
            return false;
        };
        let muted = state.limiter.ended(ending, self.now_ms());
        self.ended();
        if muted {
            self.host.notice(ask::MUTED_NOTICE);
        }
        let Some(outcome) = outcome else {
            return true;
        };
        if matches!(outcome, Outcome::Answered(_)) && !self.allowed(waiting.owner) {
            let _ = waiting.reply.send(Outcome::TurnedOff);
            return false;
        }
        waiting.reply.send(outcome).is_ok()
    }
}

/// A running listener. Dropping it stops the listener.
pub struct Server {
    port: u16,
    token: String,
    shutdown: Option<oneshot::Sender<()>>,
}

impl std::fmt::Debug for Server {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Server")
            .field("port", &self.port)
            .field("token", &"<redacted>")
            .finish()
    }
}

impl Server {
    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    pub fn url(&self) -> String {
        endpoint_url(self.port)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
    }
}

fn endpoint_url(port: u16) -> String {
    format!("http://127.0.0.1:{port}/ask")
}

struct Shared {
    port: u16,
    token: String,
    desk: Arc<Desk>,
}

#[derive(Deserialize)]
struct AskBody {
    question: String,
    #[serde(default)]
    timeout_seconds: Option<i64>,
}

/// The `200` body: how the question ended.
#[derive(Serialize, Deserialize)]
pub struct Reply {
    pub outcome: String,
    /// The dictated answer, for `answered`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// One plain sentence, for every other ending.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl Reply {
    fn of(outcome: Outcome) -> Reply {
        let wire = outcome.wire().to_string();
        match outcome.into_result() {
            Ok(text) => Reply {
                outcome: wire,
                text: Some(text),
                message: None,
            },
            Err(message) => Reply {
                outcome: wire,
                text: None,
                message: Some(message),
            },
        }
    }

    /// Read a reply back into the ending it describes.
    pub fn into_outcome(self) -> Option<Outcome> {
        let detail = self.text.as_deref().or(self.message.as_deref());
        Outcome::from_wire(&self.outcome, detail)
    }
}

/// The body of a refused request.
#[derive(Serialize, Deserialize)]
pub struct ErrorBody {
    pub error: String,
}

fn refuse(status: StatusCode, sentence: &str) -> Response {
    (
        status,
        Json(ErrorBody {
            error: sentence.to_string(),
        }),
    )
        .into_response()
}

fn header_str(headers: &HeaderMap, name: header::HeaderName) -> Option<&str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

/// Ends the question if the request goes away before it does (the agent was
/// stopped, the bridge exited): the pill must not keep showing a question
/// nobody is waiting on.
struct HangUp<'a> {
    desk: &'a Desk,
    id: QuestionId,
}

impl Drop for HangUp<'_> {
    fn drop(&mut self) {
        self.desk.expire(self.id);
    }
}

async fn handle_ask(State(shared): State<Arc<Shared>>, headers: HeaderMap, body: Body) -> Response {
    if headers.contains_key(header::ORIGIN) {
        return refuse(
            StatusCode::FORBIDDEN,
            "Keebye does not take questions from web pages.",
        );
    }
    if !ask::host_allowed(header_str(&headers, header::HOST), shared.port) {
        return refuse(
            StatusCode::FORBIDDEN,
            "Keebye only answers on its own loopback address.",
        );
    }
    if !local_ipc::authorized(header_str(&headers, header::AUTHORIZATION), &shared.token) {
        return refuse(
            StatusCode::UNAUTHORIZED,
            "Keebye did not recognise this token.",
        );
    }
    const TOO_LARGE: &str = "The request is larger than 16 KB.";
    let declared = header_str(&headers, header::CONTENT_LENGTH).and_then(|v| v.parse::<u64>().ok());
    if declared.is_some_and(|n| n > ask::MAX_BODY_BYTES as u64) {
        return refuse(StatusCode::PAYLOAD_TOO_LARGE, TOO_LARGE);
    }
    let Ok(bytes) = axum::body::to_bytes(body, ask::MAX_BODY_BYTES).await else {
        return refuse(StatusCode::PAYLOAD_TOO_LARGE, TOO_LARGE);
    };
    const NOT_A_QUESTION: &str =
        "Send JSON with a \"question\" of 1 to 500 characters and an optional \"timeout_seconds\".";
    let Ok(body) = serde_json::from_slice::<AskBody>(&bytes) else {
        return refuse(StatusCode::BAD_REQUEST, NOT_A_QUESTION);
    };
    let Some(question) = ask::clean_question(&body.question) else {
        return refuse(StatusCode::BAD_REQUEST, NOT_A_QUESTION);
    };
    let wait = Duration::from_secs(ask::clamp_timeout(body.timeout_seconds));

    let (id, mut answer) = match shared.desk.ask(question) {
        Ok(asked) => asked,
        Err(outcome) => return Json(Reply::of(outcome)).into_response(),
    };
    let hang_up = HangUp {
        desk: &shared.desk,
        id,
    };
    let asked = tokio::time::Instant::now();
    let mut patience = wait;
    let outcome = loop {
        match tokio::time::timeout(patience, &mut answer).await {
            Ok(ended) => break ended.ok(),
            Err(_) => {
                let overdue = asked.elapsed().saturating_sub(wait).as_millis() as u64;
                match shared.desk.time_out(id, overdue) {
                    ask::Expiry::Expired(()) => break Some(Outcome::TimedOut),
                    // The answer landed in the same instant: it has already
                    // left the desk and is in the channel, and it wins.
                    ask::Expiry::Gone => break answer.await.ok(),
                    // The answer is being spoken or checked right now. Wait for it.
                    ask::Expiry::Held => patience = HOLD_POLL,
                }
            }
        }
    };
    drop(hang_up);
    let outcome =
        outcome.unwrap_or_else(|| Outcome::Failed("Keebye stopped waiting for an answer.".into()));
    Json(Reply::of(outcome)).into_response()
}

/// What a listener that holds `token` answers to `nonce`: lowercase hex of
/// SHA-256 over the token, a colon and the nonce. A bridge that reads the
/// token from the discovery file computes the same and compares.
pub fn proof(token: &str, nonce: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(token.as_bytes());
    hasher.update(b":");
    hasher.update(nonce.as_bytes());
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Whether `nonce` is one a bridge sends: 32 to 128 hex digits.
fn valid_nonce(nonce: &str) -> bool {
    (32..=128).contains(&nonce.len()) && nonce.bytes().all(|b| b.is_ascii_hexdigit())
}

#[derive(Serialize, Deserialize)]
pub struct Hello {
    pub nonce: String,
}

#[derive(Serialize, Deserialize)]
pub struct HelloReply {
    pub proof: String,
}

/// `POST /hello`: prove this listener is the one that wrote the discovery
/// file, without the caller sending anything secret (see the module docs).
async fn handle_hello(
    State(shared): State<Arc<Shared>>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if headers.contains_key(header::ORIGIN) {
        return refuse(
            StatusCode::FORBIDDEN,
            "Keebye does not answer web pages here.",
        );
    }
    if !ask::host_allowed(header_str(&headers, header::HOST), shared.port) {
        return refuse(
            StatusCode::FORBIDDEN,
            "Keebye only answers on its own loopback address.",
        );
    }
    const NOT_A_NONCE: &str = "Send JSON with a \"nonce\" of 32 to 128 hex digits.";
    let Ok(bytes) = axum::body::to_bytes(body, 1024).await else {
        return refuse(StatusCode::PAYLOAD_TOO_LARGE, NOT_A_NONCE);
    };
    match serde_json::from_slice::<Hello>(&bytes) {
        Ok(hello) if valid_nonce(&hello.nonce) => Json(HelloReply {
            proof: proof(&shared.token, &hello.nonce),
        })
        .into_response(),
        _ => refuse(StatusCode::BAD_REQUEST, NOT_A_NONCE),
    }
}

async fn not_found() -> Response {
    refuse(StatusCode::NOT_FOUND, "Keebye only answers POST /ask here.")
}

/// Bind `127.0.0.1:<random free port>` and serve until the [`Server`] drops.
pub fn start(token: String, desk: Arc<Desk>) -> io::Result<Server> {
    let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    let shared = Arc::new(Shared {
        port,
        token: token.clone(),
        desk,
    });
    let app = Router::new()
        .route("/ask", post(handle_ask))
        .route("/hello", post(handle_hello))
        .fallback(not_found)
        .with_state(shared);
    let (tx, rx) = oneshot::channel::<()>();
    tauri::async_runtime::spawn(async move {
        let listener = match tokio::net::TcpListener::from_std(listener) {
            Ok(l) => l,
            Err(e) => {
                eprintln!("keebye: ask-by-voice listener could not listen: {e}");
                return;
            }
        };
        let shutdown = async {
            let _ = rx.await;
        };
        if let Err(e) = axum::serve(listener, app)
            .with_graceful_shutdown(shutdown)
            .await
        {
            eprintln!("keebye: ask-by-voice listener stopped: {e}");
        }
    });
    Ok(Server {
        port,
        token,
        shutdown: Some(tx),
    })
}

/// The bridge and listener must resolve the same profile.
pub fn discovery_path_from(
    overridden: Option<std::ffi::OsString>,
    base: Option<PathBuf>,
) -> Option<PathBuf> {
    match overridden.filter(|p| !p.is_empty()) {
        Some(path) => Some(path.into()),
        None => Some(
            base?
                .join(crate::settings::data_dir_name())
                .join("integrations")
                .join(DISCOVERY_FILE),
        ),
    }
}

/// Where the listener is advertised: next to the app's other state
/// (`~/Library/Application Support/com.keebye.app/` on macOS).
pub fn discovery_path() -> Option<PathBuf> {
    discovery_path_from(std::env::var_os(DISCOVERY_ENV), dirs::config_dir())
}

/// A listener read from the discovery file. Constructed only by
/// [`parse_discovery`], so the URL is always this machine's `/ask`.
#[derive(PartialEq)]
pub struct Endpoint {
    pub url: String,
    pub token: String,
}

impl Endpoint {
    /// Where the same listener proves who it is (`/hello`).
    pub fn hello_url(&self) -> String {
        match self.url.strip_suffix("/ask") {
            Some(base) => format!("{base}/hello"),
            // Unreachable: `parse_discovery` only lets `/ask` URLs through.
            None => self.url.clone(),
        }
    }

    /// Whether anyone listens there. After a crash the file stays behind.
    fn listens(&self) -> bool {
        const PATIENCE: Duration = Duration::from_millis(200);
        let address = self.url.strip_prefix("http://");
        address
            .and_then(|rest| rest.strip_suffix("/ask")?.parse().ok())
            .is_some_and(|address| TcpStream::connect_timeout(&address, PATIENCE).is_ok())
    }

    /// Whether `reply` to a `/hello` carrying `nonce` could only have come
    /// from the process that holds this endpoint's token.
    pub fn proves(&self, nonce: &str, reply: &HelloReply) -> bool {
        reply.proof == proof(&self.token, nonce)
    }
}

impl std::fmt::Debug for Endpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Endpoint")
            .field("url", &self.url)
            .field("token", &"<redacted>")
            .finish()
    }
}

#[derive(Deserialize)]
struct Discovery {
    version: u64,
    url: String,
    token: String,
}

/// Whether `url` is exactly `http://127.0.0.1:<port>/ask`.
fn is_loopback_ask(url: &str) -> bool {
    url.strip_prefix("http://127.0.0.1:")
        .and_then(|rest| rest.strip_suffix("/ask"))
        .is_some_and(|port| {
            !port.is_empty()
                && port.bytes().all(|b| b.is_ascii_digit())
                && port.parse::<u16>().is_ok_and(|p| p != 0)
        })
}

/// Validate a discovery file. Anything but version 1, a loopback `/ask` URL
/// and a token is refused before a socket opens.
pub fn parse_discovery(bytes: &[u8]) -> Option<Endpoint> {
    let file: Discovery = serde_json::from_slice(bytes).ok()?;
    (file.version == 1 && is_loopback_ask(&file.url) && !file.token.is_empty()).then_some(
        Endpoint {
            url: file.url,
            token: file.token,
        },
    )
}

/// The advertised listener, if the file is there and valid.
pub fn read_discovery(path: &Path) -> Option<Endpoint> {
    parse_discovery(&std::fs::read(path).ok()?)
}

/// The listener's lifecycle: running while `agents_can_ask` is on, advertised
/// by its discovery file.
pub struct Service {
    desk: Arc<Desk>,
    server: Mutex<Option<Server>>,
}

impl Service {
    pub fn new(host: Arc<dyn Host>) -> Service {
        Service {
            desk: Desk::new(host),
            server: Mutex::new(None),
        }
    }

    pub fn desk(&self) -> &Arc<Desk> {
        &self.desk
    }

    /// Start (or keep) the listener and rewrite the discovery file when
    /// `enabled`; otherwise stop it, remove the file and end a waiting
    /// question. The file of another running copy of Keebye stays.
    pub fn sync(&self, enabled: bool) {
        if let Some(path) = discovery_path() {
            self.sync_at(&path, enabled);
        }
    }

    fn sync_at(&self, path: &Path, enabled: bool) {
        let mut server = self.server.lock().unwrap_or_else(|p| p.into_inner());
        if !enabled {
            let own = server.take().map(|server| server.token().to_owned());
            self.desk.close();
            let others = |file: Endpoint| own.as_ref() != Some(&file.token) && file.listens();
            if read_discovery(path).is_some_and(others) {
                return;
            }
            if let Err(e) = local_ipc::remove_discovery(path) {
                eprintln!("keebye: could not remove the ask-by-voice file: {e}");
            }
            return;
        }
        if server.is_none() {
            let started =
                local_ipc::new_token().and_then(|token| start(token, Arc::clone(&self.desk)));
            match started {
                Ok(s) => *server = Some(s),
                Err(e) => {
                    eprintln!("keebye: ask-by-voice listener failed to start: {e}");
                    return;
                }
            }
        }
        if let Some(s) = server.as_ref() {
            if let Err(e) = local_ipc::write_discovery(path, &s.url(), s.token()) {
                eprintln!("keebye: could not write the ask-by-voice file: {e}");
            }
        }
    }
}

// ---------------------------------------------------------------------------
// The app's host: settings, secure input, the pill
// ---------------------------------------------------------------------------

/// Pill window height while a question is showing, in logical points: room
/// for the longest question in full-width letters. It grows by the same
/// amount above and below, so the pill itself (centered in the window) stays
/// where it was and the question sits in the space above it. The width is not
/// changed: the window is already as wide as the pill may get, and the card
/// (440 points) fits inside it.
const ASKING_HEIGHT: f64 = 640.0;
/// A rectangle in the pill window, or in that of a notice: its left, top, right
/// and bottom edges as parts of the window's width and height.
pub(crate) type Area = [f64; 4];
/// Everywhere the question card may be.
const ABOVE_PILL: Area = [0.0, 0.0, 1.0, 0.5];
/// Where the pill painted the card of the question that is showing.
static CARD: Mutex<Area> = Mutex::new(ABOVE_PILL);
/// How often the cursor is read while a question shows.
const HIT_POLL: Duration = Duration::from_millis(50);

/// The pill window's own position and size, remembered while it is enlarged.
static PILL_AT_REST: Mutex<Option<(tauri::PhysicalPosition<i32>, tauri::PhysicalSize<u32>)>> =
    Mutex::new(None);
/// Counts questions shown, so a hit-test thread knows when it is stale.
static ASKING: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Held by the one hit-test thread that may be changing the window. A
/// question that follows another at once waits here for the first one's
/// thread to put the window back, so their changes cannot interleave.
static HIT_TEST: Mutex<()> = Mutex::new(());

/// How tall the pill window gets while a question shows, in physical pixels.
/// On a short screen it ends at the top edge, `above` the pill's centre, and
/// the card scrolls.
fn asking_height(scale: f64, above: Option<f64>) -> u32 {
    let wanted = ASKING_HEIGHT * scale;
    above.map_or(wanted, |above| wanted.min(2.0 * above)) as u32
}

/// The size of the pill window while a question shows, in physical pixels:
/// `rest` grown to `asking`, never shrunk in either direction.
fn asking_size(rest: (u32, u32), asking: (u32, u32)) -> (u32, u32) {
    (rest.0.max(asking.0), rest.1.max(asking.1))
}

/// Whether the cursor is over the question card, or a notice. `window` is the
/// origin and size of the window with the card and `cursor` the pointer, all in
/// physical pixels on the same screen coordinates.
pub(crate) fn over_card(cursor: (f64, f64), window: ((f64, f64), (f64, f64)), card: Area) -> bool {
    let ((x, y), (width, height)) = window;
    let [left, top, right, bottom] = card;
    (x + left * width..=x + right * width).contains(&cursor.0)
        && (y + top * height..=y + bottom * height).contains(&cursor.1)
}

#[derive(Clone, Serialize)]
pub struct QuestionCard {
    id: u64,
    question: String,
    review: bool,
}

#[derive(Clone, Serialize)]
struct NoticePayload {
    message: String,
}

/// [`Host`] over the live settings, the secure-input check and the pill.
pub(crate) struct AppHost {
    pub(crate) app: tauri::AppHandle,
    pub(crate) settings: Arc<Mutex<crate::settings::Settings>>,
}

impl Host for AppHost {
    fn enabled(&self) -> bool {
        self.settings
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .agents_can_ask
    }

    fn question_epoch(&self) -> Option<u64> {
        use tauri::Manager;
        self.app
            .try_state::<crate::auth::AuthState>()?
            .question_epoch()
    }

    fn needs_pro(&self) -> &'static str {
        crate::auth::pro_refusal(&self.app, NEEDS_PRO)
    }

    fn secure_input(&self) -> bool {
        crate::focus::secure_input_active()
    }

    fn show(&self, question: Option<&str>) {
        use tauri::Emitter;
        // Notify the pill only. The text and ID are fetched together via
        // ask_pending, which also authenticates the requesting window.
        let _ = self.app.emit_to(crate::windows::PILL, QUESTION_EVENT, ());
        // Posted, never waited on: this runs with the desk locked, and the
        // main thread may be inside a command that wants the desk.
        let app = self.app.clone();
        let asking = question.is_some();
        if !asking {
            let _ = self
                .app
                .emit_to(crate::windows::SETTINGS, review::EVENT, ());
        }
        let _ = self
            .app
            .run_on_main_thread(move || set_pill_asking(&app, asking));
    }

    fn takes_dictation(&self, takes: bool) {
        use tauri::Emitter;
        let _ = self.app.emit(PENDING_EVENT, takes);
    }

    fn review_changed(&self, open: bool) {
        use tauri::Emitter;
        let _ = self.app.emit_to(crate::windows::PILL, QUESTION_EVENT, ());
        let _ = self
            .app
            .emit_to(crate::windows::SETTINGS, review::EVENT, ());
        if open {
            crate::windows::show_settings_deferred(&self.app);
        }
    }

    fn unsent(&self, review: review::Review) {
        use tauri::Manager;
        if let Some(state) = self.app.try_state::<crate::app_state::AppState>() {
            self.notice(state.keep_unsent(review));
        }
    }

    fn notice(&self, message: &str) {
        use tauri::Emitter;
        // The pill's notice line, the one "Sent to Factory" uses.
        let _ = self.app.emit(
            "factory-sent",
            NoticePayload {
                message: message.to_string(),
            },
        );
    }
}

/// While question number `shown` is the one showing, let the pill window
/// take clicks only with the cursor over the card (see the module docs).
fn watch_card(app: tauri::AppHandle, shown: u64) {
    use std::sync::atomic::Ordering;
    use tauri::Manager;
    let spawned = std::thread::Builder::new()
        .name("keebye-ask-hit".into())
        .spawn(move || {
            let _only = HIT_TEST.lock().unwrap_or_else(|p| p.into_inner());
            let Some(window) = app.get_webview_window(crate::windows::PILL) else {
                return;
            };
            let mut taking: Option<bool> = None;
            while ASKING.load(Ordering::SeqCst) == shown {
                let over = match (
                    app.cursor_position(),
                    window.outer_position(),
                    window.outer_size(),
                ) {
                    (Ok(cursor), Ok(position), Ok(size)) => over_card(
                        (cursor.x, cursor.y),
                        (
                            (position.x as f64, position.y as f64),
                            (size.width as f64, size.height as f64),
                        ),
                        *CARD.lock().unwrap_or_else(|p| p.into_inner()),
                    ),
                    // Cannot tell where the cursor is: take clicks, so the
                    // question can always be dismissed.
                    _ => true,
                };
                if taking != Some(over) {
                    let _ = window.set_ignore_cursor_events(!over);
                    taking = Some(over);
                }
                std::thread::sleep(HIT_POLL);
            }
            // The question is gone. This is the last word on the window from
            // this thread, after anything it sent while the question ended.
            let _ = window.set_ignore_cursor_events(true);
        });
    if let Err(e) = spawned {
        eprintln!("keebye: failed to spawn the question hit test: {e}");
    }
}

/// Make room for the question and let its card take clicks (its dismiss
/// button) while one is showing; put the click-through pill back afterwards.
fn set_pill_asking(app: &tauri::AppHandle, asking: bool) {
    use std::sync::atomic::Ordering;
    use tauri::Manager;
    crate::tray::set_question_pending(app, asking);
    let Some(window) = app.get_webview_window(crate::windows::PILL) else {
        return;
    };
    let mut at_rest = PILL_AT_REST.lock().unwrap_or_else(|p| p.into_inner());
    if asking {
        if at_rest.is_none() {
            let (Ok(position), Ok(size)) = (window.outer_position(), window.outer_size()) else {
                return;
            };
            *at_rest = Some((position, size));
        }
        let Some((position, size)) = *at_rest else {
            return;
        };
        let above = window.current_monitor().ok().flatten().map(|screen| {
            f64::from(position.y - screen.position().y) + f64::from(size.height) / 2.0
        });
        let wanted = asking_height(window.scale_factor().unwrap_or(1.0), above);
        let (width, height) = asking_size((size.width, size.height), (0, wanted));
        let dx = (width as i32 - size.width as i32) / 2;
        let dy = (height as i32 - size.height as i32) / 2;
        let _ = window.set_size(tauri::PhysicalSize::new(width, height));
        let _ = window.set_position(tauri::PhysicalPosition::new(
            position.x - dx,
            position.y - dy,
        ));
        // Click-through everywhere but over the card, from here on.
        *CARD.lock().unwrap_or_else(|p| p.into_inner()) = ABOVE_PILL;
        watch_card(app.clone(), ASKING.fetch_add(1, Ordering::SeqCst) + 1);
    } else {
        // Retires the hit-test thread before the window goes back.
        ASKING.fetch_add(1, Ordering::SeqCst);
        let _ = window.set_ignore_cursor_events(true);
        if let Some((position, size)) = at_rest.take() {
            let _ = window.set_size(size);
            let _ = window.set_position(position);
        }
    }
}

/// What a window other than the pill is told when it invokes one of the
/// commands below. The question is shown in the pill and dismissed there;
/// no other webview has any business reading or ending it.
const PILL_ONLY: &str = "Only the Keebye pill can read or dismiss an agent's question";

/// The waiting question, for a pill that booted after it was asked.
#[tauri::command]
pub fn ask_pending(
    webview: tauri::Webview,
    state: tauri::State<'_, crate::app_state::AppState>,
) -> Result<Option<QuestionCard>, String> {
    crate::windows::only_from(webview.label(), crate::windows::PILL, PILL_ONLY)?;
    Ok(state.ask_desk().card())
}

/// The last [`PENDING_EVENT`], for a window that opens later. It tells nothing
/// about the question itself, so any window may ask.
#[tauri::command]
pub fn question_pending(state: tauri::State<'_, crate::app_state::AppState>) -> bool {
    state.ask_desk().takes_dictation()
}

/// Acknowledge a specific card only after the pill has room to paint it.
/// A delivery failure or an old acknowledgment cannot enable routing.
/// `card` is where in its window the pill painted it.
#[tauri::command]
pub fn ask_visibility(
    webview: tauri::Webview,
    state: tauri::State<'_, crate::app_state::AppState>,
    id: u64,
    visible: bool,
    card: Option<Area>,
) -> Result<Option<u64>, String> {
    crate::windows::only_from(webview.label(), crate::windows::PILL, PILL_ONLY)?;
    let shown = visible && webview.window().is_visible().unwrap_or(false);
    let current = state.ask_desk().set_visible(QuestionId(id), shown);
    if let (true, Some(card)) = (current, card) {
        *CARD.lock().unwrap_or_else(|p| p.into_inner()) = card;
    }
    Ok((current && shown).then_some(ask::MIN_SHOWN_MS))
}

/// Dismissing an old card must not dismiss a new question in its place.
#[tauri::command]
pub fn ask_dismiss(
    webview: tauri::Webview,
    state: tauri::State<'_, crate::app_state::AppState>,
    id: u64,
) -> Result<bool, String> {
    crate::windows::only_from(webview.label(), crate::windows::PILL, PILL_ONLY)?;
    Ok(state
        .ask_desk()
        .finish(Some(QuestionId(id)), Outcome::Dismissed, Ending::Dismissed))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct QuietHost;
    impl Host for QuietHost {
        fn enabled(&self) -> bool {
            true
        }
        fn question_epoch(&self) -> Option<u64> {
            Some(1)
        }
        fn secure_input(&self) -> bool {
            false
        }
        fn show(&self, _: Option<&str>) {}
    }

    #[test]
    fn switching_off_leaves_the_file_of_another_running_copy() {
        let folder = std::env::temp_dir().join(format!("keebye-ask-{}", uuid::Uuid::new_v4()));
        let path = folder.join(DISCOVERY_FILE);
        let (installed, copy) = (
            Service::new(Arc::new(QuietHost)),
            Service::new(Arc::new(QuietHost)),
        );
        let advertised = || read_discovery(&path).map(|file| file.token);
        installed.sync_at(&path, true);
        let own = advertised();
        assert!(own.is_some());
        // A copy that never listened, and one whose file was replaced.
        copy.sync_at(&path, false);
        assert_eq!(advertised(), own);
        copy.sync_at(&path, true);
        assert_ne!(advertised(), own);
        installed.sync_at(&path, false);
        assert!(advertised().is_some_and(|token| Some(token) != own));
        copy.sync_at(&path, false);
        assert!(!path.exists());
        // Left by a crash: nobody listens there any more.
        let gone = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = gone.local_addr().unwrap().port();
        drop(gone);
        local_ipc::write_discovery(&path, &endpoint_url(port), "old").unwrap();
        copy.sync_at(&path, false);
        assert!(!path.exists());
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn answer_grace_starts_at_paint_and_ends_at_the_real_press() {
        use keebye_core::{
            ask::{route, Destination, MIN_SHOWN_MS},
            gesture::Gesture,
        };
        use std::sync::atomic::{AtomicU64, Ordering};
        let clock = Arc::new(AtomicU64::new(0));
        let now = clock.clone();
        let desk = Desk::with_clock(Arc::new(QuietHost), move || now.load(Ordering::SeqCst));
        let (id, _reply) = desk.ask("Which file?".into()).unwrap();
        let destination = || route(Gesture::Dictate, desk.waiting(), desk.pressed_ms());
        clock.store(60_000, Ordering::SeqCst);
        desk.key_down();
        assert_eq!(destination(), Destination::Paste);
        assert_eq!(desk.card().unwrap().id, id.0);
        assert!(!desk.set_visible(QuestionId(id.0 + 1), true));
        assert_eq!(desk.waiting(), None);
        clock.store(62_000, Ordering::SeqCst);
        assert!(desk.set_visible(id, true));
        clock.store(62_000 + MIN_SHOWN_MS, Ordering::SeqCst);
        // Even a long worker delay cannot reroute the earlier key-down.
        assert_eq!(destination(), Destination::Paste);
        desk.key_down();
        assert_eq!(destination(), Destination::Answer(id));
        assert!(!desk.finish(
            Some(QuestionId(id.0 + 1)),
            Outcome::Dismissed,
            Ending::Dismissed
        ));
        assert!(desk.set_visible(id, false));
        assert_eq!(destination(), Destination::Paste);
        assert!(desk.dismiss());
        assert!(desk.card().is_none());
    }

    #[test]
    fn a_question_never_makes_the_pill_window_narrower() {
        // The pill window at 2x: 560 by 108 points. The old asking width was
        // 460 points, which shrank it and clipped the preview.
        let rest = (1_120, 216);
        assert_eq!(asking_size(rest, (920, 472)), (1_120, 472));
        assert_eq!(asking_size(rest, (0, 472)), (1_120, 472));
        // Nor shorter, should the pill ever be taller than the question.
        assert_eq!(asking_size((1_120, 600), (0, 472)), (1_120, 600));
        assert!(css(".ask", "width")[0] <= crate::overlay::PILL_WIDTH);
    }

    #[test]
    fn the_question_window_never_passes_the_top_of_a_short_screen() {
        // The pill's centre is 118 points above the bottom of the screen.
        assert_eq!(asking_height(1.0, Some(900.0 - 118.0)), 640);
        assert_eq!(asking_height(2.0, Some(1_800.0 - 236.0)), 1_280);
        assert_eq!(asking_height(3.0, Some(1_080.0 - 354.0)), 1_452);
        assert_eq!(asking_height(1.0, None), 640);
    }

    /// The numbers in one declaration of `src/pill.css`, which draws the card.
    fn css(selector: &str, property: &str) -> Vec<f64> {
        let css = include_str!("../../src/pill.css");
        let (_, rest) = css.split_once(&format!("\n{selector} {{")).expect(selector);
        let (_, rest) = rest
            .split_once(&format!("\n  {property}:"))
            .expect(property);
        rest[..rest.find(';').expect("a declaration")]
            .split(|c: char| !c.is_ascii_digit() && c != '.')
            .filter_map(|n| n.parse().ok())
            .collect()
    }

    #[test]
    fn the_longest_question_fits_the_window_in_the_widest_letters() {
        let [top, right, bottom, left] = css(".ask", "padding")[..] else {
            panic!("the padding of all four sides");
        };
        let (size, line) = (css(".ask", "font-size")[0], css(".ask", "line-height")[0]);
        // A full-width letter, such as a Chinese one, is as wide as the font
        // is tall. English takes about half as many lines.
        let across = ((css(".ask", "width")[0] - left - right) / size).floor();
        let lines = (ask::MAX_QUESTION_CHARS as f64 / across).ceil();
        let hint = css(".ask-hint", "font-size")[0] * line + css(".ask-hint", "margin-bottom")[0];
        let card = top + hint + lines * size * line + bottom;
        // The card sits above the pill, in the upper half of the window.
        let gap = css(".ask", "bottom")[1];
        assert!(
            gap + card <= ASKING_HEIGHT / 2.0,
            "{lines} lines need {} points",
            2.0 * (gap + card)
        );
    }

    #[test]
    fn only_the_cards_own_rectangle_takes_clicks() {
        // The enlarged window at 1x: 560 by 640 at (400, 400). Its centre is
        // (680, 720); a short question's card spans x 460..900 and y 640..696.
        let window = ((400.0, 400.0), (560.0, 640.0));
        let card = [60.0 / 560.0, 240.0 / 640.0, 500.0 / 560.0, 296.0 / 640.0];
        let over = |x: f64, y: f64| over_card((x, y), window, card);
        assert!(over(680.0, 670.0), "the middle of the card");
        assert!(over(895.0, 648.0), "its dismiss button, top right");
        assert!(over(460.5, 695.5) && over(899.5, 640.5), "its corners");
        // The transparent rest of the window stays click-through.
        assert!(!over(430.0, 670.0), "left of the card");
        assert!(!over(930.0, 670.0), "right of the card");
        assert!(!over(680.0, 720.0), "the pill itself");
        assert!(!over(680.0, 800.0), "below the pill");
        assert!(!over(680.0, 638.0), "above the card");
        // And outside the window altogether.
        assert!(!over(100.0, 100.0));

        // At 2x the same layout, in pixels.
        let window = ((800.0, 800.0), (1_120.0, 1_280.0));
        assert!(over_card((1_360.0, 1_340.0), window, card));
        assert!(!over_card((1_360.0, 1_440.0), window, card));
        assert!(!over_card((850.0, 1_340.0), window, card));

        // Until the pill has said where it painted the card, all it may cover.
        let over = |x: f64, y: f64| over_card((x, y), window, ABOVE_PILL);
        assert!(over(1_360.0, 820.0) && over(1_360.0, 1_390.0));
        assert!(!over(1_360.0, 1_500.0), "the pill itself");
    }

    #[test]
    fn discovery_lives_with_the_apps_other_state() {
        assert_eq!(
            discovery_path_from(
                None,
                Some(PathBuf::from("/Users/me/Library/Application Support"))
            ),
            Some(
                PathBuf::from("/Users/me/Library/Application Support")
                    .join(crate::settings::data_dir_name())
                    .join("integrations/ask.json")
            )
        );
        assert_eq!(
            discovery_path_from(Some("/tmp/probe/ask.json".into()), None),
            Some(PathBuf::from("/tmp/probe/ask.json"))
        );
        assert_eq!(
            discovery_path_from(Some("".into()), Some(PathBuf::from("/base"))),
            Some(
                PathBuf::from("/base")
                    .join(crate::settings::data_dir_name())
                    .join("integrations/ask.json")
            )
        );
        assert_eq!(discovery_path_from(None, None), None);
    }

    fn file(url: &str) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({"version": 1, "url": url, "token": "t"})).unwrap()
    }

    #[test]
    fn only_a_loopback_ask_url_is_accepted() {
        let good = parse_discovery(&file("http://127.0.0.1:4821/ask")).unwrap();
        assert_eq!(good.url, "http://127.0.0.1:4821/ask");
        for url in [
            "http://localhost:4821/ask",
            "https://127.0.0.1:4821/ask",
            "http://127.0.0.1:4821/ask/",
            "http://127.0.0.1:4821/other",
            "http://127.0.0.1:4821@evil.example/ask",
            "http://127.0.0.1:0/ask",
            "http://127.0.0.1:99999/ask",
            "http://127.0.0.1:/ask",
            "http://evil.example/ask",
        ] {
            assert_eq!(parse_discovery(&file(url)), None, "{url}");
        }
    }

    #[test]
    fn invalid_discovery_files_are_refused() {
        assert_eq!(parse_discovery(b"not json"), None);
        assert_eq!(
            parse_discovery(br#"{"version":2,"url":"http://127.0.0.1:1/ask","token":"t"}"#),
            None
        );
        assert_eq!(
            parse_discovery(br#"{"version":1,"url":"http://127.0.0.1:1/ask","token":""}"#),
            None
        );
        assert_eq!(
            parse_discovery(br#"{"version":1,"url":"http://127.0.0.1:1/ask"}"#),
            None
        );
    }

    #[test]
    fn a_proof_needs_the_token_and_belongs_to_one_nonce() {
        let endpoint =
            parse_discovery(br#"{"version":1,"url":"http://127.0.0.1:4821/ask","token":"tok"}"#)
                .unwrap();
        assert_eq!(endpoint.hello_url(), "http://127.0.0.1:4821/hello");
        let nonce = "00112233445566778899aabbccddeeff";
        let honest = HelloReply {
            proof: proof("tok", nonce),
        };
        assert_eq!(honest.proof.len(), 64);
        assert!(endpoint.proves(nonce, &honest));
        // Another token, another nonce, or a listener that just says yes.
        for wrong in [
            proof("other", nonce),
            proof("tok", "ffeeddccbbaa99887766554433221100"),
            String::new(),
            "ok".to_string(),
            nonce.to_string(),
            "tok".to_string(),
        ] {
            assert!(
                !endpoint.proves(
                    nonce,
                    &HelloReply {
                        proof: wrong.clone()
                    }
                ),
                "{wrong}"
            );
        }
        // The colon keeps "ab" + "c" and "a" + "bc" apart.
        assert_ne!(proof("ab", "c"), proof("a", "bc"));
    }

    #[test]
    fn only_a_plain_hex_nonce_is_answered() {
        assert!(valid_nonce(&"a".repeat(32)));
        assert!(valid_nonce(&"0F".repeat(64)));
        for bad in [
            "",
            "abc",
            &"a".repeat(31),
            &"a".repeat(129),
            &"g".repeat(32),
        ] {
            assert!(!valid_nonce(bad), "{bad}");
        }
    }

    #[test]
    fn debug_redacts_the_token() {
        let endpoint = parse_discovery(
            br#"{"version":1,"url":"http://127.0.0.1:1/ask","token":"secret-token"}"#,
        )
        .unwrap();
        assert!(!format!("{endpoint:?}").contains("secret-token"));
    }

    #[test]
    fn replies_carry_the_answer_or_one_sentence() {
        let answered = serde_json::to_value(Reply::of(Outcome::Answered("yes".into()))).unwrap();
        assert_eq!(
            answered,
            serde_json::json!({"outcome": "answered", "text": "yes"})
        );
        let off = serde_json::to_value(Reply::of(Outcome::TurnedOff)).unwrap();
        assert_eq!(
            off,
            serde_json::json!({
                "outcome": "off",
                "message": "Asking by voice is turned off in Keebye."
            })
        );
        let back = Reply::of(Outcome::Failed("Something else.".into())).into_outcome();
        assert_eq!(back, Some(Outcome::Failed("Something else.".into())));
        assert_eq!(
            Reply::of(Outcome::Dismissed).into_outcome(),
            Some(Outcome::Dismissed)
        );
    }
}
