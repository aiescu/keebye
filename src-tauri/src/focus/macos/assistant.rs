//! Resolve only the desktop destinations selected in Settings. Never inspect
//! the contents of a chat or pass a transcript to Launch Services.
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use accessibility_sys::{
    kAXEnabledAttribute, kAXErrorAttributeUnsupported, kAXErrorFailure, kAXErrorNoValue,
    kAXErrorSuccess, kAXFocusedUIElementAttribute, kAXRoleAttribute, kAXSearchFieldSubrole,
    kAXSecureTextFieldSubrole, kAXSubroleAttribute, kAXTextAreaRole, kAXTextFieldRole,
    kAXValueAttribute, kAXWindowsAttribute, AXError, AXUIElementCopyAttributeValue,
    AXUIElementCreateApplication, AXUIElementCreateSystemWide, AXUIElementGetAttributeValueCount,
    AXUIElementGetPid, AXUIElementIsAttributeSettable, AXUIElementRef,
    AXUIElementSetMessagingTimeout,
};
use core_foundation::{
    base::{CFType, TCFType},
    boolean::CFBoolean,
    string::CFString,
    url::CFURL,
};
use core_foundation_sys::base::CFTypeRef;
use objc2::rc::Retained;
use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication, NSWorkspace};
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

type App = Retained<NSRunningApplication>;

#[derive(Default)]
struct Request {
    id: String,
    origin: Option<App>,
    receiver: Option<App>,
    require_single_window: bool,
    // Retain the identity of the initially focused control, never its text.
    field: Option<CFType>,
}

thread_local! {
    static TARGET: RefCell<Request> = RefCell::new(Request::default());
}

enum Destination {
    Running(App),
    Installed(PathBuf),
}

fn resolve<'a>(
    workspace: &NSWorkspace,
    origin: &App,
    ids: &[&'a str],
) -> Option<(&'a str, Destination)> {
    // The active signed instance is an explicit choice, even if a second
    // generation of the app is running in the background.
    if let Some(active) = origin.bundleIdentifier() {
        let bundle = active.to_string();
        if let Some(&id) = ids.iter().find(|&&id| id == bundle) {
            return verified_process(id, origin.processIdentifier())
                .then(|| (id, Destination::Running(origin.clone())));
        }
    }
    let mut running = None;
    for &id in ids {
        let apps =
            NSRunningApplication::runningApplicationsWithBundleIdentifier(&NSString::from_str(id));
        if apps.count() > 1 {
            return None;
        }
        if apps.count() == 1 {
            let app = apps.objectAtIndex(0);
            if running.is_some() || !verified_process(id, app.processIdentifier()) {
                return None;
            }
            running = Some((id, Destination::Running(app)));
        }
    }
    running.or_else(|| {
        ids.iter().find_map(|&id| {
            let url = workspace.URLForApplicationWithBundleIdentifier(&NSString::from_str(id))?;
            let path = PathBuf::from(url.path()?.to_string());
            (path.is_absolute() && verified_bundle(id, &path))
                .then_some((id, Destination::Installed(path)))
        })
    })
}

fn window_count(pid: i32) -> Option<isize> {
    // SAFETY: count only windows owned by the verified receiver. No titles,
    // contents or handles are requested. Release the +1 application object.
    unsafe {
        let app = AXUIElementCreateApplication(pid);
        if app.is_null() {
            return None;
        }
        let _owned = CFType::wrap_under_create_rule(app as CFTypeRef);
        AXUIElementSetMessagingTimeout(app, 0.12);
        let windows = CFString::from_static_string(kAXWindowsAttribute);
        let mut count = 0;
        let status =
            AXUIElementGetAttributeValueCount(app, windows.as_concrete_TypeRef(), &mut count);
        (status == kAXErrorSuccess).then_some(count)
    }
}

fn unambiguous(already_front: bool, windows: impl FnOnce() -> Option<isize>) -> bool {
    already_front || windows() == Some(1)
}

