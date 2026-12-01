//! Read-only probe for focus + secure-input detection (no clipboard, no paste).
//!
//! Usage: `cargo run -p keebye --example focus_probe`
//!
//! Prints each `focus.rs` signal for the current frontmost app. Safe to run at
//! any time — it only *reads* window-server / Accessibility state. Manual
//! checks: focus a terminal → its bundle id prints; enabling Terminal "Secure
//! Keyboard Entry" flips `secure_input_active` to true (DEFERRED to a human).

#[cfg(target_os = "macos")]
fn main() {
    use keebye_lib::focus::{
        focus_info, frontmost_bundle_id, secure_field_focused, secure_input_active,
        secure_input_culprit,
    };

    println!("== keebye focus_probe ==");
    println!("frontmost_bundle_id  = {:?}", frontmost_bundle_id());
    println!("secure_input_active  = {}", secure_input_active());
    println!("secure_field_focused = {}", secure_field_focused());
    println!("secure_input_culprit = {:?}", secure_input_culprit());
    println!("focus_info           = {:#?}", focus_info());
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("focus_probe is macOS-only");
}
