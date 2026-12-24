//! One turn of an agent, read from the events that its program prints.
//!
//! Claude Code prints its answer in pieces (`stream_event`) and then whole
//! (`assistant`). Codex prints each finished piece of work as an `item`. Lines
//! that this build does not know are left out: a new kind of event must never
//! stop an answer.

use std::path::{Path, PathBuf};

use serde_json::Value;

use super::steps::{Doing, Steps};
use super::{Log, Works};
use crate::excerpt::{first_line, shown_path};

/// When something happened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Moment {
    /// Unix seconds.
    pub unix: i64,
    /// Seconds east of UTC, for a reset that is named in local time.
    pub utc_offset: i32,
    /// ISO 8601, UTC, for the page.
    pub iso: String,
}

#[derive(Debug)]
pub struct Turn {
    works: Works,
    /// The folder it works in, for short paths.
    dir: PathBuf,
    steps: Steps,
    session: Option<String>,
}

impl Turn {
    pub fn new(works: Works, dir: &Path) -> Self {
        Self {
            works,
            dir: dir.to_owned(),
            steps: Steps::default(),
            session: None,
        }
    }

    /// The conversation, to go on with it in the next turn.
    pub fn session(&self) -> Option<&str> {
        self.session.as_deref()
    }

    /// Looks at one event and adds to `log` what it says.
    pub fn read(&mut self, event: &Value, log: &mut Log, now: &Moment) {
        match self.works {
            Works::Claude => self.read_claude(event, log, now),
            Works::Codex => self.read_codex(event, log, now),
        }
    }

    fn read_claude(&mut self, event: &Value, log: &mut Log, now: &Moment) {
        // What a helper of the agent says is not said to the person.
        if event["parent_tool_use_id"].is_string() {
            return;
        }
        match text(event, "type") {
            "system" if event["subtype"] == "init" => self.name_session(event, "session_id"),
            "stream_event" => self.read_piece(&event["event"], log, now),
            "assistant" => {
                for block in list(&event["message"], "content") {
                    match text(block, "type") {
                        "text" => log.answer(text(block, "text"), &now.iso),
                        "tool_use" => {
                            let (id, name) = (text(block, "id"), text(block, "name"));
                            self.claude_step(log, id, name, &block["input"]);
                        }
                        _ => {}
                    }
                }
            }
            "user" => {
                for block in list(&event["message"], "content") {
                    if text(block, "type") == "tool_result" {
                        let said = said(&block["content"]);
                        let why = (block["is_error"] == true).then_some(first_line(&said));
                        self.steps.end(log, text(block, "tool_use_id"), why);
                    }
                }
            }
            _ => {}
        }
    }

    fn read_piece(&mut self, piece: &Value, log: &mut Log, now: &Moment) {
        match text(piece, "type") {
            "content_block_start" => {
                let block = &piece["content_block"];
                match text(block, "type") {
                    "text" => log.answer_begins(),
                    "thinking" => log.think(),
                    // Its input is still being written, which can take a while.
                    "tool_use" => {
                        let (id, name) = (text(block, "id"), text(block, "name"));
                        self.claude_step(log, id, name, &Value::Null);
                    }
                    _ => {}
                }
            }
            "content_block_delta" if piece["delta"]["type"] == "text_delta" => {
                log.answer_grows(text(&piece["delta"], "text"), &now.iso);
            }
            _ => {}
        }
    }

    fn read_codex(&mut self, event: &Value, log: &mut Log, now: &Moment) {
        let item = &event["item"];
        match text(event, "type") {
            "thread.started" => self.name_session(event, "thread_id"),
            "turn.started" => log.think(),
            "item.started" | "item.updated" => self.codex_item(item, false, log, now),
            "item.completed" => self.codex_item(item, true, log, now),
            _ => {}
        }
    }

