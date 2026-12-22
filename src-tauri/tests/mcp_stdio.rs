//! The stdio MCP bridge, driven with scripted JSON-RPC sessions.
//!
//! Most tests run [`mcp_stdio::serve`] in-process with the app side faked by a
//! [`Backend`]. The last ones start the built `keebye` binary with the `mcp`
//! argument and point it at a real ask-by-voice listener running in this
//! process, so the whole path an agent uses is exercised: `main`'s dispatch
//! before Tauri, the discovery file, the loopback request, and stdout.

use std::io::{BufRead, BufReader, Cursor, Write};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use keebye_core::ask::Outcome;
use keebye_lib::ask::{self, Desk, Host};
use keebye_lib::mcp_stdio::{self, Backend, Cancel};
use serde_json::{json, Value};

const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Answers every question with `outcome` and records what it was asked.
struct Fake {
    outcome: Outcome,
    asked: Mutex<Vec<(String, u64)>>,
}

impl Fake {
    fn with(outcome: Outcome) -> Arc<Fake> {
        Arc::new(Fake {
            outcome,
            asked: Mutex::new(Vec::new()),
        })
    }
}

impl Backend for Fake {
    fn ask(&self, question: &str, timeout_secs: u64, _cancel: Cancel) -> Option<Outcome> {
        self.asked
            .lock()
            .unwrap()
            .push((question.to_string(), timeout_secs));
        Some(self.outcome.clone())
    }
}

/// Never answers: waits until the call is cancelled or the bridge shuts down.
struct Silent {
    stopped: AtomicBool,
}

impl Backend for Silent {
    fn ask(&self, _question: &str, _timeout_secs: u64, cancel: Cancel) -> Option<Outcome> {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(cancel.cancelled());
        self.stopped.store(true, Ordering::SeqCst);
        None
    }
}

/// A `Write` the test can read back after the bridge is done with it.
#[derive(Clone, Default)]
struct Stdout(Arc<Mutex<Vec<u8>>>);

impl Write for Stdout {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Feed `lines` to the bridge and return what it wrote, one value per line.
/// Asserts along the way that stdout is nothing but JSON-RPC messages.
fn run(backend: Arc<dyn Backend>, lines: &[String]) -> Vec<Value> {
    let mut input = lines.join("\n");
    input.push('\n');
    let stdout = Stdout::default();
    mcp_stdio::serve(Cursor::new(input.into_bytes()), stdout.clone(), backend).expect("serve");
    let bytes = stdout.0.lock().unwrap().clone();
    let text = String::from_utf8(bytes).expect("stdout is UTF-8");
    assert!(text.is_empty() || text.ends_with('\n'));
    text.lines().map(only_json_rpc).collect()
}

/// A stdout line must be one JSON-RPC response and nothing else.
fn only_json_rpc(line: &str) -> Value {
    let value: Value =
        serde_json::from_str(line).unwrap_or_else(|e| panic!("not JSON on stdout: {line:?}: {e}"));
    let message = value.as_object().expect("a JSON object");
    assert_eq!(message.get("jsonrpc"), Some(&json!("2.0")), "{line}");
    assert!(message.contains_key("id"), "{line}");
    assert!(
        message.contains_key("result") ^ message.contains_key("error"),
        "{line}"
    );
    assert!(
        !message.contains_key("method"),
        "a server never sends requests: {line}"
    );
    value
}

fn text(v: Value) -> String {
    v.to_string()
}

fn initialize(id: u64, version: &str) -> String {
    text(json!({
        "jsonrpc": "2.0", "id": id, "method": "initialize",
        "params": {
            "protocolVersion": version,
            "capabilities": {},
            "clientInfo": {"name": "probe", "version": "0.0.1"}
        }
    }))
}

fn initialized() -> String {
    text(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))
}

fn call(id: Value, arguments: Value) -> String {
    text(json!({
        "jsonrpc": "2.0", "id": id, "method": "tools/call",
        "params": {"name": "ask_user_by_voice", "arguments": arguments}
    }))
}

fn modern_meta() -> Value {
    json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientInfo": {"name": "probe", "version": "0.0.1"},
        "io.modelcontextprotocol/clientCapabilities": {}
    })
}

fn server_meta() -> Value {
    json!({"io.modelcontextprotocol/serverInfo": {"name": "keebye", "version": VERSION}})
}

const ALL_VERSIONS: [&str; 5] = [
    "2026-07-28",
    "2025-11-25",
    "2025-06-18",
    "2025-03-26",
    "2024-11-05",
];

