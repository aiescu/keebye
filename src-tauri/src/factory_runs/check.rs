//! The check of a run: one command that the person wrote, in the project
//! folder, after a finished round. No shell reads it, and nothing that an agent
//! wrote ever becomes a part of it.
//!
//! It runs the project's own code, so it can do what that code can do. That is
//! why it only exists where the person has set it.

use std::ffi::OsStr;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use keebye_core::run_limits;

use crate::local_agents::process::{Cancellation, Process};

/// A check that takes longer has failed.
const LONGEST: Duration = Duration::from_secs(10 * 60);
/// Kept of the output while it runs. Only its end is ever used.
const KEPT: usize = 64 * 1024;
/// What it left in the background may hold its output open.
const LAST_WORDS: Duration = Duration::from_millis(500);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Passed,
    /// How it failed, to follow "It", and the end of what it printed.
    Failed {
        how: String,
        output: String,
    },
    /// It never ran. Says why.
    NotRun(String),
    /// Keebye stopped it, because its terminal is gone.
    Stopped,
}

/// A check that runs for a terminal, and the means to stop it.
#[derive(Default)]
pub(crate) struct Ticket(Mutex<Way>);

#[derive(Default)]
enum Way {
    #[default]
    Starting,
    Running(Cancellation),
    Stopped,
}

impl Ticket {
    fn way(&self) -> MutexGuard<'_, Way> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn started(&self, cancel: Cancellation) {
        let mut way = self.way();
        if matches!(*way, Way::Stopped) {
            drop(way);
            cancel.stop();
        } else {
            *way = Way::Running(cancel);
        }
    }

    /// Ends the program and what it started. Blocks for up to a second.
    pub fn stop(&self) {
        let before = std::mem::replace(&mut *self.way(), Way::Stopped);
        if let Way::Running(cancel) = before {
            cancel.stop();
        }
    }
}

/// Runs the check away from here. `ended` hears how it went.
pub(crate) fn start(
    check: String,
    folder: PathBuf,
    ended: impl FnOnce(&Arc<Ticket>, Outcome) + Send + 'static,
) -> std::io::Result<Arc<Ticket>> {
    let ticket = Arc::new(Ticket::default());
    let own = ticket.clone();
    std::thread::Builder::new()
        .name("keebye-check".into())
        .spawn(move || {
            let outcome = run(&check, &folder, LONGEST, |cancel| own.started(cancel));
            ended(&own, outcome);
        })?;
    Ok(ticket)
}

/// Whether Keebye can run this check here at all.
pub(crate) fn try_out(check: &str, folder: &Path) -> Result<(), String> {
    let path = crate::local_agents::search_path();
    prepare(check, folder, path.as_deref()).map(drop)
}

/// Runs the check and waits for its end. `started` gets the means to stop it.
fn run(
    check: &str,
    folder: &Path,
    longest: Duration,
    started: impl FnOnce(Cancellation),
) -> Outcome {
    let command = match prepare(check, folder, crate::local_agents::search_path().as_deref()) {
        Ok(command) => command,
        Err(why) => return Outcome::NotRun(why),
    };
    carry_out(command, longest, started)
}

fn prepare(check: &str, folder: &Path, path: Option<&OsStr>) -> Result<Command, String> {
    let words = run_limits::command(check)?;
    let program = find(&words.program, folder, path).ok_or_else(|| {
        format!(
            "Keebye cannot find {}. Write its whole path, or name a script of your project that begins with ./",
            words.program
        )
    })?;
    // Nothing in the project gets into the PATH.
    let path = match program.starts_with(folder) {
        true => path.map(OsStr::to_owned),
        false => crate::local_agents::path_for(&program, path),
    };
    let mut command = Command::new(program);
    command.args(&words.args).current_dir(folder);
    if let Some(path) = path {
        command.env("PATH", path);
    }
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("KEEBYE_") {
            command.env_remove(name);
        }
    }
    for name in crate::local_agents::command::INHERITED_GIT {
        command.env_remove(name);
    }
    // Test programs watch for changes in a terminal and never end there.
    command.env("CI", "1");
    command.env("GIT_TERMINAL_PROMPT", "0");
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    Ok(command)
}

/// A path is taken from the project folder. A bare name is looked up where
/// programs are, never in the project: a file there must not stand in for one.
fn find(program: &str, folder: &Path, path: Option<&OsStr>) -> Option<PathBuf> {
    let named = Path::new(program);
    if program.contains(std::path::is_separator) {
        return runnable(&folder.join(named));
    }
    std::env::split_paths(path?)
        .filter(|dir| dir.is_absolute() && !dir.starts_with(folder))
        .find_map(|dir| runnable(&dir.join(named)))
}

#[cfg(unix)]
fn runnable(program: &Path) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let file = program.metadata().ok()?;
    (file.is_file() && file.permissions().mode() & 0o111 != 0).then(|| program.to_owned())
}

