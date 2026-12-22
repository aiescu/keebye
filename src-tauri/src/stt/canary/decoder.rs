//! Compute Canary's cross-attention projections once per audio block.
//!
//! The pinned decoder used to recompute them for each token. The two
//! sessions below use the same operations, tensor bytes and greedy decoding.
//! The recording-specific values live only inside one call to transcribe.
//! See scripts/canary_plan.py for the dependency analysis.

use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::Path,
};

use crate::model_hash;
use anyhow::{ensure, Context, Result};
use ort::{
    session::{
        builder::{GraphOptimizationLevel, SessionBuilder},
        Session, SessionInputValue,
    },
    value::{Tensor, TensorRef},
};
use serde::Deserialize;
use transcribe_rs::{
    decode::load_vocab,
    onnx::{
        session::{create_session, resolve_model_path},
        Quantization,
    },
    TranscribeOptions,
};

// Control vocabulary and token limits are common to both Canary v2 exports.
const DECODER: &str = "decoder-model.int8.onnx";
const MAX_TOKENS: usize = 1024;
const VOCAB_SIZE: usize = 16_384;

#[derive(Deserialize)]
struct Plan {
    source: String,
    size: u64,
    cross: Graph,
    step: Graph,
}

#[derive(Deserialize)]
struct Graph {
    length: usize,
    sha256: String,
    pieces: Vec<Piece>,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Piece {
    Header(Vec<u8>),
    Copy(usize, usize),
}

impl Plan {
    fn read() -> Result<Self> {
        Ok(serde_json::from_str(include_str!("plan.json"))?)
    }

    fn open_decoder(&self, dir: &Path) -> Result<File> {
        let mut file = File::open(dir.join(DECODER))?;
        ensure!(
            file.metadata()?.len() == self.size,
            "Different decoder version"
        );
        let digest = model_hash::read(&mut file)?;
        ensure!(
            model_hash::finish(digest) == self.source,
            "Different decoder content"
        );
        Ok(file)
    }
}

impl Graph {
    // Read only the ranges this session needs. Holding the entire source
    // alongside the assembled graph would cost another 170 MB at startup.
    fn assemble(&self, source: &mut (impl Read + Seek)) -> Result<Vec<u8>> {
        let mut bytes = Vec::with_capacity(self.length);
        for item in &self.pieces {
            match item {
                Piece::Header(block) => bytes.extend_from_slice(block),
                Piece::Copy(from, to) => {
                    let count = to.checked_sub(*from).context("Invalid decoder range")?;
                    let start = bytes.len();
                    ensure!(
                        count <= self.length.saturating_sub(start),
                        "Unexpected decoder size"
                    );
                    source.seek(SeekFrom::Start(*from as u64))?;
                    bytes.resize(start + count, 0);
                    source.read_exact(&mut bytes[start..])?;
                }
            }
        }
        ensure!(
            bytes.len() == self.length && model_hash::bytes(&bytes) == self.sha256,
            "Decoder layout mismatch"
        );
        Ok(bytes)
    }

    fn session(&self, source: &mut File) -> Result<Session> {
        let bytes = self.assemble(source)?;
        Ok(Self::open(&bytes)?)
    }

    fn open(bytes: &[u8]) -> ort::Result<Session> {
        quantized(false)?.commit_from_memory(bytes)
    }
}

/// Settings for every int8 graph here. U8 × S8 products can saturate on x64
/// without VNNI, and the December model then writes no text at all. ORT
/// checks the processor and uses U8 × U8 only where that can happen.
fn quantized(parallel: bool) -> ort::Result<SessionBuilder> {
    let mut builder = Session::builder()?
        .with_optimization_level(GraphOptimizationLevel::Level3)?
        .with_parallel_execution(parallel)?;
    if cfg!(target_arch = "x86_64") {
        builder = builder.with_config_entry("session.x64quantprecision", "1")?;
    }
    Ok(builder)
}

/// Open an int8 graph that is used as shipped. On x64 this is what
/// `create_session` does, plus the precision above. Elsewhere it is
/// `create_session` itself.
fn open_quantized(path: &Path) -> ort::Result<Session> {
    if !cfg!(target_arch = "x86_64") {
        return create_session(path);
    }
    quantized(true)?
        .with_execution_providers([ort::ep::CPU::default().build()])?
        .commit_from_file(path)
}

/// The original graph stores ten hidden-state slices. The newer ONNX
/// export stores sixteen key/value slices instead. Use the actual graph
/// contract even when the pinned projection plan does not apply.
fn cache_shape(dims: &[i64]) -> Result<(usize, usize, usize, usize)> {
    let [layers, -1 | 1, -1 | 0, hidden] = dims else {
        anyhow::bail!("Expected a four-dimensional Canary cache with a variable sequence length");
    };
    ensure!(
        matches!((*layers, *hidden), (10 | 16, 1024)),
        "Unsupported Canary decoder cache"
    );
    Ok((*layers as usize, 1, 0, *hidden as usize))
}

pub(super) struct Decoder {
    mel: Session,
    encoder: Session,
    cross: Option<Session>,
    step: Session,
    empty_cache: (usize, usize, usize, usize),
    vocabulary: Vec<String>,
}

impl Decoder {
    /// Create the encoder before either decoder session so its transient
    /// model-loading buffers can be released before loading the decoder.
    pub(super) fn load(dir: &Path) -> Result<Self> {
        Self::open(dir, !cfg!(feature = "accel"))
    }

