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

mod lease;

use lease::Lease;
use std::thread::sleep;
use std::time::Duration;

use keebye_core::inject_plan::{plan_injection, FocusInfo, InjectPlan};

use crate::paste_key::{prepare_paste, type_while};
use crate::pasteboard::{
    draft_snapshot, generation, owns_write, restore_if_owned, snapshot, write_draft, write_piece,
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
    /// Refused to start or continue. Previously inserted chunks may remain.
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
    inject_while(text, focus, None, restore_clipboard, mode, &|| true, emit)
}

/// `to` is the process that gets the keys, `None` for the front app.
/// The caller checks the recording and destination again after any wait.
/// A refusal never falls back to copying the transcript elsewhere.
pub(crate) fn inject_while(
    text: &str,
    focus: FocusInfo,
    to: Option<i32>,
    restore_clipboard: bool,
    mode: InsertMode,
    ready: &impl Fn() -> bool,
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
            type_out(text, to, ready, emit)
        }
        InjectPlan::PasteWhole => paste_whole(text, to, restore_clipboard, ready, emit),
        InjectPlan::PasteChunked { max_chunk } => {
            paste_chunked(text, max_chunk, to, restore_clipboard, ready, emit)
        }
    }
}

/// Type `text` as Unicode keystrokes. On failure, fall back to leaving the text
/// on the clipboard (and emit [`InjectEvent::Fallback`]) so it is never lost.
fn type_out(
    text: &str,
    to: Option<i32>,
    ready: &impl Fn() -> bool,
    emit: &impl Fn(InjectEvent),
) -> InjectionOutcome {
    match type_while(text, to, ready) {
        Ok(true) => return InjectionOutcome::Inserted,
        Ok(false) => return interrupted(emit),
        Err(_) => {}
    }
    let Some(_lease) = Lease::acquire() else {
        return interrupted(emit);
    };
    let initial = generation();
    if !ready() {
        return interrupted(emit);
    }
    let outcome = match write_piece(text, initial, None, None) {
        Ok(Some(_)) => InjectionOutcome::Fallback,
        Ok(None) => return interrupted(emit),
        Err(_) => InjectionOutcome::Failed,
    };
    report_outcome(outcome, emit);
    outcome
}

fn interrupted(emit: &impl Fn(InjectEvent)) -> InjectionOutcome {
    emit(InjectEvent::Refused {
        reason: "Insertion stopped because dictation, the target app, or the clipboard changed."
            .into(),
    });
    InjectionOutcome::Refused
}

fn report_outcome(outcome: InjectionOutcome, emit: &impl Fn(InjectEvent)) {
    match outcome {
        InjectionOutcome::Fallback => emit(InjectEvent::Fallback),
        InjectionOutcome::Failed => emit(InjectEvent::Failed),
        _ => {}
    }
}

/// Check before staging text and again after the write. A user who has
/// copied a different item wins. That item must never be pasted or replaced.
fn write_then_paste<T>(
    ready: &impl Fn() -> bool,
    write: impl FnOnce() -> anyhow::Result<Option<T>>,
    owned: impl FnOnce(&T) -> bool,
    paste: impl FnOnce() -> anyhow::Result<()>,
) -> (InjectionOutcome, Option<T>) {
    if !ready() {
        return (InjectionOutcome::Refused, None);
    }
    let session = match write() {
        Ok(Some(session)) => session,
        Ok(None) => return (InjectionOutcome::Refused, None),
        Err(_) => return (InjectionOutcome::Failed, None),
    };
    // The focus and secure-input checks can block. Read ownership last.
    let outcome = if !ready() || !owned(&session) {
        InjectionOutcome::Refused
    } else if paste().is_ok() {
        InjectionOutcome::Inserted
    } else {
        InjectionOutcome::Fallback
    };
    (outcome, Some(session))
}

