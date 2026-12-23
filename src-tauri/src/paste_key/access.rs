//! macOS access checks are advisory. Never cache the answer or prompt from
//! an insertion worker. On 27.3+ general AX trust can mean just one app.
use core_foundation::{base::TCFType, dictionary::CFDictionary, string::CFString};
use core_foundation_sys::string::CFStringRef;
use objc2_app_kit::{NSRunningApplication, NSWorkspace};
use std::ffi::CStr;

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGPreflightPostEventAccess() -> bool;
    fn CGRequestPostEventAccess() -> bool;
}

pub(crate) fn posting_allowed() -> bool {
    // SAFETY: a read-only system predicate. Never prompt during a status check.
    unsafe { CGPreflightPostEventAccess() }
}

/// Only for an explicit "Request typing access" click. The OS owns the
/// decision. Availability checks and actual insertions must never prompt.
pub(crate) fn request_posting() {
    if !posting_allowed() {
        // SAFETY: this parameterless CoreGraphics request presents system UI.
        // Verify the live grant again on return instead of caching the reply.
        unsafe { CGRequestPostEventAccess() };
    }
}

pub(crate) fn can_post() -> bool {
    // SAFETY: read-only. General AX trust alone can be just an Ask First entry.
    unsafe { accessibility_sys::AXIsProcessTrusted() && posting_allowed() }
}

/// These exported CFString constants were added after our deployment target.
/// Look up their addresses, never hardcode the private values they contain.
fn ax_constant(symbol: &'static CStr) -> Option<CFString> {
    // SAFETY: the two call sites name exported CFStringRef globals in the
    // already linked ApplicationServices framework. They are never owned here.
    unsafe {
        let address = libc::dlsym(libc::RTLD_DEFAULT, symbol.as_ptr()).cast::<CFStringRef>();
        let value = *address.as_ref()?;
        (!value.is_null()).then(|| CFString::wrap_under_get_rule(value))
    }
}

fn trusted_for(key: CFString, target: CFString) -> bool {
    let options = CFDictionary::from_CFType_pairs(&[(key, target)]);
    // SAFETY: both CF strings are retained by this local dictionary.
    unsafe { accessibility_sys::AXIsProcessTrustedWithOptions(options.as_concrete_TypeRef()) }
}

fn target_key() -> Option<CFString> {
    ax_constant(c"kAXTrustedCheckOptionTargetBundleIdentifier")
}

/// Whether the access covers this app. Keebye needs none for itself.
pub(crate) fn covers(app: &NSRunningApplication) -> bool {
    if app.processIdentifier() == std::process::id() as i32 {
        return true;
    }
    let Some(key) = target_key() else {
        return true;
    };
    let target = match app.bundleIdentifier() {
        Some(bundle) => Some(CFString::new(&bundle.to_string())),
        None => ax_constant(c"kAXTrustedCheckTargetAllApplications"),
    };
    target.is_some_and(|target| trusted_for(key, target))
}

/// Whether this macOS gives the access per app, on a page of its own.
pub(crate) fn typing_moved() -> bool {
    target_key().is_some()
}

pub(crate) fn scope() -> &'static str {
    if !can_post() {
        return "blocked";
    }
    if let Some(key) = target_key() {
        let all = ax_constant(c"kAXTrustedCheckTargetAllApplications");
        if !all.is_some_and(|target| trusted_for(key, target)) {
            return "selected";
        }
    }
    "granted"
}

pub(crate) fn foreground_pid() -> Option<i32> {
    let app = NSWorkspace::sharedWorkspace().frontmostApplication()?;
    let pid = app.processIdentifier();
    (pid > 0 && !app.isTerminated()).then_some(pid)
}

/// Pin the intended destination before preparing any keystrokes: the process
/// `to`, or the front app. A changed destination must never receive the second
/// half of a press or a long text.
pub(super) fn recipient(to: Option<i32>) -> Option<i32> {
    if !can_post() {
        return None;
    }
    let app = match to {
        Some(pid) => NSRunningApplication::runningApplicationWithProcessIdentifier(pid)?,
        None => NSWorkspace::sharedWorkspace().frontmostApplication()?,
    };
    let pid = app.processIdentifier();
    (pid > 0 && !app.isTerminated() && covers(&app)).then_some(pid)
}
