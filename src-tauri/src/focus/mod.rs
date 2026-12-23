//! Frontmost-app and secure-input detection for the insertion target.
//!
//! Assembles the [`FocusInfo`] the pure planner
//! ([`keebye_core::inject_plan::plan_injection`]) needs. Two platform arms
//! provide the same four probes:
//!
//! - `frontmost_bundle_id` — the app in front (macOS bundle id, e.g.
//!   `com.apple.Terminal`; Windows exe name, e.g. `WindowsTerminal.exe`).
//!   `inject_plan` matches both id styles. A transcript goes to `recipient`.
//! - `secure_input_active` / `secure_field_focused` / `secure_input_culprit` —
//!   guard ordinary insertion. Directed assistant drafts also require a
//!   verified desktop process and a stable, writable, non-password control.
//!
//! [`focus_info`] just calls the four probes. On Windows the one for password
//! fields can also say that it does not know.

use keebye_core::inject_plan::FocusInfo;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::{
    frontmost_bundle_id, secure_field_focused, secure_input_active, secure_input_culprit,
};

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
pub use windows::{
    frontmost_bundle_id, secure_field_focused, secure_input_active, secure_input_culprit,
};

#[cfg(target_os = "macos")]
pub(crate) use macos::assistant::{activate_assistant, assistant_input_ready, finish_assistant};
#[cfg(target_os = "macos")]
pub(crate) use macos::{recipient::recipient, terminal_area};
#[cfg(target_os = "windows")]
pub(crate) use windows::{activate_assistant, assistant_input_ready, finish_assistant};

/// The app that gets the words. On Windows the window with the keyboard is always
/// the one in front, and keys follow the focus.
#[cfg(target_os = "windows")]
pub(crate) struct Recipient {
    pub(crate) bundle_id: Option<String>,
}

#[cfg(target_os = "windows")]
impl Recipient {
    pub(crate) fn pid(&self) -> Option<i32> {
        None
    }

    pub(crate) fn unchanged(&self) -> bool {
        frontmost_bundle_id() == self.bundle_id
    }
}

#[cfg(target_os = "windows")]
pub(crate) fn recipient() -> Recipient {
    Recipient {
        bundle_id: frontmost_bundle_id(),
    }
}

/// Assemble the full [`FocusInfo`] for the app in front.
pub fn focus_info() -> FocusInfo {
    let bundle_id = frontmost_bundle_id();
    let secure_input_active = secure_input_active();
    #[cfg(target_os = "macos")]
    let password_field = Some(secure_field_focused());
    #[cfg(target_os = "windows")]
    let password_field = windows::password_field();
    FocusInfo {
        bundle_id,
        secure_input_active,
        secure_field_focused: password_field == Some(true),
        focus_unknown: password_field.is_none(),
        culprit: secure_input_culprit(),
    }
}