/// npm and its like are batch files on Windows. The standard library passes
/// arguments to those safely, or refuses them.
#[cfg(windows)]
fn runnable(program: &Path) -> Option<PathBuf> {
    let mut names = vec![program.to_owned()];
    if program.extension().is_none() {
        names = [".exe", ".cmd", ".bat"]
            .map(|end| {
                let mut name = program.as_os_str().to_owned();
                name.push(end);
                PathBuf::from(name)
            })
            .to_vec();
    }
    names.into_iter().find(|name| name.is_file())
}

fn carry_out(
    mut command: Command,
    longest: Duration,
    started: impl FnOnce(Cancellation),
) -> Outcome {
    let failed =
        |error: std::io::Error| Outcome::NotRun(format!("The check did not start: {error}"));
    let process = match Process::spawn(&mut command) {
        Ok(process) => process,
        Err(error) => return failed(error),
    };
    let limit = match process.limit(longest) {
        Ok(limit) => limit,
        Err(error) => return failed(error),
    };
    started(process.cancellation());
    let kept = Arc::new(Mutex::new(Vec::new()));
    let mut readers = Vec::new();
    if let Some((input, output, errors)) = process.pipes() {
        // It reads an end at once instead of waiting for an answer.
        drop(input);
        readers.push(keep(output, kept.clone()));
        readers.push(keep(errors, kept.clone()));
    }
    let status = process.wait();
    let late = limit.expired();
    let until = Instant::now() + LAST_WORDS;
    while Instant::now() < until && readers.iter().any(|reader| !reader.is_finished()) {
        std::thread::sleep(Duration::from_millis(10));
    }
    let output = {
        let kept = kept.lock().unwrap_or_else(|p| p.into_inner());
        run_limits::tail(&String::from_utf8_lossy(&kept))
    };
    let how = match status {
        Ok(status) if status.success() => return Outcome::Passed,
        _ if late => format!("took longer than {}", spoken(longest)),
        _ if process.stopped() => return Outcome::Stopped,
        Ok(status) => match status.code() {
            Some(code) => format!("failed with exit code {code}"),
            None => "was ended by the system".into(),
        },
        Err(error) => return failed(error),
    };
    Outcome::Failed { how, output }
}

fn spoken(time: Duration) -> String {
    match time.as_secs() {
        seconds @ 0..60 => format!("{seconds} seconds"),
        seconds => format!("{} minutes", seconds / 60),
    }
}

