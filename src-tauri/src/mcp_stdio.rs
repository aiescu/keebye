//! `keebye mcp`: a stdio Model Context Protocol server with one tool,
//! `ask_user_by_voice`.
//!
//! A coding agent launches the Keebye binary with the single argument `mcp`.
//! [`run_if_requested`] is the first thing `main` calls, so this mode never
//! starts Tauri and never meets the single-instance guard that makes a second
//! launch of the app exit: the running app and any number of bridges live side
//! by side. The bridge has no microphone and no window. It speaks MCP on
//! stdin/stdout and forwards each tool call to the running app's loopback
//! listener ([`crate::ask`]), which it finds through the app's 0600 discovery
//! file. Standard output carries protocol messages only, one JSON object per
//! line; nothing else in this mode prints there.
//!
//! ## Protocol
//!
//! Written against MCP revision **2026-07-28**, which has no handshake: every
//! request names its protocol version in
//! `_meta["io.modelcontextprotocol/protocolVersion"]` and is answered on its
//! own. The clients this is for still open with the older `initialize`
//! handshake, so the bridge serves both, as the revision's compatibility rules
//! describe for a server:
//!
//! - A request carrying `2026-07-28` in `_meta` is served statelessly. Results
//!   carry `resultType: "complete"` and the server's identity in `_meta`. A
//!   request naming a version the bridge does not know gets
//!   `UnsupportedProtocolVersionError` (-32022) with the list it does.
//!   `server/discover` returns that list.
//! - `initialize` selects the handshake for the life of the process. The
//!   bridge answers with the client's version when it is one of `2025-11-25`,
//!   `2025-06-18`, `2025-03-26` or `2024-11-05`, and with `2025-11-25`
//!   otherwise; the client then goes on or hangs up, as those revisions say.
//!   Without `initialize` and without a version in `_meta`, only `ping` is
//!   answered.
//!
//! Only what a client needs to call one tool exists: `initialize`,
//! `notifications/initialized`, `server/discover`, `ping`, `tools/list`,
//! `tools/call`, `notifications/cancelled`. Everything else is "method not
//! found"; malformed JSON is a parse error; a batch is refused.
//!
//! ## The tool call
//!
//! A question that cannot be put to the user is not a protocol error. Keebye
//! not running, the setting being off, another question waiting, a dismissal
//! and a timeout all come back as an ordinary tool result with `isError: true`
//! and one sentence the model can act on. So does a question that is empty or
//! longer than 500 characters. Only a request the bridge cannot read at all
//! (no tool name, an unknown tool) is a JSON-RPC error.
//!
//! A call waits for a person: up to ten minutes, and up to
//! [`ask::HOLD_LIMIT_MS`] more while the answer is still being spoken or
//! checked. It runs on its own thread so the bridge keeps answering `ping`,
//! and so `notifications/cancelled` (the user stopped the agent) or the end of
//! stdin (the agent went away) can drop the connection to the app, which takes
//! the question off the pill.
//!
//! Before a question is sent, the listener named in the discovery file has
//! to prove it is the app that wrote the file (`POST /hello`, see
//! [`crate::ask`]). A file left behind by a crash can name a port that
//! something else now holds; whatever answers without the proof is "Keebye
//! is not running", and is sent neither the token nor the question.
//!
//! ## Limits
//!
//! The other end of stdin is a program, and a program can be wrong or
//! hostile. A line is read up to [`MAX_LINE_BYTES`]; a longer one is
//! discarded as it arrives, without being held in memory, and answered with
//! a JSON-RPC error, and the connection goes on. A reply from the app is
//! read up to [`MAX_REPLY_BYTES`]. A `tools/call` whose id is already the id
//! of a call in flight is refused with an error and changes nothing: the
//! first call keeps its place, is still the one a later cancellation stops,
//! and still gets its answer.

