//! Play an MCP client against `keebye mcp`, end to end: start the built
//! binary's stdio bridge, open a session, list the tools and call
//! `ask_user_by_voice`. With Keebye running and "agents can ask" turned on,
//! the question appears on the pill; hold the dictation key, speak, release,
//! and the transcript is printed here.
//!
//! ```bash
//! cargo build --manifest-path src-tauri/Cargo.toml          # builds target/debug/keebye
//! cargo run --manifest-path src-tauri/Cargo.toml --example ask_probe -- \
//!     --question "Which branch should I deploy?" --timeout 60
//! ```
//!
//! Options:
//!
//! - `--bin <path>`: the Keebye binary to start. Defaults to the `keebye` next
//!   to this example's build folder (`target/debug/keebye`). For an installed
//!   app: `--bin /Applications/Keebye.app/Contents/MacOS/keebye`.
//! - `--question <text>`: what to ask.
//! - `--timeout <seconds>`: 10 to 600, default 120.
//! - `--stateless`: speak MCP 2026-07-28 (a version on every request, no
//!   handshake) instead of the `initialize` handshake of 2025-11-25.
//!
//! Every line exchanged is echoed to stderr, `>` for sent and `<` for
//! received; the answer alone goes to stdout. Exit status: 0 for an answer,
//! 1 for a tool error (dismissed, timed out, Keebye not running, turned off),
//! 2 for anything that is not a valid session.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{ChildStdin, ChildStdout, Command, ExitCode, Stdio};

use serde_json::{json, Value};

struct Options {
    bin: PathBuf,
    question: String,
    timeout: u64,
    stateless: bool,
}

fn default_bin() -> PathBuf {
    let name = if cfg!(windows) {
        "keebye.exe"
    } else {
        "keebye"
    };
    std::env::current_exe()
        .ok()
        .and_then(|exe| Some(exe.parent()?.parent()?.join(name)))
        .unwrap_or_else(|| PathBuf::from(name))
}

fn options() -> Result<Options, String> {
    let mut options = Options {
        bin: default_bin(),
        question: "This is a test from ask_probe. Say anything to answer.".to_string(),
        timeout: 120,
        stateless: false,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = |name: &str| args.next().ok_or(format!("{name} needs a value"));
        match arg.as_str() {
            "--bin" => options.bin = PathBuf::from(value("--bin")?),
            "--question" => options.question = value("--question")?,
            "--timeout" => {
                options.timeout = value("--timeout")?
                    .parse()
                    .map_err(|_| "--timeout needs a number of seconds".to_string())?
            }
            "--stateless" => options.stateless = true,
            other => return Err(format!("unknown option {other}")),
        }
    }
    Ok(options)
}

struct Session {
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    stateless: bool,
    next_id: u64,
}

impl Session {
    fn send(&mut self, message: &Value) -> Result<(), String> {
        let line = message.to_string();
        eprintln!("> {line}");
        writeln!(self.stdin, "{line}").map_err(|e| format!("could not write to the bridge: {e}"))
    }

    /// Send a request and wait for the response with its id.
    fn request(&mut self, method: &str, mut params: Value) -> Result<Value, String> {
        self.next_id += 1;
        let id = self.next_id;
        if self.stateless {
            params["_meta"] = json!({
                "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                "io.modelcontextprotocol/clientInfo": {"name": "ask_probe", "version": "1"},
                "io.modelcontextprotocol/clientCapabilities": {}
            });
        }
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))?;
        loop {
            let mut line = String::new();
            let read = self
                .stdout
                .read_line(&mut line)
                .map_err(|e| format!("could not read from the bridge: {e}"))?;
            if read == 0 {
                return Err("the bridge closed stdout before answering".to_string());
            }
            let line = line.trim_end();
            eprintln!("< {line}");
            let message: Value = serde_json::from_str(line)
                .map_err(|e| format!("stdout carried something that is not JSON: {e}"))?;
            if message["id"] != json!(id) {
                continue;
            }
            if let Some(error) = message.get("error") {
                return Err(format!("{method} failed: {error}"));
            }
            return Ok(message["result"].clone());
        }
    }
}

fn run(options: Options) -> Result<bool, String> {
    let mut child = Command::new(&options.bin)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| format!("could not start {}: {e}", options.bin.display()))?;
    let mut session = Session {
        stdin: child.stdin.take().ok_or("no stdin")?,
        stdout: BufReader::new(child.stdout.take().ok_or("no stdout")?),
        stateless: options.stateless,
        next_id: 0,
    };

    if options.stateless {
        let found = session.request("server/discover", json!({}))?;
        eprintln!("server supports {}", found["supportedVersions"]);
    } else {
        let hello = session.request(
            "initialize",
            json!({
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": {"name": "ask_probe", "version": "1"}
            }),
        )?;
        eprintln!("negotiated {}", hello["protocolVersion"]);
        session.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))?;
    }

    let tools = session.request("tools/list", json!({}))?;
    let listed = tools["tools"]
        .as_array()
        .is_some_and(|tools| tools.iter().any(|t| t["name"] == "ask_user_by_voice"));
    if !listed {
        return Err("tools/list did not offer ask_user_by_voice".to_string());
    }

    eprintln!("asking; answer by holding the dictation key and speaking…");
    let result = session.request(
        "tools/call",
        json!({
            "name": "ask_user_by_voice",
            "arguments": {"question": options.question, "timeout_seconds": options.timeout}
        }),
    )?;
    let text = result["content"][0]["text"]
        .as_str()
        .ok_or("the tool result has no text")?;
    let answered = result["isError"] != json!(true);
    if answered {
        println!("{text}");
    } else {
        eprintln!("tool error: {text}");
    }

    drop(session);
    let _ = child.wait();
    Ok(answered)
}

fn main() -> ExitCode {
    match options().and_then(run) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(problem) => {
            eprintln!("ask_probe: {problem}");
            ExitCode::from(2)
        }
    }
}
