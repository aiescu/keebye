//! Optional cleanup shares the app's auth and shutdown lifetime. Its own
//! lock keeps warmup and teardown off the capture and inference paths.
use super::{capabilities, model_fetch, resolve_llm_model_dir, AppState, POLISH_MODE_LOCAL_LLM};
use crate::polish::{self, LocalLlmPolisher, PolishState};
use keebye_core::session::{Polisher, RuleBasedPolisher};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex,
};
use tauri::{AppHandle, Emitter, Manager};

#[derive(Default)]
pub(super) struct Cleanup {
    model: Mutex<Option<LocalLlmPolisher>>,
    closing: AtomicBool,
}

impl Cleanup {
    pub(super) fn close(&self) {
        self.closing.store(true, Ordering::Release);
        *self.model.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

// Read the current preference while holding the model lock and again after
// loading. A sign-out or a switch to standard cleanup wins even mid-warmup.
fn reconcile<T>(
    slot: &mut Option<T>,
    wanted: impl Fn() -> bool,
    load: impl FnOnce() -> Option<T>,
) -> bool {
    if wanted() {
        if slot.is_some() {
            return true;
        }
        let loaded = load();
        if wanted() {
            *slot = loaded;
            return true;
        }
    }
    *slot = None;
    false
}

impl AppState {
    fn wants_cleanup(&self) -> bool {
        !self.cleanup.closing.load(Ordering::Acquire)
            && self.auth_ok.load(Ordering::Acquire)
            && self.dictation_enabled()
            && capabilities(&self.app).local_llm
            && self
                .settings
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .polish_mode
                == POLISH_MODE_LOCAL_LLM
    }

    pub(crate) fn prepare_cleanup(&self, retry: bool) {
        let app = self.app.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let Some(state) = app.try_state::<AppState>() else {
                return;
            };
            let mut slot = state
                .cleanup
                .model
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let before = polish::state();
            let wanted = reconcile(
                &mut slot,
                || state.wants_cleanup(),
                || {
                    if before == PolishState::Failed && !retry {
                        return None;
                    }
                    let dir = resolve_llm_model_dir();
                    if !model_fetch::llm_model_present(&dir) {
                        return None;
                    }
                    polish::set_state(PolishState::Loading);
                    let _ = app.emit("llm-polish-changed", ());
                    let path = dir.join(model_fetch::LLM_MODEL_FILE);
                    match std::panic::catch_unwind(|| LocalLlmPolisher::load(&path)) {
                        Ok(Ok(llm)) => Some(llm),
                        Ok(Err(err)) => {
                            eprintln!("keebye: local cleanup load failed: {err:#}");
                            None
                        }
                        Err(_) => {
                            polish::set_state(PolishState::Failed);
                            eprintln!("keebye: local cleanup load panicked");
                            None
                        }
                    }
                },
            );
            if !wanted {
                polish::set_state(PolishState::Off);
            }
            drop(slot);
            if before != polish::state() || retry {
                let _ = app.emit("llm-polish-changed", ());
            }
        });
    }
}

pub(super) struct AppPolisher(pub AppHandle);

impl Polisher for AppPolisher {
    fn polish(&mut self, text: &str, enhancement_enabled: bool) -> String {
        if enhancement_enabled {
            if let Some(state) = self.0.try_state::<AppState>() {
                if let Ok(mut slot) = state.cleanup.model.try_lock() {
                    if let Some(model) = slot.as_mut().filter(|_| state.wants_cleanup()) {
                        return model.polish(text, true);
                    }
                }
            }
        }
        // Never make insertion wait for the background job.
        RuleBasedPolisher.polish(text, enhancement_enabled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn disabled_cleanup_releases_the_resident_model_without_reloading() {
        let mut slot = Some(String::from("weights"));
        assert!(reconcile(&mut slot, || true, || panic!("already warm")));
        assert!(!reconcile(&mut slot, || false, || panic!("disabled")));
        assert!(slot.is_none());
        assert!(!reconcile(&mut slot, || false, || panic!("still disabled")));
    }

    #[test]
    fn switching_off_while_loading_discards_the_in_flight_result() {
        let active = Cell::new(true);
        let mut slot = None;
        assert!(!reconcile(
            &mut slot,
            || active.get(),
            || {
                active.set(false);
                Some("wrong account")
            }
        ));
        assert!(slot.is_none());
        assert!(reconcile(&mut slot, || true, || Some("current account")));
        assert_eq!(slot, Some("current account"));
    }
}
