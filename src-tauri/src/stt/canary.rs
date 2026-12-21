//! Local Canary 1B v2 (int8, ONNX Runtime) engine via the `transcribe-rs` crate.
//!
//! Unlike Parakeet (which picks the language from the audio, cannot be given
//! one — see `stt::parakeet_ort` — and can drift between languages on unclear
//! audio), Canary V2 takes an **explicit** source
//! language and can optionally translate to English in the same pass. Pinning
//! the source language is what keeps the output in one language. Both the
//! language and the translate flag are read *live* from settings on every
//! utterance, so changing your language or toggling translation takes effect on
//! the next dictation with no model reload.

use std::path::Path;
use std::sync::{Arc, Mutex};

use anyhow::Context;
use transcribe_rs::onnx::canary::CanaryModel;
use transcribe_rs::onnx::Quantization;
use transcribe_rs::{SpeechModel, TranscribeOptions};

use super::{trim, SttEngine};
use crate::settings::Settings;

/// Source languages supported by Canary 1B v2 (BCP-47), mirroring transcribe-rs's
/// private `V2_LANGUAGES`.
const CANARY_V2_LANGUAGES: &[&str] = &[
    "bg", "hr", "cs", "da", "nl", "en", "et", "fi", "fr", "de", "el", "hu", "it", "lv", "lt", "mt",
    "pl", "pt", "ro", "sk", "sl", "es", "sv", "ru", "uk",
];

/// Canary expects a primary language token, including when a system or
/// imported preference uses a locale such as `ro-RO` or `pt_BR`.
pub fn source_language(code: &str) -> Option<&'static str> {
    let mut parts = code.trim().split(['-', '_']);
    let primary = parts.next()?;
    if parts.any(|part| {
        part.is_empty() || part.len() > 8 || !part.bytes().all(|c| c.is_ascii_alphanumeric())
    }) {
        return None;
    }
    CANARY_V2_LANGUAGES
        .iter()
        .copied()
        .find(|lang| lang.eq_ignore_ascii_case(primary))
}

fn request_options(code: &str, translate: bool) -> anyhow::Result<TranscribeOptions> {
    let language =
        source_language(code).context("Choose a supported Canary source language in Settings.")?;
    anyhow::ensure!(
        !translate || language != "en",
        "Choose a non-English source language in Settings or turn off translation."
    );
    // Canary maps translate=true to an English target in the same pass.
    Ok(TranscribeOptions {
        language: Some(language.to_owned()),
        translate,
        ..Default::default()
    })
}

/// Canary 1B v2 model running on ONNX Runtime (CPU, int8). Reads the source
/// language + translate flag from the shared live settings per utterance.
pub struct CanaryOrt {
    translated: bool,
    model: CanaryModel,
    settings: Arc<Mutex<Settings>>,
}

impl CanaryOrt {
    /// Load the Canary v2 int8 model from `model_dir`.
    ///
    /// `model_dir` must contain `nemo128.onnx`, `encoder-model.int8.onnx`,
    /// `decoder-model.int8.onnx`, and `vocab.txt` — the layout produced by
    /// [`crate::model_fetch::canary_manifest`].
    pub fn load(model_dir: &Path, settings: Arc<Mutex<Settings>>) -> anyhow::Result<Self> {
        let model = CanaryModel::load(model_dir, &Quantization::Int8)
            .with_context(|| format!("loading Canary v2 model from {}", model_dir.display()))?;
        Ok(Self {
            model,
            settings,
            translated: false,
        })
    }
}

impl SttEngine for CanaryOrt {
    fn translated(&self) -> bool {
        self.translated
    }
    fn transcribe(&mut self, samples_16k_mono: &[i16]) -> anyhow::Result<String> {
        // Read the source language + translate flag live so a Settings change
        // applies on the next utterance without reloading the model.
        self.translated = false;
        let options = {
            let s = self.settings.lock().unwrap_or_else(|p| p.into_inner());
            request_options(&s.stt_language, s.translate_to_english)?
        };

        // transcribe-rs wants f32 samples in [-1, 1] at 16 kHz mono.
        let samples: Vec<f32> = speech_input(samples_16k_mono)
            .iter()
            .map(|&s| f32::from(s) / 32768.0)
            .collect();

        let result = self
            .model
            .transcribe(&samples, &options)
            .context("Canary transcription failed")?;

        let text = result.text.trim();
        self.translated = options.translate && !text.is_empty();
        Ok(text.to_owned())
    }

    fn name(&self) -> &'static str {
        "canary-v2-int8"
    }
}