pub(crate) fn activate_assistant(bundle_ids: &[&str]) -> bool {
    finish_assistant();
    let workspace = NSWorkspace::sharedWorkspace();
    let Some(origin) = workspace.frontmostApplication() else {
        return false;
    };
    if super::secure_input_active() || super::secure_field_focused() {
        return false;
    }
    let Some((id, destination)) = resolve(&workspace, &origin, bundle_ids) else {
        return false;
    };
    // Signing checks can take time. If focus changed, respect that choice.
    let unchanged = || {
        !super::secure_input_active() && workspace.frontmostApplication().as_ref() == Some(&origin)
    };
    let receiver = match destination {
        Destination::Running(app) => {
            let active = app == origin;
            if app.isTerminated()
                || !unambiguous(active, || window_count(app.processIdentifier()))
                || !unchanged()
                || (!active && !app.activateWithOptions(NSApplicationActivationOptions::empty()))
            {
                return false;
            }
            Some(app)
        }
        Destination::Installed(path) => {
            // Open only the exact signed location, never resolve the ID again.
            if !unchanged()
                || !Command::new("/usr/bin/open")
                    .arg(path)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .is_ok_and(|s| s.success())
            {
                return false;
            }
            None
        }
    };
    let background = receiver.as_ref() != Some(&origin);
    TARGET.set(Request {
        id: id.into(),
        origin: background.then_some(origin),
        receiver,
        require_single_window: background,
        field: None,
    });
    true
}

#[derive(Debug, PartialEq, Eq)]
enum Arrival {
    Waiting,
    Inspect,
    Cancel,
}

// Use NSRunningApplication equality for identity. A process ID may be
// recycled while Launch Services or Accessibility is responding.
fn arrival<T: Eq>(
    origin: Option<&T>,
    expected: Option<&T>,
    active: &T,
    correct_id: bool,
) -> Arrival {
    if origin == Some(active) {
        Arrival::Waiting
    } else if correct_id && expected.is_none_or(|app| app == active) {
        Arrival::Inspect
    } else {
        Arrival::Cancel
    }
}

fn text_input(role: &str, subrole: &str, writable: bool) -> bool {
    writable
        && [kAXTextAreaRole, kAXTextFieldRole].contains(&role)
        && ![kAXSecureTextFieldSubrole, kAXSearchFieldSubrole].contains(&subrole)
}

/// Read only role, subrole, or enabled metadata. The caller checks the
/// returned type before conversion. Never request the editor's contents.
fn ax_metadata(element: AXUIElementRef, key: &'static str) -> Result<CFType, AXError> {
    let attr = CFString::from_static_string(key);
    let mut value: CFTypeRef = std::ptr::null();
    // SAFETY: element is retained for the duration of this call. Copy returns
    // an owned reference, checked for type before conversion.
    let status =
        unsafe { AXUIElementCopyAttributeValue(element, attr.as_concrete_TypeRef(), &mut value) };
    if status != kAXErrorSuccess {
        return Err(status);
    }
    if value.is_null() {
        return Err(kAXErrorFailure);
    }
    Ok(unsafe { CFType::wrap_under_create_rule(value) })
}

fn ax_string(element: AXUIElementRef, key: &'static str) -> Option<String> {
    match ax_metadata(element, key) {
        Ok(value) => value.downcast_into::<CFString>().map(|s| s.to_string()),
        // A missing subrole is normal for a text area.
        Err(status)
            if key == kAXSubroleAttribute
                && [kAXErrorAttributeUnsupported, kAXErrorNoValue].contains(&status) =>
        {
            Some(String::new())
        }
        Err(_) => None,
    }
}

/// A disabled editor may still expose a setter. Standard AppKit text
/// views omit AXEnabled entirely, so keep requiring a writable AXValue
/// for that case. An explicit false, bad type or failed read always vetoes.
fn enabled_input(role: &str, enabled: Result<CFType, AXError>) -> bool {
    match enabled {
        Ok(value) => value.downcast_into::<CFBoolean>().is_some_and(bool::from),
        Err(status) => role == kAXTextAreaRole && status == kAXErrorAttributeUnsupported,
    }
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
        if !text_input(&role, &subrole, status == kAXErrorSuccess && writable)
            || !enabled_input(&role, ax_metadata(element, kAXEnabledAttribute))
        {
            return None;
        }
        // A web view can move focus while the metadata queries are in flight.
        let current = super::copy_ax_element(system, kAXFocusedUIElementAttribute)?;
        let current = CFType::wrap_under_create_rule(current as CFTypeRef);
        (owned == current).then_some(owned)
    }
}

