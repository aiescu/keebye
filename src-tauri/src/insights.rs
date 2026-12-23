//! Dashboard and onboarding reads: `insights_stats`, `system_profile` and
//! `referral_info`. The decisions (bucketing, streaks, wpm, the engine rule,
//! the referral code) live in `keebye_core::insights`; this module reads the
//! history database, the local clock and the hardware.

use keebye_core::insights::{self, DayBucket};
use serde::Serialize;
use tauri::Manager;

/// How many local days `insights_stats().days` covers.
pub const INSIGHT_DAYS: u32 = 182;

const DASHBOARD_ONLY: &str = "Insights are only shown on the dashboard.";
const PROFILE_ONLY: &str = "The system profile is only shown on the dashboard and in onboarding.";

/// Payload of `insights_stats`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct InsightsStats {
    pub words_total: u64,
    pub dictations_total: u64,
    pub wpm: Option<f64>,
    pub streak_current: u32,
    pub streak_longest: u32,
    /// The last [`INSIGHT_DAYS`] local days, oldest first, zero-filled.
    pub days: Vec<DayBucket>,
}

/// The insights over `rows`, with `today` and `day_of` (Unix ms → local day
/// number) supplied by the caller.
pub fn compute_stats(
    rows: &[crate::db::ActivityRow],
    today: i64,
    day_of: impl Fn(i64) -> i64,
) -> InsightsStats {
    // A voice command ("[command] send") is a key press, not dictation.
    let rows: Vec<&crate::db::ActivityRow> = rows
        .iter()
        .filter(|r| {
            !r.text
                .starts_with(keebye_core::voice_command::HISTORY_PREFIX)
        })
        .collect();
    let mut entries = Vec::with_capacity(rows.len());
    let (mut words_total, mut measured_words, mut measured_samples) = (0u64, 0u64, 0u64);
    for row in &rows {
        let words = insights::word_count(row.spoken_word_count, &row.text);
        words_total += words;
        if let (Some(spoken), Some(samples)) = (row.spoken_word_count, row.capture_samples) {
            if spoken > 0 && samples > 0 {
                measured_words += spoken;
                measured_samples += samples;
            }
        }
        entries.push((day_of(row.created_at), words));
    }
    let active: Vec<i64> = entries.iter().map(|&(day, _)| day).collect();
    let (streak_current, streak_longest) = insights::streaks(&active, today);
    InsightsStats {
        words_total,
        dictations_total: rows.len() as u64,
        wpm: insights::wpm(measured_words, measured_samples),
        streak_current,
        streak_longest,
        days: insights::bucket_days(&entries, today, INSIGHT_DAYS),
    }
}

/// The local calendar day of a Unix-millisecond time, as a day number
/// (`keebye_core::insights::days_from_civil`). Falls back to UTC when the
/// system cannot convert.
pub fn local_day(ms: i64) -> i64 {
    let secs = ms.div_euclid(1000);
    local_seconds(secs).unwrap_or(secs).div_euclid(86_400)
}

/// How many seconds local time is ahead of UTC at a Unix time in seconds.
/// Zero when the system cannot convert.
pub fn utc_offset(secs: i64) -> i32 {
    local_seconds(secs)
        .and_then(|local| i32::try_from(local - secs).ok())
        .unwrap_or(0)
}

/// The local date and time as seconds, counted as if it were UTC.
fn local_seconds(secs: i64) -> Option<i64> {
    let ((y, m, d), clock) = local_time(secs)?;
    Some(insights::days_from_civil(y, m, d) * 86_400 + clock)
}

