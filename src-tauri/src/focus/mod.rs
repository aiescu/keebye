//! Frontmost-app and secure-input detection for the insertion target.
//!
//! Assembles the [`FocusInfo`] the pure planner
//! ([`keebye_core::inject_plan::plan_injection`]) needs. Two platform arms
//! provide the same four probes:
//!
//! - `frontmost_bundle_id` — the app the transcript will be pasted into
//!   (macOS bundle id, e.g. `com.apple.Terminal`; Windows exe name, e.g.
//!   `WindowsTerminal.exe`). `inject_plan` matches both id styles.
//! - `secure_input_active` / `secure_field_focused` / `secure_input_culprit` —
//!   guard ordinary insertion. Directed assistant drafts also require a
//!   verified desktop process and a stable, writable, non-password control.
//!
//! [`focus_info`] is platform-agnostic: it just calls the four probes.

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
pub(crate) use macos::terminal_area;
#[cfg(target_os = "windows")]
pub(crate) use windows::{activate_assistant, assistant_input_ready, finish_assistant};

/// Assemble the full [`FocusInfo`] for the current insertion target.
pub fn focus_info() -> FocusInfo {
    FocusInfo {
        bundle_id: frontmost_bundle_id(),
        secure_input_active: secure_input_active(),
        secure_field_focused: secure_field_focused(),
        culprit: secure_input_culprit(),
    }
}
