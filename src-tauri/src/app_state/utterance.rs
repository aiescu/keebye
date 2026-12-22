//! State shared only by the recorder, recognizer and delivery ports on
//! the session thread. No audio, transcript, credentials or profile copies.
use super::{cloud_language, model_name, AppHandle, AppState, Settings, SttEngineKind};
use crate::terminal;
use keebye_core::devtext::Target;
use std::cell::Cell;
use std::time::Duration;
use tauri::Manager;

pub(super) const CHANGED: &str =
    "Dictation stopped or your sign-in changed. Nothing was sent. Please dictate again.";

pub(super) struct Recognition {
    pub engine: &'static str,
    pub language: String,
    pub translated: bool,
}

impl Recognition {
    pub fn from_engine(kind: SttEngineKind, settings: &Settings) -> Self {
        let language = match kind {
            SttEngineKind::Canary => settings.stt_language.clone(),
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

#[derive(Default)]
pub(super) struct Utterance {
    account: Cell<Option<u64>>,
    recognition: Cell<Option<Recognition>>,
    #[cfg(target_os = "macos")]
    pending: Cell<Option<terminal::Pending>>,
    #[cfg(target_os = "macos")]
    command: Cell<Option<terminal::CommandGuard>>,
}

impl Utterance {
    pub fn begin(&self, account: Option<u64>) {
        self.clear_terminal();
        self.account.set(account);
        self.recognition.set(None);
    }

    fn clear_terminal(&self) {
        #[cfg(target_os = "macos")]
        {
            self.pending.set(None);
            self.command.set(None);
        }
    }

    /// Pin the terminal before microphone setup can delay the recording.
    /// Don't hold a settings lock across any platform call.
    #[cfg(target_os = "macos")]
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
        self.pending.set(terminal::Pending::start(list, key));
    }

    pub fn terminal(&self, grace: Duration) -> (Option<terminal::Reading>, Option<Target>) {
        #[cfg(target_os = "macos")]
        if let Some((reading, guard)) = self.pending.take().and_then(|p| p.finish(grace)) {
            let target = guard.as_ref().map(|_| reading.context.target);
            self.command.set(guard);
            return (Some(reading), target);
        }
        #[cfg(target_os = "windows")]
        let _ = grace;
        (None, None)
    }

    #[cfg(target_os = "macos")]
    pub fn take_command(&self) -> Option<(u64, terminal::CommandGuard)> {
        Some((self.account.get()?, self.command.take()?))
    }

    pub fn heard(&self, source: Recognition) {
        self.recognition.set(Some(source));
    }

    pub fn active(&self, app: &AppHandle) -> bool {
        let enabled = app
            .try_state::<AppState>()
            .is_some_and(|s| s.dictation_enabled());
        let current = app.state::<crate::auth::AuthState>().session_epoch();
        self.matches(current, enabled)
    }

    fn matches(&self, current: Option<u64>, enabled: bool) -> bool {
        enabled && current.is_some() && self.account.get() == current
    }

    // Only the recognizer knows which model actually ran. A saved Canary
    // preference may have fallen back to Parakeet on a Free account.
    pub fn finish(&self, app: &AppHandle) -> Result<(u64, Recognition), &'static str> {
        self.take(self.active(app))
    }

    fn take(&self, active: bool) -> Result<(u64, Recognition), &'static str> {
        self.clear_terminal();
        let account = self.account.take();
        let recognition = self.recognition.take();
        match (active, account, recognition) {
            (true, Some(id), Some(result)) => Ok((id, result)),
            _ => Err(CHANGED),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model_fetch::Precision;

    #[cfg(target_os = "macos")]
    #[test]
    fn terminal_permits_are_single_use_and_never_cross_recordings() {
        let u = Utterance::default();
        u.begin(Some(12));
        u.command.set(Some(terminal::CommandGuard::unverified()));
        assert_eq!(u.take_command().map(|(id, _)| id), Some(12));
        assert!(u.take_command().is_none());
        u.command.set(Some(terminal::CommandGuard::unverified()));
        u.begin(Some(12));
        assert!(u.take_command().is_none());
        u.command.set(Some(terminal::CommandGuard::unverified()));
        assert!(u.take(false).is_err());
        assert!(u.take_command().is_none());
    }

    #[test]
    fn reauthentication_or_disabling_during_decode_stops_every_delivery() {
        let u = Utterance::default();
        for (now, enabled) in [(None, true), (Some(12), true), (Some(11), false)] {
            u.begin(Some(11));
            u.heard(Recognition::from_engine(
                SttEngineKind::Native,
                &Settings::default(),
            ));
            assert!(u.take(u.matches(now, enabled)).is_err());
            assert!(u.take(true).is_err());
        }
        u.begin(None);
        assert!(!u.matches(None, true));
    }

    #[test]
    fn history_uses_the_recognizer_even_if_preferences_or_access_change() {
        let s = Settings {
            stt_engine: "canary".into(),
            stt_language: "ro".into(),
            ..Settings::default()
        };
        let u = Utterance::default();
        u.begin(Some(71));
        let effective = super::super::effective_engine(&s.stt_engine, false);
        u.heard(Recognition::from_engine(effective, &s));
        let (id, used) = u.take(u.matches(Some(71), true)).unwrap();
        assert_eq!(id, 71);
        assert_eq!(
            (used.engine, used.language.as_str(), used.translated),
            ("parakeet_int8", "auto", false)
        );
        assert!(u.take(true).is_err());
        u.begin(Some(71));
        u.heard(Recognition::from_engine(
            SttEngineKind::Parakeet(Precision::Int8Dec2026),
            &s,
        ));
        let mut final_pass = Recognition::from_engine(SttEngineKind::Canary, &s);
        final_pass.translated = true;
        u.heard(final_pass);
        let (_, used) = u.take(true).unwrap();
        assert_eq!(
            (used.engine, used.language.as_str(), used.translated),
            ("canary", "ro", true)
        );
    }

    #[test]
    fn starts_do_not_inherit_results_from_a_canceled_capture() {
        let u = Utterance::default();
        u.begin(Some(2));
        u.heard(Recognition::from_engine(
            SttEngineKind::Native,
            &Settings::default(),
        ));
        u.begin(Some(2));
        assert!(u.take(true).is_err());
    }
}
