//! Manual probe for the tagged-write + synthetic-paste + guarded-restore path.
//!
//! Usage: `cargo run -p keebye --example paste_probe`
//!
//! Snapshots the current clipboard, writes a tagged test string, sleeps 3s so
//! an operator can switch to a text field (e.g. TextEdit), synthesizes Cmd-V,
//! then restores the original clipboard if still owned. Requires Accessibility
//! trust for the terminal. Prints each step so the paste can be eyeballed.

#[cfg(target_os = "macos")]
fn main() {
    use keebye_lib::paste_key::press_cmd_v;
    use keebye_lib::pasteboard::{restore_if_owned, snapshot, write_tagged};
    use std::thread::sleep;
    use std::time::Duration;

    println!("== keebye paste_probe ==");
    println!("Switch to a text field within 3 seconds; the paste lands wherever focus is.");

    let snap = snapshot();
    println!("[1/4] snapshot taken");

    let session = write_tagged("keebye paste test").expect("write clipboard");
    println!(
        "[2/4] wrote tagged clipboard (uuid={}, changeCount={})",
        session.uuid, session.change_count
    );

    sleep(Duration::from_secs(3));

    match press_cmd_v() {
        Ok(()) => println!("[3/4] press_cmd_v posted Cmd-V"),
        Err(e) => println!("[3/4] press_cmd_v failed: {e:?}"),
    }

    sleep(Duration::from_millis(300));

    let restored = restore_if_owned(&snap, &session);
    println!("[4/4] restore_if_owned -> {restored} (expected: true)");
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("paste_probe is macOS-only");
}
