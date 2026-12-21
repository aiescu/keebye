//! Agent programs receive the task on stdin. The command line is made of
//! fixed options, a reviewed permission level and an optional session ID.
use super::{install::Binary, Agent, Run};
use std::io::{self, BufRead, Read};
use std::process::{Command, Stdio};

const LIMIT: usize = 1024 * 1024;
const SCOPE: &str = "Work only on this task in the selected project. Respect existing changes. Do not publish, push, create a pull request, change credentials, or act on other accounts. Report what you checked and any blocker honestly.";
const EDIT: &str = "Carry the change through implementation and verification. Use the checks available to you, fix relevant failures and repeat those checks. If you cannot run a check, say which one remains.";
const READ: &str = "Review and explain only. Do not change files.";

fn editable(level: &str) -> bool {
    // Older drafts that asked for publication are limited to local edits.
    matches!(level, "edit" | "edit_pr")
}

pub(super) fn input(level: &str, task: &str) -> String {
    let instructions = if editable(level) { EDIT } else { READ };
    format!("{SCOPE}\n{instructions}\n\n{task}\n")
}

// Agents echo the session ID in their machine-readable output. Reject anything
// that could be interpreted as a CLI flag or a path.
pub(super) fn session_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id.as_bytes()[0].is_ascii_alphanumeric()
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

pub(super) fn command_for(run: &Run, binary: &Binary) -> Result<Command, String> {
    let mut cmd = binary.command();
    let edit = editable(&run.autonomy);
    if run.session.as_deref().is_some_and(|id| !session_id(id)) {
        return Err("The agent supplied an invalid session. Start a new task.".into());
    }
    match run.agent {
        Agent::Claude => {
            let tools = if edit {
                "Read,Grep,Glob,Edit,Write"
            } else {
                "Read,Grep,Glob"
            };
            cmd.args([
                "-p",
                "--input-format",
                "text",
                "--output-format",
                "stream-json",
                "--verbose",
                "--restricted",
                "--strict-mcp-config",
                "--tools",
                tools,
                "--permission-mode",
                if edit { "acceptEdits" } else { "plan" },
            ]);
            if let Some(session) = &run.session {
                cmd.args(["--resume", session]);
            }
            if let Some(dir) = std::env::var_os("KEEBYE_CLAUDE_CONFIG_DIR") {
                cmd.env("CLAUDE_CONFIG_DIR", dir);
            }
        }
        Agent::Codex => {
            cmd.args([
                "exec",
                "--json",
                "--sandbox",
                if edit { "workspace-write" } else { "read-only" },
            ]);
            if let Some(session) = &run.session {
                cmd.args(["resume", session]);
            }
            cmd.arg("-");
            if let Some(dir) = std::env::var_os("KEEBYE_CODEX_HOME") {
                cmd.env("CODEX_HOME", dir);
            }
        }
    }
    cmd.current_dir(&run.dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    Ok(cmd)
}

/// Drain even malformed or very long events. A command can produce megabytes
/// of output in one event. Ignore it without losing the next result.
pub(super) fn next_event(reader: &mut impl BufRead, scratch: &mut Vec<u8>) -> io::Result<bool> {
    loop {
        scratch.clear();
        let count = reader.take(LIMIT as u64 + 1).read_until(b'\n', scratch)?;
        if count == 0 {
            return Ok(false);
        }
        if count <= LIMIT {
            return Ok(true);
        }
        if !scratch.ends_with(b"\n") {
            reader.skip_until(b'\n')?;
        }
    }
}

/// Keep diagnostics separate from the prompt and agent transcript. The CLI
/// may echo private data to stderr. Only map a few known failures to UI copy.
pub(super) fn failure_hint(mut reader: impl Read) -> &'static str {
    let mut prefix = Vec::new();
    let _ = reader.by_ref().take(16384).read_to_end(&mut prefix);
    let _ = io::copy(&mut reader, &mut io::sink());
    let prefix = String::from_utf8_lossy(&prefix).to_ascii_lowercase();
    if prefix.contains("unknown option") || prefix.contains("unexpected argument") {
        "Update your coding agent to use this permission mode, then try again."
    } else if [
        "not logged in",
        "authentication required",
        "sign in",
        "invalid api key",
    ]
    .iter()
    .any(|needle| prefix.contains(needle))
    {
        "Sign in to your coding agent, then retry."
    } else {
        "The agent stopped before finishing. Check its installation and account."
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::test_run;
    use super::*;
    use std::io::Cursor;

    #[test]
    fn new_and_resumed_runs_never_escalate_or_leak_task_text_on_argv() {
        for agent in [Agent::Claude, Agent::Codex] {
            for level in ["read", "edit", "edit_pr", "unknown"] {
                for session in [None, Some("stable-session".to_string())] {
                    let mut run = test_run();
                    run.agent = agent;
                    run.autonomy = level.into();
                    run.session = session;
                    run.job.task = "--help | $PRIVATE_TEXT".into();
                    let command = command_for(&run, &Binary::native("fixture".into())).unwrap();
                    let args: Vec<_> = command.get_args().map(|s| s.to_str().unwrap()).collect();
                    assert!(args
                        .iter()
                        .all(|a| !a.contains("PRIVATE_TEXT") && !a.contains("bypass")));
                    assert_eq!(args.contains(&"stable-session"), run.session.is_some());
                    if agent == Agent::Claude {
                        assert!(
                            args.contains(&"--restricted") && args.contains(&"--strict-mcp-config")
                        );
                        assert!(args.contains(&if editable(level) {
                            "acceptEdits"
                        } else {
                            "plan"
                        }));
                        assert!(args
                            .iter()
                            .all(|a| !a.contains("Bash") && !a.contains("PowerShell")));
                    } else {
                        assert!(args.contains(&if editable(level) {
                            "workspace-write"
                        } else {
                            "read-only"
                        }));
                        assert_eq!(args.last(), Some(&"-"));
                    }
                    assert!(input(level, &run.job.task).ends_with("--help | $PRIVATE_TEXT\n"));
                }
            }
        }
        for bad in [
            "--last",
            "",
            "a/b",
            "one\ntwo",
            "foo:bar",
            "../path",
            &"a".repeat(129),
        ] {
            assert!(!session_id(bad));
        }
    }

    #[test]
    fn a_bad_line_or_private_diagnostic_does_not_replace_the_next_event() {
        let mut bytes = vec![b'x'; LIMIT * 3];
        bytes.extend_from_slice(b"\n{\"type\":\"turn.completed\"}\n");
        let mut reader = Cursor::new(bytes);
        let mut scratch = vec![];
        assert!(next_event(&mut reader, &mut scratch).unwrap());
        assert_eq!(scratch, b"{\"type\":\"turn.completed\"}\n");
        assert!(!next_event(&mut reader, &mut scratch).unwrap());
        assert!(!failure_hint(&b"failed: very-private-content"[..]).contains("very-private"));
        assert!(failure_hint(&b"unknown option --restricted"[..]).contains("Update"));
    }
}
