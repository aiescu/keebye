//! What a terminal runs: a program that is really installed, in a checked
//! folder, with the person's own surroundings and nothing of Keebye's.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use keebye_core::autonomy::Agent;
use keebye_core::crew::toml_string;
use portable_pty::CommandBuilder;

use super::keys;
use super::Access;
use crate::factory_runs::{instructions::Paper, OwnMember};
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
    /// The empty folder of Kee, who is no project of the person.
    Own(PathBuf),
}

impl Place {
    pub fn home() -> Result<Self, String> {
        dirs::home_dir()
            .map(Self::Home)
            .ok_or_else(|| "Your home folder could not be found.".into())
    }

    pub fn dir(&self) -> &Path {
        match self {
            Self::Home(dir) | Self::Own(dir) => dir,
            Self::Project(folder) => folder.dir(),
        }
    }

    pub fn name(&self) -> String {
        match self {
            Self::Home(_) => "Home".into(),
            Self::Project(folder) => folder.name(),
            Self::Own(_) => keebye_core::agent::NAME.into(),
        }
    }

    /// The library starts a program in the home folder when its own folder is
    /// missing, so look right before the start.
    fn check(&self) -> Result<(), String> {
        match self {
            Self::Home(dir) if dir.is_dir() => Ok(()),
            Self::Home(_) => Err("Your home folder could not be found.".into()),
            Self::Project(folder) => folder.check(),
            Self::Own(dir) if dir.is_dir() => Ok(()),
            Self::Own(_) => Err("Kee's folder could not be found. Try again.".into()),
        }
    }
}

/// Looks a crew member up.
pub(super) type FindMember = Box<dyn Fn() -> OwnMember + Send + Sync>;

/// Everything needed to start a terminal, and to start it again.
pub(super) struct Launch {
    pub agent: Agent,
    pub access: Access,
    pub place: Place,
    /// Asked at every start: the notes may be others by then, or the person.
    pub crew: Option<FindMember>,
    /// The conversation to open again. Only the first start takes it: whoever
    /// starts the agent anew wants a new one.
    pub resume: Mutex<Option<String>>,
}

/// A command, and what else belongs to its start.
pub(super) struct Ready {
    pub command: CommandBuilder,
    /// What the person calls this member of the crew.
    pub name: Option<String>,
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
        let member = self.crew.as_ref().map(|member| member());
        let told = member.as_ref().map(|member| member.text.as_str());
        let mut ready = match self.agent {
            Agent::Shell => Ready {
                command: shell()?,
                name: None,
                paste: prompt,
                paper: None,
                conversation: None,
            },
            Agent::Claude => agent(local_agents::Agent::Claude, self, told, prompt)?,
            Agent::Codex => agent(local_agents::Agent::Codex, self, told, prompt)?,
        };
        ready.name = member.map(|member| member.name);
        surroundings(&mut ready.command);
        ready.command.cwd(self.place.dir());
        Ok(ready)
    }

    fn take_resume(&self) -> Option<String> {
        let mut resume = self.resume.lock().unwrap_or_else(|p| p.into_inner());
        resume.take()
    }
}

fn agent(
    agent: local_agents::Agent,
    launch: &Launch,
    instructions: Option<&str>,
    prompt: Option<String>,
) -> Result<Ready, String> {
    let found = local_agents::program(agent).ok_or_else(|| {
        format!(
            "{} is not installed or Keebye cannot find it.",
            agent.label()
        )
    })?;
    let resume = launch.take_resume();
    let conversation = match &resume {
        Some(id) => Conversation::Known(id),
        None => Conversation::New,
    };
    let options =
        options(agent, launch.access, conversation, instructions).map_err(|_| NO_PAPER)?;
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
        name: None,
        paste,
        paper: None,
        conversation: None,
    }
}

