//! Frontmost-app and secure-input detection for the insertion target.
//!
//! Assembles the [`FocusInfo`] the pure planner
//! ([`keebye_core::inject_plan::plan_injection`]) needs: which app is
//! frontmost, and whether the context is secure. There are two independent
//! secure signals with opposite failure modes:
//!
//! - [`secure_input_active`] (Carbon `IsSecureEventInputEnabled`) is the
//!   **fail-closed** guard: any app that enabled secure keyboard entry (a
//!   password prompt, Terminal's "Secure Keyboard Entry") blocks dictation
//!   system-wide. This is the real safety check and must never be skipped.
//! - [`secure_field_focused`] (Accessibility subrole read) is a **fail-open**
//!   refinement: it catches focused `AXSecureTextField`s that did *not* enable
//!   secure event input. Any AX error returns `false` — the Carbon guard still
//!   covers the dangerous cases.
//!
//! [`secure_input_culprit`] is a best-effort hint (the app pid from the
//! window-server session dict) used only to name the offender in the refusal.
//!
//! This is the macOS arm; [`super::focus_info`] assembles these into the
//! platform-agnostic `FocusInfo`.

pub(crate) mod assistant;
pub(crate) mod recipient;

use accessibility_sys::{
    kAXErrorAttributeUnsupported, kAXErrorFailure, kAXErrorNoValue, kAXErrorSuccess,
    kAXFocusedUIElementAttribute, kAXRoleAttribute, kAXSearchFieldSubrole,
    kAXSecureTextFieldSubrole, kAXSubroleAttribute, kAXTextAreaRole, AXError,
    AXUIElementCopyAttributeValue, AXUIElementCreateApplication, AXUIElementCreateSystemWide,
    AXUIElementGetPid, AXUIElementGetTypeID, AXUIElementRef, AXUIElementSetMessagingTimeout,
};
use core_foundation::base::{CFType, TCFType};
use core_foundation::dictionary::CFDictionary;
use core_foundation::number::CFNumber;
use core_foundation::string::CFString;
use core_foundation_sys::base::{CFRelease, CFTypeRef};
use core_foundation_sys::dictionary::CFDictionaryRef;
use objc2_app_kit::{NSRunningApplication, NSWorkspace};

/// Bundle id of the frontmost application, if any.
pub fn frontmost_bundle_id() -> Option<String> {
    let workspace = NSWorkspace::sharedWorkspace();
    let app = workspace.frontmostApplication()?;
    let bundle = app.bundleIdentifier()?;
    Some(bundle.to_string())
}

/// Pin only a terminal's focused text area for an opt-in spoken key. Never
/// request the value, selection or title. Limit AX waits on these local
/// references without changing the app-wide timeout.
pub(crate) fn terminal_area(pid: i32) -> Option<CFType> {
    if pid <= 0 || secure_input_active() {
        return None;
    }
    // SAFETY: the application and checked AX element are each +1 and held
    // throughout the metadata queries. No API here requests permission.
    unsafe {
        let app = AXUIElementCreateApplication(pid);
        if app.is_null() {
            return None;
        }
        let _owned = CFType::wrap_under_create_rule(app.cast());
        if AXUIElementSetMessagingTimeout(app, 0.025) != kAXErrorSuccess {
            return None;
        }
        let field = copy_ax_element(app, kAXFocusedUIElementAttribute)?;
        let area = CFType::wrap_under_create_rule(field.cast());
        let mut owner = 0;
        if AXUIElementSetMessagingTimeout(field, 0.025) != kAXErrorSuccess
            || AXUIElementGetPid(field, &mut owner) != kAXErrorSuccess
            || owner != pid
        {
            return None;
        }
        let metadata = |key| {
            let attr = CFString::from_static_string(key);
            let mut raw = std::ptr::null();
            let status = AXUIElementCopyAttributeValue(field, attr.as_concrete_TypeRef(), &mut raw);
            if key == kAXSubroleAttribute
                && [kAXErrorAttributeUnsupported, kAXErrorNoValue].contains(&status)
            {
                return Some(String::new());
            }
            if status != kAXErrorSuccess || raw.is_null() {
                return None;
            }
            CFType::wrap_under_create_rule(raw)
                .downcast_into::<CFString>()
                .map(|s| s.to_string())
        };
        let role = metadata(kAXRoleAttribute)?;
        let subrole = metadata(kAXSubroleAttribute)?;
        if !terminal_role(&role, &subrole) {
            return None;
        }
        // A tab or search box can take focus during the metadata reads.
        let current = copy_ax_element(app, kAXFocusedUIElementAttribute)?;
        let current = CFType::wrap_under_create_rule(current.cast());
        (current == area).then_some(area)
    }
}

