//! Own the child until it has been reaped. The cancellation handle is weak:
//! even a worker unwind or a failure to spawn a pipe reader tears down the
//! whole process group. Never issue a late kill against a recycled PID.
use std::io;
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, ExitStatus};
use std::sync::{mpsc, Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

struct ChildState {
    child: Child,
    #[cfg(windows)]
    job: job::Job,
    reaped: bool,
    stopped: bool,
}

impl ChildState {
    fn create(command: &mut Command) -> io::Result<Self> {
        #[cfg(windows)]
        let job = job::Job::new()?;
        #[cfg(windows)]
        let child = job::spawn_suspended(command)?;
        #[cfg(not(windows))]
        let child = command.spawn()?;
        Ok(Self {
            child,
            #[cfg(windows)]
            job,
            reaped: false,
            stopped: false,
        })
    }

    fn stop(&mut self) {
        if !self.reaped && !self.stopped {
            self.stopped = true;
            #[cfg(unix)]
            kill_group(self.child.id());
            #[cfg(windows)]
            self.job.stop();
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
    deadline: Instant,
}

impl Budget {
    pub fn expired(&self) -> bool {
        Instant::now() >= self.deadline
    }
}

impl Process {
    pub fn spawn(command: &mut Command) -> io::Result<Self> {
        Self::start(ChildState::create(command)?)
    }

    fn start(state: ChildState) -> io::Result<Self> {
        // Any setup error drops the state and reaps the still-suspended child.
        #[cfg(windows)]
        state.job.start(&state.child)?;
        Ok(Self(Arc::new(Mutex::new(state))))
    }

    pub fn cancellation(&self) -> Cancellation {
        Cancellation(Arc::downgrade(&self.0))
    }

    pub fn stopped(&self) -> bool {
        lock(&self.0).stopped
    }

    /// An extra review has a wall-clock bound even if its CLI never closes
    /// stdout. Dropping the sender wakes the timer immediately on early exit.
    pub fn limit(&self, duration: Duration) -> io::Result<Budget> {
        let (_done, receiver) = mpsc::channel();
        let deadline = Instant::now() + duration;
        let budget = Budget { _done, deadline };
        let child = self.cancellation();
        std::thread::Builder::new()
            .name("keebye-agent-limit".into())
            .spawn(move || {
                if matches!(
                    receiver.recv_timeout(deadline.saturating_duration_since(Instant::now())),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ) {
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

// A process tree lookup by PID fails after the CLI exits. Keep an owned
// handle to a private job so cancellation still reaches its descendants.
#[cfg(windows)]
mod job;
