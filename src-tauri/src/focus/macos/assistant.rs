//! Resolve only the desktop destinations selected in Settings. Never inspect
//! the contents of a chat or pass a transcript to Launch Services.
use std::cell::RefCell;
use std::path::Path;
use std::process::{Command, Stdio};

use accessibility_sys::{
    kAXErrorAttributeUnsupported, kAXErrorNoValue, kAXErrorSuccess, kAXFocusedUIElementAttribute,
    kAXRoleAttribute, kAXSearchFieldSubrole, kAXSecureTextFieldSubrole, kAXSubroleAttribute,
    kAXTextAreaRole, kAXTextFieldRole, kAXValueAttribute, AXUIElementCopyAttributeValue,
    AXUIElementCreateSystemWide, AXUIElementGetPid, AXUIElementIsAttributeSettable, AXUIElementRef,
    AXUIElementSetMessagingTimeout,
};
use core_foundation::{
    base::{CFType, TCFType},
    string::CFString,
    url::CFURL,
};
use core_foundation_sys::base::CFTypeRef;
use objc2_app_kit::{NSRunningApplication, NSWorkspace};
use objc2_foundation::NSString;
use security_framework::os::macos::code_signing::{
    Flags, GuestAttributes, SecCode, SecRequirement, SecStaticCode,
};

/// Signing identities are paired with bundle IDs. A lookalike application
/// claiming the same name or bundle cannot receive a draft.
fn requirement(id: &str) -> Option<SecRequirement> {
    let team = match id {
        "com.openai.codex" | "com.openai.chat" => "2DC432GLL2",
        "com.anthropic.claudefordesktop" => "Q6L2SF6YDW",
        _ => return None,
    };
    format!("anchor apple generic and identifier \"{id}\" and certificate leaf[subject.OU] = \"{team}\"").parse().ok()
}

fn verified_process(id: &str, pid: i32) -> bool {
    if pid <= 0 {
        return false;
    }
    let Some(req) = requirement(id) else {
        return false;
    };
    let mut guest = GuestAttributes::new();
    guest.set_pid(pid);
    SecCode::copy_guest_with_attribues(None, &guest, Flags::NONE)
        .and_then(|code| code.check_validity(Flags::NONE, &req))
        .is_ok()
}

fn verified_bundle(id: &str, path: &Path) -> bool {
    let Some(req) = requirement(id) else {
        return false;
    };
    let Some(url) = CFURL::from_path(path, true) else {
        return false;
    };
    SecStaticCode::from_path(&url, Flags::NONE)
        .and_then(|code| code.check_validity(Flags::NONE, &req))
        .is_ok()
}

#[derive(Default)]
struct Request {
    id: String,
    pid: Option<i32>,
    // Retain the identity of the initially focused control, never its text.
    field: Option<CFType>,
}

thread_local! {
    static TARGET: RefCell<Request> = RefCell::new(Request::default());
}

pub(crate) fn activate_assistant(bundle_ids: &[&str]) -> bool {
    TARGET.with(|slot| *slot.borrow_mut() = Request::default());
    if super::secure_input_active() || super::secure_field_focused() {
        return false;
    }
    let workspace = NSWorkspace::sharedWorkspace();
    // Prefer a running instance over launching another version of the app.
    let mut running = None;
    for &id in bundle_ids {
        let apps =
            NSRunningApplication::runningApplicationsWithBundleIdentifier(&NSString::from_str(id));
        if apps.count() > 1 {
            return false;
        }
        if apps.count() == 1 {
            let pid = apps.objectAtIndex(0).processIdentifier();
            if !verified_process(id, pid) || running.is_some() {
                return false;
            }
            running = Some((id, pid));
        }
    }
    let Some(id) = running.map(|pair| pair.0).or_else(|| {
        bundle_ids.iter().copied().find(|id| {
            workspace
                .URLForApplicationWithBundleIdentifier(&NSString::from_str(id))
                .and_then(|url| url.path())
                .is_some_and(|s| verified_bundle(id, Path::new(&s.to_string())))
        })
    }) else {
        return false;
    };
    let already_front = running.is_some_and(|(_, pid)| {
        workspace
            .frontmostApplication()
            .is_some_and(|app| app.processIdentifier() == pid)
    });
    if !already_front
        && !Command::new("/usr/bin/open")
            .args(["-b", id])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    {
        return false;
    }
    TARGET.with(|slot| {
        *slot.borrow_mut() = Request {
            id: id.into(),
            pid: running.map(|pair| pair.1),
            field: None,
        }
    });
    true
}

fn text_input(role: &str, subrole: &str, writable: bool) -> bool {
    writable
        && [kAXTextAreaRole, kAXTextFieldRole].contains(&role)
        && ![kAXSecureTextFieldSubrole, kAXSearchFieldSubrole].contains(&subrole)
}

