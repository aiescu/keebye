//! The voice-tasks client against a fake Factory that speaks
//! `docs/voice-tasks.md` over a real loopback socket.
//!
//! The fake is a few lines of `std::net`: it records every request it gets,
//! applies the contract's rules (bearer token, no `Origin`, unknown fields
//! refused) and answers from a fixed script.

#![cfg(not(target_os = "windows"))]

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use keebye_core::tasks::JobState;
use keebye_lib::dispatch;
use keebye_lib::factory_tasks::{self, block_on, Endpoint, NOT_AVAILABLE};
use serde_json::{json, Value};

const TASKS_TOKEN: &str = "tasks-token-0123456789abcdef";
const INTAKE_TOKEN: &str = "intake-token-fedcba9876543210";

/// One request as the fake Factory saw it.
#[derive(Clone, Debug)]
struct Seen {
    method: String,
    /// Path and query, as sent.
    target: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

impl Seen {
    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).expect("JSON body")
    }
}

struct Factory {
    port: u16,
    seen: Arc<Mutex<Vec<Seen>>>,
}

impl Factory {
    fn last(&self) -> Seen {
        self.seen
            .lock()
            .unwrap()
            .last()
            .cloned()
            .expect("a request")
    }

    fn count(&self) -> usize {
        self.seen.lock().unwrap().len()
    }

    fn discovery(&self, tasks: Option<Value>) -> Vec<u8> {
        let mut file = json!({
            "version": 1,
            "url": format!("http://127.0.0.1:{}/api/intake", self.port),
            "token": INTAKE_TOKEN,
            "name": "Test Factory",
        });
        if let Some(tasks) = tasks {
            file["tasks"] = tasks;
        }
        serde_json::to_vec(&file).unwrap()
    }

    fn endpoint(&self) -> Endpoint {
        self.endpoint_with_token(TASKS_TOKEN)
    }

    fn endpoint_with_token(&self, token: &str) -> Endpoint {
        let tasks = json!({
            "base": format!("http://127.0.0.1:{}/api/keebye", self.port),
            "token": token,
        });
        factory_tasks::endpoint_from_discovery(&self.discovery(Some(tasks))).expect("endpoint")
    }
}

fn job(id: &str, state: &str) -> Value {
    json!({
        "id": id, "label": "keebye · builder", "project": "keebye",
        "task": "Fix the pill staying on Listening after release",
        "state": state,
        "question": (state == "needs_you").then_some("Should it also cover custom hotkeys?"),
        "summary": (state == "done").then_some("Fixed in one file."),
        "updated_at": "2026-11-23T10:02:11Z",
    })
}

fn error(status: u16, sentence: &str) -> (u16, Value) {
    (status, json!({ "error": sentence }))
}

/// Whether `body` is a JSON object with only `allowed` keys.
fn only_fields(body: &[u8], allowed: &[&str]) -> bool {
    serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|v| v.as_object().cloned())
        .is_some_and(|o| o.keys().all(|k| allowed.contains(&k.as_str())))
}

