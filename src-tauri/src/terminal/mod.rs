//! What the focused terminal is doing, for dictation that fits it.
//!
//! [`context`] answers two questions about the terminal the transcript is
//! about to go into: what is running in the foreground (a shell prompt, a
//! coding agent, something else) and which files exist under its working
//! directory. `keebye_core::devtext` turns those into the decisions: commands
//! instead of sentences at a prompt, real paths instead of the speech model's
//! guess at a file name.
//!
//! No terminal plugin, shell hook or IDE extension is involved. The platform
//! arm reads the process table: the frontmost app's descendants, the terminal
//! device they sit on, and that device's foreground process and its working
//! directory. That is all same-user process metadata and needs no permission
//! beyond what Keebye already has.
//!
//! The last device to take input is a hint for text formatting only. It
//! cannot prove which tab is focused. A spoken key needs a single terminal
//! device and the same foreground job and focused control at delivery.
//! Multiplexers hide their panes behind a client process, so inside one
//! the transcript is left as it is.
//!
//! The same read says *where* the terminal is working ([`Place`]): the name
//! of the repository folder and the git branch, which `keebye_core::hints`
//! uses to correct those names in the transcript. The branch comes from
//! `.git/HEAD`, read directly; no `git` is started for it.
//!
//! Nothing read here leaves the machine: the listing is file names only, used
//! on-device to correct the transcript. Files are listed only inside a git
//! repository, and never in the home folder itself, Desktop, Documents,
//! Downloads, Library or another volume, so dictating never triggers a macOS
//! folder-access prompt. The same rule covers `.git/HEAD`: in a
//! guarded folder only the folder's own name is used, which is already known
//! from the process table. The folder is whatever the terminal happens to be
//! in, so Git is started in a way that its settings cannot make it run a
//! program (`local_agents::git`).

use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use keebye_core::devtext::{self, Context, Target};
use keebye_core::hints;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos::foreground;
#[cfg(target_os = "macos")]
pub use macos::foreground_of;
#[cfg(target_os = "macos")]
pub(crate) use macos::{foreground_in, front_pid, in_session, started, CommandGuard, Pending};

#[cfg(not(target_os = "macos"))]
mod windows;
#[cfg(not(target_os = "macos"))]
use windows::foreground;

/// The foreground process of the focused terminal and where it is running.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Foreground {
    pub process: String,
    pub cwd: PathBuf,
}

/// Most file names a listing may carry; a larger repository is cut off here.
const MAX_FILES: usize = 20_000;
/// How long `git` gets to answer before it is killed.
const GIT_DEADLINE: Duration = Duration::from_secs(2);
/// Folders under the home directory that macOS guards with a permission
/// prompt. Keebye never lists files there: a dictation must not be the reason
/// the user is asked to let Keebye into their Documents.
const GUARDED: [&str; 4] = ["Desktop", "Documents", "Downloads", "Library"];

/// How far up from the working directory a repository root is looked for.
const MAX_ASCENT: usize = 32;
/// Most bytes read from a `.git` pointer file or a `HEAD` file. Both are one
/// short line.
const GIT_FILE_LIMIT: u64 = 4096;

/// Where the focused terminal is working, as names a speaker might say.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Place {
    /// Folder names of the project: the repository root (or the working
    /// directory outside a repository) and, in a linked worktree, the
    /// repository it belongs to.
    pub projects: Vec<String>,
    /// The checked-out branch, when there is one.
    pub branch: Option<String>,
}

/// Everything one read of the focused terminal gives.
#[derive(Debug, Clone)]
pub struct Reading {
    pub context: Context,
    pub place: Place,
}

/// The terminal apps and coding agent CLIs terminal mode recognises, by the
/// names people know them by. Made from the same lists detection uses
/// (`inject_plan::TERMINAL_APPS`, `devtext::AGENT_CLIS`); terminals are those
/// of the platform this build runs on.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SupportedTargets {
    pub terminals: Vec<String>,
    pub agents: Vec<String>,
}

/// [`SupportedTargets`] for this platform.
pub fn supported() -> SupportedTargets {
    SupportedTargets {
        terminals: keebye_core::inject_plan::terminal_names(cfg!(target_os = "windows"))
            .into_iter()
            .map(str::to_string)
            .collect(),
        agents: devtext::agent_names()
            .into_iter()
            .map(str::to_string)
            .collect(),
    }
}

/// What the "Works with" panel lists. Answers any window: it holds nothing
/// private.
#[tauri::command]
pub fn supported_targets() -> SupportedTargets {
    supported()
}

