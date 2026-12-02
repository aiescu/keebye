//! Accuracy guard for the shipped Parakeet engine on the evaluation set
//! (`tests/fixtures/stt_eval`, see `docs/stt-accuracy.md`; the clips are
//! not in the repository, `generate.sh` there builds them on a Mac).
//!
//! Needs the downloaded Parakeet v3 int8 model, so it is `#[ignore]`d:
//! `KEEBYE_MODEL_DIR=/abs/path/parakeet-v3 cargo test -p keebye --test stt_eval_fixture -- --ignored --nocapture`

#![cfg(target_os = "macos")]

use std::path::{Path, PathBuf};

use keebye_lib::model_fetch::Precision;
use keebye_lib::stt::parakeet_ort::ParakeetOrt;
use keebye_lib::stt::{trim, wer, SttEngine};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/stt_eval")
}

fn engine() -> ParakeetOrt {
    let dir = std::env::var("KEEBYE_MODEL_DIR").expect("set KEEBYE_MODEL_DIR (absolute)");
    ParakeetOrt::load(Path::new(&dir), Precision::Int8).expect("load Parakeet int8")
}

/// The case's speech as the app hands it over: `lead_ms` of silence, the
/// speech, `trail_ms` of silence, gain-normalised.
fn app_buffer(id: &str, lead_ms: usize, trail_ms: usize) -> (Vec<i16>, usize) {
    let mut reader = hound::WavReader::open(fixtures().join(format!("{id}.wav"))).expect("wav");
    let pcm: Vec<i16> = reader
        .samples::<i16>()
        .map(|s| s.expect("sample"))
        .collect();
    let mut buf = vec![0i16; lead_ms * 16];
    buf.extend_from_slice(&pcm);
    let speech_end = buf.len();
    buf.resize(buf.len() + trail_ms * 16, 0);
    (keebye_core::gain::normalize(&buf), speech_end)
}

fn cases() -> Vec<serde_json::Value> {
    let text = std::fs::read_to_string(fixtures().join("cases.json")).expect("cases.json");
    let json: serde_json::Value = serde_json::from_str(&text).expect("json");
    json["cases"].as_array().expect("cases").clone()
}

/// Errors and reference words of `text` for `case`.
fn score(case: &serde_json::Value, text: &str) -> (usize, usize) {
    let refs: Vec<&str> = case["references"]
        .as_array()
        .expect("refs")
        .iter()
        .filter_map(|r| r.as_str())
        .collect();
    wer::best_errors(&refs, text)
}

/// The shipped engine (silence trimmed) against transcribe-rs on the same
/// buffers untrimmed, on a short and a long hold. Trimming must not cost
/// accuracy, and WER must stay under a loose absolute ceiling.
#[test]
#[ignore = "requires downloaded Parakeet model in KEEBYE_MODEL_DIR"]
fn trimmed_engine_is_no_worse_than_the_raw_engine() {
    use transcribe_rs::onnx::parakeet::ParakeetModel;
    use transcribe_rs::onnx::Quantization;
    use transcribe_rs::{SpeechModel, TranscribeOptions};

    let dir = std::env::var("KEEBYE_MODEL_DIR").expect("set KEEBYE_MODEL_DIR (absolute)");
    let mut raw = ParakeetModel::load(Path::new(&dir), &Quantization::Int8).expect("load");
    let mut eng = engine();
    for (lead, trail) in [(300, 0), (500, 3_000)] {
        for lang in ["en", "ro"] {
            let (mut shipped, mut untrimmed, mut words) = (0, 0, 0);
            for case in cases().iter().filter(|c| c["lang"] == lang) {
                let id = case["id"].as_str().expect("id");
                let (buf, _) = app_buffer(id, lead, trail);
                let text = eng.transcribe(&buf).expect("transcribe");
                let f32s: Vec<f32> = buf.iter().map(|&s| f32::from(s) / 32768.0).collect();
                let raw_text = raw
                    .transcribe(&f32s, &TranscribeOptions::default())
                    .expect("raw transcribe")
                    .text;
                let (e, w) = score(case, &text);
                let (re, _) = score(case, &raw_text);
                if e + re > 0 {
                    println!("{id} trimmed [{e}] {text} | raw [{re}] {raw_text}");
                }
                shipped += e;
                untrimmed += re;
                words += w;
            }
            let rate = shipped as f64 / words as f64;
            println!(
                "lead {lead} trail {trail} {lang}: trimmed {shipped}/{words} ({:.1}%), raw {untrimmed}/{words}",
                rate * 100.0
            );
            // One word of slack: transcribe-rs's decoder flips single words
            // on sub-frame shifts (docs/stt-accuracy.md).
            assert!(shipped <= untrimmed + 1, "trimming cost accuracy");
            // Loose: the transcribe-rs decoder sometimes repeats a word ten
            // times (en06), worth 7 points on its own.
            let ceiling = if lang == "en" { 0.12 } else { 0.18 };
            assert!(rate <= ceiling, "{lang} WER {rate:.3} above {ceiling}");
        }
    }
}