    fn codex_item(&mut self, item: &Value, over: bool, log: &mut Log, now: &Moment) {
        let id = text(item, "id");
        let failed = matches!(text(item, "status"), "failed" | "declined");
        match text(item, "type") {
            "agent_message" if over => log.answer(text(item, "text"), &now.iso),
            "reasoning" => log.think(),
            "command_execution" => {
                let command = bare_command(text(item, "command"));
                self.steps
                    .begin(log, id, Doing::Run, command, Some(command));
                if over {
                    let code = item["exit_code"].as_i64().filter(|code| *code != 0);
                    let said = first_line(text(item, "aggregated_output"));
                    let why = match code {
                        Some(code) if said.is_empty() => Some(format!("Exit {code}")),
                        Some(code) => Some(format!("Exit {code}, {said}")),
                        None if text(item, "status") == "declined" => Some("not allowed".into()),
                        None => failed.then(String::new),
                    };
                    self.steps.end(log, id, why.as_deref());
                }
            }
            "file_change" => {
                for (n, change) in list(item, "changes").iter().enumerate() {
                    let part = format!("{id}/{n}");
                    self.file_step(log, &part, Doing::Change, text(change, "path"));
                    if over {
                        self.steps.end(log, &part, failed.then_some(""));
                    }
                }
            }
            "web_search" => {
                let query = text(item, "query");
                self.steps.begin(log, id, Doing::Web, query, Some(query));
                if over {
                    self.steps.end(log, id, failed.then_some(""));
                }
            }
            "mcp_tool_call" => {
                let tool = text(item, "tool");
                self.steps.begin(log, id, Doing::Use, tool, Some(tool));
                if over {
                    let why = failed.then(|| text(&item["error"], "message"));
                    self.steps.end(log, id, why);
                }
            }
            "todo_list" => {
                let steps = list(item, "items");
                let done = |step: &&Value| step["completed"] == true;
                let line = format!(
                    "{} of {} steps done",
                    steps.iter().filter(done).count(),
                    steps.len()
                );
                let all: Vec<_> = steps
                    .iter()
                    .map(|step| {
                        let mark = if done(&step) { "x" } else { " " };
                        format!("[{mark}] {}", text(step, "text"))
                    })
                    .collect();
                self.steps
                    .begin(log, id, Doing::Plan, &line, Some(&all.join("\n")));
            }
            _ => {}
        }
    }

    fn claude_step(&mut self, log: &mut Log, id: &str, name: &str, input: &Value) {
        let quoted = |text: &str| match text {
            "" => String::new(),
            text => format!("\"{text}\""),
        };
        let (doing, what) = match name {
            "Read" | "Edit" | "MultiEdit" | "Write" => {
                let doing = if name == "Read" {
                    Doing::Read
                } else {
                    Doing::Change
                };
                return self.file_step(log, id, doing, text(input, "file_path"));
            }
            "Grep" => (Doing::Search, quoted(text(input, "pattern"))),
            "Glob" => (Doing::Search, text(input, "pattern").to_owned()),
            "WebSearch" => (Doing::Web, quoted(text(input, "query"))),
            other => (Doing::Use, other.to_owned()),
        };
        self.steps.begin(log, id, doing, &what, Some(&what));
    }

    fn file_step(&mut self, log: &mut Log, id: &str, doing: Doing, path: &str) {
        let shown = shown_path(path, &self.dir);
        // Windows writes both, and this is read on either system.
        let name = shown.rsplit(['/', '\\']).next().unwrap_or(&shown);
        self.steps.begin(log, id, doing, name, Some(&shown));
    }

    fn name_session(&mut self, event: &Value, key: &str) {
        let id = text(event, key);
        if !id.is_empty() {
            self.session = Some(id.to_owned());
        }
    }
}

/// A command without the shell that Codex runs it in, as in
/// `/bin/zsh -lc 'cargo test'`.
fn bare_command(command: &str) -> &str {
    let inner = ["-lc ", "-c ", "-Command "].iter().find_map(|flag| {
        let (shell, inner) = command.split_once(flag)?;
        let shell = shell.to_ascii_lowercase();
        let is_shell = ["sh ", "bash ", "zsh ", "powershell", "pwsh"];
        (shell.len() < 200 && is_shell.iter().any(|name| shell.contains(name))).then_some(inner)
    });
    let inner = inner.unwrap_or(command).trim();
    ['\'', '"']
        .iter()
        .find_map(|quote| inner.strip_prefix(*quote)?.strip_suffix(*quote))
        .unwrap_or(inner)
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or("")
}

