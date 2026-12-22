//! A terminal read belongs to one recording and one frontmost application.
//! Last-typed tty is useful for hints but never authorizes Return or Escape.

use super::{
    all_procs, foreground_info, foreground_proc, front_pid, last_typed_tty, proc_info,
    terminal_ttys, Proc,
};
use crate::{
    focus,
    hotkey_tap::HotKey,
    terminal::{reading, Reading},
};
use core_foundation::base::CFType;
use keebye_core::{
    devtext::target_for,
    voice_command::{voice_command, VoiceCommand},
};
use std::{collections::HashSet, sync::mpsc, thread, time::Duration};

#[derive(PartialEq)]
struct Job {
    tty: u32,
    group: u32,
    pid: i32,
    started: (u64, u64),
    process: String,
}

fn foreground_job(p: &Proc) -> Option<Job> {
    (p.pid > 0 && p.pgid > 0 && p.pgid == p.tty_fg && p.started != (0, 0)).then(|| Job {
        tty: p.tty,
        group: p.pgid,
        pid: p.pid,
        started: p.started,
        process: p.name.clone(),
    })
}

fn unique_job(procs: &[Proc], devices: &HashSet<u32>) -> Option<Job> {
    if devices.len() != 1 {
        return None;
    }
    foreground_job(foreground_proc(procs, *devices.iter().next()?)?)
}

fn while_front<T>(
    pid: i32,
    front: impl Fn() -> Option<i32>,
    read: impl FnOnce() -> Option<T>,
) -> Option<T> {
    if front() != Some(pid) {
        return None;
    }
    let value = read()?;
    (front() == Some(pid)).then_some(value)
}

/// The terminal in front, unless a panel such as Spotlight floats above it and
/// has the keyboard. "Send" is not meant for a prompt behind the panel then.
fn with_keyboard() -> Option<i32> {
    front_pid().filter(|&pid| focus::recipient().pid() == Some(pid))
}

pub(crate) struct Pending {
    pid: i32,
    commands: Option<(HotKey, Option<CFType>)>,
    result: mpsc::Receiver<Option<(Reading, Option<Job>)>>,
}

impl Pending {
    pub(crate) fn start(list: bool, commands: Option<HotKey>) -> Option<Self> {
        let pid = front_pid()?;
        let (tx, result) = mpsc::channel();
        thread::Builder::new()
            .name("keebye-terminal".into())
            .spawn(move || {
                let answer = while_front(pid, front_pid, || {
                    let procs = all_procs();
                    let devices = terminal_ttys(&procs, pid);
                    let job = commands.and_then(|_| unique_job(&procs, &devices));
                    let tty = last_typed_tty(devices)?;
                    let fg = foreground_info(foreground_proc(&procs, tty)?)?;
                    Some((reading(fg, list), job))
                });
                let _ = tx.send(answer);
            })
            .ok()?;
        // CF objects stay on the session thread. Even when AX fails, keep
        // the intent so a recognized command is refused with an explanation.
        let commands = commands.map(|key| (key, focus::terminal_area(pid)));
        Some(Self {
            pid,
            commands,
            result,
        })
    }

    pub(crate) fn finish(self, grace: Duration) -> Option<(Reading, Option<CommandGuard>)> {
        let (reading, job) = while_front(self.pid, front_pid, || {
            self.result.recv_timeout(grace).ok()?
        })?;
        let guard = self.commands.map(|(key, area)| CommandGuard {
            pid: self.pid,
            key,
            job,
            area,
        });
        Some((reading, guard))
    }
}

/// Single-use permit checked only for an actual command. Ordinary dictation
/// never waits for a new process scan or an additional AX query on release.
pub(crate) struct CommandGuard {
    pid: i32,
    key: HotKey,
    job: Option<Job>,
    area: Option<CFType>,
}

impl CommandGuard {
    #[cfg(test)]
    pub(crate) fn unverified() -> Self {
        Self {
            pid: 10,
            key: HotKey::RightCmd,
            job: None,
            area: None,
        }
    }

    pub(crate) fn recipient(
        self,
        command: VoiceCommand,
        allowed: impl FnOnce(HotKey) -> bool,
    ) -> Option<i32> {
        let pid = self.check(
            command,
            with_keyboard,
            |pid| {
                let procs = all_procs();
                unique_job(&procs, &terminal_ttys(&procs, pid))
            },
            focus::terminal_area,
            allowed,
        )?;
        // The agent can exit while AX or access checks are in progress.
        // A single proc_pidinfo also catches a job returning to the shell.
        let pinned = self.job?;
        (foreground_job(&proc_info(pinned.pid)?)? == pinned
            && !focus::secure_input_active()
            && with_keyboard() == Some(pid))
        .then_some(pid)
    }

