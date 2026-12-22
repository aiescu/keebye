//! An agent's completion and a passing test result are separate claims.
//! Only a completed check observed during the requested review, followed by
//! the agent's explicit report, can produce a "reported pass" badge.
use super::Agent;
use serde_json::Value;
use std::collections::HashSet;

pub(super) const MARKER: &str = "KEEBYE_CHECKS_PASSED";

/// Pause on a question even when an agent adds a sign-off after it.
pub(super) fn asks_for_input(text: &str) -> bool {
    let lower = text.to_lowercase();
    text.lines().any(|line| {
        line.trim_end_matches([' ', '*', '_', '"'])
            .ends_with(['?', '？', '؟'])
    }) || [
        "please confirm",
        "please choose",
        "waiting for your",
        "need your input",
        "need your approval",
        "awaiting your",
        "please clarify",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

// A CLI can report a missing model catalog entry as an error before a
// successful turn. Only the exact three-event startup sequence qualifies.
#[derive(Default)]
enum Prelude {
    #[default]
    Start,
    ThreadStarted,
    AwaitingTurn,
    Closed,
}

fn metadata_notice(event: &Value) -> bool {
    let item = &event["item"];
    if item["type"] != "error"
        || event["type"] != "item.completed"
        || !event.as_object().is_some_and(|o| o.len() == 2)
        || !item.as_object().is_some_and(|o| o.len() == 3)
        || !item["id"]
            .as_str()
            .and_then(|id| id.strip_prefix("item_"))
            .is_some_and(|n| (1..=10).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit()))
    {
        return false;
    }
    let Some(model) = item["message"]
        .as_str()
        .and_then(|s| s.strip_prefix("Model metadata for `"))
        .and_then(|s| s.strip_suffix("` not found. Defaulting to fallback metadata; this can degrade performance and cause issues."))
    else {
        return false;
    };
    model.len() <= 64
        && model
            .split(['-', '_', '.'])
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric()))
}

#[derive(Default)]
pub(super) struct Evidence {
    /// A failed check must be rerun successfully, even when it failed on the
    /// first turn. Cap memory for arbitrary CLI output.
    failures: HashSet<String>,
    prelude: Prelude,
    passed: bool,
    reported: bool,
    pub incomplete: bool,
    pub blocked: bool,
}

impl Evidence {
    pub fn begin_review(&mut self) {
        self.blocked |= matches!(self.prelude, Prelude::AwaitingTurn);
        self.prelude = Prelude::Start;
        self.passed = false;
        self.reported = false;
    }

    pub fn passed(&self) -> bool {
        self.passed
            && self.reported
            && self.failures.is_empty()
            && !self.incomplete
            && !self.blocked
    }

    pub fn observe(&mut self, agent: Agent, value: &mut Value) {
        if agent == Agent::Claude {
            // The restricted file-only tool set cannot run a test command.
            self.blocked |= value["permission_denials"]
                .as_array()
                .is_some_and(|denied| !denied.is_empty())
                || value
                    .pointer("/message/content")
                    .and_then(Value::as_array)
                    .is_some_and(|items| {
                        items.iter().any(|item| item["name"] == "AskUserQuestion")
                    });
            return;
        }
        let notice = metadata_notice(value);
        if notice {
            // Even a misplaced notice must not copy the model ID into activity.
            value["item"]["message"] =
                Value::String("The agent is using fallback model settings.".into());
        }
        match std::mem::replace(&mut self.prelude, Prelude::Closed) {
            Prelude::Start
                if value["type"] == "thread.started"
                    && value.as_object().is_some_and(|o| o.len() == 2)
                    && value["thread_id"]
                        .as_str()
                        .is_some_and(super::command::session_id) =>
            {
                self.prelude = Prelude::ThreadStarted;
            }
            Prelude::ThreadStarted if notice => {
                self.prelude = Prelude::AwaitingTurn;
                return;
            }
            Prelude::AwaitingTurn => {
                self.blocked |= value["type"] != "turn.started"
                    || !value.as_object().is_some_and(|o| o.len() == 1);
            }
            _ => {}
        }
        let item = &value["item"];
        let done = value["type"] == "item.completed";
        match item["type"].as_str() {
            Some("agent_message") if done => {
                if let Some(text) = value.pointer_mut("/item/text") {
                    let answer = text.as_str().unwrap_or("").trim_end();
                    self.reported = answer.lines().next_back() == Some(MARKER);
                    if self.reported {
                        *text =
                            Value::String(answer.trim_end_matches(MARKER).trim_end().to_owned());
                    }
                }
            }
            Some("file_change" | "mcp_tool_call") => {
                self.passed = false;
                self.reported = false;
            }
            Some("request_user_input" | "user_input_request" | "error") => self.blocked = true,
            Some("command_execution") => {
                // An unrecognized command might itself modify the worktree.
                self.passed = false;
                self.reported = false;
                if !done {
                    return;
                }
                let Some(command) = item["command"].as_str().and_then(check_command) else {
                    return;
                };
                let output = item["aggregated_output"]
                    .as_str()
                    .unwrap_or_default()
                    .to_ascii_lowercase();
                // Tools often list a zero-test target alongside suites
                // that did run. Count the latter without endorsing a run
                // where all the selected suites were empty.
                let ran_tests = output.lines().any(|line| {
                    line.trim()
                        .strip_prefix("running ")
                        .and_then(|line| line.split_whitespace().next())
                        .and_then(|count| count.parse::<u32>().ok())
                        .is_some_and(|count| count > 0)
                });
                if item["status"] == "completed"
                    && item["exit_code"].as_i64() == Some(0)
                    && (ran_tests || !output.contains("running 0 tests"))
                    && !output
                        .lines()
                        .any(|line| line.trim_start().starts_with("0 tests collected"))
                    && !["no tests ran", "no tests found"]
                        .iter()
                        .any(|needle| output.contains(needle))
                {
                    self.failures.remove(command);
                    self.passed = true;
                } else if self.failures.len() < 32 {
                    self.failures.insert(command.to_string());
                } else {
                    self.incomplete = true;
                }
            }
            _ => {}
        }
    }
}

