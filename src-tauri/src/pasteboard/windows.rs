//! Guarded Windows clipboard access. Windows excludes other applications
//! while an OpenClipboard scope is active. Keep each check and its mutation
//! in the same scope, even when the previous and current text are identical.

use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use anyhow::{anyhow, ensure, Result};
use windows::core::w;
use windows::Win32::Foundation::{
    GetLastError, GlobalFree, SetLastError, ERROR_SUCCESS, HANDLE, HGLOBAL, HWND,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData, GetClipboardOwner,
    GetClipboardSequenceNumber, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE, GMEM_ZEROINIT,
};
use windows::Win32::System::Ole::{CF_LOCALE, CF_OEMTEXT, CF_TEXT, CF_UNICODETEXT};
use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, HWND_MESSAGE};

static CLIP_LOCK: Mutex<()> = Mutex::new(());
const UNICODE: u32 = CF_UNICODETEXT.0 as u32;
// Avoid materializing an arbitrarily large untrusted clipboard in memory.
// A draft needs a restorable backup, so an oversized entry is declined.
const MAX_TEXT_BYTES: usize = 16 * 1024 * 1024;

pub struct PasteboardSnapshot {
    prior: Option<String>,
    // Only a successful text-only snapshot authorizes a guarded replacement.
    draft_sequence: Option<u32>,
}

impl PasteboardSnapshot {
    fn matches(&self, current: &Self) -> bool {
        self.draft_sequence.is_some()
            && self.draft_sequence == current.draft_sequence
            && self.prior == current.prior
    }
}

pub struct WriteSession {
    written: String,
    sequence: u32,
}

impl WriteSession {
    fn matches(&self, sequence: impl Fn() -> u32, read: impl FnOnce() -> Option<String>) -> bool {
        self.sequence != 0
            && sequence() == self.sequence
            && read().as_deref() == Some(&self.written)
            && sequence() == self.sequence
    }
}

// Windows automatically offers ANSI and OEM conversions plus a text locale.
// Any other format (including RTF or HTML alongside text) needs a richer backup.
fn plain_text_only(mut next: impl FnMut(u32) -> Option<u32>) -> Option<bool> {
    let mut previous = 0;
    let mut text = false;
    for _ in 0..=4 {
        let format = next(previous)?;
        if format == 0 {
            return (text || previous == 0).then_some(text);
        }
        if [UNICODE, CF_TEXT.0 as u32, CF_OEMTEXT.0 as u32].contains(&format) {
            text = true;
        } else if format != u32::from(CF_LOCALE.0) {
            return None;
        }
        previous = format;
    }
    None
}

fn decode(units: &[u16]) -> Option<String> {
    let end = units.iter().position(|&unit| unit == 0)?;
    String::from_utf16(&units[..end]).ok()
}

fn sequence() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}

