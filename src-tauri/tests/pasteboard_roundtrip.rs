//! Round-trip tests for the guarded pasteboard snapshot/write/restore.
//!
//! These mutate the real system clipboard, so they are `#[ignore]`d by
//! default. Run locally with:
//! `cargo test -p keebye --test pasteboard_roundtrip -- --ignored --test-threads=1`

#![cfg(target_os = "macos")]

use keebye_lib::pasteboard::{
    read_plain_text, restore_if_owned, set_plain_text, snapshot, write_tagged,
};

#[test]
#[ignore = "mutates real clipboard; run locally"]
fn snapshot_write_restore_roundtrip() {
    set_plain_text("BEFORE");
    let snap = snapshot();
    let session = write_tagged("HELLO").expect("write clipboard");
    assert_eq!(read_plain_text().as_deref(), Some("HELLO"));
    assert!(restore_if_owned(&snap, &session));
    assert_eq!(read_plain_text().as_deref(), Some("BEFORE"));
}

#[test]
#[ignore = "mutates real clipboard; run locally"]
fn restore_skipped_when_user_copied_meanwhile() {
    let snap = snapshot();
    let session = write_tagged("HELLO").expect("write clipboard");
    set_plain_text("USER-COPY");
    assert!(!restore_if_owned(&snap, &session));
    assert_eq!(read_plain_text().as_deref(), Some("USER-COPY"));
}