/// Drafts may switch apps. Recheck the intended receiver after materializing
/// promises, and once more between the transient write and the paste shortcut.
/// Never synthesize Return, type into an unknown app, or fall back to Copy.
pub(crate) fn paste_draft(text: &str, ready: impl FnMut() -> bool) -> bool {
    let Some(lease) = Lease::acquire() else {
        return false;
    };
    let Some(snap) = draft_snapshot() else {
        return false;
    };
    let paste = prepare_paste(None);
    let (pasted, session) = guarded_paste(
        ready,
        || write_draft(text, &snap).ok(),
        owns_write,
        || paste().is_ok(),
    );
    if let Some(session) = session {
        if pasted {
            spawn_restore(snap, session, lease);
        } else {
            restore_if_owned(&snap, &session);
        }
    }
    pasted
}

pub(crate) fn guarded_paste<T>(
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
    to: Option<i32>,
    restore_clipboard: bool,
    ready: &impl Fn() -> bool,
    emit: &impl Fn(InjectEvent),
) -> InjectionOutcome {
    paste_pieces(
        std::iter::once(text),
        restore_clipboard,
        ready,
        emit,
        || prepare_paste(to),
    )
}

fn paste_chunked(
    text: &str,
    max_chunk: usize,
    to: Option<i32>,
    restore_clipboard: bool,
    ready: &impl Fn() -> bool,
    emit: &impl Fn(InjectEvent),
) -> InjectionOutcome {
    let chunks = chunk_utf8(text, max_chunk);
    paste_pieces(
        chunks.iter().map(String::as_str),
        restore_clipboard,
        ready,
        emit,
        || prepare_paste(to),
    )
}

fn paste_pieces<'a, P: FnOnce() -> Result<(), crate::paste_key::PasteError>>(
    pieces: impl Iterator<Item = &'a str>,
    restore_clipboard: bool,
    ready: &impl Fn() -> bool,
    emit: &impl Fn(InjectEvent),
    prepare: impl Fn() -> P,
) -> InjectionOutcome {
    let Some(lease) = Lease::acquire() else {
        return interrupted(emit);
    };
    // A snapshot can materialize large, promised clipboard items.
    let initial = generation();
    let snap = restore_clipboard.then(snapshot);
    let mut last_session = None;
    let mut pieces = pieces.peekable();
    while let Some(piece) = pieces.next() {
        if last_session.is_some() {
            sleep(CHUNK_GAP);
        }
        let paste = prepare();
        let (outcome, session) = write_then_paste(
            ready,
            || write_piece(piece, initial, last_session.as_ref(), snap.as_ref()),
            owns_write,
            || paste().map_err(|_| anyhow::anyhow!("Paste synthesis failed")),
        );
        if outcome == InjectionOutcome::Fallback {
            let Some(current) = session else {
                return interrupted(emit);
            };
            if !ready() {
                if let Some(snap) = snap {
                    restore_if_owned(&snap, &current);
                }
                return interrupted(emit);
            }
            // A terminal paste can fail partway through a long prompt.
            // Keep the failed piece plus every unsent byte for manual paste.
            // Never replay the successful prefix or replace a newer Copy.
            let manual = if pieces.peek().is_some() {
                let rest: String = std::iter::once(piece).chain(pieces).collect();
                match write_piece(&rest, initial, Some(&current), snap.as_ref()) {
                    Ok(Some(updated)) => updated,
                    Ok(None) => return interrupted(emit),
                    Err(_) => {
                        emit(InjectEvent::Failed);
                        return InjectionOutcome::Failed;
                    }
                }
            } else {
                current
            };
            if !owns_write(&manual) {
                return interrupted(emit);
            }
            emit(InjectEvent::Fallback);
            return InjectionOutcome::Fallback;
        }
        if outcome == InjectionOutcome::Refused {
            if let Some((snap, session)) = snap.zip(session.or(last_session)) {
                restore_if_owned(&snap, &session);
            }
            return interrupted(emit);
        }
        if outcome != InjectionOutcome::Inserted {
            report_outcome(outcome, emit);
            return outcome;
        }
        last_session = session;
    }
    if let Some((snap, session)) = snap.zip(last_session) {
        spawn_restore(snap, session, lease);
    }
    InjectionOutcome::Inserted
}

