//! Explicit speech model checks share the downloader's exclusive slot. File
//! I/O and engine teardown run off the UI thread, outside the status lock.
use super::{model_status_for, ModelStatusPayload};
use keebye_core::admission::{Admission, SettingsReservation};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub(super) static FILES: Mutex<SpeechFiles> = Mutex::new(SpeechFiles {
    active: None,
    damaged: Vec::new(),
});

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Operation {
    Download,
    Verify,
}

#[derive(Default)]
pub(super) struct SpeechFiles {
    active: Option<(Operation, PathBuf)>,
    // At most one entry per local export. Never persist a stale verdict
    // about files another install may have replaced between app launches.
    damaged: Vec<PathBuf>,
}

pub(super) struct Guard<'a>(&'a Mutex<SpeechFiles>);

impl Guard<'_> {
    /// Record a completed checksum pass. I/O errors, cancellation and
    /// failed repairs leave the previous result intact.
    pub(super) fn verified(&self, good: bool) {
        let mut files = self.0.lock().unwrap_or_else(|p| p.into_inner());
        let Some((_, dir)) = files.active.clone() else {
            return;
        };
        files.damaged.retain(|d| d != &dir);
        if !good {
            files.damaged.push(dir);
        }
    }
}

impl Drop for Guard<'_> {
    fn drop(&mut self) {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).active = None;
    }
}

/// Pin the selected speech settings and exclude new recordings until any
/// suspect resident model has been evicted. Settings changes during initial
/// loading are allowed for onboarding, but a disk check requires idle.
pub(super) fn reserve_verification(
    admission: &Admission,
) -> Result<SettingsReservation<'_>, &'static str> {
    admission
        .reserve_settings()
        .filter(|_| admission.cycle_idle())
        .ok_or("Finish dictating before checking model files.")
}

pub(super) fn claim(
    files: &Mutex<SpeechFiles>,
    operation: Operation,
    dir: PathBuf,
) -> Result<Option<Guard<'_>>, &'static str> {
    let mut slot = files.lock().unwrap_or_else(|p| p.into_inner());
    match &slot.active {
        Some((Operation::Download, current))
            if operation == Operation::Download && *current == dir =>
        {
            Ok(None)
        }
        Some(_) => {
            Err("A speech model is being checked or downloaded. Try again when it finishes.")
        }
        None => {
            slot.active = Some((operation, dir));
            Ok(Some(Guard(files)))
        }
    }
}

pub(super) const DAMAGED: &str = "Repair your speech model in Settings → Speech.";

impl SpeechFiles {
    pub(super) fn status(
        &self,
        model: &'static str,
        dir: &Path,
        present: bool,
    ) -> ModelStatusPayload {
        let downloading = matches!(&self.active, Some((Operation::Download, path)) if path == dir);
        if self.damaged.iter().any(|d| d == dir) {
            if downloading {
                return ModelStatusPayload::downloading(model);
            }
            return ModelStatusPayload {
                reason: Some("damaged"),
                ..ModelStatusPayload::error(model, DAMAGED)
            };
        }
        model_status_for(model, present, downloading)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Operation::{Download, Verify};

    #[test]
    fn offline_check_excludes_a_new_press_and_releases_after_success_or_damage() {
        use keebye_core::hotkey::Cmd;
        let admission = Admission::default();
        assert!(reserve_verification(&admission).is_err());
        admission.release();
        for intact in [true, false] {
            let files = Mutex::new(SpeechFiles::default());
            let dir = PathBuf::from("parakeet-v3");
            let check = reserve_verification(&admission).unwrap();
            let guard = claim(&files, Verify, dir.clone()).unwrap().unwrap();
            assert!(!admission.admit(Cmd::StartRecording));
            assert!(admission.reserve_settings().is_none());
            guard.verified(intact);
            assert!(!admission.admit(Cmd::StartRecording));
            drop(guard);
            assert_eq!(
                files.lock().unwrap().status("model", &dir, true).status == "ready",
                intact
            );
            drop(check);
            assert!(admission.admit(Cmd::StartRecording));
            assert!(reserve_verification(&admission).is_err());
            assert!(admission.finished(Cmd::StartRecording, true));
        }
    }

    #[test]
    fn download_slot_preserves_inflight_destination_and_releases_for_explicit_retry() {
        let files = Mutex::new(SpeechFiles::default());
        let first = PathBuf::from("parakeet-v3");
        let second = PathBuf::from("canary-v2");
        let guard = claim(&files, Download, first.clone()).unwrap().unwrap();
        assert!(claim(&files, Download, first.clone()).unwrap().is_none());
        assert!(claim(&files, Download, second.clone()).is_err());
        assert!(claim(&files, Verify, first.clone()).is_err());
        let status = |dir: &Path| files.lock().unwrap().status("model", dir, false);
        assert_eq!(status(&first).status, "downloading");
        assert_eq!(status(&second).reason, Some("missing"));
        drop(guard);
        assert_eq!(status(&first).reason, Some("missing"));
        let retry = claim(&files, Download, second.clone()).unwrap().unwrap();
        assert_eq!(status(&second).status, "downloading");
        drop(retry);
        assert_eq!(status(&second).reason, Some("missing"));
    }

    #[test]
    fn checking_never_looks_like_a_download_and_failed_repair_stays_retryable() {
        let files = Mutex::new(SpeechFiles::default());
        let dir = PathBuf::from("canary-v2");
        let other = PathBuf::from("canary-v2-2026-12");
        let status = |d: &Path| files.lock().unwrap().status("model", d, true);
        let check = claim(&files, Verify, dir.clone()).unwrap().unwrap();
        assert_eq!(status(&dir).status, "ready");
        assert!(claim(&files, Verify, dir.clone()).is_err());
        assert!(claim(&files, Download, dir.clone()).is_err());
        assert!(claim(&files, Download, other.clone()).is_err());
        check.verified(false);
        drop(check);
        assert_eq!(status(&dir).reason, Some("damaged"));
        assert_eq!(status(&other).status, "ready");

        let repair = claim(&files, Download, dir.clone()).unwrap().unwrap();
        assert_eq!(status(&dir).status, "downloading");
        drop(repair);
        assert_eq!(status(&dir).reason, Some("damaged"));
        let unrelated = claim(&files, Download, other).unwrap().unwrap();
        unrelated.verified(true);
        drop(unrelated);
        assert_eq!(status(&dir).reason, Some("damaged"));

        let retry = claim(&files, Download, dir.clone()).unwrap().unwrap();
        retry.verified(true);
        drop(retry);
        assert_eq!(status(&dir).status, "ready");
    }
}
