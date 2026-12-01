//! Manual probe for the CGEventTap hotkey listener.
//!
//! Usage: cargo run -p keebye --example hotkey_probe -- --key fn|lcmd|rcmd|lopt|ropt [--tap]
//!
//! `--tap` works the key as the `dictation_mode = "tap"` setting does: one tap
//! starts, the next inserts, and a shortcut on the key does neither.
//!
//! Spawns the tap and prints every command the hotkey machine emits, with a
//! timestamp, until Ctrl-C. Requires Accessibility trust for the terminal.

#[cfg(target_os = "macos")]
fn main() {
    use keebye_core::hotkey::Trigger;
    use keebye_lib::hotkey_tap::{spawn_tap, HotKey, TapError};
    use std::time::Instant;

    let mut key = HotKey::RightCmd;
    let mut trigger = Trigger::Hold;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--key" {
            key = match args.next().as_deref() {
                Some("fn") => HotKey::Fn,
                Some("lcmd") => HotKey::LeftCmd,
                Some("rcmd") => HotKey::RightCmd,
                Some("lopt") => HotKey::LeftOption,
                Some("ropt") => HotKey::RightOption,
                other => {
                    eprintln!("invalid --key {other:?}; expected fn|lcmd|rcmd|lopt|ropt");
                    std::process::exit(2);
                }
            };
        } else if arg == "--tap" {
            trigger = Trigger::Tap;
        } else {
            eprintln!(
                "unknown argument {arg:?}; usage: hotkey_probe [--key fn|lcmd|rcmd|lopt|ropt] [--tap]"
            );
            std::process::exit(2);
        }
    }

    let start = Instant::now();
    // Kept alive for the process lifetime; Ctrl-C tears everything down.
    // Always armed: the probe has no dictation/entitlement gate to consult.
    let _handle = match spawn_tap(
        key,
        |_| true,
        move |cmd, held| {
            println!(
                "[{:>8.3}s] {:?} {:?}",
                start.elapsed().as_secs_f64(),
                cmd,
                held
            );
            true
        },
        move || trigger,
        move |note| println!("[{:>8.3}s] note {:?}", start.elapsed().as_secs_f64(), note),
    ) {
        Ok(h) => h,
        Err(TapError::NotTrusted) => {
            eprintln!(
                "Accessibility permission missing: grant it to your terminal in\n\
                 System Settings → Privacy & Security → Accessibility, then rerun."
            );
            std::process::exit(1);
        }
        Err(TapError::CreateFailed) => {
            eprintln!("failed to create the CGEventTap");
            std::process::exit(1);
        }
    };

    println!(
        "hotkey_probe: listening on {key:?}, {trigger:?} (hold/tap it; Escape cancels; Ctrl-C to quit)"
    );
    loop {
        std::thread::park();
    }
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("hotkey_probe is macOS-only");
}