fn terminal_role(role: &str, subrole: &str) -> bool {
    role == kAXTextAreaRole
        && ![kAXSecureTextFieldSubrole, kAXSearchFieldSubrole].contains(&subrole)
}

/// Whether some app has enabled secure keyboard entry (fail-closed guard).
pub fn secure_input_active() -> bool {
    // SAFETY: Carbon predicate, no arguments, no side effects. The C symbol
    // returns `Boolean` (a raw `u8`); compare against 0 rather than transmuting
    // an arbitrary byte into `bool` (which is UB for values other than 0/1).
    unsafe { IsSecureEventInputEnabled() != 0 }
}

/// Best-effort name of the app holding secure input, from the window-server
/// session dictionary. Returns `None` on any nil/absent field — treat as a
/// hint only (espanso uses the same approach).
pub fn secure_input_culprit() -> Option<String> {
    // SAFETY: `CGSessionCopyCurrentDictionary` returns a +1 CFDictionary (or
    // null); we adopt it under the create rule so it is released on drop.
    let dict = unsafe {
        let raw: CFDictionaryRef = CGSessionCopyCurrentDictionary();
        if raw.is_null() {
            return None;
        }
        CFDictionary::<CFString, CFType>::wrap_under_create_rule(raw)
    };

    let key = CFString::from_static_string("kCGSSessionSecureInputPID");
    let value = dict.find(&key)?;
    let pid = value.downcast::<CFNumber>()?.to_i32()?;
    app_name_for_pid(pid)
}

/// Whether the focused UI element is an `AXSecureTextField` (fail-open).
///
/// Returns `false` on any Accessibility error (missing trust, unsupported
/// attribute, no focused element). The [`secure_input_active`] Carbon check is
/// the fail-closed guard, so a false negative here is not a safety hole.
pub fn secure_field_focused() -> bool {
    // SAFETY: `AXUIElementCreateSystemWide` returns a +1 element; we release it
    // after reading. All copied attribute values are adopted/released below.
    unsafe {
        let system = AXUIElementCreateSystemWide();
        if system.is_null() {
            return false;
        }
        let result = focused_subrole_is_secure(system);
        CFRelease(system as CFTypeRef);
        result
    }
}

/// Read the focused element's subrole via `system` and compare to
/// `AXSecureTextField`. Adopts/releases each +1 reference the AX copy calls
/// hand back.
///
/// # Safety
/// `system` must be a valid `AXUIElementRef`.
unsafe fn focused_subrole_is_secure(system: AXUIElementRef) -> bool {
    // system → focused UI element (+1 on success).
    let focused = match copy_ax_element(system, kAXFocusedUIElementAttribute) {
        Some(el) => el,
        None => return false,
    };

    // focused element → subrole string (+1 on success).
    let subrole_attr = CFString::from_static_string(kAXSubroleAttribute);
    let mut subrole_ref: CFTypeRef = std::ptr::null_mut();
    let err = AXUIElementCopyAttributeValue(
        focused,
        subrole_attr.as_concrete_TypeRef(),
        &mut subrole_ref,
    );
    let is_secure = if err == kAXErrorSuccess && !subrole_ref.is_null() {
        secure_subrole(CFType::wrap_under_create_rule(subrole_ref))
    } else {
        false
    };

    CFRelease(focused as CFTypeRef);
    is_secure
}

