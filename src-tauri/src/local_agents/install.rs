//! Resolve installed CLIs without running a shell, parsing shell startup
//! output, or executing a file from the foreground project.
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;
#[cfg(target_os = "macos")]
use std::{
    process::Stdio,
    sync::atomic::{AtomicBool, Ordering},
};

#[derive(Clone, Debug)]
pub(super) struct Binary {
    pub program: PathBuf,
    #[cfg(any(windows, test))]
    entry: Option<PathBuf>,
}

impl Binary {
    pub fn native(program: PathBuf) -> Self {
        Self {
            program,
            #[cfg(any(windows, test))]
            entry: None,
        }
    }

    pub fn command(&self) -> Command {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let mut command = Command::new(&self.program);
            if let Some(entry) = &self.entry {
                command.arg(entry);
            }
            command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
            command
        }
        #[cfg(not(windows))]
        Command::new(&self.program)
    }
}

pub(super) struct Installed {
    pub claude: Option<Binary>,
    pub codex: Option<Binary>,
    pub path: Option<OsString>,
}

fn runnable(path: &Path) -> bool {
    if !path.is_absolute() {
        return false;
    }
    let Ok(meta) = path.metadata() else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    true
}

/// An agent that npm installed on Windows into the folder `root`. Its shims
/// there are batch scripts. Avoid cmd.exe even for a prompt that contains
/// shell metacharacters. Resolve what the shim runs: Claude Code's program,
/// or a script for Node (Codex, and older versions of Claude Code).
#[cfg(any(windows, test))]
fn npm_package(name: &str, root: &Path, paths: &[PathBuf]) -> Option<Binary> {
    let script = match name {
        "codex" => "node_modules/@openai/codex/bin/codex.js",
        "claude" => {
            let program = root.join("node_modules/@anthropic-ai/claude-code/bin/claude.exe");
            if runnable(&program) {
                return Some(Binary::native(program));
            }
            "node_modules/@anthropic-ai/claude-code/cli.js"
        }
        _ => return None,
    };
    let entry = root.join(script);
    if !entry.is_file() {
        return None;
    }
    let node = paths
        .iter()
        .map(|p| p.join("node.exe"))
        .find(|p| runnable(p))?;
    Some(Binary {
        program: node,
        entry: Some(entry),
    })
}

fn locate(name: &str, paths: &[PathBuf]) -> Option<Binary> {
    let filename = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    for root in paths.iter().filter(|dir| dir.is_absolute()) {
        let path = root.join(&filename);
        if runnable(&path) {
            return Some(Binary::native(path));
        }
        #[cfg(windows)]
        if let Some(binary) = npm_package(name, root, paths) {
            return Some(binary);
        }
    }
    None
}

