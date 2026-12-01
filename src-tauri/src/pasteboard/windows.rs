//! Windows arm of the guarded clipboard dance, backed by `arboard`.
//!
//! The Windows clipboard is single-item text (as far as this app cares), so the
//! macOS multi-item / promise-backed complexity collapses to: read the prior
//! text, write the transcript, and restore the prior text only if we still own
//! the clipboard (its current text still equals what we wrote). A module `Mutex`
//! serializes access so a detached restore thread can't race the next write.
//!
//! Limitation: only plain text is snapshotted and restored. If the user's prior
//! clipboard held an image or files, restore falls back to clearing our text.
//! The owner can extend this with `arboard`'s image APIs later.

use std::sync::Mutex;

use arboard::Clipboard;

/// Serializes all clipboard access (parity with the macOS `PB_LOCK`), so the
/// detached restore thread never races a concurrent snapshot/write.
static CLIP_LOCK: Mutex<()> = Mutex::new(());

/// Eagerly-captured prior clipboard text (`None` if empty or unreadable). Opaque
/// by design — only [`restore_if_owned`] consumes it.
pub struct PasteboardSnapshot(Option<String>);

/// Records what [`write_tagged`] wrote so [`restore_if_owned`] can prove we still
/// own the clipboard (best-effort text comparison — Windows has no changeCount).
pub struct WriteSession {
    /// The exact text we placed on the clipboard.
    written: String,
}

/// Capture the current clipboard's plain text.
pub fn snapshot() -> PasteboardSnapshot {
    let _guard = CLIP_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let prior = Clipboard::new().ok().and_then(|mut cb| cb.get_text().ok());
    PasteboardSnapshot(prior)
}

/// Overwrite the clipboard with `text`. Returns the session used to guard a
/// later restore.
pub fn write_tagged(text: &str) -> anyhow::Result<WriteSession> {
    let _guard = CLIP_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    Clipboard::new()?.set_text(text.to_string())?;
    Ok(WriteSession {
        written: text.to_string(),
    })
}

/// Restore `snap` iff we still own the clipboard: its current text still equals
/// what [`write_tagged`] wrote (i.e. the user has not copied anything since).
/// Returns whether it restored.
pub fn restore_if_owned(snap: &PasteboardSnapshot, session: &WriteSession) -> bool {
    let _guard = CLIP_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(mut cb) = Clipboard::new() else {
        return false;
    };
    // Ownership check: only restore if the clipboard still holds our write.
    match cb.get_text() {
        Ok(current) if current == session.written => {}
        _ => return false,
    }
    match &snap.0 {
        Some(prior) => cb.set_text(prior.clone()).is_ok(),
        // Nothing to restore to: best-effort clear so our transcript doesn't
        // linger on the clipboard.
        None => cb.clear().is_ok(),
    }
}

/// Test/helper: replace the clipboard with a single plain-text item.
pub fn set_plain_text(text: &str) {
    let _guard = CLIP_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if let Ok(mut cb) = Clipboard::new() {
        let _ = cb.set_text(text.to_string());
    }
}

/// Test/helper: read the clipboard's plain text, if any.
pub fn read_plain_text() -> Option<String> {
    let _guard = CLIP_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    Clipboard::new().ok().and_then(|mut cb| cb.get_text().ok())
}
