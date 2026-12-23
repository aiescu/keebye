//! Own the child until it has been reaped. The cancellation handle is weak:
//! even a worker unwind or a failure to spawn a pipe reader tears down
//! everything it started. Never issue a late kill against a recycled PID.
use std::io;
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, ExitStatus};
use std::sync::{mpsc, Arc, Mutex, MutexGuard, Weak};
use std::thread::{self, Thread};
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
            kill_tree(self.child.id());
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

/// Ends what a run is busy with: its program, or its wait for a reset.
pub(crate) struct Cancellation(Busy);

enum Busy {
    Program(Weak<Mutex<ChildState>>),
    /// A supervisor in `thread::park_timeout`. It checks its run when woken.
    Wait(Thread),
}

impl Cancellation {
    pub fn waiting() -> Self {
        Self(Busy::Wait(thread::current()))
    }

    pub fn stop(self) {
        match &self.0 {
            Busy::Program(state) => {
                if let Some(state) = state.upgrade() {
                    lock(&state).stop();
                }
            }
            Busy::Wait(_) => self.wake(),
        }
    }

    /// Let a waiting supervisor look at its run now. A program is left alone.
    pub fn wake(&self) {
        if let Busy::Wait(thread) = &self.0 {
            thread.unpark();
        }
    }
}

pub(crate) struct Process(Arc<Mutex<ChildState>>);

pub(crate) struct Budget {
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
        Cancellation(Busy::Program(Arc::downgrade(&self.0)))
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
        thread::Builder::new()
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

/// Kill the tool and everything it started. A command may lead its own
/// session, out of reach of the tool's group, and is found only through its
/// parent. So freeze parents before children first: a frozen process starts
/// nothing more, and a finished child it has not collected keeps its pid.
/// Then kill children before parents, so that nothing reacts or wakes.
///
/// Only processes with a living parent are found. A program that such a command
/// left running in the background, like a development server, survives Cancel.
#[cfg(unix)]
fn kill_tree(tool: u32) {
    if let Ok(tool) = i32::try_from(tool) {
        kill_trees(vec![tool]);
    }
}

/// [`kill_tree`] for several tools at once.
#[cfg(unix)]
pub(crate) fn kill_trees(mut tree: Vec<i32>) {
    // A start already under way when its parent froze still goes through, a
    // moment later. Do not wait forever for a tree that keeps growing.
    const SETTLED: Duration = Duration::from_millis(50);
    const LIMIT: Duration = Duration::from_secs(1);
    let start = Instant::now();
    let mut grown = start;
    while grown.elapsed() < SETTLED && start.elapsed() < LIMIT {
        let mut next = 0;
        while let Some(&parent) = tree.get(next) {
            // Every time: a process that is just loading a program loses it.
            signal(parent, libc::SIGSTOP);
            for child in children(parent) {
                if !tree.contains(&child) && signal(child, libc::SIGSTOP) {
                    tree.push(child);
                    grown = Instant::now();
                }
            }
            next += 1;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    for pid in tree.into_iter().rev() {
        signal(pid, libc::SIGKILL);
    }
}

/// Signal `pid` and the group it leads, if any. While `pid` exists, no one
/// else can lead a group with that number.
#[cfg(unix)]
pub(crate) fn signal(pid: i32, number: i32) -> bool {
    // 0 and 1 would mean Keebye's own group and every process.
    if pid <= 1 {
        return false;
    }
    // SAFETY: `pid` is the unreaped tool or a child its parent still has.
    unsafe {
        libc::kill(-pid, number);
        libc::kill(pid, number) == 0
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn children(parent: i32) -> Vec<i32> {
    // SAFETY: `proc_listchildpids` fills at most `buffersize` bytes of pids
    // and returns how many it wrote; a null buffer asks for enough room.
    unsafe {
        let room = libc::proc_listchildpids(parent, std::ptr::null_mut(), 0);
        let mut pids = vec![0i32; room.max(0) as usize];
        let bytes = std::mem::size_of_val(pids.as_slice()) as libc::c_int;
        let written = libc::proc_listchildpids(parent, pids.as_mut_ptr().cast(), bytes);
        pids.truncate(written.max(0) as usize);
        pids
    }
}

/// Elsewhere the tool's own group is all that is stopped.
#[cfg(all(unix, not(target_os = "macos")))]
fn children(_parent: i32) -> Vec<i32> {
    Vec::new()
}

// A process tree lookup by PID fails after the CLI exits. Keep an owned
// handle to a private job so cancellation still reaches its descendants.
#[cfg(windows)]
pub(crate) mod job;