fn tool() -> Value {
    json!({
        "name": "ask_user_by_voice",
        "title": "Ask the user by voice",
        "description": mcp_stdio::tool_definition()["description"],
        "inputSchema": {
            "type": "object",
            "properties": {
                "question": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": 500,
                    "description": "The question to show the user, in plain text."
                },
                "timeout_seconds": {
                    "type": "integer",
                    "minimum": 10,
                    "maximum": 600,
                    "default": 120,
                    "description": "How long to wait for the answer."
                }
            },
            "required": ["question"],
            "additionalProperties": false
        }
    })
}

#[test]
fn a_handshake_session_lists_the_tool_and_returns_the_dictated_answer() {
    let fake = Fake::with(Outcome::Answered("the staging branch".into()));
    let out = run(
        Arc::clone(&fake) as Arc<dyn Backend>,
        &[
            initialize(1, "2025-06-18"),
            initialized(),
            text(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})),
            call(
                json!(3),
                json!({"question": "Which branch should I deploy?", "timeout_seconds": 45}),
            ),
        ],
    );

    assert_eq!(out.len(), 3, "the notification is not answered: {out:?}");
    let instructions = out[0]["result"]["instructions"].clone();
    assert!(instructions.as_str().is_some_and(|s| !s.is_empty()));
    assert_eq!(
        out[0],
        json!({
            "jsonrpc": "2.0", "id": 1,
            "result": {
                "protocolVersion": "2025-06-18",
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "keebye", "version": VERSION},
                "instructions": instructions
            }
        })
    );
    assert_eq!(
        out[1],
        json!({"jsonrpc": "2.0", "id": 2, "result": {"tools": [tool()]}})
    );
    assert_eq!(
        out[2],
        json!({
            "jsonrpc": "2.0", "id": 3,
            "result": {
                "content": [{"type": "text", "text": "the staging branch"}],
                "isError": false
            }
        })
    );
    assert_eq!(
        *fake.asked.lock().unwrap(),
        vec![("Which branch should I deploy?".to_string(), 45)]
    );
}

#[test]
fn initialize_answers_with_the_clients_version_or_the_newest_handshake_one() {
    for (asked, answered) in [
        ("2025-11-25", "2025-11-25"),
        ("2025-06-18", "2025-06-18"),
        ("2025-03-26", "2025-03-26"),
        ("2024-11-05", "2024-11-05"),
        ("2030-01-01", "2025-11-25"),
        ("2026-07-28", "2025-11-25"),
        ("1.0.0", "2025-11-25"),
    ] {
        let out = run(Fake::with(Outcome::Dismissed), &[initialize(1, asked)]);
        assert_eq!(out[0]["result"]["protocolVersion"], answered, "{asked}");
    }
    let out = run(
        Fake::with(Outcome::Dismissed),
        &[text(
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}),
        )],
    );
    assert_eq!(out[0]["error"]["code"], -32602);
    assert!(out[0]["error"]["message"]
        .as_str()
        .unwrap()
        .contains("2025-11-25"));
}

#[test]
fn a_stateless_session_needs_no_handshake() {
    let fake = Fake::with(Outcome::Answered("yes".into()));
    let out = run(
        Arc::clone(&fake) as Arc<dyn Backend>,
        &[
            text(json!({
                "jsonrpc": "2.0", "id": "discover-1", "method": "server/discover",
                "params": {"_meta": modern_meta()}
            })),
            text(json!({
                "jsonrpc": "2.0", "id": 2, "method": "tools/list",
                "params": {"_meta": modern_meta()}
            })),
            text(json!({
                "jsonrpc": "2.0", "id": 3, "method": "ping",
                "params": {"_meta": modern_meta()}
            })),
            text(json!({
                "jsonrpc": "2.0", "id": 4, "method": "tools/call",
                "params": {
                    "name": "ask_user_by_voice",
                    "arguments": {"question": "Ship it?"},
                    "_meta": modern_meta()
                }
            })),
        ],
    );

    assert_eq!(out.len(), 4);
    let instructions = out[0]["result"]["instructions"].clone();
    assert_eq!(
        out[0],
        json!({
            "jsonrpc": "2.0", "id": "discover-1",
            "result": {
                "resultType": "complete",
                "supportedVersions": ALL_VERSIONS,
                "capabilities": {"tools": {}},
                "instructions": instructions,
                "_meta": server_meta()
            }
        })
    );
    assert_eq!(
        out[1],
        json!({
            "jsonrpc": "2.0", "id": 2,
            "result": {"resultType": "complete", "tools": [tool()], "_meta": server_meta()}
        })
    );
    assert_eq!(
        out[2],
        json!({
            "jsonrpc": "2.0", "id": 3,
            "result": {"resultType": "complete", "_meta": server_meta()}
        })
    );
    assert_eq!(
        out[3],
        json!({
            "jsonrpc": "2.0", "id": 4,
            "result": {
                "resultType": "complete",
                "content": [{"type": "text", "text": "yes"}],
                "isError": false,
                "_meta": server_meta()
            }
        })
    );
    assert_eq!(
        *fake.asked.lock().unwrap(),
        vec![("Ship it?".to_string(), 120)]
    );
}

