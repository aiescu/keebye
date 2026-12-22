//! The menu changes the source and output of the next recording as one save.
use super::{
    capabilities, persist_settings_update, settings, should_prepare_model, AppState, Settings,
    SttEngineKind,
};
use crate::stt::canary::{source_language, CANARY_V2_LANGUAGES};
use tauri::Emitter;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct SpeechMenu {
    pub enabled: bool,
    pub source: Option<&'static str>,
    pub translating: bool,
    previous: Option<(&'static str, bool)>,
}

pub(crate) enum Change<'a> {
    Language(&'a str),
    ToggleTranslation,
    Previous(&'a str),
}

impl SpeechMenu {
    fn from_settings(settings: &Settings, access: bool) -> Self {
        if !access || !SttEngineKind::parse(&settings.stt_engine).is_canary() {
            return Self::default();
        }
        let source = source_language(&settings.stt_language);
        let previous = settings.previous_canary_language.as_ref().and_then(|last| {
            let code = source_language(&last.source)?;
            (source != Some(code) && (!last.translate || code != "en"))
                .then_some((code, last.translate))
        });
        Self {
            enabled: true,
            previous,
            source,
            translating: settings.translate_to_english
                && matches!(source, Some(code) if code != "en"),
        }
    }

    pub fn previous_label(self) -> Option<String> {
        let (source, translate) = self.previous?;
        let (_, language) = CANARY_V2_LANGUAGES
            .iter()
            .find(|&&(code, _)| code == source)?;
        Some(if translate {
            format!("Switch to {language} → English")
        } else {
            format!("Switch to {language} dictation")
        })
    }

    pub fn can_translate(self) -> bool {
        matches!(self.source, Some(code) if code != "en")
    }

    fn edit(self, current: &Settings, change: Change<'_>) -> Result<Settings, String> {
        if !self.enabled {
            return Err("Select Canary with Pro access in Settings → Speech.".into());
        }
        let mut next = current.clone();
        match change {
            Change::Previous(label) => {
                // Refuse a stale action if another window changed the saved
                // language or translation direction while the menu was open.
                let Some((source, translate)) = self
                    .previous
                    .filter(|_| self.previous_label().as_deref() == Some(label))
                else {
                    return Err("The previous language changed. Reopen the menu.".into());
                };
                next.stt_language = source.to_owned();
                next.translate_to_english = translate;
            }
            Change::Language(code) => {
                next.stt_language = source_language(code)
                    .ok_or("Choose a supported spoken language.")?
                    .into();
                // Never arm a dormant translation flag from an invalid source.
                next.translate_to_english = self.translating && next.stt_language != "en";
            }
            Change::ToggleTranslation if self.can_translate() => {
                next.translate_to_english = !self.translating;
            }
            Change::ToggleTranslation => {
                return Err("Choose a non-English spoken language first.".into());
            }
        }
        Ok(next)
    }
}

impl AppState {
    pub(crate) fn speech_menu(&self) -> SpeechMenu {
        let access = capabilities(&self.app).canary;
        let settings = self.settings.lock().unwrap_or_else(|p| p.into_inner());
        SpeechMenu::from_settings(&settings, access)
    }

    pub(crate) fn change_speech(&self, change: Change<'_>) -> Result<(), String> {
        // A menu can be open during an account or engine change. Only the
        // latest settings can authorize a write, never a native checkmark.
        let caps = capabilities(&self.app);
        let prepare = {
            let mut current = self.settings.lock().unwrap_or_else(|p| p.into_inner());
            let next = SpeechMenu::from_settings(&current, caps.canary).edit(&current, change)?;
            let old =
                persist_settings_update(&mut current, &next, None, caps, &self.admission, |v| {
                    settings::save(v).map_err(|error| error.to_string())
                })?;
            should_prepare_model(&old, &current, caps)
        };
        if prepare {
            self.prepare_model();
        }
        let _ = self.app.emit("settings-changed", ());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entitlements::Capabilities;
    use keebye_core::{admission::Admission, hotkey::Cmd};

    fn speech() -> Settings {
        Settings {
            stt_engine: "canary".into(),
            stt_language: "ro-RO".into(),
            ..Settings::default()
        }
    }

    #[test]
    fn turning_translation_on_and_off_preserves_the_spoken_language() {
        for engine in ["canary", "canary_202612"] {
            let s = Settings {
                stt_engine: engine.into(),
                ..speech()
            };
            let change =
                |s: &Settings, action| SpeechMenu::from_settings(s, true).edit(s, action).unwrap();
            let translated = change(&s, Change::ToggleTranslation);
            assert!(translated.translate_to_english);
            assert_eq!(change(&translated, Change::ToggleTranslation), s);
            let spanish = change(&translated, Change::Language("es"));
            assert!(spanish.translate_to_english);
            let english = change(&spanish, Change::Language("en"));
            assert!(!english.translate_to_english);
            assert!(SpeechMenu::from_settings(&english, true)
                .edit(&english, Change::ToggleTranslation)
                .is_err());
            let romanian = change(&english, Change::Language("ro"));
            assert!(!romanian.translate_to_english);
            assert_eq!(romanian.stt_language, "ro");
            assert_eq!(romanian.stt_engine, engine);
        }
    }

    #[test]
    fn previous_language_swaps_source_and_translation_in_one_explicit_action() {
        for engine in ["canary", "canary_202612"] {
            let pro = Capabilities::for_status(Some("pro"));
            let admission = Admission::default();
            admission.release();
            let mut current = Settings {
                stt_engine: engine.into(),
                translate_to_english: true,
                ..speech()
            };
            let swap = |s: &mut Settings, change| {
                let next = SpeechMenu::from_settings(s, true).edit(s, change)?;
                persist_settings_update(s, &next, None, pro, &admission, |_| Ok(())).map(|_| ())
            };
            let back = "Switch to Romanian → English";
            assert!(swap(&mut current, Change::Previous(back)).is_err());
            swap(&mut current, Change::Language("en")).unwrap();
            assert!(!current.translate_to_english);
            assert!(SpeechMenu::from_settings(&current, false)
                .previous_label()
                .is_none());
            assert!(SpeechMenu::from_settings(&current, false)
                .edit(&current, Change::Previous(back))
                .is_err());
            assert_eq!(
                SpeechMenu::from_settings(&current, true)
                    .previous_label()
                    .as_deref(),
                Some(back)
            );
            assert!(swap(
                &mut current,
                Change::Previous("Switch to Romanian dictation")
            )
            .is_err());
            assert!(admission.admit(Cmd::StartRecording));
            assert!(swap(&mut current, Change::Previous(back)).is_err());
            assert_eq!(current.stt_language, "en");
            admission.release();
            swap(&mut current, Change::Previous(back)).unwrap();
            assert_eq!(current.stt_language, "ro");
            assert!(current.translate_to_english);
            assert_eq!(current.stt_engine, engine);
            assert!(swap(&mut current, Change::Previous(back)).is_err());
            swap(
                &mut current,
                Change::Previous("Switch to English dictation"),
            )
            .unwrap();
            assert!(!current.translate_to_english);
            assert_eq!(current.stt_language, "en");
        }
    }

    #[test]
    fn stale_menu_clicks_cannot_reconfigure_a_different_engine_or_paused_translation() {
        let mut s = speech();
        s.translate_to_english = true;
        for (engine, access) in [
            ("canary", false),
            ("canary_202612", false),
            ("canary_202612_extra", true),
            ("parakeet_int8", true),
        ] {
            s.stt_engine = engine.into();
            let menu = SpeechMenu::from_settings(&s, access);
            assert!(!menu.enabled && menu.source.is_none() && !menu.translating);
            assert!(menu.edit(&s, Change::Language("en")).is_err());
            assert!(menu.edit(&s, Change::ToggleTranslation).is_err());
        }
        s.stt_engine = "canary".into();
        s.stt_language = "unknown".into();
        let menu = SpeechMenu::from_settings(&s, true);
        assert!(menu.enabled && !menu.can_translate());
        assert!(
            !menu
                .edit(&s, Change::Language("fr"))
                .unwrap()
                .translate_to_english
        );
    }

    #[test]
    fn busy_recording_rejects_both_controls_without_a_partial_save() {
        let mut s = speech();
        let admission = Admission::default();
        admission.release();
        assert!(admission.admit(Cmd::StartRecording));
        for action in [Change::ToggleTranslation, Change::Language("it")] {
            let next = SpeechMenu::from_settings(&s, true)
                .edit(&s, action)
                .unwrap();
            let result = persist_settings_update(
                &mut s,
                &next,
                None,
                Capabilities::for_status(Some("pro")),
                &admission,
                |_| panic!("busy"),
            );
            assert!(result.unwrap_err().contains("dictation"));
            assert_eq!(s, speech());
        }
    }
}