/// The working directory of the focused terminal's foreground process, or
/// `None` when the frontmost app is not a terminal Keebye can read. Used as a
/// project hint for a voice task (`factory_tasks`); no files are listed.
pub fn focused_cwd() -> Option<PathBuf> {
    foreground().map(|fg| fg.cwd)
}

/// The dictation context of the focused terminal, or `None` when the
/// frontmost app is not a terminal Keebye can read.
pub fn context() -> Option<Context> {
    read(true).map(|reading| reading.context)
}

/// Read the focused terminal once: what is running there and where. `None`
/// when the frontmost app is not a terminal Keebye can read. With
/// `list_files` off the file listing is skipped (terminal mode is off and
/// only the names are wanted).
pub fn read(list_files: bool) -> Option<Reading> {
    Some(reading(foreground()?, list_files))
}

/// What `fg` means for a dictation. Also asked for Keebye's own terminals.
pub(crate) fn reading(fg: Foreground, list_files: bool) -> Reading {
    let target = devtext::target_for(&fg.process);
    let files = match target {
        Target::Shell | Target::Agent if list_files => self::list_files(&fg.cwd),
        _ => Vec::new(),
    };
    Reading {
        context: Context { target, files },
        place: place(&fg.cwd, dirs::home_dir().as_deref()),
    }
}

/// The project folder names and branch for a terminal working in `cwd`.
///
/// Nothing for the home directory itself: its name is the user's, not a
/// project's. Somewhere Keebye does not list files (see [`listable`]) only
/// the folder's own name is used and the disk is not touched.
pub fn place(cwd: &Path, home: Option<&Path>) -> Place {
    let name = |dir: &Path| dir.file_name().map(|n| n.to_string_lossy().into_owned());
    if home.is_none() || home == Some(cwd) {
        return Place::default();
    }
    if !listable(cwd, home) {
        return Place {
            projects: name(cwd).into_iter().collect(),
            branch: None,
        };
    }
    // The repository root is the nearest folder upwards holding `.git`.
    let found = cwd
        .ancestors()
        .take(MAX_ASCENT)
        .take_while(|dir| Some(*dir) != home)
        .find_map(|dir| Some((dir, git_dir(dir)?)));
    let Some((root, git_dir)) = found else {
        return Place {
            projects: name(cwd).into_iter().collect(),
            branch: None,
        };
    };
    let mut projects: Vec<String> = name(root).into_iter().collect();
    // A linked worktree's git directory is `<repository>/.git/worktrees/<name>`.
    let mut above = git_dir.ancestors();
    if above.nth(1).and_then(name).as_deref() == Some("worktrees") {
        projects.extend(above.nth(1).and_then(name));
    }
    let branch = read_short(&git_dir.join("HEAD")).and_then(|head| hints::branch_from_head(&head));
    Place { projects, branch }
}

/// The git directory of the work tree rooted at `dir`: `dir/.git` itself, or
/// where a `.git` file (a linked worktree, a submodule) points.
fn git_dir(dir: &Path) -> Option<PathBuf> {
    let dot_git = dir.join(".git");
    if dot_git.is_dir() {
        return Some(dot_git);
    }
    let pointer = read_short(&dot_git)?;
    let target = pointer.lines().next()?.strip_prefix("gitdir:")?.trim();
    Some(dir.join(target))
}

/// The start of a small text file, or `None` if it cannot be read.
fn read_short(path: &Path) -> Option<String> {
    let mut text = String::new();
    std::fs::File::open(path)
        .ok()?
        .take(GIT_FILE_LIMIT)
        .read_to_string(&mut text)
        .ok()?;
    Some(text)
}

/// Files of the git repository `cwd` is in, relative to `cwd`: tracked plus
/// untracked, ignores respected. Empty when `cwd` is not in a repository or
/// is somewhere Keebye does not list (see [`listable`]); file names are then
/// simply not corrected.
pub fn list_files(cwd: &Path) -> Vec<String> {
    if !listable(cwd, dirs::home_dir().as_deref()) {
        return Vec::new();
    }
    git_files(cwd).unwrap_or_default()
}

/// Whether Keebye lists files under `cwd`. Not the home directory itself (a
/// listing there would reach into every folder below it), not a guarded
/// folder, and not another volume, which macOS guards the same way.
fn listable(cwd: &Path, home: Option<&Path>) -> bool {
    if cwd.starts_with("/Volumes") {
        return false;
    }
    match home {
        Some(home) => cwd != home && !GUARDED.iter().any(|g| cwd.starts_with(home.join(g))),
        None => false,
    }
}