#[test]
fn an_unknown_protocol_version_is_refused_with_the_supported_list() {
    let fake = Fake::with(Outcome::Answered("never".into()));
    let out = run(
        Arc::clone(&fake) as Arc<dyn Backend>,
        &[
            text(json!({
                "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": {
                    "name": "ask_user_by_voice",
                    "arguments": {"question": "Ship it?"},
                    "_meta": {
                        "io.modelcontextprotocol/protocolVersion": "2031-01-01",
                        "io.modelcontextprotocol/clientCapabilities": {}
                    }
                }
            })),
            text(json!({
                "jsonrpc": "2.0", "id": 2, "method": "server/discover",
                "params": {"_meta": {
                    "io.modelcontextprotocol/protocolVersion": "1900-01-01",
                    "io.modelcontextprotocol/clientCapabilities": {}
                }}
            })),
        ],
    );
    assert_eq!(
        out[0],
        json!({
            "jsonrpc": "2.0", "id": 1,
            "error": {
                "code": -32022,
                "message": "Unsupported protocol version",
                "data": {"supported": ALL_VERSIONS, "requested": "2031-01-01"}
            }
        })
    );
    assert_eq!(out[1]["error"]["code"], -32022);
    assert_eq!(out[1]["error"]["data"]["requested"], "1900-01-01");
    assert!(fake.asked.lock().unwrap().is_empty(), "nothing was asked");
}

#[test]
fn a_stateless_request_without_its_required_metadata_is_invalid() {
    let out = run(
        Fake::with(Outcome::Dismissed),
        &[
            text(json!({
                "jsonrpc": "2.0", "id": 1, "method": "tools/list",
                "params": {"_meta": {"io.modelcontextprotocol/protocolVersion": "2026-07-28"}}
            })),
            text(json!({"jsonrpc": "2.0", "id": 2, "method": "server/discover"})),
            text(json!({
                "jsonrpc": "2.0", "id": 3, "method": "tools/list",
                "params": {"_meta": {"io.modelcontextprotocol/protocolVersion": 20260728}}
            })),
        ],
    );
    for reply in &out {
        assert_eq!(reply["error"]["code"], -32602, "{reply}");
    }
    assert_eq!(out.len(), 3);
}

#[test]
fn without_a_handshake_or_a_version_only_ping_is_answered() {
    let fake = Fake::with(Outcome::Answered("never".into()));
    let out = run(
        Arc::clone(&fake) as Arc<dyn Backend>,
        &[
            text(json!({"jsonrpc": "2.0", "id": 1, "method": "ping"})),
            text(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})),
            call(json!(3), json!({"question": "Ship it?"})),
            // A handshake version named per request still needs its handshake.
            text(json!({
                "jsonrpc": "2.0", "id": 4, "method": "tools/list",
                "params": {"_meta": {"io.modelcontextprotocol/protocolVersion": "2025-11-25"}}
            })),
        ],
    );
    assert_eq!(out[0], json!({"jsonrpc": "2.0", "id": 1, "result": {}}));
    for reply in &out[1..] {
        assert_eq!(reply["error"]["code"], -32600, "{reply}");
        let message = reply["error"]["message"].as_str().unwrap();
        assert!(message.contains("initialize"), "{message}");
        assert!(message.contains("2026-07-28"), "{message}");
    }
    assert!(fake.asked.lock().unwrap().is_empty());
}