    fn open(dir: &Path, allow_split: bool) -> Result<Self> {
        let (vocabulary, _) = load_vocab(&dir.join("vocab.txt"))?;
        ensure!(
            vocabulary.len() == VOCAB_SIZE,
            "Different Canary vocabulary"
        );
        let mel = create_session(&dir.join("nemo128.onnx"))?;
        let encoder = open_quantized(&resolve_model_path(
            dir,
            "encoder-model",
            &Quantization::Int8,
        ))?;
        // Never retry an inference error. Select a graph only at model load,
        // keeping the same token limits and validation for both paths.
        let (cross, step) = match allow_split.then(|| Self::split(dir)) {
            Some(Ok((cross, step))) => (Some(cross), step),
            _ => (
                None,
                open_quantized(&resolve_model_path(
                    dir,
                    "decoder-model",
                    &Quantization::Int8,
                ))?,
            ),
        };
        let dimensions = step
            .inputs()
            .iter()
            .find(|i| i.name() == "decoder_mems")
            .and_then(|i| i.dtype().tensor_shape())
            .context("Missing Canary decoder cache")?;
        let empty_cache = cache_shape(dimensions)?;
        Ok(Self {
            mel,
            encoder,
            cross,
            step,
            empty_cache,
            vocabulary,
        })
    }

    fn split(dir: &Path) -> Result<(Session, Session)> {
        let plan = Plan::read()?;
        let mut decoder = plan.open_decoder(dir)?;
        let cross = plan.cross.session(&mut decoder)?;
        let step = plan.step.session(&mut decoder)?;
        ensure!(
            cross.outputs().iter().map(|x| x.name()).eq(step
                .inputs()
                .iter()
                .skip(2)
                .map(|x| x.name())),
            "Canary graph inputs do not match"
        );
        Ok((cross, step))
    }

    fn id(&self, token: &str) -> Result<i64> {
        self.vocabulary
            .iter()
            .position(|v| v == token)
            .map(|x| x as i64)
            .context("Missing Canary control token")
    }