use std::collections::HashMap;
use std::io::{self, BufRead, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use keebye_core::ask::{self, Outcome};
use serde_json::{json, Map, Value};
use tokio::sync::oneshot;

/// The revision this server is written against (no handshake).
pub const MODERN_VERSION: &str = "2026-07-28";
/// Handshake revisions also served, newest first.
pub const HANDSHAKE_VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

const META_VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const META_CLIENT_CAPABILITIES: &str = "io.modelcontextprotocol/clientCapabilities";
const META_SERVER_INFO: &str = "io.modelcontextprotocol/serverInfo";

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const UNSUPPORTED_VERSION: i64 = -32022;

/// Longest line read from the client: 64 KB. A question is at most 500
/// characters, so nothing legitimate comes near it.
pub const MAX_LINE_BYTES: usize = 64 * 1024;
/// Largest reply read from the app: 64 KB. An answer is a dictation of at
/// most five minutes, a few thousand characters.
pub const MAX_REPLY_BYTES: usize = 64 * 1024;
/// How long the listener gets to prove it is Keebye.
const HELLO_TIMEOUT: Duration = Duration::from_secs(2);

const INSTRUCTIONS: &str = "Keebye lets you ask the user a question and get a spoken answer. \
Call ask_user_by_voice with one short question; the user sees it on screen, holds their \
dictation key and speaks. One question at a time.";

/// Lets a waiting [`Backend::ask`] learn that nobody wants its answer any more.
pub struct Cancel(oneshot::Receiver<()>);

impl Cancel {
    /// Resolves when the call was cancelled or the bridge is shutting down.
    pub async fn cancelled(self) {
        let _ = self.0.await;
    }
}

/// Puts a question to the user. The app side of the bridge, faked in tests.
pub trait Backend: Send + Sync + 'static {
    /// Blocks until the question ends. `None` when `cancel` fired first.
    fn ask(&self, question: &str, timeout_secs: u64, cancel: Cancel) -> Option<Outcome>;
}

/// Every protocol version this server serves, newest first.
fn supported_versions() -> Vec<&'static str> {
    std::iter::once(MODERN_VERSION)
        .chain(HANDSHAKE_VERSIONS)
        .collect()
}

/// The version an `initialize` is answered with: the client's own when the
/// bridge serves it, otherwise the newest handshake revision it does.
pub fn negotiate(requested: &str) -> &'static str {
    HANDSHAKE_VERSIONS
        .into_iter()
        .find(|v| *v == requested)
        .unwrap_or(HANDSHAKE_VERSIONS[0])
}

fn server_info() -> Value {
    json!({"name": "keebye", "version": env!("CARGO_PKG_VERSION")})
}

/// The one tool, as `tools/list` describes it.
pub fn tool_definition() -> Value {
    json!({
        "name": ask::TOOL_NAME,
        "title": "Ask the user by voice",
        "description": "Ask the user one short question and get their spoken answer back as \
    text. Keebye shows the question on the user's screen; they hold their dictation key and \
    speak. Use it for a decision or a detail only the user can give. One question at a time. \
    The result is an error when the user dismisses the question, does not answer in time, \
    Keebye is not running, or asking by voice is turned off.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "question": {
                    "type": "string",
                    "minLength": 1,
                    "maxLength": ask::MAX_QUESTION_CHARS,
                    "description": "The question to show the user, in plain text."
                },
                "timeout_seconds": {
                    "type": "integer",
                    "minimum": ask::MIN_TIMEOUT_SECS,
                    "maximum": ask::MAX_TIMEOUT_SECS,
                    "default": ask::DEFAULT_TIMEOUT_SECS,
                    "description": "How long to wait for the answer."
                }
            },
            "required": ["question"],
            "additionalProperties": false
        }
    })
}

/// Which rules a request is answered under.
#[derive(Clone, Copy, PartialEq)]
enum Era {
    /// Per-request metadata (2026-07-28).
    Modern,
    /// The `initialize` handshake.
    Handshake,
}

/// A JSON-RPC error to send back.
struct RpcError {
    code: i64,
    message: String,
    data: Option<Value>,
}

impl RpcError {
    fn new(code: i64, message: impl Into<String>) -> RpcError {
        RpcError {
            code,
            message: message.into(),
            data: None,
        }
    }

    fn unsupported_version(requested: &str) -> RpcError {
        RpcError {
            code: UNSUPPORTED_VERSION,
            message: "Unsupported protocol version".to_string(),
            data: Some(json!({"supported": supported_versions(), "requested": requested})),
        }
    }
}

fn error_message(id: Value, error: RpcError) -> Value {
    let mut body = json!({"code": error.code, "message": error.message});
    if let Some(data) = error.data {
        body["data"] = data;
    }
    json!({"jsonrpc": "2.0", "id": id, "error": body})
}

