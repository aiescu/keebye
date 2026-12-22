//! One resident downloadable recognizer. Preparing it must not block opening
//! the microphone. The same lock covers loading, inference and destruction so
//! that quitting cannot race ONNX Runtime's process-wide teardown.

use super::{
    capabilities, maintenance, model_dir_for_kind, model_status_for_kind, speech_engine, stt,
    AppState, Manager, ModelStatusPayload, SttEngine, SttEngineKind, MISSING_SPEECH_MODEL,
};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};

type Engine = Box<dyn SttEngine>;

#[derive(Default)]
pub(super) struct LocalModels {
    slot: Mutex<Option<(SttEngineKind, Engine)>>,
    // Published after the file check so the recorder never waits behind the
    // slot during model initialization or inference. No I/O under this lock.
    available: Mutex<Option<SttEngineKind>>,
    queued: AtomicBool,
    closing: AtomicBool,
}

impl LocalModels {
    fn publish_available(&self, kind: Option<SttEngineKind>) {
        *self.available.lock().unwrap_or_else(|e| e.into_inner()) = kind;
    }

    pub(super) fn check_before_recording(
        &self,
        kind: SttEngineKind,
        files: impl FnOnce(SttEngineKind) -> ModelStatusPayload,
    ) -> Result<(), &'static str> {
        if matches!(kind, SttEngineKind::Native | SttEngineKind::Cloud) {
            return Ok(());
        }
        if self.closing.load(Ordering::Acquire) {
            return Err("Keebye is closing.");
        }
        let available = || *self.available.lock().unwrap_or_else(|e| e.into_inner()) == Some(kind);
        if available() {
            return Ok(());
        }
        // A download can finish before its completion event or warmup runs.
        // Never cache a miss. The next press can use newly installed weights.
        let status = files(kind);
        if status.status == "ready" || available() {
            Ok(())
        } else if status.reason == Some("damaged") {
            Err(maintenance::DAMAGED)
        } else if status.status == "downloading" {
            Err("Your speech model is downloading. Check progress in Settings → Speech.")
        } else {
            Err(MISSING_SPEECH_MODEL)
        }
    }

    // Look up the live selection *after* obtaining the slot. Neither a stale
    // notification nor a queued refresh may reload a previous selection.
    fn access<T>(
        &self,
        desired: impl FnOnce() -> Option<SttEngineKind>,
        load: impl FnOnce(SttEngineKind) -> Option<Engine>,
        run: impl FnOnce(SttEngineKind, &mut dyn SttEngine) -> T,
    ) -> Option<T> {
        let mut slot = self.slot.lock().unwrap_or_else(|e| e.into_inner());
        if self.closing.load(Ordering::Acquire) {
            return None;
        }
        let wanted = desired();
        if slot.as_ref().map(|(kind, _)| *kind) != wanted {
            // In particular, do not overlap an FP32 model and its replacement.
            self.publish_available(None);
            *slot = None;
            let kind = wanted?;
            *slot = load(kind).map(|engine| (kind, engine));
            self.publish_available(slot.as_ref().map(|(kind, _)| *kind));
        }
        let (kind, engine) = slot.as_mut()?;
        if self.closing.load(Ordering::Acquire) {
            return None;
        }
        Some(run(*kind, engine.as_mut()))
    }

    pub(super) fn discard(&self, kind: SttEngineKind) {
        let mut slot = self.slot.lock().unwrap_or_else(|e| e.into_inner());
        if slot.as_ref().is_some_and(|(loaded, _)| *loaded == kind) {
            self.publish_available(None);
            *slot = None;
        }
    }

    pub(super) fn close(&self) {
        self.closing.store(true, Ordering::Release);
        *self.slot.lock().unwrap_or_else(|e| e.into_inner()) = None;
        self.publish_available(None);
    }
}

impl AppState {
    fn wanted_model(&self) -> Option<SttEngineKind> {
        if !self.auth_ok.load(Ordering::Acquire) || !self.dictation_enabled() {
            return None;
        }
        let caps = capabilities(&self.app);
        let settings = self.settings.lock().unwrap_or_else(|p| p.into_inner());
        match speech_engine(&settings, caps).ok()? {
            SttEngineKind::Native | SttEngineKind::Cloud => None,
            local => Some(local),
        }
    }