// A message-only window provides a real owner for EmptyClipboard without
// touching the user's focus. It must be destroyed on the creating thread.
struct Owner(HWND);
impl Drop for Owner {
    fn drop(&mut self) {
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

struct Clipboard {
    owner: Option<Owner>,
    open: bool,
    _lock: MutexGuard<'static, ()>,
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        if self.open {
            let _ = unsafe { CloseClipboard() };
        }
    }
}

impl Clipboard {
    fn open(writing: bool) -> Result<Self> {
        let lock = CLIP_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let owner = if writing {
            // SAFETY: STATIC is a predefined class. A message-only window
            // has no visible surface and receives no keyboard input.
            Some(Owner(unsafe {
                CreateWindowExW(
                    Default::default(),
                    w!("STATIC"),
                    None,
                    Default::default(),
                    0,
                    0,
                    0,
                    0,
                    Some(HWND_MESSAGE),
                    None,
                    None,
                    None,
                )?
            }))
        } else {
            None
        };
        for attempt in 0..5 {
            // SAFETY: the owner remains live until after CloseClipboard.
            if unsafe { OpenClipboard(owner.as_ref().map(|w| w.0)) }.is_ok() {
                return Ok(Self {
                    owner,
                    open: true,
                    _lock: lock,
                });
            }
            if attempt < 4 {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        Err(anyhow!("Clipboard is busy"))
    }

    fn text(&self) -> Option<String> {
        // SAFETY: CF_UNICODETEXT is a movable UTF-16 block owned by Windows.
        // Bound untrusted input and copy while locked, never past the first NUL.
        unsafe {
            let data = HGLOBAL(GetClipboardData(UNICODE).ok()?.0);
            let bytes = GlobalSize(data);
            if !(2..=MAX_TEXT_BYTES).contains(&bytes) || !bytes.is_multiple_of(2) {
                return None;
            }
            let ptr = GlobalLock(data).cast::<u16>();
            if ptr.is_null() {
                return None;
            }
            let text = decode(std::slice::from_raw_parts(ptr, bytes / 2));
            let _ = GlobalUnlock(data);
            text
        }
    }

    fn draft(&self) -> Option<PasteboardSnapshot> {
        let before = sequence();
        if before == 0 {
            return None;
        }
        let has_text = plain_text_only(|previous| unsafe {
            SetLastError(ERROR_SUCCESS);
            let format = EnumClipboardFormats(previous);
            (format != 0 || GetLastError() == ERROR_SUCCESS).then_some(format)
        })?;
        let prior = if has_text { Some(self.text()?) } else { None };
        // A delayed renderer may have changed the sequence during the read.
        (sequence() == before).then_some(PasteboardSnapshot {
            prior,
            draft_sequence: Some(before),
        })
    }

    fn owns(&self, session: &WriteSession) -> bool {
        session.matches(sequence, || self.text())
    }

    fn replace(&self, text: Option<Block>) -> Result<()> {
        unsafe {
            EmptyClipboard()?;
        }
        if let Some(block) = text {
            block.publish(UNICODE)?;
        }
        Ok(())
    }

    fn finish(mut self, text: &str) -> Result<WriteSession> {
        // Close can synthesize more text formats. Observe the final sequence
        // while the owner window is still alive and verify no one replaced it.
        unsafe {
            CloseClipboard()?;
        }
        self.open = false;
        let number = sequence();
        let owner = unsafe { GetClipboardOwner() }?;
        ensure!(
            number != 0 && Some(owner) == self.owner.as_ref().map(|w| w.0),
            "Clipboard changed"
        );
        Ok(WriteSession {
            written: text.to_owned(),
            sequence: number,
        })
    }
}

/// A movable block is ours until SetClipboardData succeeds.
struct Block(HGLOBAL);
impl Drop for Block {
    fn drop(&mut self) {
        let _ = unsafe { GlobalFree(Some(self.0)) };
    }
}

impl Block {
    fn text(text: &str) -> Result<Self> {
        ensure!(!text.contains('\0'), "Clipboard text contains a NUL");
        let units: Vec<u16> = text.encode_utf16().chain([0]).collect();
        let bytes = std::mem::size_of_val(&units[..]);
        ensure!(bytes <= MAX_TEXT_BYTES, "Clipboard text is too large");
        // SAFETY: the allocation holds the entire slice including its terminator.
        unsafe {
            let block = Self(GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, bytes)?);
            let ptr = GlobalLock(block.0).cast::<u16>();
            ensure!(!ptr.is_null(), "Could not prepare clipboard data");
            ptr.copy_from_nonoverlapping(units.as_ptr(), units.len());
            let _ = GlobalUnlock(block.0);
            Ok(block)
        }
    }

    fn publish(self, format: u32) -> Result<()> {
        // SAFETY: the clipboard is open and this unlocked allocation is owned.
        let HGLOBAL(raw) = self.0;
        unsafe {
            SetClipboardData(format, Some(HANDLE(raw)))?;
        }
        std::mem::forget(self); // Windows now owns the allocation.
        Ok(())
    }
}

pub fn snapshot() -> PasteboardSnapshot {
    PasteboardSnapshot {
        prior: read_plain_text(),
        draft_sequence: None,
    }
}

pub fn draft_snapshot() -> Option<PasteboardSnapshot> {
    Clipboard::open(false).ok()?.draft()
}

pub fn write_tagged(text: &str) -> Result<WriteSession> {
    let data = Block::text(text)?;
    let clipboard = Clipboard::open(true)?;
    clipboard.replace(Some(data))?;
    clipboard.finish(text)
}

pub(crate) fn generation() -> u32 {
    sequence()
}

/// Check while the clipboard is open so a copy made during focus checks,
/// allocation or an OpenClipboard retry cannot be overwritten by this piece.
pub(crate) fn write_piece(
    text: &str,
    initial: u32,
    previous: Option<&WriteSession>,
    backup: Option<&PasteboardSnapshot>,
) -> Result<Option<WriteSession>> {
    write_piece_with(text, initial, previous, backup, |data| {
        data.publish(UNICODE)
    })
}

fn write_piece_with(
    text: &str,
    initial: u32,
    previous: Option<&WriteSession>,
    backup: Option<&PasteboardSnapshot>,
    publish: impl FnOnce(Block) -> Result<()>,
) -> Result<Option<WriteSession>> {
    let data = Block::text(text)?;
    let clipboard = Clipboard::open(true)?;
    let current = match previous {
        Some(session) => clipboard.owns(session),
        None => initial != 0 && sequence() == initial,
    };
    if !current {
        return Ok(None);
    }
    // Prepare the backup before EmptyClipboard. Nothing else can open it
    // between our generation check and this publication or rollback.
    let prior = backup
        .and_then(|s| s.prior.as_deref())
        .map(Block::text)
        .transpose()?;
    // SAFETY: this thread holds the clipboard open with a valid owner window.
    unsafe { EmptyClipboard()? };
    if let Err(error) = publish(data) {
        if let Some(prior) = prior {
            prior.publish(UNICODE)?;
        }
        return Err(error);
    }
    clipboard.finish(text).map(Some)
}

pub fn write_draft(text: &str, snap: &PasteboardSnapshot) -> Result<WriteSession> {
    write_draft_with(text, snap, |block| block.publish(UNICODE))
}

// A failed final publication must roll back even when Windows has already
// accepted the exclusion marker. Keep both writes under the same open scope.
fn write_draft_with(
    text: &str,
    snap: &PasteboardSnapshot,
    publish_text: impl FnOnce(Block) -> Result<()>,
) -> Result<WriteSession> {
    // Preallocate everything before emptying the clipboard, including rollback.
    let data = Block::text(text)?;
    let backup = snap.prior.as_deref().map(Block::text).transpose()?;
    let marker = Block::text("1")?;
    let private =
        unsafe { RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing")) };
    ensure!(
        private != 0,
        "Could not exclude the draft from clipboard history"
    );
    let clipboard = Clipboard::open(true)?;
    ensure!(
        snap.draft_sequence == Some(sequence())
            && clipboard.draft().is_some_and(|now| snap.matches(&now)),
        "Clipboard changed"
    );
    unsafe {
        EmptyClipboard()?;
    }
    // Publish the Windows history/cloud exclusion before publishing the draft.
    if let Err(error) = marker.publish(private).and_then(|_| publish_text(data)) {
        clipboard.replace(backup)?;
        return Err(error);
    }
    clipboard.finish(text)
}

pub fn owns_write(session: &WriteSession) -> bool {
    Clipboard::open(false).is_ok_and(|clipboard| clipboard.owns(session))
}

pub fn restore_if_owned(snap: &PasteboardSnapshot, session: &WriteSession) -> bool {
    let Ok(data) = snap.prior.as_deref().map(Block::text).transpose() else {
        return false;
    };
    let Ok(clipboard) = Clipboard::open(true) else {
        return false;
    };
    clipboard.owns(session) && clipboard.replace(data).is_ok()
}

pub fn set_plain_text(text: &str) {
    let _ = write_tagged(text);
}

pub fn read_plain_text() -> Option<String> {
    Clipboard::open(false).ok()?.text()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drafts_accept_only_empty_or_plain_text_with_its_synthesized_formats() {
        let run = |values: &[u32]| {
            let mut formats = values.iter().copied();
            plain_text_only(|_| formats.next())
        };
        assert_eq!(run(&[0]), Some(false));
        assert_eq!(run(&[13, 0]), Some(true));
        assert_eq!(run(&[1, 7, 13, 16, 0]), Some(true));
        assert_eq!(run(&[16, 0]), None);
        assert_eq!(run(&[13]), None); // enumeration failed before completion
        for extra in [2, 8, 15, 17, 0xc001] {
            // bitmap, DIB, files, DIBV5, registered HTML/RTF
            assert_eq!(run(&[13, extra, 0]), None);
            assert_eq!(run(&[extra, 0]), None);
        }
    }

    #[test]
    fn utf16_needs_a_terminator_and_valid_surrogates() {
        let text = "Iași・🎙️\r\n";
        let mut units: Vec<_> = text.encode_utf16().collect();
        assert_eq!(decode(&units), None);
        units.extend([0, 0xd800]); // allocation padding after terminator is irrelevant
        assert_eq!(decode(&units).as_deref(), Some(text));
        assert_eq!(decode(&[0xd800, 0]), None);
        assert_eq!(decode(&[0]), Some(String::new()));
    }

    #[test]
    fn equal_text_from_a_new_copy_never_grants_ownership() {
        let session = WriteSession {
            sequence: 42,
            written: "A".into(),
        };
        assert!(session.matches(|| 42, || Some("A".into())));
        assert!(!session.matches(|| 43, || panic!("skip a newer clipboard")));
        assert!(!session.matches(|| 0, || panic!("skip inaccessible clipboard")));
        assert!(!session.matches(|| 42, || Some("B".into())));
        assert!(!session.matches(|| 42, || None));
        let sequence = std::cell::Cell::new(42);
        assert!(!session.matches(
            || sequence.get(),
            || {
                sequence.set(43);
                Some("A".into())
            }
        ));
    }

    #[test]
    fn a_draft_snapshot_requires_matching_contents_and_sequence() {
        let snapshot = |sequence, prior: Option<&str>| PasteboardSnapshot {
            draft_sequence: sequence,
            prior: prior.map(str::to_owned),
        };
        let old = snapshot(Some(5), Some("A"));
        assert!(old.matches(&snapshot(Some(5), Some("A"))));
        assert!(!old.matches(&snapshot(Some(6), Some("A"))));
        assert!(!old.matches(&snapshot(Some(5), Some("B"))));
        assert!(!old.matches(&snapshot(Some(5), None)));
        assert!(!snapshot(None, None).matches(&snapshot(None, None)));
        assert!(snapshot(Some(5), None).matches(&snapshot(Some(5), None)));
    }
}

#[cfg(test)]
#[path = "windows_factory_ci.rs"]
mod win32_factory_ci;