    pub(super) fn transcribe(
        &mut self,
        pcm: &[f32],
        options: &TranscribeOptions,
    ) -> Result<String> {
        let language = options
            .language
            .as_deref()
            .context("Missing Canary source")?;
        let from = self.id(&format!("<|{language}|>"))?;
        let to = if options.translate {
            self.id("<|en|>")?
        } else {
            from
        };
        let prompt = vec![
            self.id("<|startofcontext|>")?,
            self.id("<|startoftranscript|>")?,
            self.id("<|emo:undefined|>")?,
            from,
            to,
            self.id("<|pnc|>")?,
            self.id("<|itn|>")?,
            self.id("<|notimestamp|>")?,
            self.id("<|nodiarize|>")?,
        ];
        let stop = self.id("<|endoftext|>")?;
        let mut tokens = super::tokens::Tokens::default();
        let budget = MAX_TOKENS - prompt.len();
        let features = self.mel.run(ort::inputs![
            "waveforms" => TensorRef::from_array_view(([1,pcm.len()], pcm))?,
            "waveforms_lens" => Tensor::from_array(([1],vec![pcm.len() as i64]))?
        ])?;
        let encoded = self.encoder.run(ort::inputs![
            "audio_signal" => features.get("features").context("Missing speech features")?,
            "length" => features.get("features_lens").context("Missing speech lengths")?
        ])?;
        let embeddings = encoded
            .get("encoder_embeddings")
            .context("Missing speech embeddings")?;
        let mask = encoded.get("encoder_mask").context("Missing speech mask")?;
        let fixed = match self.cross.as_mut() {
            Some(cross) => Some(cross.run(ort::inputs![
                "encoder_embeddings" => embeddings,
                "encoder_mask" => mask
            ])?),
            None => None,
        };
        // The per-recording values in `fixed` may be borrowed by each
        // step. Only the token and causal decoder state change in the loop.
        let mut ids = Tensor::from_array(([1, prompt.len()], prompt))?;
        let mut state =
            Tensor::from_array(ndarray::Array4::<f32>::zeros(self.empty_cache))?.into_dyn();
        let mut text = String::new();
        for _ in 0..budget {
            let mut next = if let Some(fixed) = &fixed {
                let mut args = Vec::<SessionInputValue>::with_capacity(2 + fixed.len());
                args.push(ids.into());
                args.push(state.into());
                args.extend(fixed.values().map(SessionInputValue::from));
                self.step.run(args.as_slice())?
            } else {
                self.step.run(ort::inputs![
                    "input_ids" => ids,
                    "encoder_embeddings" => embeddings,
                    "encoder_mask" => mask,
                    "decoder_mems" => state
                ])?
            };
            let (shape, scores) = next
                .get("logits")
                .context("Missing decoder scores")?
                .try_extract_tensor::<f32>()?;
            ensure!(
                shape.last() == Some(&(VOCAB_SIZE as i64)) && scores.len() >= VOCAB_SIZE,
                super::tokens::Interrupted::Invalid
            );
            let last = &scores[scores.len() - VOCAB_SIZE..];
            let Some(token) = tokens.next(last, stop)? else {
                return Ok(text.trim().to_owned());
            };
            let word = &self.vocabulary[token as usize];
            if !word.starts_with("<|") {
                text.push_str(word);
                if options.translate {
                    super::tokens::check_translation_tail(&text)?;
                }
            }
            ids = Tensor::from_array(([1, 1], vec![token]))?;
            state = next
                .remove("decoder_hidden_states")
                .context("Missing decoder state")?;
        }
        anyhow::bail!(super::tokens::Interrupted::Limit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io;

    #[test]
    fn cache_dimensions_follow_the_model_and_start_empty() {
        for layers in [10_i64, 16] {
            assert_eq!(
                cache_shape(&[layers, -1, -1, 1024]).unwrap(),
                (layers as usize, 1, 0, 1024)
            );
        }
        for shape in [
            &[-1, -1, -1, 1024][..],
            &[10, -1, 30, 1024],
            &[16, 2, -1, 1024],
            &[10, -1, -1, 0],
            &[16, -1, -1],
            &[i64::MAX, -1, -1, 1024],
        ] {
            assert!(cache_shape(shape).is_err(), "{shape:?}");
        }
    }

    #[test]
    fn recipe_targets_only_the_shipped_decoder() {
        let plan = Plan::read().unwrap();
        let file = crate::model_fetch::canary_manifest()
            .files
            .into_iter()
            .find(|f| f.rel_path == DECODER)
            .unwrap();
        assert_eq!(plan.source, file.sha256);
        assert_eq!(plan.size, file.size);
        let mut header_bytes = 0;
        for graph in [plan.cross, plan.step] {
            let mut size = 0;
            for piece in graph.pieces {
                match piece {
                    Piece::Header(block) => {
                        header_bytes += block.len();
                        size += block.len();
                    }
                    Piece::Copy(from, to) => {
                        assert!(from < to && to <= plan.size as usize);
                        size += to - from;
                    }
                }
            }
            assert_eq!(size, graph.length);
        }
        // Only protobuf tags and headers belong in the repository.
        assert!(header_bytes < 512);
    }

    #[test]
    fn invalid_ranges_lengths_and_hashes_fail_before_inference() {
        let mut graph = Graph {
            length: 5,
            sha256: model_hash::bytes(b"ab!ef"),
            pieces: vec![
                Piece::Copy(0, 2),
                Piece::Header(vec![b'!']),
                Piece::Copy(4, 6),
            ],
        };
        assert_eq!(
            graph.assemble(&mut io::Cursor::new(b"abcdef")).unwrap(),
            b"ab!ef"
        );
        assert!(graph.assemble(&mut io::Cursor::new(b"abcde")).is_err());
        assert!(graph.assemble(&mut io::Cursor::new(b"abcdeg")).is_err());
        graph.length = 6;
        assert!(graph.assemble(&mut io::Cursor::new(b"abcdef")).is_err());
        graph.length = 5;
        graph.pieces[0] = Piece::Copy(2, 0);
        assert!(graph.assemble(&mut io::Cursor::new(b"abcdef")).is_err());
    }

    /// One product of 32 loud samples and 32 large weights: the smallest
    /// graph on which saturating arithmetic gives a different answer.
    fn loud_product() -> Vec<u8> {
        // Protobuf by hand. Every part is shorter than 128 bytes.
        fn part(field: u8, value: &[u8]) -> Vec<u8> {
            [&[field << 3 | 2, value.len() as u8], value].concat()
        }
        fn tensor(name: &[u8], kind: u8, width: u8) -> Vec<u8> {
            let shape = [part(1, &[8, 1]), part(1, &[8, width])].concat();
            let kind = [vec![8, kind], part(2, &shape)].concat();
            [part(1, name), part(2, &part(1, &kind))].concat()
        }
        const U8: u8 = 2;
        const I8: u8 = 3;
        const I32: u8 = 6;
        let node = [
            part(1, b"a"),
            part(1, b"b"),
            part(2, b"y"),
            part(4, b"MatMulInteger"),
        ];
        let weights = [
            vec![8, 32, 8, 1, 16, I8],
            part(8, b"b"),
            part(9, &[127; 32]),
        ];
        let graph = [
            part(1, &node.concat()),
            part(2, b"g"),
            part(5, &weights.concat()),
            part(11, &tensor(b"a", U8, 32)),
            part(12, &tensor(b"y", I32, 1)),
        ];
        // IR version 8 and operator set 13.
        [vec![8, 8], part(8, &[16, 13]), part(7, &graph.concat())].concat()
    }

    #[test]
    fn loud_products_are_exact_whichever_way_a_graph_is_opened() -> Result<()> {
        let graph = loud_product();
        let path = std::env::temp_dir().join(format!("keebye-{}.onnx", uuid::Uuid::new_v4()));
        std::fs::write(&path, &graph)?;
        let multiply = |session: ort::Result<Session>| -> Result<i32> {
            let loud = Tensor::from_array(([1, 32], vec![255_u8; 32]))?;
            let mut session = session?;
            let product = session.run(ort::inputs![loud])?;
            Ok(product[0].try_extract_tensor::<i32>()?.1[0])
        };
        let products = [
            multiply(Graph::open(&graph)),
            multiply(open_quantized(&path)),
        ];
        std::fs::remove_file(&path)?;
        for product in products {
            assert_eq!(product?, 32 * 255 * 127);
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires the pinned Canary int8 model in KEEBYE_CANARY_DIR"]
    fn cached_decoder_matches_original_after_language_and_direction_changes() -> Result<()> {
        check_decoder("KEEBYE_CANARY_DIR", true, 10)
    }

    #[test]
    #[ignore = "requires the pinned December Canary int8 model in KEEBYE_CANARY_DECEMBER_DIR"]
    fn december_decoder_matches_original_after_language_and_direction_changes() -> Result<()> {
        check_decoder("KEEBYE_CANARY_DECEMBER_DIR", false, 16)
    }

    fn check_decoder(variable: &str, has_recipe: bool, layers: usize) -> Result<()> {
        use super::super::request_options;
        use transcribe_rs::{
            onnx::{canary::CanaryModel, Quantization},
            SpeechModel,
        };

        let dir = std::env::var(variable)?;
        let root = Path::new(&dir);
        let read = |file: &str| -> Result<Vec<f32>> {
            let path = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures")
                .join(file);
            let audio = hound::WavReader::open(path)?;
            ensure!(
                audio.spec().sample_rate == 16000 && audio.spec().channels == 1,
                "Expected 16 kHz mono"
            );
            Ok(audio
                .into_samples::<i16>()
                .map(|s| s.map(|x| f32::from(x) / 32768.0))
                .collect::<Result<Vec<_>, _>>()?)
        };
        let ro = read("fleurs-ro-satellite.wav")?;
        let en = read("harvard_16k.wav")?;
        let cases = [
            (&ro, request_options("ro-RO", false)?, "satelit"),
            (&en, request_options("en-US", false)?, "fox"),
            (&ro, request_options("ro", true)?, "satellite"),
            (&ro, request_options("ro", false)?, "satelit"),
        ];
        crate::stt::shared_cpu_pool();
        let mut original = CanaryModel::load(root, &Quantization::Int8)?;
        let mut expected = Vec::new();
        for (samples, options, marker) in &cases {
            let text = original.transcribe(samples, options)?.text;
            ensure!(
                text.to_lowercase().contains(*marker),
                "Reference output missing {marker}"
            );
            expected.push(text.trim().to_owned());
        }
        drop(original);
        // A fallback would be correct but would hide a broken recipe.
        for split in [true, false] {
            let mut decoder = Decoder::open(root, split)?;
            assert_eq!(decoder.empty_cache, (layers, 1, 0, 1024));
            ensure!(
                decoder.cross.is_some() == (split && has_recipe),
                "Pinned decoder used the unexpected graph"
            );
            for ((samples, options, _), reference) in cases.iter().zip(&expected) {
                assert_eq!(&decoder.transcribe(samples, options)?, reference);
            }
        }
        Ok(())
    }
}
