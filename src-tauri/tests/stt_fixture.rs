//! CPU smoke tests with actual model weights and no microphone.
//! Set KEEBYE_MODEL_DIR, KEEBYE_DECEMBER_DIR, KEEBYE_CANARY_DIR
//! and KEEBYE_CANARY_DECEMBER_DIR, then run
//! cargo test -p keebye --test stt_fixture -- --ignored --test-threads=1
//! or select one test by name. See fixtures/README.md for audio credits.

use std::path::Path;

use keebye_lib::model_fetch::Precision;
use keebye_lib::settings::Settings;
use keebye_lib::stt::canary::CanaryOrt;
use keebye_lib::stt::parakeet_ort::ParakeetOrt;
use keebye_lib::stt::SttEngine;
use std::sync::{Arc, Mutex};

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

    let samples = fixture();
    let mut eng = ParakeetOrt::load(Path::new(&model_dir), precision).expect("load Parakeet model");
    check_parakeet(&mut eng, &samples);
    let ro = romanian();
    let text = eng.transcribe(&ro).expect("transcribe Romanian");
    check_romanian(&text);
    // A previous Windows CPU run returned an empty first result on the
    // December export. Check both cold and warm runs after switching language.
    check_parakeet(&mut eng, &samples);
}

#[test]
#[ignore = "requires downloaded Canary model in KEEBYE_CANARY_DIR"]
fn canary_transcribes_and_recovers_after_an_invalid_source() -> anyhow::Result<()> {
    check_canary("KEEBYE_CANARY_DIR")
}

#[test]
#[ignore = "requires downloaded December Canary in KEEBYE_CANARY_DECEMBER_DIR"]
fn december_canary_transcribes_and_recovers_after_an_invalid_source() -> anyhow::Result<()> {
    check_canary("KEEBYE_CANARY_DECEMBER_DIR")
}

fn check_canary(variable: &str) -> anyhow::Result<()> {
    let dir = std::env::var(variable)?;
    let settings = Arc::new(Mutex::new(Settings {
        stt_language: "invalid".into(),
        ..Settings::default()
    }));
    let mut engine = CanaryOrt::load(Path::new(&dir), settings.clone())?;
    let samples = fixture();
    assert!(engine.transcribe(&samples).is_err());
    settings.lock().unwrap().stt_language = "en-US".into();
    let text = engine.transcribe(&samples)?.to_lowercase();
    assert!(text.contains("fox") && text.contains("dog"), "{text}");
    assert!(!engine.translated());

    // Switching directions on a warm model must reset the language and
    // output flag on the very next utterance.
    let ro = romanian();
    settings.lock().unwrap().stt_language = "ro-RO".into();
    settings.lock().unwrap().translate_to_english = true;
    let english = engine.transcribe(&ro)?.to_lowercase();
    assert!(engine.translated());
    assert!(
        english.contains("satellite") && english.contains("call"),
        "{english}"
    );
    settings.lock().unwrap().translate_to_english = false;
    check_romanian(&engine.transcribe(&ro)?);
    assert!(!engine.translated());
    Ok(())
}

fn fixture() -> Vec<i16> {
    read_pcm("harvard_16k.wav")
}

fn romanian() -> Vec<i16> {
    keebye_core::gain::normalize(&read_pcm("fleurs-ro-satellite.wav"))
}

fn check_romanian(text: &str) {
    let lower = text.to_lowercase();
    assert!(
        lower.contains("satelit") && lower.contains("apel"),
        "{text}"
    );
    assert!(
        lower.contains("spațiu") || lower.contains("primește"),
        "{text}"
    );
}

fn read_pcm(name: &str) -> Vec<i16> {
    let wav_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    let mut reader = hound::WavReader::open(&wav_path)
        .unwrap_or_else(|e| panic!("open fixture {}: {e}", wav_path.display()));
    let spec = reader.spec();
    assert_eq!(spec.sample_rate, 16_000, "fixture must be 16 kHz");
    assert_eq!(spec.channels, 1, "fixture must be mono");
    reader
        .samples::<i16>()
        .collect::<Result<_, _>>()
        .expect("read i16 samples")
}

fn check_parakeet(eng: &mut ParakeetOrt, samples: &[i16]) {
    let expected_name = if cfg!(feature = "accel") {
        "parakeet-coreml"
    } else {
        "parakeet-ort"
    };
    assert_eq!(eng.name(), expected_name);

    let text = eng
        .transcribe(samples)
        .expect("transcribe fixture")
        .to_lowercase();
    println!("transcript: {text}");
    assert!(
        text.contains("fox") && text.contains("dog"),
        "expected content words in transcript, got: {text}"
    );

    let words = eng.transcribe_words(samples).unwrap().expect("timed words");
    assert!(words
        .iter()
        .any(|word| word.text.to_lowercase().contains("fox")));
    assert!(words
        .iter()
        .any(|word| word.text.to_lowercase().contains("dog")));
    assert!(words.iter().all(|word| word.start <= word.end));
    assert!(words.windows(2).all(|pair| pair[0].start <= pair[1].start));
}
