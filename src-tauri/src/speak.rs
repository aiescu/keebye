//! Say a short line with the system's on-device voice (task alerts).
//!
//! macOS runs `/usr/bin/say` with the line as its one argument; Windows runs
//! PowerShell's `System.Speech` with a fixed script that reads the line from
//! an environment variable. Neither goes through a shell and neither builds a
//! script from the text. Nothing leaves the machine.
//!
//! [`say`] returns at once: a `keebye-speak` thread starts the voice and
//! waits for it, holding a lock so two alerts never talk over each other.
//! The text is never logged.

use std::process::{Command, Stdio};
use std::sync::Mutex;

/// One line at a time.
static SPEAKING: Mutex<()> = Mutex::new(());

/// Speak `line` in the background. Fire and forget.
pub fn say(line: String) {
    let spawned = std::thread::Builder::new()
        .name("keebye-speak".into())
        .spawn(move || {
            let _turn = SPEAKING.lock().unwrap_or_else(|p| p.into_inner());
            let Some(mut cmd) = command(&line) else {
                return;
            };
            match cmd
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
            {
                Ok(mut child) => {
                    let _ = child.wait();
                }
                Err(e) => eprintln!("keebye: could not start the system voice: {}", e.kind()),
            }
        });
    if let Err(e) = spawned {
        eprintln!("keebye: failed to spawn speech thread: {e}");
    }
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
