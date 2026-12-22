//! Guarded clipboard snapshot / tagged write / restore.
//!
//! The text-insertion path (modeled on VoiceInk) is: capture the user's current
//! clipboard, overwrite it with the transcript, synthesize the paste shortcut,
//! then put the user's clipboard back — but *only* if we still own what we
//! wrote. Two platform arms share the same public surface
//! (`snapshot` / `write_tagged` / `restore_if_owned` / `set_plain_text` /
//! `read_plain_text`), so [`crate::injector`] needs no platform branch. The
//! `PasteboardSnapshot` / `WriteSession` types are opaque and platform-specific.
//!
//! - **macOS** ([`macos`]): full `NSPasteboard` multi-item snapshot with a
//!   per-write UUID ownership tag and `changeCount` guard.
//! - **Windows** ([`windows`]): each operation holds the clipboard open.
//!   Check the OS sequence number and contents before restoring anything.
//!   A snapshot copies every format that is plain memory and says when that
//!   is not everything. Directed drafts decline all but plain text.

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::{
    draft_snapshot, owns_write, read_plain_text, restore_if_owned, set_plain_text, snapshot,
    write_draft, write_tagged, PasteboardSnapshot, WriteSession,
};

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
pub use windows::{
    draft_snapshot, owns_write, read_plain_text, restore_if_owned, set_plain_text, snapshot,
    write_draft, write_tagged, PasteboardSnapshot, WriteSession,
};

#[cfg(target_os = "macos")]
pub(crate) use macos::{generation, write_piece};
#[cfg(target_os = "windows")]
pub(crate) use windows::{generation, write_piece};
