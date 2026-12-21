//! Native orchestration of an [`InjectPlan`].
//!
//! Turns the pure decision from [`keebye_core::inject_plan::plan_injection`]
//! into real clipboard writes and synthetic Cmd-V pastes. The clipboard dance
//! (snapshot → tagged write → paste → guarded restore) lives in
//! [`crate::pasteboard`]; this module sequences it and handles chunking,
//! restore timing, and the paste-failure fallback.
//!
//! Decoupled from Tauri: callers pass an `emit` closure, so this stays testable
//! and reusable independent of the app's event system.

use std::thread::sleep;
use std::time::Duration;

use keebye_core::inject_plan::{plan_injection, FocusInfo, InjectPlan};

use crate::paste_key::{press_cmd_v, type_text};
use crate::pasteboard::{
    draft_snapshot, owns_write, restore_if_owned, snapshot, write_draft, write_tagged,
    PasteboardSnapshot, WriteSession,
};

/// Delay before restoring the user's clipboard, giving the target app time to
/// read the pasted item before we overwrite it.
const RESTORE_DELAY: Duration = Duration::from_millis(250);
/// Gap between chunk pastes so a terminal's line discipline keeps up.
const CHUNK_GAP: Duration = Duration::from_millis(50);

/// How to insert the transcript into the focused app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsertMode {
    /// Clipboard + synthetic paste (Cmd/Ctrl-V). Fast; the default. Can be
    /// dropped by paste-hostile targets (SSH/tmux, some hardened apps).
    Paste,
    /// Synthesized Unicode keystrokes — no clipboard involved. Slower, but works
    /// in terminals over SSH/tmux and with non-QWERTY layouts.
    Type,
}

impl InsertMode {
    /// Map the persisted `insert_mode` string, defaulting to [`InsertMode::Paste`].
    pub fn parse(s: &str) -> InsertMode {
        match s {
            "type" => InsertMode::Type,
            _ => InsertMode::Paste,
        }
    }
}

/// Native operation success, not acknowledgment from the target application.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InjectionOutcome {
    Inserted,
    Fallback,
    Refused,
    Skipped,
    Failed,
}

/// Side effects the orchestrator surfaces to the caller. Kept Tauri-agnostic.
#[derive(Debug, Clone, PartialEq)]
pub enum InjectEvent {
    /// Refused to insert into a secure context. Nothing touched the clipboard.
    Refused { reason: String },
    /// Paste synthesis failed; the transcript is left on the clipboard so the
    /// user can paste manually. No restore is performed.
    Fallback,
    /// Clipboard preparation failed; no reliable insertion occurred.
    Failed,
}

/// Execute the insertion plan for `text` into `focus`.
///
/// - `restore_clipboard`: when true, the user's prior clipboard is restored
///   (best-effort, only if we still own what we wrote) after the paste.
/// - `mode`: paste vs. typed Unicode injection (see [`InsertMode`]).
/// - `emit`: called for each [`InjectEvent`]. Never called on the happy path.
pub fn inject(
    text: &str,
    focus: FocusInfo,
    restore_clipboard: bool,
    mode: InsertMode,
    emit: &impl Fn(InjectEvent),
) -> InjectionOutcome {
    match plan_injection(&focus, text) {
        InjectPlan::Skip => InjectionOutcome::Skipped,
        InjectPlan::Refuse { reason } => {
            emit(InjectEvent::Refused { reason });
            InjectionOutcome::Refused
        }
        // Typing bypasses the clipboard entirely, so chunking/whole is moot — the
        // typed path handles the whole string either way. Secure/skip decisions
        // above still apply.
        InjectPlan::PasteWhole | InjectPlan::PasteChunked { .. } if mode == InsertMode::Type => {
            type_out(text, emit)
        }
        InjectPlan::PasteWhole => paste_whole(text, restore_clipboard, emit),
        InjectPlan::PasteChunked { max_chunk } => {
            paste_chunked(text, max_chunk, restore_clipboard, emit)
        }
    }
}