/// A missing subrole is a normal result for a text area. Accessibility errors,
/// unknown element roles and secure fields all stop the paste.
fn ax_string(element: AXUIElementRef, key: &'static str) -> Option<String> {
    let attr = CFString::from_static_string(key);
    let mut value: CFTypeRef = std::ptr::null();
    // SAFETY: element is retained for the duration of this call. Copy returns
    // an owned reference, checked for type before conversion.
    let status =
        unsafe { AXUIElementCopyAttributeValue(element, attr.as_concrete_TypeRef(), &mut value) };
    if key == kAXSubroleAttribute
        && [kAXErrorAttributeUnsupported, kAXErrorNoValue].contains(&status)
    {
        return Some(String::new());
    }
    if status != kAXErrorSuccess || value.is_null() {
        return None;
    }
    let value = unsafe { CFType::wrap_under_create_rule(value) };
    value.downcast_into::<CFString>().map(|s| s.to_string())
}

fn focused_input(pid: i32) -> Option<CFType> {
    // SAFETY: both AX references are adopted exactly once. Attribute queries
    // run while their owning references are alive. No focused value is read.
    unsafe {
        let system = AXUIElementCreateSystemWide();
        if system.is_null() {
            return None;
        }
        let _owned = CFType::wrap_under_create_rule(system as CFTypeRef);
        AXUIElementSetMessagingTimeout(system, 0.12);
        let element = super::copy_ax_element(system, kAXFocusedUIElementAttribute)?;
        let owned = CFType::wrap_under_create_rule(element as CFTypeRef);
        AXUIElementSetMessagingTimeout(element, 0.12);
        let mut owner = 0;
        if AXUIElementGetPid(element, &mut owner) != kAXErrorSuccess || owner != pid {
            return None;
        }
        let role = ax_string(element, kAXRoleAttribute)?;
        let subrole = ax_string(element, kAXSubroleAttribute)?;
        let mut writable = false;
        let value = CFString::from_static_string(kAXValueAttribute);
        let status =
            AXUIElementIsAttributeSettable(element, value.as_concrete_TypeRef(), &mut writable);
        text_input(&role, &subrole, status == kAXErrorSuccess && writable).then_some(owned)
    }
}

pub(crate) fn assistant_input_ready(bundle_ids: &[&str]) -> bool {
    if super::secure_input_active() {
        return false;
    }
    TARGET.with(|slot| {
        let mut target = slot.borrow_mut();
        if !bundle_ids.contains(&target.id.as_str()) {
            return false;
        }
        let workspace = NSWorkspace::sharedWorkspace();
        let Some(app) = workspace.frontmostApplication() else {
            return false;
        };
        let pid = app.processIdentifier();
        if target.pid.is_some_and(|expected| expected != pid)
            || app
                .bundleIdentifier()
                .is_none_or(|id| id.to_string() != target.id)
        {
            return false;
        }
        if target.pid.is_none() {
            if !verified_process(&target.id, pid) {
                return false;
            }
            target.pid = Some(pid);
        }
        let Some(field) = focused_input(pid) else {
            return false;
        };
        if target.field.as_ref().is_some_and(|pinned| *pinned != field) {
            return false;
        }
        target.field = Some(field);
        !super::secure_input_active()
            && workspace
                .frontmostApplication()
                .is_some_and(|app| app.processIdentifier() == pid)
    })
}

pub(crate) fn finish_assistant() {
    TARGET.with(|slot| *slot.borrow_mut() = Request::default());
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_known_editable_text_input_can_accept_a_draft() {
        assert!(text_input("AXTextArea", "", true));
        assert!(text_input("AXTextField", "", true));
        assert!(!text_input("AXTextArea", "", false));
        assert!(!text_input("AXWebArea", "", true));
        assert!(!text_input("AXTextField", "AXSecureTextField", true));
        assert!(!text_input("AXTextField", "AXSearchField", true));
        assert!(requirement("com.openai.codex").is_some());
        assert!(requirement("com.anthropic.claudefordesktop").is_some());
        assert!(requirement("com.openai.codex.evil").is_none());
        assert!(!verified_process(
            "com.openai.codex",
            std::process::id() as i32
        ));
    }

    #[test]
    #[ignore = "Requires the installed desktop assistants. Checks signing metadata only."]
    fn verify_installed_destinations_without_activation() {
        for (id, name) in [
            ("com.openai.codex", "ChatGPT"),
            ("com.anthropic.claudefordesktop", "Claude"),
        ] {
            assert!(
                verified_bundle(id, Path::new(&format!("/Applications/{name}.app"))),
                "{name}"
            );
            let apps = NSRunningApplication::runningApplicationsWithBundleIdentifier(
                &NSString::from_str(id),
            );
            if apps.count() == 1 {
                assert!(
                    verified_process(id, apps.objectAtIndex(0).processIdentifier()),
                    "{name}"
                );
            }
        }
    }
}
