//! What a terminal runs: a program that is really installed, in a checked
//! folder, with the person's own surroundings and nothing of Keebye's.

use std::path::{Path, PathBuf};

use keebye_core::autonomy::Agent;
use keebye_core::crew::toml_string;
use portable_pty::CommandBuilder;

use super::keys;
use super::Access;
use crate::factory_runs::instructions::Paper;
use crate::local_agents::{self, command::INHERITED_GIT, picker::Folder};

/// A longer first prompt is pasted. Windows allows 32,767 characters for a
/// whole command line.
const PROMPT_ARGUMENT_BYTES: usize = 16 * 1024;
const NO_PAPER: &str =
    "Keebye could not write down the instructions for this agent. Check that your disk has space.";

/// A Claude Code session that started Keebye leaves these behind, and a new one
/// would take itself for its child.
const SESSION_MARKERS: [&str; 10] = [
    "CLAUDECODE",
    "CLAUDE_CODE_ENTRYPOINT",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_CHILD_SESSION",
    "CLAUDE_CODE_SESSION_ATTENDED",
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_CODE_MESSAGING_TOKEN",
    "CLAUDE_CODE_EXECPATH",
    "CLAUDE_PID",
    "CLAUDE_EFFORT",
];
/// Names of the terminal Keebye was started from.
const TERMINAL_MARKERS: [&str; 3] = [
    "TERM_PROGRAM_VERSION",
    "TERM_SESSION_ID",
    "ITERM_SESSION_ID",
];

#[derive(Clone)]
pub(super) enum Place {
    Home(PathBuf),
    Project(Folder),
}

impl Place {
    pub fn home() -> Result<Self, String> {
        dirs::home_dir()
            .map(Self::Home)
            .ok_or_else(|| "Your home folder could not be found.".into())
    }

    pub fn dir(&self) -> &Path {
        match self {
            Self::Home(dir) => dir,
            Self::Project(folder) => folder.dir(),
        }
    }

    pub fn name(&self) -> String {
        match self {
            Self::Home(_) => "Home".into(),
            Self::Project(folder) => folder.name(),
        }
    }

    /// The library starts a program in the home folder when its own folder is
    /// missing, so look right before the start.
    fn check(&self) -> Result<(), String> {
        match self {
            Self::Home(dir) if dir.is_dir() => Ok(()),
            Self::Home(_) => Err("Your home folder could not be found.".into()),
            Self::Project(folder) => folder.check(),
        }
    }
}

/// Everything needed to start a terminal, and to start it again.
pub(super) struct Launch {
    pub agent: Agent,
    pub access: Access,
    pub place: Place,
    /// What the agent is told besides its own instructions.
    pub instructions: Option<String>,
}

/// A command, and what else belongs to its start.
pub(super) struct Ready {
    pub command: CommandBuilder,
    /// The prompt it did not take as an argument.
    pub paste: Option<String>,
    /// Has to stay where it is until the program has ended.
    pub paper: Option<Paper>,
    /// The agent's ID of the conversation, when Keebye knows it.
    pub conversation: Option<String>,
}

impl Launch {
    /// Looks up the program and the folder anew. Nothing starts here.
    pub fn prepare(&self, prompt: Option<&str>) -> Result<Ready, String> {
        self.place.check()?;
        let prompt = prompt.map(keys::prompt).filter(|text| !text.is_empty());
        let mut ready = match self.agent {
            Agent::Shell => Ready {
                command: shell()?,
                paste: prompt,
                paper: None,
                conversation: None,
            },
            Agent::Claude => agent(local_agents::Agent::Claude, self, prompt)?,
            Agent::Codex => agent(local_agents::Agent::Codex, self, prompt)?,
        };
        surroundings(&mut ready.command);
        ready.command.cwd(self.place.dir());
        Ok(ready)
    }
}