/// Long quiet edges cost encoder time and can elicit stray words.
/// Keep the exact short-prompt context unless at least one full second
/// can be cut outside the speech margins.
fn speech_input(pcm: &[i16]) -> &[i16] {
    const MIN_SAVING: usize = 16_000;
    if pcm.len() <= MIN_SAVING + trim::MARGIN {
        return pcm;
    }
    let range = trim::conservative_range(pcm);
    if pcm.len() - range.len() >= MIN_SAVING {
        &pcm[range]
    } else {
        pcm
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trim_only_when_a_full_second_beyond_the_margin_can_be_saved() {
        let speech = vec![6_000; 32_000];
        let mut pcm = speech.clone();
        pcm.resize(speech.len() + trim::MARGIN + 15_999, 0);
        assert_eq!(speech_input(&pcm).len(), pcm.len());
        pcm.push(0);
        assert_eq!(speech_input(&pcm).len(), speech.len() + trim::MARGIN);
        // A normal pre-roll and release keep the exact original audio.
        let mut short = vec![0; 8_000];
        short.extend(speech);
        short.extend([0; 3_200]);
        assert_eq!(speech_input(&short).len(), short.len());
    }

    #[test]
    fn speech_after_a_pause_stays_even_if_the_last_word_is_very_quiet() {
        let mut pcm = vec![9_000; 32_000];
        pcm.extend([0; 32_000]);
        pcm.extend([40; 3_200]);
        let end = pcm.len();
        pcm.extend([0; 32_000]);
        let input = speech_input(&pcm);
        assert_eq!(input.len(), end + trim::MARGIN);
        assert_eq!(input[end - 1], 40);
    }

    #[test]
    fn a_locale_pins_the_actual_source_for_transcription_and_translation() {
        for code in ["ro", "RO", "ro-RO", " ro_MD "] {
            assert_eq!(source_language(code), Some("ro"));
            for translate in [false, true] {
                let options = request_options(code, translate).unwrap();
                assert_eq!(options.language.as_deref(), Some("ro"));
                assert_eq!(options.translate, translate);
            }
        }
        for &code in CANARY_V2_LANGUAGES {
            assert_eq!(source_language(code), Some(code));
            let options = request_options(code, false).unwrap();
            assert_eq!(options.language.as_deref(), Some(code));
            assert!(!options.translate);
        }
    }

    #[test]
    fn invalid_sources_and_english_translation_never_silently_decode_in_english() {
        for code in ["", "auto", "ja-JP", "ro-", "ro--RO", "ro en", "en/ro"] {
            assert_eq!(source_language(code), None);
            for translate in [false, true] {
                let error = request_options(code, translate).unwrap_err();
                assert!(error.to_string().contains("Settings"));
            }
        }
        assert!(request_options("EN-US", true).is_err());
        assert!(!request_options("en-US", false).unwrap().translate);
    }

    /// Generate or copy tests/fixtures/stt_eval WAVs, then run with
    /// KEEBYE_CANARY_DIR pointing to the local v2 int8 model. The same loaded
    /// model must switch both ways without carrying over the previous target.
    #[test]
    #[ignore = "requires local Canary weights and the four Romanian speech fixtures"]
    fn canary_translates_romanian_to_english() -> anyhow::Result<()> {
        let model = std::env::var("KEEBYE_CANARY_DIR")?;
        let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/stt_eval");
        let settings = Arc::new(Mutex::new(Settings {
            stt_language: "ro-RO".into(),
            ..Settings::default()
        }));
        let mut engine = CanaryOrt::load(Path::new(&model), settings.clone())?;
        for (id, source, english) in [
            ("ro01", "mâine", "tomorrow"),
            ("ro02", "vineri", "friday"),
            ("ro07", "săptămâna", "week"),
            ("ro09", "parc", "park"),
        ] {
            let mut reader = hound::WavReader::open(fixtures.join(format!("{id}.wav")))?;
            assert_eq!(reader.spec().sample_rate, 16_000);
            assert_eq!(reader.spec().channels, 1);
            let pcm = reader.samples::<i16>().collect::<Result<Vec<_>, _>>()?;
            let pcm = keebye_core::gain::normalize(&pcm);
            for (translate, expected) in [(false, source), (true, english)] {
                settings.lock().unwrap().translate_to_english = translate;
                let text = engine.transcribe(&pcm)?;
                assert_eq!(engine.translated(), translate);
                assert!(
                    text.to_lowercase().contains(expected),
                    "{id}: expected {expected} in {text}"
                );
            }
        }
        settings.lock().unwrap().stt_language = "auto".into();
        assert!(engine.transcribe(&[]).is_err());
        assert!(!engine.translated());
        Ok(())
    }
}
