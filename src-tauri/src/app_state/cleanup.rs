//! Optional cleanup shares the app's auth and shutdown lifetime. Its own
//! lock keeps warmup and teardown off the capture and inference paths.
use super::{capabilities, model_fetch, resolve_llm_model_dir, AppState, POLISH_MODE_LOCAL_LLM};
use crate::polish::{self, LocalLlmPolisher, PolishState};
use keebye_core::languages::Languages;
use keebye_core::session::{Polisher, RuleBasedPolisher};
use std::panic::{catch_unwind, AssertUnwindSafe};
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
        let mut slot = self.model.lock().unwrap_or_else(|e| e.into_inner());
        *slot = None;
        // A failed inference may already have discarded the model.
        polish::set_state(PolishState::Off);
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

// Compare with the last announced state, including Loading. A canceled
// warmup can end in the same Off state from which it started.
fn changes_since(
    mut last: PolishState,
    mut notify: impl FnMut(PolishState),
) -> impl FnMut(PolishState) {
    move |next| {
        if next != last {
            last = next;
            notify(next);
        }
    }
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
            let mut announce = changes_since(before, |_| {
                let _ = app.emit("llm-polish-changed", ());
            });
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
                    announce(PolishState::Loading);
                    let path = dir.join(model_fetch::LLM_MODEL_FILE);
                    match catch_unwind(|| LocalLlmPolisher::load(&path)) {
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
            let after = polish::state();
            drop(slot);
            announce(after);
        });
    }
}

pub(super) struct AppPolisher(pub AppHandle);

/// Keep the guard outside the unwind boundary. The model may have partially
/// updated its context, so it must never be reused after a Rust panic.
fn polish_loaded<P: Polisher>(
    slot: &mut Option<P>,
    text: &str,
    languages: &Languages,
    wanted: impl Fn() -> bool,
) -> Result<Option<String>, PolishState> {
    let Some(model) = slot.as_mut().filter(|_| wanted()) else {
        return Ok(None);
    };
    match catch_unwind(AssertUnwindSafe(|| model.polish(text, languages, true))) {
        Ok(output) => Ok(Some(output)),
        Err(_) => {
            // Drop resets the native model status to Off. Publish the final
            // state only after that, respecting a concurrent revocation.
            *slot = None;
            Err(if wanted() {
                PolishState::Failed
            } else {
                PolishState::Off
            })
        }
    }
}

impl Polisher for AppPolisher {
    fn polish(&mut self, text: &str, languages: &Languages, enhancement_enabled: bool) -> String {
        if enhancement_enabled {
            if let Some(state) = self.0.try_state::<AppState>() {
                if let Ok(mut slot) = state.cleanup.model.try_lock() {
                    match polish_loaded(&mut slot, text, languages, || state.wants_cleanup()) {
                        Ok(Some(output)) => return output,
                        Ok(None) => {}
                        Err(status) => {
                            polish::set_state(status);
                            drop(slot);
                            let _ = self.0.emit("llm-polish-changed", ());
                        }
                    }
                }
            }
        }
        // Never make insertion wait for the background job.
        RuleBasedPolisher.polish(text, languages, enhancement_enabled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    struct TestPolisher {
        fail: bool,
    }

    impl Polisher for TestPolisher {
        fn polish(&mut self, _: &str, _: &Languages, _: bool) -> String {
            assert!(!self.fail, "injected cleanup failure");
            "local".into()
        }
    }

    #[test]
    fn an_inference_unwind_discards_the_model_and_leaves_retry_usable() {
        let cache = Mutex::new(Some(TestPolisher { fail: true }));
        {
            let mut slot = cache.try_lock().unwrap();
            assert_eq!(
                polish_loaded(&mut slot, "test", &Languages::default(), || true),
                Err(PolishState::Failed)
            );
            assert!(slot.is_none());
        }
        let mut slot = cache.try_lock().expect("unpoisoned after cleanup failure");
        assert_eq!(
            polish_loaded(&mut slot, "test", &Languages::default(), || true),
            Ok(None)
        );
        assert!(reconcile(
            &mut slot,
            || true,
            || Some(TestPolisher { fail: false })
        ));
        assert_eq!(
            polish_loaded(&mut slot, "test", &Languages::default(), || true),
            Ok(Some("local".into()))
        );
    }

    #[test]
    fn revoked_cleanup_stays_off_after_an_inference_failure() {
        let mut slot = Some(TestPolisher { fail: true });
        assert_eq!(
            polish_loaded(&mut slot, "test", &Languages::default(), || false),
            Ok(None)
        );
        let active = Cell::new(true);
        assert_eq!(
            polish_loaded(&mut slot, "test", &Languages::default(), || active
                .replace(false)),
            Err(PolishState::Off)
        );
        assert!(slot.is_none());
    }

    #[test]
    #[should_panic(expected = "policy probe")]
    fn policy_errors_are_outside_the_model_unwind_boundary() {
        let mut slot = Some(TestPolisher { fail: false });
        let _ = polish_loaded(&mut slot, "test", &Languages::default(), || {
            panic!("policy probe")
        });
    }

    #[test]
    fn disabled_cleanup_releases_the_resident_model_without_reloading() {
        let mut slot = Some(String::from("weights"));
        assert!(reconcile(&mut slot, || true, || panic!("already warm")));
        assert!(!reconcile(&mut slot, || false, || panic!("disabled")));
        assert!(slot.is_none());
        assert!(!reconcile(&mut slot, || false, || panic!("still disabled")));
    }

    #[test]
    fn every_warmup_reports_its_outcome_but_idle_refreshes_stay_quiet() {
        use PolishState::*;
        for state in [Off, Failed, Ready] {
            let mut events = Vec::new();
            {
                let mut announce = changes_since(state, |s| events.push(s));
                announce(state);
                announce(Loading);
                announce(state);
                announce(state);
            }
            assert_eq!(events, [Loading, state]);
        }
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
