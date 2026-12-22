//! The ask-by-voice listener over a real loopback socket, with a fake
//! [`Host`] in place of the settings, the secure-input check and the pill.
//! The dictated answer is simulated by calling [`Desk::answer`], which is what
//! the session worker does when a recording that started under a waiting
//! question is released.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use keebye_core::ask::QuestionId;
use keebye_lib::ask::{self, Desk, Host, Server};
use serde_json::{json, Value};

const TOKEN: &str = "test-token-0123456789abcdef0123456789abcdef";

struct FakeHost {
    enabled: AtomicBool,
    pro: AtomicBool,
    epoch: AtomicU64,
    secure: AtomicBool,
    /// Every `show` call, in order: the question shown, or `None` for cleared.
    shown: Mutex<Vec<Option<String>>>,
    /// Every notice to the user.
    notices: Mutex<Vec<String>>,
}

impl FakeHost {
    fn showing(&self) -> Option<String> {
        self.shown.lock().unwrap().last().cloned().flatten()
    }
}

impl Host for FakeHost {
    fn enabled(&self) -> bool {
        self.enabled.load(Ordering::SeqCst)
    }
    fn question_epoch(&self) -> Option<u64> {
        self.pro
            .load(Ordering::SeqCst)
            .then(|| self.epoch.load(Ordering::SeqCst))
    }
    fn secure_input(&self) -> bool {
        self.secure.load(Ordering::SeqCst)
    }
    fn show(&self, question: Option<&str>) {
        self.shown
            .lock()
            .unwrap()
            .push(question.map(str::to_string));
    }
    fn notice(&self, message: &str) {
        self.notices.lock().unwrap().push(message.to_string());
    }
}

struct Rig {
    host: Arc<FakeHost>,
    desk: Arc<Desk>,
    server: Arc<Server>,
}

fn rig() -> Rig {
    rig_at(None)
}

/// A rig whose desk reads the time from `clock` (milliseconds) when given.
fn rig_at(clock: Option<Arc<std::sync::atomic::AtomicU64>>) -> Rig {
    let host = Arc::new(FakeHost {
        enabled: AtomicBool::new(true),
        pro: AtomicBool::new(true),
        epoch: AtomicU64::new(1),
        secure: AtomicBool::new(false),
        shown: Mutex::new(Vec::new()),
        notices: Mutex::new(Vec::new()),
    });
    let desk = match clock {
        Some(clock) => Desk::with_clock(Arc::clone(&host) as Arc<dyn Host>, move || {
            clock.load(Ordering::SeqCst)
        }),
        None => Desk::new(Arc::clone(&host) as Arc<dyn Host>),
    };
    let server = ask::start(TOKEN.to_string(), Arc::clone(&desk)).expect("listener starts");
    Rig {
        host,
        desk,
        server: Arc::new(server),
    }
}

fn client() -> reqwest::Client {
    reqwest::Client::builder().no_proxy().build().unwrap()
}

fn bearer() -> String {
    format!("Bearer {TOKEN}")
}

/// POST `body` with the given extra headers; returns status and JSON body.
async fn post_raw(server: &Server, headers: &[(&str, String)], body: Vec<u8>) -> (u16, Value) {
    let mut req = client()
        .post(server.url())
        .header("content-type", "application/json")
        .body(body);
    for (name, value) in headers {
        req = req.header(*name, value);
    }
    let res = req.send().await.expect("request");
    let status = res.status().as_u16();
    (status, res.json().await.unwrap_or(Value::Null))
}

async fn ask_with(server: &Server, question: &str, timeout: Option<i64>) -> (u16, Value) {
    let mut body = json!({"question": question});
    if let Some(secs) = timeout {
        body["timeout_seconds"] = json!(secs);
    }
    post_raw(
        server,
        &[("authorization", bearer())],
        serde_json::to_vec(&body).unwrap(),
    )
    .await
}

