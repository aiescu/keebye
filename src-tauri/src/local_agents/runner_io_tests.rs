//! Self-spawning fixtures only. No installed agent, credentials or repository.
use super::{exchange, Halt, Process, Turn, REVIEW_EXPIRED, STOPPED};
use std::io::{self, Read, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

const ROLE: &str = "KEEBYE_TEST_INHERITED_PIPE";
const READY: &[u8] = b"fixture ready\n";

fn fixture(role: &str) -> Command {
    // libtest names omit the crate component of module_path!().
    let (_, module) = module_path!().split_once("::").unwrap();
    let mut command = Command::new(std::env::current_exe().unwrap());
    command
        .args(["--exact", &format!("{module}::pipe_fixture"), "--nocapture"])
        .env(ROLE, role);
    command
}

#[test]
fn pipe_fixture() {
    let Ok(role) = std::env::var(ROLE) else {
        return;
    };
    if role == "helper" {
        // Finite even if the group cleanup regresses.
        thread::sleep(Duration::from_secs(6));
        return;
    }
    #[cfg(unix)]
    if let Some((role, marker)) = role.split_once(' ') {
        return session_fixture(role, marker);
    }
    io::copy(&mut io::stdin(), &mut io::sink()).unwrap();
    if role == "large" {
        io::stdout().write_all(&vec![b'x'; 1_048_577]).unwrap();
        println!();
        eprintln!("Authentication required");
    } else {
        let mut helper = fixture("helper");
        helper.stdin(Stdio::null());
        match role.as_str() {
            "stderr" => helper.stdout(Stdio::null()).stderr(Stdio::inherit()),
            "stdout" => helper.stdout(Stdio::inherit()).stderr(Stdio::null()),
            _ => panic!("unexpected fixture"),
        };
        // Deliberately leave exactly one pipe with the helper after exit.
        #[allow(clippy::zombie_processes)] // The group owner must stop it after we exit.
        let _helper = helper.spawn().unwrap();
    }
    io::stdout().write_all(READY).unwrap();
    io::stdout().flush().unwrap();
    std::process::exit(0);
}

/// How long a command works before it leaves its last mark.
#[cfg(unix)]
const WORK: Duration = Duration::from_secs(2);

/// A tool that runs a command in its own session, which runs another in one
/// more. Only the innermost leaves marks. Finite even if it is never stopped.
#[cfg(unix)]
fn session_fixture(role: &str, marker: &str) {
    match role {
        "tool" => drop(in_own_session("command", marker).status().unwrap()),
        "command" => drop(in_own_session("writer", marker).status().unwrap()),
        "writer" => {
            std::fs::write(marker, "started").unwrap();
            thread::sleep(WORK);
            std::fs::write(marker, "finished").unwrap();
        }
        _ => panic!("unexpected fixture"),
    }
}

#[cfg(unix)]
fn in_own_session(role: &str, marker: &str) -> Command {
    use std::os::unix::process::CommandExt;
    let mut command = fixture(&format!("{role} {marker}"));
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: setsid is async-signal-safe and takes no memory.
    unsafe {
        command.pre_exec(|| match libc::setsid() {
            -1 => Err(io::Error::last_os_error()),
            _ => Ok(()),
        })
    };
    command
}

fn launch(role: &str) -> Process {
    let mut cmd = fixture(role);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    Process::spawn(&mut cmd).unwrap()
}

#[test]
fn review_deadline_bounds_a_helper_holding_only_stderr() {
    let process = launch("stderr");
    let start = Instant::now();
    let deadline = start + Duration::from_secs(2);
    let mut ready = false;
    let result = exchange(
        process,
        &Turn::Review {
            deadline,
            repair: false,
        },
        || Ok("fixture".into()),
        |line| {
            ready |= line.ends_with(READY);
            Ok(())
        },
    );
    assert!(ready, "child never announced its helper");
    assert_eq!(result.unwrap_err(), Halt::Unfinished(REVIEW_EXPIRED.into()));
    assert!(Instant::now() >= deadline && start.elapsed() < Duration::from_secs(4));
}

#[test]
fn cancel_after_cli_exit_interrupts_a_helper_holding_only_stderr() {
    let process = launch("stderr");
    let stop = process.cancellation();
    let (send, ready) = mpsc::channel();
    let canceller = thread::spawn(move || {
        ready.recv_timeout(Duration::from_secs(4)).unwrap();
        // Leave the original supervisor time to observe EOF and reap.
        thread::sleep(Duration::from_millis(200));
        stop.stop();
    });
    let started = Instant::now();
    let result = exchange(
        process,
        &Turn::Task("fixture"),
        || Ok("fixture".into()),
        |line| {
            if line.ends_with(READY) {
                send.send(()).unwrap();
            }
            Ok(())
        },
    );
    canceller.join().unwrap();
    assert_eq!(result.unwrap_err(), Halt::Unfinished(STOPPED.into()));
    assert!(started.elapsed() < Duration::from_secs(4));
}

#[test]
fn dropping_supervisor_terminates_the_stdout_holder() {
    let process = launch("stdout");
    let (stdin, mut stdout, stderr) = process.pipes().unwrap();
    drop(stdin);
    #[cfg(windows)]
    {
        // A Windows descendant can inherit the original pipe handle even
        // with its standard error redirected. Wait on the wrapper itself.
        // Its private job must still own the helper after the wrapper exits.
        assert!(process.wait().unwrap().success());
        drop(stderr);
    }
    #[cfg(not(windows))]
    {
        // Keep the leader unreaped so the process-group ID stays reserved.
        let mut stderr = stderr;
        io::copy(&mut stderr, &mut io::sink()).unwrap();
    }
    let (send, done) = mpsc::channel();
    let reader = thread::spawn(move || {
        let mut output = Vec::new();
        stdout.read_to_end(&mut output).unwrap();
        let _ = send.send(output);
    });
    assert!(matches!(
        done.recv_timeout(Duration::from_millis(100)),
        Err(mpsc::RecvTimeoutError::Timeout)
    ));
    drop(process);
    let output = done.recv_timeout(Duration::from_secs(3)).unwrap();
    assert!(output.windows(READY.len()).any(|s| s == READY));
    reader.join().unwrap();
}

/// Codex starts each command in its own session, out of the tool's group.
#[cfg(unix)]
#[test]
fn stopping_a_tool_stops_its_commands_in_other_sessions_and_nothing_else() {
    let dir = std::env::temp_dir().join(format!("keebye-agent-sessions-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mark = |name: &str| dir.join(name).to_str().unwrap().to_owned();
    let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap_or_default();
    let started = |name: &str| {
        let deadline = Instant::now() + Duration::from_secs(20);
        while read(name) != "started" {
            assert!(Instant::now() < deadline, "{name} never started");
            thread::sleep(Duration::from_millis(10));
        }
    };
    // The same command, started by someone else.
    let mut other = in_own_session("command", &mark("other")).spawn().unwrap();
    started("other");
    let task = launch(&format!("tool {}", mark("task")));
    started("task");

    task.cancellation().stop();
    thread::sleep(WORK + Duration::from_millis(500));
    assert!(other.wait().unwrap().success());
    assert_eq!(read("other"), "finished");
    assert_eq!(read("task"), "started", "it kept working after the stop");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn bounded_exchange_preserves_oversized_event_and_diagnostic_flags() {
    let process = launch("large");
    let stale = process.cancellation();
    let mut ready = false;
    let end = exchange(
        process,
        &Turn::Task("fixture"),
        || Ok("fixture".repeat(100_000)),
        |line| {
            ready |= line.ends_with(READY);
            Ok(())
        },
    )
    .unwrap();
    assert!(ready && end.finished && end.incomplete && end.printed.hint().contains("Sign in"));
    // The job has settled. A stale cancellation handle no longer has a target.
    stale.stop();
}