/// A conservative recognizer, never a command builder. Accept common test
/// drivers and simple CLI shell wrappers. Compound or ambiguous commands
/// remain unverified even when they exited successfully.
fn check_command(raw: &str) -> Option<&str> {
    if raw.len() > 1024 || raw.contains(['\n', '\r', '|', '&', ';', '$', '`', '>', '<', '(', ')']) {
        return None;
    }
    let raw = raw.trim();
    let command = match raw.split_once(' ') {
        Some((shell, rest))
            if matches!(shell.rsplit(['/', '\\']).next()?, "bash" | "sh" | "zsh") =>
        {
            let (flags, inner) = rest.split_once(' ')?;
            if !matches!(flags, "-c" | "-lc") {
                return None;
            }
            inner.trim_matches(['\'', '"'])
        }
        _ => raw,
    };
    let args: Vec<_> = command.split_whitespace().collect();
    if args.iter().any(|arg| {
        matches!(
            *arg,
            "--help"
                | "-h"
                | "--version"
                | "--no-run"
                | "--collect-only"
                | "--list"
                | "--listTests"
                | "--dry-run"
        )
    }) {
        return None;
    }
    let recognized = matches!(
        args.as_slice(),
        ["cargo", "test" | "check" | "clippy", ..]
            | [
                "npm" | "pnpm" | "yarn" | "bun",
                "test" | "lint" | "typecheck",
                ..
            ]
            | [
                "npm" | "pnpm" | "yarn" | "bun",
                "run",
                "test" | "lint" | "typecheck",
                ..
            ]
            | [
                "go" | "swift" | "make" | "dotnet" | "mvn" | "gradle" | "./gradlew",
                "test",
                ..
            ]
            | ["python" | "python3", "-m", "pytest" | "unittest", ..]
            | ["pytest" | "jest" | "vitest", ..]
            | ["npx", "jest" | "vitest", ..]
            | ["node", "--test", ..]
    );
    recognized.then_some(command)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn thread() -> Value {
        json!({"type":"thread.started","thread_id":"019fe8f3-e859-7f6d-90fd-b72a079d5050"})
    }

    fn notice(model: &str) -> Value {
        let message = format!("Model metadata for `{model}` not found. Defaulting to fallback metadata; this can degrade performance and cause issues.");
        json!({"type":"item.completed","item":{"type":"error","id":"item_0","message":message}})
    }

    #[test]
    fn metadata_prelude_is_allowed_once_per_invocation_and_proves_nothing() {
        let mut evidence = Evidence::default();
        for review in [false, true] {
            if review {
                evidence.begin_review();
            }
            evidence.observe(Agent::Codex, &mut thread());
            let mut item = notice("example-5.3-local");
            evidence.observe(Agent::Codex, &mut item);
            evidence.observe(Agent::Codex, &mut json!({"type":"turn.started"}));
            assert!(!evidence.blocked);
            assert!(!item.to_string().contains("example-5.3-local"));
            assert!(!evidence.passed());
            evidence.observe(Agent::Codex, &mut json!({"type":"item.completed","item":{
                "type":"command_execution","command":"/usr/bin/bash -lc 'python3 -m unittest -v test_fixture'",
                "status":"completed","exit_code":0,"aggregated_output":"Ran 1 test\nOK"
            }}));
            assert!(!evidence.passed());
        }
        evidence.observe(
            Agent::Codex,
            &mut json!({"type":"item.completed",
                "item":{"type":"agent_message","text":format!("Checked.\n{MARKER}")}
            }),
        );
        assert!(evidence.passed());
        let mut misplaced = notice("example-5.3-local");
        evidence.observe(Agent::Codex, &mut misplaced);
        assert!(!misplaced.to_string().contains("example-5.3-local"));
        assert!(evidence.blocked);
        assert!(!evidence.passed());
    }

    #[test]
    fn a_new_invocation_never_clears_an_interrupted_prelude() {
        let mut evidence = Evidence::default();
        evidence.observe(Agent::Codex, &mut thread());
        evidence.observe(Agent::Codex, &mut notice("model-1"));
        evidence.begin_review();
        evidence.observe(Agent::Codex, &mut thread());
        evidence.observe(Agent::Codex, &mut notice("model-1"));
        evidence.observe(Agent::Codex, &mut json!({"type":"turn.started"}));
        assert!(evidence.blocked);
    }

    #[test]
    fn malformed_or_misplaced_errors_still_block_review() {
        let turn = || json!({"type":"turn.started"});
        let warning = || notice("model-1");
        let blocked = |events: Vec<Value>| {
            let mut evidence = Evidence::default();
            for mut event in events {
                evidence.observe(Agent::Codex, &mut event);
            }
            assert!(evidence.blocked);
        };
        blocked(vec![warning(), turn()]);
        blocked(vec![thread(), turn(), warning()]);
        blocked(vec![thread(), warning(), warning(), turn()]);
        blocked(vec![thread(), thread(), warning(), turn()]);
        blocked(vec![thread(), warning(), json!({"type":"turn.completed"})]);
        blocked(vec![
            thread(),
            warning(),
            json!({"type":"turn.started","error":true}),
        ]);
        blocked(vec![thread(), json!({"type":"other"}), warning(), turn()]);
        blocked(vec![turn(), thread(), warning(), turn()]);
        for invalid in ["bad", "00000000-0000-0000-0000-000000000000"] {
            blocked(vec![
                json!({"type":"thread.started","thread_id":invalid}),
                warning(),
                turn(),
            ]);
        }
        for model in [
            "",
            "a\nb",
            "a\rb",
            "a`b",
            "a b",
            "../a",
            "a@b",
            "a\u{2028}b",
            &"a".repeat(65),
        ] {
            blocked(vec![thread(), notice(model), turn()]);
        }
        for (pointer, replacement) in [
            ("/type", json!("item.started")),
            ("/item/id", json!("item_0\n")),
            ("/item/message", json!("Configuration warning")),
            (
                "/item/message",
                json!(format!(
                    "{}\nfailed",
                    warning()["item"]["message"].as_str().unwrap()
                )),
            ),
        ] {
            let mut bad = warning();
            *bad.pointer_mut(pointer).unwrap() = replacement;
            blocked(vec![thread(), bad, turn()]);
        }
        let mut bad = warning();
        bad["item"]["extra"] = json!(true);
        blocked(vec![thread(), bad, turn()]);
    }

    #[test]
    fn only_a_real_check_command_counts() {
        for command in [
            "cargo test -p client",
            "python3 -m pytest -q",
            "/bin/zsh -lc 'npm test'",
            "npx vitest run",
        ] {
            assert!(check_command(command).is_some(), "{command}");
        }
        for command in [
            "echo cargo test",
            "cargo test || true",
            "cargo test --no-run",
            "pytest --collect-only",
            "npm test; exit 0",
            "python -c 'print(1)'",
            "git status",
        ] {
            assert!(check_command(command).is_none(), "{command}");
        }
    }

    #[test]
    fn reports_need_current_checks_and_matching_reruns() {
        let mut evidence = Evidence::default();
        let check = |command: &str, code: i32| json!({"type":"item.completed","item":{"type":"command_execution","command":command,"status":"completed","exit_code":code}});
        let report = || json!({"type":"item.completed","item":{"type":"agent_message","text":format!("I checked the change.\n{MARKER}")}});
        evidence.observe(Agent::Codex, &mut check("cargo test", 1));
        evidence.begin_review();
        evidence.observe(Agent::Codex, &mut check("cargo check", 0));
        evidence.observe(Agent::Codex, &mut report());
        assert!(!evidence.passed());
        evidence.observe(Agent::Codex, &mut check("cargo test", 0));
        assert!(!evidence.passed());
        evidence.observe(Agent::Codex, &mut report());
        assert!(evidence.passed());
        evidence.observe(
            Agent::Codex,
            &mut json!({"type":"item.completed","item":{"type":"file_change"}}),
        );
        evidence.observe(Agent::Codex, &mut report());
        assert!(!evidence.passed());
    }
}