/// A result under the rules of `era`.
fn result_message(id: Value, era: Era, mut result: Map<String, Value>) -> Value {
    if era == Era::Modern {
        result.insert("resultType".to_string(), json!("complete"));
        result.insert(
            "_meta".to_string(),
            json!({META_SERVER_INFO: server_info()}),
        );
    }
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

fn object(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

/// What `tools/call` returns: the answer, or one sentence with `isError`.
fn tool_result(outcome: Result<String, String>) -> Map<String, Value> {
    let (text, is_error) = match outcome {
        Ok(text) => (text, false),
        Err(sentence) => (sentence, true),
    };
    object(json!({"content": [{"type": "text", "text": text}], "isError": is_error}))
}

/// Check a call's arguments against the tool's schema. `Err` is the sentence
/// for the model.
fn read_arguments(arguments: Option<&Value>) -> Result<(String, u64), String> {
    const QUESTION: &str = "\"question\" must be a string of 1 to 500 characters.";
    const TIMEOUT: &str = "\"timeout_seconds\" must be a whole number from 10 to 600.";
    let empty = Map::new();
    let arguments = match arguments {
        None | Some(Value::Null) => &empty,
        Some(Value::Object(map)) => map,
        Some(_) => return Err("The arguments must be an object.".to_string()),
    };
    if let Some(unknown) = arguments
        .keys()
        .find(|key| !matches!(key.as_str(), "question" | "timeout_seconds"))
    {
        return Err(format!(
            "Unknown argument \"{unknown}\". Pass \"question\" and optionally \"timeout_seconds\"."
        ));
    }
    let raw = arguments
        .get("question")
        .and_then(Value::as_str)
        .ok_or(QUESTION)?;
    if raw.chars().count() > ask::MAX_QUESTION_CHARS {
        return Err(QUESTION.to_string());
    }
    let question = ask::clean_question(raw).ok_or(QUESTION)?;
    let timeout = match arguments.get("timeout_seconds") {
        None | Some(Value::Null) => ask::DEFAULT_TIMEOUT_SECS,
        Some(value) => value
            .as_u64()
            // Some clients write whole numbers as 30.0.
            .or_else(|| {
                value
                    .as_f64()
                    .filter(|secs| secs.fract() == 0.0 && *secs >= 0.0)
                    .map(|secs| secs as u64)
            })
            .filter(|secs| (ask::MIN_TIMEOUT_SECS..=ask::MAX_TIMEOUT_SECS).contains(secs))
            .ok_or(TIMEOUT)?,
    };
    Ok((question, timeout))
}

type Output = Arc<Mutex<Box<dyn Write + Send>>>;

/// Write one message as one line. A message never contains a raw newline:
/// JSON escapes them inside strings and nothing here pretty-prints.
fn send(output: &Output, message: &Value) {
    let Ok(mut line) = serde_json::to_string(message) else {
        return;
    };
    line.push('\n');
    let mut out = output.lock().unwrap_or_else(|p| p.into_inner());
    // A closed pipe means the client left; there is nobody to tell.
    let _ = out.write_all(line.as_bytes());
    let _ = out.flush();
}

/// A tool call in flight.
struct InFlight {
    /// Fires (or drops) to stop the wait.
    stop: oneshot::Sender<()>,
    /// Set when the client cancelled: no response may follow.
    cancelled: Arc<AtomicBool>,
}

struct Bridge {
    backend: Arc<dyn Backend>,
    output: Output,
    /// The handshake revision agreed by `initialize`, once there was one.
    handshake: Option<&'static str>,
    in_flight: Arc<Mutex<HashMap<String, InFlight>>>,
    calls: Vec<JoinHandle<()>>,
}

impl Bridge {
    fn handle_line(&mut self, line: &str) {
        let message: Value = match serde_json::from_str(line) {
            Ok(message) => message,
            Err(_) => {
                return send(
                    &self.output,
                    &error_message(Value::Null, RpcError::new(PARSE_ERROR, "Parse error")),
                );
            }
        };
        let Value::Object(message) = message else {
            let reason = if message.is_array() {
                "Invalid Request: batches are not supported"
            } else {
                "Invalid Request"
            };
            return send(
                &self.output,
                &error_message(Value::Null, RpcError::new(INVALID_REQUEST, reason)),
            );
        };
        let id = message.get("id").cloned();
        let method = message.get("method").and_then(Value::as_str);
        let well_formed = message.get("jsonrpc").and_then(Value::as_str) == Some("2.0");
        let Some(method) = method.filter(|_| well_formed) else {
            // A stray response is not ours to answer; anything else is.
            if message.contains_key("result") || message.contains_key("error") {
                return;
            }
            let id = id.filter(valid_id).unwrap_or(Value::Null);
            return send(
                &self.output,
                &error_message(id, RpcError::new(INVALID_REQUEST, "Invalid Request")),
            );
        };
        let params = message.get("params");
        let Some(id) = id else {
            return self.notification(method, params);
        };
        if !valid_id(&id) {
            return send(
                &self.output,
                &error_message(
                    Value::Null,
                    RpcError::new(
                        INVALID_REQUEST,
                        "Invalid Request: id must be a string or an integer",
                    ),
                ),
            );
        }
        match self.request(&id, method, params) {
            Ok(Some((era, result))) => send(&self.output, &result_message(id, era, result)),
            Ok(None) => {}
            Err(error) => send(&self.output, &error_message(id, error)),
        }
    }

    fn notification(&mut self, method: &str, params: Option<&Value>) {
        if method != "notifications/cancelled" {
            // `notifications/initialized` and anything unknown: nothing to do,
            // and a notification is never answered.
            return;
        }
        let Some(request) = params.and_then(|p| p.get("requestId")) else {
            return;
        };
        let entry = self
            .in_flight
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&request.to_string());
        if let Some(call) = entry {
            call.cancelled.store(true, Ordering::Release);
            let _ = call.stop.send(());
        }
    }

    /// The rules a request is answered under, from its `_meta` and from
    /// whether there was a handshake.
    fn era(&self, method: &str, params: Option<&Value>) -> Result<Era, RpcError> {
        let meta = params.and_then(|p| p.get("_meta"));
        let version = meta.and_then(|m| m.get(META_VERSION));
        match version.map(Value::as_str) {
            Some(Some(MODERN_VERSION)) => {
                if meta.and_then(|m| m.get(META_CLIENT_CAPABILITIES)).is_none() {
                    return Err(RpcError::new(
                        INVALID_PARAMS,
                        format!("Invalid params: _meta is missing {META_CLIENT_CAPABILITIES}"),
                    ));
                }
                Ok(Era::Modern)
            }
            // A handshake revision named per request is still a handshake
            // revision: it needs its `initialize`.
            Some(Some(v)) if HANDSHAKE_VERSIONS.contains(&v) => self.after_handshake(method),
            Some(Some(other)) => Err(RpcError::unsupported_version(other)),
            Some(None) => Err(RpcError::new(
                INVALID_PARAMS,
                format!("Invalid params: {META_VERSION} must be a string"),
            )),
            None => self.after_handshake(method),
        }
    }

    fn after_handshake(&self, method: &str) -> Result<Era, RpcError> {
        if self.handshake.is_some() || method == "ping" {
            return Ok(Era::Handshake);
        }
        if method == "server/discover" {
            return Err(RpcError::new(
                INVALID_PARAMS,
                format!("Invalid params: _meta is missing {META_VERSION}"),
            ));
        }
        Err(RpcError::new(
            INVALID_REQUEST,
            format!(
                "Not initialized: send initialize first, or name a protocol version in \
                 _meta[\"{META_VERSION}\"]. Supported versions: {}",
                supported_versions().join(", ")
            ),
        ))
    }

    /// Answer one request. `Ok(None)` when the answer comes later (a tool
    /// call in flight).
    #[allow(clippy::type_complexity)]
    fn request(
        &mut self,
        id: &Value,
        method: &str,
        params: Option<&Value>,
    ) -> Result<Option<(Era, Map<String, Value>)>, RpcError> {
        match method {
            "initialize" => {
                let requested = params
                    .and_then(|p| p.get("protocolVersion"))
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        RpcError::new(
                            INVALID_PARAMS,
                            format!(
                                "Invalid params: initialize needs protocolVersion. \
                                 Supported versions: {}",
                                supported_versions().join(", ")
                            ),
                        )
                    })?;
                let version = negotiate(requested);
                self.handshake = Some(version);
                Ok(Some((
                    Era::Handshake,
                    object(json!({
                        "protocolVersion": version,
                        "capabilities": {"tools": {}},
                        "serverInfo": server_info(),
                        "instructions": INSTRUCTIONS,
                    })),
                )))
            }
            "server/discover" => {
                let era = self.era(method, params)?;
                Ok(Some((
                    era,
                    object(json!({
                        "supportedVersions": supported_versions(),
                        "capabilities": {"tools": {}},
                        "instructions": INSTRUCTIONS,
                    })),
                )))
            }
            "ping" => Ok(Some((self.era(method, params)?, Map::new()))),
            "tools/list" => {
                let era = self.era(method, params)?;
                Ok(Some((era, object(json!({"tools": [tool_definition()]})))))
            }
            "tools/call" => {
                let era = self.era(method, params)?;
                let name = params
                    .and_then(|p| p.get("name"))
                    .and_then(Value::as_str)
                    .ok_or_else(|| {
                        RpcError::new(INVALID_PARAMS, "Invalid params: tools/call needs a name")
                    })?;
                if name != ask::TOOL_NAME {
                    return Err(RpcError::new(
                        INVALID_PARAMS,
                        format!("Unknown tool: {name}"),
                    ));
                }
                match read_arguments(params.and_then(|p| p.get("arguments"))) {
                    Err(sentence) => Ok(Some((era, tool_result(Err(sentence))))),
                    Ok((question, timeout)) => {
                        self.call(id.clone(), era, question, timeout)?;
                        Ok(None)
                    }
                }
            }
            other => Err(RpcError::new(
                METHOD_NOT_FOUND,
                format!("Method not found: {other}"),
            )),
        }
    }

    /// Put the question to the user on a thread of its own and answer `id`
    /// when it ends.
    ///
    /// `Err` when `id` is already the id of a call in flight. Taking the
    /// second would replace the first's entry: dropping its `stop` ends its
    /// wait unanswered, and a cancellation meant for either would then reach
    /// the wrong one.
    fn call(
        &mut self,
        id: Value,
        era: Era,
        question: String,
        timeout: u64,
    ) -> Result<(), RpcError> {
        let key = id.to_string();
        let (stop, stopped) = oneshot::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        {
            let mut in_flight = self.in_flight.lock().unwrap_or_else(|p| p.into_inner());
            if in_flight.contains_key(&key) {
                return Err(RpcError::new(
                    INVALID_REQUEST,
                    "Invalid Request: a call with this id is still in flight",
                ));
            }
            in_flight.insert(
                key.clone(),
                InFlight {
                    stop,
                    cancelled: Arc::clone(&cancelled),
                },
            );
        }
        let backend = Arc::clone(&self.backend);
        let output = Arc::clone(&self.output);
        let in_flight = Arc::clone(&self.in_flight);
        self.calls.retain(|call| !call.is_finished());
        self.calls.push(std::thread::spawn(move || {
            let outcome = backend.ask(&question, timeout, Cancel(stopped));
            in_flight
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .remove(&key);
            // A cancelled request is never answered.
            if cancelled.load(Ordering::Acquire) {
                return;
            }
            if let Some(outcome) = outcome {
                send(
                    &output,
                    &result_message(id, era, tool_result(outcome.into_result())),
                );
            }
        }));
        Ok(())
    }

    /// Stdin closed: stop every wait and let the calls finish.
    fn shut_down(self) {
        self.in_flight
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clear();
        for call in self.calls {
            let _ = call.join();
        }
    }
}