fn agent(
    agent: local_agents::Agent,
    launch: &Launch,
    prompt: Option<String>,
) -> Result<Ready, String> {
    let found = local_agents::program(agent).ok_or_else(|| {
        format!(
            "{} is not installed or Keebye cannot find it.",
            agent.label()
        )
    })?;
    let instructions = launch.instructions.as_deref();
    let options = options(agent, launch.access, instructions).map_err(|_| NO_PAPER)?;
    let mut command = CommandBuilder::new(&found.program);
    command.args(&found.args);
    command.args(options.list);
    if let Some(path) = found.path {
        command.env("PATH", path);
    }
    // The same accounts as coding tasks.
    let (own, theirs) = match agent {
        local_agents::Agent::Claude => ("KEEBYE_CLAUDE_CONFIG_DIR", "CLAUDE_CONFIG_DIR"),
        local_agents::Agent::Codex => ("KEEBYE_CODEX_HOME", "CODEX_HOME"),
    };
    if let Some(dir) = std::env::var_os(own) {
        command.env(theirs, dir);
    }
    Ok(Ready {
        paper: options.paper,
        conversation: options.conversation,
        ..with_prompt(command, prompt)
    })
}

/// An agent starts on a prompt in its command line at once. Any other prompt is
/// left to paste.
pub(super) fn with_prompt(mut command: CommandBuilder, prompt: Option<String>) -> Ready {
    let paste = match prompt {
        Some(prompt) if fits_an_argument(&prompt) => {
            command.args(["--", &prompt]);
            None
        }
        prompt => prompt,
    };
    Ready {
        command,
        paste,
        paper: None,
        conversation: None,
    }
}

/// What an agent is started with, up to the first prompt.
struct Options {
    list: Vec<String>,
    paper: Option<Paper>,
    conversation: Option<String>,
}

/// Always says what the agent may do. Its own settings could have switched the
/// questions off.
fn options(
    agent: local_agents::Agent,
    access: Access,
    instructions: Option<&str>,
) -> std::io::Result<Options> {
    let fixed: &[&str] = match (agent, access) {
        // Without the tools that edit files. It can still read what Git knows,
        // and asks before every other command.
        (local_agents::Agent::Claude, Access::Read) => &[
            "--permission-mode",
            "default",
            "--disallowedTools",
            "Edit,Write,NotebookEdit",
        ],
        (local_agents::Agent::Claude, Access::Ask) => &["--permission-mode", "default"],
        (local_agents::Agent::Claude, Access::Auto) => &["--permission-mode", "auto"],
        // The system itself keeps it from writing, and it cannot ask for more.
        (local_agents::Agent::Codex, Access::Read) => {
            &["--sandbox", "read-only", "--ask-for-approval", "never"]
        }
        (local_agents::Agent::Codex, Access::Ask) => {
            &["--sandbox", "read-only", "--ask-for-approval", "on-request"]
        }
        (local_agents::Agent::Codex, Access::Auto) => &[
            "--sandbox",
            "workspace-write",
            "--ask-for-approval",
            "never",
        ],
    };
    let mut list: Vec<String> = fixed.iter().map(|option| option.to_string()).collect();
    let mut paper = None;
    let mut conversation = None;
    match agent {
        local_agents::Agent::Claude => {
            // It adds the text to its own instructions, for this start alone.
            if let Some(text) = instructions {
                let file = Paper::write(text)?;
                let path = file.path().to_string_lossy().into_owned();
                list.extend(["--append-system-prompt-file".into(), path]);
                paper = Some(file);
            }
            let id = uuid::Uuid::new_v4().to_string();
            list.extend(["--session-id".into(), id.clone()]);
            conversation = Some(id);
        }
        // It chooses the ID of its conversation itself.
        local_agents::Agent::Codex => {
            // It has no option for a file that adds to its own instructions.
            // This setting does, for this start alone, and takes the place of
            // the person's own `developer_instructions` meanwhile.
            if let Some(text) = instructions {
                let setting = format!("developer_instructions={}", toml_string(text));
                list.extend(["-c".into(), setting]);
            }
        }
    }
    Ok(Options {
        list,
        paper,
        conversation,
    })
}