pub(crate) fn assistant_input_ready(bundle_ids: &[&str]) -> bool {
    if super::secure_input_active() {
        finish_assistant();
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
        let correct_id = app
            .bundleIdentifier()
            .is_some_and(|id| id.to_string() == target.id);
        match arrival(
            target.origin.as_ref(),
            target.receiver.as_ref(),
            &app,
            correct_id,
        ) {
            Arrival::Waiting => return false,
            Arrival::Cancel => {
                *target = Request::default();
                return false;
            }
            Arrival::Inspect => {}
        }
        let pid = app.processIdentifier();
        if app.isTerminated() || pid <= 0 {
            return false;
        }
        if target.receiver.is_none() {
            if !verified_process(&target.id, pid) {
                *target = Request::default();
                return false;
            }
            target.receiver = Some(app.clone());
        }
        target.origin = None;
        // A launch may restore several windows before its editor appears.
        // Require an unambiguous window until the editor itself is pinned.
        if target.require_single_window && target.field.is_none() && window_count(pid) != Some(1) {
            return false;
        }
        let Some(field) = focused_input(pid) else {
            return false;
        };
        if target.field.as_ref().is_some_and(|pinned| *pinned != field) {
            return false;
        }
        target.field = Some(field);
        !super::secure_input_active() && workspace.frontmostApplication().as_ref() == Some(&app)
    })
}

pub(crate) fn finish_assistant() {
    TARGET.set(Request::default());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_relaunch_or_detour_during_activation_invalidates_the_request() {
        let origin = (5, 1);
        let receiver = (7, 1);
        let relaunched = (7, 2);
        let check = |current, matches| arrival(Some(&origin), Some(&receiver), &current, matches);
        assert_eq!(check(origin, false), Arrival::Waiting);
        assert_eq!(check(receiver, true), Arrival::Inspect);
        assert_eq!(check(receiver, false), Arrival::Cancel);
        assert_eq!(check(relaunched, true), Arrival::Cancel);
        assert_eq!(check((9, 1), false), Arrival::Cancel);
        // A cold start may bind only to a matching signed instance. Once
        // it has arrived, moving back to the original app is a cancellation.
        assert_eq!(
            arrival(Some(&origin), None, &receiver, true),
            Arrival::Inspect
        );
        assert_eq!(
            arrival(None, Some(&receiver), &origin, false),
            Arrival::Cancel
        );
    }

    #[test]
    fn an_active_receiver_wins_but_background_windows_must_be_unambiguous() {
        assert!(unambiguous(true, || panic!("already selected")));
        assert!(unambiguous(false, || Some(1)));
        for count in [None, Some(0), Some(2)] {
            assert!(!unambiguous(false, || count));
        }
    }

    #[test]
    fn a_writable_but_disabled_editor_cannot_accept_a_draft() {
        use accessibility_sys::{kAXErrorAPIDisabled, kAXErrorCannotComplete};
        let enabled = |flag: bool| Ok(CFBoolean::from(flag).into_CFType());
        for role in [kAXTextAreaRole, kAXTextFieldRole] {
            assert!(text_input(role, "", true));
            assert!(enabled_input(role, enabled(true)));
            assert!(!enabled_input(role, enabled(false)));
            assert!(!enabled_input(
                role,
                Ok(CFString::new("true").into_CFType())
            ));
            for status in [
                kAXErrorNoValue,
                kAXErrorCannotComplete,
                kAXErrorAPIDisabled,
                kAXErrorFailure,
            ] {
                assert!(!enabled_input(role, Err(status)));
            }
        }
        assert!(enabled_input(
            kAXTextAreaRole,
            Err(kAXErrorAttributeUnsupported)
        ));
        assert!(!enabled_input(
            kAXTextFieldRole,
            Err(kAXErrorAttributeUnsupported)
        ));
    }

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
        for (id, name, wrong_id) in [
            ("com.openai.codex", "ChatGPT", "com.openai.chat"),
            (
                "com.anthropic.claudefordesktop",
                "Claude",
                "com.openai.codex",
            ),
        ] {
            let path = format!("/Applications/{name}.app");
            assert!(verified_bundle(id, Path::new(&path)), "{name}");
            assert!(!verified_bundle(wrong_id, Path::new(&path)), "{name}");
        }
    }

    #[test]
    #[ignore = "Checks the signatures of running desktop assistants without opening them."]
    fn verify_running_destinations_without_activation() {
        for (id, name) in [
            ("com.openai.codex", "ChatGPT"),
            ("com.anthropic.claudefordesktop", "Claude"),
        ] {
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