/// A request id is a string or an integer, never null.
fn valid_id(id: &Value) -> bool {
    id.is_string() || id.is_i64() || id.is_u64()
}

/// Serve MCP over `input`/`output` until `input` ends.
pub fn serve(
    input: impl BufRead,
    output: impl Write + Send + 'static,
    backend: Arc<dyn Backend>,
) -> io::Result<()> {
    let mut bridge = Bridge {
        backend,
        output: Arc::new(Mutex::new(Box::new(output))),
        handshake: None,
        in_flight: Arc::default(),
        calls: Vec::new(),
    };
    let mut input = input;
    let mut result = Ok(());
    loop {
        match read_line(&mut input, MAX_LINE_BYTES) {
            Ok(Line::End) => break,
            Ok(Line::TooLong) => send(
                &bridge.output,
                &error_message(
                    Value::Null,
                    RpcError::new(
                        INVALID_REQUEST,
                        format!("Invalid Request: a message is at most {MAX_LINE_BYTES} bytes"),
                    ),
                ),
            ),
            Ok(Line::Text(bytes)) => match std::str::from_utf8(&bytes) {
                Ok(line) if line.trim().is_empty() => {}
                Ok(line) => bridge.handle_line(line),
                // Bytes that are not UTF-8 are not JSON either.
                Err(_) => send(
                    &bridge.output,
                    &error_message(Value::Null, RpcError::new(PARSE_ERROR, "Parse error")),
                ),
            },
            Err(e) => {
                result = Err(e);
                break;
            }
        }
    }
    bridge.shut_down();
    result
}

