//! Guarded macOS pasteboard snapshot / tagged write / restore.
//!
//! The text-insertion path (modeled on VoiceInk) is: capture the user's
//! current clipboard, overwrite it with the transcript, synthesize Cmd-V,
//! then put the user's clipboard back — but *only* if we still own what we
//! wrote. Clipboard-manager races are the single largest support burden of
//! dictation apps, so the ownership guards here are the whole point:
//!
//! - **Eager snapshot.** Pasteboard items are promise-backed; their data can
//!   vanish. [`snapshot`] materializes every type's bytes at capture time.
//! - **Tagged, transient write.** [`write_tagged`] stamps a fresh UUID under
//!   `com.keebye.session` and marks the write `org.nspasteboard.TransientType`
//!   so well-behaved clipboard managers skip it (see nspasteboard.org).
//! - **Guarded restore.** [`restore_if_owned`] checks the pasteboard's
//!   `changeCount`, our session UUID and the actual bytes. AppKit allows a
//!   writer to replace data without changing ownership or the count.
//!
//! Threading: `NSPasteboard` is not `MainThreadOnly` in objc2-app-kit, so this
//! runs on any thread (tests use worker threads). A module `Mutex` serializes
//! every public entry point.

use std::sync::Mutex;

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{NSPasteboard, NSPasteboardItem, NSPasteboardWriting};
use objc2_foundation::{NSArray, NSCopying, NSData, NSString};
use uuid::Uuid;

// All unit tests exercise the production entry points on a private pasteboard.
// The general pasteboard is unavailable to this module in test builds.
#[cfg(test)]
#[path = "macos_tests.rs"]
mod tests;
#[cfg(test)]
use tests::clipboard;

#[cfg(not(test))]
fn clipboard() -> Retained<NSPasteboard> {
    NSPasteboard::generalPasteboard()
}

/// UTI for plain UTF-8 text (`NSPasteboardTypeString`).
const UTTI_PLAIN_TEXT: &str = "public.utf8-plain-text";
/// Custom UTI carrying our per-write session UUID (ownership tag).
const UTTI_SESSION: &str = "com.keebye.session";
/// Community convention: writers set this so clipboard managers skip the item.
const UTTI_TRANSIENT: &str = "org.nspasteboard.TransientType";
/// A directed handoff is never a clipboard-history entry or a new backup.
const UTTI_CONCEALED: &str = "org.nspasteboard.ConcealedType";
const MAX_DRAFT_BYTES: usize = 4 * 1024 * 1024;
const MAX_DRAFT_ITEMS: usize = 64;
const MAX_DRAFT_FORMATS: usize = 32;

/// Serializes all pasteboard access. `NSPasteboard` mutations are not atomic
/// across `clearContents`/`writeObjects`, and tests hammer this from multiple
/// threads; the guard keeps snapshot/write/restore from interleaving.
static PB_LOCK: Mutex<()> = Mutex::new(());

// Preserve the distinction between an unavailable promise and zero bytes.
type Format = (String, Option<Vec<u8>>);

/// Eagerly-materialized copy of the pasteboard: one entry per item, each a
/// list of `(UTI, bytes)` pairs. Opaque by design — only [`restore_if_owned`]
/// consumes it.
pub struct PasteboardSnapshot {
    items: Vec<Vec<Format>>,
    /// Only a complete snapshot authorizes a directed replacement.
    draft_count: Option<isize>,
}

/// Records what [`write_tagged`] put on the pasteboard so [`restore_if_owned`]
/// can prove we still own it.
pub struct WriteSession {
    /// The UUID written under [`UTTI_SESSION`].
    pub uuid: String,
    /// Ownership generation returned by `clearContents`.
    pub change_count: isize,
    written: String,
    draft: bool,
}

fn same_data(item: &NSPasteboardItem, ty: &str, expected: &[u8]) -> bool {
    item.dataForType(&NSString::from_str(ty))
        .is_some_and(|data| {
            if data.len() != expected.len() {
                return false;
            }
            // NSCopying gives an immutable NSData, retaining immutable values
            // without a second Rust allocation for e.g. a large screenshot.
            let fixed = data.copy();
            // SAFETY: the immutable copy lives through this byte comparison.
            unsafe { fixed.as_bytes_unchecked() == expected }
        })
}

