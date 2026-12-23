//! Exercise password and editor metadata using only controls owned by this test.

use super::*;
use crate::windows_factory_ci_fixture as fixture;
use anyhow::{ensure, Result};
use windows::core::{w, BSTR};
use windows::Win32::Foundation::{E_NOINTERFACE, E_NOTIMPL, REGDB_E_CLASSNOTREG};
use windows::Win32::UI::Accessibility::{
    IUIAutomationValuePattern, UIA_ValuePatternId, UIA_E_ELEMENTNOTAVAILABLE, UIA_E_NOTSUPPORTED,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, PeekMessageW, SetWindowTextW, ES_READONLY, MSG, PM_REMOVE,
};

const UPDATED: &str = "Keebye · dictare locală";

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: this thread initialized the apartment before creating this guard.
        unsafe { CoUninitialize() };
    }
}

enum Coverage {
    Verified,
    Unavailable(&'static str),
}

// Only an unavailable provider or unsupported metadata can reduce coverage.
// An incorrect property, failed write or timeout is a test failure.
fn unavailable(stage: &'static str, error: windows::core::Error) -> Result<Coverage> {
    let code = error.code();
    if [REGDB_E_CLASSNOTREG, E_NOINTERFACE, E_NOTIMPL].contains(&code)
        || [UIA_E_ELEMENTNOTAVAILABLE, UIA_E_NOTSUPPORTED].contains(&(code.0 as u32))
    {
        return Ok(Coverage::Unavailable(stage));
    }
    Err(error.into())
}

fn check_controls(handles: [usize; 3]) -> Result<Coverage> {
    // SAFETY: the creating thread owns and pumps the controls until we finish.
    // COM interfaces never leave this thread. Query by our handles only, never
    // by foreground/focus, and validate both identities before any value access.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
        let _apartment = Apartment;
        let api = match CoCreateInstance::<_, IUIAutomation2>(
            &CUIAutomation8,
            None,
            CLSCTX_INPROC_SERVER,
        ) {
            Ok(api) => api,
            Err(error) => return unavailable("UI Automation activation", error),
        };
        api.SetConnectionTimeout(1500)?;
        api.SetTransactionTimeout(1500)?;
        let pid = std::process::id();
        let mut ids = Vec::new();
        for (index, handle) in handles.into_iter().enumerate() {
            let hwnd = HWND(handle as *mut _);
            ensure!(process_id(hwnd) == Some(pid));
            let field = match api.ElementFromHandle(hwnd) {
                Ok(field) => field,
                Err(error) => return unavailable("EDIT provider", error),
            };
            ensure!(field.CurrentProcessId()? as u32 == pid);
            let provider_hwnd = field.CurrentNativeWindowHandle()?;
            if provider_hwnd.is_invalid() {
                return Ok(Coverage::Unavailable("EDIT window identity"));
            }
            ensure!(provider_hwnd == hwnd);
            let property = |id| {
                field
                    .GetCurrentPropertyValueEx(id, true)
                    .map(|v| explicit_bool(&v))
            };
            // The window is deliberately unfocused. It must never qualify as
            // an active assistant receiver, even when its role is writable.
            let flags = [
                (
                    UIA_IsPasswordPropertyId,
                    property(UIA_IsPasswordPropertyId)?,
                ),
                (
                    UIA_HasKeyboardFocusPropertyId,
                    property(UIA_HasKeyboardFocusPropertyId)?,
                ),
                (UIA_IsEnabledPropertyId, property(UIA_IsEnabledPropertyId)?),
                (
                    UIA_IsOffscreenPropertyId,
                    property(UIA_IsOffscreenPropertyId)?,
                ),
            ];
            let flag = |wanted| {
                flags
                    .iter()
                    .find(|(id, _)| *id == wanted)
                    .and_then(|(_, value)| *value)
            };
            ensure!(!safe_editor(pid, pid, flag));
            let Some(password) = flag(UIA_IsPasswordPropertyId) else {
                return Ok(Coverage::Unavailable("EDIT password metadata"));
            };
            ensure!(password == (index == 0), "Incorrect password metadata");
            if password {
                continue; // Never request a password's value or value pattern.
            }
            let Some(read_only) = property(UIA_ValueIsReadOnlyPropertyId)? else {
                return Ok(Coverage::Unavailable("EDIT read-only metadata"));
            };
            ensure!(read_only == (index == 1), "Incorrect read-only metadata");
            let kind = field.CurrentControlType()?;
            let role = field.CurrentAriaRole()?.to_string();
            ensure!(writable_role(kind, &role, Some(read_only)) != read_only);
            let value: IUIAutomationValuePattern =
                match field.GetCurrentPatternAs(UIA_ValuePatternId) {
                    Ok(value) => value,
                    Err(error) => return unavailable("EDIT value pattern", error),
                };
            ensure!(value.CurrentIsReadOnly()?.as_bool() == read_only);
            if !read_only {
                ensure!(value.CurrentValue()?.to_string() == "Fixture");
                value.SetValue(&BSTR::from(UPDATED))?;
                ensure!(value.CurrentValue()?.to_string() == UPDATED);
            }
            // Repeat the lookup through a fresh COM reference. Runtime IDs
            // must match across checks and differ for adjacent controls.
            let id = runtime_id(&field.GetCurrentPropertyValueEx(UIA_RuntimeIdPropertyId, true)?);
            let Some(id) = id else {
                continue;
            };
            let cache = api.CreateCacheRequest()?;
            cache.AddProperty(UIA_RuntimeIdPropertyId)?;
            let again = api.ElementFromHandleBuildCache(hwnd, &cache)?;
            ensure!(
                runtime_id(&again.GetCachedPropertyValueEx(UIA_RuntimeIdPropertyId, true)?)
                    .as_ref()
                    == Some(&id)
            );
            ensure!(
                !ids.contains(&id),
                "Separate EDIT controls share an identity"
            );
            ids.push(id);
        }
        // Both non-password editors should have exposed a stable ID.
        if ids.len() != 2 {
            return Ok(Coverage::Unavailable("EDIT runtime identity"));
        }
        Ok(Coverage::Verified)
    }
}

