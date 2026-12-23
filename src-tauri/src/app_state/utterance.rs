//! State shared only by the recorder, recognizer and delivery ports on
//! the session thread. No audio, transcript, credentials or profile copies.
use super::pane::{Pinned, Terminals};
use super::{cloud_language, model_name, AppHandle, AppState, Settings, SttEngineKind};
use crate::factory_terminals::Pane;
use crate::{focus, terminal};
use keebye_core::devtext::Target;
use std::cell::{Cell, RefCell};
use std::sync::atomic::Ordering;
use std::time::Duration;
use tauri::Manager;

pub(super) const CHANGED: &str =
    "Dictation stopped or your sign-in changed. Nothing was sent. Please dictate again.";

const TRANSLATION_PAUSED: &str =
    "Translation paused because Canary access changed. Check your plan or turn off translation.";

pub(crate) struct Recognition {
    pub engine: &'static str,
    pub language: String,
    pub translated: bool,
}

impl Recognition {
    pub fn from_engine(kind: SttEngineKind, settings: &Settings) -> Self {
        let language = match kind {
            SttEngineKind::Canary | SttEngineKind::CanaryDec2026 => settings.stt_language.clone(),
            SttEngineKind::Cloud => cloud_language(&settings.languages),
            SttEngineKind::Native => "system".to_string(),
            SttEngineKind::Parakeet(_) => "auto".to_string(),
        };
        Self {
            engine: model_name(kind),
            language,
            translated: false,
        }
    }
}

/// Ownership travels with the accepted press across the worker queue,
/// model calls and any subsequent wait for a destination to become ready.
/// The microphone may be legitimately closed by then. Pausing and resuming
/// dictation, however, must never make an old recording eligible again.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct CapturePermit {
    pub(crate) account: u64,
    generation: u64,
    // Set on the final result only. A handoff can outlive the access check
    // made at the end of inference, even under the same signed-in account.
    requires_translation: bool,
}

impl CapturePermit {
    pub(super) fn at_press(app: &AppHandle) -> Option<Self> {
        let state = app.try_state::<AppState>()?;
        let generation = state.capture_generation.load(Ordering::Acquire);
        let account = app.state::<crate::auth::AuthState>().try_capture_epoch()?;
        let permit = Self {
            account,
            generation,
            requires_translation: false,
        };
        permit.permitted(&state, Some(account)).then_some(permit)
    }

    fn permitted(self, state: &AppState, account: Option<u64>) -> bool {
        self.matches(
            account,
            state.capture_generation.load(Ordering::Acquire),
            state.dictation_enabled(),
            state.auth_ok.load(Ordering::Acquire),
        )
    }

    fn matches(self, account: Option<u64>, generation: u64, enabled: bool, gate: bool) -> bool {
        enabled && gate && account == Some(self.account) && self.generation == generation
    }

    pub(crate) fn active(self, app: &AppHandle) -> bool {
        let auth = app.state::<crate::auth::AuthState>();
        let account = if self.requires_translation {
            auth.translation_epoch()
        } else {
            auth.session_epoch()
        };
        app.try_state::<AppState>()
            .is_some_and(|s| self.permitted(&s, account))
    }
}

#[derive(Default)]
pub(super) struct Utterance {
    permit: Cell<Option<CapturePermit>>,
    recognition: Cell<Option<Recognition>>,
    /// The Keebye terminal this recording belongs to.
    pane: RefCell<Option<Pinned>>,
    #[cfg(target_os = "macos")]
    pending: Cell<Option<terminal::Pending>>,
    #[cfg(target_os = "macos")]
    command: Cell<Option<terminal::CommandGuard>>,
}

impl Utterance {
    pub fn begin(&self, permit: Option<CapturePermit>) {
        self.clear_terminal();
        self.permit.set(permit);
        self.recognition.set(None);
    }

    fn clear_terminal(&self) {
        self.pane.take();
        #[cfg(target_os = "macos")]
        {
            self.pending.set(None);
            self.command.set(None);
        }
    }

    /// Pin the Keebye terminal that has the keyboard, if one has.
    pub fn pin_pane(&self, terminals: &impl Terminals) {
        self.pane.replace(terminals.focused().map(Pinned::new));
    }

    pub fn take_pane(&self) -> Option<Pane> {
        self.pane.take().map(|pinned| pinned.pane)
    }

    /// Whether the pinned pane is at a password prompt.
    pub fn at_password(&self, terminals: &impl Terminals) -> bool {
        let pinned = self.pane.borrow();
        pinned
            .as_ref()
            .is_some_and(|p| terminals.secret(&p.pane.id))
    }

    /// The app that gets the words, or `None` for a Keebye terminal.
    pub fn app_in_front(&self) -> Option<String> {
        if self.pane.borrow().is_some() {
            return None;
        }
        focus::recipient().bundle_id
    }

