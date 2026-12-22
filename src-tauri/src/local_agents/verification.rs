//! An agent's completion and a passing test result are separate claims.
//! Only a completed check observed during the requested review, followed by
//! the agent's explicit report, can produce a "reported pass" badge.
use super::Agent;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

pub(super) const MARKER: &str = "KEEBYE_CHECKS_PASSED";
pub(super) const REPAIR_MARKER: &str = "KEEBYE_CHECKS_REPAIRABLE";

#[derive(Default, Debug, Eq, PartialEq)]
enum Report {
    #[default]
    None,
    Passed,
    Repairable,
}

impl Report {
    // Accept one exact final status line after a human-readable explanation.
    // Even a valid report is never sufficient without the observed check.
    fn extract(text: &mut Value) -> Self {
        let answer = text.as_str().unwrap_or("").trim_end();
        let mut body = answer;
        let mut result = Self::None;
        while let Some(last) = body.lines().next_back() {
            let status = match last {
                MARKER => Self::Passed,
                REPAIR_MARKER => Self::Repairable,
                _ => break,
            };
            result = if body.len() == answer.len() {
                status
            } else {
                Self::None
            };
            body = body[..body.len() - last.len()].trim_end();
        }
        if body.len() < answer.len() {
            if body.is_empty()
                || body
                    .lines()
                    .any(|line| matches!(line.trim(), MARKER | REPAIR_MARKER))
            {
                result = Self::None;
            }
            *text = Value::String(body.to_string());
        }
        result
    }
}

/// Most words after a question that is still open: a remark on its options, a
/// sign-off. The options themselves, in a list, do not count.
const REMARKS: usize = 100;

/// Pause when an agent stops to ask, even with options or a sign-off after it.
/// What it quotes or shows as code is what the work is about, and a question
/// further up in a finished report is not waiting for anyone.
pub(super) fn asks_for_input(text: &str) -> bool {
    let mut words: Vec<Word> = Vec::new();
    let mut listed = false;
    let own = own_words(text);
    let end = own.trim_end().trim_end_matches('*');
    for line in own.lines() {
        let (item, blank) = (marks_list(line), line.trim().is_empty());
        if item || blank {
            words.push(Word::new("", true));
        }
        // An indented line still belongs to the item above it.
        listed = item || listed && (blank || line.starts_with(char::is_whitespace));
        let answered =
            own_question(line).filter(|title| !item && !end.ends_with(title.trim_end_matches('*')));
        let line = match answered {
            Some(title) => line.replacen(title, &title.replace('?', ""), 1),
            None => line.to_string(),
        };
        words.extend(line.split_whitespace().map(|word| Word::new(word, listed)));
    }
    let mut after = 0;
    (0..words.len())
        .rev()
        .take_while(|&i| {
            after += usize::from(!words[i].listed);
            after <= REMARKS
        })
        .any(|i| asks(&words, i))
}

/// `text` with "…" in place of its code and of each thing it quotes.
fn own_words(text: &str) -> String {
    let parts: Vec<&str> = text.split("```").collect();
    let mut own = String::new();
    for (n, part) in parts.iter().enumerate() {
        // The last part is never code: nothing closes it.
        if n % 2 == 1 && n + 1 < parts.len() {
            own.push('…');
            continue;
        }
        for line in part.split_inclusive('\n') {
            let mut rest = line;
            while let Some((start, end)) = quotation(rest) {
                own.push_str(&rest[..start]);
                own.push('…');
                rest = &rest[end..];
            }
            own.push_str(rest);
        }
    }
    own
}

/// The first quotation or inline code in `line`, of ordinary length.
fn quotation(line: &str) -> Option<(usize, usize)> {
    // Beside a letter, these are an apostrophe or an inch mark.
    let apostrophe = |mark: char, beside: Option<char>| {
        matches!(mark, '"' | '\'' | '’') && beside.is_some_and(char::is_alphanumeric)
    };
    line.char_indices().find_map(|(start, open)| {
        let close: &[char] = match open {
            '`' | '"' | '\'' => &[open],
            '‘' => &['’'],
            '“' | '„' => &['”', '“'],
            '«' => &['»'],
            _ => return None,
        };
        if apostrophe(open, line[..start].chars().next_back()) {
            return None;
        }
        let inner = start + open.len_utf8();
        line[inner..]
            .char_indices()
            .take(500)
            .filter(|(_, mark)| close.contains(mark))
            .map(|(at, mark)| (inner + at + mark.len_utf8(), mark))
            .find(|&(end, mark)| !apostrophe(mark, line[end..].chars().next()))
            .map(|(end, _)| (start, end))
    })
}

/// "-", "2.", "b)" or a table row.
fn marks_list(line: &str) -> bool {
    let first = line.split_whitespace().next().unwrap_or_default();
    let number = first.trim_matches(['*', '_', '(']).strip_suffix(['.', ')']);
    first.starts_with('|')
        || matches!(first, "-" | "*" | "+" | "•" | "–")
        || number.is_some_and(|n| n.len() == 1 || n.parse::<u16>().is_ok())
}

/// A heading, or bold words at the start of a line, with a question that the
/// report answers right after it, like "What changed?" or "Why did it fail?":
/// it asks about what has happened. Any other question waits for the user, as
/// does "What did you mean?".
fn own_question(line: &str) -> Option<&str> {
    let line = line.trim_start();
    let title = match line.strip_prefix("**") {
        Some(bold) => bold.split_once("**")?.0,
        None => line.strip_prefix('#')?,
    };
    let lower = title.to_lowercase();
    let mut words = lower.split(|c: char| !c.is_alphanumeric());
    let first = words.find(|word| word.starts_with(char::is_alphabetic));
    (matches!(first?, "what" | "why" | "how" | "when" | "where")
        && words.clone().all(|word| word != "you")
        && words.any(|word| matches!(word, "changed" | "did" | "was" | "were")))
    .then_some(title)
}

