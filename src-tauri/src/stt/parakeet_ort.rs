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
use keebye_core::{
    segment::{self, Word},
    vad,
};

use super::{parts, tdt::TimedWord, trim, SttEngine};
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
    /// For either int8 export, `model_dir` must contain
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
            TdtParakeet::load(model_dir, precision != Precision::Fp32).with_context(|| {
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
}

/// Retain at least ten seconds for the final part. Choose the middle of
/// the quietest 200 ms, measured by its loudest 20 ms frame. A single
/// brief dropout inside a word should not win over a natural pause.
fn quiet_boundary(pcm: &[i16]) -> usize {
    const SECOND: usize = 16_000;
    const FRAME: usize = SECOND / 50;
    const WINDOW: usize = 10;
    debug_assert!(pcm.len() > parts::LIMIT);
    let start = 18 * SECOND;
    let end = (pcm.len() - 10 * SECOND).min(36 * SECOND);
    let levels: Vec<_> = pcm[start..end].chunks_exact(FRAME).map(vad::rms).collect();
    let peak = |window: &[f32]| window.iter().copied().fold(0., f32::max);
    let index = levels
        .windows(WINDOW)
        .enumerate()
        .min_by(|a, b| peak(a.1).total_cmp(&peak(b.1)))
        .map_or(0, |(index, _)| index);
    start + (index + WINDOW / 2) * FRAME
}

/// Use the same language preference for every part of this recording.
fn in_script(latin_only: bool, text: &str) -> String {
    if latin_only && !keebye_core::script::is_latin(text) {
        keebye_core::script::to_latin(text)
    } else {
        text.to_owned()
    }
}

fn as_f32(pcm: &[i16]) -> Vec<f32> {
    pcm.iter().map(|&s| f32::from(s) / 32768.0).collect()
}

fn timed_parts(
    pcm: &[i16],
    mut decode: impl FnMut(&[i16]) -> anyhow::Result<Vec<TimedWord>>,
    latin_only: bool,
) -> anyhow::Result<Vec<Word>> {
    let mut result = Vec::new();
    for (offset, part) in parts::voiced(pcm, quiet_boundary) {
        let range = trim::speech_range(part);
        let start = offset + range.start;
        let words = decode(&part[range])?;
        anyhow::ensure!(
            pcm.len() <= parts::LIMIT
                || words.iter().any(|w| !w.text.trim().is_empty())
                || !segment::holds_speech(part, pcm),
            parts::missed("Parakeet")
        );
        // Model padding can put a timestamp outside the part. Keep all
        // positions in the original sample coordinates, even across gaps.
        let at = |secs: f32| (start + (secs.max(0.0) * 16_000.0) as usize).min(offset + part.len());
        result.extend(words.into_iter().map(|w| Word {
            text: in_script(latin_only, w.text.trim()),
            start: at(w.start),
            end: at(w.end),
        }));
    }
    Ok(result)
}

impl SttEngine for ParakeetOrt {
    fn transcribe(&mut self, samples_16k_mono: &[i16]) -> anyhow::Result<String> {
        self.follow_languages();
        parts::transcribe("Parakeet", samples_16k_mono, quiet_boundary, |part| {
            let speech = &part[trim::speech_range(part)];
            let text = self
                .model
                .transcribe(&as_f32(speech))
                .context("Parakeet transcription failed")?;
            Ok(in_script(self.latin_only, text.trim()))
        })
    }

    fn transcribe_words(&mut self, samples_16k_mono: &[i16]) -> anyhow::Result<Option<Vec<Word>>> {
        self.follow_languages();
        timed_parts(
            samples_16k_mono,
            |part| {
                self.model
                    .transcribe_words(&as_f32(part))
                    .context("Parakeet transcription failed")
            },
            self.latin_only,
        )
        .map(Some)
    }

    fn name(&self) -> &'static str {
        if cfg!(feature = "accel") {
            "parakeet-coreml"
        } else {
            "parakeet-ort"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const SECOND: usize = 16_000;

    #[test]
    fn short_takes_use_one_call_and_no_cut() {
        for n in [0, 1, parts::LIMIT - 1, parts::LIMIT] {
            let pcm = vec![0; n];
            let mut calls = 0;
            let out = parts::transcribe(
                "Parakeet",
                &pcm,
                |_| panic!("unexpected cut"),
                |p| {
                    calls += 1;
                    assert_eq!(p.len(), n);
                    Ok("single".to_owned())
                },
            )
            .unwrap();
            assert_eq!(calls, 1);
            assert_eq!(out, "single");
        }
    }

    #[test]
    fn a_quiet_phrase_boundary_beats_a_short_dropout() {
        let mut pcm = vec![5500; 46 * SECOND];
        pcm[21 * SECOND..21 * SECOND + SECOND / 10].fill(0);
        pcm[30 * SECOND..30 * SECOND + SECOND / 5].fill(120);
        // Keep enough context at the end, even if the last seconds are silent.
        pcm[37 * SECOND..].fill(0);
        assert_eq!(quiet_boundary(&pcm), 30 * SECOND + SECOND / 10);
    }

    #[test]
    fn every_sample_in_continuous_speech_is_covered_once() {
        for n in [
            parts::LIMIT + 1,
            60 * SECOND,
            100 * SECOND + 127,
            300 * SECOND,
        ] {
            let pcm = vec![620; n];
            let mut cursor = 0;
            for (offset, p) in parts::voiced(&pcm, quiet_boundary) {
                assert_eq!(offset, cursor);
                assert!((10 * SECOND..=parts::LIMIT).contains(&p.len()));
                assert_eq!(p.as_ptr(), pcm[offset..].as_ptr());
                cursor += p.len();
            }
            assert_eq!(cursor, n);
        }
    }

    #[test]
    fn long_silence_uses_original_time_and_never_asks_the_model_for_text() {
        let mut pcm = vec![0; 112 * SECOND];
        pcm[..SECOND].fill(2500);
        pcm[111 * SECOND..].fill(-2500);
        let mut spans = Vec::new();
        let words = timed_parts(
            &pcm,
            |part| {
                assert_eq!(part.len(), SECOND + trim::MARGIN);
                spans.push(part[0]);
                let (word, start) = if part[0] == 2500 {
                    ("Call", -0.5)
                } else {
                    ("Ana.", 0.3)
                };
                Ok(vec![TimedWord {
                    text: word.into(),
                    start,
                    end: start + 1.,
                }])
            },
            false,
        )
        .unwrap();
        assert_eq!(spans, [2500, 0]);
        assert_eq!(words[0].start, 0);
        assert_eq!(words[1].start, 111 * SECOND);
        assert_eq!(words[1].end, pcm.len());
    }

    #[test]
    fn never_use_incomplete_long_words_or_plain_text_as_a_task() {
        let pcm = vec![1280; 70 * SECOND];
        let mut first = true;
        assert!(parts::transcribe("Parakeet", &pcm, quiet_boundary, |_| {
            Ok(if std::mem::take(&mut first) {
                "Publish it."
            } else {
                " "
            }
            .into())
        })
        .is_err());
        assert!(timed_parts(&pcm, |_| Ok(vec![]), false).is_err());
    }

    fn timed(part: &[i16]) -> Vec<TimedWord> {
        parts::takes::heard(part)
            .into_iter()
            .map(|(word, at)| TimedWord {
                text: word.into(),
                start: at as f32 / SECOND as f32,
                end: (at + SECOND) as f32 / SECOND as f32,
            })
            .collect()
    }

    fn text(part: &[i16]) -> String {
        timed(part)
            .into_iter()
            .map(|w| w.text)
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn a_long_pause_does_not_lose_the_dictation() {
        for (name, pcm, expected) in parts::takes::with_pauses() {
            let out = parts::transcribe("Parakeet", &pcm, quiet_boundary, |p| Ok(text(p)));
            assert_eq!(out.expect(name), expected, "{name}");

            let words = timed_parts(&pcm, |p| Ok(timed(p)), false).expect(name);
            assert_eq!(segment::text(&words), expected, "{name}");
            // Positions still refer to the original recording.
            for word in &words {
                let start = parts::takes::heard(&pcm)
                    .into_iter()
                    .find(|(w, _)| *w == word.text)
                    .unwrap()
                    .1;
                assert!(word.start.abs_diff(start) <= 1, "{name}: {word:?}");
            }
        }
    }

    #[test]
    fn a_spoken_part_without_words_fails_however_quiet_it_is() {
        for level in [1.0, 0.35, 0.15] {
            let pcm = parts::takes::with_quieter_speaker(level);
            let out = parts::transcribe("Parakeet", &pcm, quiet_boundary, |p| Ok(text(p)));
            assert!(out.is_err(), "{level}: {out:?}");
            let words = timed_parts(&pcm, |p| Ok(timed(p)), false);
            assert!(words.is_err(), "{level}: {words:?}");
        }
    }

    #[test]
    fn no_words_in_a_quiet_room_is_not_an_engine_failure() {
        let nothing =
            |pcm: &[i16]| parts::transcribe("Parakeet", pcm, quiet_boundary, |_| Ok(String::new()));
        // The session answers an empty text with "No words recognised".
        assert_eq!(nothing(&parts::takes::room(100.0)).unwrap(), "");
        // A voice that no part gave words for was missed. Sentences kept
        // earlier in the recording must not pass for all of it.
        let voice = [parts::takes::voice(2_000, 3.0), parts::takes::room(100.0)].concat();
        assert!(nothing(&voice).is_err());
    }
}
