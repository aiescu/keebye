//! One program with one input and one stream of events, for a task and for a
//! chat.
use super::command::{self, Printed};
use super::process::Process;
use std::io::{BufReader, Write};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

pub(crate) const STOPPED: &str = "The task was stopped before the agent could continue.";
pub(crate) const IO_FAILED: &str = "Keebye couldn't read the agent's response.";

/// How the program ended once it had nothing more to say.
#[derive(Debug)]
pub(crate) struct End {
    /// It read its input and left without an error.
    pub finished: bool,
    /// Part of its output was lost.
    pub incomplete: bool,
    /// What it wrote to standard error.
    pub printed: Printed,
}

/// Keep the group leader unreaped until every pipe has closed. A helper can
/// inherit any one of them after the CLI exits. Only the supervisor may update
/// a job, so a reader that outlives cancellation cannot publish a late result.
pub(crate) fn exchange<H: From<String>>(
    process: Process,
    remaining: impl Fn() -> Result<Option<Duration>, String>,
    input: impl FnOnce() -> Result<String, String>,
    mut observe: impl FnMut(&[u8]) -> Result<(), H>,
) -> Result<End, H> {
    let failed = || H::from(IO_FAILED.to_owned());
    enum Pipe {
        Line(Vec<u8>),
        End(std::io::Result<bool>),
        Written(bool),
        Printed(Printed),
    }

    // Kept until the end: the program is stopped when its time is over.
    let _budget = remaining()?
        .map(|left| process.limit(left))
        .transpose()
        .map_err(|_| failed())?;
    let (mut stdin, stdout, stderr) = process.pipes().ok_or_else(failed)?;
    // Backpressure keeps a chatty agent from buffering unbounded output.
    let (input_tx, rx) = mpsc::sync_channel(1);
    let diagnostics = input_tx.clone();
    thread::Builder::new()
        .name("keebye-agent-err".into())
        .spawn(move || {
            let _ = diagnostics.send(Pipe::Printed(Printed::read(stderr)));
        })
        .map_err(|_| failed())?;
    let output = input_tx.clone();
    thread::Builder::new()
        .name("keebye-agent-out".into())
        .spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut incomplete = false;
            loop {
                let mut line = Vec::new();
                match command::next_event(&mut reader, &mut line, &mut incomplete) {
                    Ok(true) => {
                        if output.send(Pipe::Line(line)).is_err() {
                            break;
                        }
                    }
                    end => {
                        let _ = output.send(Pipe::End(end.map(|_| incomplete)));
                        break;
                    }
                }
            }
        })
        .map_err(|_| failed())?;
    let input = input()?;
    remaining()?;
    thread::Builder::new()
        .name("keebye-agent-in".into())
        .spawn(move || {
            let written = stdin.write_all(input.as_bytes()).is_ok();
            drop(stdin);
            let _ = input_tx.send(Pipe::Written(written));
        })
        .map_err(|_| failed())?;

    let mut written = false;
    let mut printed = None;
    let mut incomplete = None;
    loop {
        // A pipe may even escape the process group. Never join a blocked
        // reader or writer on the cancellation or deadline path.
        let interval = Duration::from_millis(100);
        let stopped = process.stopped();
        let wait = remaining()?.unwrap_or(interval).min(interval);
        if stopped {
            return Err(STOPPED.to_owned().into());
        }
        match rx.recv_timeout(wait) {
            Ok(Pipe::Line(line)) => observe(&line)?,
            Ok(Pipe::End(result)) => incomplete = Some(result.map_err(|_| failed())?),
            Ok(Pipe::Printed(all)) => printed = Some(all),
            Ok(Pipe::Written(ok)) => written = ok,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    let status = process.wait().map_err(|_| failed())?;
    remaining()?;
    if process.stopped() {
        return Err(STOPPED.to_owned().into());
    }
    Ok(End {
        finished: status.success() && written,
        incomplete: incomplete.ok_or_else(failed)?,
        printed: printed.ok_or_else(failed)?,
    })
}