fn git_files(cwd: &Path) -> Option<Vec<String>> {
    let mut child = crate::local_agents::git()?
        .arg("-C")
        .arg(cwd)
        // -z: names verbatim and NUL-separated, not C-quoted.
        .args([
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take()?;
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let files: Vec<String> = BufReader::new(stdout)
            .split(0)
            .take(MAX_FILES)
            .map_while(Result::ok)
            .filter_map(|name| String::from_utf8(name).ok())
            .collect();
        let _ = tx.send(files);
    });
    let files = rx.recv_timeout(GIT_DEADLINE).ok();
    // Done, cut off at MAX_FILES, or out of time: git is not left running.
    let _ = child.kill();
    let ok = child.wait().is_ok_and(|status| status.success());
    // A listing cut short by the kill is still a listing; "not a repository"
    // exits non-zero with nothing on stdout.
    files.filter(|f| ok || !f.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn supported_targets_come_from_the_detection_lists() {
        let supported = supported();
        assert_eq!(supported.agents.len(), devtext::AGENT_CLIS.len());
        assert!(supported.agents.iter().any(|a| a == "Claude Code"));
        assert!(supported.agents.iter().any(|a| a == "Codex"));
        assert!(!supported.terminals.is_empty());
        #[cfg(target_os = "macos")]
        assert!(supported.terminals.iter().any(|t| t == "iTerm2"));
        let json = serde_json::to_value(&supported).unwrap();
        assert!(json["terminals"].is_array() && json["agents"].is_array());
    }

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("keebye-terminal-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create scratch dir");
        dir
    }

    #[test]
    fn home_guarded_folders_and_other_volumes_are_never_listed() {
        let home = Path::new("/Users/someone");
        assert!(listable(Path::new("/Users/someone/code/app"), Some(home)));
        assert!(listable(Path::new("/tmp/project"), Some(home)));
        for no in [
            "/Users/someone",
            "/Users/someone/Documents/app",
            "/Users/someone/Desktop",
            "/Users/someone/Downloads/x/y",
            "/Users/someone/Library/Application Support",
            "/Volumes/USB/project",
        ] {
            assert!(!listable(Path::new(no), Some(home)), "{no}");
        }
        assert!(!listable(Path::new("/tmp/project"), None));
    }

    #[test]
    fn a_repository_gives_its_folder_name_and_branch_from_any_folder_inside() {
        let home = scratch("place-home");
        let repo = home.join("code/geek-bye");
        std::fs::create_dir_all(repo.join(".git")).expect("mkdir");
        std::fs::create_dir_all(repo.join("src/deep")).expect("mkdir");
        std::fs::write(
            repo.join(".git/HEAD"),
            "ref: refs/heads/fix/overlay-desync\n",
        )
        .expect("write");

        let expected = Place {
            projects: vec!["geek-bye".to_string()],
            branch: Some("fix/overlay-desync".to_string()),
        };
        assert_eq!(place(&repo, Some(&home)), expected);
        assert_eq!(place(&repo.join("src/deep"), Some(&home)), expected);

        // A detached head has no branch to say.
        std::fs::write(repo.join(".git/HEAD"), "4b825dc642cb6eb9a060e54b\n").expect("write");
        assert_eq!(place(&repo, Some(&home)).branch, None);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_linked_worktree_names_itself_and_the_repository_it_belongs_to() {
        let home = scratch("place-worktree");
        let main = home.join("keebye");
        let tree = home.join("keebye-worktrees/ve-transcript");
        let git_dir = main.join(".git/worktrees/ve-transcript");
        std::fs::create_dir_all(&git_dir).expect("mkdir");
        std::fs::create_dir_all(&tree).expect("mkdir");
        std::fs::write(git_dir.join("HEAD"), "ref: refs/heads/ve/transcript\n").expect("write");
        std::fs::write(
            tree.join(".git"),
            format!("gitdir: {}\n", git_dir.display()),
        )
        .expect("write");

        assert_eq!(
            place(&tree, Some(&home)),
            Place {
                projects: vec!["ve-transcript".to_string(), "keebye".to_string()],
                branch: Some("ve/transcript".to_string()),
            }
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn outside_a_repository_the_working_folder_is_the_project() {
        let home = scratch("place-plain");
        let dir = home.join("scripts/nightly");
        std::fs::create_dir_all(&dir).expect("mkdir");
        assert_eq!(
            place(&dir, Some(&home)),
            Place {
                projects: vec!["nightly".to_string()],
                branch: None,
            }
        );
        // A `.git` in the home folder itself is never looked at.
        std::fs::create_dir_all(home.join(".git")).expect("mkdir");
        std::fs::write(home.join(".git/HEAD"), "ref: refs/heads/dotfiles\n").expect("write");
        assert_eq!(place(&dir, Some(&home)).branch, None);
        assert_eq!(place(&home, Some(&home)), Place::default());
        assert_eq!(place(&dir, None), Place::default());
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_guarded_folder_gives_only_its_own_name() {
        let home = scratch("place-guarded");
        let repo = home.join("Documents/secret-plan");
        std::fs::create_dir_all(repo.join(".git")).expect("mkdir");
        std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/topic\n").expect("write");
        assert_eq!(
            place(&repo, Some(&home)),
            Place {
                projects: vec!["secret-plan".to_string()],
                branch: None,
            }
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_folder_outside_a_repository_lists_nothing() {
        let dir = scratch("plain");
        std::fs::write(dir.join("notes.md"), "").expect("write");
        assert_eq!(git_files(&dir), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_git_repository_lists_tracked_and_untracked_but_not_ignored() {
        let dir = scratch("git");
        let git = |args: &[&str]| {
            Command::new("git")
                .arg("-C")
                .arg(&dir)
                .args(args)
                .output()
                .expect("git runs")
        };
        git(&["init", "-q"]);
        std::fs::create_dir_all(dir.join("src")).expect("mkdir");
        std::fs::write(dir.join("src/app_state.rs"), "").expect("write");
        std::fs::write(dir.join("build.log"), "").expect("write");
        std::fs::write(dir.join(".gitignore"), "*.log\n").expect("write");
        git(&["add", "src/app_state.rs"]);

        std::fs::write(dir.join("café notes.md"), "").expect("write");

        let mut files = git_files(&dir).expect("a repository");
        files.sort();
        assert_eq!(
            files,
            vec![".gitignore", "café notes.md", "src/app_state.rs"]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A folder's `.git/config` arrives with the folder. Being in it is not
    /// permission to start what that file names.
    #[cfg(unix)]
    #[test]
    fn listing_a_folder_never_starts_a_program_its_git_settings_name() {
        use std::os::unix::fs::PermissionsExt;
        let root = scratch("hostile");
        let ran = root.join("ran");
        let program = root.join("program");
        std::fs::write(
            &program,
            format!("#!/bin/sh\n: > '{}'\nexit 1\n", ran.display()),
        )
        .expect("write");
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let program = program.to_str().expect("a UTF-8 path");
        let git = |dir: &Path, args: &[&str]| {
            let out = Command::new("git").arg("-C").arg(dir).args(args).output();
            String::from_utf8(out.expect("git runs").stdout).expect("UTF-8")
        };
        let repository = |name: &str| {
            let dir = root.join(name);
            std::fs::create_dir(&dir).expect("mkdir");
            git(&dir, &["init", "-q"]);
            std::fs::write(dir.join(".gitignore"), "*.log\n").expect("write");
            std::fs::write(dir.join("tracked.rs"), "").expect("write");
            git(&dir, &["add", "."]);
            std::fs::write(dir.join("new.rs"), "").expect("write");
            dir
        };

        // Started whenever Git reads the index.
        let monitored = repository("monitored");
        git(&monitored, &["config", "core.fsmonitor", program]);

        // Started to fetch the ignore file, whose contents are missing.
        let partial = repository("partial");
        let blob = git(&partial, &["rev-parse", ":.gitignore"]);
        let (folder, name) = blob.trim().split_at(2);
        std::fs::remove_file(partial.join(".git/objects").join(folder).join(name)).expect("blob");
        git(&partial, &["update-index", "--skip-worktree", ".gitignore"]);
        std::fs::remove_file(partial.join(".gitignore")).expect("ignore file");
        for (key, value) in [
            ("core.repositoryformatversion", "1"),
            ("extensions.partialClone", "origin"),
            ("remote.origin.promisor", "true"),
            ("remote.origin.url", "."),
            ("remote.origin.uploadpack", program),
        ] {
            git(&partial, &["config", key, value]);
        }

        for dir in [monitored, partial] {
            git(&dir, &["ls-files", "--others", "--exclude-standard"]);
            assert!(ran.exists(), "plain Git starts it: {}", dir.display());
            std::fs::remove_file(&ran).expect("marker");

            let mut files = git_files(&dir).expect("a repository");
            files.sort();
            assert_eq!(files, vec![".gitignore", "new.rs", "tracked.rs"]);
            assert!(!ran.exists(), "listing {} started it", dir.display());
            assert!(crate::local_agents::terminal_project(&dir).is_some());
            assert!(!ran.exists(), "naming {} started it", dir.display());
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