/// The fake Factory's answer to one request.
fn answer(req: &Seen) -> (u16, Value) {
    if req.headers.contains_key("origin") {
        return error(403, "Not from a web page.");
    }
    let bearer = req.headers.get("authorization").map(String::as_str);
    if req.target == "/api/intake" {
        if bearer != Some(&format!("Bearer {INTAKE_TOKEN}")) {
            return error(401, "Bad token.");
        }
        return (
            202,
            json!({"id": "idea-1", "suggestion": {"label": "keebye · idea"}}),
        );
    }
    if bearer != Some(&format!("Bearer {TASKS_TOKEN}")) {
        return error(401, "Bad token.");
    }
    let Some(route) = req.target.strip_prefix("/api/keebye") else {
        return error(404, "No such route.");
    };
    match (req.method.as_str(), route) {
        ("GET", "/projects") => (
            200,
            json!({"projects": [{"id": "p-keebye", "name": "keebye"},
                                 {"id": "p-geekbye", "name": "geek-bye"}]}),
        ),
        ("POST", "/compose") => {
            if !only_fields(&req.body, &["text", "spoken_at", "hints"]) {
                return error(422, "Unknown field.");
            }
            match req.json()["text"].as_str() {
                Some("no sentence") => (500, json!({})),
                Some("echo the token") => error(500, &format!("Bad state for {TASKS_TOKEN}.")),
                Some("garbage") => (200, json!({"draft": "nope"})),
                // No role fits: the real Factory sends a null specialist.
                Some("nobody fits") => (
                    200,
                    json!({"draft_id": "d-none",
                           "project": {"id": "p-keebye", "name": "keebye"},
                           "specialist": null, "task": "Do the thing",
                           "label": "keebye", "autonomy": "read", "question": null}),
                ),
                _ => (
                    200,
                    json!({"draft_id": "d1",
                           "project": {"id": "p-keebye", "name": "keebye"},
                           "specialist": "builder",
                           "task": "Fix the pill staying on Listening after release",
                           "label": "keebye · builder", "autonomy": "edit",
                           "question": null}),
                ),
            }
        }
        ("POST", "/start") => {
            if !only_fields(&req.body, &["draft_id", "project_id", "task"]) {
                return error(422, "Unknown field.");
            }
            match req.json()["draft_id"].as_str() {
                Some("d-expired") => error(410, "That draft expired. Say it again."),
                _ => (202, json!({"job_id": "j1", "label": "keebye · builder"})),
            }
        }
        ("GET", "/jobs?limit=20") => (
            200,
            json!({"jobs": [job("j2", "running"), job("j1", "done")]}),
        ),
        ("GET", "/jobs/j1") => (200, job("j1", "needs_you")),
        ("GET", "/jobs/j-new-state") => (200, job("j-new-state", "paused")),
        // A job whose summary alone is larger than Keebye reads.
        ("GET", "/jobs/j-huge") => {
            let mut huge = job("j-huge", "done");
            huge["summary"] = json!("x".repeat(factory_tasks::MAX_RESPONSE_BYTES));
            (200, huge)
        }
        ("POST", "/jobs/j-huge/cancel") => {
            error(409, &"y".repeat(factory_tasks::MAX_RESPONSE_BYTES))
        }
        // Just under the limit is still read.
        ("GET", "/jobs/j-big") => {
            let mut big = job("j-big", "done");
            big["summary"] = json!("x".repeat(factory_tasks::MAX_RESPONSE_BYTES - 1024));
            (200, big)
        }
        ("POST", "/jobs/j1/respond") => {
            if !only_fields(&req.body, &["text"]) {
                return error(422, "Unknown field.");
            }
            (200, job("j1", "running"))
        }
        ("POST", "/jobs/j-done/respond") => error(409, "That task isn't waiting for you."),
        ("POST", "/jobs/j1/cancel") if req.body.is_empty() => (200, job("j1", "cancelled")),
        // Another scope's job is 404 here, never 403.
        _ => error(404, "No such task."),
    }
}

fn serve(mut stream: TcpStream, seen: &Mutex<Vec<Seen>>) -> Option<()> {
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let mut parts = line.split_whitespace();
    let (method, target) = (parts.next()?.to_string(), parts.next()?.to_string());
    let mut headers = HashMap::new();
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).ok()?;
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        let (name, value) = line.split_once(':')?;
        headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
    }
    let length = headers
        .get("content-length")
        .and_then(|l| l.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = vec![0; length];
    reader.read_exact(&mut body).ok()?;
    let req = Seen {
        method,
        target,
        headers,
        body,
    };
    let (status, reply) = answer(&req);
    seen.lock().unwrap().push(req);
    let reply = serde_json::to_vec(&reply).unwrap();
    let head = format!(
        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        reply.len()
    );
    stream.write_all(head.as_bytes()).ok()?;
    stream.write_all(&reply).ok()
}

/// Start a fake Factory on an ephemeral loopback port.
fn fake_factory() -> Factory {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_by_server = Arc::clone(&seen);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let _ = serve(stream, &seen_by_server);
        }
    });
    Factory { port, seen }
}

fn discovery_with_base(base: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "version": 1, "url": "http://127.0.0.1:9/api/intake", "token": INTAKE_TOKEN,
        "tasks": {"base": base, "token": TASKS_TOKEN},
    }))
    .unwrap()
}