/// One read from the client.
#[derive(Debug, PartialEq)]
enum Line {
    /// A line, without its newline.
    Text(Vec<u8>),
    /// A line longer than the limit. All of it has been read and dropped.
    TooLong,
    /// The input ended.
    End,
}

/// Read one line of at most `max` bytes (not counting the newline). A longer
/// line is consumed to its end without being kept, so the next read starts
/// at the next message. Works from the reader's own buffer: nothing here
/// grows with what the client sends.
fn read_line(input: &mut impl BufRead, max: usize) -> io::Result<Line> {
    let mut line = Vec::new();
    let mut too_long = false;
    let mut read_any = false;
    loop {
        let buffer = match input.fill_buf() {
            Ok(buffer) => buffer,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if buffer.is_empty() {
            // The end of the input, possibly after a last unterminated line.
            return Ok(match (read_any, too_long) {
                (false, _) => Line::End,
                (true, true) => Line::TooLong,
                (true, false) => Line::Text(line),
            });
        }
        read_any = true;
        let newline = buffer.iter().position(|&byte| byte == b'\n');
        let take = newline.unwrap_or(buffer.len());
        if !too_long {
            if line.len() + take > max {
                too_long = true;
                line = Vec::new();
            } else {
                line.extend_from_slice(&buffer[..take]);
            }
        }
        input.consume(take + usize::from(newline.is_some()));
        if newline.is_some() {
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            return Ok(if too_long {
                Line::TooLong
            } else {
                Line::Text(line)
            });
        }
    }
}

/// Read a reply body of at most `max` bytes. `None` when it is longer, or
/// the connection failed.
async fn read_capped(mut response: reqwest::Response, max: usize) -> Option<Vec<u8>> {
    if response.content_length().is_some_and(|n| n > max as u64) {
        return None;
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if body.len() + chunk.len() > max {
            return None;
        }
        body.extend_from_slice(&chunk);
    }
    Some(body)
}

/// How much longer than a question can last the bridge waits for the app
/// before giving up on the connection.
const GRACE: Duration = Duration::from_secs(15);

/// [`Backend`] that reaches the running app through its discovery file.
struct AppBackend;

impl AppBackend {
    /// Whether the listener at `endpoint` is the app that wrote the
    /// discovery file. Sends a random nonce and nothing else.
    async fn greeted(client: &reqwest::Client, endpoint: &crate::ask::Endpoint) -> bool {
        let Ok(nonce) = crate::local_ipc::new_token() else {
            return false;
        };
        let sent = client
            .post(endpoint.hello_url())
            .timeout(HELLO_TIMEOUT)
            .json(&crate::ask::Hello {
                nonce: nonce.clone(),
            })
            .send()
            .await;
        let Ok(response) = sent else {
            return false;
        };
        if !response.status().is_success() {
            return false;
        }
        read_capped(response, 1024)
            .await
            .and_then(|body| serde_json::from_slice::<crate::ask::HelloReply>(&body).ok())
            .is_some_and(|reply| endpoint.proves(&nonce, &reply))
    }

    async fn post(endpoint: crate::ask::Endpoint, question: &str, timeout_secs: u64) -> Outcome {
        const UNREADABLE: &str = "Keebye sent an answer that could not be read.";
        // The app holds a question past its timeout while the answer is being
        // spoken, and always ends it after that.
        let lasts = Duration::from_secs(timeout_secs) + Duration::from_millis(ask::HOLD_LIMIT_MS);
        // Loopback only: no proxy, and a redirect is never followed.
        let client = match reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(lasts + GRACE)
            .build()
        {
            Ok(client) => client,
            Err(_) => return Outcome::Failed("Keebye could not be reached.".to_string()),
        };
        // Nothing that cannot prove it is Keebye gets the token or the
        // question: a stale file's port may belong to anyone by now.
        if !Self::greeted(&client, &endpoint).await {
            return Outcome::NotRunning;
        }
        let sent = client
            .post(&endpoint.url)
            .bearer_auth(&endpoint.token)
            .json(&json!({"question": question, "timeout_seconds": timeout_secs}))
            .send()
            .await;
        let response = match sent {
            Ok(response) => response,
            Err(e) if e.is_connect() => return Outcome::NotRunning,
            Err(e) if e.is_timeout() => return Outcome::TimedOut,
            Err(_) => {
                return Outcome::Failed("Keebye stopped before the question ended.".to_string())
            }
        };
        let status = response.status();
        let body = read_capped(response, MAX_REPLY_BYTES).await;
        if status.is_success() {
            return body
                .and_then(|body| serde_json::from_slice::<crate::ask::Reply>(&body).ok())
                .and_then(crate::ask::Reply::into_outcome)
                .unwrap_or_else(|| Outcome::Failed(UNREADABLE.to_string()));
        }
        let sentence = body
            .and_then(|body| serde_json::from_slice::<crate::ask::ErrorBody>(&body).ok())
            .map(|body| body.error)
            .unwrap_or_else(|| format!("Keebye refused the question (HTTP {}).", status.as_u16()));
        Outcome::Failed(sentence)
    }
}

impl Backend for AppBackend {
    fn ask(&self, question: &str, timeout_secs: u64, cancel: Cancel) -> Option<Outcome> {
        let endpoint =
            crate::ask::discovery_path().and_then(|path| crate::ask::read_discovery(&path));
        let Some(endpoint) = endpoint else {
            // No listener advertised: the setting is off, or the app is not
            // running. The settings file says which.
            return Some(if crate::settings::load().agents_can_ask {
                Outcome::NotRunning
            } else {
                Outcome::TurnedOff
            });
        };
        let runtime = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(runtime) => runtime,
            Err(_) => return Some(Outcome::Failed("Keebye could not be reached.".to_string())),
        };
        runtime.block_on(async {
            let post = std::pin::pin!(Self::post(endpoint, question, timeout_secs));
            let stop = std::pin::pin!(cancel.cancelled());
            match futures_util::future::select(post, stop).await {
                futures_util::future::Either::Left((outcome, _)) => Some(outcome),
                // Dropping the request closes the connection; the app then
                // takes the question off the pill.
                futures_util::future::Either::Right(_) => None,
            }
        })
    }
}

