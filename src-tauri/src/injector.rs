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
use std::cell::Cell;
use std::thread::sleep;
use std::time::Duration;

use keebye_core::inject_plan::{plan_injection, safe_to_type, FocusInfo, InjectPlan, Stop};

#[cfg(target_os = "windows")]
use crate::paste_key::wait_for_held_keys;
use crate::paste_key::{prepare_paste, type_while, PasteError};
use crate::pasteboard::{
    draft_snapshot, generation, owns_write, restore_if_owned, snapshot, write_draft, write_piece,
    PasteboardSnapshot, WriteSession,
};

/// Delay before restoring the user's clipboard. The paste shortcut only waits
/// in the target app's queue, and nothing tells us when the app reads the
/// clipboard. If it is busy for longer than this, it pastes the user's previous
/// copy instead of the words, and that can be a password.
const RESTORE_DELAY: Duration = Duration::from_millis(800);
/// Gap between chunk pastes so a terminal's line discipline keeps up. A busy
/// terminal that reads a chunk later than this misses it and pastes the next
/// one twice.
const CHUNK_GAP: Duration = Duration::from_millis(200);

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
    /// Some of the words may be in. The caller tells the user, because only
    /// the caller knows whether they could be saved.
    Stopped(Stop),
    Skipped,
    Failed,
}

/// Side effects the orchestrator surfaces to the caller. Kept Tauri-agnostic.
#[derive(Debug, Clone, PartialEq)]
pub enum InjectEvent {
    /// Refused to start.
    Refused { reason: String },
    /// Paste synthesis failed; the transcript is left on the clipboard so the
    /// user can paste manually. No restore is performed. With `rest`, its
    /// beginning has arrived, and only what follows is there.
    Fallback { rest: bool },
    /// Clipboard preparation failed; no reliable insertion occurred.
    Failed,
    /// The text is in, but the item the user had copied could not be saved.
    CopyReplaced,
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
    inject_while(text, focus, None, restore_clipboard, mode, &|| Ok(()), emit)
}

/// `to` is the process that gets the keys, `None` for the front app.
/// The caller checks the recording and destination again after any wait.
/// Neither a refusal nor a stop falls back to copying the transcript.
pub(crate) fn inject_while(
    text: &str,
    focus: FocusInfo,
    to: Option<i32>,
    restore_clipboard: bool,
    mode: InsertMode,
    ready: &impl Fn() -> Result<(), Stop>,
    emit: &impl Fn(InjectEvent),
) -> InjectionOutcome {
    let plan = plan_injection(&focus, text);
    #[cfg(target_os = "windows")]
    let plan = match plan {
        // Windows adds the keys that the user holds to the ones Keebye sends.
        // Wait before the clipboard is saved: what they copy with them counts.
        InjectPlan::PasteWhole | InjectPlan::PasteChunked { .. } if wait_for_held_keys() => {
            if let Err(stop) = ready() {
                return InjectionOutcome::Stopped(stop);
            }
            // The cursor can be in a password field by now.
            let focus = FocusInfo {
                bundle_id: focus.bundle_id,
                ..crate::focus::focus_info()
            };
            plan_injection(&focus, text)
        }
        plan => plan,
    };
    match plan {
        InjectPlan::Skip => InjectionOutcome::Skipped,
        InjectPlan::Refuse { reason } => {
            emit(InjectEvent::Refused { reason });
            InjectionOutcome::Refused
        }
        // Typing bypasses the clipboard entirely, so chunking/whole is moot — the
        // typed path handles the whole string either way. Secure/skip decisions
        // above still apply.
        InjectPlan::PasteWhole | InjectPlan::PasteChunked { .. } if mode == InsertMode::Type => {
            type_out(text, ready, emit, |go_on, rest| {
                type_while(rest, to, &go_on)
            })
        }
        InjectPlan::PasteWhole => paste_whole(text, to, restore_clipboard, ready, emit),
        InjectPlan::PasteChunked { max_chunk } => {
            paste_chunked(text, max_chunk, to, restore_clipboard, ready, emit)
        }
    }
}

