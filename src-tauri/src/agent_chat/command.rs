//! How Kee's program starts for one message. The message comes on standard
//! input, never on the command line, which other programs can read.
//!
//! What Kee may touch is decided here. Claude Code gets no tool but the ones
//! that are named. Codex gets its own sandbox. Neither reads the person's own
//! settings for it: these can allow commands without asking, and name servers
//! that act on other accounts. No option ever skips a safety check.

use std::path::Path;
use std::process::{Command, Stdio};

use keebye_core::agent::{toml_string, Access};
use keebye_core::chat::Works;

use super::instructions::Paper;
use crate::local_agents::{command::session_id, Program};

const NO_PAPER: &str =
    "Keebye could not write down the instructions for the agent. Check that your disk has space.";
const BAD_SESSION: &str = "The agent gave this conversation a name that Keebye does not accept.";

/// What one message needs.
pub(super) struct Order<'a> {
    pub works: Works,
    pub program: &'a Program,
    pub dir: &'a Path,
    /// `dir` is a folder of the person, not Kee's own empty one.
    pub project: bool,
    pub git: bool,
    pub access: Access,
    /// The conversation to go on with.
    pub session: Option<&'a str>,
    /// What Kee is told, complete, for every message anew.
    pub instructions: &'a str,
}

/// A program that is ready to start, and the file it reads. The file has to
/// stay for as long as the program runs.
pub(super) struct Ready {
    pub command: Command,
    pub paper: Option<Paper>,
}