/// Claude Code looks for its own subcommands even after `--`, so a prompt that
/// is a single word like "update" is pasted.
fn fits_an_argument(prompt: &str) -> bool {
    prompt.len() <= PROMPT_ARGUMENT_BYTES && prompt.contains(char::is_whitespace)
}

/// The person's login shell, started as Terminal starts it.
#[cfg(unix)]
fn shell() -> Result<CommandBuilder, String> {
    Ok(CommandBuilder::new_default_prog())
}

#[cfg(windows)]
fn shell() -> Result<CommandBuilder, String> {
    let paths = std::env::var_os("PATH").unwrap_or_default();
    let folders = std::env::split_paths(&paths);
    let variable = |name| std::env::var_os(name).map(PathBuf::from);
    let known = [
        variable("ProgramFiles").map(|dir| dir.join(r"PowerShell\7\pwsh.exe")),
        variable("SystemRoot")
            .map(|dir| dir.join(r"System32\WindowsPowerShell\v1.0\powershell.exe")),
        variable("SystemRoot").map(|dir| dir.join(r"System32\cmd.exe")),
    ];
    folders
        .map(|dir| dir.join("pwsh.exe"))
        .chain(known.into_iter().flatten())
        .find(|program| program.is_absolute() && program.is_file())
        .map(CommandBuilder::new)
        .ok_or_else(|| "No shell was found on this computer.".into())
}