    /// Pin the terminal before microphone setup can delay the recording.
    /// Don't hold a settings lock across any platform call.
    pub fn start_terminal(&self, app: &AppHandle) {
        let Some(state) = app.try_state::<AppState>() else {
            return;
        };
        let caps = super::capabilities(app);
        let (list, key) = {
            let s = state.settings.lock().unwrap_or_else(|p| p.into_inner());
            let (list, commands) = super::pro_switches(s.terminal_mode, s.voice_commands, caps);
            if !list && !commands && !s.recognition_hints {
                return;
            }
            (list, commands.then(|| s.hotkey_enum()))
        };
        #[cfg(target_os = "macos")]
        if self.pane.borrow().is_none() {
            self.pending.set(terminal::Pending::start(list, key));
        }
        if let Some(pinned) = self.pane.borrow_mut().as_mut() {
            pinned.read(list, key.is_some());
        }
    }

    pub fn terminal(&self, grace: Duration) -> (Option<terminal::Reading>, Option<Target>) {
        if let Some(pinned) = self.pane.borrow_mut().as_mut() {
            return pinned.finish(grace);
        }
        #[cfg(target_os = "macos")]
        if let Some((reading, guard)) = self.pending.take().and_then(|p| p.finish(grace)) {
            let target = guard.as_ref().map(|_| reading.context.target);
            self.command.set(guard);
            return (Some(reading), target);
        }
        (None, None)
    }

    #[cfg(target_os = "macos")]
    pub fn take_command(&self) -> Option<(u64, terminal::CommandGuard)> {
        Some((self.permit.get()?.account, self.command.take()?))
    }

    pub fn heard(&self, source: Recognition) {
        self.recognition.set(Some(source));
    }

    pub fn active(&self, app: &AppHandle) -> bool {
        self.permit.get().is_some_and(|p| p.active(app))
    }

    // Only the recognizer knows which model actually ran. A saved Canary
    // preference may have fallen back to Parakeet on a Free account.
    pub fn finish(&self, app: &AppHandle) -> Result<(CapturePermit, Recognition), &'static str> {
        self.take(self.active(app), |permit| permit.active(app))
    }

    fn take(
        &self,
        active: bool,
        can_translate: impl FnOnce(CapturePermit) -> bool,
    ) -> Result<(CapturePermit, Recognition), &'static str> {
        self.clear_terminal();
        let (true, Some(mut permit), Some(result)) =
            (active, self.permit.take(), self.recognition.take())
        else {
            return Err(CHANGED);
        };
        // Pro can expire during inference without changing the account epoch.
        // Consume a blocked result before any history, paste or assistant handoff.
        permit.requires_translation = result.translated;
        if result.translated && !can_translate(permit) {
            return Err(TRANSLATION_PAUSED);
        }
        Ok((permit, result))
    }
}

#[cfg(test)]
mod tests {
    use super::super::pane::tests::{pane, Fake};
    use super::*;
    use crate::model_fetch::Precision;

    #[test]
    fn a_pinned_pane_belongs_to_one_recording() {
        let to = Fake::at(pane("a", "zsh"));
        let u = Utterance::default();
        u.begin(Some(permit(12)));
        u.pin_pane(&to);
        // Clicking elsewhere while speaking does not move the pin.
        to.focused.replace(Some(pane("b", "zsh")));
        assert_eq!(u.take_pane(), Some(pane("a", "zsh")));
        assert_eq!(u.take_pane(), None);

        u.pin_pane(&to);
        u.begin(Some(permit(12)));
        assert_eq!(u.take_pane(), None, "the next recording");
        u.pin_pane(&to);
        assert!(u.take(false, |_| true).is_err());
        assert_eq!(u.take_pane(), None, "a recording that ended");
        u.pin_pane(&to);
        to.focused.take();
        u.pin_pane(&to);
        assert_eq!(u.take_pane(), None, "no pane has the keyboard now");
    }

    #[test]
    fn a_password_prompt_in_the_pinned_pane_is_noticed_while_speaking() {
        let to = Fake::at(pane("a", "zsh"));
        let u = Utterance::default();
        to.secret.replace(vec!["a"]);
        assert!(!u.at_password(&to), "no pane is pinned");
        u.pin_pane(&to);
        assert!(u.at_password(&to));
        to.secret.replace(vec!["b"]);
        assert!(!u.at_password(&to), "a prompt in another pane");
    }

