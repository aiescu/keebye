//! One resident downloadable recognizer. Preparing it must not block opening
//! the microphone. The same lock covers loading, inference and destruction so
//! that quitting cannot race ONNX Runtime's process-wide teardown.

use super::{
    capabilities, model_dir_for_kind, model_fetch, speech_engine, stt, AppState, Manager,
    SttEngine, SttEngineKind,
};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};

type Engine = Box<dyn SttEngine>;

#[derive(Default)]
pub(super) struct LocalModels {
    slot: Mutex<Option<(SttEngineKind, Engine)>>,
    queued: AtomicBool,
    closing: AtomicBool,
}

impl LocalModels {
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
            *slot = None;
            let kind = wanted?;
            *slot = Some((kind, load(kind)?));
        }
        let (kind, engine) = slot.as_mut()?;
        if self.closing.load(Ordering::Acquire) {
            return None;
        }
        Some(run(*kind, engine.as_mut()))
    }

    pub(super) fn close(&self) {
        self.closing.store(true, Ordering::Release);
        *self.slot.lock().unwrap_or_else(|e| e.into_inner()) = None;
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
        if !model_fetch::manifest_present(&dir, &kind.download_manifest()?) {
            return None;
        }
        let settings = Arc::clone(&self.settings);
        let loaded = match kind {
            SttEngineKind::Parakeet(precision) => {
                stt::default_engine_with_settings(&dir, precision, settings)
            }
            SttEngineKind::Canary => stt::canary::CanaryOrt::load(&dir, settings)
                .map(|engine| Box::new(engine) as Engine),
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
        assert_eq!(
            models.access(|| Some(LOCAL), |_| panic!("already warm"), report),
            Some(LOCAL)
        );
        assert_eq!(
            models.access(|| Some(SttEngineKind::Canary), load, report),
            Some(SttEngineKind::Canary)
        );
        assert_eq!(live.load(Ordering::SeqCst), 1);
        assert_eq!(models.access(|| None, load, report), None);
        assert_eq!(live.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn missing_weights_retry_on_download_without_running_the_previous_engine() {
        let models = LocalModels::default();
        let load = |_| Some(Box::new(Counted(Arc::new(AtomicUsize::new(1)))) as Engine);
        assert!(models.access(|| Some(LOCAL), load, |_, _| ()).is_some());
        assert!(models
            .access(
                || Some(SttEngineKind::Canary),
                |_| None,
                |_, _| panic!("wrong engine")
            )
            .is_none());
        assert!(models.slot.lock().unwrap().is_none());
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