/// The local date and the seconds since midnight on its clock.
#[cfg(unix)]
fn local_time(secs: i64) -> Option<((i32, u32, u32), i64)> {
    use std::os::raw::{c_char, c_int, c_long};
    // `struct tm` as macOS and glibc lay it out.
    #[repr(C)]
    struct Tm {
        tm_sec: c_int,
        tm_min: c_int,
        tm_hour: c_int,
        tm_mday: c_int,
        tm_mon: c_int,
        tm_year: c_int,
        tm_wday: c_int,
        tm_yday: c_int,
        tm_isdst: c_int,
        tm_gmtoff: c_long,
        tm_zone: *const c_char,
    }
    extern "C" {
        fn localtime_r(time: *const i64, result: *mut Tm) -> *mut Tm;
    }
    let mut tm = std::mem::MaybeUninit::<Tm>::zeroed();
    // SAFETY: `time_t` is 64-bit on every target Keebye builds for; both
    // pointers are valid for the call and `localtime_r` is thread-safe.
    let ok = unsafe { !localtime_r(&secs, tm.as_mut_ptr()).is_null() };
    if !ok {
        return None;
    }
    // SAFETY: zero-initialized and filled in by a successful call.
    let tm = unsafe { tm.assume_init() };
    let clock = i64::from(tm.tm_hour * 3600 + tm.tm_min * 60 + tm.tm_sec);
    let date = (tm.tm_year + 1900, (tm.tm_mon + 1) as u32, tm.tm_mday as u32);
    Some((date, clock))
}

#[cfg(windows)]
fn local_time(secs: i64) -> Option<((i32, u32, u32), i64)> {
    use std::os::raw::c_int;
    // `struct tm` as the UCRT lays it out.
    #[repr(C)]
    struct Tm {
        tm_sec: c_int,
        tm_min: c_int,
        tm_hour: c_int,
        tm_mday: c_int,
        tm_mon: c_int,
        tm_year: c_int,
        tm_wday: c_int,
        tm_yday: c_int,
        tm_isdst: c_int,
    }
    extern "C" {
        fn _localtime64_s(result: *mut Tm, time: *const i64) -> c_int;
    }
    let mut tm = std::mem::MaybeUninit::<Tm>::zeroed();
    // SAFETY: both pointers are valid for the call; `_localtime64_s` is the
    // UCRT's thread-safe conversion and returns 0 on success.
    let status = unsafe { _localtime64_s(tm.as_mut_ptr(), &secs) };
    if status != 0 {
        return None;
    }
    // SAFETY: zero-initialized and filled in by a successful call.
    let tm = unsafe { tm.assume_init() };
    let clock = i64::from(tm.tm_hour * 3600 + tm.tm_min * 60 + tm.tm_sec);
    let date = (tm.tm_year + 1900, (tm.tm_mon + 1) as u32, tm.tm_mday as u32);
    Some((date, clock))
}

#[cfg(not(any(unix, windows)))]
fn local_time(_secs: i64) -> Option<((i32, u32, u32), i64)> {
    None
}

fn admit_dashboard(caller: &str) -> Result<(), String> {
    crate::windows::only_from(caller, crate::windows::SETTINGS, DASHBOARD_ONLY)
}

fn admit_profile(caller: &str) -> Result<(), String> {
    crate::windows::only_from(caller, crate::windows::SETTINGS, PROFILE_ONLY)
        .or_else(|_| crate::windows::only_from(caller, crate::windows::ONBOARDING, PROFILE_ONLY))
}

/// Words, dictations, speed, streaks and the last 182 local days, from the
/// local history (which keeps 30 days). All zero when history is unavailable.
#[tauri::command]
pub fn insights_stats(
    app: tauri::AppHandle,
    webview: tauri::Webview,
) -> Result<InsightsStats, String> {
    admit_dashboard(webview.label())?;
    let rows = match app
        .try_state::<crate::app_state::AppState>()
        .and_then(|state| state.history_db())
    {
        Some(db) => db.activity().map_err(|e| format!("{e:#}"))?,
        None => Vec::new(),
    };
    let today = local_day(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0),
    );
    Ok(compute_stats(&rows, today, local_day))
}