    fn load_model(&self, kind: SttEngineKind) -> Option<Engine> {
        let dir = model_dir_for_kind(kind)?;
        if model_status_for_kind(kind).status != "ready" {
            return None;
        }
        self.models.publish_available(Some(kind));
        let settings = Arc::clone(&self.settings);
        let loaded = match kind {
            SttEngineKind::Parakeet(precision) => {
                stt::default_engine_with_settings(&dir, precision, settings)
            }
            SttEngineKind::Canary | SttEngineKind::CanaryDec2026 => {
                stt::canary::CanaryOrt::load(&dir, settings)
                    .map(|engine| Box::new(engine) as Engine)
            }
            SttEngineKind::Native | SttEngineKind::Cloud => return None,
        };
        loaded
            .map_err(|e| eprintln!("keebye: local speech load failed, will retry on use: {e:#}"))
            .ok()
    }

    pub(super) fn with_model<T>(
        &self,
        run: impl FnOnce(SttEngineKind, &mut dyn SttEngine) -> T,
    ) -> Option<T> {
        self.models
            .access(|| self.wanted_model(), |kind| self.load_model(kind), run)
    }

    /// Coalesce changes while loading. A change that arrives during a load
    /// leaves at most one waiting refresh. Recording can start immediately.
    pub(crate) fn prepare_model(&self) {
        if self.models.closing.load(Ordering::Acquire)
            || self.models.queued.swap(true, Ordering::AcqRel)
        {
            return;
        }
        let app = self.app.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let Some(state) = app.try_state::<AppState>() else {
                return;
            };
            if let Some(kind) = state.wanted_model() {
                if let Some(dir) = model_dir_for_kind(kind) {
                    if maintenance::recheck_on_warmup(&maintenance::FILES, &dir, || {
                        crate::model_fetch::verify_installed_files(&dir, &kind.download_manifest()?)
                            .ok()
                    }) {
                        use tauri::Emitter;
                        let _ = app.emit("model-status", super::model_status());
                    }
                }
            }
            state.models.access(
                || {
                    state.models.queued.store(false, Ordering::Release);
                    state.wanted_model()
                },
                |kind| state.load_model(kind),
                |_, _| (),
            );
        });
    }
}

#[cfg(test)]
mod tests {
    use super::super::Precision;
    use super::*;
    use std::sync::atomic::AtomicUsize;