    fn check(
        &self,
        command: VoiceCommand,
        front: impl Fn() -> Option<i32>,
        job: impl FnOnce(i32) -> Option<Job>,
        area: impl FnOnce(i32) -> Option<CFType>,
        allowed: impl FnOnce(HotKey) -> bool,
    ) -> Option<i32> {
        let pinned = self.job.as_ref()?;
        let original = self.area.as_ref()?;
        while_front(self.pid, front, || {
            (voice_command(command.word, target_for(&pinned.process)) == Some(command)
                && job(self.pid)?.eq(pinned)
                && area(self.pid)?.eq(original)
                && allowed(self.key))
            .then_some(self.pid)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core_foundation::{base::TCFType, number::CFNumber};
    use keebye_core::{devtext::Target, voice_command::Key};
    use std::cell::Cell;

    fn agent() -> Proc {
        Proc {
            pid: 41,
            ppid: 10,
            pgid: 41,
            tty: 3,
            tty_fg: 41,
            started: (1, 0),
            name: "claude".into(),
        }
    }

    fn area(id: i32) -> Option<CFType> {
        // Retained local identities only. No AX query or event posting.
        Some(CFNumber::from(id).into_CFType())
    }

    fn permit() -> CommandGuard {
        CommandGuard {
            pid: 10,
            key: HotKey::RightCmd,
            job: foreground_job(&agent()),
            area: area(7),
        }
    }

    fn approve() -> VoiceCommand {
        voice_command("Approve.", Target::Agent).unwrap()
    }

    #[test]
    fn read_and_wait_are_bound_to_the_original_terminal_process() {
        let front = Cell::new(Some(10));
        assert_eq!(while_front(10, || front.get(), || Some(3)), Some(3));
        for other in [Some(19), None] {
            front.set(Some(10));
            assert_eq!(
                while_front(
                    10,
                    || front.get(),
                    || {
                        front.set(other);
                        Some(3)
                    }
                ),
                None
            );
            assert!(while_front::<()>(10, || front.get(), || panic!("stale read")).is_none());
        }
    }

    #[test]
    fn the_most_recent_tty_cannot_authorize_an_ambiguous_tab() {
        let app = Proc {
            pid: 10,
            ppid: 1,
            tty: u32::MAX,
            name: "Terminal".into(),
            ..agent()
        };
        let mut procs = vec![
            app,
            agent(),
            Proc {
                pid: 70,
                ppid: 92,
                tty: 8,
                ..agent()
            },
        ];
        assert!(unique_job(&procs, &terminal_ttys(&procs, 10)).is_some());
        procs.push(Proc {
            pid: 52,
            tty: 8,
            name: "zsh".into(),
            ..agent()
        });
        assert!(unique_job(&procs, &terminal_ttys(&procs, 10)).is_none());
        assert!(unique_job(&procs, &HashSet::new()).is_none());
    }

    #[test]
    fn approval_needs_the_original_job_and_a_command_allowed_at_that_prompt() {
        let check = |old: Proc, new: Proc, command| {
            let mut pin = permit();
            pin.job = foreground_job(&old);
            pin.check(
                command,
                || Some(10),
                |_| foreground_job(&new),
                |_| area(7),
                |_| true,
            )
        };
        assert_eq!(check(agent(), agent(), approve()), Some(10));
        assert_eq!(
            check(
                agent(),
                agent(),
                voice_command("Deny", Target::Agent).unwrap()
            ),
            Some(10)
        );
        assert_eq!(
            check(
                agent(),
                agent(),
                VoiceCommand {
                    key: Key::Escape,
                    ..approve()
                }
            ),
            None
        );
        let shell = || Proc {
            name: "zsh".into(),
            ..agent()
        };
        assert_eq!(check(shell(), shell(), approve()), None);
        assert_eq!(
            check(
                shell(),
                shell(),
                voice_command("send", Target::Shell).unwrap()
            ),
            Some(10)
        );
        for changed in [
            shell(),
            Proc { pid: 83, ..agent() },
            Proc {
                pgid: 65,
                tty_fg: 65,
                ..agent()
            },
            Proc { tty: 6, ..agent() },
            Proc {
                started: (3, 0),
                ..agent()
            },
            Proc {
                tty_fg: 9,
                ..agent()
            },
        ] {
            assert_eq!(check(agent(), changed, approve()), None);
        }
    }

    #[test]
    fn focus_changes_missing_controls_and_rekeys_refuse_bare_keys() {
        let front = Cell::new(Some(10));
        let check = |pin: CommandGuard, field, key, next| {
            front.set(Some(10));
            pin.check(
                approve(),
                || front.get(),
                |_| foreground_job(&agent()),
                |_| {
                    front.set(next);
                    field
                },
                |saved| Some(saved) == key,
            )
        };
        let key = Some(HotKey::RightCmd);
        assert_eq!(check(permit(), area(7), key, Some(10)), Some(10));
        assert_eq!(check(permit(), area(7), key, Some(12)), None);
        assert_eq!(check(permit(), area(8), key, Some(10)), None);
        assert_eq!(check(permit(), None, key, Some(10)), None);
        assert_eq!(
            check(
                CommandGuard {
                    area: None,
                    ..permit()
                },
                area(7),
                key,
                Some(10)
            ),
            None
        );
        assert_eq!(
            check(
                CommandGuard {
                    job: None,
                    ..permit()
                },
                area(7),
                key,
                Some(10)
            ),
            None
        );
        assert_eq!(check(permit(), area(7), None, Some(10)), None);
        assert_eq!(check(permit(), area(7), Some(HotKey::Fn), Some(10)), None);
    }
}
