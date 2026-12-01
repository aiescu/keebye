//! Global push-to-talk hotkey listener.
//!
//! Watches a single key system-wide, feeds key-down/up events into
//! [`keebye_core::hotkey::HotkeyMachine`], and forwards the resulting [`Cmd`]s
//! to the caller via `on_cmd`. Whether the key is held to talk or tapped to
//! start and stop is the machine's business; the arms only tell it which
//! (`trigger`) and when another key goes down (on macOS also a mouse button
//! or the wheel), and pass on what it notices besides commands (`on_note`).
//! Two platform arms share this public API:
//!
//! - **macOS** ([`macos`]): a `CGEventTap` on a dedicated `CFRunLoop` thread. Can
//!   observe Fn and distinguish right-side modifiers; rides Accessibility trust.
//! - **Windows** ([`windows`]): a `WH_KEYBOARD_LL` low-level keyboard hook on a
//!   dedicated message-loop thread. Windows has no Fn key, so [`HotKey::Fn`] maps
//!   to Right-Ctrl there (see [`HotKey`]).
//!
//! Both expose the same [`spawn_tap`] / [`TapHandle`] surface so the rest of the
//! app (`app_state`) needs no platform branches.
//!
//! [`Cmd`]: keebye_core::hotkey::Cmd

/// Which physical key acts as the push-to-talk hotkey.
///
/// The variants match the persisted `settings.hotkey` strings
/// (`"Fn" | "LeftCmd" | "RightCmd" | "LeftOption" | "RightOption"`) on every
/// platform. Because Windows has no Fn/Globe key, the Windows arm maps
/// [`HotKey::Fn`] to **Right-Ctrl** (see `hotkey_tap::windows`); on macOS it is
/// the real Fn key.
///
/// Left and right siblings are separate variants all the way down: they share a
/// generic `CGEventFlags` bit on macOS, so only the per-side NX device bit (and
/// the distinct virtual keycode) can tell them apart.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HotKey {
    /// macOS: Fn / Globe key. Windows: Right-Ctrl (no Fn key exists).
    Fn,
    /// Exact modifiers plus one physical non-modifier key.
    Custom(keebye_core::custom_hotkey::Chord),
    /// Left Command (macOS) / Left Win (Windows).
    LeftCmd,
    /// Right Command (macOS) / Right Win (Windows).
    RightCmd,
    /// Left Option / Left Alt.
    LeftOption,
    /// Right Option / Right Alt.
    RightOption,
}

impl HotKey {
    pub fn id(self) -> String {
        match self {
            Self::Custom(chord) => chord.id(),
            Self::Fn => "Fn".into(),
            Self::LeftCmd => "LeftCmd".into(),
            Self::RightCmd => "RightCmd".into(),
            Self::LeftOption => "LeftOption".into(),
            Self::RightOption => "RightOption".into(),
        }
    }
}

/// Why installing the hotkey listener failed. Shared across platforms so
/// `app_state` handles both arms uniformly.
#[derive(Debug, PartialEq)]
pub enum TapError {
    /// macOS: the process lacks Accessibility trust (`AXIsProcessTrusted` ==
    /// false). Windows never returns this (no equivalent gate). Onboarding is
    /// responsible for prompting; we never prompt here.
    NotTrusted,
    /// The OS refused to install the listener (tap/hook creation or its run
    /// loop / message loop failed to start).
    CreateFailed,
}

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::{spawn_tap, TapHandle};

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
pub use windows::{spawn_tap, TapHandle};
