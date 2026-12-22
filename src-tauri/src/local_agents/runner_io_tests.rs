//! Self-spawning fixtures only. No installed agent, credentials or repository.
use super::{exchange, Process, Turn, REVIEW_EXPIRED, STOPPED};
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
    assert_eq!(result.unwrap_err(), REVIEW_EXPIRED);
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
    assert_eq!(result.unwrap_err(), STOPPED);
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

#[test]
fn bounded_exchange_preserves_oversized_event_and_diagnostic_flags() {
    let process = launch("large");
    let stale = process.cancellation();
    let mut ready = false;
    let (hint, incomplete) = exchange(
        process,
        &Turn::Task("fixture"),
        || Ok("fixture".repeat(100_000)),
        |line| {
            ready |= line.ends_with(READY);
            Ok(())
        },
    )
    .unwrap();
    assert!(ready && incomplete && hint.contains("Sign in"));
    // The job has settled. A stale cancellation handle no longer has a target.
    stale.stop();
}
