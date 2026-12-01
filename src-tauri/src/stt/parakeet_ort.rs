//! Local Parakeet-TDT v3 (int8, ONNX Runtime) engine via the `transcribe-rs` crate.
//!
//! The default build runs on the pure-CPU execution provider. Building with the
//! `accel` feature selects Apple CoreML (Neural Engine / GPU / CPU) instead —
//! same model, same engine, different ORT execution provider. Selection is
//! build-time: there is no runtime cross-fallback between the two.
//!
//! ## What this engine cannot be told
//!
//! Checked against transcribe-rs 0.3.11 and the v3 model files, so nobody
//! has to check again or is tempted to fake it:
//!
//! - **No word list.** There is no hot-word, phrase-boost or prompt
//!   parameter. `ParakeetParams` has two fields, `language` and
//!   `timestamp_granularity`, and decoding is a private greedy loop that
//!   takes the single most likely token at each step. Names are therefore
//!   corrected after the fact, in `keebye_core::hints`.
//! - **No language.** `ParakeetParams::language` is documented as unused and
//!   is never read; `transcribe_raw` ignores `TranscribeOptions` altogether.
//!   The decoder graph has five inputs (`encoder_outputs`, `targets`,
//!   `target_length` and two recurrent states) and none of them is a prompt.
//!   The vocabulary does contain language tokens such as `<|en|>`, but only
//!   because it is shared with Canary: this transducer was trained to pick
//!   the language from the audio and was never conditioned on one. So the
//!   `stt_language` setting does nothing here, and English speech that the
//!   model takes for another language cannot be pinned back from outside.
//!   Canary takes an explicit language (see `stt::canary`).
//!
//!   What *can* be pinned is the writing system. When every language in the
//!   `languages` setting is written in Latin letters (English, Romanian…),
//!   Cyrillic or Greek in the transcript is written out in Latin letters
//!   ([`ParakeetOrt::with_settings`], `keebye_core::script::to_latin`): the
//!   owner's "git push dash dash force", heard as Russian ("Гит пуш даш даш
//!   форс"), is typed as "Git push dash dash fors". Masking the non-Latin
//!   tokens during decoding was measured too ([`ParakeetOrt::set_latin_mask`])
//!   and lost the words instead ("Push, Das, Fors, 12"); see
//!   `docs/stt-accuracy.md`.

use std::path::Path;
use std::sync::{Arc, Mutex};

use super::parakeet_tdt::TdtParakeet;
use anyhow::Context;
use keebye_core::segment::Word;

use super::{trim, SttEngine};
use crate::model_fetch::Precision;
use crate::settings::Settings;

/// Parakeet-TDT v3 model running on ONNX Runtime (CPU). Precision (int8 vs
/// fp32) is chosen at load time via [`ParakeetOrt::load`].
pub struct ParakeetOrt {
    model: TdtParakeet,
    /// Read before each transcription for the `languages` setting; `None`
    /// keeps every script (and [`ParakeetOrt::set_latin_only`] decides).
    settings: Option<Arc<Mutex<Settings>>>,
    /// Write non-Latin letters out in Latin ones; follows `settings` when
    /// there are settings.
    latin_only: bool,
}

