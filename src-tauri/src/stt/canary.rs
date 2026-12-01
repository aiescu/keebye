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

use super::SttEngine;
use crate::settings::Settings;

/// Source languages supported by Canary 1B v2 (BCP-47), mirroring transcribe-rs's
/// private `V2_LANGUAGES`. An `stt_language` outside this set is clamped to
/// English rather than handed to the model as a token it cannot map.
const CANARY_V2_LANGUAGES: &[&str] = &[
    "bg", "hr", "cs", "da", "nl", "en", "et", "fi", "fr", "de", "el", "hu", "it", "lv", "lt", "mt",
    "pl", "pt", "ro", "sk", "sl", "es", "sv", "ru", "uk",
];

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
        let (language, translate) = {
            let s = self.settings.lock().unwrap_or_else(|p| p.into_inner());
            (s.stt_language.clone(), s.translate_to_english)
        };
        self.translated = translate;
        let language = if CANARY_V2_LANGUAGES.contains(&language.as_str()) {
            language
        } else {
            "en".to_string()
        };

        // transcribe-rs wants f32 samples in [-1, 1] at 16 kHz mono.
        let samples: Vec<f32> = samples_16k_mono
            .iter()
            .map(|&s| f32::from(s) / 32768.0)
            .collect();

        let options = TranscribeOptions {
            language: Some(language),
            translate,
            ..Default::default()
        };
        let result = self
            .model
            .transcribe(&samples, &options)
            .context("Canary transcription failed")?;

        Ok(result.text.trim().to_string())
    }

    fn name(&self) -> &'static str {
        "canary-v2-int8"
    }
}
