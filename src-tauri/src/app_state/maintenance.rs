//! Explicit speech model checks share the downloader's exclusive slot. File
//! I/O and engine teardown run off the UI thread, outside the status lock.
use super::{model_status_for, ModelStatusPayload};
use keebye_core::admission::{Admission, SettingsReservation};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub(super) static FILES: Mutex<SpeechFiles> = Mutex::new(SpeechFiles {
    active: None,
    checked: Vec::new(),
});

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Operation {
    Download,
    Verify,
}

#[derive(Default)]
pub(super) struct SpeechFiles {
    active: Option<(Operation, PathBuf)>,
    // At most one entry per local export. A successful recheck also
    // covers read-only directories where an old marker cannot be removed.
    checked: Vec<(PathBuf, bool)>,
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
        files.checked.retain(|(d, _)| d != &dir);
        if !good {
            files.checked.push((dir.clone(), false));
        }
        drop(files);

        // Only touch an empty directory never followed as a file. The
        // installed files and partial downloads are left untouched.
        let marker = dir.join(RECHECK);
        if good {
            // Normally leave no positive cache. Another running copy may
            // flag this model later. Override only a marker we could not clear.
            if std::fs::remove_dir(&marker).is_err() && marker.exists() {
                let mut files = self.0.lock().unwrap_or_else(|p| p.into_inner());
                files.checked.push((dir, true));
            }
        } else if std::fs::create_dir(&marker).is_err() && !marker.exists() {
            eprintln!("keebye: could not preserve a failed speech file check across restarts");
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

const RECHECK: &str = ".keebye-recheck-required";

impl SpeechFiles {
    fn verdict(&self, dir: &Path) -> Option<bool> {
        self.checked
            .iter()
            .find(|(d, _)| d == dir)
            .map(|(_, good)| *good)
    }
}

/// A failed check must still block loading after restarting the app. A
/// marker requests verification, never an automatic network operation.
pub(super) fn status(
    files: &Mutex<SpeechFiles>,
    model: &'static str,
    dir: &Path,
    present: bool,
) -> ModelStatusPayload {
    let flagged = dir.join(RECHECK).try_exists().unwrap_or(true);
    let slot = files.lock().unwrap_or_else(|p| p.into_inner());
    let downloading = matches!(&slot.active, Some((Operation::Download, path)) if path == dir);
    if !slot.verdict(dir).unwrap_or(!flagged) {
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

/// Called off the UI thread on warm-up. Another install may have repaired
/// the files since the last run. Untouched models never incur this hash.
pub(super) fn recheck_on_warmup(
    files: &Mutex<SpeechFiles>,
    dir: &Path,
    verify: impl FnOnce() -> Option<bool>,
) -> bool {
    if !dir.join(RECHECK).try_exists().unwrap_or(true) {
        return false;
    }
    let Ok(Some(guard)) = claim(files, Operation::Verify, dir.to_owned()) else {
        return false;
    };
    if files
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .verdict(dir)
        .is_some()
    {
        return false;
    }
    if let Some(good) = verify() {
        guard.verified(good);
        return good;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use Operation::{Download, Verify};

    fn scratch_model() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("keebye-check-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        dir
    }

    #[test]
    fn offline_damage_survives_restart_until_a_complete_local_recheck() {
        let dir = scratch_model();
        let launch = || Mutex::new(SpeechFiles::default());
        let first = launch();
        assert!(!recheck_on_warmup(&first, &dir, || panic!("healthy model")));
        let guard = claim(&first, Verify, dir.clone()).unwrap().unwrap();
        guard.verified(false);
        drop(guard);
        assert!(dir.join(RECHECK).exists());
        drop(first);

        let second = launch();
        assert_eq!(status(&second, "model", &dir, true).reason, Some("damaged"));
        assert!(!recheck_on_warmup(&second, &dir, || None));
        let repair = claim(&second, Download, dir.clone()).unwrap().unwrap();
        assert!(!recheck_on_warmup(&second, &dir, || panic!("busy")));
        drop(repair);
        assert!(!recheck_on_warmup(&second, &dir, || Some(false)));
        assert!(!recheck_on_warmup(&second, &dir, || panic!(
            "already checked"
        )));
        assert_eq!(status(&second, "model", &dir, true).reason, Some("damaged"));
        drop(second);

        let third = launch();
        assert!(recheck_on_warmup(&third, &dir, || Some(true)));
        assert!(!dir.join(RECHECK).exists());
        assert_eq!(status(&third, "model", &dir, true).status, "ready");
        assert_eq!(status(&launch(), "model", &dir, true).status, "ready");
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn offline_check_notices_new_damage_after_a_second_client_checks_the_same_model() {
        let dir = scratch_model();
        let first = Mutex::new(SpeechFiles::default());
        let second = Mutex::new(SpeechFiles::default());
        let check = |files, intact| {
            let guard = claim(files, Verify, dir.clone()).unwrap().unwrap();
            guard.verified(intact);
        };
        check(&first, true);
        check(&second, false);
        assert_eq!(status(&first, "model", &dir, true).reason, Some("damaged"));
        assert!(recheck_on_warmup(&first, &dir, || Some(true)));
        check(&second, false);
        assert_eq!(status(&first, "model", &dir, true).reason, Some("damaged"));
        check(&second, true);
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn offline_check_excludes_a_new_press_and_releases_after_success_or_damage() {
        use keebye_core::hotkey::Cmd;
        let admission = Admission::default();
        assert!(reserve_verification(&admission).is_err());
        admission.release();
        for intact in [true, false] {
            let files = Mutex::new(SpeechFiles::default());
            let dir = scratch_model();
            let check = reserve_verification(&admission).unwrap();
            let guard = claim(&files, Verify, dir.clone()).unwrap().unwrap();
            assert!(!admission.admit(Cmd::StartRecording));
            assert!(admission.reserve_settings().is_none());
            guard.verified(intact);
            assert!(!admission.admit(Cmd::StartRecording));
            drop(guard);
            assert_eq!(
                status(&files, "model", &dir, true).status == "ready",
                intact
            );
            drop(check);
            assert!(admission.admit(Cmd::StartRecording));
            assert!(reserve_verification(&admission).is_err());
            assert!(admission.finished(Cmd::StartRecording, true));
            if !intact {
                std::fs::remove_dir(dir.join(RECHECK)).unwrap();
            }
            std::fs::remove_dir(dir).unwrap();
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
        let status = |dir: &Path| status(&files, "model", dir, false);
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
        let dir = scratch_model();
        let other = dir.join("other");
        let status = |d: &Path| status(&files, "model", d, true);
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
        std::fs::remove_dir(dir).unwrap();
    }
}