#[test]
#[ignore = "uses only hidden native controls on a disposable GitHub-hosted Windows runner"]
fn native_password_and_uia_editor_metadata() -> Result<()> {
    fixture::require_runner()?;
    let password = fixture::HiddenEdit::new(ES_PASSWORD)?;
    let readonly = fixture::HiddenEdit::new(ES_READONLY)?;
    let plain = fixture::HiddenEdit::new(0)?;
    ensure!(native_password(password.hwnd));
    ensure!(!native_password(readonly.hwnd) && !native_password(plain.hwnd));
    // SAFETY: target only the test's own initially empty, writable control.
    unsafe { SetWindowTextW(plain.hwnd, w!("Fixture"))? };
    ensure!(plain.text() == "Fixture");

    // A provider can synchronously message its owner. Keep its thread responsive
    // while the dedicated MTA thread inspects only these three private handles.
    let handles = [password.hwnd, readonly.hwnd, plain.hwnd].map(|hwnd| hwnd.0 as usize);
    let worker = std::thread::spawn(move || check_controls(handles));
    while !worker.is_finished() {
        let mut msg = MSG::default();
        // SAFETY: dispatch queued messages on this test thread only.
        unsafe {
            if PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&msg);
            }
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    match worker.join().expect("UI Automation worker panicked")? {
        Coverage::Verified => {
            ensure!(plain.text() == UPDATED);
            eprintln!("Verified native EDIT and UI Automation metadata and value round trip.");
        }
        Coverage::Unavailable(stage) => {
            eprintln!("::warning::Verified native EDIT checks only. UI Automation unavailable at {stage} on this runner.");
        }
    }
    Ok(())
}