/// Which conversation an agent opens.
#[derive(Clone, Copy)]
enum Conversation<'a> {
    New,
    /// Its ID. An option that takes names as well must never get one.
    Known(&'a str),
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
    conversation: Conversation,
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
    let mut known = None;
    match agent {
        local_agents::Agent::Claude => {
            // It adds the text to its own instructions, for this start alone.
            if let Some(text) = instructions {
                let file = Paper::write(text)?;
                let path = file.path().to_string_lossy().into_owned();
                list.extend(["--append-system-prompt-file".into(), path]);
                paper = Some(file);
            }
            let (option, id) = match conversation {
                Conversation::New => ("--session-id", uuid::Uuid::new_v4().to_string()),
                Conversation::Known(id) => ("--resume", id.to_owned()),
            };
            list.extend([option.into(), id.clone()]);
            known = Some(id);
        }
        // It chooses the ID of a new conversation itself.
        local_agents::Agent::Codex => {
            // It has no option for a file that adds to its own instructions.
            // This setting does, for this start alone, and takes the place of
            // the person's own `developer_instructions` meanwhile.
            if let Some(text) = instructions {
                let setting = format!("developer_instructions={}", toml_string(text));
                list.extend(["-c".into(), setting]);
            }
            if let Conversation::Known(id) = conversation {
                list.insert(0, "resume".into());
                list.push(id.to_owned());
                known = Some(id.to_owned());
            }
        }
    }
    Ok(Options {
        list,
        paper,
        conversation: known,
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

/// The names of what belongs to Keebye itself or to the program that started
/// it. No agent gets these variables, in a terminal or in a chat.
pub(crate) fn foreign_variables() -> impl Iterator<Item = OsString> {
    let keebyes = std::env::vars_os()
        .map(|(name, _)| name)
        .filter(|name| name.to_string_lossy().starts_with("KEEBYE_"));
    let markers = SESSION_MARKERS
        .iter()
        .chain(&TERMINAL_MARKERS)
        .chain(&INHERITED_GIT);
    keebyes.chain(markers.map(Into::into))
}

/// The variables of Keebye itself, minus the foreign ones. The person's own
/// keys and settings stay.
fn surroundings(command: &mut CommandBuilder) {
    for name in foreign_variables() {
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
    use local_agents::Agent::{Claude, Codex};

    const ID: &str = "019fe8f3-e859-7f6d-90fd-b72a079d5050";

    fn list(agent: local_agents::Agent, access: Access, conversation: Conversation) -> String {
        let options = options(agent, access, conversation, None).unwrap();
        options.list.join(" ")
    }

    #[test]
    fn an_agent_gets_only_reviewed_options() {
        for agent in [Claude, Codex] {
            for access in [Access::Read, Access::Ask, Access::Auto] {
                for conversation in [Conversation::New, Conversation::Known(ID)] {
                    let options = list(agent, access, conversation);
                    for off in ["bypass", "dangerously", "danger-full-access", "dontAsk"] {
                        assert!(!options.contains(off), "{options}");
                    }
                }
            }
        }
        for (access, expected) in [
            // The option after the list of tools ends it.
            (
                Access::Read,
                "--permission-mode default --disallowedTools Edit,Write,NotebookEdit",
            ),
            (Access::Ask, "--permission-mode default"),
            (Access::Auto, "--permission-mode auto"),
        ] {
            let again = list(Claude, access, Conversation::Known(ID));
            assert_eq!(again, format!("{expected} --resume {ID}"));
            let new = list(Claude, access, Conversation::New);
            let id = new.strip_prefix(&format!("{expected} --session-id "));
            assert!(uuid::Uuid::parse_str(id.unwrap()).is_ok(), "{new}");
        }
        for (access, expected) in [
            (Access::Read, "--sandbox read-only --ask-for-approval never"),
            (
                Access::Ask,
                "--sandbox read-only --ask-for-approval on-request",
            ),
            (
                Access::Auto,
                "--sandbox workspace-write --ask-for-approval never",
            ),
        ] {
            assert_eq!(list(Codex, access, Conversation::New), expected);
            let again = list(Codex, access, Conversation::Known(ID));
            assert_eq!(again, format!("resume {expected} {ID}"));
        }
    }

    #[test]
    fn only_the_first_start_opens_the_old_conversation() {
        let launch = Launch {
            agent: Agent::Claude,
            access: Access::Ask,
            place: Place::home().unwrap(),
            crew: None,
            resume: Mutex::new(Some(ID.into())),
        };
        assert_eq!(launch.take_resume().as_deref(), Some(ID));
        assert_eq!(launch.take_resume(), None);
    }

    #[test]
    fn keebye_knows_the_conversation_it_opened() {
        let known = |agent, conversation| {
            let options = options(agent, Access::Ask, conversation, None).unwrap();
            (options.conversation, options.list.last().cloned())
        };
        let (id, last) = known(Claude, Conversation::New);
        assert!(id.is_some());
        assert_eq!(id, last);
        assert_eq!(known(Codex, Conversation::New).0, None);
        for agent in [Claude, Codex] {
            let id = known(agent, Conversation::Known(ID)).0;
            assert_eq!(id.as_deref(), Some(ID));
        }
    }

    #[test]
    fn instructions_reach_each_agent_as_one_argument() {
        let text = "# Reader\n\nSay \"no\" to $(this), `that` and C:\\new.\n";
        let claude = options(Claude, Access::Read, Conversation::New, Some(text)).unwrap();
        // An option that takes several values must not swallow them.
        assert_eq!(claude.list[3], "Edit,Write,NotebookEdit");
        assert_eq!(claude.list[4], "--append-system-prompt-file");
        assert_eq!(claude.list[6], "--session-id");
        let path = PathBuf::from(&claude.list[5]);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        drop(claude);
        assert!(!path.exists());
        let codex = options(Codex, Access::Read, Conversation::Known(ID), Some(text)).unwrap();
        let setting = r##"developer_instructions="# Reader\n\nSay \"no\" to $(this), `that` and C:\\new.\n""##;
        assert_eq!(codex.list[5..], ["-c", setting, ID]);
        assert!(codex.paper.is_none());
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
            crew: None,
            resume: Mutex::default(),
        };
        let ready = launch.prepare(Some("ls\x1b[201~\n")).unwrap();
        assert_eq!(ready.paste.as_deref(), Some("ls"));
        assert_eq!(ready.command.get_cwd().map(PathBuf::from), dirs::home_dir());
        assert_eq!(launch.place.name(), "Home");
        assert!(launch.prepare(Some(" \n")).unwrap().paste.is_none());
    }

    #[test]
    fn every_start_asks_for_the_member_anew() {
        let starts = std::sync::atomic::AtomicUsize::new(0);
        let launch = Launch {
            agent: Agent::Shell,
            access: Access::Ask,
            place: Place::home().unwrap(),
            crew: Some(Box::new(move || {
                let start = starts.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                OwnMember {
                    name: format!("Reader {start}"),
                    text: String::new(),
                }
            })),
            resume: Mutex::default(),
        };
        for name in ["Reader 0", "Reader 1"] {
            assert_eq!(launch.prepare(None).unwrap().name.as_deref(), Some(name));
        }
    }

    #[test]
    fn a_folder_that_is_gone_is_refused() {
        for place in [Place::Home, Place::Own] {
            let launch = Launch {
                agent: Agent::Shell,
                access: Access::Ask,
                place: place("/nowhere/at/all".into()),
                crew: None,
                resume: Mutex::default(),
            };
            assert!(launch.prepare(None).is_err());
        }
    }
}
