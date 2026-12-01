//! Dashboard numbers and small derived values: day bucketing, streaks, words
//! per minute, the referral code and the model recommendation. Pure: the shell
//! turns timestamps into local day numbers and reads the hardware.

use serde::Serialize;

/// Days since 1970-01-01 for a proleptic Gregorian date (H. Hinnant's
/// `days_from_civil`).
pub fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = i64::from(y) - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(m);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The date of a day number from [`days_from_civil`].
pub fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y as i32, m, d)
}

/// `YYYY-MM-DD` for a day number.
pub fn format_day(day: i64) -> String {
    let (y, m, d) = civil_from_days(day);
    format!("{y:04}-{m:02}-{d:02}")
}

/// One day of the dashboard's activity grid.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DayBucket {
    /// Local date, `YYYY-MM-DD`.
    pub date: String,
    pub words: u64,
    pub dictations: u64,
}

/// The `span` days ending with `today`, oldest first, with zeros where nothing
/// was dictated. `entries` are `(local day number, words)`, one per dictation;
/// days outside the window are left out.
pub fn bucket_days(entries: &[(i64, u64)], today: i64, span: u32) -> Vec<DayBucket> {
    let first = today - i64::from(span) + 1;
    let mut days: Vec<DayBucket> = (first..=today)
        .map(|day| DayBucket {
            date: format_day(day),
            words: 0,
            dictations: 0,
        })
        .collect();
    for &(day, words) in entries {
        if (first..=today).contains(&day) {
            let bucket = &mut days[(day - first) as usize];
            bucket.words += words;
            bucket.dictations += 1;
        }
    }
    days
}

/// `(current, longest)` runs of consecutive days with a dictation. The
/// current run ends today, or yesterday when nothing has been dictated yet
/// today (the streak is still alive until the day is over).
pub fn streaks(active_days: &[i64], today: i64) -> (u32, u32) {
    let mut days = active_days.to_vec();
    days.sort_unstable();
    days.dedup();
    let mut longest = 0u32;
    let mut run = 0u32;
    let mut previous: Option<i64> = None;
    for &day in &days {
        run = if previous == Some(day - 1) {
            run + 1
        } else {
            1
        };
        longest = longest.max(run);
        previous = Some(day);
    }
    let end = if days.binary_search(&today).is_ok() {
        today
    } else {
        today - 1
    };
    let mut current = 0u32;
    while days.binary_search(&(end - i64::from(current))).is_ok() {
        current += 1;
    }
    (current, longest)
}

/// Words per minute over measured speech: `samples` of 16 kHz capture.
/// `None` until something was both heard and counted.
pub fn wpm(words: u64, samples: u64) -> Option<f64> {
    (words > 0 && samples > 0).then(|| 960_000.0 * words as f64 / samples as f64)
}

/// The words a dictation counts for: the measured spoken count when the
/// row has one, else the words of its text.
pub fn word_count(spoken: Option<u64>, text: &str) -> u64 {
    spoken.unwrap_or_else(|| text.split_whitespace().count() as u64)
}

/// An 8-digit referral code derived from an account key. FNV-1a (64-bit) is
/// spelled out here so the code never changes with the Rust release, and the
/// key is salted so the code is not a hash anyone else computes from the id.
pub fn referral_code(account_key: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in b"keebye-referral:".iter().chain(account_key.as_bytes()) {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{:08}", hash % 100_000_000)
}

/// The engine the hardware suggests, and why.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Recommendation {
    /// An `stt_engine` setting value.
    pub engine: &'static str,
    pub reason: &'static str,
}

/// Memory, in GB, from which full precision is suggested on Apple silicon.
pub const FULL_PRECISION_MIN_GB: u64 = 32;

/// Pick between the two engines every account can use. Full precision
/// (~2.5 GB, slower) only on Apple silicon with plenty of memory; the compact
/// int8 model everywhere else. Canary is Pro-only and chosen for languages,
/// not hardware, so it is never suggested here.
pub fn recommend_engine(memory_gb: u64, apple_silicon: bool) -> Recommendation {
    if apple_silicon && memory_gb >= FULL_PRECISION_MIN_GB {
        Recommendation {
            engine: "parakeet_fp32",
            reason: "Your Mac has plenty of memory, so the full-precision model fits with room to spare.",
        }
    } else if !apple_silicon {
        Recommendation {
            engine: "parakeet_int8",
            reason: "On an Intel Mac the compact model keeps dictation fast.",
        }
    } else if memory_gb < 16 {
        Recommendation {
            engine: "parakeet_int8",
            reason: "The compact model is fast and leaves memory free for your other apps.",
        }
    } else {
        Recommendation {
            engine: "parakeet_int8",
            reason: "The compact model is fast and accurate; it is all most Macs need.",
        }
    }
}