    #[test]
    fn a_pinned_pane_answers_for_the_terminal_and_stays_pinned() {
        let u = Utterance::default();
        assert!(u.terminal(Duration::ZERO).0.is_none());
        u.pin_pane(&Fake::at(pane("a", "claude")));
        u.pane.borrow_mut().as_mut().unwrap().read(false, true);
        let (reading, command) = u.terminal(Duration::ZERO);
        assert!(reading.is_some());
        assert_eq!(command, Some(Target::Agent));
        assert_eq!(u.take_pane(), Some(pane("a", "claude")));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn terminal_permits_are_single_use_and_never_cross_recordings() {
        let u = Utterance::default();
        u.begin(Some(permit(12)));
        u.command.set(Some(terminal::CommandGuard::unverified()));
        assert_eq!(u.take_command().map(|(id, _)| id), Some(12));
        assert!(u.take_command().is_none());
        u.command.set(Some(terminal::CommandGuard::unverified()));
        u.begin(Some(permit(12)));
        assert!(u.take_command().is_none());
        u.command.set(Some(terminal::CommandGuard::unverified()));
        assert!(u.take(false, |_| true).is_err());
        assert!(u.take_command().is_none());
    }

    fn permit(account: u64) -> CapturePermit {
        CapturePermit {
            account,
            generation: 1,
            requires_translation: false,
        }
    }

    #[test]
    fn reauthentication_or_disabling_during_decode_stops_every_delivery() {
        let u = Utterance::default();
        assert!(permit(11).matches(Some(11), 1, true, true));
        for (now, generation, enabled, gate) in [
            (None, 1, true, true),
            (Some(12), 1, true, true),
            (Some(11), 2, true, true),
            (Some(11), 1, false, true),
            (Some(11), 1, true, false),
        ] {
            u.begin(Some(permit(11)));
            u.heard(Recognition::from_engine(
                SttEngineKind::Native,
                &Settings::default(),
            ));
            assert!(u
                .take(
                    u.permit
                        .get()
                        .unwrap()
                        .matches(now, generation, enabled, gate),
                    |_| true,
                )
                .is_err());
            assert!(u.take(true, |_| true).is_err());
        }
        u.begin(None);
        assert!(u.take(true, |_| true).is_err());
    }

    #[test]
    fn a_downgrade_during_translation_discards_the_result_even_in_the_same_session() {
        let u = Utterance::default();
        for kind in [SttEngineKind::Canary, SttEngineKind::CanaryDec2026] {
            let capture = permit(11);
            u.begin(Some(capture));
            let mut result = Recognition::from_engine(
                kind,
                &Settings {
                    stt_engine: model_name(kind).into(),
                    stt_language: "ro".into(),
                    translate_to_english: true,
                    ..Settings::default()
                },
            );
            result.translated = true;
            u.heard(result);
            // An account refresh can keep the same identity and Free dictation gate.
            let active = capture.matches(Some(11), 1, true, true);
            assert_eq!(u.take(active, |_| false).err(), Some(TRANSLATION_PAUSED));
            // Restoring access later cannot make the old recording usable.
            assert_eq!(u.take(active, |_| true).err(), Some(CHANGED));
        }
    }

    #[test]
    fn history_uses_the_recognizer_even_if_preferences_or_access_change() {
        let s = Settings {
            stt_engine: "canary".into(),
            stt_language: "ro".into(),
            ..Settings::default()
        };
        let u = Utterance::default();
        u.begin(Some(permit(71)));
        let effective = super::super::effective_engine(&s.stt_engine, false);
        u.heard(Recognition::from_engine(effective, &s));
        let (id, used) = u
            .take(true, |_| panic!("ordinary dictation needs no plan check"))
            .unwrap();
        assert_eq!(id.account, 71);
        assert!(!id.requires_translation);
        assert_eq!(
            (used.engine, used.language.as_str(), used.translated),
            ("parakeet_int8", "auto", false)
        );
        assert!(u.take(true, |_| true).is_err());
        for (engine, name) in [
            (SttEngineKind::Canary, "canary"),
            (SttEngineKind::CanaryDec2026, "canary_202612"),
        ] {
            u.begin(Some(permit(71)));
            u.heard(Recognition::from_engine(
                SttEngineKind::Parakeet(Precision::Int8Dec2026),
                &s,
            ));
            let mut final_pass = Recognition::from_engine(engine, &s);
            final_pass.translated = true;
            u.heard(final_pass);
            let (output, used) = u.take(true, |p| p.requires_translation).unwrap();
            assert!(output.requires_translation);
            assert!(output.matches(Some(71), 1, true, true));
            assert!(!output.matches(None, 1, true, true));
            assert_eq!(
                (used.engine, used.language.as_str(), used.translated),
                (name, "ro", true)
            );
        }
    }

    #[test]
    fn starts_do_not_inherit_results_from_a_canceled_capture() {
        let u = Utterance::default();
        u.begin(Some(permit(2)));
        u.heard(Recognition::from_engine(
            SttEngineKind::Native,
            &Settings::default(),
        ));
        u.begin(Some(permit(2)));
        assert!(u.take(true, |_| true).is_err());
    }
}