/// Registration must start the same installation the user is configuring.
/// Resolve on demand. No shell is started and no location is persisted.
#[tauri::command]
pub(crate) fn agent_tool_path(webview: tauri::Webview) -> Result<String, String> {
    crate::windows::only_from(
        webview.label(),
        crate::windows::SETTINGS,
        "Open Integrations in Keebye to find this installation.",
    )?;
    let path = std::env::current_exe().map_err(|_| "Could not locate Keebye. Reopen the app.")?;
    tool_path(&path)
}

fn tool_path(path: &std::path::Path) -> Result<String, String> {
    if path.is_absolute() && path.file_name().is_some() {
        if let Some(text) = path.to_str().filter(|s| !s.contains(char::is_control)) {
            return Ok(text.to_owned());
        }
    }
    Err("This installation path cannot be used in a command.".into())
}

/// Run the stdio server when the process was started as `keebye mcp`.
/// Returns the exit code, or `None` when this is an ordinary app launch.
pub fn run_if_requested(mut args: impl Iterator<Item = std::ffi::OsString>) -> Option<i32> {
    let _program = args.next();
    if args.next().as_deref() != Some(std::ffi::OsStr::new("mcp")) {
        return None;
    }
    let served = serve(io::stdin().lock(), io::stdout(), Arc::new(AppBackend));
    Some(match served {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("keebye mcp: {e}");
            1
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registration_uses_the_absolute_path_of_this_installation() {
        let path = std::env::current_exe().unwrap();
        assert_eq!(tool_path(&path).unwrap(), path.to_str().unwrap());
        let custom = path.with_file_name("În lucru – Lee's Keebye.exe");
        assert_eq!(tool_path(&custom).unwrap(), custom.to_str().unwrap());
        assert!(tool_path(&path.with_file_name("bad\npath")).is_err());
        assert!(tool_path(std::path::Path::new("keebye")).is_err());
        #[cfg(unix)]
        {
            use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
            assert!(tool_path(&path.with_file_name(OsStr::from_bytes(b"bad\xff"))).is_err());
        }
    }

    #[test]
    fn a_served_handshake_version_is_echoed_and_anything_else_gets_the_newest() {
        for version in HANDSHAKE_VERSIONS {
            assert_eq!(negotiate(version), version);
        }
        assert_eq!(negotiate("2026-07-28"), "2025-11-25");
        assert_eq!(negotiate("2099-01-01"), "2025-11-25");
        assert_eq!(negotiate("1.0"), "2025-11-25");
        assert_eq!(negotiate(""), "2025-11-25");
    }

    #[test]
    fn arguments_are_checked_against_the_schema() {
        assert_eq!(
            read_arguments(Some(&json!({"question": " Which branch? "}))),
            Ok(("Which branch?".to_string(), 120))
        );
        assert_eq!(
            read_arguments(Some(&json!({"question": "Go?", "timeout_seconds": 45}))),
            Ok(("Go?".to_string(), 45))
        );
        for bad in [
            json!({}),
            json!({"question": ""}),
            json!({"question": "   "}),
            json!({"question": 7}),
            json!({"question": "x".repeat(501)}),
            json!({"question": "ok", "timeout_seconds": 9}),
            json!({"question": "ok", "timeout_seconds": 601}),
            json!({"question": "ok", "timeout_seconds": 30.5}),
            json!({"question": "ok", "timeout_seconds": "30"}),
            json!({"question": "ok", "voice": "loud"}),
            json!("just a string"),
        ] {
            assert!(read_arguments(Some(&bad)).is_err(), "{bad}");
        }
        assert!(read_arguments(None).is_err(), "question is required");
        assert_eq!(
            read_arguments(Some(&json!({"question": "ok", "timeout_seconds": 30.0}))),
            Ok(("ok".to_string(), 30))
        );
        assert!(read_arguments(Some(&json!({"question": "x".repeat(500)}))).is_ok());
    }

    #[test]
    fn the_tool_schema_states_the_limits() {
        let tool = tool_definition();
        assert_eq!(tool["name"], "ask_user_by_voice");
        let schema = &tool["inputSchema"];
        assert_eq!(schema["required"], json!(["question"]));
        assert_eq!(schema["properties"]["question"]["maxLength"], 500);
        assert_eq!(schema["properties"]["timeout_seconds"]["minimum"], 10);
        assert_eq!(schema["properties"]["timeout_seconds"]["maximum"], 600);
        assert_eq!(schema["properties"]["timeout_seconds"]["default"], 120);
    }

    fn lines(input: &[u8], max: usize, buffer: usize) -> Vec<Line> {
        // A small reader buffer, so a line arrives in several pieces.
        let mut reader = io::BufReader::with_capacity(buffer, input);
        let mut out = Vec::new();
        loop {
            let line = read_line(&mut reader, max).unwrap();
            let end = line == Line::End;
            out.push(line);
            if end {
                return out;
            }
        }
    }

    #[test]
    fn a_line_over_the_limit_is_dropped_and_the_next_one_is_read() {
        let text = |s: &str| Line::Text(s.as_bytes().to_vec());
        for buffer in [1, 3, 8, 4096] {
            assert_eq!(
                lines(b"one\nfar too long a line\ntwo\r\n\nlast", 8, buffer),
                vec![
                    text("one"),
                    Line::TooLong,
                    text("two"),
                    text(""),
                    text("last"),
                    Line::End
                ],
                "reader buffer {buffer}"
            );
        }
        // Exactly at the limit is fine; one byte more is not.
        assert_eq!(
            lines(b"12345678\n", 8, 4),
            vec![text("12345678"), Line::End]
        );
        assert_eq!(lines(b"123456789\n", 8, 4), vec![Line::TooLong, Line::End]);
        // An over-long line the input ends in is still reported once.
        assert_eq!(lines(b"123456789", 8, 4), vec![Line::TooLong, Line::End]);
        assert_eq!(lines(b"", 8, 4), vec![Line::End]);
    }

    #[test]
    fn an_over_long_line_is_not_kept_in_memory() {
        // Sixteen megabytes on one line through a 4 KB reader: the only
        // thing that can grow is the line buffer, and it is let go.
        struct Endless(usize);
        impl io::Read for Endless {
            fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
                let n = out.len().min(self.0);
                out[..n].fill(b'x');
                self.0 -= n;
                Ok(n)
            }
        }
        let mut reader = io::BufReader::with_capacity(4096, Endless(16 << 20));
        assert_eq!(
            read_line(&mut reader, MAX_LINE_BYTES).unwrap(),
            Line::TooLong
        );
        assert_eq!(read_line(&mut reader, MAX_LINE_BYTES).unwrap(), Line::End);
    }

    #[test]
    fn only_mcp_as_the_first_argument_selects_the_bridge() {
        let args = |list: &[&str]| {
            list.iter()
                .map(std::ffi::OsString::from)
                .collect::<Vec<_>>()
                .into_iter()
        };
        assert_eq!(run_if_requested(args(&["keebye"])), None);
        assert_eq!(run_if_requested(args(&["keebye", "--mcp"])), None);
        assert_eq!(run_if_requested(args(&["keebye", "other", "mcp"])), None);
        assert_eq!(run_if_requested(args(&[])), None);
    }
}