/// Whether a `machdep.cpu.brand_string` names an Apple silicon chip.
pub fn is_apple_silicon(chip: &str) -> bool {
    chip.trim_start().starts_with("Apple ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_days_roundtrip_and_known_dates() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(format_day(days_from_civil(2024, 2, 29)), "2024-02-29");
        for day in [-1000, 0, 59, 60, 19_000, 20_000, 30_000] {
            let (y, m, d) = civil_from_days(day);
            assert_eq!(days_from_civil(y, m, d), day);
        }
    }

    #[test]
    fn buckets_cover_the_span_oldest_first_zero_filled() {
        let today = days_from_civil(2026, 11, 25);
        let entries = [
            (today, 10),
            (today, 5),
            (today - 2, 7),
            (today - 400, 99),
            (today + 1, 3),
        ];
        let days = bucket_days(&entries, today, 182);
        assert_eq!(days.len(), 182);
        assert_eq!(days[0].date, format_day(today - 181));
        assert_eq!(days[181].date, "2026-11-25");
        assert_eq!((days[181].words, days[181].dictations), (15, 2));
        assert_eq!((days[179].words, days[179].dictations), (7, 1));
        assert_eq!((days[180].words, days[180].dictations), (0, 0));
        let total: u64 = days.iter().map(|d| d.words).sum();
        assert_eq!(total, 22, "outside the window is left out");
    }

    #[test]
    fn current_streak_runs_to_today_or_yesterday() {
        let today = 1000;
        assert_eq!(streaks(&[], today), (0, 0));
        assert_eq!(streaks(&[today, today - 1, today - 2], today), (3, 3));
        // Nothing yet today: yesterday's run is still alive.
        assert_eq!(streaks(&[today - 1, today - 2], today), (2, 2));
        // A gap of a whole day ends it.
        assert_eq!(streaks(&[today - 2, today - 3], today), (0, 2));
        // Longest is anywhere; duplicates and order do not matter.
        assert_eq!(
            streaks(&[today, 10, 11, 12, 13, 11, today - 1], today),
            (2, 4)
        );
    }

    #[test]
    fn wpm_needs_measured_speech() {
        assert_eq!(wpm(0, 0), None);
        assert_eq!(wpm(10, 0), None);
        assert_eq!(wpm(0, 16_000), None);
        // 120 words in 60 s of 16 kHz audio.
        assert_eq!(wpm(120, 960_000), Some(120.0));
    }

    #[test]
    fn word_count_prefers_the_measured_count() {
        assert_eq!(word_count(Some(4), "one two"), 4);
        assert_eq!(word_count(None, "  one two\nthree "), 3);
        assert_eq!(word_count(None, ""), 0);
    }

    #[test]
    fn referral_code_is_eight_stable_digits_that_hide_the_key() {
        let code = referral_code("user-123");
        assert_eq!(code.len(), 8);
        assert!(code.bytes().all(|b| b.is_ascii_digit()));
        assert_eq!(code, referral_code("user-123"));
        assert_ne!(code, referral_code("user-124"));
        assert!(!code.contains("123"));
        // Pinned: the code must not change between releases.
        assert_eq!(referral_code("user-123"), "21546574");
    }

    #[test]
    fn recommendation_follows_memory_and_chip() {
        assert_eq!(recommend_engine(64, true).engine, "parakeet_fp32");
        assert_eq!(recommend_engine(32, true).engine, "parakeet_fp32");
        assert_eq!(recommend_engine(24, true).engine, "parakeet_int8");
        assert_eq!(recommend_engine(8, true).engine, "parakeet_int8");
        assert_eq!(recommend_engine(64, false).engine, "parakeet_int8");
        assert_eq!(recommend_engine(0, false).engine, "parakeet_int8");
        for (gb, apple) in [(64, true), (16, true), (8, true), (64, false)] {
            assert!(!recommend_engine(gb, apple).reason.is_empty());
        }
    }

    #[test]
    fn apple_silicon_is_read_from_the_chip_name() {
        assert!(is_apple_silicon("Apple M3 Pro"));
        assert!(is_apple_silicon("Apple M1"));
        assert!(!is_apple_silicon(
            "Intel(R) Core(TM) i9-9980HK CPU @ 2.40GHz"
        ));
        assert!(!is_apple_silicon(""));
    }
}