fn list<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value[key].as_array().map_or(&[], Vec::as_slice)
}

/// What a tool said: a text, or a list of them. Claude Code puts a refusal of
/// its own between marks.
fn said(content: &Value) -> String {
    let said = match content {
        Value::String(text) => text.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .map(|block| text(block, "text"))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    };
    said.replace("<tool_use_error>", "")
        .replace("</tool_use_error>", "")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::Item;

    const SESSION: &str = "0f7c2f5e-6a3b-4c1d-9e8f-1a2b3c4d5e6f";

    fn now() -> Moment {
        Moment {
            unix: 1_798_102_800,
            utc_offset: 0,
            iso: "2026-12-24T09:00:00Z".into(),
        }
    }

    /// Reads the lines like the program's output, broken ones included.
    fn read(works: Works, lines: &str) -> (Turn, Log) {
        let mut log = Log::default();
        log.you("Please", &now().iso);
        let mut turn = Turn::new(works, Path::new("/code/site"));
        for line in lines.lines() {
            if let Ok(event) = serde_json::from_str(line) {
                turn.read(&event, &mut log, &now());
            }
        }
        (turn, log)
    }

    /// The items after the message of the person, as short lines.
    fn shown(log: &Log) -> Vec<String> {
        let line = |item: &Item| match item {
            Item::You { text, .. } => format!("you: {text}"),
            Item::Agent { text, done, .. } => format!("agent {done}: {text}"),
            Item::Step { text, state, .. } => format!("{state:?}: {text}"),
            Item::Note { text, .. } => format!("note: {text}"),
        };
        log.items().iter().skip(1).map(line).collect()
    }

    const CLAUDE_START: &str = r#"
{"type":"system","subtype":"init","cwd":"/code/site","session_id":"0f7c2f5e-6a3b-4c1d-9e8f-1a2b3c4d5e6f","tools":["Read","Grep","Glob","WebSearch"],"model":"claude","permissionMode":"dontAsk"}
{"type":"stream_event","event":{"type":"message_start","message":{"id":"msg_1","role":"assistant","content":[]}},"session_id":"0f7c2f5e-6a3b-4c1d-9e8f-1a2b3c4d5e6f","parent_tool_use_id":null}
{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}},"parent_tool_use_id":null}
{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"private thought"}},"parent_tool_use_id":null}
"#;

    #[test]
    fn claude_answers_in_pieces_and_then_whole() {
        let (turn, log) = read(Works::Claude, CLAUDE_START);
        assert_eq!(turn.session(), Some(SESSION));
        assert_eq!(shown(&log), ["Running: Thinking"]);

        let lines = format!(
            "{CLAUDE_START}{}",
            r#"
{"type":"stream_event","event":{"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}},"parent_tool_use_id":null}
{"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"The pill "}},"parent_tool_use_id":null}
{"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"is blue"}},"parent_tool_use_id":null}
"#
        );
        let (_, log) = read(Works::Claude, &lines);
        assert_eq!(shown(&log), ["agent false: The pill is blue"]);

        let lines = format!(
            "{lines}{}",
            r#"
{"type":"assistant","message":{"id":"msg_1","role":"assistant","content":[{"type":"text","text":"The pill is blue."}]},"parent_tool_use_id":null}
{"type":"stream_event","event":{"type":"content_block_stop","index":1},"parent_tool_use_id":null}
{"type":"stream_event","event":{"type":"message_stop"},"parent_tool_use_id":null}
"#
        );
        let (_, log) = read(Works::Claude, &lines);
        assert_eq!(shown(&log), ["agent true: The pill is blue."]);
        assert!(!serde_json::to_string(log.items())
            .unwrap()
            .contains("private"));
    }

    #[test]
    fn claude_shows_its_steps_with_short_names() {
        let (_, log) = read(
            Works::Claude,
            r#"
{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"t1","name":"Read","input":{}}},"parent_tool_use_id":null}
"#,
        );
        assert_eq!(shown(&log), ["Running: Reading a file"]);
        let (_, log) = read(
            Works::Claude,
            r#"
{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"/code/site/src/a.css"}}]},"parent_tool_use_id":null}
{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":"1\tbody {}"}]},"parent_tool_use_id":null}
{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t2","name":"Grep","input":{"pattern":"pill"}}]},"parent_tool_use_id":null}
{"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t2","is_error":true,"content":[{"type":"text","text":"<tool_use_error>No such folder</tool_use_error>"}]}]},"parent_tool_use_id":null}
{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t3","name":"Edit","input":{"file_path":"/code/site/src/b.css","old_string":"a","new_string":"b"}}]},"parent_tool_use_id":null}
{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t4","name":"WebSearch","input":{"query":"calm blue"}}]},"parent_tool_use_id":null}
{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t5","name":"SomethingNew","input":{}}]},"parent_tool_use_id":null}
"#,
        );
        assert_eq!(
            shown(&log),
            [
                "Done: Read a.css",
                "Failed: Could not search for \"pill\"",
                "Running: Changing b.css",
                "Running: Searching the web for \"calm blue\"",
                "Running: Using SomethingNew",
            ]
        );
        let detail = |at: usize| match &log.items()[at] {
            Item::Step { detail, .. } => detail.as_deref(),
            _ => None,
        };
        assert_eq!(detail(1), Some("src/a.css"));
        assert_eq!(detail(2), Some("\"pill\": No such folder"));
        assert_eq!(detail(4), None);
    }

    #[test]
    fn claude_begins_an_answer_again_that_broke_off() {
        let (_, log) = read(
            Works::Claude,
            r#"
{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}},"parent_tool_use_id":null}
{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"The first ha"}},"parent_tool_use_id":null}
{"type":"system","subtype":"api_retry","attempt":1,"max_retries":10,"retry_delay_ms":500,"error_status":529,"error":"overloaded"}
{"type":"stream_event","event":{"type":"message_start","message":{"id":"msg_2"}},"parent_tool_use_id":null}
{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}},"parent_tool_use_id":null}
{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"The whole"}},"parent_tool_use_id":null}
"#,
        );
        assert_eq!(shown(&log), ["agent false: The whole"]);
    }

    #[test]
    fn what_nobody_knows_and_what_a_helper_says_is_left_out() {
        let (turn, log) = read(
            Works::Claude,
            r#"
{"type":"assistant","message":{"content":[{"type":"text","text":"From a helper"}]},"parent_tool_use_id":"t9"}
{"type":"assistant","message":{"content":"not a list"}}
{"type":"assistant"}
{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"input_json_delta","partial_json":"{\"a\""}}}
{"type":"stream_event","event":null}
{"type":"something_new","text":"Hello"}
{"type":"user","message":{"content":"a plain message"}}
{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"never seen","content":7}]}}
{"type":"assist
[1,2]
"text"
null
"#,
        );
        assert_eq!(shown(&log), [""; 0]);
        assert_eq!(turn.session(), None);
    }

    #[test]
    fn codex_shows_its_steps_and_its_answer() {
        let (turn, log) = read(
            Works::Codex,
            r#"
{"type":"thread.started","thread_id":"0f7c2f5e-6a3b-4c1d-9e8f-1a2b3c4d5e6f"}
{"type":"turn.started"}
"#,
        );
        assert_eq!(turn.session(), Some(SESSION));
        assert_eq!(shown(&log), ["Running: Thinking"]);
        let (_, log) = read(
            Works::Codex,
            r#"
{"type":"turn.started"}
{"type":"item.completed","item":{"id":"item_0","type":"reasoning","text":"**Looking around**"}}
{"type":"item.completed","item":{"id":"item_1","type":"agent_message","text":"I look at the styles first."}}
{"type":"item.started","item":{"id":"item_2","type":"command_execution","command":"/bin/zsh -lc 'rg pill src'","aggregated_output":"","exit_code":null,"status":"in_progress"}}
{"type":"item.completed","item":{"id":"item_2","type":"command_execution","command":"/bin/zsh -lc 'rg pill src'","aggregated_output":"src/a.css:1\n","exit_code":0,"status":"completed"}}
{"type":"item.started","item":{"id":"item_3","type":"command_execution","command":"cargo test","aggregated_output":"","exit_code":null,"status":"in_progress"}}
{"type":"item.completed","item":{"id":"item_3","type":"command_execution","command":"cargo test","aggregated_output":"error: no\nmore","exit_code":101,"status":"failed"}}
{"type":"item.completed","item":{"id":"item_4","type":"file_change","changes":[{"path":"/code/site/src/a.css","kind":"update"},{"path":"/code/site/b.css","kind":"add"}],"status":"completed"}}
{"type":"item.started","item":{"id":"item_5","type":"web_search","query":"","action":{"type":"other"}}}
{"type":"item.completed","item":{"id":"item_5","type":"web_search","query":"calm blue","action":{"type":"search"}}}
{"type":"item.started","item":{"id":"item_6","type":"todo_list","items":[{"text":"Look","completed":true},{"text":"Change","completed":false}]}}
{"type":"item.updated","item":{"id":"item_6","type":"todo_list","items":[{"text":"Look","completed":true},{"text":"Change","completed":true}]}}
{"type":"item.started","item":{"id":"item_7","type":"mcp_tool_call","server":"docs","tool":"search","arguments":{},"status":"in_progress"}}
{"type":"item.completed","item":{"id":"item_8","type":"agent_message","text":"Done."}}
"#,
        );
        assert_eq!(
            shown(&log),
            [
                "agent true: I look at the styles first.",
                "Done: Ran 2 commands",
                "Done: Changed 2 files",
                "Done: Searched the web for calm blue",
                "Done: Plan: 2 of 2 steps done",
                "Running: Using search",
                "agent true: Done.",
            ]
        );
        let sent = serde_json::to_string(log.items()).unwrap();
        assert!(sent.contains(r"rg pill src\ncargo test: Exit 101, error: no"));
        assert!(sent.contains(r"src/a.css\nb.css"));
        assert!(!sent.contains("Looking around"));
    }

    #[test]
    fn a_step_that_codex_may_not_take_has_failed() {
        let (_, log) = read(
            Works::Codex,
            r#"
{"type":"item.completed","item":{"id":"item_1","type":"command_execution","command":"touch a","aggregated_output":"","exit_code":null,"status":"declined"}}
{"type":"item.completed","item":{"id":"item_2","type":"file_change","changes":[{"path":"/code/site/a.css","kind":"update"}],"status":"failed"}}
{"type":"item.completed","item":{"id":"item_3","type":"something_new","text":"Hello"}}
{"type":"item.completed"}
{"type":"item.completed","item":{"id":"item_4","type":"file_change","changes":null}}
"#,
        );
        assert_eq!(
            shown(&log),
            [
                "Failed: This command failed: touch a",
                "Failed: Could not change a.css",
            ]
        );
    }

    #[test]
    fn a_command_is_shown_without_its_shell() {
        for (command, bare) in [
            ("/bin/zsh -lc 'cargo test'", "cargo test"),
            ("bash -lc \"ls -la\"", "ls -la"),
            ("bash -lc ls", "ls"),
            (
                r#""C:\Program Files\PowerShell\7\pwsh.exe" -Command 'Get-Item a'"#,
                "Get-Item a",
            ),
            ("grep -c pill a.css", "grep -c pill a.css"),
            ("", ""),
        ] {
            assert_eq!(bare_command(command), bare);
        }
    }
}
