//! Manual probe for focus detection + injection orchestration.
//!
//! Usage: `cargo run -p keebye --example inject_probe [bundle_id]`
//!
//! First prints `focus_info()` (frontmost app + secure-input state). Then
//! builds a ~5000-char lorem string, sleeps 3s so an operator can switch to a
//! text field, and runs `inject(...)` against `FocusInfo` for the given bundle
//! id (default `com.apple.TextEdit`) with clipboard restore enabled. Emitted
//! events are printed. Requires Accessibility trust for the terminal.
//!
//! Manual checks:
//!   - With a terminal focused, `focus_info()` should print its bundle id.
//!   - Toggling Terminal "Secure Keyboard Entry" should flip
//!     `secure_input_active` to true (DEFERRED to a human).
//!   - TextEdit vs terminal chunk-visibility comparison is DEFERRED to a human.

#[cfg(target_os = "macos")]
fn main() {
    use keebye_core::inject_plan::FocusInfo;
    use keebye_lib::focus::focus_info;
    use keebye_lib::injector::{inject, InjectEvent, InsertMode};
    use std::thread::sleep;
    use std::time::Duration;

    println!("== keebye inject_probe ==");

    let info = focus_info();
    println!("[focus] {info:#?}");

    let bundle_id = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "com.apple.TextEdit".to_string());

    // ~5000-char lorem string (repeat a sentence).
    let sentence = "Lorem ipsum dolor sit amet, consectetur adipiscing elit. ";
    let mut lorem = String::new();
    while lorem.len() < 5000 {
        lorem.push_str(sentence);
    }
    println!("[text] {} bytes to inject into {bundle_id}", lorem.len());

    let target = FocusInfo {
        bundle_id: Some(bundle_id),
        secure_input_active: false,
        secure_field_focused: false,
        focus_unknown: false,
        culprit: None,
    };

    println!("Switch to a text field within 3 seconds; the paste lands wherever focus is.");
    sleep(Duration::from_secs(3));

    let outcome = inject(
        &lorem,
        target,
        true,
        InsertMode::Paste,
        &|event: InjectEvent| {
            println!("[event] {event:?}");
        },
    );
    println!("[outcome] {outcome:?}");

    // Give the detached restore thread time to run before we exit.
    sleep(Duration::from_millis(1200));
    println!("[done] inject returned; clipboard should be restored");
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("inject_probe is macOS-only");
}