/// One word of a message, or an empty one where a paragraph or an item starts.
struct Word {
    /// As written. A provider can emphasize any part of a request.
    text: String,
    /// In lower case, without punctuation.
    plain: String,
    listed: bool,
}

impl Word {
    fn new(word: &str, listed: bool) -> Self {
        let text = word.replace(['*', '_', '~'], "");
        let plain = text
            .trim_matches(|c: char| !c.is_alphanumeric())
            .to_lowercase()
            .replace('’', "'");
        Self {
            text,
            plain,
            listed,
        }
    }
}

/// Whether the word at `i` ends a question or starts a request.
fn asks(words: &[Word], i: usize) -> bool {
    let word = words[i]
        .text
        .trim_end_matches([')', ']', '"', '\'', '”', '»']);
    if word.contains(['？', '؟']) {
        return true;
    }
    if word.ends_with('?') {
        // "a ? b : c" is code.
        let next = words.get(i + 1).map_or("", |next| &next.text);
        return word.len() > 1 || !next.starts_with(char::is_lowercase);
    }
    let here: Vec<&str> = words[i..]
        .iter()
        .take(4)
        .map(|w| w.plain.as_str())
        .collect();
    let here = here.join(" ");
    let says = |phrases: &[&str]| phrases.iter().any(|phrase| here.starts_with(phrase));
    let before = |skip: &[&str]| {
        let mut earlier = words[..i].iter().rev().map(|w| w.plain.as_str());
        earlier
            .find(|word| !skip.contains(word))
            .unwrap_or_default()
    };
    if says(REQUESTS) {
        // "Set the label to: Please select a file" repeats what a screen says.
        return !word.starts_with(['L', 'P', 'T', 'W'])
            || !matches!(
                before(&[]),
                "to" | "as" | "says" | "reads" | "shows" | "message" | "label" | "text"
            );
    }
    // Users can need approval too, and a queue can be blocked.
    says(OWN_NEEDS)
        && (matches!(
            before(&["am", "also", "currently", "now", "still", "will", "would"]),
            "" | "i" | "i'll" | "i'd" | "i'm" | "we" | "we're"
        ) || words[i - 1].text.ends_with(['.', '!', '?', ':'])
            // "If you agree, reply with yes"
            || word == "reply" && words[i - 1].text.ends_with(','))
}

const REQUESTS: &[&str] = &[
    "please confirm",
    "please authorize",
    "please grant",
    "please provide",
    "please allow",
    "please select",
    "please respond",
    "please reply with",
    "please tell me",
    "please specify",
    "please advise",
    "please choose",
    "please approve",
    "please clarify",
    // Not "let me know if": a finished report signs off with it.
    "let me know which",
    "let me know how",
    "let me know what",
    "let me know when",
    "let me know where",
    "let me know whether",
    "let me know once",
    "let me know your",
    "tell me which",
    "i need to know",
    "once you approve",
    "once you confirm",
    "need you to approve",
    "need you to confirm",
    "need your input",
    "need your approval",
    "need your permission",
    "need your confirmation",
    "waiting for your",
    "awaiting your",
    "blocked until you",
    "i'm blocked",
    "i am blocked",
    "i cannot continue",
    "i can't continue",
    "i cannot proceed",
    "i can't proceed",
    "am nevoie de confirmarea",
    "am nevoie de acordul",
    "nu pot continua",
    "aștept confirmarea",
    "bitte bestätige",
];

/// Requests only when the agent speaks of itself, or at the start of a
/// sentence: two routes can reply with JSON.
const OWN_NEEDS: &[&str] = &[
    "reply with",
    "need permission",
    "need approval",
    "need confirmation",
    "blocked until",
];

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
    /// first turn. Only failures observed in this review can justify a retry.
    /// Keep a single bounded key per check. Never retain its output.
    failures: HashMap<String, bool>,
    reviewing: bool,
    pending_commands: HashMap<String, Option<String>>,
    completed_commands: HashSet<String>,
    paired_commands: bool,
    prelude: Prelude,
    passed: bool,
    report: Report,
    pub incomplete: bool,
    pub blocked: bool,
}

impl Evidence {
    pub(super) fn ready(&self) -> bool {
        !self.incomplete
            && !self.blocked
            && self.pending_commands.is_empty()
            && !matches!(self.prelude, Prelude::AwaitingTurn)
    }

    pub(super) fn repair_requested(&self) -> bool {
        self.report == Report::Repairable && self.retryable_failure()
    }

    pub(super) fn retryable_failure(&self) -> bool {
        self.reviewing && self.ready() && self.failures.values().any(|&current| current)
    }

    // Some clients emit only completions. Once paired events begin, a
    // different command's completion must never settle a pending start.
    fn track_command(&mut self, item: &Value, check: Option<&str>, started: bool) {
        let id = match &item["id"] {
            Value::Null => "",
            Value::String(id) if !id.is_empty() && id.len() <= 128 => id,
            _ => {
                self.incomplete = true;
                return;
            }
        };
        // Some CLI versions send only completions. Never let a replayed event
        // overwrite a failure, even without a paired item.started event.
        if !id.is_empty()
            && (self.completed_commands.contains(id)
                || (!started && self.completed_commands.len() >= 512))
        {
            self.incomplete = true;
            return;
        }
        if !started && !id.is_empty() {
            self.completed_commands.insert(id.to_owned());
        }
        if started {
            self.paired_commands |= !id.is_empty();
            if self.pending_commands.len() >= 32
                || self
                    .pending_commands
                    .insert(id.to_owned(), check.map(str::to_owned))
                    .is_some()
            {
                self.incomplete = true;
            }
        } else if let Some(expected) = self.pending_commands.remove(id) {
            self.incomplete |= expected.as_deref() != check;
        } else if self.paired_commands || !self.pending_commands.is_empty() {
            self.incomplete = true;
        }
    }