#[test]
fn only_the_loopback_tasks_base_is_accepted() {
    let ok = factory_tasks::endpoint_from_discovery(&discovery_with_base(
        "http://127.0.0.1:8765/api/keebye",
    ))
    .expect("the contract's base");
    assert_eq!(ok.name(), "Aiescu Factory");

    for base in [
        "http://evil.example:8765/api/keebye",
        "http://192.168.1.10:8765/api/keebye",
        "http://0.0.0.0:8765/api/keebye",
        "http://localhost:8765/api/keebye",
        "http://[::1]:8765/api/keebye",
        "https://127.0.0.1:8765/api/keebye",
        "http://127.0.0.1/api/keebye",
        "http://127.0.0.1:0/api/keebye",
        "http://127.0.0.1:70000/api/keebye",
        "http://user@127.0.0.1:8765/api/keebye",
        "http://user:pw@127.0.0.1:8765/api/keebye",
        "http://127.0.0.1:8765@evil.example/api/keebye",
        "http://127.0.0.1.evil.example:8765/api/keebye",
        "http://127.0.0.1:8765/api/keebye/",
        "http://127.0.0.1:8765/api/keebye/jobs",
        "http://127.0.0.1:8765/api/keebye/../admin",
        "http://127.0.0.1:8765/api/keebye?x=1",
        "http://127.0.0.1:8765/api/keebye#f",
        "http://127.0.0.1:8765/api/intake",
        "http://127.0.0.1:8765/api",
        "http://127.0.0.1:8765",
        " http://127.0.0.1:8765/api/keebye",
        "HTTP://127.0.0.1:8765/api/keebye",
        "",
    ] {
        let err =
            factory_tasks::endpoint_from_discovery(&discovery_with_base(base)).expect_err(base);
        assert_eq!(
            err, "Refused: Factory tasks must run on this Mac (127.0.0.1)",
            "{base}"
        );
        assert!(!err.contains(TASKS_TOKEN));
    }
}

#[test]
fn a_refused_base_never_opens_a_socket() {
    let factory = fake_factory();
    for base in [
        format!("http://localhost:{}/api/keebye", factory.port),
        format!("http://127.0.0.1:{}/api/keebye/", factory.port),
        format!("http://user@127.0.0.1:{}/api/keebye", factory.port),
    ] {
        assert!(factory_tasks::endpoint_from_discovery(&discovery_with_base(&base)).is_err());
    }
    assert_eq!(factory.count(), 0);
}

#[test]
fn a_discovery_file_without_tasks_is_not_available() {
    let factory = fake_factory();
    assert_eq!(
        factory_tasks::endpoint_from_discovery(&factory.discovery(None)),
        Err(NOT_AVAILABLE.to_string())
    );
    for unreadable in [json!(null), json!({}), json!({"base": "x"}), json!("on")] {
        assert_eq!(
            factory_tasks::endpoint_from_discovery(&factory.discovery(Some(unreadable.clone()))),
            Err(NOT_AVAILABLE.to_string()),
            "{unreadable}"
        );
    }
    assert_eq!(
        factory_tasks::endpoint_from_discovery(b"not json"),
        Err("Factory's connection file is unreadable — run factory keebye on".to_string())
    );
    assert_eq!(factory.count(), 0);
}

#[test]
fn projects_are_listed_with_the_bearer_token_and_no_origin() {
    let factory = fake_factory();
    let projects = block_on(factory.endpoint().projects()).expect("projects");
    assert_eq!(projects.len(), 2);
    assert_eq!(projects[0].id, "p-keebye");
    assert_eq!(projects[1].name, "geek-bye");

    let seen = factory.last();
    assert_eq!(seen.method, "GET");
    assert_eq!(seen.target, "/api/keebye/projects");
    assert_eq!(
        seen.headers.get("authorization").map(String::as_str),
        Some(&*format!("Bearer {TASKS_TOKEN}"))
    );
    assert_eq!(
        seen.headers.get("host").map(String::as_str),
        Some(&*format!("127.0.0.1:{}", factory.port))
    );
    assert!(!seen.headers.contains_key("origin"));
}