/// Type `text` as Unicode keystrokes. On failure, fall back to leaving the text
/// on the clipboard (and emit [`InjectEvent::Fallback`]) so it is never lost.
fn type_out(text: &str, emit: &impl Fn(InjectEvent)) -> InjectionOutcome {
    if type_text(text).is_ok() {
        return InjectionOutcome::Inserted;
    }
    let outcome = if write_tagged(text).is_ok() {
        InjectionOutcome::Fallback
    } else {
        InjectionOutcome::Failed
    };
    report_outcome(outcome, emit);
    outcome
}

fn report_outcome(outcome: InjectionOutcome, emit: &impl Fn(InjectEvent)) {
    match outcome {
        InjectionOutcome::Fallback => emit(InjectEvent::Fallback),
        InjectionOutcome::Failed => emit(InjectEvent::Failed),
        _ => {}
    }
}

/// Never synthesize paste unless the clipboard write succeeded.
fn write_then_paste<T>(
    write: impl FnOnce() -> anyhow::Result<T>,
    paste: impl FnOnce() -> anyhow::Result<()>,
) -> (InjectionOutcome, Option<T>) {
    match write() {
        Err(_) => (InjectionOutcome::Failed, None),
        Ok(session) => {
            let outcome = if paste().is_ok() {
                InjectionOutcome::Inserted
            } else {
                InjectionOutcome::Fallback
            };
            (outcome, Some(session))
        }
    }
}

/// Drafts may switch apps. Recheck the intended receiver after materializing
/// promises, and once more between the transient write and the paste shortcut.
/// Never synthesize Return, type into an unknown app, or fall back to Copy.
pub(crate) fn paste_draft(text: &str, ready: impl FnMut() -> bool) -> bool {
    let Some(snap) = draft_snapshot() else {
        return false;
    };
    let (pasted, session) = guarded_paste(
        ready,
        || write_draft(text, &snap).ok(),
        owns_write,
        || press_cmd_v().is_ok(),
    );
    if let Some(session) = session {
        if pasted {
            spawn_restore(snap, session, RESTORE_DELAY);
        } else {
            restore_if_owned(&snap, &session);
        }
    }
    pasted
}

fn guarded_paste<T>(
    mut ready: impl FnMut() -> bool,
    write: impl FnOnce() -> Option<T>,
    owned: impl FnOnce(&T) -> bool,
    paste: impl FnOnce() -> bool,
) -> (bool, Option<T>) {
    if !ready() {
        return (false, None);
    }
    let Some(session) = write() else {
        return (false, None);
    };
    (ready() && owned(&session) && paste(), Some(session))
}

fn paste_whole(
    text: &str,
    restore_clipboard: bool,
    emit: &impl Fn(InjectEvent),
) -> InjectionOutcome {
    // A snapshot can materialize large, promised clipboard items.
    let snap = restore_clipboard.then(snapshot);
    let (outcome, session) = write_then_paste(
        || write_tagged(text),
        || press_cmd_v().map_err(|_| anyhow::anyhow!("Paste synthesis failed")),
    );
    report_outcome(outcome, emit);
    if outcome == InjectionOutcome::Inserted {
        if let Some((snap, session)) = snap.zip(session) {
            spawn_restore(snap, session, RESTORE_DELAY);
        }
    }
    outcome
}

fn paste_chunked(
    text: &str,
    max_chunk: usize,
    restore_clipboard: bool,
    emit: &impl Fn(InjectEvent),
) -> InjectionOutcome {
    let snap = restore_clipboard.then(snapshot);
    let chunks = chunk_utf8(text, max_chunk);
    let last = chunks.len().saturating_sub(1);
    let mut last_session = None;
    for (i, chunk) in chunks.iter().enumerate() {
        let (outcome, session) = write_then_paste(
            || write_tagged(chunk),
            || press_cmd_v().map_err(|_| anyhow::anyhow!("Paste synthesis failed")),
        );
        if outcome != InjectionOutcome::Inserted {
            report_outcome(outcome, emit);
            return outcome;
        }
        last_session = session;
        if i != last {
            sleep(CHUNK_GAP);
        }
    }
    if let Some((snap, session)) = snap.zip(last_session) {
        spawn_restore(snap, session, RESTORE_DELAY);
    }
    InjectionOutcome::Inserted
}