/// The variables of Keebye itself, minus what belongs to Keebye or to the
/// program that started it. The person's own keys and settings stay.
fn surroundings(command: &mut CommandBuilder) {
    let keebyes = std::env::vars_os()
        .map(|(name, _)| name)
        .filter(|name| name.to_string_lossy().starts_with("KEEBYE_"));
    let markers = SESSION_MARKERS
        .iter()
        .chain(&TERMINAL_MARKERS)
        .chain(&INHERITED_GIT);
    for name in keebyes.chain(markers.map(Into::into)) {
        command.env_remove(name);
    }
    command.env("TERM", "xterm-256color");
    command.env("COLORTERM", "truecolor");
    command.env("TERM_PROGRAM", "Keebye");
    // An app started from the Finder has no language, and programs would not
    // print a single accent.
    #[cfg(target_os = "macos")]
    if ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .all(|name| command.get_env(name).is_none_or(|value| value.is_empty()))
    {
        command.env("LANG", "en_US.UTF-8");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_agent_gets_only_reviewed_options() {
        for agent in [local_agents::Agent::Claude, local_agents::Agent::Codex] {
            for access in [Access::Read, Access::Ask, Access::Auto] {
                let options = options(agent, access, None).unwrap().list.join(" ");
                for off in ["bypass", "dangerously", "danger-full-access", "dontAsk"] {
                    assert!(!options.contains(off), "{options}");
                }
                if agent == local_agents::Agent::Claude {
                    let id = options.split("--session-id ").nth(1).unwrap();
                    assert!(uuid::Uuid::parse_str(id).is_ok(), "{options}");
                }
            }
        }
        let list = |agent, access| options(agent, access, None).unwrap().list.join(" ");
        let claude = |access| list(local_agents::Agent::Claude, access);
        let codex = |access| list(local_agents::Agent::Codex, access);
        // The option after the list of tools ends it.
        assert!(claude(Access::Read).starts_with(
            "--permission-mode default --disallowedTools Edit,Write,NotebookEdit --session-id "
        ));
        assert!(claude(Access::Ask).starts_with("--permission-mode default "));
        assert!(!claude(Access::Ask).contains("Tools"));
        assert!(claude(Access::Auto).starts_with("--permission-mode auto "));
        assert_eq!(
            codex(Access::Read),
            "--sandbox read-only --ask-for-approval never"
        );
        assert_eq!(
            codex(Access::Ask),
            "--sandbox read-only --ask-for-approval on-request"
        );
        assert_eq!(
            codex(Access::Auto),
            "--sandbox workspace-write --ask-for-approval never"
        );
    }

    #[test]
    fn instructions_reach_each_agent_as_one_argument() {
        let text = "# Reader\n\nSay \"no\" to $(this), `that` and C:\\new.\n";
        let claude = options(local_agents::Agent::Claude, Access::Read, Some(text)).unwrap();
        // An option that takes several values must not swallow them.
        assert_eq!(claude.list[3], "Edit,Write,NotebookEdit");
        assert_eq!(claude.list[4], "--append-system-prompt-file");
        assert_eq!(claude.list[6], "--session-id");
        assert_eq!(claude.conversation.as_ref(), Some(&claude.list[7]));
        let path = PathBuf::from(&claude.list[5]);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        drop(claude);
        assert!(!path.exists());
        let codex = options(local_agents::Agent::Codex, Access::Read, Some(text)).unwrap();
        let setting = r##"developer_instructions="# Reader\n\nSay \"no\" to $(this), `that` and C:\\new.\n""##;
        assert_eq!(codex.list[4..], ["-c", setting]);
        assert!(codex.paper.is_none() && codex.conversation.is_none());
    }

    #[test]
    fn a_prompt_that_could_be_a_subcommand_is_no_argument() {
        assert!(fits_an_argument("Fix the tests"));
        assert!(!fits_an_argument("update"));
        assert!(!fits_an_argument(&"word ".repeat(PROMPT_ARGUMENT_BYTES)));
    }

    #[test]
    fn a_program_inherits_the_persons_settings_and_none_of_keebyes() {
        let mut command = CommandBuilder::new("fixture");
        let theirs = [
            ("ANTHROPIC_API_KEY", "own"),
            ("CLAUDE_CODE_USE_BEDROCK", "1"),
            ("GIT_AUTHOR_NAME", "own"),
        ];
        let others = [
            "CLAUDECODE",
            "CLAUDE_CODE_SESSION_ID",
            "GIT_DIR",
            "GIT_INDEX_FILE",
            "TERM_SESSION_ID",
        ];
        for (name, value) in theirs.into_iter().chain(others.map(|name| (name, "x"))) {
            command.env(name, value);
        }
        surroundings(&mut command);
        for (name, value) in theirs {
            assert_eq!(command.get_env(name), Some(value.as_ref()), "{name}");
        }
        for name in others {
            assert_eq!(command.get_env(name), None, "{name}");
        }
        assert!(command
            .iter_full_env_as_str()
            .all(|(name, _)| !name.starts_with("KEEBYE_")));
        assert_eq!(command.get_env("TERM"), Some("xterm-256color".as_ref()));
        assert_eq!(command.get_env("COLORTERM"), Some("truecolor".as_ref()));
        // Git may ask for a name or password here, unlike in a coding task.
        assert_eq!(command.get_env("GIT_TERMINAL_PROMPT"), None);
    }

    #[test]
    fn a_shell_opens_in_the_home_folder_with_its_prompt_left_to_paste() {
        let launch = Launch {
            agent: Agent::Shell,
            access: Access::Ask,
            place: Place::home().unwrap(),
            instructions: None,
        };
        let ready = launch.prepare(Some("ls\x1b[201~\n")).unwrap();
        assert_eq!(ready.paste.as_deref(), Some("ls"));
        assert_eq!(ready.command.get_cwd().map(PathBuf::from), dirs::home_dir());
        assert_eq!(launch.place.name(), "Home");
        assert!(launch.prepare(Some(" \n")).unwrap().paste.is_none());
    }

    #[test]
    fn a_folder_that_is_gone_is_refused() {
        let launch = Launch {
            agent: Agent::Shell,
            access: Access::Ask,
            place: Place::Home("/nowhere/at/all".into()),
            instructions: None,
        };
        assert!(launch.prepare(None).is_err());
    }
}