/// Type `text` as Unicode keystrokes. On failure, fall back to leaving what is
/// not typed yet on the clipboard (and emit [`InjectEvent::Fallback`]) so it is
/// never lost. A line that has arrived can be a message that is already sent.
fn type_out(
    text: &str,
    ready: &impl Fn() -> Result<(), Stop>,
    emit: &impl Fn(InjectEvent),
    type_words: impl FnOnce(&dyn Fn() -> bool, &mut &str) -> Result<bool, PasteError>,
) -> InjectionOutcome {
    let why = Cell::new(Stop::Changed);
    let mut rest = text;
    match type_words(&|| ready().map_err(|stop| why.set(stop)).is_ok(), &mut rest) {
        Ok(true) => return InjectionOutcome::Inserted,
        Ok(false) => return InjectionOutcome::Stopped(why.get()),
        Err(PasteError::SecureInput) => return InjectionOutcome::Stopped(Stop::SecureInput),
        Err(_) => {}
    }
    let Some(_lease) = Lease::acquire() else {
        return InjectionOutcome::Stopped(ready().err().unwrap_or(Stop::Changed));
    };
    let initial = generation();
    if let Err(stop) = ready() {
        return InjectionOutcome::Stopped(stop);
    }
    match write_piece(rest, initial, None, None) {
        Ok(Some(_)) => {
            emit(InjectEvent::Fallback {
                rest: rest.len() < text.len(),
            });
            InjectionOutcome::Fallback
        }
        Ok(None) => InjectionOutcome::Stopped(Stop::Changed),
        Err(_) => {
            emit(InjectEvent::Failed);
            InjectionOutcome::Failed
        }
    }
}

/// Check before staging text and again after the write. A user who has
/// copied a different item wins. That item must never be pasted or replaced.
fn write_then_paste<T>(
    ready: &impl Fn() -> Result<(), Stop>,
    write: impl FnOnce() -> anyhow::Result<Option<T>>,
    owned: impl FnOnce(&T) -> bool,
    paste: impl FnOnce() -> Result<(), PasteError>,
) -> (InjectionOutcome, Option<T>) {
    if let Err(stop) = ready() {
        return (InjectionOutcome::Stopped(stop), None);
    }
    let session = match write() {
        Ok(Some(session)) => session,
        Ok(None) => return (InjectionOutcome::Stopped(Stop::Changed), None),
        Err(_) => return (InjectionOutcome::Failed, None),
    };
    // The focus and secure-input checks can block. Read ownership last.
    let outcome = if let Err(stop) = ready() {
        InjectionOutcome::Stopped(stop)
    } else if !owned(&session) {
        InjectionOutcome::Stopped(Stop::Changed)
    } else {
        match paste() {
            Ok(()) => InjectionOutcome::Inserted,
            Err(PasteError::SecureInput) => InjectionOutcome::Stopped(Stop::SecureInput),
            Err(_) => InjectionOutcome::Fallback,
        }
    };
    (outcome, Some(session))
}

/// Take staged words off the clipboard again. With "Give back your clipboard"
/// off there is no backup and they may stay, but never for a password field.
fn take_back(snap: Option<&PasteboardSnapshot>, staged: &WriteSession, why: Stop) {
    let given_back = snap.is_some_and(|snap| restore_if_owned(snap, staged));
    if !given_back && why == Stop::SecureInput {
        // Like the restore, this leaves a newer copy alone.
        let _ = write_piece("", 0, Some(staged), None);
    }
}

/// Why a draft was not pasted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unpasted {
    /// Keebye could not have put back what the user last copied.
    Clipboard,
    /// The receiver or the clipboard changed, or the shortcut failed.
    Interrupted,
}