/// Wait until a question is on the desk.
async fn waiting(desk: &Desk) -> QuestionId {
    for _ in 0..400 {
        if let Some(id) = desk.pending() {
            return id;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("no question reached the desk");
}

/// Wait until the desk is empty again.
async fn cleared(desk: &Desk) {
    for _ in 0..400 {
        if desk.pending().is_none() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("the question never left the desk");
}

fn spawn_ask(
    rig: &Rig,
    question: &'static str,
    timeout: Option<i64>,
) -> tokio::task::JoinHandle<(u16, Value)> {
    let server = Arc::clone(&rig.server);
    tokio::spawn(async move { ask_with(&server, question, timeout).await })
}

#[tokio::test]
async fn a_dictated_answer_goes_back_to_the_caller() {
    let rig = rig();
    assert!(rig.server.url().starts_with("http://127.0.0.1:"));
    assert!(rig.server.url().ends_with("/ask"));

    let call = spawn_ask(&rig, "Which branch should I deploy?", None);
    let id = waiting(&rig.desk).await;
    assert_eq!(
        rig.host.showing().as_deref(),
        Some("Which branch should I deploy?")
    );
    assert_eq!(
        rig.desk.question().as_deref(),
        Some("Which branch should I deploy?")
    );

    assert!(rig.desk.answer(id, "the staging branch"));

    let (status, body) = call.await.unwrap();
    assert_eq!(status, 200, "{body}");
    assert_eq!(
        body,
        json!({"outcome": "answered", "text": "the staging branch"})
    );
    assert_eq!(rig.desk.pending(), None);
    assert_eq!(rig.host.showing(), None, "the pill was cleared");
    assert!(!rig.desk.answer(id, "again"), "a question is answered once");
}

#[tokio::test]
async fn a_missing_or_wrong_token_is_401_and_nothing_is_shown() {
    let rig = rig();
    let body = serde_json::to_vec(&json!({"question": "Hello?"})).unwrap();
    for auth in [
        None,
        Some("Bearer nope".to_string()),
        Some(TOKEN.to_string()),
        Some(format!("Basic {TOKEN}")),
    ] {
        let headers: Vec<(&str, String)> = auth
            .iter()
            .map(|value| ("authorization", value.clone()))
            .collect();
        let (status, reply) = post_raw(&rig.server, &headers, body.clone()).await;
        assert_eq!(status, 401, "{auth:?}");
        assert!(reply["error"].as_str().is_some_and(|e| !e.is_empty()));
    }
    assert!(rig.host.shown.lock().unwrap().is_empty());
    assert_eq!(rig.desk.pending(), None);
}

#[tokio::test]
async fn any_origin_header_is_403_even_with_the_token() {
    let rig = rig();
    let body = serde_json::to_vec(&json!({"question": "Hello?"})).unwrap();
    for origin in [
        "https://evil.example".to_string(),
        "null".to_string(),
        format!("http://127.0.0.1:{}", rig.server.port()),
    ] {
        let (status, reply) = post_raw(
            &rig.server,
            &[("authorization", bearer()), ("origin", origin.clone())],
            body.clone(),
        )
        .await;
        assert_eq!(status, 403, "{origin}");
        assert!(reply["error"].as_str().is_some_and(|e| !e.is_empty()));
    }
    assert!(rig.host.shown.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_host_other_than_the_listeners_own_is_403() {
    let rig = rig();
    let port = rig.server.port();
    let body = serde_json::to_vec(&json!({"question": "Hello?"})).unwrap();
    for host in [
        format!("localhost:{port}"),
        format!("evil.example:{port}"),
        "127.0.0.1".to_string(),
        format!("127.0.0.1:{}", port.wrapping_add(1)),
    ] {
        let (status, _) = post_raw(
            &rig.server,
            &[("authorization", bearer()), ("host", host.clone())],
            body.clone(),
        )
        .await;
        assert_eq!(status, 403, "{host}");
    }
    // The host check comes before the token check: a rebinding page learns
    // nothing about the token.
    let (status, _) = post_raw(
        &rig.server,
        &[("host", format!("evil.example:{port}"))],
        body,
    )
    .await;
    assert_eq!(status, 403);
    assert!(rig.host.shown.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_body_over_16_kb_is_413() {
    let rig = rig();
    let big = serde_json::to_vec(&json!({"question": "x".repeat(17 * 1024)})).unwrap();
    assert!(big.len() > 16 * 1024);
    let (status, reply) = post_raw(&rig.server, &[("authorization", bearer())], big).await;
    assert_eq!(status, 413);
    assert_eq!(reply["error"], "The request is larger than 16 KB.");
    assert!(rig.host.shown.lock().unwrap().is_empty());

    // Just under the limit is read.
    let call = {
        let server = Arc::clone(&rig.server);
        tokio::spawn(async move {
            let question = format!("Ready?{}", " ".repeat(15 * 1024));
            let body = serde_json::to_vec(&json!({"question": question})).unwrap();
            post_raw(&server, &[("authorization", bearer())], body).await
        })
    };
    let id = waiting(&rig.desk).await;
    assert_eq!(rig.host.showing().unwrap(), "Ready?");
    assert!(rig.desk.answer(id, "ok"));
    assert_eq!(call.await.unwrap().0, 200);
}

#[tokio::test]
async fn a_question_too_long_to_show_whole_is_refused() {
    let rig = rig();
    let (status, reply) = ask_with(&rig.server, &"y".repeat(501), None).await;
    assert_eq!(status, 400);
    assert!(reply["error"].as_str().unwrap().contains("1 to 500"));
    assert!(rig.host.shown.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_body_that_is_not_a_question_is_400() {
    let rig = rig();
    for body in [
        b"not json".to_vec(),
        b"{}".to_vec(),
        br#"{"question": 7}"#.to_vec(),
        br#"{"question": ""}"#.to_vec(),
        br#"{"question": " \n\t "}"#.to_vec(),
        br#"{"question": "ok", "timeout_seconds": "soon"}"#.to_vec(),
    ] {
        let (status, reply) =
            post_raw(&rig.server, &[("authorization", bearer())], body.clone()).await;
        assert_eq!(status, 400, "{}", String::from_utf8_lossy(&body));
        assert!(reply["error"].as_str().is_some_and(|e| !e.is_empty()));
    }
    assert!(rig.host.shown.lock().unwrap().is_empty());
}

#[tokio::test]
async fn only_post_ask_exists() {
    let rig = rig();
    let other = rig.server.url().replace("/ask", "/other");
    let res = client()
        .post(other)
        .header("authorization", bearer())
        .body("{}")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status().as_u16(), 404);
    let res = client()
        .get(rig.server.url())
        .header("authorization", bearer())
        .send()
        .await
        .unwrap();
    assert_eq!(res.status().as_u16(), 405);
    assert!(rig.host.shown.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_second_question_while_one_waits_is_refused_at_once() {
    let rig = rig();
    let first = spawn_ask(&rig, "First?", None);
    let id = waiting(&rig.desk).await;

    let started = Instant::now();
    let (status, body) = ask_with(&rig.server, "Second?", None).await;
    assert_eq!(status, 200);
    assert_eq!(body["outcome"], "busy");
    assert_eq!(body["message"], "Keebye is busy with another question.");
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "refused at once"
    );

    // The first is untouched and still the one showing.
    assert_eq!(rig.desk.pending(), Some(id));
    assert_eq!(rig.host.showing().as_deref(), Some("First?"));
    assert!(rig.desk.answer(id, "one"));
    assert_eq!(first.await.unwrap().1["text"], "one");

    // With the desk free again the next question is taken.
    let third = spawn_ask(&rig, "Third?", None);
    let next = waiting(&rig.desk).await;
    assert_ne!(next, id);
    assert!(!rig.desk.answer(id, "late"), "the first id is spent");
    assert!(rig.desk.answer(next, "three"));
    assert_eq!(third.await.unwrap().1["text"], "three");
}

#[tokio::test]
async fn an_unanswered_question_times_out_and_leaves_the_pill() {
    let rig = rig();
    let started = Instant::now();
    // Below the minimum: held to 10 seconds.
    let (status, body) = ask_with(&rig.server, "Anyone there?", Some(1)).await;
    let waited = started.elapsed();
    assert_eq!(status, 200);
    assert_eq!(body["outcome"], "timed_out");
    assert_eq!(
        body["message"],
        "The question timed out before the user answered."
    );
    assert!(waited >= Duration::from_secs(9), "{waited:?}");
    assert!(waited < Duration::from_secs(20), "{waited:?}");
    assert_eq!(rig.desk.pending(), None);
    assert_eq!(
        *rig.host.shown.lock().unwrap(),
        vec![Some("Anyone there?".to_string()), None]
    );
}

#[tokio::test]
async fn dismissing_from_the_pill_ends_the_question() {
    let rig = rig();
    assert!(!rig.desk.dismiss(), "nothing to dismiss yet");
    let call = spawn_ask(&rig, "Shall I continue?", None);
    let id = waiting(&rig.desk).await;

    assert!(rig.desk.dismiss());

    let (status, body) = call.await.unwrap();
    assert_eq!(status, 200);
    assert_eq!(body["outcome"], "dismissed");
    assert_eq!(body["message"], "The user dismissed the question.");
    assert_eq!(rig.host.showing(), None);
    assert!(!rig.desk.answer(id, "too late"));
}

#[tokio::test]
async fn a_caller_that_hangs_up_takes_its_question_with_it() {
    let rig = rig();
    let call = spawn_ask(&rig, "Still there?", None);
    waiting(&rig.desk).await;

    call.abort();
    let _ = call.await;

    cleared(&rig.desk).await;
    assert_eq!(rig.host.showing(), None);
}

#[tokio::test]
async fn turned_off_or_secure_input_refuses_without_showing_anything() {
    let rig = rig();
    rig.host.enabled.store(false, Ordering::SeqCst);
    let (status, body) = ask_with(&rig.server, "Hello?", None).await;
    assert_eq!(status, 200);
    assert_eq!(body["outcome"], "off");
    assert_eq!(body["message"], "Asking by voice is turned off in Keebye.");

    rig.host.enabled.store(true, Ordering::SeqCst);
    rig.host.secure.store(true, Ordering::SeqCst);
    let (status, body) = ask_with(&rig.server, "Hello?", None).await;
    assert_eq!(status, 200);
    assert_eq!(body["outcome"], "secure_input");
    assert!(body["message"].as_str().unwrap().contains("secure input"));

    assert!(rig.host.shown.lock().unwrap().is_empty());
    assert_eq!(rig.desk.pending(), None);
}

#[tokio::test]
async fn a_free_account_is_told_asking_needs_pro_and_nothing_is_shown() {
    let rig = rig();
    rig.host.pro.store(false, Ordering::SeqCst);
    let (status, body) = ask_with(&rig.server, "Hello?", None).await;
    assert_eq!(status, 200);
    assert_eq!(body["outcome"], "failed");
    assert_eq!(body["message"], "Asking by voice needs Keebye Pro.");
    assert!(rig.host.shown.lock().unwrap().is_empty());
    assert_eq!(rig.desk.pending(), None);
}

#[tokio::test]
async fn a_question_stays_with_its_session_even_if_the_next_account_has_pro() {
    let rig = rig();
    let call = spawn_ask(&rig, "Should I continue?", None);
    let id = waiting(&rig.desk).await;
    rig.host.epoch.store(2, Ordering::SeqCst);
    assert_eq!(rig.desk.waiting(), None);
    assert_eq!(rig.host.showing(), None);
    assert!(!rig.desk.answer(id, "words from the next session"));
    let body = call.await.unwrap().1;
    assert_eq!(body["outcome"], "off");
    assert!(body.get("text").is_none());
}

#[tokio::test]
async fn revoking_access_after_the_press_keeps_the_answer_private() {
    let rig = rig();
    let call = spawn_ask(&rig, "Still working?", None);
    let id = waiting(&rig.desk).await;
    assert!(rig.desk.hold(id));
    rig.host.pro.store(false, Ordering::SeqCst);
    assert!(!rig.desk.answer(id, "private dictation"));
    let body = call.await.unwrap().1;
    assert_eq!(body["outcome"], "off");
    assert!(body.get("text").is_none());
    assert_eq!(rig.host.showing(), None);
}

#[tokio::test]
async fn turning_the_setting_off_ends_a_waiting_question() {
    let rig = rig();
    let call = spawn_ask(&rig, "Hello?", None);
    waiting(&rig.desk).await;
    assert!(rig.desk.close());
    assert_eq!(call.await.unwrap().1["outcome"], "off");
    assert_eq!(rig.host.showing(), None);
}

#[tokio::test]
async fn the_question_is_shown_as_one_plain_line() {
    let rig = rig();
    let call = spawn_ask(
        &rig,
        "<b>Deploy</b>\nnow?\u{0007}  <script>alert(1)</script>",
        None,
    );
    let id = waiting(&rig.desk).await;
    // Nothing is interpreted or stripped: the pill sets this as text.
    assert_eq!(
        rig.host.showing().as_deref(),
        Some("<b>Deploy</b> now? <script>alert(1)</script>")
    );
    assert!(rig.desk.answer(id, "yes"));
    call.await.unwrap();
}

#[tokio::test]
async fn debug_never_prints_the_token() {
    let rig = rig();
    assert!(!format!("{:?}", rig.server).contains(TOKEN));
}

#[tokio::test]
async fn an_answer_still_being_spoken_at_the_deadline_is_delivered() {
    let rig = rig();
    let started = Instant::now();
    let call = spawn_ask(&rig, "Which branch?", Some(10));
    let id = waiting(&rig.desk).await;

    // The user holds the key at nine seconds and talks for four.
    tokio::time::sleep(Duration::from_secs(9)).await;
    assert!(rig.desk.hold(id));
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert_eq!(
        rig.desk.pending(),
        Some(id),
        "the deadline passed, it waits"
    );
    assert_eq!(rig.host.showing().as_deref(), Some("Which branch?"));
    assert!(rig.desk.answer(id, "the staging one"));
    rig.desk.release(id);

    let (status, body) = call.await.unwrap();
    assert_eq!(status, 200);
    assert_eq!(body["outcome"], "answered");
    assert_eq!(body["text"], "the staging one");
    assert!(started.elapsed() >= Duration::from_secs(13));
}

#[tokio::test]
async fn a_cancelled_answer_past_the_deadline_lets_the_question_time_out() {
    let rig = rig();
    let call = spawn_ask(&rig, "Which branch?", Some(10));
    let id = waiting(&rig.desk).await;
    tokio::time::sleep(Duration::from_secs(9)).await;
    assert!(rig.desk.hold(id));
    tokio::time::sleep(Duration::from_secs(2)).await;
    // Escape: the recording is thrown away and the hold given back.
    rig.desk.release(id);

    let (_, body) = call.await.unwrap();
    assert_eq!(body["outcome"], "timed_out");
    assert_eq!(rig.desk.pending(), None);
    assert_eq!(rig.host.showing(), None);
}

#[tokio::test]
async fn a_hold_does_not_stop_a_dismissal_or_a_hang_up() {
    let rig = rig();
    let call = spawn_ask(&rig, "Shall I?", None);
    let id = waiting(&rig.desk).await;
    assert!(rig.desk.hold(id));
    assert!(rig.desk.dismiss());
    assert_eq!(call.await.unwrap().1["outcome"], "dismissed");
    // The words spoken meanwhile find no question (the app then keeps them
    // in history and says so; see `keebye_core::ask::orphaned`).
    assert!(!rig.desk.answer(id, "yes, go ahead"));

    // A fresh desk: on the first one the dismissal's cooldown is running.
    let rig = self::rig();
    let call = spawn_ask(&rig, "Still there?", None);
    let id = waiting(&rig.desk).await;
    assert!(rig.desk.hold(id));
    call.abort();
    let _ = call.await;
    cleared(&rig.desk).await;
    assert!(!rig.desk.answer(id, "yes"));
}

// ---------------------------------------------------------------------------
// Proving who is listening, and how often an agent may ask
// ---------------------------------------------------------------------------

async fn hello(server: &Server, headers: &[(&str, String)], body: Value) -> (u16, Value) {
    let url = server.url().replace("/ask", "/hello");
    let mut req = client().post(url).json(&body);
    for (name, value) in headers {
        req = req.header(*name, value);
    }
    let res = req.send().await.expect("request");
    let status = res.status().as_u16();
    (status, res.json().await.unwrap_or(Value::Null))
}

#[tokio::test]
async fn the_listener_proves_it_holds_the_token_without_being_sent_it() {
    let rig = rig();
    let nonce = "0123456789abcdef0123456789abcdef";
    let (status, body) = hello(&rig.server, &[], json!({"nonce": nonce})).await;
    assert_eq!(status, 200);
    assert_eq!(body["proof"], ask::proof(TOKEN, nonce));
    // Nothing was shown, and no token was needed.
    assert!(rig.host.shown.lock().unwrap().is_empty());

    // A web page cannot use it, and neither can a re-pointed host name.
    let (status, _) = hello(
        &rig.server,
        &[("origin", "https://evil.example".to_string())],
        json!({"nonce": nonce}),
    )
    .await;
    assert_eq!(status, 403);
    let (status, _) = hello(
        &rig.server,
        &[("host", "evil.example".to_string())],
        json!({"nonce": nonce}),
    )
    .await;
    assert_eq!(status, 403);
    for bad in [json!({"nonce": "short"}), json!({"nonce": 7}), json!({})] {
        assert_eq!(hello(&rig.server, &[], bad).await.0, 400);
    }
}

#[tokio::test]
async fn a_question_right_after_a_dismissal_is_refused_and_not_shown() {
    let rig = rig();
    let call = spawn_ask(&rig, "First?", None);
    waiting(&rig.desk).await;
    assert!(rig.desk.dismiss());
    assert_eq!(call.await.unwrap().1["outcome"], "dismissed");

    let (status, body) = ask_with(&rig.server, "And now?", None).await;
    assert_eq!(status, 200);
    assert_eq!(body["outcome"], "failed");
    let message = body["message"].as_str().unwrap();
    assert!(message.contains("will not show another"), "{message}");
    assert_eq!(rig.desk.pending(), None);
    assert_eq!(
        *rig.host.shown.lock().unwrap(),
        vec![Some("First?".to_string()), None],
        "the second question never reached the pill"
    );
}

#[tokio::test]
async fn an_agent_that_asks_and_hangs_up_in_a_loop_is_stopped_at_six() {
    let rig = rig();
    for n in 0..6 {
        let call = spawn_ask(&rig, "Again?", None);
        waiting(&rig.desk).await;
        call.abort();
        let _ = call.await;
        cleared(&rig.desk).await;
        assert_eq!(rig.host.shown.lock().unwrap().len(), 2 * (n + 1));
    }
    let (_, body) = ask_with(&rig.server, "Again?", None).await;
    assert_eq!(body["outcome"], "failed");
    assert!(body["message"].as_str().unwrap().contains("6 questions"));
    assert_eq!(
        rig.host.shown.lock().unwrap().len(),
        12,
        "the seventh was not shown"
    );
}

#[tokio::test]
async fn an_answered_question_can_be_followed_by_another_at_once() {
    let rig = rig();
    for answer in ["one", "two"] {
        let call = spawn_ask(&rig, "Next?", None);
        let id = waiting(&rig.desk).await;
        assert!(rig.desk.answer(id, answer));
        assert_eq!(call.await.unwrap().1["text"], answer);
    }
}

#[tokio::test]
async fn closing_the_desk_forgets_the_cooldown() {
    // Switching the setting off and on is how the user allows questions again.
    let rig = rig();
    let call = spawn_ask(&rig, "First?", None);
    waiting(&rig.desk).await;
    assert!(rig.desk.dismiss());
    let _ = call.await;
    assert_eq!(
        ask_with(&rig.server, "Soon?", None).await.1["outcome"],
        "failed"
    );

    rig.desk.close();
    let call = spawn_ask(&rig, "After the switch?", None);
    let id = waiting(&rig.desk).await;
    assert!(rig.desk.answer(id, "yes"));
    assert_eq!(call.await.unwrap().1["outcome"], "answered");
}

#[tokio::test]
async fn two_dismissals_in_a_row_switch_asking_off_and_say_how_to_switch_it_back() {
    let clock = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let rig = rig_at(Some(Arc::clone(&clock)));

    let call = spawn_ask(&rig, "First?", None);
    waiting(&rig.desk).await;
    assert!(rig.desk.dismiss());
    let _ = call.await;
    assert!(
        rig.host.notices.lock().unwrap().is_empty(),
        "one is not two"
    );

    // A minute later, past the cooldown, the agent asks again.
    clock.store(60_000, Ordering::SeqCst);
    let call = spawn_ask(&rig, "Second?", None);
    waiting(&rig.desk).await;
    assert!(rig.desk.dismiss());
    assert_eq!(call.await.unwrap().1["outcome"], "dismissed");
    let notices = rig.host.notices.lock().unwrap().clone();
    assert_eq!(notices.len(), 1);
    assert!(notices[0].contains("Agents can ask you"), "{}", notices[0]);

    // Off for good, however long the agent waits.
    clock.store(6 * 60 * 60_000, Ordering::SeqCst);
    let (_, body) = ask_with(&rig.server, "Third?", None).await;
    assert_eq!(body["outcome"], "failed");
    assert!(body["message"]
        .as_str()
        .unwrap()
        .contains("Do not ask again"));
    assert_eq!(
        rig.host.shown.lock().unwrap().len(),
        4,
        "the third was not shown"
    );
    assert!(
        rig.host.enabled.load(Ordering::SeqCst),
        "the setting is untouched"
    );

    // The user switches the setting off and on.
    rig.desk.close();
    let call = spawn_ask(&rig, "Fourth?", None);
    let id = waiting(&rig.desk).await;
    assert!(rig.desk.answer(id, "fine"));
    assert_eq!(call.await.unwrap().1["outcome"], "answered");
}
