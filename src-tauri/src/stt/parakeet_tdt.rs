//! Parakeet-TDT v3 on ONNX Runtime with duration-following greedy decoding.
//!
//! The three ONNX graphs are the ones transcribe-rs loads. The default CPU
//! path on Apple silicon and Windows schedules them separately. Other builds, including
//! `accel`, retain the transcribe-rs session builder. See [`super::tdt`] for
//! the decoding rules.
//!
//! The loop can also be kept to the Latin tokens of the vocabulary
//! ([`TdtParakeet::set_latin_only`]), for a speaker whose languages are all
//! written in Latin letters: the model then cannot drift into Cyrillic or
//! Greek, and takes its best Latin guess instead.

use std::path::Path;

use anyhow::{anyhow, Context};
use ndarray::{Array2, Array3, Axis, Ix3};
use ort::session::Session;
use ort::value::{Tensor, TensorRef, TensorValueType};
use transcribe_rs::onnx::session::{create_session, resolve_model_path};
use transcribe_rs::onnx::Quantization;

use super::tdt::{self, Token};

/// Silence put in front of the audio, as transcribe-rs does for Parakeet:
/// the mel front end attenuates the first frames.
pub const LEAD_PAD_MS: usize = 250;

#[derive(Clone, Copy)]
enum Graph {
    Mel,
    Encoder,
    Decoder,
}

impl Graph {
    fn threads(self, available: usize) -> usize {
        match self {
            Self::Mel | Self::Decoder => 1,
            Self::Encoder => super::encoder_threads(available),
        }
    }

    fn load(self, path: &Path, int8: bool) -> ort::Result<Session> {
        let shared = super::shared_cpu_pool();
        if !int8
            || !cfg!(all(
                any(
                    all(target_os = "macos", target_arch = "aarch64"),
                    all(target_os = "windows", target_arch = "x86_64")
                ),
                not(feature = "accel")
            ))
        {
            return create_session(path);
        }

        // Avoid three independent pools for parallel graph execution. Only the
        // encoder has large enough operations to spread across many cores.
        // Bound its worker count as well. A wider pool with dynamic work
        // blocks increased tail latency on mixed performance/efficiency cores.
        self.load_cpu(path, shared, cfg!(target_arch = "x86_64"))
    }

    fn load_cpu(self, path: &Path, shared: bool, precise_int8: bool) -> ort::Result<Session> {
        let available = std::thread::available_parallelism().map_or(1, usize::from);
        let mut builder = Session::builder()?;
        // U8 × S8 matrix products can saturate on x64 without VNNI and
        // collapse a voiced clip to blanks. ORT's transformer checks the
        // CPU dispatch and uses U8 × U8 only on affected hardware.
        if precise_int8 && !matches!(self, Self::Mel) {
            builder = builder.with_config_entry("session.x64quantprecision", "1")?;
        }
        // A global pool overrides per-session intra-op limits. Keep these
        // small, frequently invoked graphs single-threaded.
        if shared && matches!(self, Self::Mel | Self::Decoder) {
            builder = builder.with_independent_thread_pool()?;
        }
        builder
            .with_optimization_level(ort::session::builder::GraphOptimizationLevel::Level3)?
            .with_parallel_execution(false)?
            .with_intra_threads(self.threads(available))?
            .with_execution_providers([ort::ep::CPU::default().build()])?
            .commit_from_file(path)
    }
}

pub struct TdtParakeet {
    preprocessor: Session,
    encoder: Session,
    decoder_joint: Session,
    /// Token text by id, `▁` kept.
    vocab: Vec<String>,
    blank: usize,
    /// Per token id: may be chosen while Latin-only ([`tdt::latin_mask`]).
    latin: Vec<bool>,
    latin_only: bool,
}

// Keep the recurrent state in ORT between steps. A blank keeps the previous
// state, so we must not overwrite it before deciding which token won.
type State = (Tensor<f32>, Tensor<f32>);

impl TdtParakeet {
    /// Load from `dir`; `int8` picks the `.int8.onnx` encoder and decoder.
    pub fn load(dir: &Path, int8: bool) -> anyhow::Result<Self> {
        let q = if int8 {
            Quantization::Int8
        } else {
            Quantization::FP32
        };
        let session = |graph: Graph, path: std::path::PathBuf| {
            graph
                .load(&path, int8)
                .with_context(|| format!("loading {}", path.display()))
        };
        let mut vocab: Vec<String> = Vec::new();
        let mut blank = None;
        let text = std::fs::read_to_string(dir.join("vocab.txt")).context("reading vocab.txt")?;
        for line in text.lines() {
            let Some((token, id)) = line.trim_end().rsplit_once(' ') else {
                continue;
            };
            let Ok(id) = id.parse::<usize>() else {
                continue;
            };
            if vocab.len() <= id {
                vocab.resize(id + 1, String::new());
            }
            if token == "<blk>" {
                blank = Some(id);
            }
            vocab[id] = token.to_string();
        }
        let blank = blank.ok_or_else(|| anyhow!("vocab.txt has no <blk> token"))?;
        Ok(Self {
            latin: tdt::latin_mask(&vocab, blank),
            latin_only: false,
            preprocessor: session(Graph::Mel, dir.join("nemo128.onnx"))?,
            encoder: session(Graph::Encoder, resolve_model_path(dir, "encoder-model", &q))?,
            decoder_joint: session(
                Graph::Decoder,
                resolve_model_path(dir, "decoder_joint-model", &q),
            )?,
            blank,
            vocab,
        })
    }

