//! Exercise actual job and thread handles using only this test executable.
use super::super::{lock, ChildState, Process};
use super::*;
use std::io::{Read, Write};
use std::os::windows::io::AsHandle;
use std::process::Stdio;
use std::time::Duration;
use windows::core::BOOL;
use windows::Win32::Foundation::{DuplicateHandle, WAIT_OBJECT_0};
use windows::Win32::System::JobObjects::IsProcessInJob;
use windows::Win32::System::Threading::{
    GetCurrentProcess, OpenProcess, SuspendThread, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SYNCHRONIZE,
};

const ROLE: &str = "KEEBYE_TEST_EAGER_HELPER";
const HELPER: &str = "early helper pid=";

fn fixture(role: &str) -> Command {
    let (_, module) = module_path!().split_once("::").unwrap();
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args([
        "--exact",
        &format!("{module}::startup_fixture"),
        "--nocapture",
    ])
    .env(ROLE, role)
    .stdin(Stdio::piped())
    .stdout(Stdio::piped())
    .stderr(Stdio::null());
    cmd
}

#[test]
fn startup_fixture() {
    match std::env::var(ROLE).as_deref() {
        Ok("helper") => std::thread::sleep(Duration::from_secs(12)),
        Ok("wrapper") => {
            // Spawn and exit without ever touching the input pipe.
            #[allow(clippy::zombie_processes)] // The private job must reap this helper.
            let helper = fixture("helper")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .spawn()
                .unwrap();
            println!("{HELPER}{}", helper.id());
            io::stdout().flush().unwrap();
            std::process::exit(0);
        }
        _ => {}
    }
}

#[test]
fn job_owns_helper_started_before_stdin_even_after_wrapper_exit() {
    let state = ChildState::create(&mut fixture("wrapper")).unwrap();
    let thread = primary_thread(state.child.id()).unwrap();
    // SAFETY: this is our own suspended test process. Check the original
    // suspend count deterministically and restore it before the real start.
    unsafe {
        assert_eq!(SuspendThread(raw(&thread)), 1);
        assert_eq!(ResumeThread(raw(&thread)), 2);
    }
    let process = Process::start(state).unwrap();
    let _budget = process.limit(Duration::from_secs(8)).unwrap();
    let mut stdout = lock(&process.0).child.stdout.take().unwrap();
    assert!(process.wait().unwrap().success());
    let mut output = String::new();
    stdout.read_to_string(&mut output).unwrap();
    let pid = output.split_once(HELPER).unwrap().1.trim().parse().unwrap();
    let access = PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE;
    // SAFETY: immediately own the new handle. Only query and wait on it.
    let helper =
        unsafe { OwnedHandle::from_raw_handle(OpenProcess(access, false, pid).unwrap().0) };
    let mut member = BOOL::default();
    // SAFETY: both handles remain live throughout this call.
    unsafe {
        IsProcessInJob(
            raw(&helper),
            Some(raw(&lock(&process.0).job.0)),
            &mut member,
        )
        .unwrap();
        assert!(member.as_bool());
        assert_eq!(WaitForSingleObject(raw(&helper), 0), WAIT_TIMEOUT);
    }
    drop(process); // The wrapper has already been reaped. Closing the job must stop the helper.
                   // SAFETY: this is the same process handle even if the PID gets recycled.
    assert_eq!(
        unsafe { WaitForSingleObject(raw(&helper), 3000) },
        WAIT_OBJECT_0
    );
}

fn assert_rejected(mut state: ChildState) {
    let child = state.child.as_handle().try_clone_to_owned().unwrap();
    let mut stdout = state.child.stdout.take().unwrap();
    assert!(Process::start(state).is_err());
    // SAFETY: our duplicate handle outlives the dropped state.
    assert_eq!(
        unsafe { WaitForSingleObject(raw(&child), 0) },
        WAIT_OBJECT_0
    );
    let mut output = Vec::new();
    stdout.read_to_end(&mut output).unwrap();
    assert!(output.is_empty(), "the wrapper ran before setup completed");
}

#[test]
fn denied_job_assignment_reaps_wrapper_without_running_it() {
    let mut state = ChildState::create(&mut fixture("wrapper")).unwrap();
    let mut denied = HANDLE::default();
    // SAFETY: duplicate the live job into our own process with zero access.
    // This triggers a real assignment error without changing system policy.
    unsafe {
        let me = GetCurrentProcess();
        DuplicateHandle(
            me,
            raw(&state.job.0),
            me,
            &mut denied,
            0,
            false,
            Default::default(),
        )
        .unwrap();
        state.job = Job(OwnedHandle::from_raw_handle(denied.0));
    }
    assert_rejected(state);
}

#[test]
fn unexpected_suspend_count_reaps_wrapper_without_running_it() {
    let state = ChildState::create(&mut fixture("wrapper")).unwrap();
    let thread = primary_thread(state.child.id()).unwrap();
    // SAFETY: increase the count on our own suspended process. Startup must
    // reject a still-suspended thread instead of hanging on its output.
    assert_eq!(unsafe { SuspendThread(raw(&thread)) }, 1);
    assert_rejected(state);
}