    struct Counted(Arc<AtomicUsize>);
    impl SttEngine for Counted {
        fn name(&self) -> &'static str {
            "fixture"
        }
        fn transcribe(&mut self, _: &[i16]) -> anyhow::Result<String> {
            unreachable!()
        }
    }
    impl Drop for Counted {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }

    const LOCAL: SttEngineKind = SttEngineKind::Parakeet(Precision::Int8);

    #[test]
    fn damaged_weights_evict_only_the_affected_engine_until_a_clean_reload() {
        let models = LocalModels::default();
        let resident = Arc::new(AtomicUsize::new(0));
        let load = |_| {
            resident.fetch_add(1, Ordering::SeqCst);
            Some(Box::new(Counted(resident.clone())) as Engine)
        };
        models.access(|| Some(LOCAL), load, |_, _| ()).unwrap();
        models.discard(SttEngineKind::Parakeet(Precision::Int8Dec2026));
        assert_eq!(resident.load(Ordering::SeqCst), 1);
        models
            .check_before_recording(LOCAL, |_| panic!("still available"))
            .unwrap();
        models.discard(LOCAL);
        assert_eq!(resident.load(Ordering::SeqCst), 0);
        assert_eq!(
            models.check_before_recording(LOCAL, |_| ModelStatusPayload {
                reason: Some("damaged"),
                ..ModelStatusPayload::error("parakeet", maintenance::DAMAGED)
            }),
            Err(maintenance::DAMAGED)
        );
        models.access(|| Some(LOCAL), load, |_, _| ()).unwrap();
        models
            .check_before_recording(LOCAL, |_| panic!("repaired"))
            .unwrap();
        assert_eq!(resident.load(Ordering::SeqCst), 1);
        models.close();
        assert_eq!(resident.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_missing_download_blocks_only_until_all_files_arrive() {
        let models = LocalModels::default();
        for kind in [SttEngineKind::Native, SttEngineKind::Cloud] {
            assert!(models
                .check_before_recording(kind, |_| panic!("no local weights"))
                .is_ok());
        }
        let check = |present, downloading| {
            models.check_before_recording(LOCAL, |_| {
                super::super::model_status_for("parakeet", present, downloading)
            })
        };
        assert_eq!(check(false, false), Err(MISSING_SPEECH_MODEL));
        assert!(check(false, true).unwrap_err().contains("downloading"));
        // The last file has been renamed but the download guard is still held.
        assert!(check(true, true).is_ok());
    }

    #[test]
    fn a_press_during_warmup_needs_neither_the_engine_lock_nor_disk_access() {
        let models = LocalModels::default();
        // Publication can race a cold check that still saw a partial download.
        assert!(models
            .check_before_recording(LOCAL, |kind| {
                models.publish_available(Some(kind));
                ModelStatusPayload::downloading("parakeet")
            })
            .is_ok());
        let slot = models.slot.lock().unwrap();
        let (send, receive) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let result = models.check_before_recording(LOCAL, |_| panic!("already warming"));
                send.send(result).unwrap();
            });
            let checked = receive.recv_timeout(std::time::Duration::from_secs(2));
            drop(slot);
            assert_eq!(checked.unwrap(), Ok(()));
        });
        let other = SttEngineKind::Parakeet(Precision::Int8Dec2026);
        assert_eq!(
            models.check_before_recording(other, |_| ModelStatusPayload::error("other", "missing")),
            Err(MISSING_SPEECH_MODEL)
        );
    }

    #[test]
    fn one_resident_engine_is_reused_and_released_on_sign_out() {
        let models = LocalModels::default();
        let live = Arc::new(AtomicUsize::new(0));
        let load = |_: SttEngineKind| -> Option<Engine> {
            assert_eq!(
                live.fetch_add(1, Ordering::SeqCst),
                0,
                "weights must not overlap"
            );
            Some(Box::new(Counted(live.clone())))
        };
        let report = |kind, _: &mut dyn SttEngine| kind;
        assert_eq!(models.access(|| None, load, report), None);
        assert_eq!(models.access(|| Some(LOCAL), load, report), Some(LOCAL));
        assert!(models
            .check_before_recording(LOCAL, |_| panic!("already resident"))
            .is_ok());
        assert_eq!(
            models.access(|| Some(LOCAL), |_| panic!("already warm"), report),
            Some(LOCAL)
        );
        assert_eq!(
            models.access(|| Some(SttEngineKind::Canary), load, report),
            Some(SttEngineKind::Canary)
        );
        let december = SttEngineKind::CanaryDec2026;
        assert_eq!(
            models.check_before_recording(december, |_| {
                ModelStatusPayload::error("canary_202612", "missing")
            }),
            Err(MISSING_SPEECH_MODEL)
        );
        assert_eq!(
            models.access(|| Some(december), load, report),
            Some(december)
        );
        assert_eq!(live.load(Ordering::SeqCst), 1);
        assert_eq!(models.access(|| None, load, report), None);
        assert_eq!(live.load(Ordering::SeqCst), 0);
        assert!(models.available.lock().unwrap().is_none());
    }

    #[test]
    fn missing_weights_retry_on_download_without_running_the_previous_engine() {
        let models = LocalModels::default();
        let load = |_| Some(Box::new(Counted(Arc::new(AtomicUsize::new(1)))) as Engine);
        assert!(models.access(|| Some(LOCAL), load, |_, _| ()).is_some());
        assert!(models
            .access(
                || Some(SttEngineKind::Canary),
                |kind| {
                    models.publish_available(Some(kind));
                    None
                },
                |_, _| panic!("wrong engine")
            )
            .is_none());
        assert!(models.slot.lock().unwrap().is_none());
        assert!(models.available.lock().unwrap().is_none());
        let next = models.access(|| Some(SttEngineKind::Canary), load, |kind, _| kind);
        assert_eq!(next, Some(SttEngineKind::Canary));
    }

    #[test]
    fn quit_drains_loading_and_prevents_late_recognition_or_reloading() {
        let models = Arc::new(LocalModels::default());
        let live = Arc::new(AtomicUsize::new(0));
        let (entered, recv) = std::sync::mpsc::channel();
        let (finish, release) = std::sync::mpsc::channel();
        let loader = std::thread::spawn({
            let models = models.clone();
            let live = live.clone();
            move || {
                models.access(
                    || Some(LOCAL),
                    |_| {
                        entered.send(()).unwrap();
                        release.recv().unwrap();
                        live.fetch_add(1, Ordering::SeqCst);
                        Some(Box::new(Counted(live)))
                    },
                    |_, _| panic!("quit already requested"),
                )
            }
        });
        recv.recv().unwrap();
        let stop = std::thread::spawn({
            let models = models.clone();
            move || models.close()
        });
        while !models.closing.load(Ordering::Acquire) {
            std::thread::yield_now();
        }
        assert!(!stop.is_finished());
        finish.send(()).unwrap();
        assert!(loader.join().unwrap().is_none());
        stop.join().unwrap();
        assert_eq!(live.load(Ordering::SeqCst), 0);
        assert!(models
            .access(|| Some(LOCAL), |_| panic!("post-quit load"), |_, _| ())
            .is_none());
    }
}