#[test]
fn compose_sends_the_contract_body_and_returns_the_draft() {
    let factory = fake_factory();
    let endpoint = factory.endpoint();
    let draft = block_on(endpoint.compose(
        "fix the stuck pill in keebye",
        Some("p-keebye"),
        Some(Path::new("/Users/me/keebye")),
        "auto",
    ))
    .expect("draft");
    assert_eq!(draft.draft_id, "d1");
    assert_eq!(
        draft.project.as_ref().map(|p| p.id.as_str()),
        Some("p-keebye")
    );
    assert_eq!(draft.autonomy, "edit");
    assert_eq!(draft.question, None);

    let seen = factory.last();
    assert_eq!(
        (seen.method.as_str(), seen.target.as_str()),
        ("POST", "/api/keebye/compose")
    );
    let body = seen.json();
    assert_eq!(body["text"], "fix the stuck pill in keebye");
    assert_eq!(
        body["hints"],
        json!({"project": "p-keebye", "cwd": "/Users/me/keebye"})
    );
    let spoken_at = body["spoken_at"].as_str().expect("spoken_at");
    assert_eq!(spoken_at.len(), 20, "{spoken_at}");
    assert!(spoken_at.ends_with('Z') && spoken_at.contains('T'));
    assert_eq!(body.as_object().unwrap().len(), 3);

    // No hints at all: the object is left out rather than sent empty.
    block_on(endpoint.compose("tidy the readme", None, None, "auto")).expect("draft");
    let body = factory.last().json();
    assert_eq!(body.as_object().unwrap().len(), 2);
    assert!(body.get("hints").is_none());

    // One hint: only that field.
    block_on(endpoint.compose("tidy the readme", Some("p-keebye"), None, "auto")).expect("draft");
    assert_eq!(
        factory.last().json()["hints"],
        json!({"project": "p-keebye"})
    );
}

#[test]
fn compose_with_hint_reads_the_projects_and_names_the_one_spoken() {
    let factory = fake_factory();
    let endpoint = factory.endpoint();
    let composed = block_on(factory_tasks::compose_with_hint(
        &endpoint,
        "update geek bye pricing",
        None,
        Some("p-keebye"),
        "auto",
    ))
    .expect("composed");
    assert_eq!(composed.hint.as_deref(), Some("p-geekbye"));
    assert_eq!(
        factory.last().json()["hints"],
        json!({"project": "p-geekbye"})
    );
    assert_eq!(factory.count(), 2, "projects, then compose");

    // The folder, then the last project used.
    let by_folder = block_on(factory_tasks::compose_with_hint(
        &endpoint,
        "fix the stuck pill",
        Some(Path::new("/Users/me/code/keebye/src-tauri")),
        Some("p-geekbye"),
        "auto",
    ))
    .expect("composed");
    assert_eq!(by_folder.hint.as_deref(), Some("p-keebye"));
    let by_last = block_on(factory_tasks::compose_with_hint(
        &endpoint,
        "fix the stuck pill",
        None,
        Some("p-geekbye"),
        "auto",
    ))
    .expect("composed");
    assert_eq!(by_last.hint.as_deref(), Some("p-geekbye"));

    // What the dashboard receives: the compose response, flat, plus `hint`.
    let payload = serde_json::to_value(&by_last).unwrap();
    assert_eq!(payload["draft_id"], "d1");
    assert_eq!(payload["hint"], "p-geekbye");
    assert_eq!(payload["question"], Value::Null);
}

#[test]
fn text_that_cannot_be_a_task_is_refused_before_a_request() {
    let factory = fake_factory();
    let endpoint = factory.endpoint();
    assert_eq!(
        block_on(endpoint.compose("   ", None, None, "auto")),
        Err("Nothing to make a task from".to_string())
    );
    let long = "a".repeat(4001);
    let err = block_on(endpoint.compose(&long, None, None, "auto")).unwrap_err();
    assert_eq!(
        err,
        "That's too long for one task (4000 characters at most)"
    );
    assert_eq!(factory.count(), 0);
    block_on(endpoint.compose(&"é".repeat(4000), None, None, "auto")).expect("4000 characters fit");
}

#[test]
fn start_sends_only_the_overrides_given() {
    let factory = fake_factory();
    let endpoint = factory.endpoint();
    let started = block_on(endpoint.start("d1", None, None)).expect("started");
    assert_eq!(started.job_id, "j1");
    assert_eq!(started.label, "keebye · builder");
    let seen = factory.last();
    assert_eq!(
        (seen.method.as_str(), seen.target.as_str()),
        ("POST", "/api/keebye/start")
    );
    assert_eq!(seen.json(), json!({"draft_id": "d1"}));

    block_on(endpoint.start("d1", Some("p-geekbye"), Some("Fix it properly"))).expect("started");
    assert_eq!(
        factory.last().json(),
        json!({"draft_id": "d1", "project_id": "p-geekbye", "task": "Fix it properly"})
    );
    assert_eq!(
        serde_json::to_value(&started).unwrap(),
        json!({"job_id": "j1", "label": "keebye · builder"})
    );
}