#[test]
#[ignore = "requires downloaded Parakeet model in KEEBYE_MODEL_DIR"]
fn word_positions_index_the_untrimmed_buffer() {
    let mut eng = engine();
    // 1.5 s of silence first: the trim cuts most of it, positions must not
    // move with it.
    let (buf, speech_end) = app_buffer("en10", 1_500, 1_500);
    let words = eng
        .transcribe_words(&buf)
        .expect("transcribe")
        .expect("Parakeet times words");
    let first = words.first().expect("words");
    let last = words.last().expect("words");
    println!("first {:?} last {:?}", first, last);
    // The first token can be emitted on the first frame the engine sees, so
    // the first word may start up to the trim margin early, never earlier.
    assert!(
        first.start >= 1_500 * 16 - trim::MARGIN,
        "first word at {} is before the kept audio",
        first.start
    );
    assert!(
        last.end <= speech_end + 16 * 300,
        "last word ends after the speech"
    );
    assert_eq!(first.text, "I");
}

/// A Latin-only speaker never gets Cyrillic, and the command still comes
/// through: an English command in a Russian voice, which Parakeet writes as
/// Russian ("Гид Пуш, Даждашфорс, пожалуйста").
#[test]
#[ignore = "requires downloaded Parakeet model in KEEBYE_MODEL_DIR"]
fn latin_only_speaker_never_gets_cyrillic() {
    let mut reader = hound::WavReader::open(fixtures().join("cyrillic_drift.wav")).expect("wav");
    let pcm: Vec<i16> = reader
        .samples::<i16>()
        .map(|s| s.expect("sample"))
        .collect();
    let mut buf = vec![0i16; 300 * 16];
    buf.extend_from_slice(&pcm);
    let buf = keebye_core::gain::normalize(&buf);

    let mut eng = engine();
    let free = eng.transcribe(&buf).expect("transcribe");
    println!("all scripts: {free}");
    assert!(
        !keebye_core::script::is_latin(&free),
        "the fixture no longer drifts into Cyrillic; pick another"
    );

    eng.set_latin_only(true);
    let latin = eng.transcribe(&buf).expect("transcribe");
    let command = keebye_core::devtext::spoken_shell(&latin);
    println!("latin only: {latin} -> {command}");
    assert!(keebye_core::script::is_latin(&latin), "{latin}");
    // The flag comes out as one squashed word ("Dazhdashfors"), which is
    // left as heard; the command itself is recovered.
    assert!(command.starts_with("git push "), "{command}");
}

/// Writing non-Latin text out never changes an English or Romanian
/// transcript of the evaluation set.
#[test]
#[ignore = "requires downloaded Parakeet model in KEEBYE_MODEL_DIR"]
fn the_script_guard_costs_english_and_romanian_nothing() {
    let mut free = engine();
    let mut latin = engine();
    latin.set_latin_only(true);
    for case in cases() {
        let id = case["id"].as_str().expect("id");
        let (buf, _) = app_buffer(id, 300, 0);
        let a = free.transcribe(&buf).expect("transcribe");
        let b = latin.transcribe(&buf).expect("transcribe");
        assert_eq!(a, b, "{id}");
    }
}
