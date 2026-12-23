//! Windows foreground and password guards. The hotkey path never runs UI
//! Automation. A dedicated COM worker queries only control metadata before
//! insertion, with a bounded wait if a provider is unresponsive.

use std::cell::{Cell, RefCell};
use std::sync::{mpsc, OnceLock};
use std::time::Duration;

use windows::core::{BOOL, HSTRING, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, WIN32_ERROR};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Storage::Packaging::Appx::{
    GetPackageFamilyName, GetPackageFullName, GetPackagePathByFullName,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::System::Ole::{
    SafeArrayGetDim, SafeArrayGetElement, SafeArrayGetElemsize, SafeArrayGetLBound,
    SafeArrayGetUBound,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::System::Variant::{VARIANT, VT_ARRAY, VT_BOOL, VT_I4};
use windows::Win32::UI::Accessibility::{
    CUIAutomation8, IUIAutomation2, IUIAutomationTextPattern, UIA_AriaRolePropertyId,
    UIA_ControlTypePropertyId, UIA_DocumentControlTypeId, UIA_EditControlTypeId,
    UIA_HasKeyboardFocusPropertyId, UIA_IsEnabledPropertyId, UIA_IsOffscreenPropertyId,
    UIA_IsPasswordPropertyId, UIA_IsReadOnlyAttributeId, UIA_ProcessIdPropertyId,
    UIA_RuntimeIdPropertyId, UIA_TextPatternId, UIA_ValueIsReadOnlyPropertyId, UIA_CONTROLTYPE_ID,
    UIA_PROPERTY_ID,
};
use windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetAncestor, GetClassNameW, GetForegroundWindow, GetGUIThreadInfo, GetWindow,
    GetWindowLongW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, SetForegroundWindow,
    ES_PASSWORD, GA_ROOT, GUITHREADINFO, GUI_INMENUMODE, GUI_INMOVESIZE, GUI_POPUPMENUMODE,
    GUI_SYSTEMMENUMODE, GWL_EXSTYLE, GWL_STYLE, GW_OWNER, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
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

// AppModel supplies both the package family (including publisher ID) and
// the registered install root. A renamed binary or packaged CLI helper must
// never qualify as a desktop destination.
fn desktop_identity(path: &str, root: &str, family: &str, requested: &[&str]) -> bool {
    let exe = path.rsplit('\\').next().unwrap_or_default();
    if root.as_bytes().get(1..3) != Some(b":\\")
        || !requested.iter().any(|name| exe.eq_ignore_ascii_case(name))
        || !path.eq_ignore_ascii_case(&format!(r"{}\app\{}", root.trim_end_matches('\\'), exe))
    {
        return false;
    }
    let is_openai = |name: &str| {
        name.eq_ignore_ascii_case("ChatGPT.exe") || name.eq_ignore_ascii_case("Codex.exe")
    };
    if exe.eq_ignore_ascii_case("Claude.exe") {
        // The vendor MSIX and Microsoft Store product 9P6K58THS811 use
        // separate package names and publisher IDs. Keep each pair intact.
        return requested.iter().all(|name| exe.eq_ignore_ascii_case(name))
            && (family.eq_ignore_ascii_case("Claude_pzs8sxrjxfjjc")
                || family.eq_ignore_ascii_case("AnthropicPBC.Claude_fnn82j28hfe8t"));
    }
    requested.iter().all(|name| is_openai(name))
        && (family.eq_ignore_ascii_case("OpenAI.Codex_2p2nqsd0c76g0")
            || (exe.eq_ignore_ascii_case("ChatGPT.exe")
                && family.eq_ignore_ascii_case("OpenAI.ChatGPT-Desktop_2p2nqsd0c76g0")))
}

fn package_string(read: impl FnOnce(*mut u32, Option<PWSTR>) -> WIN32_ERROR) -> Option<String> {
    let mut buffer = [0u16; 1024];
    let mut size = buffer.len() as u32;
    read(&mut size, Some(PWSTR(buffer.as_mut_ptr())))
        .ok()
        .ok()?;
    // AppModel counts the terminating NUL, unlike QueryFullProcessImageNameW.
    let value = buffer.get(..size as usize)?.strip_suffix(&[0])?;
    String::from_utf16(value).ok()
}

fn trusted_process(handle: HANDLE, requested: &[&str]) -> Option<()> {
    let path = image_path(handle)?;
    let exe = path.rsplit('\\').next()?;
    if !requested.iter().any(|name| exe.eq_ignore_ascii_case(name)) {
        return None;
    }
    // SAFETY: the process is held open throughout. Each output buffer is
    // sized in UTF-16 units and the input string lives through the final call.
    unsafe {
        let family = package_string(|n, buf| GetPackageFamilyName(handle, n, buf))?;
        let full = HSTRING::from(package_string(|n, buf| GetPackageFullName(handle, n, buf))?);
        let root = package_string(|n, buf| GetPackagePathByFullName(&full, n, buf))?;
        desktop_identity(&path, &root, &family, requested).then_some(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Destination {
    window: HWND,
    pid: u32,
}

thread_local! {
    // Activation and the final pre-paste checks run on the same worker.
    static DESTINATION: Cell<Option<Destination>> = const { Cell::new(None) };
    static ORIGIN: Cell<Option<HWND>> = const { Cell::new(None) };
    static EDITOR: RefCell<Option<(HWND, Vec<i32>)>> = const { RefCell::new(None) };
}

fn destination(window: HWND, requested: &[&str]) -> Option<Destination> {
    // SAFETY: read-only window metadata. No window titles or field text.
    unsafe {
        if window.is_invalid()
            || !IsWindowVisible(window).as_bool()
            || IsIconic(window).as_bool()
            || !IsWindowEnabled(window).as_bool()
            || GetWindow(window, GW_OWNER).is_ok()
            || (GetWindowLongW(window, GWL_EXSTYLE) as u32
                & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0))
                != 0
        {
            return None;
        }
        let pid = process_id(window)?;
        with_process(pid, |handle| trusted_process(handle, requested))?;
        // A window on another virtual desktop may still have WS_VISIBLE.
        let mut cloaked = 0u32;
        DwmGetWindowAttribute(
            window,
            DWMWA_CLOAKED,
            std::ptr::addr_of_mut!(cloaked).cast(),
            std::mem::size_of::<u32>() as u32,
        )
        .ok()?;
        (cloaked == 0 && process_id(window) == Some(pid)).then_some(Destination { window, pid })
    }
}

fn only_match<T>(mut matches: impl Iterator<Item = T>) -> Option<T> {
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}

fn background_destination(requested: &[&str]) -> Option<Destination> {
    unsafe extern "system" fn collect(hwnd: HWND, data: LPARAM) -> BOOL {
        // SAFETY: EnumWindows runs synchronously with a unique, live Vec.
        unsafe { &mut *(data.0 as *mut Vec<HWND>) }.push(hwnd);
        BOOL(1)
    }
    let mut windows = Vec::<HWND>::new();
    let data = LPARAM(std::ptr::addr_of_mut!(windows) as isize);
    unsafe { EnumWindows(Some(collect), data) }.ok()?;
    only_match(
        windows
            .into_iter()
            .filter_map(|window| destination(window, requested)),
    )
}

/// Prefer the already focused desktop. Otherwise ask Windows to activate
/// one unambiguous running window. Never launch, restore, or force focus.
pub fn activate_assistant(bundle_ids: &[&str]) -> bool {
    finish_assistant();
    let initial = unsafe { GetForegroundWindow() };
    if initial.is_invalid() {
        return false;
    }
    let Some(target) =
        destination(initial, bundle_ids).or_else(|| background_destination(bundle_ids))
    else {
        return false;
    };
    // Foreground activation is subject to OS policy and may finish asynchronously.
    // Do not steal focus if the user moved it during enumeration.
    if process_id(target.window) != Some(target.pid)
        || unsafe { GetForegroundWindow() } != initial
        || (initial != target.window && !unsafe { SetForegroundWindow(target.window) }.as_bool())
    {
        return false;
    }
    begin_handoff(initial, target);
    true
}

fn begin_handoff(initial: HWND, target: Destination) {
    ORIGIN.set((initial != target.window).then_some(initial));
    DESTINATION.set(Some(target));
}

fn selected_window(current: HWND) -> Option<Destination> {
    let target = DESTINATION.get()?;
    if current == target.window {
        ORIGIN.set(None);
        return Some(target);
    }
    // The source may remain focused until Windows applies the request.
    // Any other selection, even a return to the source, cancels it.
    if ORIGIN.get() != Some(current) {
        finish_assistant();
    }
    None
}

/// Clear the selected window at the end of one handoff, including failures.
pub fn finish_assistant() {
    DESTINATION.set(None);
    ORIGIN.set(None);
    EDITOR.take();
}

fn same_editor(control: HWND, id: Vec<i32>) -> bool {
    if id.is_empty() {
        return false;
    }
    EDITOR.with_borrow_mut(|pinned| {
        if let Some((window, original)) = pinned {
            return *window == control && *original == id;
        }
        *pinned = Some((control, id));
        true
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Focus {
    window: HWND,
    control: HWND,
    busy: bool,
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
        busy: (gui.flags
            & (GUI_INMENUMODE | GUI_INMOVESIZE | GUI_POPUPMENUMODE | GUI_SYSTEMMENUMODE))
            .0
            != 0,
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
enum Probe {
    Password,
    AssistantEditor(u32),
}
enum Metadata {
    Password(bool),
    Editor(Vec<i32>),
}
type Job = (Probe, mpsc::SyncSender<Option<Metadata>>);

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

fn writable_role(kind: UIA_CONTROLTYPE_ID, role: &str, read_only: Option<bool>) -> bool {
    (kind == UIA_EditControlTypeId || kind == UIA_DocumentControlTypeId)
        && (role.is_empty() || role.eq_ignore_ascii_case("textbox"))
        && read_only == Some(false)
}

fn safe_editor(
    expected: u32,
    actual: u32,
    property: impl Fn(UIA_PROPERTY_ID) -> Option<bool>,
) -> bool {
    actual == expected
        && property(UIA_IsPasswordPropertyId) == Some(false)
        && property(UIA_HasKeyboardFocusPropertyId) == Some(true)
        && property(UIA_IsEnabledPropertyId) == Some(true)
        && property(UIA_IsOffscreenPropertyId) == Some(false)
}

/// Copy only the opaque UIA identity. The owning VARIANT and COM objects
/// stay on the worker. A malformed provider cannot force a large allocation.
fn runtime_id(value: &VARIANT) -> Option<Vec<i32>> {
    if value.vt() != (VT_ARRAY | VT_I4) {
        return None;
    }
    // SAFETY: the exact non-BYREF tag identifies a borrowed SAFEARRAY of
    // 32-bit integers. Check dimensions and size before copying each item.
    unsafe {
        let array = value.Anonymous.Anonymous.Anonymous.parray;
        if array.is_null()
            || SafeArrayGetDim(array) != 1
            || SafeArrayGetElemsize(array) as usize != std::mem::size_of::<i32>()
        {
            return None;
        }
        let low = SafeArrayGetLBound(array, 1).ok()?;
        let high = SafeArrayGetUBound(array, 1).ok()?;
        if !(0..256).contains(&high.checked_sub(low)?) {
            return None;
        }
        (low..=high)
            .map(|index| {
                let mut part = 0i32;
                SafeArrayGetElement(array, &index, std::ptr::addr_of_mut!(part).cast()).ok()?;
                Some(part)
            })
            .collect()
    }
}

fn automation_editor(automation: &IUIAutomation2, pid: u32) -> Option<Vec<i32>> {
    // SAFETY: all interfaces remain on the MTA thread. Batch the metadata
    // into one provider snapshot. Never request a title, value or text.
    unsafe {
        let cache = automation.CreateCacheRequest().ok()?;
        for id in [
            UIA_ProcessIdPropertyId,
            UIA_RuntimeIdPropertyId,
            UIA_HasKeyboardFocusPropertyId,
            UIA_IsEnabledPropertyId,
            UIA_IsOffscreenPropertyId,
            UIA_IsPasswordPropertyId,
            UIA_ControlTypePropertyId,
            UIA_AriaRolePropertyId,
            UIA_ValueIsReadOnlyPropertyId,
        ] {
            cache.AddProperty(id).ok()?;
        }
        let field = automation.GetFocusedElementBuildCache(&cache).ok()?;
        let property = |id| explicit_bool(&field.GetCachedPropertyValueEx(id, true).ok()?);
        let owner = u32::try_from(field.CachedProcessId().ok()?).ok()?;
        if !safe_editor(pid, owner, property) {
            return None;
        }
        // Rich Electron composers can expose TextPattern without ValuePattern.
        // Mixed, unavailable, or non-boolean attributes do not prove writability.
        let read_only = property(UIA_ValueIsReadOnlyPropertyId).or_else(|| {
            let pattern: IUIAutomationTextPattern =
                field.GetCurrentPatternAs(UIA_TextPatternId).ok()?;
            let range = pattern.DocumentRange().ok()?;
            explicit_bool(&range.GetAttributeValue(UIA_IsReadOnlyAttributeId).ok()?)
        });
        let kind = field.CachedControlType().ok()?;
        let role = field.CachedAriaRole().ok()?.to_string();
        if !writable_role(kind, &role, read_only) {
            return None;
        }
        // A web view may move between fields without changing native HWND.
        let id = runtime_id(
            &field
                .GetCachedPropertyValueEx(UIA_RuntimeIdPropertyId, true)
                .ok()?,
        )?;
        let current = automation.GetFocusedElement().ok()?;
        automation
            .CompareElements(&field, &current)
            .ok()?
            .as_bool()
            .then_some(id)
    }
}

fn automation_thread(requests: mpsc::Receiver<Job>) {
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
            for (query, reply) in requests {
                let result = match query {
                    Probe::Password => automation_password(&automation).map(Metadata::Password),
                    Probe::AssistantEditor(pid) => {
                        automation_editor(&automation, pid).map(Metadata::Editor)
                    }
                };
                let _ = reply.send(result);
            }
        }
        CoUninitialize();
    }
}

fn probe(query: Probe) -> Option<Metadata> {
    // One bounded queue and a private reply channel per request. A late reply
    // cannot validate a later insertion or spawn an unbounded pool of threads.
    static WORKER: OnceLock<Option<mpsc::SyncSender<Job>>> = OnceLock::new();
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
    worker.try_send((query, reply)).ok()?;
    result
        .recv_timeout(Duration::from_millis(PROBE_LIMIT_MS.into()))
        .ok()
        .flatten()
}

/// Run on the activation worker immediately before handing off a draft.
/// Unknown or changing foreground, process, focus or editor state refuses it.
pub fn assistant_input_ready(bundle_ids: &[&str]) -> bool {
    // A window can take the foreground without owning an editable control.
    // Observe the detour even if GetGUIThreadInfo cannot return keyboard focus.
    let active = unsafe { GetForegroundWindow() };
    if active.is_invalid() {
        return false;
    }
    let Some(target) = selected_window(active) else {
        return false;
    };
    let Some(before) = focus() else {
        return false;
    };
    if before.window != target.window
        || process_id(target.window) != Some(target.pid)
        || native_password(before.control)
    {
        finish_assistant();
        return false;
    }
    if before.busy
        || process_id(before.control) != Some(target.pid)
        || unsafe { GetAncestor(before.control, GA_ROOT) } != target.window
        || destination(target.window, bundle_ids) != Some(target)
    {
        return false;
    }
    let Some(Metadata::Editor(id)) = probe(Probe::AssistantEditor(target.pid)) else {
        return false;
    };
    process_id(target.window) == Some(target.pid)
        && process_id(before.control) == Some(target.pid)
        && !native_password(before.control)
        && focus() == Some(before)
        && same_editor(before.control, id)
}

/// Cheap native signal for background polling. No cross-process UIA work here.
pub fn secure_input_active() -> bool {
    focus().is_some_and(|target| native_password(target.control))
}

/// Whether the focused control is a password field. `None` if there is no such
/// control or it changed during the check. The cursor can be in one then.
pub(super) fn password_field() -> Option<bool> {
    let before = focus()?;
    // Ordinary dictation retains native detection on inaccessible providers.
    // A changing target during the cross-process probe always blocks insertion.
    if native_password(before.control)
        || matches!(probe(Probe::Password), Some(Metadata::Password(true)))
    {
        return Some(true);
    }
    (focus() == Some(before)).then(|| native_password(before.control))
}

pub fn secure_field_focused() -> bool {
    password_field() != Some(false)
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

    #[test]
    fn desktop_identity_requires_requested_name_package_and_registered_path() {
        let openai = ["ChatGPT.exe", "Codex.exe"];
        let claude = ["Claude.exe"];
        let root = r"C:\Program Files\WindowsApps\Package";
        let image = |name| format!(r"{root}\app\{name}");
        for (exe, family) in [
            ("ChatGPT.exe", "OpenAI.ChatGPT-Desktop_2p2nqsd0c76g0"),
            ("ChatGPT.exe", "OpenAI.Codex_2p2nqsd0c76g0"),
            ("CODEX.EXE", "OpenAI.Codex_2p2nqsd0c76g0"),
        ] {
            assert!(desktop_identity(&image(exe), root, family, &openai));
            assert!(!desktop_identity(&image(exe), root, family, &claude));
        }
        let family = "Claude_pzs8sxrjxfjjc";
        assert!(desktop_identity(
            &image("claude.EXE"),
            root,
            family,
            &claude
        ));
        for path in [
            r"C:\Temp\Claude.exe",
            r"C:\Program Files\WindowsApps\Package2\app\Claude.exe",
            &image(r"resources\Claude.exe"),
            &image("Claude.exe.tmp"),
            &image("ChatGPT.exe"),
        ] {
            assert!(!desktop_identity(path, root, family, &claude));
        }
        assert!(!desktop_identity(
            &image("Claude.exe"),
            root,
            "Claude_otherpublisher",
            &claude
        ));
        assert!(!desktop_identity(
            &image("Claude.exe"),
            root,
            family,
            &["ChatGPT.exe", "Claude.exe"]
        ));
        assert!(!desktop_identity(
            &image("Other.exe"),
            root,
            family,
            &["Other.exe"]
        ));
    }

    #[test]
    fn store_and_direct_desktop_installs_have_distinct_publisher_families() {
        let root = r"C:\Program Files\WindowsApps\Package";
        let path = format!(r"{root}\app\Claude.exe");
        let requested = ["Claude.exe"];
        for family in ["Claude_pzs8sxrjxfjjc", "AnthropicPBC.Claude_fnn82j28hfe8t"] {
            assert!(desktop_identity(&path, root, family, &requested));
            assert!(!desktop_identity(&path, root, family, &["ChatGPT.exe"]));
            assert!(!desktop_identity(
                &format!(r"{root}\app\resources\Claude.exe"),
                root,
                family,
                &requested
            ));
        }
        for lookalike in [
            "Claude_fnn82j28hfe8t",
            "AnthropicPBC.Claude_pzs8sxrjxfjjc",
            "AnthropicPBC.Claude_otherpublisher",
            "AnthropicPBC.Claude_fnn82j28hfe8t2",
        ] {
            assert!(!desktop_identity(&path, root, lookalike, &requested));
        }
    }

    #[test]
    fn never_guess_between_background_windows() {
        assert_eq!(only_match([].into_iter()), None::<i32>);
        assert_eq!(only_match([4].into_iter()), Some(4));
        assert_eq!(only_match([4, 8].into_iter()), None);
    }

    #[test]
    fn finishing_a_handoff_forgets_the_selected_window() {
        DESTINATION.set(Some(Destination {
            window: HWND::default(),
            pid: 7,
        }));
        finish_assistant();
        finish_assistant();
        assert!(DESTINATION.get().is_none());
    }

    #[test]
    fn a_detour_while_windows_is_activating_cancels_the_whole_handoff() {
        let mut handles = [0_u8; 3];
        let from = HWND(std::ptr::addr_of_mut!(handles[0]).cast());
        let to = HWND(std::ptr::addr_of_mut!(handles[1]).cast());
        let other = HWND(std::ptr::addr_of_mut!(handles[2]).cast());
        let target = Destination { window: to, pid: 7 };
        begin_handoff(from, target);
        assert!(selected_window(from).is_none());
        assert!(selected_window(other).is_none());
        assert!(
            selected_window(to).is_none(),
            "must not resume after a detour"
        );
        begin_handoff(from, target);
        assert!(selected_window(from).is_none());
        assert!(selected_window(to) == Some(target));
        assert!(selected_window(to) == Some(target));
        assert!(selected_window(from).is_none());
        assert!(
            selected_window(to).is_none(),
            "returning to the source cancels"
        );
        finish_assistant();
    }

    #[test]
    fn a_handoff_never_follows_the_cursor_to_a_second_editor() {
        let mut handles = [0_u8; 2];
        let control = HWND(std::ptr::addr_of_mut!(handles[0]).cast());
        let other = HWND(std::ptr::addr_of_mut!(handles[1]).cast());
        finish_assistant();
        assert!(!same_editor(control, vec![]));
        assert!(same_editor(control, vec![7, -3]));
        assert!(same_editor(control, vec![7, -3]));
        // A Chromium view can expose multiple editors through one HWND.
        assert!(!same_editor(control, vec![7, -4]));
        assert!(!same_editor(other, vec![7, -3]));
        assert!(same_editor(control, vec![7, -3]));
        finish_assistant();
        assert!(same_editor(other, vec![7, -4]));
        finish_assistant();
    }

    #[test]
    fn editor_identity_accepts_only_bounded_integer_arrays() {
        use windows::Win32::System::Ole::{SafeArrayCreateVector, SafeArrayPutElement};
        assert!(runtime_id(&VARIANT::default()).is_none());
        assert!(runtime_id(&VARIANT::from(1_i32)).is_none());
        // SAFETY: this test owns a local array and moves it immediately
        // into a correctly tagged VARIANT. Its destructor frees the array.
        unsafe {
            let make = |size| {
                let mut value = VARIANT::default();
                let array = SafeArrayCreateVector(VT_I4, -1, size);
                assert!(!array.is_null());
                let payload = &mut value.Anonymous.Anonymous;
                payload.vt = VT_ARRAY | VT_I4;
                payload.Anonymous.parray = array;
                value
            };
            assert!(runtime_id(&make(257)).is_none());
            let value = make(2);
            let array = value.Anonymous.Anonymous.Anonymous.parray;
            for (index, part) in [(-1, 12_i32), (0, -4_i32)] {
                SafeArrayPutElement(array, &index, std::ptr::addr_of!(part).cast()).unwrap();
            }
            assert_eq!(runtime_id(&value), Some(vec![12, -4]));
        }
    }

    #[test]
    fn editor_must_be_writable_and_must_not_be_a_search_box_or_button() {
        use windows::Win32::UI::Accessibility::UIA_ButtonControlTypeId;
        assert!(writable_role(UIA_EditControlTypeId, "", Some(false)));
        assert!(writable_role(
            UIA_DocumentControlTypeId,
            "textbox",
            Some(false)
        ));
        assert!(!writable_role(UIA_EditControlTypeId, "textbox", Some(true)));
        assert!(!writable_role(UIA_EditControlTypeId, "textbox", None));
        assert!(!writable_role(
            UIA_EditControlTypeId,
            "searchbox",
            Some(false)
        ));
        assert!(!writable_role(
            UIA_ButtonControlTypeId,
            "textbox",
            Some(false)
        ));
    }

    #[test]
    fn focused_editor_needs_explicit_safe_flags_and_the_same_process() {
        let flags = [
            (UIA_IsPasswordPropertyId, false),
            (UIA_HasKeyboardFocusPropertyId, true),
            (UIA_IsEnabledPropertyId, true),
            (UIA_IsOffscreenPropertyId, false),
        ];
        let property = |id| flags.iter().find(|(key, _)| id == *key).map(|p| p.1);
        assert!(safe_editor(5, 5, property));
        assert!(!safe_editor(5, 6, property));
        for (flag, expected) in flags {
            assert!(!safe_editor(5, 5, |id| if id == flag {
                None
            } else {
                property(id)
            }));
            assert!(!safe_editor(5, 5, |id| if id == flag {
                Some(!expected)
            } else {
                property(id)
            }));
        }
    }
}

#[cfg(test)]
#[path = "windows_factory_ci.rs"]
mod win32_factory_ci;