impl PasteboardSnapshot {
    /// The ordinary paste path accepts whatever could be read.
    pub fn complete(&self) -> bool {
        true
    }

    /// A second generation check alone misses setData:forType: updates.
    /// Compare one representation at a time to avoid a second full snapshot.
    fn matches(&self, pb: &NSPasteboard, expected_count: isize) -> bool {
        pb.changeCount() == expected_count
            && pb.pasteboardItems().is_some_and(|items| {
                items.count() == self.items.len()
                    && self.items.iter().enumerate().all(|(i, expected)| {
                        let item = items.objectAtIndex(i);
                        let types = item.types();
                        types.count() == expected.len()
                            && expected.iter().enumerate().all(|(t, (ty, bytes))| {
                                let key = types.objectAtIndex(t);
                                key.to_string() == *ty
                                    && match bytes {
                                        Some(bytes) => same_data(&item, ty, bytes),
                                        None => item.dataForType(&key).is_none(),
                                    }
                            })
                    })
            })
            && pb.changeCount() == expected_count
    }
}

/// Capture the current pasteboard, reading every type's bytes eagerly.
///
/// Items are promise-backed, so data must be pulled *now*; types whose
/// `dataForType` returns nil are skipped.
pub fn snapshot() -> PasteboardSnapshot {
    // The ordinary paste path has historically tolerated unavailable promised types.
    capture(false).expect("a best-effort snapshot has no rejection path")
}

/// A cross-app handoff is optional. Leave the clipboard alone if it is
/// changing, contains unresolvable promises, or needs a very large copy.
pub fn draft_snapshot() -> Option<PasteboardSnapshot> {
    capture(true)
}

/// Inspect *all* advertised formats before materializing any data. Unknown
/// private formats, password-manager markers, file promises and concealed
/// drafts must not be copied by an optional cross-app handoff.
fn supported(item: &NSPasteboardItem) -> bool {
    let types = item.types();
    if !(1..=MAX_DRAFT_FORMATS).contains(&types.count()) {
        return false;
    }
    let (mut text, mut session, mut transient) = (false, false, false);
    let mut requires_plain_text = false;
    let (mut uikit_image, mut image) = (false, false);
    for i in 0..types.count() {
        match types.objectAtIndex(i).to_string().as_str() {
            UTTI_PLAIN_TEXT => text = true,
            UTTI_SESSION => session = true,
            UTTI_TRANSIENT => transient = true,
            // Some editors include generic text aliases. Chromium adds source
            // metadata and, for Electron editors, the app's own formats.
            // Preserve them only alongside UTF-8 text on this item, and never
            // publish them with our draft.
            "public.text"
            | "public.plain-text"
            | "org.chromium.source-url"
            | "org.chromium.internal.source-rfh-token"
            | "org.chromium.web-custom-data" => requires_plain_text = true,
            // Copied screenshots can carry a UIKit representation alongside
            // the public image formats. Keep it opaque and restore it only.
            "com.apple.uikit.image" => uikit_image = true,
            "public.png" | "public.tiff" | "public.jpeg" | "public.heic" => image = true,
            "public.utf16-plain-text"
            | "public.utf16-external-plain-text"
            | "public.rtf"
            | "public.html"
            | "com.apple.flat-rtfd"
            | "com.adobe.pdf"
            | "public.url"
            | "public.url-name" => {}
            _ => return false,
        }
    }
    if (requires_plain_text && !text) || (uikit_image && !image) {
        return false;
    }
    // Keebye's explicit Copy fallback is plain tagged text. Do not treat
    // another app's transient clipboard as an ordinary copy.
    (!session && !transient) || (text && session && transient && types.count() == 3)
}

