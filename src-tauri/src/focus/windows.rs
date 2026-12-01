//! Windows arm of focus detection.
//!
//! `frontmost_bundle_id` returns the foreground window's process **exe name**
//! (e.g. `"Code.exe"`, `"WindowsTerminal.exe"`) as the macOS-bundle-id
//! equivalent; `inject_plan`'s terminal set matches those.
//!
//! The three secure-context probes are **stubbed** (`false` / `None`): Windows
//! has no direct analogue of macOS's `IsSecureEventInputEnabled` /
//! `AXSecureTextField`. Paste into a Windows password field simply pastes; the
//! owner can refine this later (see `docs/WINDOWS.md`).

use windows::core::PWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

/// Exe name of the foreground window's process (e.g. `"Code.exe"`), if any.
pub fn frontmost_bundle_id() -> Option<String> {
    // SAFETY: read-only Win32 calls. The process handle from `OpenProcess` is
    // closed on every path before returning.
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.0.is_null() {
            return None;
        }
        let mut pid: u32 = 0;
        let tid = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if tid == 0 || pid == 0 {
            return None;
        }
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let name = exe_name(handle);
        let _ = CloseHandle(handle);
        name
    }
}

/// Query the full image path of `handle`'s process and return just the file
/// name component. `None` on any failure.
///
/// # Safety
/// `handle` must be a valid process handle opened with
/// `PROCESS_QUERY_LIMITED_INFORMATION`.
unsafe fn exe_name(handle: HANDLE) -> Option<String> {
    // MAX_PATH-sized buffer; QueryFullProcessImageNameW writes the char count
    // (excluding the null terminator) back into `size` on success.
    let mut buf = [0u16; 260];
    let mut size = buf.len() as u32;
    QueryFullProcessImageNameW(
        handle,
        PROCESS_NAME_WIN32,
        PWSTR(buf.as_mut_ptr()),
        &mut size,
    )
    .ok()?;
    let path = String::from_utf16_lossy(&buf[..size as usize]);
    path.rsplit(['\\', '/']).next().map(|s| s.to_string())
}

/// Stub: Windows has no `IsSecureEventInputEnabled` equivalent.
// TODO(windows): refine — no direct system-wide secure-input signal exists.
pub fn secure_input_active() -> bool {
    false
}

/// Stub: no per-field secure-subrole probe on Windows.
// TODO(windows): could inspect the focused control's class (e.g. an ES_PASSWORD
// edit) via UI Automation; left for the owner.
pub fn secure_field_focused() -> bool {
    false
}

/// Stub: no secure-input culprit to name on Windows.
pub fn secure_input_culprit() -> Option<String> {
    None
}