    fn expire_retries(&mut self) {
        for current in self.failures.values_mut() {
            *current = false;
        }
    }

    pub fn begin_review(&mut self) {
        self.expire_retries();
        self.reviewing = true;
        self.incomplete |= !self.pending_commands.is_empty();
        self.pending_commands.clear();
        self.completed_commands.clear();
        self.paired_commands = false;
        self.blocked |= matches!(self.prelude, Prelude::AwaitingTurn);
        self.prelude = Prelude::Start;
        self.passed = false;
        self.report = Report::None;
    }

    pub fn passed(&self) -> bool {
        self.passed && self.report == Report::Passed && self.ready() && self.failures.is_empty()
    }

    pub fn observe(&mut self, agent: Agent, value: &mut Value) {
        if agent == Agent::Claude {
            self.expire_retries();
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
                self.report = value
                    .pointer_mut("/item/text")
                    .map(Report::extract)
                    .unwrap_or_default();
            }
            Some("file_change" | "mcp_tool_call") => {
                self.passed = false;
                self.report = Report::None;
                self.expire_retries();
            }
            Some("request_user_input" | "user_input_request" | "error") => self.blocked = true,
            Some("command_execution") => {
                // An unrecognized command might itself modify the worktree.
                self.passed = false;
                self.report = Report::None;
                let command = item["command"].as_str().and_then(check_command);
                if value["type"] == "item.started" || done {
                    self.track_command(item, command.map(|check| check.command), !done);
                }
                let Some(Check { command, suite }) = command else {
                    self.expire_retries();
                    return;
                };
                if !done {
                    return;
                }
                let output = normalized_output(item);
                let summary = test_summary(&output);
                if item["status"] == "completed"
                    && item["exit_code"].as_i64() == Some(0)
                    && !summary.failed
                    && item["error"].is_null()
                    && (summary.passed || (!suite && !summary.empty))
                {
                    self.failures.remove(command);
                    self.passed = true;
                } else if self.failures.len() < 32 || self.failures.contains_key(command) {
                    let current = self.reviewing && retryable_result(item, &output, &summary);
                    if !current {
                        self.expire_retries();
                    }
                    self.failures.insert(command.to_string(), current);
                } else {
                    self.incomplete = true;
                }
            }
            _ => {}
        }
    }
}

/// A shell exit or an agent's assertion alone cannot justify another edit.
/// Require a failing check with usable diagnostics and no execution blocker.
fn retryable_result(item: &Value, output: &str, summary: &TestSummary) -> bool {
    if !matches!(item["status"].as_str(), Some("failed" | "completed"))
        || !matches!(item["exit_code"].as_i64(), Some(1..=125))
        || !item["error"].is_null()
        || (summary.empty && !summary.passed && !summary.failed)
    {
        return false;
    }
    let mut diagnostic = summary.failed;
    for line in output.lines().map(str::trim) {
        // Node includes a cancellation count even for ordinary failures.
        if matches!(line, "# cancelled 0" | "ℹ cancelled 0") {
            continue;
        }
        if [
            "permission",
            "not permitted",
            "access denied",
            "access is denied",
            "not authorized",
            "not allowed",
            "eacces",
            "eperm",
            "enoent",
            "enospc",
            "econnrefused",
            "econnreset",
            "econnaborted",
            "enotfound",
            "eai_again",
            "enetunreach",
            "ehostunreach",
            "etimedout",
            "emfile",
            "enfile",
            "enomem",
            "erofs",
            "network is unreachable",
            "name resolution",
            "name or service not known",
            "could not connect",
            "no connection could be made",
            "connection reset",
            "no route to host",
            "too many open files",
            "cannot allocate memory",
            "memory allocation failed",
            "resource temporarily unavailable",
            "no space left",
            "disk full",
            "disk quota",
            "out of memory",
            "read-only file system",
            "connection refused",
            "could not resolve",
            "failed to download",
            "failed to fetch",
            "cannot find module",
            "cannot find package",
            "module_not_found",
            "can't find crate",
            "requires authentication",
            "not found",
            "could not find",
            "not recognized",
            "no such file",
            "not installed",
            "no module named",
            "unavailable",
            "not available",
            "missing script",
            "interrupt",
            "cancelled",
            "canceled",
            "killed",
            "terminated",
            "timed out",
            "aborted",
            "sigterm",
            "sigint",
            "sigkill",
        ]
        .iter()
        .any(|message| line.contains(message))
        {
            return false;
        }
        diagnostic |= line.starts_with("assertionerror")
            || line.starts_with("error[e")
            || line.contains("error ts");
    }
    diagnostic
}

/// Keep quiet lint/type checks eligible. For test runners a positive count
/// can coexist with empty workspace targets, but a failure always wins.
#[derive(Default)]
struct TestSummary {
    passed: bool,
    empty: bool,
    failed: bool,
}