fn capture(strict: bool) -> Option<PasteboardSnapshot> {
    let _guard = PB_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let pb = clipboard();
    let change_count = pb.changeCount();
    let mut budget = MAX_DRAFT_BYTES;
    let mut out = Vec::new();
    if let Some(items) = pb.pasteboardItems() {
        if strict
            && (items.count() > MAX_DRAFT_ITEMS
                || !(0..items.count()).all(|i| supported(&items.objectAtIndex(i))))
        {
            return None;
        }
        for i in 0..items.count() {
            let item = items.objectAtIndex(i);
            let mut entries = Vec::new();
            let types = item.types();
            for t in 0..types.count() {
                let ty = types.objectAtIndex(t);
                if let Some(data) = item.dataForType(&ty) {
                    if strict {
                        budget = budget.checked_sub(data.len())?;
                    }
                    entries.push((ty.to_string(), Some(data.to_vec())));
                } else if strict {
                    return None;
                } else {
                    entries.push((ty.to_string(), None));
                }
            }
            if strict && entries.is_empty() {
                return None;
            }
            out.push(entries);
        }
    } else if strict {
        // AppKit returns an empty array for an empty board, nil on error.
        return None;
    }
    if strict && pb.changeCount() != change_count {
        return None;
    }
    Some(PasteboardSnapshot {
        items: out,
        draft_count: strict.then_some(change_count),
    })
}

/// Remember which clipboard we intend to replace, before a slow snapshot or
/// a focus check. A continuation must still own the preceding piece.
pub(crate) fn generation() -> isize {
    clipboard().changeCount()
}

pub(crate) fn write_piece(
    text: &str,
    initial: isize,
    previous: Option<&WriteSession>,
    backup: Option<&PasteboardSnapshot>,
) -> anyhow::Result<Option<WriteSession>> {
    write_when(
        text,
        backup,
        false,
        |pb| match previous {
            Some(session) => owned(pb, session),
            None => match backup {
                Some(snap) => snap.matches(pb, initial),
                None => pb.changeCount() == initial,
            },
        },
        NSPasteboard::writeObjects,
    )
}

/// Clear the pasteboard and write a single tagged, transient item carrying
/// `text`. Returns the session used to guard a later restore.
pub fn write_tagged(text: &str) -> anyhow::Result<WriteSession> {
    write(text, None, NSPasteboard::writeObjects)
}

pub fn write_draft(text: &str, snap: &PasteboardSnapshot) -> anyhow::Result<WriteSession> {
    write(text, Some(snap), NSPasteboard::writeObjects)
}

fn write(
    text: &str,
    snap: Option<&PasteboardSnapshot>,
    publish: impl FnOnce(&NSPasteboard, &NSArray<ProtocolObject<dyn NSPasteboardWriting>>) -> bool,
) -> anyhow::Result<WriteSession> {
    write_when(text, snap, snap.is_some(), |_| true, publish)?
        .ok_or_else(|| anyhow::anyhow!("Clipboard changed"))
}

fn write_when(
    text: &str,
    snap: Option<&PasteboardSnapshot>,
    draft: bool,
    current: impl FnOnce(&NSPasteboard) -> bool,
    publish: impl FnOnce(&NSPasteboard, &NSArray<ProtocolObject<dyn NSPasteboardWriting>>) -> bool,
) -> anyhow::Result<Option<WriteSession>> {
    anyhow::ensure!(!text.contains('\0'), "Clipboard text contains a NUL");
    anyhow::ensure!(
        !draft || text.len() <= MAX_DRAFT_BYTES,
        "Clipboard draft is too large"
    );
    let _guard = PB_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let uuid = Uuid::new_v4().to_string();
    let pb = clipboard();
    let item = NSPasteboardItem::new();
    anyhow::ensure!(
        item.setData_forType(
            &NSData::with_bytes(text.as_bytes()),
            &NSString::from_str(UTTI_PLAIN_TEXT),
        ),
        "Could not prepare clipboard item"
    );
    anyhow::ensure!(
        item.setData_forType(
            &NSData::with_bytes(uuid.as_bytes()),
            &NSString::from_str(UTTI_SESSION),
        ),
        "Could not prepare clipboard item"
    );
    anyhow::ensure!(
        item.setData_forType(
            &NSData::with_bytes(b"1"),
            &NSString::from_str(UTTI_TRANSIENT),
        ),
        "Could not prepare clipboard item"
    );
    if draft {
        anyhow::ensure!(
            item.setData_forType(
                &NSData::with_bytes(b"1"),
                &NSString::from_str(UTTI_CONCEALED)
            ),
            "Could not mark the draft as concealed"
        );
    }

    let writer: &ProtocolObject<dyn NSPasteboardWriting> = ProtocolObject::from_ref(&*item);
    let objects = NSArray::from_slice(&[writer]);
    if draft {
        anyhow::ensure!(
            snap.is_some_and(|s| s.draft_count.is_some_and(|count| s.matches(&pb, count))),
            "Clipboard changed"
        );
    }
    let written = text.to_owned();
    if !current(&pb) {
        return Ok(None);
    }
    let session = WriteSession {
        uuid,
        written,
        draft,
        change_count: pb.clearContents(),
    };
    let published = pb.changeCount() == session.change_count && publish(&pb, &objects);
    if !published || !owned(&pb, &session) {
        // A failed publication can leave the board empty or even leave the
        // tagged item present. Only undo our own changes. A different writer
        // may have supplied data without incrementing the ownership count.
        if let Some(snap) = snap {
            let safe_to_rollback = || {
                pb.changeCount() == session.change_count
                    && (pb.pasteboardItems().is_some_and(|items| items.count() == 0)
                        || owned(&pb, &session))
                    && pb.changeCount() == session.change_count
            };
            if safe_to_rollback() {
                replace_items(&pb, snap, safe_to_rollback);
            }
        }
        anyhow::bail!("Could not confirm the clipboard write");
    }
    Ok(Some(session))
}

