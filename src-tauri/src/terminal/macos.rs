//! macOS arm: the focused terminal's foreground process, from the process
//! table alone.
//!
//! 1. The frontmost app must be a known terminal emulator
//!    (`keebye_core::inject_plan::is_terminal`). An editor with a built-in
//!    terminal is not one: nothing here can tell its terminal pane from its
//!    text editor.
//! 2. Its descendants that sit on a terminal device are that app's shells and
//!    whatever they are running.
//! 3. Of those devices, the one read from most recently is the one the user
//!    last typed in.
//! 4. That device's foreground process group names the program at the prompt;
//!    its working directory is the folder.
//!
//! Ordinary terminal context needs no Accessibility call. Only opt-in
//! commands pin a focused text area, without reading its contents.

use std::collections::{HashMap, HashSet};
use std::ffi::CStr;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;

use keebye_core::devtext;
use keebye_core::inject_plan::is_terminal;
use objc2_app_kit::NSWorkspace;

use super::Foreground;

mod commands;
pub(crate) use commands::{CommandGuard, Pending};

/// One row of the process table, as far as this module needs it.
struct Proc {
    pid: i32,
    ppid: i32,
    pgid: u32,
    /// Controlling terminal device, or `u32::MAX` for none.
    tty: u32,
    /// Foreground process group of that terminal.
    tty_fg: u32,
    started: (u64, u64),
    name: String,
}

pub(crate) fn front_pid() -> Option<i32> {
    let app = NSWorkspace::sharedWorkspace().frontmostApplication()?;
    if app.isTerminated() || !is_terminal(&app.bundleIdentifier()?.to_string()) {
        return None;
    }
    let pid = app.processIdentifier();
    (pid > 0).then_some(pid)
}

pub fn foreground() -> Option<Foreground> {
    let app = front_pid()?;
    let fg = foreground_of(app)?;
    (front_pid() == Some(app)).then_some(fg)
}

/// The foreground process of the terminal app with process id `app`. Split
/// out so `examples/terminal_probe.rs` can read a terminal that is not in
/// front.
pub fn foreground_of(app: i32) -> Option<Foreground> {
    let procs = all_procs();
    let tty = last_typed_tty(terminal_ttys(&procs, app))?;
    let fg = foreground_proc(&procs, tty)?;
    foreground_info(fg)
}

/// The foreground process of the terminal that `session` leads, and whether it
/// belongs to the leader's own job instead of one that a shell started.
pub(crate) fn foreground_in(session: i32) -> Option<(Foreground, bool)> {
    let tty = proc_info(session)?.tty;
    let procs = all_procs();
    let fg = foreground_proc(&procs, tty)?;
    Some((foreground_info(fg)?, fg.pgid == session as u32))
}

/// When a process started. With its pid this names one process for good.
pub(crate) fn started(pid: i32) -> Option<(u64, u64)> {
    Some(proc_info(pid)?.started)
}

fn foreground_info(fg: &Proc) -> Option<Foreground> {
    Some(Foreground {
        process: fg.name.clone(),
        cwd: cwd_of(fg.pid)?,
    })
}

/// The process to treat as the foreground of terminal device `tty`: a member
/// of its foreground process group.
fn foreground_proc(procs: &[Proc], tty: u32) -> Option<&Proc> {
    procs
        .iter()
        .filter(|p| p.tty == tty && p.pgid == p.tty_fg)
        // A coding agent wins wherever it sits in the group: one installed
        // through npm runs as `node` with the real binary as its child. Failing
        // that, the group leader is the program the user started.
        .max_by_key(|p| {
            (
                devtext::target_for(&p.name) == devtext::Target::Agent,
                p.pid as u32 == p.pgid,
            )
        })
}

fn terminal_ttys(procs: &[Proc], app: i32) -> HashSet<u32> {
    let parent: HashMap<i32, i32> = procs.iter().map(|p| (p.pid, p.ppid)).collect();
    // iTerm2 starts its shells from a detached `iTermServer-<version>` daemon,
    // not from the app process, so that daemon counts as the app too.
    let is_iterm = procs.iter().any(|p| p.pid == app && p.name == "iTerm2");
    let roots: Vec<i32> = procs
        .iter()
        .filter(|p| p.pid == app || (is_iterm && p.name.starts_with("iTermServer")))
        .map(|p| p.pid)
        .collect();
    let descends = |mut pid: i32| {
        // Bounded: a process table has no cycles, but a racing exit can leave
        // a stale parent link.
        for _ in 0..64 {
            if roots.contains(&pid) {
                return true;
            }
            match parent.get(&pid) {
                Some(&up) if up > 1 => pid = up,
                _ => return false,
            }
        }
        false
    };
    procs
        .iter()
        .filter(|p| p.tty != u32::MAX && descends(p.pid))
        .map(|p| p.tty)
        .collect()
}

