//! Exercise voice commands end to end, minus speech: read the focused
//! terminal, decide whether a transcript is a command there, and press the
//! key. Run it while the terminal to test is frontmost.
//!
//! ```text
//! cargo run -p keebye --example voice_command_probe -- "Approve." [--dry]
//! ```
//!
//! Prints one JSON line: the process and target seen, the command (if any),
//! and whether the key was pressed. Presses a real key unless `--dry`.

#[cfg(target_os = "macos")]
fn main() {
    use keebye_core::voice_command::{voice_command, Key};
    use keebye_lib::{paste_key, terminal};

    let args: Vec<String> = std::env::args().skip(1).collect();
    let dry = args.iter().any(|a| a == "--dry");
    let Some(text) = args.iter().find(|a| !a.starts_with("--")) else {
        eprintln!("usage: voice_command_probe <transcript> [--dry]");
        std::process::exit(2);
    };
    let reading = terminal::read(false);
    let target = match &reading {
        Some(r) => format!("{:?}", r.context.target),
        None => "NotATerminal".to_string(),
    };
    let command = reading
        .as_ref()
        .and_then(|r| voice_command(text, r.context.target));
    let pressed = match command {
        Some(c) if !dry => Some(paste_key::press_key(c.key).map_err(|e| format!("{e:?}"))),
        _ => None,
    };
    println!(
        "{}",
        serde_json::json!({
            "transcript": text,
            "cwd": reading.as_ref().map(|r| r.place.clone()).map(|p| format!("{p:?}")),
            "target": target,
            "command": command.map(|c| format!("{} -> {}", c.word, match c.key { Key::Return => "Return", Key::Escape => "Escape" })),
            "pressed": pressed.map(|p| p.map(|_| "ok".to_string()).unwrap_or_else(|e| e)),
        })
    );
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("voice_command_probe runs on macOS only");
}