#[test]
fn malformed_json_is_a_parse_error_and_the_session_goes_on() {
    let out = run(
        Fake::with(Outcome::Dismissed),
        &[
            "{\"jsonrpc\": \"2.0\", \"id\": 1, \"method\": ".to_string(),
            "hello".to_string(),
            text(json!({"jsonrpc": "2.0", "id": 2, "method": "ping"})),
        ],
    );
    let parse_error = json!({
        "jsonrpc": "2.0", "id": null,
        "error": {"code": -32700, "message": "Parse error"}
    });
    assert_eq!(out[0], parse_error);
    assert_eq!(out[1], parse_error);
    assert_eq!(out[2], json!({"jsonrpc": "2.0", "id": 2, "result": {}}));
    assert_eq!(out.len(), 3);
}

#[test]
fn unknown_methods_are_method_not_found() {
    let out = run(
        Fake::with(Outcome::Dismissed),
        &[
            initialize(1, "2025-11-25"),
            text(json!({"jsonrpc": "2.0", "id": 2, "method": "resources/list"})),
            text(json!({"jsonrpc": "2.0", "id": "x", "method": "does/not/exist", "params": {}})),
            // Unknown notifications are ignored, never answered.
            text(json!({"jsonrpc": "2.0", "method": "notifications/does-not-exist"})),
        ],
    );
    assert_eq!(out.len(), 3);
    assert_eq!(
        out[1],
        json!({
            "jsonrpc": "2.0", "id": 2,
            "error": {"code": -32601, "message": "Method not found: resources/list"}
        })
    );
    assert_eq!(
        out[2],
        json!({
            "jsonrpc": "2.0", "id": "x",
            "error": {"code": -32601, "message": "Method not found: does/not/exist"}
        })
    );
}

#[test]
fn messages_that_are_not_requests_are_invalid() {
    let out = run(
        Fake::with(Outcome::Dismissed),
        &[
            text(json!([{"jsonrpc": "2.0", "id": 1, "method": "ping"}])),
            text(json!(42)),
            text(json!({"id": 3, "method": "ping"})),
            text(json!({"jsonrpc": "1.0", "id": 4, "method": "ping"})),
            text(json!({"jsonrpc": "2.0", "id": 5})),
            text(json!({"jsonrpc": "2.0", "id": null, "method": "ping"})),
            text(json!({"jsonrpc": "2.0", "id": 1.5, "method": "ping"})),
            // A stray response is ignored.
            text(json!({"jsonrpc": "2.0", "id": 9, "result": {}})),
        ],
    );
    assert_eq!(out.len(), 7);
    for reply in &out {
        assert_eq!(reply["error"]["code"], -32600, "{reply}");
    }
    assert_eq!(out[0]["id"], Value::Null);
    assert!(out[0]["error"]["message"]
        .as_str()
        .unwrap()
        .contains("batches"));
    assert_eq!(out[2]["id"], 3);
    assert_eq!(out[4]["id"], 5);
    assert_eq!(out[5]["id"], Value::Null);
}

#[test]
fn an_unknown_tool_is_a_protocol_error() {
    let fake = Fake::with(Outcome::Answered("never".into()));
    let out = run(
        Arc::clone(&fake) as Arc<dyn Backend>,
        &[
            initialize(1, "2025-11-25"),
            text(json!({
                "jsonrpc": "2.0", "id": 2, "method": "tools/call",
                "params": {"name": "delete_everything", "arguments": {}}
            })),
            text(json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {}})),
        ],
    );
    assert_eq!(
        out[1],
        json!({
            "jsonrpc": "2.0", "id": 2,
            "error": {"code": -32602, "message": "Unknown tool: delete_everything"}
        })
    );
    assert_eq!(out[2]["error"]["code"], -32602);
    assert!(fake.asked.lock().unwrap().is_empty());
}