/// One device with no stat data must still count toward ambiguity for
/// commands, even though text hints can use another device's read time.
fn last_typed_tty(ttys: HashSet<u32>) -> Option<u32> {
    let read_at = tty_read_times();
    ttys.into_iter()
        .filter_map(|tty| Some((read_at.get(&tty)?, tty)))
        .max()
        .map(|(_, tty)| tty)
}

/// Last-read time of every terminal device node, keyed by device number.
fn tty_read_times() -> HashMap<u32, (i64, i64)> {
    let Ok(dev) = std::fs::read_dir("/dev") else {
        return HashMap::new();
    };
    dev.flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("ttys"))
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            Some((meta.rdev() as u32, (meta.atime(), meta.atime_nsec())))
        })
        .collect()
}

fn all_procs() -> Vec<Proc> {
    all_pids().into_iter().filter_map(proc_info).collect()
}

/// Every process in the session that `leader` started, also one whose parent
/// has ended.
pub(crate) fn in_session(leader: i32) -> Vec<i32> {
    let mut pids = all_pids();
    // SAFETY: a plain call that only reads. An ended process gives -1.
    pids.retain(|pid| *pid > 1 && unsafe { libc::getsid(*pid) } == leader);
    pids
}

fn all_pids() -> Vec<i32> {
    // SAFETY: `proc_listallpids` fills at most `buffersize` bytes of pids and
    // returns how many it wrote; a null buffer asks for the count.
    unsafe {
        let count = libc::proc_listallpids(std::ptr::null_mut(), 0);
        if count <= 0 {
            return Vec::new();
        }
        // Room for processes started between the two calls.
        let mut pids = vec![0i32; count as usize + 64];
        let bytes = (pids.len() * std::mem::size_of::<i32>()) as libc::c_int;
        let written = libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes);
        pids.truncate(written.max(0) as usize);
        pids
    }
}

fn proc_info(pid: i32) -> Option<Proc> {
    // SAFETY: `proc_bsdinfo` is plain data; `proc_pidinfo` writes at most
    // `size` bytes into it and returns the number written (0 on failure, e.g.
    // another user's process).
    let info = unsafe {
        let mut info: libc::proc_bsdinfo = std::mem::zeroed();
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
        let written = libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            (&mut info as *mut libc::proc_bsdinfo).cast(),
            size,
        );
        if written != size {
            return short_info(pid);
        }
        info
    };
    // `pbi_name` is the longer of the two name fields; fall back to `pbi_comm`.
    let name = c_chars(&info.pbi_name);
    let name = if name.is_empty() {
        c_chars(&info.pbi_comm)
    } else {
        name
    };
    Some(Proc {
        pid,
        ppid: info.pbi_ppid as i32,
        pgid: info.pbi_pgid,
        tty: info.e_tdev,
        tty_fg: info.e_tpgid,
        started: (info.pbi_start_tvsec, info.pbi_start_tvusec),
        name,
    })
}

/// `struct proc_bsdshortinfo` and its flavor from `<sys/proc_info.h>`. Declared
/// here because the `libc` version this workspace locks predates them.
#[repr(C)]
struct ShortInfo {
    pbsi_pid: u32,
    pbsi_ppid: u32,
    pbsi_pgid: u32,
    pbsi_status: u32,
    pbsi_comm: [libc::c_char; 16],
    pbsi_flags: u32,
    pbsi_uid: libc::uid_t,
    pbsi_gid: libc::gid_t,
    pbsi_ruid: libc::uid_t,
    pbsi_rgid: libc::gid_t,
    pbsi_svuid: libc::uid_t,
    pbsi_svgid: libc::gid_t,
    pbsi_rfu: u32,
}
const PROC_PIDT_SHORTBSDINFO: libc::c_int = 13;