/// Payload of `system_profile`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SystemProfile {
    pub chip: String,
    pub memory_gb: u64,
    pub cores: u64,
    pub recommended: RecommendedEngine,
}

/// The engine `system_profile` suggests: an `stt_engine` value.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RecommendedEngine {
    pub engine: String,
    pub label: String,
    pub size_mb: u64,
    pub reason: String,
}

#[cfg(any(target_os = "macos", test))]
fn parse_number(text: &str) -> Option<u64> {
    text.trim().parse().ok()
}

/// Bytes to whole GB (GiB, as macOS reports memory).
#[cfg(any(target_os = "macos", target_os = "windows", test))]
fn gb(bytes: u64) -> u64 {
    (bytes + (1 << 29)) >> 30
}

fn engine_label(engine: &str) -> &'static str {
    match engine {
        "parakeet_fp32" => "Parakeet — Max (FP32)",
        "parakeet_int8_202612" => "Parakeet — December 2026 (Int8)",
        "canary" => "Canary — Multilingual (Int8)",
        "canary_202612" => "Canary — December 2026 (Int8)",
        "native" => "Native (Apple Speech)",
        _ => "Parakeet — Standard (Int8)",
    }
}

/// The download size of `engine`, in decimal MB, matching the progress meter.
fn size_mb(engine: &str) -> u64 {
    crate::model_fetch::SttEngineKind::parse(engine)
        .download_manifest()
        .map(|manifest| {
            let bytes: u64 = manifest.files.iter().map(|file| file.size).sum();
            (bytes + 500_000) / 1_000_000
        })
        .unwrap_or(0)
}

fn recommended(pick: insights::Recommendation) -> RecommendedEngine {
    RecommendedEngine {
        engine: pick.engine.to_string(),
        label: engine_label(pick.engine).to_string(),
        size_mb: size_mb(pick.engine),
        reason: pick.reason.to_string(),
    }
}