    /// Choose only tokens written in Latin letters (off by default).
    pub fn set_latin_only(&mut self, on: bool) {
        self.latin_only = on;
    }

    /// Token ids masked out while [`Self::set_latin_only`] is on.
    pub fn non_latin_tokens(&self) -> usize {
        self.latin.iter().filter(|ok| !**ok).count()
    }

    /// Decode 16 kHz mono samples in [-1, 1]. [`LEAD_PAD_MS`] of silence is
    /// prepended here; token frames count from the start of the padded audio.
    pub fn decode(&mut self, samples: &[f32]) -> anyhow::Result<Vec<Token>> {
        let mut padded = Vec::with_capacity(LEAD_PAD_MS * 16 + samples.len());
        padded.resize(LEAD_PAD_MS * 16, 0.0);
        padded.extend_from_slice(samples);
        let (encodings, frames) = self.encode(&padded)?;
        self.greedy(&encodings, frames)
    }

    /// Text of [`Self::decode`].
    pub fn transcribe(&mut self, samples: &[f32]) -> anyhow::Result<String> {
        Ok(tdt::detokenize(&self.decode(samples)?))
    }

    /// Words with start and end in seconds from the start of `samples`
    /// (the padding taken off, clamped at zero as transcribe-rs does).
    pub fn transcribe_words(&mut self, samples: &[f32]) -> anyhow::Result<Vec<tdt::TimedWord>> {
        let lead = LEAD_PAD_MS as f32 / 1000.0;
        Ok(tdt::words(&self.decode(samples)?)
            .into_iter()
            .map(|w| tdt::TimedWord {
                start: (w.start - lead).max(0.0),
                end: (w.end - lead).max(0.0),
                ..w
            })
            .collect())
    }

    /// Mel features then encoder: `[frames, dim]` and the valid frame count.
    fn encode(&mut self, samples: &[f32]) -> anyhow::Result<(Array2<f32>, usize)> {
        let mel = self.preprocessor.run(ort::inputs![
            "waveforms" => TensorRef::from_array_view(([1, samples.len()], samples))?,
            "waveforms_lens" => TensorRef::from_array_view(([1], &[samples.len() as i64][..]))?,
        ])?;
        // The encoder consumes exactly the tensors the mel graph produced.
        let out = self.encoder.run(ort::inputs![
            "audio_signal" => mel.get("features").context("missing features")?,
            "length" => mel.get("features_lens").context("missing features_lens")?,
        ])?;
        let encoded = out
            .get("outputs")
            .context("missing outputs")?
            .try_extract_array::<f32>()?
            .into_dimensionality::<Ix3>()?;
        let frames = out
            .get("encoded_lengths")
            .context("missing encoded_lengths")?
            .try_extract_array::<i64>()?
            .iter()
            .next()
            .copied()
            .context("empty encoded_lengths")? as usize;
        // [1, dim, frames] -> [frames, dim]. Lay out each frame contiguously
        // once, so every decoder call can borrow a row, even on repeated frames.
        let encoded = encoded
            .index_axis(Axis(0), 0)
            .reversed_axes()
            .as_standard_layout()
            .into_owned();
        let frames = frames.min(encoded.nrows());
        Ok((encoded, frames))
    }

    fn initial_state(&self) -> anyhow::Result<State> {
        let shape = |name: &str| -> anyhow::Result<(usize, usize, usize)> {
            let input = self
                .decoder_joint
                .inputs()
                .iter()
                .find(|i| i.name() == name)
                .with_context(|| format!("decoder has no input {name}"))?;
            let s = input
                .dtype()
                .tensor_shape()
                .with_context(|| format!("{name} is not a tensor"))?;
            Ok((s[0] as usize, 1, s[2] as usize))
        };
        Ok((
            Tensor::from_array(Array3::zeros(shape("input_states_1")?))?,
            Tensor::from_array(Array3::zeros(shape("input_states_2")?))?,
        ))
    }

