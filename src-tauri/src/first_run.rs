//! What setup needs from the system before the first dictation: a level that
//! proves the microphone, a key press that proves the shortcut, the System
//! Settings pages where each access is given, and the languages to start
//! with.
//!
//! The level and the key belong to the setup window alone and end when that
//! window loses the focus, closes, or moves on. The microphone check keeps loudness
//! only. A press in the key lesson starts no recording.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use keebye_core::hotkey::Cmd;
use keebye_core::key_lesson::{KeyLesson, Press};
use keebye_core::mic_check::{Hearing, MicCheck};
use keebye_core::ring::RingBuffer;
use keebye_core::tail::MicGate;
use serde::Serialize;
use tauri::{AppHandle, Emitter, WebviewWindow};

use crate::audio;
use crate::windows::{only_from, ONBOARDING};

const ONLY_SETUP: &str = "This is available only during setup.";

/// The setup window lost the focus or closed.
pub(crate) fn left(label: &str) {
    if label == ONBOARDING {
        KEY_LESSON.end();
        end_check();
    }
}

fn admit(window: &WebviewWindow) -> Result<(), String> {
    only_from(window.label(), ONBOARDING, ONLY_SETUP)
}

fn focused(window: &WebviewWindow) -> Result<(), String> {
    match window.is_focused() {
        Ok(true) => Ok(()),
        _ => Err("Click the setup window first.".into()),
    }
}

// --- The key ----------------------------------------------------------------

static KEY_LESSON: KeyLesson = KeyLesson::new();

/// Whether the listener should hand its next key event to the lesson.
pub(crate) fn lesson_claims(active: bool) -> bool {
    KEY_LESSON.claims(active)
}

/// Whether `cmd` was a press in the lesson. Then dictation never hears of it.
pub(crate) fn lesson_took(app: &AppHandle, cmd: Cmd) -> bool {
    let Some(press) = KEY_LESSON.take(cmd) else {
        return false;
    };
    let _ = app.emit_to(ONBOARDING, "key-lesson", press == Press::Began);
    true
}

/// While on, the dictation key is only reported (`key-lesson`: whether it
/// went down) and nothing is recorded.
#[tauri::command]
pub fn key_lesson(window: WebviewWindow, on: bool) -> Result<(), String> {
    admit(&window)?;
    if !on {
        KEY_LESSON.end();
        return Ok(());
    }
    focused(&window)?;
    KEY_LESSON.begin();
    // The window can lose the focus between the question and the lesson.
    focused(&window).inspect_err(|_| KEY_LESSON.end())
}

// --- The microphone ---------------------------------------------------------

/// The check that is running, by the flag that ends it.
static CHECK: Mutex<Option<Arc<AtomicBool>>> = Mutex::new(None);
/// Nobody looks at a level for longer than this.
const CHECK_LIMIT: Duration = Duration::from_secs(10 * 60);
/// How often a missing or changed microphone is looked for.
const DEVICE_LOOK: Duration = Duration::from_secs(1);
/// Without a reading for this long, there is no level to show.
const STALE: Duration = Duration::from_millis(1500);

/// Payload of `microphone-check`.
#[derive(Debug, Clone, PartialEq, Serialize)]
struct Reading {
    /// The microphone the system has selected.
    name: Option<String>,
    /// RMS, 0..1.
    level: f32,
    /// A [`Hearing`], or `none` without a microphone, or `connecting`.
    state: &'static str,
}

/// What to say while no reading comes.
fn waiting(name: Option<&str>) -> Reading {
    Reading {
        name: name.map(str::to_owned),
        level: 0.0,
        state: if name.is_some() { "connecting" } else { "none" },
    }
}

fn end_check() {
    let running = CHECK.lock().unwrap_or_else(|p| p.into_inner()).take();
    if let Some(stop) = running {
        stop.store(true, Ordering::SeqCst);
    }
}

/// Show how loud the selected microphone is (`microphone-check`, about ten a
/// second) until setup moves on. It never asks for the permission: opening a
/// microphone without it would.
#[tauri::command]
pub async fn microphone_check(
    window: WebviewWindow,
    app: AppHandle,
    on: bool,
) -> Result<(), String> {
    admit(&window)?;
    end_check();
    if !on {
        return Ok(());
    }
    focused(&window)?;
    if !crate::app_state::permissions_status().await.microphone {
        return Err("Keebye may not use the microphone yet.".into());
    }
    let stop = Arc::new(AtomicBool::new(false));
    *CHECK.lock().unwrap_or_else(|p| p.into_inner()) = Some(Arc::clone(&stop));
    let flag = Arc::clone(&stop);
    thread::Builder::new()
        .name("keebye-mic-check".into())
        .spawn(move || {
            check(&flag, &|reading| {
                let _ = app.emit_to(ONBOARDING, "microphone-check", reading);
            })
        })
        .map_err(|_| "Could not check the microphone.".to_string())?;
    focused(&window).inspect_err(|_| stop.store(true, Ordering::SeqCst))
}