/// `sysctl -n <name>`, with a fixed path and fixed arguments.
#[cfg(target_os = "macos")]
fn sysctl(name: &str) -> Option<String> {
    let out = std::process::Command::new("/usr/sbin/sysctl")
        .args(["-n", name])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8(out.stdout).ok()?;
    let text = text.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// Only hardware is constant. A changed language or use case must affect
/// the next suggestion without restarting the desktop client.
fn hardware() -> (String, u64, u64) {
    #[cfg(target_os = "macos")]
    let (chip, memory_gb, cores) = (
        sysctl("machdep.cpu.brand_string")
            .or_else(|| sysctl("hw.model"))
            .unwrap_or_else(|| "Unknown".to_string()),
        sysctl("hw.memsize")
            .and_then(|text| parse_number(&text))
            .map(gb)
            .unwrap_or(0),
        sysctl("hw.ncpu")
            .and_then(|text| parse_number(&text))
            .unwrap_or(0),
    );
    #[cfg(not(target_os = "macos"))]
    let (chip, memory_gb, cores) = (
        "Unknown".to_string(),
        installed_memory_gb(),
        std::thread::available_parallelism()
            .map(|n| n.get() as u64)
            .unwrap_or(0),
    );
    (chip, memory_gb, cores)
}

#[cfg(target_os = "windows")]
fn installed_memory_gb() -> u64 {
    use windows::Win32::System::SystemInformation::GlobalMemoryStatusEx;
    use windows::Win32::System::SystemInformation::MEMORYSTATUSEX;
    let mut status = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: status is writable, initialized and has the required structure size.
    if unsafe { GlobalMemoryStatusEx(&mut status) }.is_ok() {
        gb(status.ullTotalPhys)
    } else {
        0
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn installed_memory_gb() -> u64 {
    0
}

fn read_profile(pick: insights::Recommendation) -> SystemProfile {
    static HARDWARE: std::sync::OnceLock<(String, u64, u64)> = std::sync::OnceLock::new();
    let (chip, memory_gb, cores) = HARDWARE.get_or_init(hardware);
    SystemProfile {
        recommended: recommended(pick),
        chip: chip.clone(),
        memory_gb: *memory_gb,
        cores: *cores,
    }
}

/// Hardware details and a separate, preference-based speech model suggestion.
#[tauri::command]
pub async fn system_profile(
    webview: tauri::Webview,
    state: tauri::State<'_, crate::app_state::AppState>,
) -> Result<SystemProfile, String> {
    admit_profile(webview.label())?;
    let pick = state.speech_suggestion();
    tauri::async_runtime::spawn_blocking(move || read_profile(pick))
        .await
        .map_err(|e| e.to_string())
}

/// Payload of `referral_info`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ReferralInfo {
    pub link: String,
    pub invited: u32,
    pub poc: bool,
}

fn referral_for(account_key: &str) -> ReferralInfo {
    ReferralInfo {
        link: format!(
            "https://keebye.com/ref/{}",
            insights::referral_code(account_key)
        ),
        invited: 0,
        poc: true,
    }
}

/// The signed-in account's referral link.
///
/// Proof of concept: there is no backend endpoint yet. The code is derived
/// locally (8 digits, a salted hash of the account id, never the id itself),
/// nothing is registered with the server, and `invited` is always 0.
#[tauri::command]
pub fn referral_info(
    app: tauri::AppHandle,
    webview: tauri::Webview,
) -> Result<ReferralInfo, String> {
    admit_dashboard(webview.label())?;
    let key = app
        .try_state::<crate::auth::AuthState>()
        .and_then(|auth| auth.account_key())
        .ok_or_else(|| "Sign in to get your referral link.".to_string())?;
    Ok(referral_for(&key))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::ActivityRow;
    use keebye_core::insights::days_from_civil;

    fn row(created_at: i64, text: &str, measured: Option<(u64, u64)>) -> ActivityRow {
        ActivityRow {
            created_at,
            text: text.to_string(),
            spoken_word_count: measured.map(|m| m.0),
            capture_samples: measured.map(|m| m.1),
        }
    }

    #[test]
    fn voice_commands_are_not_counted_as_dictation() {
        let today = days_from_civil(2026, 11, 25);
        let rows = [
            row(today, "one two three", None),
            row(today, "[command] send", None),
        ];
        let stats = compute_stats(&rows, today, |ms| ms);
        assert_eq!(stats.dictations_total, 1);
        assert_eq!(stats.words_total, 3);
    }

    #[test]
    fn stats_sum_every_row_and_time_only_measured_speech() {
        let today = days_from_civil(2026, 11, 25);
        // `created_at` stands for the day number here; the day function is injected.
        let rows = [
            row(today, "one two three", Some((4, 960_000))),
            row(today - 1, "a b", None),
            row(today - 1, "c", Some((2, 0))),
            row(today - 3, "x y z", Some((2, 960_000))),
        ];
        let stats = compute_stats(&rows, today, |ms| ms);
        assert_eq!(stats.words_total, 4 + 2 + 2 + 2);
        assert_eq!(stats.dictations_total, 4);
        assert_eq!(stats.wpm, Some(3.0), "6 words over two measured minutes");
        assert_eq!((stats.streak_current, stats.streak_longest), (2, 2));
        assert_eq!(stats.days.len(), 182);
        assert_eq!(stats.days[181].date, "2026-11-25");
        assert_eq!((stats.days[180].words, stats.days[180].dictations), (4, 2));
    }

    #[test]
    fn empty_history_is_all_zero() {
        let stats = compute_stats(&[], 20_000, |ms| ms);
        assert_eq!((stats.words_total, stats.dictations_total), (0, 0));
        assert_eq!(stats.wpm, None);
        assert_eq!((stats.streak_current, stats.streak_longest), (0, 0));
        assert_eq!(stats.days.len(), 182);
        assert!(stats.days.iter().all(|d| d.words == 0 && d.dictations == 0));
        let json = serde_json::to_value(&stats).unwrap();
        for key in [
            "words_total",
            "dictations_total",
            "wpm",
            "streak_current",
            "streak_longest",
            "days",
        ] {
            assert!(json.get(key).is_some(), "{key}");
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn local_day_agrees_with_the_system_clock() {
        for secs in [
            0i64,
            1_700_000_000,
            1_711_846_800,
            1_762_000_000,
            1_790_000_000,
        ] {
            let out = std::process::Command::new("date")
                .args(["-r", &secs.to_string(), "+%Y-%m-%d"])
                .output()
                .unwrap();
            let expected = String::from_utf8(out.stdout).unwrap();
            assert_eq!(
                keebye_core::insights::format_day(local_day(secs * 1000)),
                expected.trim(),
                "{secs}"
            );
            let out = std::process::Command::new("date")
                .args(["-r", &secs.to_string(), "+%z"])
                .output()
                .unwrap();
            // "+0230" is two and a half hours.
            let zone: i32 = String::from_utf8(out.stdout)
                .unwrap()
                .trim()
                .parse()
                .unwrap();
            assert_eq!(
                utc_offset(secs),
                zone / 100 * 3600 + zone % 100 * 60,
                "{secs}"
            );
        }
    }

    #[test]
    fn sysctl_numbers_and_memory_in_gb() {
        assert_eq!(parse_number("17179869184\n"), Some(17_179_869_184));
        assert_eq!(parse_number(" 10 "), Some(10));
        assert_eq!(parse_number("n/a"), None);
        assert_eq!(gb(17_179_869_184), 16);
        assert_eq!(gb(25_769_803_776), 24);
        assert_eq!(gb(0), 0);
    }

    #[test]
    fn recommendation_names_a_supported_engine_with_its_size() {
        let int8 = recommended(insights::recommend_engine(&[], &[]));
        assert_eq!(int8.engine, "parakeet_int8");
        assert_eq!(int8.label, "Parakeet — Standard (Int8)");
        assert_eq!(int8.size_mb, 671);
        assert_eq!(size_mb("parakeet_int8_202612"), 660);
        assert_eq!(size_mb("canary_202612"), 1_050);
        assert_eq!(
            engine_label("canary_202612"),
            "Canary — December 2026 (Int8)"
        );
        assert!(!int8.reason.is_empty());
        let dec = recommended(insights::recommend_engine(&["ro-RO".into()], &[]));
        assert_eq!(dec.engine, "parakeet_int8_202612");
        assert_eq!(dec.size_mb, 660);
        assert!(dec.label.contains("December"));
        assert!(size_mb("parakeet_fp32") > 2_000);
        for engine in [int8.engine, dec.engine] {
            assert!(crate::model_fetch::SttEngineKind::parse(&engine)
                .download_manifest()
                .is_some());
        }
    }

    #[test]
    fn referral_link_is_derived_from_the_account_and_never_shows_it() {
        let info = referral_for("user-123");
        assert_eq!(info.link, "https://keebye.com/ref/21546574");
        assert_eq!(info.invited, 0);
        assert!(info.poc);
        assert!(!info.link.contains("user-123"));
    }

    #[test]
    fn insights_and_referral_answer_only_the_dashboard() {
        assert_eq!(admit_dashboard("settings"), Ok(()));
        for caller in ["onboarding", "pill", "history", "login", ""] {
            assert!(admit_dashboard(caller).is_err(), "{caller:?}");
        }
    }

    #[test]
    fn system_profile_answers_the_dashboard_and_onboarding() {
        assert_eq!(admit_profile("settings"), Ok(()));
        assert_eq!(admit_profile("onboarding"), Ok(()));
        for caller in ["pill", "history", "login", ""] {
            assert!(admit_profile(caller).is_err(), "{caller:?}");
        }
    }
}
