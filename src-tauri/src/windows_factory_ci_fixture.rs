//! Synthetic Win32 controls for an explicitly opted-in, disposable Windows runner.

use anyhow::{ensure, Result};
use windows::core::w;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId,
    IsWindowVisible, ES_AUTOHSCROLL, WINDOW_STYLE, WS_CHILD, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_POPUP,
};

pub(super) fn require_runner() -> Result<()> {
    for (name, value) in [
        ("GITHUB_ACTIONS", "true"),
        ("RUNNER_OS", "Windows"),
        ("RUNNER_ENVIRONMENT", "github-hosted"),
        ("KEEBYE_WIN32_FIXTURE", "ephemeral"),
    ] {
        ensure!(
            std::env::var(name).as_deref() == Ok(value),
            "Refusing native fixture outside an opted-in Windows runner ({name})"
        );
    }
    Ok(())
}

struct Parent(HWND);

impl Drop for Parent {
    fn drop(&mut self) {
        // SAFETY: this thread created the parent, which owns its EDIT child.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

pub(super) struct HiddenEdit {
    _parent: Parent,
    pub hwnd: HWND,
}

impl HiddenEdit {
    pub fn new(style: i32) -> Result<Self> {
        require_runner()?;
        // SAFETY: both classes are predefined. Neither window has WS_VISIBLE.
        // No focus, foreground, input attachment or global key events are used.
        unsafe {
            let parent = Parent(CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("STATIC"),
                None,
                WS_POPUP,
                0,
                0,
                240,
                40,
                None,
                None,
                None,
                None,
            )?);
            let hwnd = CreateWindowExW(
                Default::default(),
                w!("EDIT"),
                None,
                WS_CHILD | WINDOW_STYLE((style | ES_AUTOHSCROLL) as u32),
                0,
                0,
                220,
                30,
                Some(parent.0),
                None,
                None,
                None,
            )?;
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            ensure!(pid == std::process::id() && !IsWindowVisible(hwnd).as_bool());
            Ok(Self {
                _parent: parent,
                hwnd,
            })
        }
    }

    pub fn text(&self) -> String {
        // SAFETY: only this thread writes to the live local edit control.
        let len = unsafe { GetWindowTextLengthW(self.hwnd) };
        let mut buf = vec![0; len as usize + 1];
        // SAFETY: leave room for the full transcript and the terminator.
        let len = unsafe { GetWindowTextW(self.hwnd, &mut buf) };
        String::from_utf16(&buf[..len as usize]).expect("valid synthetic text")
    }
}