fn test_summary(output: &str) -> TestSummary {
    let mut result = TestSummary::default();
    let mut unittest = None;
    let mut empty_plans = 0;
    for raw in output.lines() {
        let line = raw.trim_matches(|c: char| c.is_whitespace() || c == '=');
        if [
            "running 0 tests",
            "0 tests collected",
            "collected 0 items",
            "no tests ran",
            "no tests found",
            "no test files found",
            "no tests to run",
        ]
        .iter()
        .any(|prefix| line.starts_with(prefix))
            || line.ends_with("[no test files]")
            || line.ends_with("[no tests to run]")
        {
            result.empty = true;
            continue;
        }
        // unittest includes skipped cases in "Ran N tests".
        if let Some(count) = line
            .strip_prefix("ran ")
            .and_then(|s| s.split_once(' '))
            .filter(|(_, s)| s.starts_with("test"))
            .and_then(|(n, _)| n.parse::<u32>().ok())
        {
            unittest = Some(count);
            result.empty |= count == 0;
        }
        if line == "ok" || line.starts_with("ok (") {
            if let Some(total) = unittest.take() {
                let skipped = line
                    .split_once("skipped=")
                    .and_then(|(_, s)| s.split([',', ')']).next()?.parse().ok())
                    .unwrap_or(0);
                result.empty |= total <= skipped;
                result.passed |= total > skipped;
            }
        }
        result.passed |= (line.starts_with("test ") && line.ends_with(" ... ok"))
            || line.split_once('\t').is_some_and(|(status, _)| {
                status.trim_end() == "ok" && !line.ends_with("(cached)")
            });
        result.failed |= (line.starts_with("failed (") && unittest.is_some_and(|n| n > 0))
            || line.starts_with("test result: failed");
        // Node can report a passing file wrapper for each empty TAP plan
        // when --test-name-pattern filters out every test in that file.
        if line == "1..0" {
            empty_plans += 1;
            result.empty = true;
        }
        if let Some((kind, n)) = line
            .strip_prefix("# ")
            .or_else(|| line.strip_prefix("ℹ "))
            .and_then(|s| s.split_once(' '))
            .and_then(|(k, s)| Some((k, s.trim().parse::<u32>().ok()?)))
        {
            match kind {
                "tests" if n == 0 => result.empty = true,
                "pass" => {
                    result.passed |= n > empty_plans;
                    result.empty |= n == 0;
                    empty_plans = 0;
                }
                "fail" if n > 0 => result.failed = true,
                _ => {}
            }
            continue;
        }
        // Cargo, Vitest, Jest and pytest all end with count/label pairs.
        let counts = line
            .strip_prefix("test result: ok.")
            .or_else(|| line.strip_prefix("tests:"))
            .or_else(|| line.strip_prefix("tests "))
            .unwrap_or(line);
        let mut words = counts
            .split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | '|'))
            .filter(|s| !s.is_empty());
        while let Some(n) = words.next().and_then(|s| s.parse::<u32>().ok()) {
            match words.next() {
                Some("passed") if n > 0 => result.passed = true,
                Some("failed" | "error" | "errors") if n > 0 => result.failed = true,
                Some(
                    "passed" | "skipped" | "ignored" | "deselected" | "todo" | "xfailed" | "total",
                ) => result.empty = true,
                Some("failed" | "error" | "errors") => {}
                _ => break,
            }
        }
    }
    result
}

fn normalized_output(item: &Value) -> String {
    let mut text = item["aggregated_output"]
        .as_str()
        .unwrap_or_default()
        .to_ascii_lowercase();
    // Coloured terminals may wrap individual words or counts in ANSI codes.
    if text.contains("\x1b[") {
        let mut escape = false;
        text.retain(|c| {
            escape |= c == '\x1b';
            let keep = !escape;
            escape &= !c.is_ascii_alphabetic();
            keep
        });
    }
    text
}

/// A conservative recognizer, never a command builder. Accept common test
/// drivers and simple CLI shell wrappers. Compound or ambiguous commands
/// remain unverified even when they exited successfully.
#[derive(Copy, Clone)]
struct Check<'a> {
    command: &'a str,
    suite: bool,
}