/// Runs on its own thread, which owns the capture.
fn check(stop: &AtomicBool, tell: &dyn Fn(Reading)) {
    let until = Instant::now() + CHECK_LIMIT;
    let over = || stop.load(Ordering::SeqCst) || Instant::now() >= until;
    while !over() {
        let mut name = audio::default_input_name();
        tell(waiting(name.as_deref()));
        let (levels, readings) = audio::level_channel();
        let gate = Arc::new(MicGate::new());
        gate.begin();
        gate.open();
        // The capture writes into a tenth of a second that nobody reads.
        let ring = Arc::new(Mutex::new(RingBuffer::new(1_600)));
        let Ok(capture) = audio::start_capture(ring, levels, gate) else {
            pause(DEVICE_LOOK, &over);
            continue;
        };
        let mut judge = MicCheck::default();
        let mut heard_at = Instant::now();
        let mut looked_at = Instant::now();
        while !over() {
            match readings.recv_timeout(Duration::from_millis(100)) {
                Ok(level) => {
                    heard_at = Instant::now();
                    tell(Reading {
                        name: name.clone(),
                        level,
                        state: Hearing::id(judge.reading(level)),
                    });
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            if looked_at.elapsed() >= DEVICE_LOOK {
                looked_at = Instant::now();
                // The capture follows the system's choice by itself. Only
                // the judgement has to start again for another microphone.
                let now = audio::default_input_name();
                if now != name {
                    name = now;
                    judge = MicCheck::default();
                    tell(waiting(name.as_deref()));
                } else if heard_at.elapsed() >= STALE {
                    tell(waiting(name.as_deref()));
                }
            }
        }
        capture.stop();
    }
}

fn pause(length: Duration, over: &dyn Fn() -> bool) {
    let until = Instant::now() + length;
    while !over() && Instant::now() < until {
        thread::sleep(Duration::from_millis(50));
    }
}

// --- The pages of System Settings -------------------------------------------

/// Where a page of the system's settings is, and what to say if it does not
/// open. `None` for a page setup never sends anyone to.
fn system_page(page: &str, windows: bool) -> Option<(&'static str, &'static str)> {
    Some(match (page, windows) {
        ("microphone", false) => (
            "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone",
            "Open System Settings, then Privacy & Security, then Microphone.",
        ),
        ("microphone", true) => (
            "ms-settings:privacy-microphone",
            "Open Windows Settings and search for Microphone privacy settings.",
        ),
        ("sound", false) => (
            "x-apple.systempreferences:com.apple.Sound-Settings.extension?input",
            "Open System Settings, then Sound, then Input.",
        ),
        ("sound", true) => (
            "ms-settings:sound",
            "Open Windows Settings, then System, then Sound.",
        ),
        _ => return None,
    })
}

/// Open the system's page for the microphone permission or for choosing a
/// microphone, after a press on its button.
#[tauri::command]
pub fn open_system_page(window: WebviewWindow, page: String) -> Result<(), String> {
    admit(&window)?;
    let (url, by_hand) = system_page(&page, cfg!(windows)).ok_or("Unknown settings page")?;
    tauri_plugin_opener::open_url(url, None::<&str>).map_err(|_| by_hand.to_owned())
}

/// Which page of System Settings gives the access to type: newer versions of
/// macOS moved it from "Accessibility" to a page with another name.
#[cfg(target_os = "macos")]
#[tauri::command]
pub fn typing_page() -> &'static str {
    if crate::paste_key::typing_moved() {
        "override"
    } else {
        "accessibility"
    }
}

// --- The languages ----------------------------------------------------------

/// The languages of this Mac, the preferred one first. A web page only hears
/// of the first. `navigator.languages` has them all on Windows.
#[cfg(target_os = "macos")]
#[tauri::command]
pub fn system_languages() -> Vec<String> {
    use core_foundation::array::CFArray;
    use core_foundation::base::TCFType;
    use core_foundation::string::CFString;
    // SAFETY: the function takes nothing and returns an array of strings that
    // belongs to the caller, or null.
    let listed = unsafe { core_foundation_sys::locale::CFLocaleCopyPreferredLanguages() };
    if listed.is_null() {
        return Vec::new();
    }
    // SAFETY: see above. The wrapper releases the array.
    let listed: CFArray<CFString> = unsafe { CFArray::wrap_under_create_rule(listed) };
    listed.iter().map(|tag| tag.to_string()).collect()
}

/// The same on Windows, for the rules of dictation. Setup asks its page.
#[cfg(target_os = "windows")]
pub fn system_languages() -> Vec<String> {
    use windows::System::UserProfile::GlobalizationPreferences;
    GlobalizationPreferences::Languages()
        .map(|listed| listed.into_iter().map(|tag| tag.to_string()).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_computer_names_its_languages_by_tag() {
        for tag in system_languages() {
            assert!(
                tag.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'),
                "{tag}"
            );
        }
    }

    #[test]
    fn each_settings_page_has_an_address_and_a_way_by_hand() {
        for windows in [false, true] {
            for page in ["microphone", "sound"] {
                let (url, by_hand) = system_page(page, windows).unwrap();
                let scheme = if windows {
                    "ms-settings:"
                } else {
                    "x-apple.systempreferences:"
                };
                assert!(url.starts_with(scheme), "{url}");
                assert!(by_hand.starts_with("Open "), "{by_hand}");
            }
        }
        assert_eq!(system_page("https://example.com", false), None);
    }

    #[test]
    fn a_missing_microphone_is_told_from_one_that_is_still_opening() {
        assert_eq!(waiting(None).state, "none");
        let opening = waiting(Some("AirPods"));
        assert_eq!(
            (opening.state, opening.name.as_deref()),
            ("connecting", Some("AirPods"))
        );
    }

    #[test]
    fn a_check_that_is_already_over_opens_no_microphone() {
        check(&AtomicBool::new(true), &|_| panic!("nothing to tell"));
    }

    #[test]
    fn only_leaving_the_setup_window_ends_its_lesson() {
        KEY_LESSON.begin();
        left("settings");
        assert!(lesson_claims(false));
        left(ONBOARDING);
        assert!(!lesson_claims(false));
    }
}