impl ParakeetOrt {
    /// Load the Parakeet v3 model from `model_dir` at the requested precision.
    ///
    /// For [`Precision::Int8`], `model_dir` must contain
    /// `encoder-model.int8.onnx`, `decoder_joint-model.int8.onnx`,
    /// `nemo128.onnx`, and `vocab.txt`. For [`Precision::Fp32`] it must contain
    /// the unsuffixed `encoder-model.onnx` (+ its `encoder-model.onnx.data`
    /// external-weights sidecar), `decoder_joint-model.onnx`, and the same
    /// shared `nemo128.onnx` / `vocab.txt`.
    pub fn load(model_dir: &Path, precision: Precision) -> anyhow::Result<Self> {
        // Build-time accelerator selection: force the Apple CoreML execution
        // provider before the ORT session is created. Must run before
        // `ParakeetModel::load`, which builds the session from the global
        // accelerator preference. Without the `accel` feature this stays on the
        // default CPU provider.
        #[cfg(feature = "accel")]
        transcribe_rs::set_ort_accelerator(transcribe_rs::OrtAccelerator::CoreMl);

        // Keebye's own TDT decoder (stt::parakeet_tdt) over the same ONNX
        // files: int8 picks the `.int8.onnx` pair, fp32 the unsuffixed one.
        let model =
            TdtParakeet::load(model_dir, precision == Precision::Int8).with_context(|| {
                format!(
                    "loading Parakeet {precision:?} model from {}",
                    model_dir.display()
                )
            })?;
        Ok(Self {
            model,
            settings: None,
            latin_only: false,
        })
    }

    /// Follow the `languages` setting live: Latin letters only while every
    /// language in it is written in Latin letters.
    pub fn with_settings(mut self, settings: Arc<Mutex<Settings>>) -> Self {
        self.settings = Some(settings);
        self
    }

    /// Latin letters only, for an engine without settings (evaluation).
    pub fn set_latin_only(&mut self, on: bool) {
        self.latin_only = on;
    }

    /// Mask non-Latin tokens while decoding (evaluation only: measured
    /// worse than writing them out, see the module docs).
    pub fn set_latin_mask(&mut self, on: bool) {
        self.model.set_latin_only(on);
    }

    fn follow_languages(&mut self) {
        if let Some(settings) = &self.settings {
            let s = settings.lock().unwrap_or_else(|p| p.into_inner());
            self.latin_only = keebye_core::script::latin_only(&s.languages);
        }
    }

    /// `text` as it may be typed for this speaker.
    fn in_script(&self, text: &str) -> String {
        match self.latin_only && !keebye_core::script::is_latin(text) {
            true => keebye_core::script::to_latin(text),
            false => text.to_string(),
        }
    }
}

impl SttEngine for ParakeetOrt {
    fn transcribe(&mut self, samples_16k_mono: &[i16]) -> anyhow::Result<String> {
        self.follow_languages();
        // Long silence before and after the speech only costs time and
        // invites stray words (see `stt::trim`).
        let speech = &samples_16k_mono[trim::speech_range(samples_16k_mono)];
        // transcribe-rs wants f32 samples in [-1, 1] at 16 kHz mono.
        let samples: Vec<f32> = speech.iter().map(|&s| f32::from(s) / 32768.0).collect();

        let text = self
            .model
            .transcribe(&samples)
            .context("Parakeet transcription failed")?;
        Ok(self.in_script(text.trim()))
    }

    fn transcribe_words(&mut self, samples_16k_mono: &[i16]) -> anyhow::Result<Option<Vec<Word>>> {
        self.follow_languages();
        // Trimmed as in `transcribe`; word positions are moved back by the
        // cut so they still index `samples_16k_mono`.
        let range = trim::speech_range(samples_16k_mono);
        let offset = range.start;
        let samples: Vec<f32> = samples_16k_mono[range]
            .iter()
            .map(|&s| f32::from(s) / 32768.0)
            .collect();
        let words = self
            .model
            .transcribe_words(&samples)
            .context("Parakeet transcription failed")?;
        // Timings come back in seconds and can dip below zero by the padding.
        let at = |secs: f32| offset + (secs.max(0.0) * 16_000.0) as usize;
        Ok(Some(
            words
                .into_iter()
                .map(|w| Word {
                    text: self.in_script(w.text.trim()),
                    start: at(w.start),
                    end: at(w.end),
                })
                .collect(),
        ))
    }

    fn name(&self) -> &'static str {
        if cfg!(feature = "accel") {
            "parakeet-coreml"
        } else {
            "parakeet-ort"
        }
    }
}
