//! Exercise the real clipboard in one serial, runner-only transaction.

use super::*;
use crate::windows_factory_ci_fixture as fixture;
use anyhow::Context;
use windows::Win32::System::DataExchange::IsClipboardFormatAvailable;
use windows::Win32::UI::WindowsAndMessaging::{SendMessageW, ES_MULTILINE, WM_PASTE};

const PRIOR: &str = "Keebye test • Iași\r\n🎙";
const DRAFT: &str = "Revizuiește modificările din fișier.";
const EM_GETLINECOUNT: u32 = 0x00BA;

fn require_empty(clipboard: &Clipboard) -> Result<()> {
    // Refuse to consume or overwrite any pre-existing content, even on CI.
    // SAFETY: the open scope excludes concurrent clipboard writers.
    ensure!(clipboard.open);
    unsafe {
        SetLastError(ERROR_SUCCESS);
        ensure!(
            EnumClipboardFormats(0) == 0 && GetLastError() == ERROR_SUCCESS,
            "Expected an empty disposable clipboard"
        );
    }
    Ok(())
}

fn prepared() -> Result<PasteboardSnapshot> {
    draft_snapshot().context("Expected an empty or plain-text snapshot")
}

#[test]
#[ignore = "uses the system clipboard on a disposable GitHub-hosted Windows runner"]
fn guarded_clipboard_and_local_edit() -> Result<()> {
    fixture::require_runner()?;
    {
        let clipboard = Clipboard::open(true)?;
        require_empty(&clipboard)?;
        // A brand new window station can start with a zero sequence.
        clipboard.replace([(UNICODE, Block::text(PRIOR)?)])?;
        clipboard.replace([])?;
    }
    let empty = prepared()?;
    ensure!(empty.prior == Some(Vec::new()));
    let session = write_draft(DRAFT, &empty)?;
    ensure!(owns_write(&session));
    ensure!(restore_if_owned(&empty, &session));
    require_empty(&Clipboard::open(false)?)?;

    let exclusion = exclusion();
    ensure!(exclusion != 0);
    write_tagged(PRIOR)?;
    let snap = prepared()?;
    ensure!(snap.prior == Some(vec![(UNICODE, encode(PRIOR))]));
    let session = write_draft(DRAFT, &snap)?;
    ensure!(owns_write(&session));
    ensure!(unsafe { IsClipboardFormatAvailable(exclusion) }.is_ok());
    ensure!(draft_snapshot().is_none(), "Never nest a marked draft");

    let edit = fixture::HiddenEdit::new(0)?;
    // SAFETY: WM_PASTE goes only to our hidden edit on this thread. Never
    // invoke the shortcut synthesizer or inspect the desktop's foreground.
    unsafe { SendMessageW(edit.hwnd, WM_PASTE, None, None) };
    ensure!(edit.text() == DRAFT);
    ensure!(restore_if_owned(&snap, &session));
    ensure!(!restore_if_owned(&snap, &session));
    ensure!(read_plain_text().as_deref() == Some(PRIOR));
    // The clipboard history has the original already.
    ensure!(unsafe { IsClipboardFormatAvailable(exclusion) }.is_ok());

    // Force a failure at the final publish boundary. Windows has already
    // cleared the text and accepted the marker. The real rollback must put
    // back the original UTF-16 block and release the lock. Text that Keebye
    // put back, unlike a draft, can be backed up again.
    let snap = prepared()?;
    let error = write_draft_with(DRAFT, &snap, |_| {
        ensure!(unsafe { IsClipboardFormatAvailable(exclusion) }.is_ok());
        Err(anyhow!("injected payload failure"))
    })
    .err()
    .context("Expected publication failure")?;
    ensure!(error.to_string() == "injected payload failure");
    ensure!(prepared()?.prior == Some(vec![(UNICODE, encode(PRIOR))]));
    ensure!(unsafe { IsClipboardFormatAvailable(exclusion) }.is_ok());

    // Preflight must leave the original intact. A different copy must
    // survive even if the caller still holds our last write session.
    let snap = prepared()?;
    ensure!(write_draft("invalid\0text", &snap).is_err());
    let session = write_draft(DRAFT, &snap)?;
    let changed = write_tagged("A newer copy")?;
    ensure!(!restore_if_owned(&snap, &session));
    ensure!(owns_write(&changed));
    write_tagged(PRIOR)?;

    // An identical later copy is still a different clipboard. Validate
    // ownership both before publishing and before attempting restoration.
    let stale = prepared()?;
    let copy = write_tagged(PRIOR)?;
    ensure!(write_draft(DRAFT, &stale).is_err());
    ensure!(owns_write(&copy));
    let snap = prepared()?;
    let draft = write_draft(DRAFT, &snap)?;
    let newer = write_tagged(DRAFT)?;
    ensure!(!owns_write(&draft) && !restore_if_owned(&snap, &draft));
    ensure!(owns_write(&newer));

    let before = generation();
    let replacement = write_tagged(PRIOR)?;
    ensure!(write_piece("first", before, None, None)?.is_none() && owns_write(&replacement));
    let before = generation();
    let first = write_piece("first", before, None, None)?.context("Initial piece rejected")?;
    let next = write_piece("next", before, Some(&first), None)?.context("Next piece rejected")?;
    ensure!(owns_write(&next));
    let copy = write_tagged("Another copy")?;
    ensure!(write_piece("last", before, Some(&next), None)?.is_none() && owns_write(&copy));

    let backup = snapshot();
    let failed = write_piece_with("first", generation(), None, Some(&backup), |_| {
        anyhow::bail!("Simulate a failed publication")
    });
    ensure!(failed.is_err() && read_plain_text().as_deref() == Some("Another copy"));

    // Keep a registered format beside text. No write or restore may discard it.
    let stale = prepared()?;
    let extra = unsafe { RegisterClipboardFormatW(w!("Keebye.Factory.CI.Attachment")) };
    ensure!(extra != 0);
    {
        let clipboard = Clipboard::open(true)?;
        ensure!(clipboard.text().as_deref() == Some("Another copy"));
        clipboard.replace([
            (UNICODE, Block::text(DRAFT)?),
            (extra, Block::text("synthetic attachment")?),
        ])?;
    }

    // An ordinary dictation of two lines gives back both formats.
    let before = generation();
    let snap = snapshot();
    ensure!(snap.complete());
    let session = write_piece("one\ntwo", before, None, Some(&snap))?.context("Copy changed")?;
    ensure!(unsafe { IsClipboardFormatAvailable(extra) }.is_err());
    ensure!(unsafe { IsClipboardFormatAvailable(exclusion) }.is_ok());
    let edit = fixture::HiddenEdit::new(ES_MULTILINE)?;
    // SAFETY: both messages go only to our hidden edit on this thread.
    let lines = unsafe {
        SendMessageW(edit.hwnd, WM_PASTE, None, None);
        SendMessageW(edit.hwnd, EM_GETLINECOUNT, None, None)
    };
    ensure!(lines.0 == 2, "Expected two lines");
    ensure!(restore_if_owned(&snap, &session));

    let original = sequence();
    ensure!(draft_snapshot().is_none());
    ensure!(write_draft(PRIOR, &stale).is_err());
    ensure!(!restore_if_owned(&snap, &newer));
    {
        let clipboard = Clipboard::open(true)?;
        ensure!(sequence() == original && clipboard.text().as_deref() == Some(DRAFT));
        ensure!(unsafe { GetClipboardData(extra) }.is_ok());
        clipboard.replace([])?;
    }
    require_empty(&Clipboard::open(false)?)
}
