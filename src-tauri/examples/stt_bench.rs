//! Latency benchmark for the local Parakeet STT engine, across precisions.
//!
//! Loads the Parakeet v3 model, reads the 16 kHz mono fixture WAV, and times
//! `transcribe` over 10 runs (after a warm-up), printing min/median/max ms and
//! the transcript (judge accuracy by ear on your own voice — there is no
//! reference for a WER number here). Runs int8 always and fp32 when its model
//! directory is present, so you can A/B precision and latency side by side.
//!
//! Requires the downloaded model (see `src-tauri/README-models.md`).
//!
//! - `KEEBYE_MODEL_DIR` (absolute) — the **int8** model dir (required). cargo
//!   runs with the crate dir as CWD, so use an absolute path.
//! - `KEEBYE_MODEL_DIR_FP32` (absolute, optional) — the **fp32** model dir. If
//!   unset, the bench also probes the `-fp32` sibling of the int8 dir. When
//!   neither resolves, the fp32 run is skipped with a note.
//!
//! ```bash
//! KEEBYE_MODEL_DIR="$PWD/models/parakeet-v3" \
//!   cargo run -p keebye --release --example stt_bench
//! ```
//!
//! The `--features accel` flag additionally swaps the ORT execution provider to
//! CoreML (see `stt/parakeet_ort.rs`).

#[cfg(target_os = "macos")]
fn main() -> anyhow::Result<()> {
    use std::path::{Path, PathBuf};
    use std::time::Instant;

    use keebye_lib::model_fetch::Precision;
    use keebye_lib::stt::parakeet_ort::ParakeetOrt;
    use keebye_lib::stt::SttEngine;

    let int8_dir = std::env::var("KEEBYE_MODEL_DIR")
        .expect("set KEEBYE_MODEL_DIR (absolute) to the int8 Parakeet model directory");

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
    println!(
        "fixture: {} samples ({:.2}s)",
        samples.len(),
        samples.len() as f64 / 16_000.0
    );

    // Bench one (label, dir, precision): warm-up + 10 timed runs.
    let bench = |label: &str, dir: &Path, precision: Precision| -> anyhow::Result<()> {
        let mut eng = ParakeetOrt::load(dir, precision)?;
        println!("\n== {label} ({precision:?}) — engine: {} ==", eng.name());

        let warm = eng.transcribe(&samples)?;
        println!("transcript: {warm}");

        const RUNS: usize = 10;
        let mut times_ms: Vec<f64> = Vec::with_capacity(RUNS);
        for _ in 0..RUNS {
            let t = Instant::now();
            let _ = eng.transcribe(&samples)?;
            times_ms.push(t.elapsed().as_secs_f64() * 1000.0);
        }
        times_ms.sort_by(|a, b| a.partial_cmp(b).expect("no NaN timings"));
        println!(
            "runs={RUNS}  min={:.1}ms  median={:.1}ms  max={:.1}ms",
            times_ms[0],
            times_ms[RUNS / 2],
            times_ms[RUNS - 1],
        );
        Ok(())
    };

    // int8 (always).
    bench("int8", Path::new(&int8_dir), Precision::Int8)?;

    // fp32: explicit env override, else the `-fp32` sibling of the int8 dir.
    let fp32_dir = std::env::var("KEEBYE_MODEL_DIR_FP32")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            let mut name = Path::new(&int8_dir)
                .file_name()
                .map(|n| n.to_os_string())
                .unwrap_or_default();
            name.push("-fp32");
            Path::new(&int8_dir).with_file_name(name)
        });
    if fp32_dir.join("encoder-model.onnx").exists() {
        bench("fp32", &fp32_dir, Precision::Fp32)?;
    } else {
        println!(
            "\n== fp32 skipped: no model at {} ==\n(set KEEBYE_MODEL_DIR_FP32 or download the \
             fp32 files there to A/B precision)",
            fp32_dir.display()
        );
    }

    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("stt_bench is macOS-only");
}