pub fn owns_write(session: &WriteSession) -> bool {
    let _guard = PB_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    owned(&clipboard(), session)
}

fn owned(pb: &NSPasteboard, session: &WriteSession) -> bool {
    pb.changeCount() == session.change_count
        && pb.pasteboardItems().is_some_and(|items| {
            if items.count() != 1 {
                return false;
            }
            let item = items.objectAtIndex(0);
            item.types().count() == if session.draft { 4 } else { 3 }
                && same_data(&item, UTTI_SESSION, session.uuid.as_bytes())
                && same_data(&item, UTTI_TRANSIENT, b"1")
                && (!session.draft || same_data(&item, UTTI_CONCEALED, b"1"))
                && same_data(&item, UTTI_PLAIN_TEXT, session.written.as_bytes())
        })
        && pb.changeCount() == session.change_count
}

/// Restore only while both ownership and contents still match. Reconstruct
/// fresh items because AppKit won't let us publish used items twice.
pub fn restore_if_owned(snap: &PasteboardSnapshot, session: &WriteSession) -> bool {
    let _guard = PB_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let pb = clipboard();

    owned(&pb, session) && replace_items(&pb, snap, || owned(&pb, session))
}

fn replace_items(
    pb: &NSPasteboard,
    snap: &PasteboardSnapshot,
    still_owned: impl FnOnce() -> bool,
) -> bool {
    let mut items = Vec::with_capacity(snap.items.len());
    for entries in &snap.items {
        if entries.iter().all(|(_, bytes)| bytes.is_none()) {
            return false;
        }
        let item = NSPasteboardItem::new();
        for (ty, bytes) in entries {
            let Some(bytes) = bytes else { continue };
            if !item.setData_forType(&NSData::with_bytes(bytes), &NSString::from_str(ty)) {
                return false;
            }
        }
        items.push(item);
    }
    let writers: Vec<&ProtocolObject<dyn NSPasteboardWriting>> = items
        .iter()
        .map(|i| ProtocolObject::from_ref(&**i))
        .collect();
    let objects = NSArray::from_slice(&writers);
    if !still_owned() {
        return false;
    }
    let cleared = pb.clearContents();
    pb.changeCount() == cleared && (items.is_empty() || pb.writeObjects(&objects))
}

/// Test helper: replace the pasteboard with a single plain-text item.
pub fn set_plain_text(text: &str) {
    let _guard = PB_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let pb = clipboard();
    pb.clearContents();
    let s = NSString::from_str(text);
    let writer: &ProtocolObject<dyn NSPasteboardWriting> = ProtocolObject::from_ref(&*s);
    let objects = NSArray::from_slice(&[writer]);
    pb.writeObjects(&objects);
}

/// Test helper: read the pasteboard's plain UTF-8 text, if any.
pub fn read_plain_text() -> Option<String> {
    let _guard = PB_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let pb = clipboard();
    pb.dataForType(&NSString::from_str(UTTI_PLAIN_TEXT))
        .map(|d| String::from_utf8_lossy(&d.to_vec()).into_owned())
}