pub(super) fn prepare(order: &Order) -> Result<Ready, String> {
    if order.session.is_some_and(|id| !session_id(id)) {
        return Err(BAD_SESSION.into());
    }
    let mut command = Command::new(&order.program.program);
    command.args(&order.program.args);
    for name in crate::factory_terminals::foreign_variables() {
        command.env_remove(name);
    }
    command.env("GIT_TERMINAL_PROMPT", "0");
    if let Some(path) = &order.program.path {
        command.env("PATH", path);
    }
    let paper = match order.works {
        Works::Claude => Some(claude(&mut command, order)?),
        Works::Codex => {
            codex(&mut command, order);
            None
        }
    };
    command
        .current_dir(order.dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    Ok(Ready { command, paper })
}

/// Without a folder there is nothing to change.
fn may_change(order: &Order) -> bool {
    order.project && order.access == Access::Edit
}

fn claude(command: &mut Command, order: &Order) -> Result<Paper, String> {
    let paper = Paper::write(order.instructions).map_err(|_| NO_PAPER)?;
    // A page can carry orders, and an address can carry a file away. So Kee
    // opens pages only where it has no files.
    let web = if order.project {
        "WebSearch"
    } else {
        "WebSearch,WebFetch"
    };
    let tools = match (order.project, may_change(order)) {
        (false, _) => web,
        (true, false) => "Read,Grep,Glob,WebSearch",
        (true, true) => "Read,Grep,Glob,Edit,Write,WebSearch",
    };
    command.args([
        "-p",
        "--input-format",
        "text",
        "--output-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
        // Keeps the file tools inside the folder.
        "--restricted",
        "--disable-slash-commands",
        "--strict-mcp-config",
        "--permission-prompts",
        "none",
        "--tools",
        tools,
        // The web asks otherwise, and nobody is there to answer.
        "--allowedTools",
        web,
        // "dontAsk" refuses whatever is not allowed already.
        "--permission-mode",
        if may_change(order) {
            "acceptEdits"
        } else {
            "dontAsk"
        },
        // The day, the access and the notes can change between two messages.
        // Without this it goes on with what it was told first.
        "--system-prompt-snapshot",
        "off",
        "--append-system-prompt-file",
    ]);
    command.arg(paper.path());
    if let Some(session) = order.session {
        command.args(["--resume", session]);
    }
    if let Some(dir) = std::env::var_os("KEEBYE_CLAUDE_CONFIG_DIR") {
        command.env("CLAUDE_CONFIG_DIR", dir);
    }
    Ok(paper)
}

fn codex(command: &mut Command, order: &Order) {
    let told = format!("developer_instructions={}", toml_string(order.instructions));
    command.args([
        "exec",
        "--json",
        "--ignore-user-config",
        // A rule can let a command run outside the sandbox.
        "--ignore-rules",
        "--disable",
        "apps",
        "--config",
        "approval_policy=\"never\"",
        "--config",
        "sandbox_workspace_write.network_access=false",
        "--config",
        "sandbox_workspace_write.writable_roots=[]",
        "--config",
        &told,
        "--sandbox",
        if may_change(order) {
            "workspace-write"
        } else {
            "read-only"
        },
    ]);
    if !order.git {
        command.arg("--skip-git-repo-check");
    }
    if let Some(session) = order.session {
        command.args(["resume", session]);
    }
    command.arg("-");
    if let Some(dir) = std::env::var_os("KEEBYE_CODEX_HOME") {
        command.env("CODEX_HOME", dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "019fe8f3-e859-7f6d-90fd-b72a079d5050";

    fn order(works: Works, program: &Program) -> Order<'_> {
        Order {
            works,
            program,
            dir: Path::new("/code/site"),
            project: true,
            git: true,
            access: Access::Read,
            session: None,
            instructions: "Be brief.\nSay \"yes\".",
        }
    }

    fn program() -> Program {
        Program {
            program: "/bin/agent".into(),
            args: vec!["entry.js".into()],
            path: Some("/bin".into()),
        }
    }

    fn args(ready: &Ready) -> Vec<String> {
        let args = ready.command.get_args();
        args.map(|arg| arg.to_str().unwrap().to_owned()).collect()
    }

    fn follows(args: &[String], option: &str, value: &str) -> bool {
        args.windows(2).any(|two| two == [option, value])
    }

    #[test]
    fn claude_gets_only_the_tools_that_the_person_allows() {
        let program = program();
        for (project, access, tools, mode) in [
            (true, Access::Read, "Read,Grep,Glob,WebSearch", "dontAsk"),
            (
                true,
                Access::Edit,
                "Read,Grep,Glob,Edit,Write,WebSearch",
                "acceptEdits",
            ),
            (false, Access::Read, "WebSearch,WebFetch", "dontAsk"),
            (false, Access::Edit, "WebSearch,WebFetch", "dontAsk"),
        ] {
            let ready = prepare(&Order {
                project,
                access,
                ..order(Works::Claude, &program)
            })
            .unwrap();
            let args = args(&ready);
            assert!(follows(&args, "--tools", tools), "{args:?}");
            assert!(follows(&args, "--permission-mode", mode), "{args:?}");
            let pages = args.iter().any(|arg| arg.contains("WebFetch"));
            assert!(!(project && pages), "{args:?}");
            let web = if project { "WebSearch" } else { tools };
            assert!(follows(&args, "--allowedTools", web), "{args:?}");
            assert!(follows(&args, "--permission-prompts", "none"));
            for option in ["-p", "--restricted", "--strict-mcp-config"] {
                assert!(args.iter().any(|arg| arg == option), "{option}");
            }
        }
    }

    #[test]
    fn codex_stays_in_its_sandbox_without_the_persons_own_rules() {
        let program = program();
        for (project, git, access, sandbox) in [
            (true, true, Access::Read, "read-only"),
            (true, true, Access::Edit, "workspace-write"),
            (true, false, Access::Read, "read-only"),
            (true, false, Access::Edit, "workspace-write"),
            (false, false, Access::Read, "read-only"),
            (false, false, Access::Edit, "read-only"),
        ] {
            let ready = prepare(&Order {
                project,
                git,
                access,
                ..order(Works::Codex, &program)
            })
            .unwrap();
            let args = args(&ready);
            assert!(follows(&args, "--sandbox", sandbox), "{args:?}");
            for setting in [
                "approval_policy=\"never\"",
                "sandbox_workspace_write.network_access=false",
                "sandbox_workspace_write.writable_roots=[]",
            ] {
                assert!(follows(&args, "--config", setting), "{setting}");
            }
            for option in ["--json", "--ignore-user-config", "--ignore-rules"] {
                assert!(args.iter().any(|arg| arg == option), "{option}");
            }
            assert!(follows(&args, "--disable", "apps"));
            // It would not start in a folder without Git otherwise.
            let unchecked = args.iter().any(|arg| arg == "--skip-git-repo-check");
            assert_eq!(unchecked, !git);
            assert_eq!(args.last().unwrap(), "-");
        }
    }

    #[test]
    fn what_kee_is_told_comes_with_every_message() {
        let program = program();
        for session in [None, Some(ID)] {
            let claude = prepare(&Order {
                session,
                ..order(Works::Claude, &program)
            })
            .unwrap();
            let paper = claude.paper.as_ref().unwrap().path().to_owned();
            let told = std::fs::read_to_string(&paper).unwrap();
            assert_eq!(told, "Be brief.\nSay \"yes\".");
            let args_of = args(&claude);
            let file = paper.to_str().unwrap();
            assert!(follows(&args_of, "--append-system-prompt-file", file));
            assert!(follows(&args_of, "--system-prompt-snapshot", "off"));
            assert_eq!(follows(&args_of, "--resume", ID), session.is_some());
            assert!(!args_of.iter().any(|arg| arg.contains("Be brief")));
            drop(claude);
            assert!(!paper.exists());

            let codex = prepare(&Order {
                session,
                ..order(Works::Codex, &program)
            })
            .unwrap();
            let args_of = args(&codex);
            let told = r#"developer_instructions="Be brief.\nSay \"yes\".""#;
            assert!(follows(&args_of, "--config", told));
            assert_eq!(follows(&args_of, "resume", ID), session.is_some());
        }
    }

    #[test]
    fn no_start_skips_a_check_or_goes_on_with_a_strange_conversation() {
        let program = program();
        for works in [Works::Claude, Works::Codex] {
            for access in [Access::Read, Access::Edit] {
                let ready = prepare(&Order {
                    access,
                    ..order(works, &program)
                })
                .unwrap();
                let args = args(&ready);
                assert_eq!(args[0], "entry.js");
                for word in ["bypass", "dangerous", "full-access", "Bash", "--add-dir"] {
                    assert!(!args.iter().any(|arg| arg.contains(word)), "{word}");
                }
            }
            for session in ["--last", "", "../a", "my chat"] {
                let strange = Order {
                    session: Some(session),
                    ..order(works, &program)
                };
                assert!(prepare(&strange).is_err());
            }
        }
    }

    #[test]
    fn the_program_does_not_take_itself_for_a_part_of_keebye() {
        let program = program();
        let ready = prepare(&order(Works::Claude, &program)).unwrap();
        let removed: Vec<_> = ready
            .command
            .get_envs()
            .filter(|(_, value)| value.is_none())
            .map(|(name, _)| name.to_str().unwrap().to_owned())
            .collect();
        for name in ["CLAUDECODE", "GIT_DIR", "CLAUDE_CODE_SESSION_ID"] {
            assert!(removed.iter().any(|gone| gone == name), "{name}");
        }
        assert_eq!(
            ready.command.get_current_dir(),
            Some(Path::new("/code/site"))
        );
    }
}
