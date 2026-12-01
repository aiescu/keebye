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
//! - **Guarded restore.** [`restore_if_owned`] restores only when both the
//!   pasteboard's `changeCount` is unchanged since our write *and* our session
//!   UUID is still present — i.e. the user has not copied anything in between.
//!
//! Threading: `NSPasteboard` is not `MainThreadOnly` in objc2-app-kit, so this
//! runs on any thread (tests use worker threads). A module `Mutex` serializes
//! every public entry point.

use std::sync::Mutex;

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{NSPasteboard, NSPasteboardItem, NSPasteboardWriting};
use objc2_foundation::{NSArray, NSData, NSString};
use uuid::Uuid;

/// UTI for plain UTF-8 text (`NSPasteboardTypeString`).
const UTTI_PLAIN_TEXT: &str = "public.utf8-plain-text";
/// Custom UTI carrying our per-write session UUID (ownership tag).
const UTTI_SESSION: &str = "com.keebye.session";
/// Community convention: writers set this so clipboard managers skip the item.
const UTTI_TRANSIENT: &str = "org.nspasteboard.TransientType";

/// Serializes all pasteboard access. `NSPasteboard` mutations are not atomic
/// across `clearContents`/`writeObjects`, and tests hammer this from multiple
/// threads; the guard keeps snapshot/write/restore from interleaving.
static PB_LOCK: Mutex<()> = Mutex::new(());

/// Eagerly-materialized copy of the pasteboard: one entry per item, each a
/// list of `(UTI, bytes)` pairs. Opaque by design — only [`restore_if_owned`]
/// consumes it.
pub struct PasteboardSnapshot(Vec<Vec<(String, Vec<u8>)>>);

/// Records what [`write_tagged`] put on the pasteboard so [`restore_if_owned`]
/// can prove we still own it.
pub struct WriteSession {
    /// The UUID written under [`UTTI_SESSION`].
    pub uuid: String,
    /// `changeCount()` observed immediately after our write.
    pub change_count: isize,
}

/// Capture the current pasteboard, reading every type's bytes eagerly.
///
/// Items are promise-backed, so data must be pulled *now*; types whose
/// `dataForType` returns nil are skipped.
pub fn snapshot() -> PasteboardSnapshot {
    // Recover the guard on poisoning: a panic in one objc2 call must not wedge
    // every future pasteboard op (which would hang dictation until restart).
    let _guard = PB_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let pb = NSPasteboard::generalPasteboard();
    let mut items_out = Vec::new();
    if let Some(items) = pb.pasteboardItems() {
        for i in 0..items.count() {
            let item = items.objectAtIndex(i);
            let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
            let types = item.types();
            for t in 0..types.count() {
                let ty = types.objectAtIndex(t);
                if let Some(data) = item.dataForType(&ty) {
                    entries.push((ty.to_string(), data.to_vec()));
                }
            }
            items_out.push(entries);
        }
    }
    PasteboardSnapshot(items_out)
}

/// Clear the pasteboard and write a single tagged, transient item carrying
/// `text`. Returns the session used to guard a later restore.
pub fn write_tagged(text: &str) -> anyhow::Result<WriteSession> {
    let _guard = PB_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let uuid = Uuid::new_v4().to_string();
    let pb = NSPasteboard::generalPasteboard();
    pb.clearContents();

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

    let writer: &ProtocolObject<dyn NSPasteboardWriting> = ProtocolObject::from_ref(&*item);
    let objects = NSArray::from_slice(&[writer]);
    anyhow::ensure!(pb.writeObjects(&objects), "Could not write clipboard item");

    let change_count = pb.changeCount();
    Ok(WriteSession { uuid, change_count })
}

/// Restore `snap` iff we still own the pasteboard: the `changeCount` matches
/// our write *and* our session UUID is still present. Reconstructs **fresh**
/// `NSPasteboardItem`s from the snapshot bytes (used items can't be
/// re-written). Returns whether it restored.
pub fn restore_if_owned(snap: &PasteboardSnapshot, session: &WriteSession) -> bool {
    let _guard = PB_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let pb = NSPasteboard::generalPasteboard();

    if pb.changeCount() != session.change_count {
        return false;
    }
    let owned = match pb.dataForType(&NSString::from_str(UTTI_SESSION)) {
        Some(data) => data.to_vec().as_slice() == session.uuid.as_bytes(),
        None => false,
    };
    if !owned {
        return false;
    }

    pb.clearContents();
    let items: Vec<Retained<NSPasteboardItem>> = snap
        .0
        .iter()
        .map(|entries| {
            let item = NSPasteboardItem::new();
            for (utti, bytes) in entries {
                let _ = item.setData_forType(&NSData::with_bytes(bytes), &NSString::from_str(utti));
            }
            item
        })
        .collect();
    let writers: Vec<&ProtocolObject<dyn NSPasteboardWriting>> = items
        .iter()
        .map(|i| ProtocolObject::from_ref(&**i))
        .collect();
    let objects = NSArray::from_slice(&writers);
    pb.writeObjects(&objects);
    true
}

/// Test helper: replace the pasteboard with a single plain-text item.
pub fn set_plain_text(text: &str) {
    let _guard = PB_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let pb = NSPasteboard::generalPasteboard();
    pb.clearContents();
    let s = NSString::from_str(text);
    let writer: &ProtocolObject<dyn NSPasteboardWriting> = ProtocolObject::from_ref(&*s);
    let objects = NSArray::from_slice(&[writer]);
    pb.writeObjects(&objects);
}

/// Test helper: read the pasteboard's plain UTF-8 text, if any.
pub fn read_plain_text() -> Option<String> {
    let _guard = PB_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let pb = NSPasteboard::generalPasteboard();
    pb.dataForType(&NSString::from_str(UTTI_PLAIN_TEXT))
        .map(|d| String::from_utf8_lossy(&d.to_vec()).into_owned())
}
