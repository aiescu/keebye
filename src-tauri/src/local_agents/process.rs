//! Own the child until it has been reaped. The cancellation handle is weak:
//! even a worker unwind or a failure to spawn a pipe reader tears down the
//! whole process group. Never issue a late kill against a recycled PID.
use std::io;
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, ExitStatus};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

struct ChildState {
    child: Child,
    reaped: bool,
    stopped: bool,
}

impl ChildState {
    fn stop(&mut self) {
        if !self.reaped && !self.stopped {
            self.stopped = true;
            kill_group(self.child.id());
            // Also stop the direct child if group termination was unavailable.
            let _ = self.child.kill();
        }
    }
}

impl Drop for ChildState {
    fn drop(&mut self) {
        if !self.reaped {
            self.stop();
            let _ = self.child.wait();
        }
    }
}

fn lock(state: &Mutex<ChildState>) -> MutexGuard<'_, ChildState> {
    state.lock().unwrap_or_else(|p| p.into_inner())
}

pub(super) struct Cancellation(Weak<Mutex<ChildState>>);

impl Cancellation {
    pub fn stop(self) {
        if let Some(state) = self.0.upgrade() {
            lock(&state).stop();
        }
    }
}

pub(super) struct Process(Arc<Mutex<ChildState>>);

pub(super) struct Budget {
    _done: mpsc::Sender<()>,
    expired: Arc<AtomicBool>,
}

impl Budget {
    pub fn expired(&self) -> bool {
        self.expired.load(Ordering::Acquire)
    }
}

impl Process {
    pub fn spawn(command: &mut Command) -> io::Result<Self> {
        Ok(Self(Arc::new(Mutex::new(ChildState {
            child: command.spawn()?,
            reaped: false,
            stopped: false,
        }))))
    }

    pub fn cancellation(&self) -> Cancellation {
        Cancellation(Arc::downgrade(&self.0))
    }

    /// An extra review has a wall-clock bound even if its CLI never closes
    /// stdout. Dropping the sender wakes the timer immediately on early exit.
    pub fn limit(&self, duration: Duration) -> io::Result<Budget> {
        let (_done, receiver) = mpsc::channel();
        let budget = Budget {
            _done,
            expired: Arc::new(AtomicBool::new(false)),
        };
        let expired = Arc::clone(&budget.expired);
        let child = self.cancellation();
        std::thread::Builder::new()
            .name("keebye-agent-limit".into())
            .spawn(move || {
                if matches!(
                    receiver.recv_timeout(duration),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ) {
                    expired.store(true, Ordering::Release);
                    child.stop();
                }
            })?;
        Ok(budget)
    }

    pub fn pipes(&self) -> Option<(ChildStdin, ChildStdout, ChildStderr)> {
        let child = &mut lock(&self.0).child;
        Some((
            child.stdin.take()?,
            child.stdout.take()?,
            child.stderr.take()?,
        ))
    }

    pub fn wait(&self) -> io::Result<ExitStatus> {
        // The CLI can close stdout before it exits. Never hold the stop
        // lock in a blocking wait while cancellation may still be requested.
        loop {
            {
                let mut state = lock(&self.0);
                if let Some(status) = state.child.try_wait()? {
                    state.reaped = true;
                    return Ok(status);
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

#[cfg(unix)]
fn kill_group(pid: u32) {
    if let Ok(pid) = i32::try_from(pid) {
        if pid > 1 {
            // SAFETY: every tracked child leads a distinct process group.
            unsafe {
                libc::kill(-pid, libc::SIGKILL);
            }
        }
    }
}

#[cfg(windows)]
fn kill_group(pid: u32) {
    use std::os::windows::process::CommandExt;
    use std::path::PathBuf;
    use std::process::Stdio;
    use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut system = [0u16; 32768];
    // SAFETY: Win32 writes within the supplied system directory buffer.
    let len = unsafe { GetSystemDirectoryW(Some(&mut system)) } as usize;
    if len == 0 || len >= system.len() || pid == 0 {
        return;
    }
    let exe = PathBuf::from(String::from_utf16_lossy(&system[..len])).join("taskkill.exe");
    let _ = Command::new(exe)
        .args(["/T", "/F", "/PID", &pid.to_string()])
        .creation_flags(0x0800_0000)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}
