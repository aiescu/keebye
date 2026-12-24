//! Say a short line with the system's on-device voice (task alerts).
//!
//! macOS runs `/usr/bin/say` with the line as its one argument; Windows runs
//! PowerShell's `System.Speech` with a fixed script that reads the line from
//! an environment variable. Neither goes through a shell and neither builds a
//! script from the text. Nothing leaves the machine.
//!
//! [`start`] returns at once. When a line may be said, and that two never talk
//! over each other, is up to `notices`. The text is never logged.

use std::process::{Child, Command, Stdio};

/// Starts to say `line`. The voice stops when the returned program is ended.
pub fn start(line: &str) -> Option<Child> {
    command(line)?
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| eprintln!("keebye: could not start the system voice: {}", e.kind()))
        .ok()
}

#[cfg(target_os = "macos")]
fn command(line: &str) -> Option<Command> {
    let mut cmd = Command::new("/usr/bin/say");
    cmd.arg(line);
    Some(cmd)
}

/// Reads the line from `KEEBYE_SPEAK_TEXT`; the text is never part of the
/// script.
#[cfg(target_os = "windows")]
const WINDOWS_SCRIPT: &str = "Add-Type -AssemblyName System.Speech; \
    $s = New-Object System.Speech.Synthesis.SpeechSynthesizer; \
    $s.Speak($env:KEEBYE_SPEAK_TEXT)";

#[cfg(target_os = "windows")]
fn command(line: &str) -> Option<Command> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut cmd = Command::new("powershell.exe");
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-Command",
        WINDOWS_SCRIPT,
    ])
    .env("KEEBYE_SPEAK_TEXT", line)
    .creation_flags(CREATE_NO_WINDOW);
    Some(cmd)
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn command(_line: &str) -> Option<Command> {
    None
}
