//! Speech-to-text engine abstraction and local engine selection.
//!
//! Dictation transcribes a whole utterance on key-release (batch), so the
//! engine takes the full 16 kHz mono i16 PCM buffer and returns cleaned text.

use std::path::Path;

use crate::model_fetch::Precision;

/// Apple Speech (Native) on-device engine — the free, zero-download fallback.
/// macOS-only: it binds `SFSpeechRecognizer`. On other platforms the `Native`
/// slot resolves to a "not available yet" error in `app_state`.
#[cfg(target_os = "macos")]
pub mod apple_speech;
pub mod canary;
pub mod cloud;
pub mod parakeet_ort;
pub mod parakeet_tdt;
mod parts;
pub mod tdt;
pub mod trim;
pub mod wer;

/// The encoder and Canary's three networks run sequentially. On Apple
/// Silicon, give them a single bounded pool that sleeps between operations.
/// Install it before *either* recognizer creates the first ONNX session.
/// The default session configuration still works if another library has
/// already configured the environment.
fn shared_cpu_pool() -> bool {
    #[cfg(all(target_os = "macos", target_arch = "aarch64", not(feature = "accel")))]
    {
        static CONFIGURED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *CONFIGURED.get_or_init(|| {
            let cores = std::thread::available_parallelism().map_or(1, usize::from);
            ort::environment::GlobalThreadPoolOptions::default()
                .with_intra_threads(encoder_threads(cores))
                .and_then(|options| options.with_inter_threads(1))
                .and_then(|options| options.with_spin_control(false))
                .is_ok_and(|options| ort::init().with_global_thread_pool(options).commit())
        })
    }
    #[cfg(not(all(target_os = "macos", target_arch = "aarch64", not(feature = "accel"))))]
    false
}

fn encoder_threads(available: usize) -> usize {
    available.clamp(1, 4)
}

/// A batch speech-to-text engine.
///
/// Implementors transcribe a whole utterance (16 kHz mono, i16 PCM) into text.
pub trait SttEngine: Send {
    /// Transcribe a 16 kHz mono i16 PCM buffer into text.
    fn transcribe(&mut self, samples_16k_mono: &[i16]) -> anyhow::Result<String>;

    /// Translation mode used for the last transcription.
    fn translated(&self) -> bool {
        false
    }

    /// The same transcription word by word, each with its position in the
    /// buffer (in samples). `None` for an engine that cannot time its words;
    /// long dictations are then transcribed in one pass at release.
    fn transcribe_words(
        &mut self,
        _samples_16k_mono: &[i16],
    ) -> anyhow::Result<Option<Vec<keebye_core::segment::Word>>> {
        Ok(None)
    }

    /// Stable identifier for this engine (for logging/metrics).
    fn name(&self) -> &'static str;
}

/// Construct the default local STT engine (Parakeet-TDT v3, ONNX Runtime CPU)
/// at the requested [`Precision`].
///
/// `model_dir` must contain the Parakeet ONNX model files for that precision;
/// see `src-tauri/README-models.md` for the download source.
///
/// # Acceleration status (Task 12)
///
/// The `accel` cargo feature swaps the ONNX Runtime CPU provider for Apple
/// CoreML (Neural Engine / GPU) via `transcribe-rs/ort-coreml`. It builds and
/// transcribes correctly, but benchmarking the fixture (`examples/stt_bench.rs`)
/// showed CoreML is *slower* here — ~178 ms median vs ~107 ms on CPU — because
/// Parakeet-TDT's autoregressive decoder-joint loop is dominated by per-op
/// dispatch and CPU↔ANE transfer overhead rather than by the encoder that CoreML
/// could accelerate. So CPU stays the shipped default and `accel` is opt-in only.
///
/// TODO(ane): revisit fluidaudio-rs when its bindings mature — it ships a
/// purpose-built ANE Parakeet pipeline that may beat CPU where the ORT CoreML EP
/// does not. Not pursued now: it needs a different model artifact and the CPU
/// engine (~0.1 s / 2.5 s clip) is comfortably fast enough for MVP dictation.
pub fn default_engine(
    model_dir: &Path,
    precision: Precision,
) -> anyhow::Result<Box<dyn SttEngine>> {
    let engine = parakeet_ort::ParakeetOrt::load(model_dir, precision)?;
    Ok(Box::new(engine))
}

/// [`default_engine`], following the `languages` setting: while every
/// language in it is written in Latin letters, Parakeet never types Cyrillic
/// or Greek; it is written out in Latin letters (see `parakeet_ort`).
pub fn default_engine_with_settings(
    model_dir: &Path,
    precision: Precision,
    settings: std::sync::Arc<std::sync::Mutex<crate::settings::Settings>>,
) -> anyhow::Result<Box<dyn SttEngine>> {
    let engine = parakeet_ort::ParakeetOrt::load(model_dir, precision)?.with_settings(settings);
    Ok(Box::new(engine))
}
