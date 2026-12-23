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
use transcribe_rs::TranscribeOptions;

use keebye_core::{gain, segment, vad};

use super::{parts::LIMIT as PART_LIMIT, trim, SttEngine};
use crate::settings::Settings;

/// Source languages supported by Canary 1B v2 (BCP-47), mirroring transcribe-rs's
/// private `V2_LANGUAGES`.
pub(crate) const CANARY_V2_LANGUAGES: &[(&str, &str)] = &[
    ("bg", "Bulgarian"),
    ("hr", "Croatian"),
    ("cs", "Czech"),
    ("da", "Danish"),
    ("nl", "Dutch"),
    ("en", "English"),
    ("et", "Estonian"),
    ("fi", "Finnish"),
    ("fr", "French"),
    ("de", "German"),
    ("el", "Greek"),
    ("hu", "Hungarian"),
    ("it", "Italian"),
    ("lv", "Latvian"),
    ("lt", "Lithuanian"),
    ("mt", "Maltese"),
    ("pl", "Polish"),
    ("pt", "Portuguese"),
    ("ro", "Romanian"),
    ("ru", "Russian"),
    ("sk", "Slovak"),
    ("sl", "Slovenian"),
    ("es", "Spanish"),
    ("sv", "Swedish"),
    ("uk", "Ukrainian"),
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
        .find_map(|&(code, _)| code.eq_ignore_ascii_case(primary).then_some(code))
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

mod decoder;
mod tokens;

pub struct CanaryOrt {
    translated: bool,
    model: decoder::Decoder,
    settings: Arc<Mutex<Settings>>,
}

impl CanaryOrt {
    /// Load the Canary v2 int8 model from `model_dir`.
    ///
    /// `model_dir` must contain `nemo128.onnx`, `encoder-model.int8.onnx`,
    /// `decoder-model.int8.onnx`, and `vocab.txt` — the layout produced by
    /// [`crate::model_fetch::canary_manifest`].
    pub fn load(model_dir: &Path, settings: Arc<Mutex<Settings>>) -> anyhow::Result<Self> {
        super::shared_cpu_pool();
        let model = decoder::Decoder::load(model_dir)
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

        // A single settings snapshot covers every part, without holding the
        // settings lock across any model calls.
        let text = transcribe_parts(samples_16k_mono, options.translate, |pcm| {
            self.model.transcribe(&model_input(pcm), &options)
        })?;
        self.translated = options.translate && !text.is_empty();
        Ok(text)
    }

    fn name(&self) -> &'static str {
        "canary-v2-int8"
    }
}