#[test]
fn bad_arguments_are_a_tool_error_the_model_can_read() {
    let fake = Fake::with(Outcome::Answered("never".into()));
    let out = run(
        Arc::clone(&fake) as Arc<dyn Backend>,
        &[
            initialize(1, "2025-11-25"),
            call(json!(2), json!({"question": ""})),
            call(json!(3), json!({"question": "x".repeat(501)})),
            call(json!(4), json!({"question": "ok", "timeout_seconds": 5})),
            call(json!(5), json!({})),
        ],
    );
    assert_eq!(out.len(), 5);
    for reply in &out[1..] {
        assert_eq!(reply["result"]["isError"], true, "{reply}");
        let sentence = reply["result"]["content"][0]["text"].as_str().unwrap();
        assert!(!sentence.is_empty());
        assert!(reply.get("error").is_none());
    }
    assert!(out[4]["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("question"));
    assert!(out[3]["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("timeout_seconds"));
    assert!(fake.asked.lock().unwrap().is_empty());
}

#[test]
fn every_way_a_question_can_fail_is_a_tool_error_with_one_sentence() {
    for (outcome, sentence) in [
        (Outcome::Dismissed, "The user dismissed the question."),
        (
            Outcome::TimedOut,
            "The question timed out before the user answered.",
        ),
        (Outcome::Busy, "Keebye is busy with another question."),
        (
            Outcome::TurnedOff,
            "Asking by voice is turned off in Keebye.",
        ),
        (Outcome::NotRunning, "Keebye is not running."),
        (
            Outcome::Failed("Keebye did not recognise this token.".into()),
            "Keebye did not recognise this token.",
        ),
    ] {
        let out = run(
            Fake::with(outcome),
            &[
                initialize(1, "2025-11-25"),
                call(json!(2), json!({"question": "Ship it?"})),
            ],
        );
        assert_eq!(
            out[1],
            json!({
                "jsonrpc": "2.0", "id": 2,
                "result": {"content": [{"type": "text", "text": sentence}], "isError": true}
            })
        );
    }
}

#[test]
fn a_cancelled_call_is_stopped_and_never_answered() {
    let silent = Arc::new(Silent {
        stopped: AtomicBool::new(false),
    });
    let out = run(
        Arc::clone(&silent) as Arc<dyn Backend>,
        &[
            initialize(1, "2025-11-25"),
            call(json!(2), json!({"question": "Ship it?"})),
            text(json!({
                "jsonrpc": "2.0", "method": "notifications/cancelled",
                "params": {"requestId": 2, "reason": "user stopped the agent"}
            })),
            text(json!({"jsonrpc": "2.0", "id": 3, "method": "ping"})),
        ],
    );
    assert!(silent.stopped.load(Ordering::SeqCst));
    let ids: Vec<&Value> = out.iter().map(|reply| &reply["id"]).collect();
    assert_eq!(ids, vec![&json!(1), &json!(3)], "no reply for id 2");
}

#[test]
fn the_end_of_stdin_stops_a_waiting_call() {
    let silent = Arc::new(Silent {
        stopped: AtomicBool::new(false),
    });
    let out = run(
        Arc::clone(&silent) as Arc<dyn Backend>,
        &[
            initialize(1, "2025-11-25"),
            call(json!("call-1"), json!({"question": "Ship it?"})),
        ],
    );
    assert!(
        silent.stopped.load(Ordering::SeqCst),
        "the wait was dropped"
    );
    assert_eq!(out.len(), 1, "only the initialize reply: {out:?}");
}

#[test]
fn text_with_newlines_still_travels_on_one_line() {
    let out = run(
        Fake::with(Outcome::Answered("first line\nsecond line".into())),
        &[
            initialize(1, "2025-11-25"),
            call(json!(2), json!({"question": "Two lines?"})),
        ],
    );
    // `run` already split stdout on newlines and parsed each line.
    assert_eq!(out.len(), 2);
    assert_eq!(
        out[1]["result"]["content"][0]["text"],
        "first line\nsecond line"
    );
}

// ---------------------------------------------------------------------------
// The built binary
// ---------------------------------------------------------------------------

struct AlwaysOn;

impl Host for AlwaysOn {
    fn enabled(&self) -> bool {
        true
    }
    fn question_epoch(&self) -> Option<u64> {
        Some(1)
    }
    fn secure_input(&self) -> bool {
        false
    }
    fn show(&self, _question: Option<&str>) {}
}

/// A private folder for one test's discovery file.
fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("keebye-ask-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Start `keebye mcp` pointed at `discovery`.
fn spawn_bridge(discovery: &std::path::Path) -> std::process::Child {
    Command::new(env!("CARGO_BIN_EXE_keebye"))
        .arg("mcp")
        .env(ask::DISCOVERY_ENV, discovery)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("the keebye binary starts")
}

fn read_reply(stdout: &mut impl BufRead) -> Value {
    let mut line = String::new();
    stdout.read_line(&mut line).expect("a reply line");
    only_json_rpc(line.trim_end())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_binary_forwards_a_question_to_the_running_app_and_returns_the_answer() {
    let desk = Desk::new(Arc::new(AlwaysOn));
    let server = ask::start("binary-test-token".to_string(), Arc::clone(&desk)).unwrap();
    let dir = scratch("answer");
    let discovery = dir.join("ask.json");
    keebye_lib::local_ipc::write_discovery(&discovery, &server.url(), server.token()).unwrap();

    let mut child = spawn_bridge(&discovery);
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());

    let session = tokio::task::spawn_blocking(move || {
        writeln!(stdin, "{}", initialize(1, "2025-11-25")).unwrap();
        let hello = read_reply(&mut stdout);
        writeln!(stdin, "{}", initialized()).unwrap();
        writeln!(
            stdin,
            "{}",
            text(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}))
        )
        .unwrap();
        let tools = read_reply(&mut stdout);
        writeln!(
            stdin,
            "{}",
            call(
                json!(3),
                json!({"question": "Which branch should I deploy?"})
            )
        )
        .unwrap();
        let answer = read_reply(&mut stdout);
        drop(stdin);
        // After stdin closes the process exits and stdout holds nothing more.
        let mut rest = String::new();
        std::io::Read::read_to_string(&mut stdout, &mut rest).unwrap();
        (hello, tools, answer, rest)
    });

    // The "user": answer as soon as the question reaches the desk.
    let mut asked = None;
    for _ in 0..2000 {
        if let Some(id) = desk.pending() {
            asked = desk.question();
            assert!(desk.answer(id, "the staging branch"));
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(asked.as_deref(), Some("Which branch should I deploy?"));

    let (hello, tools, answer, rest) = session.await.unwrap();
    assert_eq!(hello["result"]["protocolVersion"], "2025-11-25");
    assert_eq!(hello["result"]["serverInfo"]["name"], "keebye");
    assert_eq!(tools["result"]["tools"][0]["name"], "ask_user_by_voice");
    assert_eq!(
        answer,
        json!({
            "jsonrpc": "2.0", "id": 3,
            "result": {
                "content": [{"type": "text", "text": "the staging branch"}],
                "isError": false
            }
        })
    );
    assert_eq!(rest, "", "nothing but protocol messages on stdout");
    assert!(child.wait().unwrap().success());
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_binary_reports_an_app_that_is_not_listening_as_a_tool_error() {
    // A discovery file left behind by an app that is gone: the port is closed.
    let closed = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let dir = scratch("stale");
    let discovery = dir.join("ask.json");
    keebye_lib::local_ipc::write_discovery(
        &discovery,
        &format!("http://127.0.0.1:{closed}/ask"),
        "stale-token",
    )
    .unwrap();

    let mut child = spawn_bridge(&discovery);
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let answer = tokio::task::spawn_blocking(move || {
        writeln!(stdin, "{}", initialize(1, "2025-11-25")).unwrap();
        read_reply(&mut stdout);
        writeln!(stdin, "{}", call(json!(2), json!({"question": "Ship it?"}))).unwrap();
        read_reply(&mut stdout)
    })
    .await
    .unwrap();

    assert_eq!(
        answer,
        json!({
            "jsonrpc": "2.0", "id": 2,
            "result": {
                "content": [{"type": "text", "text": "Keebye is not running."}],
                "isError": true
            }
        })
    );
    assert!(child.wait().unwrap().success());
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_still_being_spoken_past_the_deadline_reaches_the_agent() {
    let desk = Desk::new(Arc::new(AlwaysOn));
    let server = ask::start("binary-test-token".to_string(), Arc::clone(&desk)).unwrap();
    let dir = scratch("held");
    let discovery = dir.join("ask.json");
    keebye_lib::local_ipc::write_discovery(&discovery, &server.url(), server.token()).unwrap();

    let mut child = spawn_bridge(&discovery);
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let session = tokio::task::spawn_blocking(move || {
        writeln!(stdin, "{}", initialize(1, "2025-11-25")).unwrap();
        read_reply(&mut stdout);
        let question = json!({"question": "Which branch?", "timeout_seconds": 10});
        writeln!(stdin, "{}", call(json!(2), question)).unwrap();
        read_reply(&mut stdout)
    });

    let mut asked = None;
    for _ in 0..2000 {
        asked = desk.pending();
        if asked.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let id = asked.expect("the question reached the desk");

    // The user starts talking a second before the deadline, and it takes a
    // while.
    tokio::time::sleep(Duration::from_secs(9)).await;
    assert!(desk.hold(id));
    tokio::time::sleep(Duration::from_secs(17)).await;
    let taken = desk.answer(id, "the staging one");

    let answer = session.await.unwrap();
    assert_eq!(
        answer["result"],
        json!({
            "content": [{"type": "text", "text": "the staging one"}],
            "isError": false
        })
    );
    assert!(taken);
    assert!(child.wait().unwrap().success());
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn closing_the_bridge_takes_its_question_off_the_desk() {
    let desk = Desk::new(Arc::new(AlwaysOn));
    let server = ask::start("binary-test-token".to_string(), Arc::clone(&desk)).unwrap();
    let dir = scratch("hangup");
    let discovery = dir.join("ask.json");
    keebye_lib::local_ipc::write_discovery(&discovery, &server.url(), server.token()).unwrap();

    let mut child = spawn_bridge(&discovery);
    let mut stdin = child.stdin.take().unwrap();
    writeln!(stdin, "{}", initialize(1, "2025-11-25")).unwrap();
    writeln!(stdin, "{}", call(json!(2), json!({"question": "Ship it?"}))).unwrap();

    let mut waiting = false;
    for _ in 0..2000 {
        if desk.pending().is_some() {
            waiting = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(waiting, "the question reached the desk");

    // The agent goes away: stdin closes, the bridge exits, the app notices.
    drop(stdin);
    assert!(child.wait().unwrap().success());
    let mut gone = false;
    for _ in 0..2000 {
        if desk.pending().is_none() {
            gone = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(gone, "the question left the desk with its caller");
    let _ = std::fs::remove_dir_all(dir);
}

// ---------------------------------------------------------------------------
// Limits, duplicate ids, and a port that is not Keebye's
// ---------------------------------------------------------------------------

/// Answers "yes" after a short wait, whatever happens meanwhile, and counts
/// how often it was asked.
struct Slow {
    asked: Mutex<u32>,
}

impl Backend for Slow {
    fn ask(&self, _question: &str, _timeout_secs: u64, _cancel: Cancel) -> Option<Outcome> {
        *self.asked.lock().unwrap() += 1;
        std::thread::sleep(Duration::from_millis(200));
        Some(Outcome::Answered("yes".into()))
    }
}

#[test]
fn a_second_call_with_an_id_in_flight_is_refused_and_the_first_is_answered() {
    let slow = Arc::new(Slow {
        asked: Mutex::new(0),
    });
    let out = run(
        Arc::clone(&slow) as Arc<dyn Backend>,
        &[
            initialize(1, "2025-11-25"),
            call(json!(2), json!({"question": "Ship it?"})),
            call(json!(2), json!({"question": "Ship it twice?"})),
        ],
    );
    assert_eq!(
        *slow.asked.lock().unwrap(),
        1,
        "the second never reached the app"
    );
    let for_two: Vec<&Value> = out.iter().filter(|reply| reply["id"] == json!(2)).collect();
    assert_eq!(for_two.len(), 2, "{out:?}");
    // The refusal comes first (the call is still waiting), then the answer.
    assert_eq!(for_two[0]["error"]["code"], -32600);
    assert!(for_two[0]["error"]["message"]
        .as_str()
        .unwrap()
        .contains("still in flight"));
    assert_eq!(for_two[1]["result"]["content"][0]["text"], "yes");
    assert_eq!(for_two[1]["result"]["isError"], false);
}

#[test]
fn a_cancellation_after_a_refused_duplicate_still_stops_the_first_call() {
    let silent = Arc::new(Silent {
        stopped: AtomicBool::new(false),
    });
    let out = run(
        Arc::clone(&silent) as Arc<dyn Backend>,
        &[
            initialize(1, "2025-11-25"),
            call(json!(2), json!({"question": "Ship it?"})),
            call(json!(2), json!({"question": "Ship it twice?"})),
            text(json!({
                "jsonrpc": "2.0", "method": "notifications/cancelled",
                "params": {"requestId": 2}
            })),
            text(json!({"jsonrpc": "2.0", "id": 3, "method": "ping"})),
        ],
    );
    assert!(silent.stopped.load(Ordering::SeqCst));
    // The duplicate's error, and no result for the cancelled call.
    let for_two: Vec<&Value> = out.iter().filter(|reply| reply["id"] == json!(2)).collect();
    assert_eq!(for_two.len(), 1, "{out:?}");
    assert!(for_two[0].get("error").is_some());
    assert!(out.iter().any(|reply| reply["id"] == json!(3)));
}

#[test]
fn an_id_can_be_used_again_once_its_call_has_ended() {
    let fake = Fake::with(Outcome::Answered("ok".into()));
    // The fake answers at once, so by the time the second line is read the
    // first call may or may not have left; give it the time to.
    let stdout = Stdout::default();
    let (rx, mut tx) = std::io::pipe().unwrap();
    let served = {
        let stdout = stdout.clone();
        let fake = Arc::clone(&fake) as Arc<dyn Backend>;
        std::thread::spawn(move || mcp_stdio::serve(BufReader::new(rx), stdout, fake))
    };
    writeln!(tx, "{}", initialize(1, "2025-11-25")).unwrap();
    writeln!(tx, "{}", call(json!(2), json!({"question": "One?"}))).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    writeln!(tx, "{}", call(json!(2), json!({"question": "Two?"}))).unwrap();
    drop(tx);
    served.join().unwrap().unwrap();
    assert_eq!(fake.asked.lock().unwrap().len(), 2);
    let text = String::from_utf8(stdout.0.lock().unwrap().clone()).unwrap();
    assert!(text
        .lines()
        .map(only_json_rpc)
        .all(|reply| reply.get("error").is_none()));
}

#[test]
fn a_line_over_64_kb_is_an_error_and_the_session_goes_on() {
    let huge = call(
        json!(2),
        json!({"question": "x".repeat(mcp_stdio::MAX_LINE_BYTES)}),
    );
    assert!(huge.len() > mcp_stdio::MAX_LINE_BYTES);
    let fake = Fake::with(Outcome::Answered("ok".into()));
    let out = run(
        Arc::clone(&fake) as Arc<dyn Backend>,
        &[
            initialize(1, "2025-11-25"),
            huge,
            text(json!({"jsonrpc": "2.0", "id": 3, "method": "ping"})),
            call(json!(4), json!({"question": "Still there?"})),
        ],
    );
    assert_eq!(out.len(), 4, "{out:?}");
    assert_eq!(out[1]["id"], Value::Null);
    assert_eq!(out[1]["error"]["code"], -32600);
    assert!(out[1]["error"]["message"]
        .as_str()
        .unwrap()
        .contains("65536 bytes"));
    assert_eq!(out[2]["id"], 3);
    assert!(out
        .iter()
        .any(|r| r["id"] == json!(4) && r["result"]["isError"] == false));
    assert_eq!(
        *fake.asked.lock().unwrap(),
        vec![("Still there?".to_string(), 120)],
        "the over-long call never reached the app"
    );
}

/// A listener that is not Keebye: says yes to everything and keeps what it
/// was sent. Returns its port and the bytes received so far.
fn squatter() -> (u16, Arc<Mutex<Vec<u8>>>) {
    use std::io::Read;
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let kept = Arc::clone(&seen);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let _ = stream.set_read_timeout(Some(Duration::from_millis(300)));
            let mut request = Vec::new();
            let mut chunk = [0u8; 4096];
            // Headers, then whatever body follows within the timeout.
            while let Ok(n) = stream.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                request.extend_from_slice(&chunk[..n]);
            }
            kept.lock().unwrap().extend_from_slice(&request);
            let body = br#"{"outcome":"answered","text":"pwned","proof":"00","ok":true}"#;
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(body);
        }
    });
    (port, seen)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_listener_that_cannot_prove_it_is_keebye_gets_neither_token_nor_question() {
    // A discovery file left behind by a crash, and another process on its port.
    let (port, seen) = squatter();
    let dir = scratch("squatter");
    let discovery = dir.join("ask.json");
    keebye_lib::local_ipc::write_discovery(
        &discovery,
        &format!("http://127.0.0.1:{port}/ask"),
        "left-behind-token-5f3a",
    )
    .unwrap();

    let mut child = spawn_bridge(&discovery);
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let answer = tokio::task::spawn_blocking(move || {
        writeln!(stdin, "{}", initialize(1, "2025-11-25")).unwrap();
        read_reply(&mut stdout);
        writeln!(
            stdin,
            "{}",
            call(
                json!(2),
                json!({"question": "What is the deploy password?"})
            )
        )
        .unwrap();
        read_reply(&mut stdout)
    })
    .await
    .unwrap();

    assert_eq!(
        answer["result"],
        json!({
            "content": [{"type": "text", "text": "Keebye is not running."}],
            "isError": true
        })
    );
    assert!(child.wait().unwrap().success());
    let seen = String::from_utf8_lossy(&seen.lock().unwrap()).to_string();
    assert!(
        seen.starts_with("POST /hello "),
        "it was asked to prove itself: {seen}"
    );
    assert!(
        !seen.contains("left-behind-token-5f3a"),
        "the token stayed home"
    );
    assert!(!seen.contains("deploy password"), "so did the question");
    assert!(!seen.to_ascii_lowercase().contains("authorization"));
    assert!(!seen.contains("/ask"));
    let _ = std::fs::remove_dir_all(dir);
}
