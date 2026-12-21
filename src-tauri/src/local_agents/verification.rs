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

#[derive(Default)]
pub(super) struct Evidence {
    /// A failed check must be rerun successfully, even when it failed on the
    /// first turn. Cap memory for arbitrary CLI output.
    failures: HashSet<String>,
    passed: bool,
    reported: bool,
    pub incomplete: bool,
    pub blocked: bool,
}

impl Evidence {
    pub fn begin_review(&mut self) {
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