/// Parentage of a process the full query refuses, which is any process of
/// another user. It matters because a terminal starts each shell through a
/// root-owned `login`: without that link the shell has no path back to the
/// terminal app. Such a process is never a candidate itself (no tty here).
fn short_info(pid: i32) -> Option<Proc> {
    // SAFETY: as in `proc_info`, with the smaller struct.
    let info = unsafe {
        let mut info: ShortInfo = std::mem::zeroed();
        let size = std::mem::size_of::<ShortInfo>() as libc::c_int;
        let written = libc::proc_pidinfo(
            pid,
            PROC_PIDT_SHORTBSDINFO,
            0,
            (&mut info as *mut ShortInfo).cast(),
            size,
        );
        if written != size {
            return None;
        }
        info
    };
    Some(Proc {
        pid,
        ppid: info.pbsi_ppid as i32,
        pgid: info.pbsi_pgid,
        tty: u32::MAX,
        tty_fg: 0,
        started: (0, 0),
        name: c_chars(&info.pbsi_comm),
    })
}

fn cwd_of(pid: i32) -> Option<PathBuf> {
    // SAFETY: as in `proc_info`; `vip_path` is a NUL-terminated C string inside
    // a fixed buffer the kernel filled.
    unsafe {
        let mut info: libc::proc_vnodepathinfo = std::mem::zeroed();
        let size = std::mem::size_of::<libc::proc_vnodepathinfo>() as libc::c_int;
        let written = libc::proc_pidinfo(
            pid,
            libc::PROC_PIDVNODEPATHINFO,
            0,
            (&mut info as *mut libc::proc_vnodepathinfo).cast(),
            size,
        );
        if written != size {
            return None;
        }
        let path = CStr::from_ptr(info.pvi_cdir.vip_path.as_ptr().cast())
            .to_str()
            .ok()?;
        (!path.is_empty()).then(|| PathBuf::from(path))
    }
}

fn c_chars(buf: &[libc::c_char]) -> String {
    let bytes: Vec<u8> = buf
        .iter()
        .take_while(|&&c| c != 0)
        .map(|&c| c as u8)
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_process_is_in_the_table_with_its_working_directory() {
        let me = std::process::id() as i32;
        let procs = all_procs();
        let mine = procs.iter().find(|p| p.pid == me).expect("own pid listed");
        assert!(!mine.name.is_empty());
        assert_eq!(
            cwd_of(me).and_then(|p| p.canonicalize().ok()),
            std::env::current_dir()
                .ok()
                .and_then(|p| p.canonicalize().ok())
        );
    }

    #[test]
    fn the_foreground_is_the_agent_in_the_group_else_the_group_leader() {
        let p = |pid: i32, pgid: u32, fg: u32, name: &str| Proc {
            pid,
            ppid: 1,
            pgid,
            tty: 7,
            tty_fg: fg,
            started: (1, 0),
            name: name.to_string(),
        };
        // A shell at its prompt is its own foreground group.
        let idle = [p(50, 50, 50, "zsh")];
        assert_eq!(foreground_proc(&idle, 7).map(|p| p.pid), Some(50));

        // The shape seen with an npm-installed agent: the shell is in the
        // background, `node` leads the foreground group, the binary is its child.
        let agent = [
            p(50, 50, 60, "zsh"),
            p(60, 60, 60, "node"),
            p(61, 60, 60, "codex"),
        ];
        assert_eq!(foreground_proc(&agent, 7).map(|p| p.pid), Some(61));

        // Anything else: the leader, not a helper it spawned.
        let build = [
            p(50, 50, 70, "zsh"),
            p(71, 70, 70, "rustc"),
            p(70, 70, 70, "cargo"),
        ];
        assert_eq!(foreground_proc(&build, 7).map(|p| p.pid), Some(70));
        assert!(foreground_proc(&build, 8).is_none());
    }

    #[test]
    fn the_last_read_tty_among_an_apps_descendants_wins() {
        let p = |pid, ppid, tty| Proc {
            pid,
            ppid,
            pgid: pid as u32,
            tty,
            tty_fg: pid as u32,
            started: (1, 0),
            name: String::new(),
        };
        // No real tty has these device numbers, so nothing can be chosen: the
        // point is that an unrelated app's shell (pid 30) is never a candidate
        // and that a missing device is skipped rather than guessed.
        let mut procs = vec![p(10, 1, u32::MAX), p(20, 10, 0xDEAD), p(30, 99, 0xBEEF)];
        procs[0].name = "Terminal".to_string();
        assert_eq!(last_typed_tty(terminal_ttys(&procs, 10)), None);
    }
}
