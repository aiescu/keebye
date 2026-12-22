//! Synthetic paste keystroke: Command-V on macOS, Ctrl-V on Windows.
//!
//! After [`crate::pasteboard::write_tagged`] stages the transcript on the
//! clipboard, [`press_cmd_v`] synthesizes the platform paste shortcut so the
//! frontmost app pastes it. Two arms share the [`PasteError`] type:
//!
//! - **macOS** ([`macos`]): `CGEventPostToPid` of a Command-flagged `kVK_ANSI_V`,
//!   gated on Accessibility trust.
//! - **Windows** ([`windows`]): `enigo` (SendInput) Ctrl-V. No trust gate.
//!
//! `press_key` presses one bare key (Return or Escape) for a spoken command
//! (`keebye_core::voice_command`), with the same trust gate.

#[derive(Debug, PartialEq)]
pub enum PasteError {
    /// macOS only: the process lacks Accessibility trust, so synthesized events
    /// would be silently dropped. Onboarding is responsible for prompting.
    /// Windows never returns this.
    NotTrusted,
    /// Event source / synthetic-input creation failed.
    EventCreateFailed,
}

#[cfg(target_os = "macos")]
mod access;
#[cfg(target_os = "macos")]
pub(crate) use access::{
    foreground_pid, posting_allowed, request_posting, scope as insertion_access,
};
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub(crate) use macos::{prepare_paste, press_key_checked, type_while};
#[cfg(target_os = "macos")]
pub use macos::{press_cmd_v, press_key, type_text};

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
pub(crate) use windows::type_while;
#[cfg(target_os = "windows")]
pub use windows::{press_cmd_v, press_key, type_text};

#[cfg(target_os = "windows")]
pub(crate) fn prepare_paste() -> impl FnOnce() -> Result<(), PasteError> {
    press_cmd_v
}
