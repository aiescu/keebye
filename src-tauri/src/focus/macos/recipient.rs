//! The app that gets the words. Usually the one in front, but a floating panel
//! such as Spotlight, Raycast or Alfred has the keyboard without being in
//! front. The choice itself is [`keebye_core::inject_plan::Recipient`].

use std::cell::Cell;
use std::time::Instant;

use accessibility_sys::{
    kAXErrorCannotComplete, kAXErrorSuccess, kAXFocusedUIElementAttribute,
    AXUIElementCreateApplication, AXUIElementCreateSystemWide, AXUIElementGetPid,
    AXUIElementSetMessagingTimeout,
};
use core_foundation::base::{CFType, TCFType};
use keebye_core::inject_plan::{self, Focused};
use objc2::rc::Retained;
use objc2_app_kit::NSRunningApplication;

use crate::paste_key::{can_post, covers, foreground_pid};

/// Seconds an app gets to name its focused control. One that hangs must not
/// hold up the insertion.
const ANSWER_LIMIT: f32 = 0.025;

pub(crate) struct Recipient {
    pub(crate) bundle_id: Option<String>,
    pinned: inject_plan::Recipient,
    asked: Cell<Instant>,
}

impl Recipient {
    pub(crate) fn pid(&self) -> Option<i32> {
        self.pinned.pid()
    }

    pub(crate) fn unchanged(&self) -> bool {
        let front = foreground_pid();
        let ask = || {
            self.asked.set(Instant::now());
            focused(None)
        };
        let since = self.asked.get().elapsed();
        self.pinned
            .unchanged(front, since, ask, |pid| is_panel(pid, front))
    }
}

pub(crate) fn recipient() -> Recipient {
    let front = foreground_pid();
    let own = std::process::id() as i32;
    // An app that is asked without access makes macOS put up a request.
    let focused = if can_post() {
        focused(None)
    } else {
        Focused::Unknown
    };
    let asked = Cell::new(Instant::now());
    let pinned = inject_plan::Recipient::pin(front, focused, own, |pid| is_panel(pid, front));
    let bundle_id = pinned
        .pid()
        .and_then(running)
        .and_then(|app| app.bundleIdentifier())
        .map(|id| id.to_string());
    Recipient {
        bundle_id,
        pinned,
        asked,
    }
}

fn running(pid: i32) -> Option<Retained<NSRunningApplication>> {
    NSRunningApplication::runningApplicationWithProcessIdentifier(pid)
        .filter(|app| !app.isTerminated())
}

/// The front app can show a control of a helper process in its own window, such
/// as a web page or the Save panel, and hands the keys on itself. So ask it
/// before sending them past it. If it hangs, a panel above it still gets them.
fn is_panel(pid: i32, front: Option<i32>) -> bool {
    running(pid).is_some()
        && !front
            .filter(|&front| running(front).is_some_and(|app| covers(&app)))
            .is_some_and(|front| focused(Some(front)) == Focused::In(pid))
}

/// Who owns the focused control of one app, or of whichever has the keyboard.
fn focused(app: Option<i32>) -> Focused {
    // SAFETY: both AX references are +1 and adopted exactly once. Only the
    // owning process is read, never the role, title or contents.
    unsafe {
        let asked = match app {
            Some(pid) => AXUIElementCreateApplication(pid),
            None => AXUIElementCreateSystemWide(),
        };
        if asked.is_null() {
            return Focused::Unknown;
        }
        let _asked = CFType::wrap_under_create_rule(asked.cast());
        if AXUIElementSetMessagingTimeout(asked, ANSWER_LIMIT) != kAXErrorSuccess {
            return Focused::Unknown;
        }
        let control = super::read_ax_element(asked, kAXFocusedUIElementAttribute);
        // Set on the system-wide element, the limit holds for the whole
        // process. Zero restores the default, which the password check needs.
        AXUIElementSetMessagingTimeout(asked, 0.0);
        let control = match control {
            Ok(control) => control,
            Err(error) if error == kAXErrorCannotComplete => return Focused::Silent,
            Err(_) => return Focused::Unknown,
        };
        let _control = CFType::wrap_under_create_rule(control.cast());
        let mut pid = 0;
        if AXUIElementGetPid(control, &mut pid) != kAXErrorSuccess {
            return Focused::Unknown;
        }
        Focused::In(pid)
    }
}
