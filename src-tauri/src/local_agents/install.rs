//! Resolve installed CLIs without running a shell, parsing shell startup
//! output, or executing a file from the foreground project.
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Debug)]
pub(super) struct Binary {
    pub program: PathBuf,
    #[cfg(windows)]
    entry: Option<PathBuf>,
}

impl Binary {
    pub fn native(program: PathBuf) -> Self {
        Self {
            program,
            #[cfg(windows)]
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

fn locate(name: &str, paths: &[PathBuf]) -> Option<Binary> {
    let filename = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    for root in paths.iter().filter(|dir| dir.is_absolute()) {
        let path = root.join(&filename);
        if runnable(&path) {
            return Some(Binary::native(path));
        }
        #[cfg(windows)]
        {
            // npm shims are batch scripts. Avoid cmd.exe even for a prompt
            // that contains shell metacharacters. Resolve the real JS entry.
            let package = match name {
                "codex" => "node_modules/@openai/codex/bin/codex.js",
                "claude" => "node_modules/@anthropic-ai/claude-code/cli.js",
                _ => continue,
            };
            let entry = root.join(package);
            if entry.is_file() {
                if let Some(node) = paths
                    .iter()
                    .map(|p| p.join("node.exe"))
                    .find(|p| runnable(p))
                {
                    return Some(Binary {
                        program: node,
                        entry: Some(entry),
                    });
                }
            }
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
    locate("git", &paths)
}

/// Finder starts apps with a minimal PATH. Include known CLI locations and
/// the desktop app's packaged CLI. A fresh lookup also sees new installations.
pub(super) fn installed() -> Installed {
    let mut paths: Vec<_> = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .filter(|dir| dir.is_absolute())
        .collect();
    if let Some(home) = dirs::home_dir() {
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
    paths.retain(|p| p.is_absolute());
    Installed {
        claude: locate("claude", &paths),
        codex: locate("codex", &paths),
        path: std::env::join_paths(paths).ok(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