fn check_command(raw: &str) -> Option<Check<'_>> {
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
            inner
                .strip_prefix('\'')
                .and_then(|s| s.strip_suffix('\''))
                .or_else(|| inner.strip_prefix('"')?.strip_suffix('"'))?
        }
        _ => raw,
    };
    let args: Vec<_> = command.split_whitespace().collect();
    let tool = *args.first()?;
    let script_check = matches!(
        args.as_slice(),
        ["npm" | "pnpm" | "yarn" | "bun", "lint" | "typecheck", ..]
            | [
                "npm" | "pnpm" | "yarn" | "bun",
                "run",
                "lint" | "typecheck",
                ..
            ]
    );
    if args.iter().any(|arg| {
        let value = arg.trim_matches(['\'', '"']);
        let flag = value.split('=').next().unwrap_or(value);
        // These scripts can legitimately pass in silence. Refuse invocations
        // which print configuration, list files or ask for a tool version.
        if script_check
            && matches!(
                flag.to_ascii_lowercase().as_str(),
                "-v" | "--print-config"
                    | "--inspect-config"
                    | "--showconfig"
                    | "--listfilesonly"
                    | "--init"
                    | "--all"
                    | "--env-info"
            )
        {
            return true;
        }
        matches!(
            flag,
            "--help"
                | "-h"
                | "--version"
                | "-V"
                | "--no-run"
                | "--collect-only"
                | "--collectonly"
                | "--co"
                | "--list"
                | "--list-tests"
                | "--listTests"
                | "--dry-run"
                | "--dryrun"
                | "--if-present"
                | "--just-print"
                | "--recon"
                | "--what-if"
                | "-DskipTests"
                | "-Dmaven.test.skip"
                | "--exclude-task"
        ) || (matches!(tool, "make" | "go") && flag == "-n")
            || (tool == "go" && matches!(flag, "-list" | "-c"))
            || (matches!(tool, "gradle" | "./gradlew" | "mvn")
                && matches!(flag, "-x" | "-v" | "-m"))
    }) {
        return None;
    }
    if matches!(
        args.as_slice(),
        ["vitest", "list", ..] | ["npx", "vitest", "list", ..]
    ) {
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
    // A type checker or lint script may legitimately produce no output.
    // Test runners need a positive result, even if they exit successfully.
    let suite = !(script_check || matches!(args.as_slice(), ["cargo", "check" | "clippy", ..]));
    recognized.then_some(Check { command, suite })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn permission_requests_and_questions_with_signoffs_wait_for_the_user() {
        for text in [
            "I need your confirmation before I can continue.",
            "I need permission to update the fixture.",
            "Please **confirm** before I edit the project.",
            "I need **your approval** to change this file.",
            "Please\nconfirm before I continue.",
            "I need\u{a0}__your__\tpermission to edit.",
            "Please **con**firm before editing.",
            "I’m waiting for\nyour approval.",
            "I need *your permission* for this step.",
            "Please confirm.\n\nThank you.",
            "Which setting should I use? Let me know.",
            "Please choose one of the two files.",
            "I cannot continue because credentials are missing.",
            "Am nevoie de confirmarea ta pentru a continua.",
            "I’m blocked until you choose.",
            "The tests failed. Please approve this change.",
            "会继续吗？请选择。",
            "Voulez-vous continuer ?",
            "I still need approval for the migration.",
            "Tests pass.\n- Need permission to push the branch.",
            "Blocked until the signing key is here.",
            "The release is blocked until you approve it.",
            "**Decision needed**\nPlease confirm the label.",
            "Action needed: Please provide the API key.",
            "The policy says I cannot continue without approval.",
            "Should the title be \"Delete this project?\" or \"Remove project\"?",
            "Do you want the users' table or the teams' table?",
            "**Should I drop the old table?** That signs everyone out.",
            "Before I start:\n1. **Which database?** Both are configured.\n2. **Which port?** 5432 is taken.",
            "Which one do you want?\n\n1. Keep both tables.\n2. Drop the old one, which signs everyone out.\n\nI would keep both for one release.",
            &format!("Which one do you want?\n\n{}", "- One more option.\n".repeat(60)),
            "```npm test``` passes.\n\nShould I continue?",
            "```\nnpm test\n\nShould I continue?",
            // Without a question mark.
            "I found two ways.\n\n1. Refresh early.\n2. Retry once.\n\nLet me know which one you prefer and I'll implement it.",
            "The limit is set in three places. Let me know how you'd like to proceed.",
            "Please let me know whether the old helper can go.",
            "Both ways keep the old table. Please let me know your choice.",
            "The staging key is missing. Let me know once you have added it.",
            "The project configures two databases. Tell me which one to use and I'll write the migration.",
            "Please tell me which of the two files is the right one.",
            "Please specify the folder you want me to clean up.",
            "Please advise on how to handle the duplicates.",
            "I have not changed anything yet. Reply with 1 or 2 and I'll make the change.",
            "Both ways keep the old table. If you agree, reply with yes and I'll go on.",
            "Once you approve, I'll start with step 1.",
            "I'll delete the table once you confirm.",
            "I need to know which of the two login screens you mean.",
            "Aștept confirmarea ta înainte să șterg fișierele.",
            "Bitte bestätige, dass ich die alte Tabelle löschen soll.",
            // Headings that offer a choice or turn to the user, and one that
            // nothing answers.
            "### Which one do you prefer?\n\n1. Keep both tables.\n2. Drop the old one.",
            "### Ce variantă preferi?\n\n1. Păstrez ambele tabele.\n2. O șterg pe cea veche.",
            "**Which database?**\nBoth are configured, and 5432 is taken.",
            "**What should happen to the old table?** Nothing reads it.",
            "## What changed?\n\nNothing yet.\n\n## **What now?**",
            "I stopped before changing anything.\n\n**What is the right API URL?** The config names two: staging.example.com and api.example.com.",
            "### Where does the new file belong?\n\nBoth folders hold parsers.",
            "**How many retries are allowed?**\nThe docs say three, the code says five.",
            "**What did you mean by the old folder?** There are two of them.",
            "## Which tests were you thinking of?\n\nBoth suites cover it.",
        ] {
            assert!(asks_for_input(text), "{text}");
        }
        for text in [
            "Checks passed.",
            "I removed the permission request. Done.",
            "Updated the route /check?name=joe and verified it.",
            "The previously blocked test passed.",
        ] {
            assert!(!asks_for_input(text), "{text}");
        }
    }

    #[test]
    fn a_report_that_only_mentions_a_question_is_finished() {
        let answered = "The refresh now runs a minute before the token expires. ".repeat(12);
        for text in [
            "Changed the dialog title to \"Delete this project?\" and updated its test.",
            "The dialog now asks “Delete this project? You can’t undo this.” before removing it.",
            "Added the prompt 'Don't you want to save?' to the editor.",
            "标题改为“删除此项目？”，并更新了测试。",
            "The settings page returns 403 because editors need permission to publish. I documented that.",
            "Set the empty field message to: Please provide a valid email address.",
            "The card now shows Waiting for your answer.",
            "The upload queue is blocked until the worker drains it, so I raised the worker count.",
            "Used a ternary: const label = count > 1 ? many : one. Tests pass.",
            "Made the field optional with `name?` and documented it.",
            "Added the check.\n\n```sh\nread -p \"Continue?\" answer\necho Which one?\n```\n\nTests pass.",
            &format!("Why did it fail? The token had expired.\n\n{answered}"),
            "The button says Save now. Let me know if you want me to change anything else.",
            "The rename is complete. Please let me know if you have any questions.",
            "## What was wrong?\n\nThe token had expired.\n\n## What changed?\n\nThe refresh now runs earlier.",
            "### What changed?\n- The refresh runs earlier.\n- A test covers it.",
            "**What changed?**\nThe refresh now runs earlier.",
            "**Why did it fail?** The token had expired. All tests pass now.",
            "If something looks off, please let me know.",
            "Both routes reply with JSON now.",
            "The hint below the field now reads: Let me know what you are looking for.",
        ] {
            assert!(!asks_for_input(text), "{text}");
        }
    }

    #[test]
    fn command_ids_may_repeat_in_a_new_turn_but_not_in_a_replayed_completion() {
        let with_id = |id: &str, output: &str, code: i32| {
            let mut item = check("pytest", output, code);
            item["item"]["id"] = json!(id);
            item
        };
        for new_turn in [false, true] {
            let mut evidence = Evidence::default();
            evidence.begin_review();
            evidence.observe(Agent::Codex, &mut with_id("cmd", "1 failed", 1));
            if new_turn {
                evidence.begin_review();
            }
            evidence.observe(Agent::Codex, &mut with_id("cmd", "1 passed", 0));
            evidence.observe(Agent::Codex, &mut report());
            assert_eq!(evidence.passed(), new_turn);
        }
        let mut evidence = Evidence::default();
        evidence.begin_review();
        evidence.observe(Agent::Codex, &mut with_id("cmd", "1 passed", 0));
        evidence.observe(Agent::Codex, &mut with_id("cmd", "1 failed", 1));
        assert!(!evidence.retryable_failure());
    }

    #[test]
    fn only_a_matching_completion_closes_a_pending_command() {
        let start = |id: &str| {
            let mut item = check("pytest", "", 0);
            item["type"] = json!("item.started");
            item["item"]["id"] = json!(id);
            item
        };
        let end = |id: &str, command: &str| {
            let mut item = check(command, "1 failed", 1);
            item["item"]["id"] = json!(id);
            item
        };
        for mut wrong in [
            end("item_1", "pytest"),
            end("item_0", "cargo test"),
            check("pytest", "1 failed", 1),
        ] {
            let mut evidence = Evidence::default();
            evidence.begin_review();
            evidence.observe(Agent::Codex, &mut start("item_0"));
            evidence.observe(Agent::Codex, &mut wrong);
            assert!(!evidence.retryable_failure());
            evidence.begin_review();
            evidence.observe(Agent::Codex, &mut check("pytest", "1 passed", 0));
            evidence.observe(Agent::Codex, &mut report());
            assert!(!evidence.passed());
        }

        let mut evidence = Evidence::default();
        evidence.begin_review();
        evidence.observe(Agent::Codex, &mut start("item_0"));
        evidence.observe(Agent::Codex, &mut start("item_1"));
        evidence.observe(Agent::Codex, &mut end("item_1", "pytest"));
        assert!(!evidence.retryable_failure());
        evidence.observe(Agent::Codex, &mut end("item_0", "pytest"));
        assert!(evidence.retryable_failure());
    }

    #[test]
    fn version_dry_and_skipped_checks_are_never_passes_or_fixes() {
        for command in [
            "pytest -V",
            "make test -n",
            "npm run lint -- -v",
            "yarn lint -- --print-config 'src/main.ts'",
            "pnpm run lint -- '--print-config=src/main.ts'",
            "bun run lint -- --inspect-config",
            "npm run typecheck -- --showConfig",
            "npm run typecheck -- --listFilesOnly",
            "pnpm typecheck -- --listfilesonly=true",
            "yarn typecheck -v",
            "pnpm run typecheck -- --init",
            "make test --just-print",
            "mvn test -DskipTests",
            "mvn test '-Dmaven.test.skip=true'",
            "gradle test --dry-run",
            "./gradlew test -x test",
            "npm test --if-present",
            "go test -list .",
            "go test -c",
            "cargo test -- --list",
        ] {
            assert!(check_command(command).is_none(), "{command}");
        }
        for (command, output) in [
            ("pytest", ""),
            (
                "gradle test",
                "> Task :test NO-SOURCE\nBUILD SUCCESSFUL in 1s",
            ),
            (
                "./gradlew test",
                "> Task :test UP-TO-DATE\nBUILD SUCCESSFUL",
            ),
            (
                "mvn test",
                "[INFO] Tests are skipped.\n[INFO] BUILD SUCCESS",
            ),
            ("npm test", "test output"),
            ("go test ./...", "ok   \tpackage\t(cached)"),
        ] {
            let mut evidence = Evidence::default();
            evidence.observe(Agent::Codex, &mut check(command, "1 failed", 1));
            evidence.begin_review();
            evidence.observe(Agent::Codex, &mut check(command, output, 0));
            evidence.observe(Agent::Codex, &mut report());
            assert!(!evidence.passed(), "{command}");
            assert!(!evidence.retryable_failure(), "{command}");
        }
    }

    #[test]
    fn environmental_failures_never_authorize_another_edit() {
        for (command, output) in [
            (
                "cargo test",
                "error: could not compile app (lib) due to 1 previous error",
            ),
            (
                "cargo test",
                "error: No space left on device (os error 28)\nerror: could not compile app",
            ),
            (
                "node --test",
                "Cannot find module 'ts-node/register'\nMODULE_NOT_FOUND\n# fail 1",
            ),
            (
                "npm test",
                "Error: cannot find package '@app/tool'\n1 failed",
            ),
            ("pytest", "1 failed\nConnection refused"),
            ("cargo test", "error[E0463]: Can't find crate for test"),
            ("pytest", "disk full\n1 failed"),
            ("npm test", "1 failed\nError: ENOSPC"),
            (
                "node --test",
                "Error: connect ECONNREFUSED 127.0.0.1:5432\n# tests 1\n# fail 1\n# cancelled 0",
            ),
            (
                "pytest",
                "OSError: [Errno 24] Too many open files\n1 failed",
            ),
            ("pytest", "Cannot allocate memory\n1 failed"),
            ("pytest", "Temporary failure in name resolution\n1 failed"),
            (
                "npm run typecheck",
                "error TS2688: EMFILE: too many open files",
            ),
            (
                "node --test",
                "Error: getaddrinfo ENOTFOUND registry.npmjs.org\n# fail 1",
            ),
            (
                "pytest",
                "1 failed\nOSError: [WinError 10061] No connection could be made",
            ),
            ("cargo test", "error[E0554]: Network is unreachable"),
            ("npm test", "1 failed\ngetaddrinfo EAI_AGAIN"),
        ] {
            let mut evidence = Evidence::default();
            evidence.begin_review();
            evidence.observe(Agent::Codex, &mut check(command, output, 1));
            assert!(!evidence.retryable_failure(), "{command} {output}");
        }
    }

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
            "pytest --co",
            "cargo test '--no-run'",
            "npx vitest list",
            "sh -c cargo test",
            "bash -lc 'npm test' extra",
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
        let check = |command: &str, code: i32| {
            json!({"type":"item.completed","item":{"type":"command_execution","command":command,"status":"completed","exit_code":code,
            "aggregated_output": if code == 0 { "1 passed" } else { "1 failed" }}})
        };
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

    fn check(command: &str, output: &str, code: i32) -> Value {
        json!({"type":"item.completed","item":{"type":"command_execution","command":command,
            "status":"completed","exit_code":code,"aggregated_output":output}})
    }

    fn report() -> Value {
        json!({"type":"item.completed","item":{"type":"agent_message","text":format!("All checks passed.\n{MARKER}")}})
    }

    #[test]
    fn repair_requires_one_fresh_explanation_and_a_matching_failure() {
        let requested = |text: &str| {
            let mut item = report();
            item["item"]["text"] = json!(text);
            item
        };
        let request = || {
            requested(&format!(
                "I can fix the assertion here.\r\n{REPAIR_MARKER}\r\n"
            ))
        };
        let mut evidence = Evidence::default();
        evidence.begin_review();
        evidence.observe(Agent::Codex, &mut request());
        assert!(!evidence.repair_requested());
        evidence.observe(Agent::Codex, &mut check("pytest", "1 failed", 1));
        assert!(!evidence.repair_requested());
        for text in [
            REPAIR_MARKER.to_string(),
            format!("Noted\n{MARKER}\n{REPAIR_MARKER}"),
            format!("Noted\n{REPAIR_MARKER}\n{REPAIR_MARKER}"),
            format!("Noted\n{REPAIR_MARKER}\nBut no."),
            format!("Noted\n{MARKER}\nActually no\n{REPAIR_MARKER}"),
        ] {
            evidence.observe(Agent::Codex, &mut requested(&text));
            assert!(!evidence.repair_requested(), "{text}");
        }
        let mut confirmed = request();
        evidence.observe(Agent::Codex, &mut confirmed);
        assert!(evidence.repair_requested());
        assert_eq!(confirmed["item"]["text"], "I can fix the assertion here.");
        assert!(!evidence.passed());
        evidence.observe(Agent::Codex, &mut requested("I am blocked."));
        assert!(!evidence.repair_requested());
        evidence.observe(Agent::Codex, &mut request());
        evidence.begin_review();
        assert!(!evidence.repair_requested());
        evidence.observe(
            Agent::Codex,
            &mut check("pytest", "1 failed\nConnection refused", 1),
        );
        evidence.observe(Agent::Codex, &mut request());
        assert!(!evidence.repair_requested());
    }

    #[test]
    fn a_success_exit_with_empty_skipped_or_failed_tests_is_not_a_pass() {
        let cases = [
            ("python3 -m unittest", "Ran 0 tests in 0.000s\n\nOK"),
            (
                "python -m unittest",
                "Ran 2 tests in 0.001s\n\nOK (skipped=2)",
            ),
            (
                "cargo test missing",
                "running 0 tests\ntest result: ok. 0 passed; 0 failed; 4 filtered out",
            ),
            (
                "cargo test",
                "running 2 tests\ntest result: ok. 0 passed; 0 failed; 2 ignored; 0 measured",
            ),
            ("npm test", "No test files found, exiting with code 0"),
            (
                "npx vitest run",
                "\x1b[2mTests\x1b[22m  \x1b[33m2 skipped\x1b[39m (2)",
            ),
            ("jest", "Tests: 2 skipped, 1 todo, 3 total"),
            ("python3 -m pytest", "===== no tests ran in 0.02s ====="),
            ("pytest -q", "1 skipped, 2 deselected in 0.01s"),
            (
                "node --test",
                "TAP version 13\n1..0\n# tests 0\n# pass 0\n# fail 0",
            ),
            (
                "node --test --test-name-pattern=missing",
                "1..0\n# Subtest: a.js\nok 1 - a.js\n1..1\n# tests 1\n# pass 1",
            ),
            ("node --test", "ℹ tests 3\nℹ pass 0\nℹ fail 0\nℹ skipped 3"),
            ("npm test", "Tests  1 failed | 2 passed (3)"),
        ];
        for (command, output) in cases {
            let mut evidence = Evidence::default();
            evidence.observe(Agent::Codex, &mut check(command, output, 0));
            evidence.observe(Agent::Codex, &mut report());
            assert!(!evidence.passed(), "{command}: {output}");
        }
    }

    #[test]
    fn passing_suites_count_alongside_empty_targets_and_skips() {
        for (command, output) in [
            ("cargo test", "running 0 tests\ntest result: ok. 0 passed; 0 failed\nrunning 1 test\ntest result: ok. 1 passed; 0 failed"),
            ("python3 -m unittest", "Ran 3 tests in 0.001s\n\nOK (skipped=2)"),
            ("pytest", "=== 1 passed, 1 skipped in 0.02s ==="),
            ("npm test", "Tests  2 passed | 1 skipped (3)"),
            ("jest", "Tests: 1 skipped, 1 passed, 2 total"),
            ("node --test", "# tests 2\n# pass 1\n# fail 0\n# skipped 1"),
            ("npm run typecheck", ""),
        ] {
            let mut evidence = Evidence::default();
            evidence.observe(Agent::Codex, &mut check(command, output, 0));
            evidence.observe(Agent::Codex, &mut report());
            assert!(evidence.passed(), "{command}: {output}");
        }
    }

    #[test]
    fn a_claim_or_skipped_rerun_cannot_clear_a_failed_check() {
        let mut evidence = Evidence::default();
        evidence.observe(Agent::Codex, &mut report());
        assert!(!evidence.passed());
        evidence.observe(Agent::Codex, &mut check("npm test", "1 failed", 1));
        evidence.begin_review();
        evidence.observe(
            Agent::Codex,
            &mut check("npm test", "Tests  1 skipped (1)", 0),
        );
        evidence.observe(Agent::Codex, &mut check("npm run lint", "", 0));
        evidence.observe(Agent::Codex, &mut report());
        assert!(!evidence.passed());
        evidence.observe(
            Agent::Codex,
            &mut check("npm test", "Tests  1 passed (1)", 0),
        );
        evidence.observe(Agent::Codex, &mut report());
        assert!(evidence.passed());
    }

    #[test]
    fn only_a_current_unresolved_failure_warrants_a_retry() {
        let mut evidence = Evidence::default();
        let failure = || check("cargo test", "test result: FAILED. 0 passed; 1 failed", 101);
        evidence.observe(Agent::Codex, &mut failure());
        assert!(!evidence.retryable_failure());
        evidence.begin_review();
        assert!(!evidence.retryable_failure());
        evidence.observe(Agent::Codex, &mut failure());
        evidence.observe(Agent::Codex, &mut check("cargo check", "", 0));
        evidence.observe(Agent::Codex, &mut report());
        assert!(evidence.retryable_failure());
        assert!(!evidence.passed());
        evidence.begin_review();
        assert!(!evidence.retryable_failure());
        evidence.observe(Agent::Codex, &mut check("cargo check", "", 0));
        evidence.observe(Agent::Codex, &mut report());
        assert!(!evidence.passed());
        let mut failed = failure();
        failed["item"]["status"] = json!("failed");
        evidence.observe(Agent::Codex, &mut failed);
        assert!(evidence.retryable_failure());
        evidence.observe(Agent::Codex, &mut check("cargo test", "1 passed", 0));
        assert!(!evidence.retryable_failure());
        evidence.observe(Agent::Codex, &mut report());
        assert!(evidence.passed());
    }

    #[test]
    fn ambiguous_or_blocked_checks_cannot_trigger_more_work() {
        let mut evidence = Evidence::default();
        evidence.begin_review();
        evidence.observe(Agent::Codex, &mut report());
        assert!(!evidence.retryable_failure());
        for (command, output, code) in [
            ("echo pytest", "1 failed", 1),
            ("pytest || false", "1 failed", 1),
            ("pytest", "1 failed", 0),
            ("pytest", "1 failed", 126),
            ("pytest", "1 failed", 127),
            ("pytest", "1 failed", -1),
            ("pytest", "", 1),
            ("pytest", "==== no tests ran ====", 5),
            ("npm test", "Tests  2 skipped (2)", 1),
            ("python -m unittest", "Ran 0 tests\nFAILED (errors=1)", 1),
            ("pytest", "Permission denied\n1 failed", 1),
            ("npm test", "spawn test ENOENT\n1 failed", 1),
            ("pytest", "KeyboardInterrupt\n1 failed", 2),
            ("npm test", "command not found\n1 failed", 1),
            ("node --test", "# fail 1\n# cancelled 1", 1),
            ("npm test", "No test files found, exiting with code 1", 1),
        ] {
            evidence.observe(Agent::Codex, &mut check(command, output, code));
            assert!(!evidence.retryable_failure(), "{command} {output}");
        }
        let failure = || check("pytest", "1 failed", 1);
        evidence.observe(Agent::Claude, &mut failure());
        assert!(!evidence.retryable_failure());
        let mut missing = failure();
        missing["item"]["command"] = Value::Null;
        evidence.observe(Agent::Codex, &mut missing);
        assert!(!evidence.retryable_failure());
        let mut interrupted = failure();
        interrupted["item"]["status"] = json!("cancelled");
        evidence.observe(Agent::Codex, &mut interrupted);
        assert!(!evidence.retryable_failure());
        let mut denied = failure();
        denied["item"]["error"] = json!({"message":"denied"});
        evidence.observe(Agent::Codex, &mut denied);
        assert!(!evidence.retryable_failure());
        evidence.observe(Agent::Codex, &mut failure());
        assert!(evidence.retryable_failure());
        evidence.observe(
            Agent::Codex,
            &mut check("sh -c 'unrecognized'", "1 failed", 1),
        );
        assert!(!evidence.retryable_failure());
        evidence.observe(Agent::Codex, &mut failure());
        evidence.incomplete = true;
        assert!(!evidence.retryable_failure());
        evidence.incomplete = false;
        evidence.blocked = true;
        assert!(!evidence.retryable_failure());
    }

    #[test]
    fn a_pending_check_or_late_edit_invalidates_a_retry_decision() {
        let mut evidence = Evidence::default();
        evidence.begin_review();
        evidence.observe(
            Agent::Codex,
            &mut check("node --test", "# pass 0\n# fail 1\n# cancelled 0", 1),
        );
        assert!(evidence.retryable_failure());
        let mut pending = check("cargo check", "", 0);
        pending["type"] = json!("item.started");
        evidence.observe(Agent::Codex, &mut pending);
        assert!(!evidence.retryable_failure());
        evidence.observe(Agent::Codex, &mut check("cargo check", "", 0));
        assert!(evidence.retryable_failure());
        evidence.observe(
            Agent::Codex,
            &mut json!({"type":"item.completed","item":{"type":"file_change"}}),
        );
        assert!(!evidence.retryable_failure());
        evidence.observe(
            Agent::Codex,
            &mut check("cargo check", "error[E0308]: mismatched types", 101),
        );
        assert!(evidence.retryable_failure());
        evidence.observe(
            Agent::Codex,
            &mut json!({"type":"item.completed","item":{"type":"mcp_tool_call"}}),
        );
        assert!(!evidence.retryable_failure());
    }
}
