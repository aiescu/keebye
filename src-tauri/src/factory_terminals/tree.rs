//! The program in a terminal and everything it started. Ending one is asking
//! first, as a closed terminal window does, and killing whatever stays.

use std::io;
#[cfg(target_os = "macos")]
use std::sync::OnceLock;
use std::sync::{Condvar, Mutex, MutexGuard};
#[cfg(target_os = "macos")]
use std::time::{Duration, Instant};

use portable_pty::Child;

#[cfg(windows)]
use crate::local_agents::process::job::Job;
#[cfg(target_os = "macos")]
use crate::local_agents::process::{children, kill_trees, signal};
#[cfg(target_os = "macos")]
use crate::terminal::{in_session, started};

/// How long programs get to save their work and end by themselves. Quitting
/// Keebye waits for this.
#[cfg(target_os = "macos")]
const GRACE: Duration = Duration::from_millis(700);

pub(super) struct Tree {
    #[cfg(target_os = "macos")]
    pid: i32,
    #[cfg(windows)]
    job: Job,
    /// Whether the program has ended and its pid may belong to another one.
    gone: Mutex<bool>,
    changed: Condvar,
    /// What still ran when the program ended by itself. On Windows the job
    /// holds it.
    #[cfg(target_os = "macos")]
    left: OnceLock<Vec<Known>>,
}

impl Tree {
    pub fn new(child: &(dyn Child + Send + Sync)) -> io::Result<Self> {
        let missing = || io::Error::other("the program has no process");
        #[cfg(windows)]
        let job = {
            let job = Job::new()?;
            // The library cannot start a program suspended. What it starts in
            // the moment before this line is not part of the job.
            job.adopt(child.as_raw_handle().ok_or_else(missing)?)?;
            job
        };
        Ok(Self {
            #[cfg(target_os = "macos")]
            pid: child
                .process_id()
                .and_then(|pid| i32::try_from(pid).ok())
                .filter(|pid| *pid > 1)
                .ok_or_else(missing)?,
            #[cfg(windows)]
            job,
            gone: Mutex::new(false),
            changed: Condvar::new(),
            #[cfg(target_os = "macos")]
            left: OnceLock::new(),
        })
    }

    #[cfg(target_os = "macos")]
    pub fn pid(&self) -> i32 {
        self.pid
    }

    /// Whether another program has the terminal, as while a shell runs a command.
    #[cfg(target_os = "macos")]
    pub fn busy(&self) -> bool {
        crate::terminal::foreground_in(self.pid).is_none_or(|(_, own)| !own)
    }

    /// Windows does not tell which program has the terminal, so every one that
    /// was started from here counts.
    #[cfg(windows)]
    pub fn busy(&self) -> bool {
        self.job.programs() > 1
    }

    fn gone(&self) -> MutexGuard<'_, bool> {
        self.gone.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Blocks until the program ends. Returns its exit code, or `None` when a
    /// signal ended it.
    pub fn wait(&self, mut child: Box<dyn Child + Send + Sync>) -> Option<i32> {
        #[cfg(target_os = "macos")]
        while only_stopped(self.pid) {
            // Claude Code does this at Ctrl+Z. No shell is there to bring it
            // back, so it goes on at once. The lock keeps this away from a
            // program that `stop` has just frozen to end it.
            let still_there = self.gone();
            let woken = signal(self.pid, libc::SIGCONT);
            drop(still_there);
            // By now it may be a program of another user, which a Mac does not
            // let Keebye wake. Asking again at once would keep a core busy.
            if !woken {
                std::thread::sleep(Duration::from_secs(1));
            }
        }
        // On a Mac the pid is free for another program once this returns, so
        // nobody may be about to signal it.
        #[cfg(target_os = "macos")]
        let mut gone = self.gone();
        // Its session is known by that pid, so this is the last chance to look.
        #[cfg(target_os = "macos")]
        let _ = self.left.set(started_by(self.pid));
        let status = child.wait().ok();
        #[cfg(windows)]
        let mut gone = self.gone();
        *gone = true;
        self.changed.notify_all();
        status
            .filter(|status| status.signal().is_none())
            .map(|status| status.exit_code() as i32)
    }

    /// Ends the program and everything it started, also what it left running
    /// when it ended by itself. Blocks for up to a second.
    #[cfg(target_os = "macos")]
    pub fn stop(&self) {
        let mut gone = self.gone();
        // Remember them now. When the program ends first, what it leaves behind
        // has no living parent and cannot be found any more.
        let started = match self.left.get() {
            Some(left) => left.clone(),
            None => started_by(self.pid),
        };
        let alive = started.iter().filter(|one| lives(one)).map(|(pid, _)| *pid);
        for pid in alive.chain((!*gone).then_some(self.pid)) {
            signal(pid, libc::SIGHUP);
            // A paused job reads the signal only once it runs again.
            signal(pid, libc::SIGCONT);
        }
        let deadline = Instant::now() + GRACE;
        while Instant::now() < deadline && !(*gone && started.iter().all(|one| !lives(one))) {
            let look_again = Duration::from_millis(20);
            gone = match self.changed.wait_timeout(gone, look_again) {
                Ok((gone, _)) => gone,
                Err(poisoned) => poisoned.into_inner().0,
            };
        }
        let mut left: Vec<i32> = started
            .iter()
            .filter(|one| lives(one))
            .map(|(pid, _)| *pid)
            .collect();
        if !*gone {
            left.push(self.pid);
        }
        if !left.is_empty() {
            // `gone` stays locked, so the program is not collected meanwhile.
            kill_trees(left);
        }
    }

    #[cfg(windows)]
    pub fn stop(&self) {
        self.job.stop();
    }
}

/// A process with the moment it started. The pid alone may be used again.
#[cfg(target_os = "macos")]
type Known = (i32, (u64, u64));

#[cfg(target_os = "macos")]
fn lives((pid, since): &Known) -> bool {
    started(*pid) == Some(*since)
}

/// The children of the program and theirs, and what is left in its session by
/// a parent that has ended, as after `(command &)`.
#[cfg(target_os = "macos")]
fn started_by(program: i32) -> Vec<Known> {
    let mut found: Vec<Known> = Vec::new();
    let mut next = children(program);
    next.extend(in_session(program));
    while let Some(pid) = next.pop() {
        if pid == program || found.iter().any(|(known, _)| *known == pid) {
            continue;
        }
        if let Some(since) = started(pid) {
            found.push((pid, since));
            next.extend(children(pid));
        }
    }
    found
}

/// Blocks until `pid` ends or stops, and says whether it has only stopped: a
/// Mac tells that although nobody asks for it. An ended one is left
/// uncollected so that its pid stays taken.
#[cfg(target_os = "macos")]
fn only_stopped(pid: i32) -> bool {
    loop {
        // SAFETY: `info` is plain data the call may write to, and `pid` is our
        // own child, which nobody else collects.
        let (done, what) = unsafe {
            let mut info: libc::siginfo_t = std::mem::zeroed();
            let options = libc::WEXITED | libc::WNOWAIT;
            let done = libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, options) == 0;
            (done, info.si_code)
        };
        if done || io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            return done && what == libc::CLD_STOPPED;
        }
    }
}