    /// One prediction + joint step: token, duration and
    /// the state after feeding `last`.
    fn step(
        &mut self,
        last: usize,
        state: &State,
        frame: &[f32],
    ) -> anyhow::Result<(usize, usize, State)> {
        let mut out = self.decoder_joint.run(ort::inputs![
            "encoder_outputs" => TensorRef::from_array_view(([1, frame.len(), 1], frame))?,
            "targets" => TensorRef::from_array_view(([1, 1], &[last as i32][..]))?,
            "target_length" => TensorRef::from_array_view(([1], &[1i32][..]))?,
            "input_states_1" => &state.0,
            "input_states_2" => &state.1,
        ])?;
        let (_, logits) = out
            .get("outputs")
            .context("missing outputs")?
            .try_extract_tensor::<f32>()?;
        let vocab_size = self.vocab.len();
        let allowed = self.latin_only.then_some(self.latin.as_slice());
        let token = tdt::best_token(&logits[..vocab_size.min(logits.len())], allowed, self.blank);
        let duration = logits.get(vocab_size..).map_or(0, argmax);
        let s1 = out
            .remove("output_states_1")
            .context("missing output_states_1")?
            .downcast::<TensorValueType<f32>>()?;
        let s2 = out
            .remove("output_states_2")
            .context("missing output_states_2")?
            .downcast::<TensorValueType<f32>>()?;
        Ok((token, duration, (s1, s2)))
    }

    fn greedy(&mut self, encodings: &Array2<f32>, frames: usize) -> anyhow::Result<Vec<Token>> {
        let mut state = self.initial_state()?;
        let mut tokens: Vec<Token> = Vec::new();
        let mut last = self.blank;
        let (mut t, mut emitted) = (0usize, 0usize);
        while t < frames {
            let frame = encodings.row(t);
            let (token, duration, next_state) = self.step(
                last,
                &state,
                frame.as_slice().context("non-contiguous frame")?,
            )?;
            let blank = token == self.blank;
            if !blank {
                state = next_state;
                last = token;
                tokens.push(Token {
                    text: self.vocab[token].clone(),
                    frame: t,
                });
                emitted += 1;
            }
            (t, emitted) = tdt::advance(t, emitted, blank, duration);
        }
        Ok(tokens)
    }
}

fn argmax(v: &[f32]) -> usize {
    v.iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(b.1))
        .map_or(0, |(i, _)| i)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graph_workers_fit_the_available_cores() {
        for cores in [1, 2, 4, 8, 12, 24] {
            assert_eq!(Graph::Mel.threads(cores), 1);
            assert_eq!(Graph::Decoder.threads(cores), 1);
            assert!((1..=cores.min(4)).contains(&Graph::Encoder.threads(cores)));
        }
        assert_eq!(Graph::Encoder.threads(8), 4);
    }

    #[test]
    #[cfg(target_arch = "x86_64")]
    #[ignore = "requires both int8 model folders and x64 CPU execution"]
    fn check_x64_quantized_speech() -> anyhow::Result<()> {
        println!(
            "AVX2 {} AVX-VNNI {} AVX512-VNNI {}",
            is_x86_feature_detected!("avx2"),
            is_x86_feature_detected!("avxvnni"),
            is_x86_feature_detected!("avx512vnni")
        );
        let wav = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/harvard_16k.wav");
        let samples = hound::WavReader::open(wav)?
            .samples::<i16>()
            .map(|s| s.map(|x| f32::from(x) / 32768.0))
            .collect::<Result<Vec<_>, _>>()?;
        for key in ["KEEBYE_DECEMBER_DIR", "KEEBYE_MODEL_DIR"] {
            let dir = std::path::PathBuf::from(std::env::var(key)?);
            let mut engine = TdtParakeet::load(&dir, true)?;
            // Compare the same audio, weights, threads and decoder on this
            // particular CPU. The default may also work on VNNI hardware.
            let fixed = engine.transcribe(&samples)?.to_lowercase();
            engine.encoder =
                Graph::Encoder.load_cpu(&dir.join("encoder-model.int8.onnx"), false, false)?;
            engine.decoder_joint = Graph::Decoder.load_cpu(
                &dir.join("decoder_joint-model.int8.onnx"),
                false,
                false,
            )?;
            let previous = engine.transcribe(&samples)?.to_lowercase();
            println!("{key} default: {previous:?}, precision: {fixed:?}");
            assert!(fixed.contains("fox") && fixed.contains("dog"));
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires downloaded Parakeet int8 model in KEEBYE_MODEL_DIR"]
    fn scheduling_preserves_tokens_and_frame_positions() -> anyhow::Result<()> {
        let dir = std::env::var("KEEBYE_MODEL_DIR")?;
        let dir = Path::new(&dir);
        let wav = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/harvard_16k.wav");
        let samples = hound::WavReader::open(wav)?
            .samples::<i16>()
            .map(|s| s.map(|x| f32::from(x) / 32768.0))
            .collect::<Result<Vec<_>, _>>()?;
        let mut engine = TdtParakeet::load(dir, true)?;
        let scheduled = engine.decode(&samples)?;
        assert!(!scheduled.is_empty());
        // A second dictation must start with fresh recurrent state.
        assert_eq!(engine.decode(&samples)?, scheduled);

        // Keep the files and decoding loop identical. Only the ORT session
        // settings differ from the default transcribe-rs configuration.
        engine.preprocessor = create_session(&dir.join("nemo128.onnx"))?;
        engine.encoder = create_session(&dir.join("encoder-model.int8.onnx"))?;
        engine.decoder_joint = create_session(&dir.join("decoder_joint-model.int8.onnx"))?;
        assert_eq!(engine.decode(&samples)?, scheduled);
        Ok(())
    }
}