/// Drafts may switch apps. Recheck the intended receiver after materializing
/// promises, and once more between the transient write and the paste shortcut.
/// Never synthesize Return, type into an unknown app, or fall back to Copy.
pub(crate) fn paste_draft(text: &str, ready: impl FnMut() -> bool) -> Result<(), Unpasted> {
    let lease = Lease::acquire().ok_or(Unpasted::Interrupted)?;
    #[cfg(target_os = "windows")]
    wait_for_held_keys();
    let snap = draft_snapshot().ok_or(Unpasted::Clipboard)?;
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
    pasted.then_some(()).ok_or(Unpasted::Interrupted)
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
    ready: &impl Fn() -> Result<(), Stop>,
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
    ready: &impl Fn() -> Result<(), Stop>,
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

fn paste_pieces<'a, P: FnOnce() -> Result<(), PasteError>>(
    pieces: impl Iterator<Item = &'a str> + Clone,
    restore_clipboard: bool,
    ready: &impl Fn() -> Result<(), Stop>,
    emit: &impl Fn(InjectEvent),
    prepare: impl Fn() -> P,
) -> InjectionOutcome {
    let Some(lease) = Lease::acquire() else {
        return InjectionOutcome::Stopped(ready().err().unwrap_or(Stop::Changed));
    };
    // A snapshot can materialize large, promised clipboard items.
    let initial = generation();
    let snap = restore_clipboard.then(snapshot);
    let replaces_copy = snap.as_ref().is_some_and(|snap| !snap.complete());
    if replaces_copy {
        // Typing leaves an item alone that could not be put back. This is only
        // so on Windows, where the front app always gets the keys.
        let text: String = pieces.clone().collect();
        if safe_to_type(&text) {
            drop(lease);
            return type_out(&text, ready, emit, |go_on, rest| {
                type_while(rest, None, &go_on)
            });
        }
    }
    let mut last_session = None;
    let mut pieces = pieces.peekable();
    while let Some(piece) = pieces.next() {
        if last_session.is_some() {
            sleep(CHUNK_GAP);
            #[cfg(target_os = "windows")]
            wait_for_held_keys();
        }
        let paste = prepare();
        let (outcome, session) = write_then_paste(
            ready,
            || write_piece(piece, initial, last_session.as_ref(), snap.as_ref()),
            owns_write,
            paste,
        );
        if outcome == InjectionOutcome::Fallback {
            let Some(current) = session else {
                return InjectionOutcome::Stopped(Stop::Changed);
            };
            if let Err(stop) = ready() {
                take_back(snap.as_ref(), &current, stop);
                return InjectionOutcome::Stopped(stop);
            }
            // A terminal paste can fail partway through a long prompt.
            // Keep the failed piece plus every unsent byte for manual paste.
            // Never replay the successful prefix or replace a newer Copy.
            let manual = if pieces.peek().is_some() {
                let rest: String = std::iter::once(piece).chain(pieces).collect();
                match write_piece(&rest, initial, Some(&current), snap.as_ref()) {
                    Ok(Some(updated)) => updated,
                    Ok(None) => return InjectionOutcome::Stopped(Stop::Changed),
                    Err(_) => {
                        emit(InjectEvent::Failed);
                        return InjectionOutcome::Failed;
                    }
                }
            } else {
                current
            };
            if !owns_write(&manual) {
                return InjectionOutcome::Stopped(Stop::Changed);
            }
            emit(InjectEvent::Fallback {
                rest: last_session.is_some(),
            });
            return InjectionOutcome::Fallback;
        }
        if let InjectionOutcome::Stopped(stop) = outcome {
            match (session, last_session, snap) {
                // Nothing newer was staged, and the app may not have read the
                // last chunk yet.
                (None, Some(sent), Some(snap)) if stop == Stop::Changed => {
                    spawn_restore(snap, sent, lease);
                }
                (staged, sent, snap) => {
                    if let Some(session) = staged.or(sent) {
                        take_back(snap.as_ref(), &session, stop);
                    }
                }
            }
            return outcome;
        }
        if outcome != InjectionOutcome::Inserted {
            emit(InjectEvent::Failed);
            return outcome;
        }
        last_session = session;
    }
    if replaces_copy {
        emit(InjectEvent::CopyReplaced);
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

/// Give a restore that is still due the time to happen, because it ends with
/// the process. The rest of its delay is needed too, or the app that gets the
/// words could paste the old copy. Never holds up quitting for much over a second.
pub(crate) fn finish_restore() {
    drop(Lease::within(RESTORE_DELAY + Duration::from_millis(300)));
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

    /// Passes `checks` times, then stops for `why`.
    #[cfg(target_os = "macos")]
    fn stops_after(checks: usize, why: Stop) -> impl Fn() -> Result<(), Stop> {
        let left = Cell::new(checks);
        move || {
            let now = left.get().checked_sub(1).ok_or(why)?;
            left.set(now);
            Ok(())
        }
    }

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
        for (start, end, owned) in [
            (false, true, true),
            (true, false, true),
            (true, true, false),
        ] {
            let enabled = Cell::new(start);
            let (outcome, staged) = write_then_paste(
                &|| enabled.get().then_some(()).ok_or(Stop::Changed),
                || {
                    assert!(start);
                    enabled.set(end);
                    Ok(Some(11))
                },
                |_| owned,
                || panic!("a stopped recording must not be pasted"),
            );
            assert_eq!(outcome, InjectionOutcome::Stopped(Stop::Changed));
            assert_eq!(staged, start.then_some(11));
        }
    }

    #[test]
    fn copying_during_the_final_focus_check_prevents_paste() {
        let version = Cell::new(0);
        let mut pasted = None;
        let (outcome, session) = write_then_paste(
            &|| {
                if version.get() == 1 {
                    // Simulate Copy in another app while checking the receiver.
                    version.set(2);
                }
                Ok(())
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
        assert_eq!(outcome, InjectionOutcome::Stopped(Stop::Changed));
        assert_eq!(session, Some(1));
    }

    #[test]
    fn declining_a_stale_write_never_pastes_or_falls_back_to_copy() {
        let result = write_then_paste::<()>(
            &|| Ok(()),
            || Ok(None),
            |_| panic!("no write to own"),
            || panic!("must not paste a newer copy"),
        );
        assert_eq!(result, (InjectionOutcome::Stopped(Stop::Changed), None));
    }

    #[test]
    fn clipboard_failure_never_pastes_and_paste_failure_is_fallback() {
        let (outcome, _) = write_then_paste::<()>(
            &|| Ok(()),
            || Err(anyhow::anyhow!("clipboard busy")),
            |_| true,
            || panic!("must not paste stale clipboard"),
        );
        assert_eq!(outcome, InjectionOutcome::Failed);
        let (outcome, session) = write_then_paste(
            &|| Ok(()),
            || Ok(Some(42)),
            |_| true,
            || Err(PasteError::EventCreateFailed),
        );
        assert_eq!(outcome, InjectionOutcome::Fallback);
        assert_eq!(session, Some(42));
        assert_eq!(
            write_then_paste(&|| Ok(()), || Ok(Some(())), |_| true, || Ok(())).0,
            InjectionOutcome::Inserted
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn terminal_fallback_keeps_the_unsent_tail_on_the_private_pasteboard() {
        use crate::pasteboard::{read_plain_text, set_plain_text};
        let _turn = lease::turn();
        // Test builds use NSPasteboard::pasteboardWithUniqueName. The fake
        // sender never posts keystrokes or changes the foreground application.
        let chunks = ["This ", "is 🎤 ", "a test."];
        for failed_at in 0..chunks.len() {
            set_plain_text("Original copy");
            let count = Cell::new(0);
            let said = Cell::new(None);
            let emit = |event| said.set(Some(event));
            let result = paste_pieces(chunks.into_iter(), true, &|| Ok(()), &emit, || {
                || {
                    let i = count.get();
                    count.set(i + 1);
                    assert_eq!(read_plain_text().as_deref(), Some(chunks[i]));
                    if i == failed_at {
                        Err(PasteError::NotTrusted)
                    } else {
                        Ok(())
                    }
                }
            });
            assert_eq!(result, InjectionOutcome::Fallback);
            assert_eq!(count.get(), failed_at + 1);
            assert_eq!(read_plain_text().unwrap(), chunks[failed_at..].concat());
            let rest = failed_at > 0;
            assert_eq!(said.take(), Some(InjectEvent::Fallback { rest }));
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn terminal_fallback_never_replaces_a_new_copy() {
        use crate::pasteboard::{read_plain_text, set_plain_text};
        let _turn = lease::turn();
        let result = paste_pieces(
            ["one", "two"].into_iter(),
            true,
            &|| Ok(()),
            &|_| {},
            || {
                || {
                    set_plain_text("New copy");
                    Err(PasteError::NotTrusted)
                }
            },
        );
        assert_eq!(result, InjectionOutcome::Stopped(Stop::Changed));
        assert_eq!(read_plain_text().as_deref(), Some("New copy"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn another_app_or_clipboard_halfway_stops_and_gives_the_clipboard_back() {
        use crate::pasteboard::{read_plain_text, set_plain_text};
        let _turn = lease::turn();
        // Every piece is checked before the write and before the paste. After
        // two checks the first one has just been sent, which is covered below.
        for checks in [0, 1, 3] {
            set_plain_text("Original copy");
            let pasted = Cell::new(0);
            let result = paste_pieces(
                ["one ", "two"].into_iter(),
                true,
                &stops_after(checks, Stop::Changed),
                &|event| panic!("the caller reports it, once it has saved the words: {event:?}"),
                || {
                    || {
                        pasted.set(pasted.get() + 1);
                        Ok(())
                    }
                },
            );
            assert_eq!(result, InjectionOutcome::Stopped(Stop::Changed));
            assert_eq!(pasted.get(), checks / 2);
            assert_eq!(read_plain_text().as_deref(), Some("Original copy"));
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn secure_input_halfway_leaves_no_words_on_the_clipboard() {
        use crate::pasteboard::{read_plain_text, set_plain_text};
        let _turn = lease::turn();
        let stop = |restore, checks, paste: &dyn Fn() -> Result<(), PasteError>| {
            set_plain_text("Original copy");
            let result = paste_pieces(
                ["one ", "two"].into_iter(),
                restore,
                &stops_after(checks, Stop::SecureInput),
                &|event| panic!("never offered for a manual paste: {event:?}"),
                || paste,
            );
            assert_eq!(result, InjectionOutcome::Stopped(Stop::SecureInput));
            // Without a backup to give back, an empty clipboard is left.
            let left = if restore || checks == 0 {
                "Original copy"
            } else {
                ""
            };
            assert_eq!(read_plain_text().unwrap_or_default(), left);
        };
        for restore in [true, false] {
            for checks in 0..4 {
                stop(restore, checks, &|| Ok(()));
            }
            // It came up after the paste had failed for another reason.
            stop(restore, 2, &|| Err(PasteError::NotTrusted));
            // Only the last look saw it. It is off again a moment later.
            stop(restore, usize::MAX, &|| Err(PasteError::SecureInput));
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_clipboard_that_stays_busy_never_hides_secure_input() {
        let _turn = lease::turn();
        let _busy = Lease::acquire().unwrap();
        std::thread::scope(|threads| {
            for why in [Stop::Changed, Stop::SecureInput] {
                threads.spawn(move || {
                    let stop = || Err(why);
                    let paste = || -> Result<(), PasteError> { panic!("nothing is staged") };
                    let outcome =
                        paste_pieces(std::iter::once("a"), true, &stop, &|_| {}, || paste);
                    assert_eq!(outcome, InjectionOutcome::Stopped(why));
                });
                threads.spawn(move || {
                    let failed = |_: &dyn Fn() -> bool, _: &mut &str| Err(PasteError::NotTrusted);
                    let outcome = type_out("a", &|| Err(why), &|_| {}, failed);
                    assert_eq!(outcome, InjectionOutcome::Stopped(why));
                });
            }
        });
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn typing_that_is_stopped_never_copies_the_words() {
        use crate::pasteboard::{read_plain_text, set_plain_text};
        type GoOn<'a> = &'a dyn Fn() -> bool;
        let _turn = lease::turn();
        set_plain_text("Original copy");
        let quiet = |event| panic!("the caller reports it: {event:?}");
        for why in [Stop::Changed, Stop::SecureInput] {
            let halfway = |go_on: GoOn, _: &mut &str| {
                assert!(go_on());
                Ok(go_on())
            };
            let outcome = type_out("words", &stops_after(1, why), &quiet, halfway);
            assert_eq!(outcome, InjectionOutcome::Stopped(why));
            // Typing failed, and it must not fall back to the clipboard.
            let failed = |_: GoOn, _: &mut &str| Err(PasteError::NotTrusted);
            let outcome = type_out("words", &stops_after(0, why), &quiet, failed);
            assert_eq!(outcome, InjectionOutcome::Stopped(why));
        }
        // Only the last look saw it. It is off again a moment later.
        let seen = |_: GoOn, _: &mut &str| Err(PasteError::SecureInput);
        let outcome = type_out("words", &|| Ok(()), &quiet, seen);
        assert_eq!(outcome, InjectionOutcome::Stopped(Stop::SecureInput));
        assert_eq!(read_plain_text().as_deref(), Some("Original copy"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn keys_that_stay_down_leave_the_words_on_the_clipboard_and_say_so() {
        use crate::pasteboard::{read_plain_text, set_plain_text};
        let _turn = lease::turn();
        let said = Cell::new(None);
        let emit = |event| said.set(Some(event));
        let go = || Ok(());
        let paste = || || Err(PasteError::HeldKeys);
        let ways: [&dyn Fn() -> InjectionOutcome; 2] = [
            &|| paste_pieces(std::iter::once("words"), true, &go, &emit, paste),
            &|| type_out("words", &go, &emit, |_, _| Err(PasteError::HeldKeys)),
        ];
        for insert in ways {
            set_plain_text("Original copy");
            assert_eq!(insert(), InjectionOutcome::Fallback);
            assert_eq!(said.take(), Some(InjectEvent::Fallback { rest: false }));
            assert_eq!(read_plain_text().as_deref(), Some("words"));
        }
    }

    // In tests every thread has its own private pasteboard, so this checks
    // the wait. What a restore puts back is tested next to the pasteboard.
    #[cfg(target_os = "macos")]
    #[test]
    fn quitting_right_after_a_paste_waits_until_the_copy_is_back() {
        use std::time::Instant;
        let _turn = lease::turn();
        let sent = Cell::new(Instant::now());
        let outcome = paste_pieces(std::iter::once("words"), true, &|| Ok(()), &|_| {}, || {
            || {
                sent.set(Instant::now());
                Ok(())
            }
        });
        assert_eq!(outcome, InjectionOutcome::Inserted);
        assert!(Lease::within(Duration::ZERO).is_none());
        finish_restore();
        assert!(Lease::within(Duration::ZERO).is_some());
        assert!(sent.get().elapsed() >= RESTORE_DELAY);
        // Nothing is due any more, then one hangs.
        let begun = Instant::now();
        finish_restore();
        assert!(begun.elapsed() < Duration::from_millis(500));
        let _hangs = Lease::acquire().unwrap();
        finish_restore();
        assert!(begun.elapsed() < Duration::from_secs(3));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_line_that_was_typed_is_not_offered_again() {
        use crate::pasteboard::read_plain_text;
        let _turn = lease::turn();
        let said = Cell::new(None);
        let halfway = |_: &dyn Fn() -> bool, rest: &mut &str| {
            *rest = &rest["one\n".len()..];
            Err(PasteError::HeldKeys)
        };
        let emit = |event| said.set(Some(event));
        let outcome = type_out("one\ntwo", &|| Ok(()), &emit, halfway);
        assert_eq!(outcome, InjectionOutcome::Fallback);
        assert_eq!(read_plain_text().as_deref(), Some("two"));
        assert_eq!(said.take(), Some(InjectEvent::Fallback { rest: true }));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_busy_app_gets_time_to_read_each_piece_before_the_clipboard_changes() {
        use std::cell::RefCell;
        use std::time::Instant;
        let _turn = lease::turn();
        let sent = RefCell::new(Vec::new());
        let result = paste_pieces(
            ["one ", "two"].into_iter(),
            true,
            &|| Ok(()),
            &|_| {},
            || {
                || {
                    sent.borrow_mut().push(Instant::now());
                    Ok(())
                }
            },
        );
        assert_eq!(result, InjectionOutcome::Inserted);
        // The next dictation waits for the restore. It is not turned away.
        let next = Lease::acquire();
        let kept = sent.borrow()[1].elapsed();
        assert!(next.is_some());
        assert!(
            kept >= Duration::from_millis(800),
            "restored after {kept:?}"
        );
        let gap = sent.borrow()[1] - sent.borrow()[0];
        assert!(gap >= Duration::from_millis(200), "replaced after {gap:?}");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_piece_sent_just_before_a_stop_can_still_be_read() {
        use crate::pasteboard::{read_plain_text, set_plain_text};
        use std::time::Instant;
        let _turn = lease::turn();
        for why in [Stop::Changed, Stop::SecureInput] {
            set_plain_text("Original copy");
            let sent = Cell::new(Instant::now());
            let result = paste_pieces(
                ["one ", "two"].into_iter(),
                true,
                &stops_after(2, why),
                &|_| {},
                || {
                    || {
                        sent.set(Instant::now());
                        Ok(())
                    }
                },
            );
            assert_eq!(result, InjectionOutcome::Stopped(why));
            let left = read_plain_text().unwrap();
            if why == Stop::SecureInput {
                // Next to a password field nothing may wait.
                assert_eq!(left, "Original copy");
            } else {
                assert_eq!(left, "one ");
                assert!(Lease::acquire().is_some());
                assert!(sent.get().elapsed() >= Duration::from_millis(800));
            }
        }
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