#[test]
fn jobs_are_listed_and_read_one_by_one() {
    let factory = fake_factory();
    let endpoint = factory.endpoint();
    let jobs = block_on(endpoint.jobs()).expect("jobs");
    assert_eq!(factory.last().target, "/api/keebye/jobs?limit=20");
    assert_eq!(jobs.len(), 2);
    assert_eq!(jobs[0].state, JobState::Running);
    assert_eq!(jobs[1].state, JobState::Done);
    assert_eq!(jobs[1].summary.as_deref(), Some("Fixed in one file."));
    assert!(keebye_core::tasks::should_poll(&jobs));

    let one = block_on(endpoint.job("j1")).expect("job");
    assert_eq!(factory.last().target, "/api/keebye/jobs/j1");
    assert_eq!(one.state, JobState::NeedsYou);
    assert_eq!(
        one.question.as_deref(),
        Some("Should it also cover custom hotkeys?")
    );
}

#[test]
fn respond_and_cancel_return_the_job() {
    let factory = fake_factory();
    let endpoint = factory.endpoint();
    let answered =
        block_on(endpoint.respond("j1", "yes, custom hotkeys too", "edit")).expect("job");
    assert_eq!(answered.state, JobState::Running);
    let seen = factory.last();
    assert_eq!(
        (seen.method.as_str(), seen.target.as_str()),
        ("POST", "/api/keebye/jobs/j1/respond")
    );
    assert_eq!(seen.json(), json!({"text": "yes, custom hotkeys too"}));

    let cancelled = block_on(endpoint.cancel("j1")).expect("job");
    assert_eq!(cancelled.state, JobState::Cancelled);
    let seen = factory.last();
    assert_eq!(
        (seen.method.as_str(), seen.target.as_str()),
        ("POST", "/api/keebye/jobs/j1/cancel")
    );
    assert!(seen.body.is_empty(), "cancel carries no body");
}

#[test]
fn errors_are_the_servers_sentence() {
    let factory = fake_factory();
    let endpoint = factory.endpoint();
    assert_eq!(
        block_on(endpoint.start("d-expired", None, None)),
        Err("That draft expired. Say it again.".to_string())
    );
    assert_eq!(
        block_on(endpoint.respond("j-done", "hello", "edit")).unwrap_err(),
        "That task isn't waiting for you."
    );
    assert_eq!(
        block_on(endpoint.job("someone-elses")).unwrap_err(),
        "No such task."
    );
    assert_eq!(
        block_on(endpoint.cancel("someone-elses")).unwrap_err(),
        "No such task."
    );
}

#[test]
fn errors_without_a_usable_sentence_name_the_status() {
    let factory = fake_factory();
    let endpoint = factory.endpoint();
    assert_eq!(
        block_on(endpoint.compose("no sentence", None, None, "auto")).unwrap_err(),
        "Factory couldn't do that (HTTP 500)"
    );
    // A sentence that repeats the token is not shown.
    let err = block_on(endpoint.compose("echo the token", None, None, "auto")).unwrap_err();
    assert_eq!(err, "Factory couldn't do that (HTTP 500)");
    assert!(!err.contains(TASKS_TOKEN));
}

#[test]
fn an_answer_keebye_cannot_read_says_so() {
    let factory = fake_factory();
    let endpoint = factory.endpoint();
    let unreadable = "Factory sent an answer Keebye couldn't read";
    assert_eq!(
        block_on(endpoint.compose("garbage", None, None, "auto")).unwrap_err(),
        unreadable
    );
    // A job state this build does not know is refused, not guessed at.
    assert_eq!(
        block_on(endpoint.job("j-new-state")).unwrap_err(),
        unreadable
    );
}