/// Restore the user's clipboard on a detached thread after `delay`, so callers
/// never block on the guard window.
fn spawn_restore(snap: PasteboardSnapshot, session: WriteSession, delay: Duration) {
    std::thread::spawn(move || {
        sleep(delay);
        let _ = restore_if_owned(&snap, &session);
    });
}

/// Split `text` into chunks of at most `max_chunk` bytes without ever cutting a
/// multibyte UTF-8 char. Accumulates whole chars until adding the next would
/// exceed the budget. A single char wider than `max_chunk` is emitted alone.
fn chunk_utf8(text: &str, max_chunk: usize) -> Vec<String> {
    debug_assert!(max_chunk > 0, "max_chunk must be positive");
    let mut chunks = Vec::new();
    let mut current = String::new();
    for ch in text.chars() {
        if !current.is_empty() && current.len() + ch.len_utf8() > max_chunk {
            chunks.push(std::mem::take(&mut current));
        }
        current.push(ch);
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn assistant_handoff_checks_the_receiver_and_clipboard_before_one_paste() {
        for mask in 0u8..32 {
            let [initial, writable, focused, owns, succeeds] =
                [1, 2, 4, 8, 16].map(|bit| mask & bit != 0);
            let mut checks = [initial, focused].into_iter();
            let mut presses = 0;
            let (ok, session) = guarded_paste(
                || checks.next().unwrap(),
                || {
                    assert!(initial);
                    writable.then_some(10)
                },
                |id| {
                    assert!(focused && *id == 10);
                    owns
                },
                || {
                    presses += 1;
                    succeeds
                },
            );
            let may_paste = initial && writable && focused && owns;
            assert_eq!(presses, usize::from(may_paste));
            assert_eq!(ok, may_paste && succeeds);
            assert_eq!(session, (initial && writable).then_some(10));
        }
    }

    #[test]
    fn clipboard_failure_never_pastes_and_paste_failure_is_fallback() {
        let (outcome, _) = write_then_paste::<()>(
            || Err(anyhow::anyhow!("clipboard busy")),
            || panic!("must not paste stale clipboard"),
        );
        assert_eq!(outcome, InjectionOutcome::Failed);
        let (outcome, session) =
            write_then_paste(|| Ok(42), || Err(anyhow::anyhow!("paste failed")));
        assert_eq!(outcome, InjectionOutcome::Fallback);
        assert_eq!(session, Some(42));
        assert_eq!(
            write_then_paste(|| Ok(()), || Ok(())).0,
            InjectionOutcome::Inserted
        );
    }

    #[test]
    fn chunk_splits_on_byte_budget() {
        let chunks = chunk_utf8("abcdefgh", 3);
        assert_eq!(chunks, vec!["abc", "def", "gh"]);
    }

    #[test]
    fn chunk_never_splits_multibyte_char() {
        // Each "é" is 2 bytes; with a 3-byte budget only one fits per chunk.
        let chunks = chunk_utf8("éééé", 3);
        assert_eq!(chunks, vec!["é", "é", "é", "é"]);
        for c in &chunks {
            assert!(c.len() <= 3);
        }
    }

    #[test]
    fn chunk_emits_oversized_char_alone() {
        // "😀" is 4 bytes, larger than the 2-byte budget: emitted on its own.
        let chunks = chunk_utf8("a😀b", 2);
        assert_eq!(chunks, vec!["a", "😀", "b"]);
    }

    #[test]
    fn chunk_empty_is_empty() {
        assert!(chunk_utf8("", 10).is_empty());
    }
}