/// Resolve the executable before setting the new current directory. Never
/// search the selected repository for a program named git or git.exe.
pub(super) fn git() -> Option<Binary> {
    let mut paths: Vec<_> = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .filter(|dir| dir.is_absolute())
        .collect();
    #[cfg(target_os = "macos")]
    paths.extend(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"].map(PathBuf::from));
    #[cfg(windows)]
    if let Some(program_files) = std::env::var_os("ProgramFiles") {
        paths.push(PathBuf::from(program_files).join("Git/cmd"));
    }
    #[cfg(target_os = "macos")]
    {
        static TOOLS: AtomicBool = AtomicBool::new(false);
        choose_git(&paths, &TOOLS, developer_tools)
    }
    #[cfg(not(target_os = "macos"))]
    locate("git", &paths)
}

/// The first Git in `paths`. Every Mac has one in /usr/bin, which stands in
/// for the Git of Apple's developer tools. Without them it opens a window that
/// offers to install them, so it counts only when `look` finds the tools.
/// `known` keeps a yes. After a no they may be installed later, so look again.
#[cfg(target_os = "macos")]
fn choose_git(
    paths: &[PathBuf],
    known: &AtomicBool,
    look: impl FnOnce() -> bool,
) -> Option<Binary> {
    let stand_in = |git: &Path| {
        git.canonicalize()
            .is_ok_and(|git| git == Path::new("/usr/bin/git"))
    };
    let git = locate("git", paths)?;
    if !stand_in(&git.program) || known.load(Ordering::Relaxed) {
        return Some(git);
    }
    if look() {
        known.store(true, Ordering::Relaxed);
        return Some(git);
    }
    let others: Vec<_> = paths
        .iter()
        .filter(|dir| !stand_in(&dir.join("git")))
        .cloned()
        .collect();
    locate("git", &others)
}

/// Whether Apple's developer tools are installed. This only prints where they
/// are. It never offers to install them.
#[cfg(target_os = "macos")]
fn developer_tools() -> bool {
    Command::new("/usr/bin/xcode-select")
        .arg("-p")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// A fresh lookup also sees new installations.
pub(super) fn installed() -> Installed {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let paths = folders(&path, dirs::home_dir().as_deref());
    Installed {
        claude: locate("claude", &paths),
        codex: locate("codex", &paths),
        path: std::env::join_paths(paths).ok(),
    }
}

/// Finder starts apps with a minimal PATH. Include known CLI locations and
/// the desktop app's packaged CLI.
fn folders(path: &OsStr, home: Option<&Path>) -> Vec<PathBuf> {
    let mut paths: Vec<_> = std::env::split_paths(path).collect();
    if let Some(home) = home {
        for sub in [
            ".local/bin",
            ".claude/local",
            ".npm-global/bin",
            ".volta/bin",
        ] {
            paths.push(home.join(sub));
        }
    }
    #[cfg(target_os = "macos")]
    for path in [
        "/opt/homebrew/bin",
        "/usr/local/bin",
        "/usr/bin",
        "/bin",
        "/Applications/ChatGPT.app/Contents/Resources/codex-cli/bin",
        "/Applications/ChatGPT.app/Contents/Resources/codex-cli/CodexCLI.app/Contents/MacOS",
        "/Applications/Codex.app/Contents/Resources",
    ] {
        paths.push(PathBuf::from(path));
    }
    #[cfg(windows)]
    if let Some(roaming) = dirs::data_dir() {
        paths.push(roaming.join("npm"));
    }
    // Last, so that an old copy in one of them never replaces what was found
    // elsewhere.
    if let Some(home) = home {
        paths.extend(version_managers(home));
    }
    paths.retain(|p| p.is_absolute());
    paths
}

/// Where programs from npm are when a version manager keeps Node, or pnpm or
/// Bun installed them. Only the startup files of a shell name these folders, so
/// a Keebye from the Finder has to know them itself.
#[cfg(not(windows))]
fn version_managers(home: &Path) -> Vec<PathBuf> {
    let mut paths = versions(&home.join(".nvm/versions/node"), "bin");
    // Its folder has moved over the years, and stays where it was.
    for fnm in [
        "Library/Application Support/fnm",
        ".local/share/fnm",
        ".fnm",
    ] {
        let fnm = home.join(fnm);
        paths.push(fnm.join("aliases/default/bin"));
        paths.extend(versions(&fnm.join("node-versions"), "installation/bin"));
    }
    let others = [
        ".local/share/mise/shims",
        ".asdf/shims",
        "Library/pnpm",
        ".bun/bin",
    ];
    paths.extend(others.map(|sub| home.join(sub)));
    paths.retain(|dir| dir.is_dir());
    paths
}

/// nvm, Volta, pnpm and Bun put their folder into the PATH of the account, which
/// every program gets. fnm leaves that to the shell.
#[cfg(windows)]
fn version_managers(_: &Path) -> Vec<PathBuf> {
    let Some(fnm) = dirs::data_dir().map(|roaming| roaming.join("fnm")) else {
        return Vec::new();
    };
    let mut paths = vec![fnm.join("aliases/default")];
    paths.extend(versions(&fnm.join("node-versions"), "installation"));
    paths.retain(|dir| dir.is_dir());
    paths
}

/// The folder `sub` of every version in `dir`, the newest first: v22 before v9.
fn versions(dir: &Path, sub: &str) -> Vec<PathBuf> {
    let number = |name: &OsStr| -> Option<Vec<u32>> {
        let parts = name.to_str()?.strip_prefix('v')?.split('.');
        parts.map(|part| part.parse().ok()).collect()
    };
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
    let mut found: Vec<_> = entries
        .filter_map(|entry| Some((number(&entry.file_name())?, entry.path().join(sub))))
        .collect();
    found.sort_by(|a, b| b.cmp(a));
    found.into_iter().map(|(_, path)| path).collect()
}

/// The PATH for `program`: its own folder, then `path`. A program from npm
/// starts "node", and the one next to it is the one that it was installed for.
pub(crate) fn path_for(program: &Path, path: Option<&OsStr>) -> Option<OsString> {
    let path = path?;
    let own = program.parent().map(Path::to_owned);
    let others = std::env::split_paths(path).filter(|dir| Some(dir) != own.as_ref());
    let all = std::env::join_paths(own.iter().cloned().chain(others));
    all.ok().or_else(|| Some(path.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agents_from_npm_are_programs_or_scripts_for_node() {
        let dir = std::env::temp_dir().join(format!("keebye-npm-{}", uuid::Uuid::new_v4()));
        let npm = dir.join("npm");
        let paths = [npm.clone(), dir.join("nodejs")];
        let find = |name| npm_package(name, &npm, &paths).map(|found| (found.program, found.entry));
        let write = |path: &Path| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "fixture only").unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
            }
        };
        write(&npm.join("claude.cmd"));
        assert_eq!(find("claude"), None);
        // Claude Code is a program now.
        let program = npm.join("node_modules/@anthropic-ai/claude-code/bin/claude.exe");
        write(&program);
        assert_eq!(find("claude"), Some((program.clone(), None)));
        // It used to be a script like Codex, which needs Node.
        std::fs::remove_file(&program).unwrap();
        let claude = npm.join("node_modules/@anthropic-ai/claude-code/cli.js");
        let codex = npm.join("node_modules/@openai/codex/bin/codex.js");
        write(&claude);
        write(&codex);
        assert_eq!((find("claude"), find("codex")), (None, None));
        let node = dir.join("nodejs/node.exe");
        write(&node);
        assert_eq!(find("claude"), Some((node.clone(), Some(claude))));
        assert_eq!(find("codex"), Some((node, Some(codex))));
        assert_eq!(find("git"), None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Every Mac has /usr/bin/git. Nothing here starts it: without the tools
    /// it would open a window.
    #[cfg(target_os = "macos")]
    #[test]
    fn apples_stand_in_for_git_is_chosen_only_with_the_developer_tools() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let dir = std::env::temp_dir().join(format!("keebye-git-{}", uuid::Uuid::new_v4()));
        let folder = |name: &str| {
            let folder = dir.join(name);
            std::fs::create_dir_all(&folder).unwrap();
            folder
        };
        let apple = PathBuf::from("/usr/bin");
        let (own, link, empty) = (folder("own"), folder("link"), folder("empty"));
        std::fs::write(own.join("git"), "fixture only").unwrap();
        std::fs::set_permissions(own.join("git"), std::fs::Permissions::from_mode(0o700)).unwrap();
        symlink(apple.join("git"), link.join("git")).unwrap();
        let choose = |folders: &[&PathBuf], look: &dyn Fn() -> bool| {
            let paths: Vec<_> = folders.iter().map(|dir| (*dir).clone()).collect();
            choose_git(&paths, &AtomicBool::new(false), look).map(|git| git.program)
        };

        // From Finder, Apple's folder comes first.
        let folders = [&apple, &empty, &link, &own];
        assert_eq!(choose(&folders, &|| true), Some(apple.join("git")));
        assert_eq!(choose(&folders, &|| false), Some(own.join("git")));
        assert_eq!(choose(&[&apple, &empty, &link], &|| false), None);
        // Another Git in front of it needs no look at the tools.
        let first = choose(&[&own, &apple], &|| panic!("looked for the tools"));
        assert_eq!(first, Some(own.join("git")));

        // Found once, the tools are not looked for again. Until then they are:
        // they may be installed while Keebye runs.
        let (known, looks) = (AtomicBool::new(false), std::cell::Cell::new(0));
        let chosen = [false, false, true, false, false].map(|found| {
            let look = || {
                looks.set(looks.get() + 1);
                found
            };
            choose_git(std::slice::from_ref(&apple), &known, look).is_some()
        });
        assert_eq!(chosen, [false, false, true, true, true]);
        assert_eq!(looks.get(), 3);
        // Building Keebye takes the tools, so the real look finds them here.
        assert!(developer_tools());
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Finder starts Keebye with a short PATH. The terminal of the person finds
    /// an agent from npm through a version manager for Node.
    #[cfg(target_os = "macos")]
    #[test]
    fn an_agent_from_npm_is_found_whatever_brought_its_node() {
        use std::os::unix::fs::PermissionsExt;
        let home = std::env::temp_dir().join(format!("keebye-home-{}", uuid::Uuid::new_v4()));
        let found = || {
            let mut paths = folders("/usr/bin:/bin".as_ref(), Some(&home));
            // This computer can have agents of its own.
            paths.retain(|dir| dir.starts_with(&home));
            locate("codex", &paths).map(|found| found.program)
        };
        assert_eq!(found(), None);
        // Each of them comes before those above it.
        for folder in [
            ".bun/bin",
            "Library/pnpm",
            ".asdf/shims",
            ".local/share/mise/shims",
            ".fnm/node-versions/v24.13.1/installation/bin",
            ".local/share/fnm/node-versions/v24.13.1/installation/bin",
            ".local/share/fnm/aliases/default/bin",
            "Library/Application Support/fnm/node-versions/v24.13.1/installation/bin",
            ".nvm/versions/node/v9.11.2/bin",
            ".nvm/versions/node/v22.2.0/bin",
            ".nvm/versions/node/v22.11.0/bin",
            ".volta/bin",
            ".local/bin",
        ] {
            let codex = home.join(folder).join("codex");
            std::fs::create_dir_all(codex.parent().unwrap()).unwrap();
            std::fs::write(&codex, "fixture only").unwrap();
            std::fs::set_permissions(&codex, std::fs::Permissions::from_mode(0o700)).unwrap();
            assert_eq!(found(), Some(codex));
        }
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn a_program_starts_with_its_own_folder_in_front() {
        let dir = |name: &str| std::env::temp_dir().join(name);
        let path = |names: &[&str]| std::env::join_paths(names.iter().map(|n| dir(n))).unwrap();
        let given = path(&["a", "b", "c"]);
        let first = |name: &str| path_for(&dir(name).join("npm"), Some(&given));
        assert_eq!(first("b"), Some(path(&["b", "a", "c"])));
        assert_eq!(first("a"), Some(given.clone()));
        assert_eq!(first("d"), Some(path(&["d", "a", "b", "c"])));
        assert_eq!(path_for(&dir("b"), None), None);
    }

    #[test]
    fn ignore_current_directory_and_non_executables() {
        let dir = std::env::temp_dir().join(format!("keebye-agent-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join(format!("claude{}", std::env::consts::EXE_SUFFIX));
        std::fs::write(&path, "fixture only").unwrap();
        assert!(locate("claude", &[PathBuf::from(".")]).is_none());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert!(locate("claude", std::slice::from_ref(&dir)).is_none());
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        assert_eq!(
            locate("claude", std::slice::from_ref(&dir))
                .unwrap()
                .program,
            path
        );
        std::fs::remove_file(&path).unwrap();
        assert!(locate("claude", std::slice::from_ref(&dir)).is_none());
        std::fs::remove_dir(dir).unwrap();
    }
}
