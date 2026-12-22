//! Model-download progress for the windows: the throttled `model-progress`
//! event and the snapshot `model_download_status` returns, so a window opened
//! mid-download can catch up.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::model_fetch::{Precision, SttEngineKind};

/// At most one `model-progress` event per download this often.
pub const EVENT_EVERY: Duration = Duration::from_millis(250);

/// The model name the polish (LLM) download reports.
pub const LLM_MODEL: &str = "local_llm";

/// The `model-progress` event payload.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ProgressEvent {
    /// Which model: an `stt_engine` value, or `"local_llm"`.
    pub model: String,
    pub pct: u8,
    pub bytes: u64,
    pub total: u64,
}

/// What `model_download_status` returns while (or after) a download runs.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct DownloadStatus {
    pub model: String,
    pub pct: u8,
    pub bytes: u64,
    pub total: u64,
    pub done: bool,
}

/// Rate limit for one download's events.
#[derive(Default)]
pub struct Throttle {
    last: Option<Instant>,
}

impl Throttle {
    /// Whether to emit now. The first and the final one always pass.
    pub fn admit(&mut self, now: Instant, last_one: bool) -> bool {
        let due = last_one
            || self
                .last
                .is_none_or(|last| now.saturating_duration_since(last) >= EVENT_EVERY);
        if due {
            self.last = Some(now);
        }
        due
    }
}

/// One speech engine and the optional cleanup model can download at the
/// same time. A status belongs to its own transfer for the entire retry loop.
#[derive(Default)]
pub struct Tracker {
    slots: Mutex<[Option<DownloadStatus>; 2]>,
}

impl Tracker {
    fn lock(&self) -> std::sync::MutexGuard<'_, [Option<DownloadStatus>; 2]> {
        self.slots.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn index(model: &str) -> usize {
        usize::from(model == LLM_MODEL)
    }

    pub fn begin(&self, model: &str) {
        self.lock()[Self::index(model)] = Some(DownloadStatus {
            model: model.to_string(),
            pct: 0,
            bytes: 0,
            total: 0,
            done: false,
        });
    }

    /// Keep the name allocated for the life of the download. This callback
    /// runs on every received block, even between throttled UI updates.
    pub fn update(&self, model: &str, pct: u8, bytes: u64, total: u64) {
        if let Some(status) = self.lock()[Self::index(model)]
            .as_mut()
            .filter(|s| s.model == model && !s.done)
        {
            status.pct = pct;
            status.bytes = bytes;
            status.total = total;
        }
    }

    pub fn finish(&self, model: &str) {
        if let Some(status) = self.lock()[Self::index(model)]
            .as_mut()
            .filter(|s| s.model == model)
        {
            status.pct = 100;
            status.bytes = status.total.max(status.bytes);
            status.done = true;
        }
    }

    pub fn fail(&self, model: &str) {
        let slot = &mut self.lock()[Self::index(model)];
        if slot.as_ref().is_some_and(|s| s.model == model) {
            *slot = None;
        }
    }

    pub fn snapshot(&self) -> Vec<DownloadStatus> {
        self.lock().iter().flatten().cloned().collect()
    }
}

/// The process-wide tracker the download tasks write to.
pub static TRACKER: std::sync::LazyLock<Tracker> = std::sync::LazyLock::new(Tracker::default);

/// The `stt_engine` setting value for an engine.
pub fn model_name(kind: SttEngineKind) -> &'static str {
    match kind {
        SttEngineKind::Native => "native",
        SttEngineKind::Parakeet(Precision::Int8) => "parakeet_int8",
        SttEngineKind::Parakeet(Precision::Int8Dec2026) => "parakeet_int8_202612",
        SttEngineKind::Parakeet(Precision::Fp32) => "parakeet_fp32",
        SttEngineKind::Canary => "canary",
        SttEngineKind::CanaryDec2026 => "canary_202612",
        SttEngineKind::Cloud => "cloud",
    }
}

/// A progress callback for `model_fetch::download_model` that records every
/// update and emits `model-progress` (with `model`) at most every 250 ms.
pub fn reporter(app: tauri::AppHandle, model: &'static str) -> impl Fn(u8, u64, u64) + Send {
    let throttle = Mutex::new(Throttle::default());
    move |pct, bytes, total| {
        use tauri::Emitter;
        TRACKER.update(model, pct, bytes, total);
        let last_one = pct >= 100 || (total > 0 && bytes >= total);
        let due = throttle
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .admit(Instant::now(), last_one);
        if due {
            let _ = app.emit(
                "model-progress",
                ProgressEvent {
                    model: model.to_string(),
                    pct,
                    bytes,
                    total,
                },
            );
        }
    }
}

