//! The wrapper can start helpers before it reads stdin. Keep its primary
//! thread suspended until the private job owns the wrapper and its descendants.
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::os::windows::process::CommandExt;
use std::process::{Child, Command};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{ERROR_NO_MORE_FILES, HANDLE, WAIT_TIMEOUT};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD, THREADENTRY32,
};
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectBasicAccountingInformation,
    JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
    TerminateJobObject, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows::Win32::System::Threading::{
    GetProcessIdOfThread, OpenThread, ResumeThread, WaitForSingleObject, CREATE_NO_WINDOW,
    CREATE_SUSPENDED, THREAD_QUERY_LIMITED_INFORMATION, THREAD_SUSPEND_RESUME,
};

fn raw(handle: &impl AsRawHandle) -> HANDLE {
    HANDLE(handle.as_raw_handle())
}

pub(super) fn spawn_suspended(command: &mut Command) -> io::Result<Child> {
    // creation_flags replaces Binary::command's flags. Restore them for reuse.
    let child = command
        .creation_flags((CREATE_NO_WINDOW | CREATE_SUSPENDED).0)
        .spawn();
    command.creation_flags(CREATE_NO_WINDOW.0);
    child
}

pub(crate) struct Job(OwnedHandle);

impl Job {
    pub(crate) fn new() -> io::Result<Self> {
        // SAFETY: null name and default security create a fresh, non-inheritable
        // handle. OwnedHandle owns the sole reference, even if setup fails.
        let job =
            unsafe { OwnedHandle::from_raw_handle(CreateJobObjectW(None, PCWSTR::null())?.0) };
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: the live structure and its size match the information class.
        unsafe {
            SetInformationJobObject(
                raw(&job),
                JobObjectExtendedLimitInformation,
                std::ptr::from_ref(&limits).cast(),
                size_of_val(&limits) as u32,
            )?;
        }
        Ok(Self(job))
    }

    /// Take in a program that already runs. What it started before this call
    /// stays outside.
    pub(crate) fn adopt(&self, process: RawHandle) -> io::Result<()> {
        // SAFETY: the caller's process handle is open for this call.
        Ok(unsafe { AssignProcessToJobObject(raw(&self.0), HANDLE(process))? })
    }

    pub(super) fn start(&self, child: &Child) -> io::Result<()> {
        // SAFETY: both owned handles remain live throughout this call.
        unsafe { AssignProcessToJobObject(raw(&self.0), raw(child))? };
        let thread = primary_thread(child.id())?;
        // SAFETY: guard against recycled IDs after opening the thread. Check
        // the owner first, then the original process handle is still live.
        unsafe {
            if GetProcessIdOfThread(raw(&thread)) != child.id()
                || WaitForSingleObject(raw(child), 0) != WAIT_TIMEOUT
            {
                return Err(io::Error::other("agent startup interrupted"));
            }
            match ResumeThread(raw(&thread)) {
                1 => Ok(()),
                u32::MAX => Err(io::Error::last_os_error()),
                _ => Err(io::Error::other("unexpected agent suspension count")),
            }
        }
    }

    /// How many programs run in it.
    pub(crate) fn programs(&self) -> u32 {
        let mut counts = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        // SAFETY: the live structure and its size match the information class.
        let read = unsafe {
            QueryInformationJobObject(
                Some(raw(&self.0)),
                JobObjectBasicAccountingInformation,
                std::ptr::from_mut(&mut counts).cast(),
                size_of_val(&counts) as u32,
                None,
            )
        };
        read.map_or(0, |()| counts.ActiveProcesses)
    }

    pub(crate) fn stop(&self) {
        // SAFETY: the handle identifies only the job we created.
        let _ = unsafe { TerminateJobObject(raw(&self.0), 1) };
    }
}

// ChildExt::main_thread_handle needs Rust 1.100. On the supported toolchain,
// take one snapshot before the suspended process starts. Never guess which
// thread to resume if the process has more than its initial thread.
fn primary_thread(pid: u32) -> io::Result<OwnedHandle> {
    // SAFETY: snapshot creation returns an owned handle on success.
    let snapshot =
        unsafe { OwnedHandle::from_raw_handle(CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0)?.0) };
    // Thread32First can return a shorter structure on older Windows versions.
    const MIN_SIZE: u32 =
        (std::mem::offset_of!(THREADENTRY32, th32OwnerProcessID) + size_of::<u32>()) as u32;
    let mut entry = THREADENTRY32 {
        dwSize: size_of::<THREADENTRY32>() as u32,
        ..Default::default()
    };
    let mut id = None;
    // SAFETY: both calls receive the live snapshot and writable entry.
    unsafe { Thread32First(raw(&snapshot), &mut entry)? };
    loop {
        if entry.dwSize < MIN_SIZE {
            return Err(io::Error::other("incomplete agent thread information"));
        }
        if entry.th32OwnerProcessID == pid && id.replace(entry.th32ThreadID).is_some() {
            return Err(io::Error::other("ambiguous agent startup thread"));
        }
        entry.dwSize = size_of::<THREADENTRY32>() as u32;
        // SAFETY: entry has the full requested size again.
        if let Err(e) = unsafe { Thread32Next(raw(&snapshot), &mut entry) } {
            if e.code() == ERROR_NO_MORE_FILES.to_hresult() {
                break;
            }
            return Err(e.into());
        }
    }
    let id = id.ok_or_else(|| io::Error::other("agent startup thread unavailable"))?;
    // SAFETY: ownership of the non-inheritable handle transfers once.
    let access = THREAD_SUSPEND_RESUME | THREAD_QUERY_LIMITED_INFORMATION;
    Ok(unsafe { OwnedHandle::from_raw_handle(OpenThread(access, false, id)?.0) })
}

#[cfg(test)]
mod tests;
