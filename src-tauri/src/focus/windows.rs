//! Windows foreground and password guards. The hotkey path never runs UI
//! Automation. A dedicated COM worker queries only control metadata before
//! insertion, with a bounded wait if a provider is unresponsive.

use std::sync::{mpsc, OnceLock};
use std::time::Duration;

use windows::core::PWSTR;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::System::Variant::{VARIANT, VT_BOOL};
use windows::Win32::UI::Accessibility::{CUIAutomation8, IUIAutomation2, UIA_IsPasswordPropertyId};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetForegroundWindow, GetGUIThreadInfo, GetWindowLongW, GetWindowThreadProcessId,
    ES_PASSWORD, GUITHREADINFO, GWL_STYLE,
};

fn process_id(hwnd: HWND) -> Option<u32> {
    let mut pid = 0;
    // SAFETY: user32 validates the window handle. The out pointer lives throughout the call.
    let tid = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    (tid != 0 && pid != 0).then_some(pid)
}

fn with_process<T>(pid: u32, read: impl FnOnce(HANDLE) -> Option<T>) -> Option<T> {
    // SAFETY: only query access is requested. The handle is borrowed by read and then closed.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let result = read(handle);
        let _ = CloseHandle(handle);
        result
    }
}

fn image_path(handle: HANDLE) -> Option<String> {
    let mut buf = [0u16; 1024];
    let mut size = buf.len() as u32;
    // SAFETY: handle comes from with_process. Size is in UTF-16 code units.
    unsafe {
        QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut size,
        )
        .ok()?;
    }
    String::from_utf16(buf.get(..size as usize)?).ok()
}

fn exe_name(pid: u32) -> Option<String> {
    with_process(pid, image_path)?
        .rsplit(['\\', '/'])
        .next()
        .map(str::to_owned)
}

pub fn frontmost_bundle_id() -> Option<String> {
    exe_name(process_id(unsafe { GetForegroundWindow() })?)
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Focus {
    window: HWND,
    control: HWND,
}

fn focus() -> Option<Focus> {
    let mut gui = GUITHREADINFO {
        cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: thread id 0 queries the foreground queue, with an initialized output buffer.
    unsafe {
        GetGUIThreadInfo(0, &mut gui).ok()?;
        if gui.hwndFocus.is_invalid()
            || gui.hwndActive.is_invalid()
            || gui.hwndActive != GetForegroundWindow()
        {
            return None;
        }
    }
    Some(Focus {
        window: gui.hwndActive,
        control: gui.hwndFocus,
    })
}

fn password_style(class: &str, style: i32) -> bool {
    if style & ES_PASSWORD == 0 {
        return false;
    }
    // Other control families reuse this bit for unrelated purposes.
    let class = class.to_ascii_lowercase();
    class == "edit" || class.starts_with("richedit") || class.starts_with("windowsforms10.edit.")
}

fn native_password(control: HWND) -> bool {
    let mut class = [0u16; 256];
    // SAFETY: both calls query the focused window without sending messages or reading text.
    unsafe {
        let style = GetWindowLongW(control, GWL_STYLE);
        if style & ES_PASSWORD == 0 {
            return false;
        }
        let count = GetClassNameW(control, &mut class);
        count > 0 && password_style(&String::from_utf16_lossy(&class[..count as usize]), style)
    }
}

/// Reject unsupported properties, including UIA's "not supported" sentinel.
/// A missing IsPassword flag must not qualify a field for assistant handoff.
fn explicit_bool(value: &VARIANT) -> Option<bool> {
    if value.vt() != VT_BOOL {
        return None;
    }
    bool::try_from(value).ok()
}

const PROBE_LIMIT_MS: u32 = 150;
type Reply = mpsc::SyncSender<Option<bool>>;

fn automation_password(automation: &IUIAutomation2) -> Option<bool> {
    // SAFETY: every COM object stays on the MTA thread. No field value is requested.
    unsafe {
        let field = automation.GetFocusedElement().ok()?;
        let value = field
            .GetCurrentPropertyValueEx(UIA_IsPasswordPropertyId, true)
            .ok()?;
        explicit_bool(&value)
    }
}

fn automation_thread(requests: mpsc::Receiver<Reply>) {
    // SAFETY: a dedicated thread with no UI. Drop all interfaces before balancing
    // the successful initialization, including the S_FALSE case.
    unsafe {
        if CoInitializeEx(None, COINIT_MULTITHREADED).is_err() {
            return;
        }
        if let Ok(automation) =
            CoCreateInstance::<_, IUIAutomation2>(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)
        {
            let _ = automation.SetConnectionTimeout(PROBE_LIMIT_MS);
            let _ = automation.SetTransactionTimeout(PROBE_LIMIT_MS);
            for reply in requests {
                let _ = reply.send(automation_password(&automation));
            }
        }
        CoUninitialize();
    }
}

fn probe_password() -> Option<bool> {
    // One bounded queue and a private reply channel per request. A late reply
    // cannot validate a later insertion or spawn an unbounded pool of threads.
    static WORKER: OnceLock<Option<mpsc::SyncSender<Reply>>> = OnceLock::new();
    let worker = WORKER
        .get_or_init(|| {
            let (send, receive) = mpsc::sync_channel(1);
            std::thread::Builder::new()
                .name("keebye-focus".into())
                .spawn(move || automation_thread(receive))
                .ok()?;
            Some(send)
        })
        .as_ref()?;
    let (reply, result) = mpsc::sync_channel(1);
    worker.try_send(reply).ok()?;
    result
        .recv_timeout(Duration::from_millis(PROBE_LIMIT_MS.into()))
        .ok()
        .flatten()
}

/// Cheap native signal for background polling. No cross-process UIA work here.
pub fn secure_input_active() -> bool {
    focus().is_some_and(|target| native_password(target.control))
}

pub fn secure_field_focused() -> bool {
    let Some(before) = focus() else {
        return true;
    };
    // Ordinary dictation retains native detection on inaccessible providers.
    // A changing target during the cross-process probe always blocks insertion.
    if native_password(before.control) || probe_password() == Some(true) {
        return true;
    }
    focus() != Some(before) || native_password(before.control)
}

pub fn secure_input_culprit() -> Option<String> {
    let target = focus()?;
    if native_password(target.control) {
        exe_name(process_id(target.window)?)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_style_belongs_only_to_edit_controls() {
        for class in [
            "Edit",
            "RichEdit20W",
            "RICHEDIT50W",
            "WindowsForms10.EDIT.app.0",
        ] {
            assert!(password_style(class, ES_PASSWORD));
            assert!(!password_style(class, 0));
        }
        for class in ["Chrome_WidgetWin_1", "Button", "FakeEdit", ""] {
            assert!(!password_style(class, ES_PASSWORD));
        }
    }

    #[test]
    fn unsupported_or_missing_automation_properties_are_not_false() {
        assert_eq!(explicit_bool(&VARIANT::default()), None);
        assert_eq!(explicit_bool(&VARIANT::from(0_i32)), None);
        assert_eq!(explicit_bool(&VARIANT::from(false)), Some(false));
        assert_eq!(explicit_bool(&VARIANT::from(true)), Some(true));
    }
}