#[test]
fn a_wrong_token_asks_to_reconnect() {
    let factory = fake_factory();
    let endpoint = factory.endpoint_with_token("stale-token-000000");
    let err = block_on(endpoint.projects()).unwrap_err();
    assert_eq!(err, "Reconnect: run factory keebye on");
    assert_eq!(
        block_on(endpoint.jobs()).unwrap_err(),
        "Reconnect: run factory keebye on"
    );
    // The intake token is a different secret: the tasks routes refuse it.
    let endpoint = factory.endpoint_with_token(INTAKE_TOKEN);
    assert_eq!(
        block_on(endpoint.start("d1", None, None)).unwrap_err(),
        "Reconnect: run factory keebye on"
    );
}

#[test]
fn nothing_listening_means_not_running() {
    let port = {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let endpoint = factory_tasks::endpoint_from_discovery(&discovery_with_base(&format!(
        "http://127.0.0.1:{port}/api/keebye"
    )))
    .unwrap();
    assert_eq!(
        block_on(endpoint.projects()).unwrap_err(),
        "Factory isn't running. Start it with: factory start"
    );
    // The hint is best-effort, but composing still needs the Factory.
    assert_eq!(
        block_on(factory_tasks::compose_with_hint(
            &endpoint, "x", None, None, "auto"
        ))
        .unwrap_err(),
        "Factory isn't running. Start it with: factory start"
    );
}

#[test]
fn an_id_that_is_not_plain_never_reaches_the_factory() {
    let factory = fake_factory();
    let endpoint = factory.endpoint();
    for id in [
        "../admin",
        "j1/cancel",
        "j1?limit=1",
        "",
        "..",
        "j 1",
        "j1#x",
    ] {
        assert_eq!(
            block_on(endpoint.job(id)).unwrap_err(),
            "That task can't be found"
        );
        assert_eq!(
            block_on(endpoint.respond(id, "x", "edit")).unwrap_err(),
            "That task can't be found"
        );
        assert_eq!(
            block_on(endpoint.cancel(id)).unwrap_err(),
            "That task can't be found"
        );
    }
    assert_eq!(factory.count(), 0);
}

#[test]
fn the_token_is_in_no_debug_output_and_no_error() {
    let factory = fake_factory();
    let endpoint = factory.endpoint();
    let debug = format!("{endpoint:?}");
    assert!(debug.contains("<redacted>"), "{debug}");
    assert!(!debug.contains(TASKS_TOKEN), "{debug}");

    let offer = dispatch::parse_tasks_offer(&factory.discovery(Some(json!({
        "base": format!("http://127.0.0.1:{}/api/keebye", factory.port),
        "token": TASKS_TOKEN,
    }))))
    .unwrap()
    .expect("offer");
    let debug = format!("{offer:?}");
    assert!(
        !debug.contains(TASKS_TOKEN) && !debug.contains(INTAKE_TOKEN),
        "{debug}"
    );

    let errors = [
        block_on(endpoint.start("d-expired", None, None)).map(|_| ()),
        block_on(endpoint.compose("no sentence", None, None, "auto")).map(|_| ()),
        block_on(endpoint.compose("echo the token", None, None, "auto")).map(|_| ()),
        block_on(endpoint.compose("garbage", None, None, "auto")).map(|_| ()),
        block_on(endpoint.job("../x")).map(|_| ()),
        block_on(endpoint.job("missing")).map(|_| ()),
        block_on(factory.endpoint_with_token("stale").projects()).map(|_| ()),
        factory_tasks::endpoint_from_discovery(&discovery_with_base("http://evil.example/"))
            .map(|_| ()),
    ];
    for result in errors {
        let err = result.expect_err("an error");
        assert!(
            !err.contains(TASKS_TOKEN) && !err.contains(INTAKE_TOKEN),
            "{err}"
        );
        assert!(!err.contains("stale"), "{err}");
    }
}

fn write_discovery(state_dir: &Path, bytes: &[u8]) {
    let dir = state_dir.join("integrations");
    std::fs::create_dir_all(&dir).expect("integrations dir");
    std::fs::write(dir.join("keebye.json"), bytes).expect("discovery file");
}

/// The discovery file end to end. The only test that sets
/// `FACTORY_STATE_DIR`; every other test passes the file's bytes in.
#[test]
fn the_discovery_file_is_reread_and_a_version_1_file_still_sends_ideas() {
    let factory = fake_factory();
    let state_dir: PathBuf =
        std::env::temp_dir().join(format!("keebye-factory-tasks-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&state_dir);
    std::env::set_var("FACTORY_STATE_DIR", &state_dir);
    // The Factory path, even on a Mac with Claude Code or Codex installed.
    std::env::set_var("KEEBYE_AI_FACTORY", "off");

    // No file: nothing is available, and it says how to connect.
    let status = factory_tasks::status();
    assert!(!status.available);
    assert_eq!(status.name, None);
    assert_eq!(
        factory_tasks::discover().unwrap_err(),
        "Factory not found — run factory keebye on"
    );

    // A version-1 file: tasks are not available, ideas go through as before.
    write_discovery(&state_dir, &factory.discovery(None));
    let status = factory_tasks::status();
    assert!(!status.available);
    assert_eq!(status.name.as_deref(), Some("Test Factory"));
    assert_eq!(factory_tasks::discover().unwrap_err(), NOT_AVAILABLE);
    assert_eq!(factory.count(), 0, "status never touches the network");
    assert_eq!(
        dispatch::send_idea("remember the milk"),
        Ok("Sent to Factory ✓ · keebye · idea".to_string())
    );
    let seen = factory.last();
    assert_eq!(seen.target, "/api/intake");
    assert_eq!(
        seen.headers.get("authorization").map(String::as_str),
        Some(&*format!("Bearer {INTAKE_TOKEN}"))
    );
    assert_eq!(seen.json()["text"], "remember the milk");

    // The same Factory starts offering tasks: picked up on the next call.
    let tasks = json!({
        "base": format!("http://127.0.0.1:{}/api/keebye", factory.port),
        "token": TASKS_TOKEN,
    });
    write_discovery(&state_dir, &factory.discovery(Some(tasks)));
    let status = factory_tasks::status();
    assert!(status.available);
    assert_eq!(status.name.as_deref(), Some("Test Factory"));
    let endpoint = factory_tasks::discover().expect("endpoint");
    assert_eq!(block_on(endpoint.projects()).expect("projects").len(), 2);
    assert_eq!(
        dispatch::send_idea("still an idea"),
        Ok("Sent to Factory ✓ · keebye · idea".to_string())
    );

    // A tasks base that points elsewhere is refused; ideas are unaffected.
    let foreign = json!({"base": "http://evil.example/api/keebye", "token": TASKS_TOKEN});
    write_discovery(&state_dir, &factory.discovery(Some(foreign)));
    assert!(!factory_tasks::status().available);
    assert_eq!(
        factory_tasks::discover().unwrap_err(),
        "Refused: Factory tasks must run on this Mac (127.0.0.1)"
    );
    assert!(dispatch::send_idea("and still an idea").is_ok());

    std::env::remove_var("FACTORY_STATE_DIR");
    let _ = std::fs::remove_dir_all(&state_dir);
}

#[test]
fn a_response_larger_than_256_kb_is_an_error_not_an_allocation() {
    let factory = fake_factory();
    let endpoint = factory.endpoint();
    assert_eq!(factory_tasks::MAX_RESPONSE_BYTES, 256 * 1024);
    assert_eq!(
        block_on(endpoint.job("j-huge")),
        Err(factory_tasks::TOO_LARGE.to_string())
    );
    // An error body is capped the same way.
    assert_eq!(
        block_on(endpoint.cancel("j-huge")),
        Err(factory_tasks::TOO_LARGE.to_string())
    );
    // Anything that fits is read as before.
    let big = block_on(endpoint.job("j-big")).expect("under the limit");
    assert_eq!(
        big.summary.map(|s| s.len()),
        Some(factory_tasks::MAX_RESPONSE_BYTES - 1024)
    );
}

#[test]
fn a_draft_with_no_specialist_is_composed_and_handed_on_with_null() {
    let factory = fake_factory();
    let endpoint = factory.endpoint();
    let draft =
        block_on(endpoint.compose("nobody fits", None, None, "auto")).expect("still a draft");
    assert_eq!(draft.specialist, None);
    assert_eq!(draft.draft_id, "d-none");
    // What the dashboard receives from `tasks_compose`.
    let composed = block_on(factory_tasks::compose_with_hint(
        &endpoint,
        "nobody fits",
        None,
        None,
        "auto",
    ))
    .expect("composed");
    let sent = serde_json::to_value(&composed).unwrap();
    assert_eq!(sent["specialist"], Value::Null);
    assert_eq!(sent["draft_id"], "d-none");
}