/// One part of a recording, as the model hears it.
///
/// From a second or two of room noise Canary makes up a word ("Yeah.", "Thank
/// you."), but not from three seconds of audio. A stray press is filled up
/// with silence to that length. A real short phrase could lose its words that
/// way, so anything that may be one stays as it is.
fn model_input(pcm: &[i16]) -> Vec<f32> {
    const ENOUGH: usize = 3 * 16_000;
    let speech = speech_input(pcm);
    let mut input: Vec<_> = speech.iter().map(|&s| f32::from(s) / 32768.0).collect();
    if input.len() < ENOUGH && !segment::may_hold_a_word(speech) {
        input.resize(ENOUGH, 0.0);
    }
    input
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

// Canary 1B v2 has 1,024 decoder positions including nine prompt tokens.
// transcribe-rs 0.3.11 returns partial text without an error at that limit.
// Bound the audio per pass and leave ordinary dictation in one piece.
const CUT_FRAME: usize = 1_600; // 100 ms

fn next_part(pcm: &[i16], translating: bool) -> usize {
    if pcm.len() <= PART_LIMIT {
        return pcm.len();
    }
    // Keep at least ten seconds of context for the final part.
    let late_cut = || {
        let end = PART_LIMIT.min(pcm.len() - 10 * 16_000);
        let start = end - 15 * 16_000;
        start + quiet_cut(&pcm[start..end])
    };

    // Even below the token limit, long passes can skip a whole sentence.
    // With room for two 30s windows, prefer a clean break at 20–30s.
    const TARGET: usize = 30 * 16_000;
    // Translation needs more of the surrounding sentence. On the same
    // audio, the earlier break could reverse a correctly recognized term.
    if translating || pcm.len() < 2 * TARGET {
        return late_cut();
    }
    let frame = |at: usize| &pcm[at - CUT_FRAME / 2..at + CUT_FRAME / 2];
    let start = 20 * 16_000;
    let early = start + quiet_cut(&pcm[start..TARGET]);
    if gain::is_silent(frame(early)) {
        return early;
    }
    let late = late_cut();
    if !gain::is_silent(frame(late)) && vad::rms(frame(early)) < vad::rms(frame(late)) {
        early
    } else {
        late
    }
}

fn quiet_cut(window: &[i16]) -> usize {
    if let Some(pause) = segment::pause_start(window) {
        // A qualifying pause lasts at least 500 ms.
        // A quiet voice after a loud one can also cross the relative
        // threshold. Confirm the midpoint with the absolute floor.
        let middle = pause + 16_000 / 4;
        if gain::is_silent(&window[middle - CUT_FRAME / 2..middle + CUT_FRAME / 2]) {
            return middle;
        }
    }
    // Continuous speech: choose the quietest 100 ms near the boundary.
    let quietest = window
        .chunks_exact(CUT_FRAME)
        .enumerate()
        .map(|(index, frame)| (index, vad::rms(frame)))
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map_or(0, |(index, _)| index);
    quietest * CUT_FRAME + CUT_FRAME / 2
}

fn transcribe_parts(
    samples: &[i16],
    translating: bool,
    mut decode: impl FnMut(&[i16]) -> anyhow::Result<String>,
) -> anyhow::Result<String> {
    // The session displays the outer error. Keep paths, partial text and
    // runtime details private, even if they wrap a known decoder stop.
    let decode = |pcm: &[i16]| {
        decode(pcm).map_err(|error| match error.downcast::<tokens::Interrupted>() {
            Ok(stop) => stop.into(),
            Err(error) => error.context("Canary transcription failed"),
        })
    };
    super::parts::transcribe("Canary", samples, |pcm| next_part(pcm, translating), decode)
}

#[cfg(test)]
mod tests {
    use super::*;
    const SECOND: usize = 16_000;

    #[test]
    fn short_utterances_stay_whole_and_long_parts_cover_every_sample_once() {
        for n in [
            0,
            40 * SECOND,
            PART_LIMIT,
            PART_LIMIT + 1,
            125 * SECOND + 53,
            302 * SECOND,
        ] {
            let pcm = vec![2400i16; n];
            for translating in [false, true] {
                let mut cursor = 0;
                let mut calls = 0;
                let text = transcribe_parts(&pcm, translating, |part| {
                    assert!(part.len() <= PART_LIMIT);
                    assert_eq!(part.as_ptr(), pcm[cursor..].as_ptr());
                    if n > PART_LIMIT {
                        assert!(part.len() >= 10 * SECOND);
                    }
                    cursor += part.len();
                    calls += 1;
                    Ok(format!("part{calls}"))
                })
                .unwrap();
                assert_eq!(cursor, n);
                if n <= PART_LIMIT {
                    assert_eq!(calls, 1);
                }
                assert_eq!(
                    text,
                    (1..=calls)
                        .map(|i| format!("part{i}"))
                        .collect::<Vec<_>>()
                        .join(" ")
                );
            }
        }
    }

    #[test]
    fn long_audio_prefers_a_pause_then_a_quiet_syllable_boundary() {
        let mut pcm = vec![6000; 125 * SECOND];
        let point = PART_LIMIT - 4 * SECOND;
        pcm[point..point + SECOND].fill(0);
        let cut = next_part(&pcm, false);
        assert!(cut >= point + SECOND / 4 && cut <= point + 3 * SECOND / 4);
        pcm[point..point + SECOND].fill(6000);
        pcm[point..point + SECOND / 5].fill(240);
        let cut = next_part(&pcm, false);
        assert!(cut > point && cut < point + SECOND / 5);
    }

    #[test]
    fn prefer_an_early_clean_break_when_two_full_windows_remain() {
        let mut pcm = vec![6_000; 60 * SECOND];
        let early = 25 * SECOND..26 * SECOND;
        let late = 40 * SECOND..41 * SECOND;
        pcm[early.clone()].fill(0);
        pcm[late.clone()].fill(0);
        assert!(early.contains(&next_part(&pcm, false)));
        assert!(late.contains(&next_part(&pcm, true)));
        // Keep the existing final split when less than two windows remain.
        assert!(late.contains(&next_part(&pcm[..pcm.len() - 1], false)));
        // A quiet syllable is not a clean break.
        pcm[early].fill(120);
        assert!(late.contains(&next_part(&pcm, false)));
    }

    #[test]
    fn choose_the_quieter_window_during_continuous_speech() {
        let mut pcm = vec![6_000; 90 * SECOND];
        let early = 25 * SECOND..26 * SECOND;
        let late = 40 * SECOND..41 * SECOND;
        pcm[early.clone()].fill(120);
        pcm[late.clone()].fill(240);
        assert!(early.contains(&next_part(&pcm, false)));
        pcm[early].fill(320);
        assert!(late.contains(&next_part(&pcm, false)));
    }

    #[test]
    fn prefer_a_brief_gap_over_a_long_but_audible_quiet_word() {
        let mut pcm = vec![6_000; 80 * SECOND];
        let gap = PART_LIMIT - 6 * SECOND;
        pcm[gap..gap + SECOND / 5].fill(0);
        pcm[PART_LIMIT - 3 * SECOND..PART_LIMIT - 2 * SECOND].fill(240);
        let cut = next_part(&pcm, false);
        assert!(cut > gap && cut < gap + SECOND / 5);
    }

    #[test]
    fn a_long_dead_microphone_gap_does_not_invent_words_or_lose_the_last_name() {
        let mut pcm = vec![0; 180 * SECOND];
        pcm[..5 * SECOND].fill(5400);
        pcm[175 * SECOND..].fill(-5400);
        let text = transcribe_parts(&pcm, false, |part| {
            assert!(part.contains(&5400) || part.contains(&-5400));
            Ok(if part.contains(&5400) {
                "Call".into()
            } else {
                "Ana.".into()
            })
        })
        .unwrap();
        assert_eq!(text, "Call Ana.");
    }

    #[test]
    fn a_failed_or_blank_voiced_part_cannot_leave_a_partial_instruction() {
        for blank in [false, true] {
            let pcm = vec![5200; PART_LIMIT + SECOND];
            let mut first = true;
            let result = transcribe_parts(&pcm, false, |_| {
                if std::mem::take(&mut first) {
                    Ok("Send".into())
                } else if blank {
                    Ok(" ".into())
                } else {
                    anyhow::bail!("decoder error")
                }
            });
            assert!(result.is_err());
        }
    }

    #[test]
    fn a_long_pause_does_not_lose_the_dictation() {
        use super::super::parts::takes;
        let text = |part: &[i16]| {
            let words: Vec<_> = takes::heard(part).into_iter().map(|(w, _)| w).collect();
            words.join(" ")
        };
        for translating in [false, true] {
            for (name, pcm, expected) in takes::with_pauses() {
                let out = transcribe_parts(&pcm, translating, |p| Ok(text(p)));
                assert_eq!(out.expect(name), expected, "{name}, {translating}");
            }
            let quiet = transcribe_parts(&takes::room(100.0), translating, |_| Ok(String::new()));
            assert_eq!(quiet.unwrap(), "");
            for level in [1.0, 0.35, 0.15] {
                let pcm = takes::with_quieter_speaker(level);
                let out = transcribe_parts(&pcm, translating, |p| Ok(text(p)));
                assert!(out.is_err(), "{level}: {out:?}");
            }
        }
    }

    #[test]
    fn interrupted_decoding_shows_a_retry_without_disclosing_a_prefix_or_runtime_details() {
        let pcm = vec![5200; PART_LIMIT + SECOND];
        for translating in [false, true] {
            let mut tokens = tokens::Tokens::default();
            let scores = [2.0, 0.0];
            for _ in 0..8 {
                tokens.next(&scores, 1).unwrap();
            }
            for (cause, expected) in [
                (
                    tokens.next(&scores, 1).unwrap_err(),
                    "Canary repeated itself. Try shorter phrases.",
                ),
                (
                    tokens.next(&[f32::NAN], 0).unwrap_err(),
                    "Canary stopped early. Try shorter phrases.",
                ),
                (
                    tokens::Interrupted::Limit.into(),
                    "Result too long. Try shorter phrases.",
                ),
                (
                    anyhow::anyhow!("Canary repeated itself. Try shorter phrases."),
                    "Canary transcription failed",
                ),
            ] {
                let mut parts = [
                    Ok("Send this incomplete task".to_string()),
                    Err(cause.context("private/path/to/model")),
                ]
                .into_iter();
                let error =
                    transcribe_parts(&pcm, translating, |_| parts.next().unwrap()).unwrap_err();
                assert_eq!(
                    keebye_core::session::engine_failed(&error),
                    format!("Couldn't transcribe: {expected}")
                );
            }
        }
    }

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
    fn a_press_without_speech_gets_silence_and_a_short_phrase_stays_as_it_is() {
        use super::super::parts::takes::{room, voice, CALL};
        let press = room(1.0);
        let input = model_input(&press);
        assert_eq!(input.len(), 3 * SECOND);
        assert!(input[press.len()..].iter().all(|sample| *sample == 0.0));
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/harvard_16k.wav");
        let mut spoken = hound::WavReader::open(path).unwrap();
        let sentence: Vec<_> = spoken.samples::<i16>().map(Result::unwrap).collect();
        assert!(sentence.len() < 3 * SECOND);
        let word = [room(0.5), voice(CALL, 0.2), room(0.1)].concat();
        // Three seconds of the room alone need no help.
        for whole in [sentence, word, room(3.0), room(20.0)] {
            assert_eq!(model_input(&whole).len(), whole.len());
        }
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
        for &(code, _) in CANARY_V2_LANGUAGES {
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
