//! Fixture test for the local Parakeet STT engine.
//!
//! Requires the downloaded Parakeet v3 model (see `src-tauri/README-models.md`),
//! so it is `#[ignore]`d by default. Run locally with:
//! `KEEBYE_MODEL_DIR=models/parakeet-v3 cargo test -p keebye --test stt_fixture -- --ignored --nocapture`

#![cfg(target_os = "macos")]

use std::path::Path;

use keebye_lib::model_fetch::Precision;
use keebye_lib::stt::parakeet_ort::ParakeetOrt;
use keebye_lib::stt::SttEngine;

#[test]
#[ignore = "requires downloaded Parakeet model in KEEBYE_MODEL_DIR"]
fn transcribes_known_fixture() {
    transcribe_fixture("KEEBYE_MODEL_DIR", Precision::Int8);
}

#[test]
#[ignore = "requires the December Parakeet model in KEEBYE_DECEMBER_DIR"]
fn transcribes_december_fixture() {
    transcribe_fixture("KEEBYE_DECEMBER_DIR", Precision::Int8Dec2026);
}

fn transcribe_fixture(variable: &str, precision: Precision) {
    let model_dir =
        std::env::var(variable).unwrap_or_else(|_| panic!("set {variable} to the model directory"));

    // Read the 16 kHz mono i16 fixture WAV synthesized by `say` + `afconvert`.
    let wav_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/harvard_16k.wav");
    let mut reader = hound::WavReader::open(&wav_path)
        .unwrap_or_else(|e| panic!("open fixture {}: {e}", wav_path.display()));
    let spec = reader.spec();
    assert_eq!(spec.sample_rate, 16_000, "fixture must be 16 kHz");
    assert_eq!(spec.channels, 1, "fixture must be mono");
    let samples: Vec<i16> = reader
        .samples::<i16>()
        .collect::<Result<_, _>>()
        .expect("read i16 samples");

    let mut eng = ParakeetOrt::load(Path::new(&model_dir), precision).expect("load Parakeet model");
    let expected_name = if cfg!(feature = "accel") {
        "parakeet-coreml"
    } else {
        "parakeet-ort"
    };
    assert_eq!(eng.name(), expected_name);

    let text = eng
        .transcribe(&samples)
        .expect("transcribe fixture")
        .to_lowercase();
    println!("transcript: {text}");
    assert!(
        text.contains("fox") && text.contains("dog"),
        "expected content words in transcript, got: {text}"
    );

    let words = eng
        .transcribe_words(&samples)
        .unwrap()
        .expect("timed words");
    assert!(words
        .iter()
        .any(|word| word.text.to_lowercase().contains("fox")));
    assert!(words
        .iter()
        .any(|word| word.text.to_lowercase().contains("dog")));
    assert!(words.iter().all(|word| word.start <= word.end));
    assert!(words.windows(2).all(|pair| pair[0].start <= pair[1].start));
}