// AX attributes are polymorphic CF objects supplied by another application.
// Check the runtime types before calling any string or element-specific API.
fn secure_subrole(value: CFType) -> bool {
    value
        .downcast_into::<CFString>()
        .is_some_and(|s| s == kAXSecureTextFieldSubrole)
}

fn is_ax_element(value: &CFType) -> bool {
    // SAFETY: this reads the platform's type identifier only.
    value.type_of() == unsafe { AXUIElementGetTypeID() }
}

/// Copy an attribute whose value is itself an `AXUIElementRef`, returning the
/// adopted +1 reference (caller must `CFRelease`). `None` on any AX error.
///
/// # Safety
/// `element` must be a valid `AXUIElementRef`.
unsafe fn copy_ax_element(
    element: AXUIElementRef,
    attribute: &'static str,
) -> Option<AXUIElementRef> {
    read_ax_element(element, attribute).ok()
}

/// [`copy_ax_element`] for a caller that needs to know why there is none.
///
/// # Safety
/// `element` must be a valid `AXUIElementRef`.
unsafe fn read_ax_element(
    element: AXUIElementRef,
    attribute: &'static str,
) -> Result<AXUIElementRef, AXError> {
    let attr = CFString::from_static_string(attribute);
    let mut out: CFTypeRef = std::ptr::null_mut();
    let err = AXUIElementCopyAttributeValue(element, attr.as_concrete_TypeRef(), &mut out);
    if err != kAXErrorSuccess {
        return Err(err);
    }
    if out.is_null() {
        return Err(kAXErrorFailure);
    }
    let value = CFType::wrap_under_create_rule(out);
    if !is_ax_element(&value) {
        return Err(kAXErrorFailure);
    }
    // Transfer the checked +1 reference to the caller.
    std::mem::forget(value);
    Ok(out as AXUIElementRef)
}

/// Map a process id to its localized application name, if it is a running app.
fn app_name_for_pid(pid: i32) -> Option<String> {
    let app = NSRunningApplication::runningApplicationWithProcessIdentifier(pid)?;
    let name = app.localizedName()?;
    Some(name.to_string())
}

// Carbon: no crate exposes this 1-arg predicate, so we declare it. The symbol
// returns a C `Boolean` (unsigned char); model it as `u8` and normalize in
// `secure_input_active` — mapping a raw C byte straight to Rust `bool` is UB.
#[link(name = "Carbon", kind = "framework")]
extern "C" {
    fn IsSecureEventInputEnabled() -> u8;
}

// CoreGraphics window-server session dictionary. `core-graphics` 0.25 does not
// expose this SPI-adjacent function, so we declare it against the framework.
#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGSessionCopyCurrentDictionary() -> CFDictionaryRef;
}

#[cfg(test)]
mod metadata_tests {
    use super::*;

    #[test]
    fn spoken_keys_require_a_terminal_text_area() {
        assert!(terminal_role(kAXTextAreaRole, ""));
        assert!(!terminal_role(kAXTextAreaRole, kAXSecureTextFieldSubrole));
        assert!(!terminal_role(kAXTextAreaRole, kAXSearchFieldSubrole));
        for role in ["AXTextField", "AXGroup", "AXWindow", ""] {
            assert!(!terminal_role(role, ""));
        }
    }

    #[test]
    fn secure_subroles_and_unexpected_native_types_are_distinguished() {
        // Local CF values only. No AX query, focus change, or trust request.
        let secure = CFString::from_static_string(kAXSecureTextFieldSubrole).into_CFType();
        let other = CFString::from_static_string("AXSearchField").into_CFType();
        let malformed = CFNumber::from(1_i32).into_CFType();
        assert!(!is_ax_element(&secure));
        assert!(!is_ax_element(&malformed));
        assert!(secure_subrole(secure));
        assert!(!secure_subrole(other));
        assert!(!secure_subrole(malformed));
    }
}