/// Restore the user's clipboard on a detached thread after `delay`, so callers
/// never block on the guard window.
fn spawn_restore(snap: PasteboardSnapshot, session: WriteSession, lease: Lease) {
    std::thread::spawn(move || {
        sleep(RESTORE_DELAY);
        let _ = restore_if_owned(&snap, &session);
        drop(lease);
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
    fn paused_recordings_and_replaced_clipboards_cannot_paste_or_fall_back() {
        use std::cell::Cell;
        for (start, end, owned) in [
            (false, true, true),
            (true, false, true),
            (true, true, false),
        ] {
            let enabled = Cell::new(start);
            let (outcome, staged) = write_then_paste(
                &|| enabled.get(),
                || {
                    assert!(start);
                    enabled.set(end);
                    Ok(Some(11))
                },
                |_| owned,
                || panic!("a stopped recording must not be pasted"),
            );
            assert_eq!(outcome, InjectionOutcome::Refused);
            assert_eq!(staged, start.then_some(11));
        }
    }

    #[test]
    fn copying_during_the_final_focus_check_prevents_paste() {
        use std::cell::Cell;
        let version = Cell::new(0);
        let mut pasted = None;
        let (outcome, session) = write_then_paste(
            &|| {
                if version.get() == 1 {
                    // Simulate Copy in another app while checking the receiver.
                    version.set(2);
                }
                true
            },
            || {
                version.set(1);
                Ok(Some(1))
            },
            |id| version.get() == *id,
            || {
                pasted = Some(version.get());
                Ok(())
            },
        );
        assert_eq!(pasted, None);
        assert_eq!(outcome, InjectionOutcome::Refused);
        assert_eq!(session, Some(1));
    }

    #[test]
    fn declining_a_stale_write_never_pastes_or_falls_back_to_copy() {
        let result = write_then_paste::<()>(
            &|| true,
            || Ok(None),
            |_| panic!("no write to own"),
            || panic!("must not paste a newer copy"),
        );
        assert_eq!(result, (InjectionOutcome::Refused, None));
    }

    #[test]
    fn clipboard_failure_never_pastes_and_paste_failure_is_fallback() {
        let (outcome, _) = write_then_paste::<()>(
            &|| true,
            || Err(anyhow::anyhow!("clipboard busy")),
            |_| true,
            || panic!("must not paste stale clipboard"),
        );
        assert_eq!(outcome, InjectionOutcome::Failed);
        let (outcome, session) = write_then_paste(
            &|| true,
            || Ok(Some(42)),
            |_| true,
            || Err(anyhow::anyhow!("paste failed")),
        );
        assert_eq!(outcome, InjectionOutcome::Fallback);
        assert_eq!(session, Some(42));
        assert_eq!(
            write_then_paste(&|| true, || Ok(Some(())), |_| true, || Ok(())).0,
            InjectionOutcome::Inserted
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn terminal_fallback_keeps_the_unsent_tail_on_the_private_pasteboard() {
        use crate::pasteboard::{read_plain_text, set_plain_text};
        use std::cell::Cell;
        // Test builds use NSPasteboard::pasteboardWithUniqueName. The fake
        // sender never posts keystrokes or changes the foreground application.
        let chunks = ["This ", "is 🎤 ", "a test."];
        for failed_at in 0..chunks.len() {
            set_plain_text("Original copy");
            let count = Cell::new(0);
            let result = paste_pieces(chunks.into_iter(), true, &|| true, &|_| {}, || {
                || {
                    let i = count.get();
                    count.set(i + 1);
                    assert_eq!(read_plain_text().as_deref(), Some(chunks[i]));
                    if i == failed_at {
                        Err(crate::paste_key::PasteError::NotTrusted)
                    } else {
                        Ok(())
                    }
                }
            });
            assert_eq!(result, InjectionOutcome::Fallback);
            assert_eq!(count.get(), failed_at + 1);
            assert_eq!(read_plain_text().unwrap(), chunks[failed_at..].concat());
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn terminal_fallback_never_replaces_a_new_copy() {
        use crate::pasteboard::{read_plain_text, set_plain_text};
        let result = paste_pieces(["one", "two"].into_iter(), true, &|| true, &|_| {}, || {
            || {
                set_plain_text("New copy");
                Err(crate::paste_key::PasteError::NotTrusted)
            }
        });
        assert_eq!(result, InjectionOutcome::Refused);
        assert_eq!(read_plain_text().as_deref(), Some("New copy"));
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