fn keep(
    mut from: impl Read + Send + 'static,
    kept: Arc<Mutex<Vec<u8>>>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut piece = [0; 8192];
        while let Ok(count @ 1..) = from.read(&mut piece) {
            let mut kept = kept.lock().unwrap_or_else(|p| p.into_inner());
            kept.extend_from_slice(&piece[..count]);
            let extra = kept.len().saturating_sub(KEPT);
            kept.drain(..extra);
        }
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    const SOON: Duration = Duration::from_secs(30);

    fn project(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("keebye-check-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.canonicalize().unwrap()
    }

    fn script(dir: &Path, name: &str, text: &str) {
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{text}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn check(folder: &Path, text: &str) -> Outcome {
        run(text, folder, SOON, |_| {})
    }

    #[test]
    fn a_check_runs_in_the_project_and_its_exit_code_decides() {
        let dir = project("exit");
        script(
            &dir,
            "ok.sh",
            "test -f ok.sh && test \"$1\" = 'two words' && test -z \"$2\"",
        );
        assert_eq!(check(&dir, "./ok.sh 'two words'"), Outcome::Passed);
        script(&dir, "bad.sh", "echo out; echo err >&2; exit 3");
        let Outcome::Failed { how, output } = check(&dir, "./bad.sh") else {
            panic!("passed");
        };
        assert_eq!(how, "failed with exit code 3");
        assert!(output.contains("out") && output.contains("err"));
    }

    /// Words of an agent can be file names, never commands.
    #[test]
    fn no_shell_reads_the_check() {
        let dir = project("shell");
        script(&dir, "ok.sh", "exit 0");
        assert!(matches!(
            check(&dir, "./ok.sh; touch evil"),
            Outcome::NotRun(_)
        ));
        script(&dir, "print.sh", "printf '%s' \"$1\"; exit 1");
        let Outcome::Failed { output, .. } = check(&dir, "./print.sh '$(touch evil) `touch evil`'")
        else {
            panic!("passed");
        };
        assert_eq!(output, "$(touch evil) `touch evil`");
        assert!(!dir.join("evil").exists());
    }

    #[test]
    fn a_file_in_the_project_never_stands_in_for_a_program() {
        let dir = project("stand-in");
        script(&dir, "npm", "exit 0");
        let inside = std::env::join_paths([dir.as_path(), Path::new("relative")]).unwrap();
        assert_eq!(find("npm", &dir, Some(&inside)), None);
        assert_eq!(find("./npm", &dir, Some(&inside)), Some(dir.join("./npm")));
        assert_eq!(
            find("sh", &dir, Some("/bin".as_ref())),
            Some("/bin/sh".into())
        );
        std::fs::write(dir.join("notes.txt"), "text").unwrap();
        assert_eq!(find("./notes.txt", &dir, None), None);
        let Outcome::NotRun(why) = check(&dir, "no-such-program-here") else {
            panic!("ran");
        };
        assert!(why.starts_with("Keebye cannot find no-such-program-here."));
    }

    /// "npm" is a script that starts "node", and each Node has its own npm.
    #[test]
    fn a_program_of_a_check_finds_what_stands_next_to_it() {
        let (dir, tools) = (project("beside"), project("beside-tools"));
        let (old, new) = (tools.join("old"), tools.join("new"));
        for bin in [&old, &new] {
            std::fs::create_dir(bin).unwrap();
        }
        script(&old, "node", "exit 1");
        script(&new, "node", "exit 0");
        script(&new, "npm", "exec node");
        let path = std::env::join_paths([&old, &new, Path::new("/bin")]).unwrap();
        let ends = |check: &str| {
            let command = prepare(check, &dir, Some(&path)).unwrap();
            carry_out(command, SOON, |_| {})
        };
        assert_eq!(ends("npm test"), Outcome::Passed);
        // A script of the project does not bring its folder along.
        script(&dir, "node", "exit 0");
        script(&dir, "check.sh", "exec node");
        assert!(matches!(ends("./check.sh"), Outcome::Failed { .. }));
    }

    #[test]
    fn a_check_gets_nothing_of_keebyes_and_no_other_repository() {
        let dir = project("surroundings");
        script(
            &dir,
            "env.sh",
            "env | grep -E '^(KEEBYE_|GIT_DIR=)' && exit 1; test \"$CI\" = 1 && ! read -r line",
        );
        assert_eq!(check(&dir, "./env.sh"), Outcome::Passed);
    }

    #[test]
    fn a_check_that_hangs_is_ended_with_everything_it_started() {
        let dir = project("hangs");
        script(
            &dir,
            "hang.sh",
            "echo begun; sleep 60 & echo $! > child; wait",
        );
        let start = Instant::now();
        let outcome = run("./hang.sh", &dir, Duration::from_secs(2), |_| {});
        let Outcome::Failed { how, output } = outcome else {
            panic!("{outcome:?}");
        };
        assert_eq!(
            (how.as_str(), output.as_str()),
            ("took longer than 2 seconds", "begun")
        );
        assert!(start.elapsed() < Duration::from_secs(20));
        let child: i32 = std::fs::read_to_string(dir.join("child"))
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        // SAFETY: signal 0 only asks whether the process exists.
        let runs = || unsafe { libc::kill(child, 0) } == 0;
        // The system may take a moment to clear away a process that has ended.
        for _ in 0..200 {
            if !runs() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!runs());
    }

    #[test]
    fn a_check_can_be_stopped() {
        let dir = project("stopped");
        script(&dir, "wait.sh", "sleep 60");
        let outcome = run("./wait.sh", &dir, SOON, |cancel| {
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(200));
                cancel.stop();
            });
        });
        assert_eq!(outcome, Outcome::Stopped);
    }

    #[test]
    fn a_check_stopped_before_it_began_ends_at_once() {
        let dir = project("early");
        script(&dir, "wait.sh", "sleep 60");
        let ticket = Ticket::default();
        ticket.stop();
        let start = Instant::now();
        let outcome = run("./wait.sh", &dir, SOON, |cancel| ticket.started(cancel));
        assert_eq!(outcome, Outcome::Stopped);
        assert!(start.elapsed() < Duration::from_secs(15));
    }

    #[test]
    fn a_check_says_how_it_went_to_whoever_started_it() {
        let dir = project("away");
        script(&dir, "ok.sh", "exit 0");
        let (tell, hear) = std::sync::mpsc::channel();
        let ticket = start("./ok.sh".into(), dir.clone(), move |own, outcome| {
            let _ = tell.send((own.clone(), outcome));
        })
        .unwrap();
        let (own, outcome) = hear.recv_timeout(SOON).unwrap();
        assert!(Arc::ptr_eq(&own, &ticket));
        assert_eq!(outcome, Outcome::Passed);
        assert_eq!(try_out("./ok.sh", &dir), Ok(()));
        assert!(try_out("./gone.sh", &dir).is_err());
    }

    /// A server that a check leaves behind holds its output open.
    #[test]
    fn what_a_check_leaves_running_does_not_hold_it_up() {
        let dir = project("leaves");
        script(
            &dir,
            "leave.sh",
            "sleep 20 & echo $! > child; echo done; exit 1",
        );
        let start = Instant::now();
        let outcome = check(&dir, "./leave.sh");
        assert!(matches!(outcome, Outcome::Failed { ref output, .. } if output == "done"));
        assert!(start.elapsed() < Duration::from_secs(15));
        let child = std::fs::read_to_string(dir.join("child")).unwrap();
        let _ = Command::new("/bin/kill").arg(child.trim()).status();
    }

    #[test]
    fn a_flood_of_output_keeps_only_its_end() {
        let dir = project("flood");
        script(
            &dir,
            "flood.sh",
            "i=0; while [ $i -lt 20000 ]; do echo \"line $i\"; i=$((i+1)); done; exit 1",
        );
        let Outcome::Failed { output, .. } = check(&dir, "./flood.sh") else {
            panic!("passed");
        };
        assert!(output.len() < 2100 && output.ends_with("line 19999"));
    }
}