/// Catch up on both downloads when opening the window mid-transfer.
#[tauri::command]
pub fn model_download_status() -> Vec<DownloadStatus> {
    TRACKER.snapshot()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model_fetch::{Precision, SttEngineKind};
    use std::time::{Duration, Instant};

    #[test]
    fn throttle_lets_through_the_first_one_every_250_ms_and_the_last() {
        let start = Instant::now();
        let mut throttle = Throttle::default();
        assert!(throttle.admit(start, false));
        assert!(!throttle.admit(start + Duration::from_millis(100), false));
        assert!(!throttle.admit(start + Duration::from_millis(249), false));
        assert!(throttle.admit(start + Duration::from_millis(250), false));
        assert!(!throttle.admit(start + Duration::from_millis(300), false));
        // The final one is never held back.
        assert!(throttle.admit(start + Duration::from_millis(301), true));
    }

    #[test]
    fn tracker_reports_the_download_in_flight_then_done() {
        let tracker = Tracker::default();
        assert!(tracker.snapshot().is_empty());
        tracker.begin("parakeet_int8");
        assert_eq!(
            tracker.snapshot(),
            vec![DownloadStatus {
                model: "parakeet_int8".into(),
                pct: 0,
                bytes: 0,
                total: 0,
                done: false
            }]
        );
        tracker.update("parakeet_int8", 40, 400, 1000);
        let mid = tracker.snapshot().pop().unwrap();
        assert_eq!(
            (mid.pct, mid.bytes, mid.total, mid.done),
            (40, 400, 1000, false)
        );
        tracker.finish("parakeet_int8");
        let done = tracker.snapshot().pop().unwrap();
        assert_eq!((done.pct, done.bytes, done.done), (100, 1000, true));
    }

    #[test]
    fn a_failed_download_leaves_nothing_to_catch_up_on() {
        let tracker = Tracker::default();
        tracker.begin("canary");
        tracker.update("canary", 10, 1, 10);
        // Another model's failure does not clear it.
        tracker.fail("local_llm");
        assert_eq!(tracker.snapshot().len(), 1);
        tracker.fail("canary");
        assert!(tracker.snapshot().is_empty());
    }

    #[test]
    fn speech_and_cleanup_keep_independent_progress_and_completion() {
        let tracker = Tracker::default();
        tracker.begin("canary");
        tracker.update("canary", 50, 64, 128);
        tracker.begin(LLM_MODEL);
        tracker.update(LLM_MODEL, 60, 120, 200);
        tracker.finish("canary");
        tracker.update("canary", 50, 64, 128);
        let rows = tracker.snapshot();
        assert_eq!(rows.len(), 2);
        assert!(rows[0].done && rows[0].bytes == 128);
        assert!(!rows[1].done && rows[1].bytes == 120);
        tracker.begin("parakeet_int8");
        tracker.finish("canary");
        tracker.fail("canary");
        tracker.update("canary", 100, 128, 128);
        tracker.fail(LLM_MODEL);
        let rows = tracker.snapshot();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].model, "parakeet_int8");
        assert!(!rows[0].done && rows[0].bytes == 0);
    }

    #[test]
    fn the_event_names_its_model() {
        let json = serde_json::to_value(ProgressEvent {
            model: "parakeet_fp32".into(),
            pct: 5,
            bytes: 50,
            total: 1000,
        })
        .unwrap();
        assert_eq!(
            json,
            serde_json::json!({"model": "parakeet_fp32", "pct": 5, "bytes": 50, "total": 1000})
        );
    }

    #[test]
    fn engine_kinds_are_named_as_in_settings() {
        assert_eq!(
            model_name(SttEngineKind::Parakeet(Precision::Int8)),
            "parakeet_int8"
        );
        assert_eq!(
            model_name(SttEngineKind::Parakeet(Precision::Fp32)),
            "parakeet_fp32"
        );
        assert_eq!(model_name(SttEngineKind::Canary), "canary");
        assert_eq!(model_name(SttEngineKind::CanaryDec2026), "canary_202612");
        assert_eq!(model_name(SttEngineKind::Native), "native");
    }
}
