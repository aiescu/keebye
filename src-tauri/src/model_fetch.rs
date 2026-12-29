//! Resumable, checksum-verified model downloader.
//!
//! The free tier runs a local Parakeet-TDT v3 ONNX model (~670 MB) that is not
//! shipped in the bundle and must be fetched on first run. This module downloads
//! every file in a [`ModelManifest`] into a destination directory with:
//!
//! - **Resume**: a partially-downloaded `<file>.partial` is continued via an
//!   HTTP `Range` request; if the server ignores the range (200 instead of 206)
//!   the download restarts from scratch.
//! - **Integrity**: each file is streamed through a running SHA-256 and the
//!   digest is compared against the manifest before the `.partial` is atomically
//!   renamed into place. A mismatch deletes the partial/target and errors.
//! - **Progress**: an `on_progress(pct, bytes, total)` callback is invoked with
//!   the aggregate progress across all files, throttled to avoid spamming.
//! - **Idempotency**: files already present with a matching checksum are skipped.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::model_hash;
use anyhow::{anyhow, Context, Result};
use futures_util::StreamExt;
use reqwest::header::RANGE;
use reqwest::StatusCode;

use keebye_core::session::BadDownload;

/// One file within a model bundle.
pub struct ModelFile {
    /// Absolute URL the file is fetched from.
    pub url: String,
    /// Expected lowercase hex SHA-256 of the complete file.
    pub sha256: String,
    /// Expected size in bytes (used for resume + aggregate progress).
    pub size: u64,
    /// Path of the file relative to the destination directory.
    pub rel_path: String,
}

/// A model = a named set of files (ONNX is 4 files; CoreML bundles are
/// multi-file, hence the general `Vec`).
pub struct ModelManifest {
    /// Human-readable model name (for logging).
    pub name: String,
    /// The files that make up the model.
    pub files: Vec<ModelFile>,
}

/// Parakeet precision and export. The two int8 bundles have the same file
/// names but different weights, so they also need distinct identities.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Precision {
    /// Quantized (int8) — the shipped default: ~670 MB, fast on CPU.
    Int8,
    /// Alternative int8 export from December 2026. A separate download
    /// keeps the original available offline when switching between them.
    Int8Dec2026,
    /// Full precision (fp32) — ~2.5 GB (external-data weights), slower, may
    /// transcribe more accurately. Opt-in for A/B testing.
    Fp32,
}

impl Precision {
    /// Directory-name suffix used to keep model variants side by
    /// side on disk (`None` for the default int8 layout).
    pub fn dir_suffix(self) -> Option<&'static str> {
        match self {
            Precision::Int8 => None,
            Precision::Int8Dec2026 => Some("2026-12"),
            Precision::Fp32 => Some("fp32"),
        }
    }
}

/// The speech engine selected by [`crate::settings::Settings::stt_engine`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SttEngineKind {
    /// Apple Speech (native macOS).
    Native,
    /// Local Parakeet-TDT v3 ONNX at the given precision.
    Parakeet(Precision),
    /// Local fixed-language dictation and optional translation to English.
    Canary,
    /// Separate December 2026 export, selected explicitly.
    CanaryDec2026,
    /// Keebye's cloud transcription (Pro, opt-in): the utterance is sent to the
    /// backend. No model to download. See [`crate::stt::cloud`].
    Cloud,
}

impl SttEngineKind {
    pub fn is_canary(self) -> bool {
        matches!(self, Self::Canary | Self::CanaryDec2026)
    }

    /// Map the persisted `stt_engine` string to an engine kind, defaulting to the
    /// shipped `parakeet_int8` for any unrecognized value.
    ///
    /// `parakeet_fp16` still maps to int8. Mixed precision is not exposed here.
    pub fn parse(s: &str) -> SttEngineKind {
        match s {
            "native" => SttEngineKind::Native,
            "canary" => SttEngineKind::Canary,
            "canary_202612" => SttEngineKind::CanaryDec2026,
            "cloud" => SttEngineKind::Cloud,
            "parakeet_fp32" => SttEngineKind::Parakeet(Precision::Fp32),
            "parakeet_int8_202612" => SttEngineKind::Parakeet(Precision::Int8Dec2026),
            _ => SttEngineKind::Parakeet(Precision::Int8),
        }
    }

    /// The download manifest for this engine, or `None` when it needs no
    /// download (`Native` uses the on-device Apple recognizer, `Cloud` has no
    /// model on this machine).
    pub fn download_manifest(self) -> Option<ModelManifest> {
        match self {
            SttEngineKind::Native | SttEngineKind::Cloud => None,
            SttEngineKind::Parakeet(precision) => Some(manifest_for(precision)),
            SttEngineKind::Canary => Some(canary_manifest()),
            SttEngineKind::CanaryDec2026 => Some(canary_december_manifest()),
        }
    }
}

/// Throttle window for progress callbacks.
const PROGRESS_MIN_INTERVAL: Duration = Duration::from_millis(200);
/// Emit progress at least every this many aggregate bytes.
const PROGRESS_MIN_BYTES: u64 = 1 << 20; // 1 MiB

/// Download every file in `manifest` into `dest_dir`, resuming partials and
/// verifying SHA-256. Returns `Ok(())` only when all files are present and
/// checksum-verified. `on_progress` receives aggregate `(pct, bytes, total)`.
pub async fn download_model(
    manifest: &ModelManifest,
    dest_dir: &Path,
    on_progress: impl Fn(u8, u64, u64) + Send,
) -> Result<()> {
    download_model_with_read_timeout(manifest, dest_dir, on_progress, Duration::from_secs(30)).await
}

/// Download with a custom read-inactivity deadline, preserving the normal
/// resume and integrity path. Useful for callers with different network needs.
#[doc(hidden)]
pub async fn download_model_with_read_timeout(
    manifest: &ModelManifest,
    dest_dir: &Path,
    on_progress: impl Fn(u8, u64, u64) + Send,
    read_timeout: Duration,
) -> Result<()> {
    std::fs::create_dir_all(dest_dir)
        .with_context(|| format!("create dest dir {}", dest_dir.display()))?;

    let total: u64 = manifest.files.iter().map(|f| f.size).sum();
    // Bound connection setup and stalls, but allow large active downloads to
    // run as long as needed: there is deliberately no total request timeout.
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .read_timeout(read_timeout)
        .build()
        .context("build model download client")?;

    let mut last_emit = Instant::now();
    let mut last_emit_bytes = 0u64;
    let mut emitted_once = false;
    let mut emit = |aggregate: u64, force: bool| {
        let due = force
            || !emitted_once
            || last_emit.elapsed() >= PROGRESS_MIN_INTERVAL
            || aggregate.saturating_sub(last_emit_bytes) >= PROGRESS_MIN_BYTES;
        if due {
            let pct = if total == 0 {
                100
            } else {
                ((u128::from(aggregate) * 100) / u128::from(total)).min(100) as u8
            };
            on_progress(pct, aggregate, total);
            last_emit = Instant::now();
            last_emit_bytes = aggregate;
            emitted_once = true;
        }
    };

    // Bytes accounted for by fully-completed files.
    let mut done_bytes: u64 = 0;

    for file in &manifest.files {
        let final_path = dest_dir.join(&file.rel_path);
        if let Some(parent) = final_path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("create dir {}", parent.display()))?;
        }

        // Idempotent: already present and correct → skip.
        if final_path.exists() {
            if std::fs::metadata(&final_path)?.len() == file.size
                && hash_file(&final_path)? == file.sha256
            {
                done_bytes += file.size;
                emit(done_bytes, false);
                continue;
            }
            // Stale/corrupt final; remove and re-download.
            std::fs::remove_file(&final_path).ok();
        }

        let partial_path = partial_of(&final_path);
        let mut hasher = model_hash::start();
        let mut have: u64 = 0;

        if partial_path.exists() {
            let plen = std::fs::metadata(&partial_path)?.len();
            if plen == file.size {
                // Possibly complete: verify without re-downloading.
                if hash_file(&partial_path)? == file.sha256 {
                    rename_into_place(&partial_path, &final_path)?;
                    done_bytes += file.size;
                    emit(done_bytes, false);
                    continue;
                }
                std::fs::remove_file(&partial_path)?;
            } else if plen < file.size {
                // Resume: seed the running hash with the bytes already on disk.
                hasher = model_hash::read(File::open(&partial_path)?)?;
                have = plen;
            } else {
                // Larger than expected → corrupt; start over.
                std::fs::remove_file(&partial_path)?;
            }
        }

        // Issue the (possibly ranged) request.
        let mut req = client.get(&file.url);
        if have > 0 {
            req = req.header(RANGE, format!("bytes={have}-"));
        }
        let resp = req
            .send()
            .await
            .with_context(|| format!("GET {}", file.url))?;
        let status = resp.status();

        let mut fh: File;
        if have > 0 && status == StatusCode::PARTIAL_CONTENT {
            // Server honored the range → append.
            fh = OpenOptions::new()
                .append(true)
                .open(&partial_path)
                .with_context(|| format!("open {} for append", partial_path.display()))?;
        } else {
            if status != StatusCode::OK && status != StatusCode::PARTIAL_CONTENT {
                return Err(anyhow::Error::new(BadDownload::Unavailable)
                    .context(format!("unexpected HTTP {status} for {}", file.rel_path)));
            }
            // Either a fresh download, or the server ignored our Range (200):
            // restart from scratch.
            if have > 0 {
                hasher = model_hash::start();
                have = 0;
            }
            fh = File::create(&partial_path)
                .with_context(|| format!("create {}", partial_path.display()))?;
        }

        let mut file_bytes = have;
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.with_context(|| format!("stream {}", file.url))?;
            if chunk.len() as u64 > file.size - file_bytes {
                // A stale export or an invalid Range response must not
                // overrun the bundle or leave an unusable prefix on retry.
                drop(fh);
                std::fs::remove_file(&partial_path)?;
                return Err(anyhow::Error::new(BadDownload::Damaged)
                    .context(format!("oversized response for {}", file.rel_path)));
            }
            fh.write_all(&chunk)
                .with_context(|| format!("write {}", partial_path.display()))?;
            hasher.update(&chunk);
            file_bytes += chunk.len() as u64;
            emit(done_bytes + file_bytes, false);
        }
        // On the disk before it gets its final name, so that a power cut cannot
        // leave a file of the right size with holes in it.
        fh.sync_all()
            .with_context(|| format!("sync {}", partial_path.display()))?;
        drop(fh);
        if file_bytes < file.size {
            // Keep the prefix for the next Range request. The final checksum
            // also covers every byte restored from this interrupted download.
            return Err(anyhow!("incomplete response for {}", file.rel_path));
        }

        // Verify the completed file.
        let digest = model_hash::finish(hasher);
        if digest != file.sha256 {
            std::fs::remove_file(&partial_path).ok();
            std::fs::remove_file(&final_path).ok();
            return Err(anyhow::Error::new(BadDownload::Damaged)
                .context(format!("checksum mismatch for {}", file.rel_path)));
        }

        rename_into_place(&partial_path, &final_path)?;
        done_bytes += file.size;
        emit(done_bytes, false);
    }

    emit(done_bytes, true);
    Ok(())
}

// These revisions and the digests below are one unit. Upstream re-exported
// both speech models under the same filenames in December 2026. A moving
// branch URL then broke clean installs while already cached models worked.
const PARAKEET_BASE: &str = "https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/96a516af41686ac16739edcdf3f3292d8cab5789";
const CANARY_BASE: &str = "https://huggingface.co/istupakov/canary-1b-v2-onnx/resolve/7a5091cce4a32c051058999c6316c2376f81bd08";
const QWEN_BASE: &str = "https://huggingface.co/bartowski/Qwen_Qwen3-1.7B-GGUF/resolve/dcb19155b962dbb6389f4691a982043a8e651022";

/// Default CPU model. Both precisions and Canary share the NeMo preprocessor.
pub fn default_manifest() -> ModelManifest {
    ModelManifest {
        name: "parakeet-tdt-0.6b-v3-onnx".to_string(),
        files: vec![
            ModelFile {
                url: format!("{PARAKEET_BASE}/encoder-model.int8.onnx"),
                sha256: "6139d2fa7e1b086097b277c7149725edbab89cc7c7ae64b23c741be4055aff09"
                    .to_string(),
                size: 652_183_999,
                rel_path: "encoder-model.int8.onnx".to_string(),
            },
            ModelFile {
                url: format!("{PARAKEET_BASE}/decoder_joint-model.int8.onnx"),
                sha256: "eea7483ee3d1a30375daedc8ed83e3960c91b098812127a0d99d1c8977667a70"
                    .to_string(),
                size: 18_202_004,
                rel_path: "decoder_joint-model.int8.onnx".to_string(),
            },
            ModelFile {
                url: format!("{PARAKEET_BASE}/nemo128.onnx"),
                sha256: "a9fde1486ebfcc08f328d75ad4610c67835fea58c73ba57e3209a6f6cf019e9f"
                    .to_string(),
                size: 139_764,
                rel_path: "nemo128.onnx".to_string(),
            },
            ModelFile {
                url: format!("{PARAKEET_BASE}/vocab.txt"),
                sha256: "d58544679ea4bc6ac563d1f545eb7d474bd6cfa467f0a6e2c1dc1c7d37e3c35d"
                    .to_string(),
                size: 93_939,
                rel_path: "vocab.txt".to_string(),
            },
        ],
    }
}

/// Keep the entire export together. The encoder, joint decoder and mel
/// preprocessor all changed in this revision.
pub fn december_manifest() -> ModelManifest {
    const BASE: &str = "https://huggingface.co/istupakov/parakeet-tdt-0.6b-v3-onnx/resolve/2b137ccbd5ba5421c1e1391a227af0ab94a9beb5";
    let file = |name: &str, size, hash: &str| ModelFile {
        url: format!("{BASE}/{name}"),
        rel_path: name.to_string(),
        sha256: hash.to_string(),
        size,
    };
    ModelManifest {
        name: "parakeet-tdt-0.6b-v3-onnx-2026-12".into(),
        files: vec![
            file(
                "encoder-model.int8.onnx",
                636_386_400,
                "e8d4ad9e39f32d3fa75d7b688bd125fb9e4e471f84ef633254d8407982c80642",
            ),
            file(
                "decoder_joint-model.int8.onnx",
                23_543_873,
                "d72f8bc415771d70a03ce0bc5cb4d585ea1affb38d6c8177b44552915e5863b6",
            ),
            file(
                "nemo128.onnx",
                138_778,
                "52a876971ab68a567d3654ae5790234601146ca2808381204e00fdc5b99a3c07",
            ),
            file(
                "vocab.txt",
                93_939,
                "d58544679ea4bc6ac563d1f545eb7d474bd6cfa467f0a6e2c1dc1c7d37e3c35d",
            ),
        ],
    }
}

/// Manifest for the full-precision (fp32) build of
/// `istupakov/parakeet-tdt-0.6b-v3-onnx`. Unlike int8, the fp32 encoder stores
/// its weights in an external-data sidecar (`encoder-model.onnx.data`, ~2.4 GB)
/// that ONNX Runtime loads automatically from beside the graph file. The shared
/// `nemo128.onnx` / `vocab.txt` are byte-identical to the int8 set (same repo
/// files), so their hashes are reused.
///
/// Sizes/hashes were computed from a fresh download of these files on
/// 2026-07-06.
pub fn default_manifest_fp32() -> ModelManifest {
    ModelManifest {
        name: "parakeet-tdt-0.6b-v3-onnx-fp32".to_string(),
        files: vec![
            ModelFile {
                url: format!("{PARAKEET_BASE}/encoder-model.onnx"),
                sha256: "98a74b21b4cc0017c1e7030319a4a96f4a9506e50f0708f3a516d02a77c96bb1"
                    .to_string(),
                size: 41_770_866,
                rel_path: "encoder-model.onnx".to_string(),
            },
            ModelFile {
                url: format!("{PARAKEET_BASE}/encoder-model.onnx.data"),
                sha256: "9a22d372c51455c34f13405da2520baefb7125bd16981397561423ed32d24f36"
                    .to_string(),
                size: 2_435_420_160,
                rel_path: "encoder-model.onnx.data".to_string(),
            },
            ModelFile {
                url: format!("{PARAKEET_BASE}/decoder_joint-model.onnx"),
                sha256: "e978ddf6688527182c10fde2eb4b83068421648985ef23f7a86be732be8706c1"
                    .to_string(),
                size: 72_520_893,
                rel_path: "decoder_joint-model.onnx".to_string(),
            },
            ModelFile {
                url: format!("{PARAKEET_BASE}/nemo128.onnx"),
                sha256: "a9fde1486ebfcc08f328d75ad4610c67835fea58c73ba57e3209a6f6cf019e9f"
                    .to_string(),
                size: 139_764,
                rel_path: "nemo128.onnx".to_string(),
            },
            ModelFile {
                url: format!("{PARAKEET_BASE}/vocab.txt"),
                sha256: "d58544679ea4bc6ac563d1f545eb7d474bd6cfa467f0a6e2c1dc1c7d37e3c35d"
                    .to_string(),
                size: 93_939,
                rel_path: "vocab.txt".to_string(),
            },
        ],
    }
}

/// The download manifest for the requested [`Precision`].
pub fn manifest_for(precision: Precision) -> ModelManifest {
    match precision {
        Precision::Int8 => default_manifest(),
        Precision::Int8Dec2026 => december_manifest(),
        Precision::Fp32 => default_manifest_fp32(),
    }
}

/// Keep each pair of encoder and decoder digests pinned to its own revision.
/// Both exports use the same vocabulary and the same NeMo feature extractor.
pub fn canary_manifest() -> ModelManifest {
    canary_bundle(
        "canary-1b-v2-onnx-int8",
        CANARY_BASE,
        (
            859_078_138,
            "6d96e9945898e5ace48f4efecd459ca1df81859730be27b8af6b197639403ee1",
        ),
        (
            170_040_374,
            "52d83aa7aad41fbbe4f9dfcd341d784735a6eb4c6eb0d3290fc27a0d8ac39abf",
        ),
    )
}

/// December 16 INT8 export with a key/value cache. It uses the same filenames
/// as the previous model but different shapes. Never mix the two directories.
pub fn canary_december_manifest() -> ModelManifest {
    canary_bundle(
        "canary-1b-v2-onnx-int8-2026-12",
        "https://huggingface.co/istupakov/canary-1b-v2-onnx/resolve/dde2d9c2f15edb274b8751790c1437e361594838",
        (859_612_949, "4d3fe1b34237036de8d59f22376a2f769b17db968eb5852b189987fe9e02f436"),
        (190_306_760, "feb2cf414fd7f791cc54d5921adea8121aa1cf07f1114de604b0ce186891d427"),
    )
}

fn canary_bundle(
    name: &str,
    base: &str,
    encoder: (u64, &str),
    decoder: (u64, &str),
) -> ModelManifest {
    let file = |base: &str, path: &str, (size, sha256): (u64, &str)| ModelFile {
        url: format!("{base}/{path}"),
        rel_path: path.into(),
        sha256: sha256.into(),
        size,
    };
    ModelManifest {
        name: name.into(),
        files: vec![
            file(base, "encoder-model.int8.onnx", encoder),
            file(base, "decoder-model.int8.onnx", decoder),
            file(
                base,
                "vocab.txt",
                (
                    208_022,
                    "2c9efe6104fd29522ea27ce0e3aef5d37c690af4e5a4232e643e23ca403ffea3",
                ),
            ),
            // The Canary repository omits the NeMo preprocessor.
            file(
                PARAKEET_BASE,
                "nemo128.onnx",
                (
                    139_764,
                    "a9fde1486ebfcc08f328d75ad4610c67835fea58c73ba57e3209a6f6cf019e9f",
                ),
            ),
        ],
    }
}

/// A metadata-only check for the settings panel and the audio worker.
/// A missing or truncated model can be downloaded again. The downloader
/// verifies the checksum before installing each file.
pub fn manifest_present(dir: &Path, manifest: &ModelManifest) -> bool {
    manifest.files.iter().all(|f| {
        std::fs::metadata(dir.join(&f.rel_path)).is_ok_and(|m| m.is_file() && m.len() == f.size)
    })
}

/// Explicit, read-only integrity check. Never do this in the recording path:
/// an FP32 model alone can take over two gigabytes of reads. Distinguish an
/// unreadable file from a confirmed mismatch before offering a repair.
pub fn verify_installed_files(dir: &Path, manifest: &ModelManifest) -> Result<bool> {
    for file in &manifest.files {
        let path = dir.join(&file.rel_path);
        let metadata = match std::fs::metadata(&path) {
            Ok(info) => info,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e.into()),
        };
        if !metadata.is_file() || metadata.len() != file.size || hash_file(&path)? != file.sha256 {
            return Ok(false);
        }
    }
    Ok(true)
}

/// File name of the local LLM polish model on disk (shared by the manifest and
/// the loader so they always agree).
pub const LLM_MODEL_FILE: &str = "Qwen_Qwen3-1.7B-Q4_K_M.gguf";

/// Manifest for the local LLM polish model: Qwen3-1.7B, Q4_K_M GGUF, a single
/// ~1.28 GB file from `bartowski/Qwen_Qwen3-1.7B-GGUF`. Used only when the user
/// opts into `polish_mode = "local_llm"`.
///
/// The 1.7B model replaced the earlier 0.6B: the smaller model was prone to
/// regurgitating its own prompt example on short inputs. The fidelity guard
/// (`keebye_core::fidelity`) is the hard safety net either way.
///
/// SHA-256 and size were computed from a fresh download of this exact file on
/// 2026-07-06 (`shasum -a 256` + byte length).
pub fn default_llm_manifest() -> ModelManifest {
    ModelManifest {
        name: "qwen3-1.7b-q4_k_m".to_string(),
        files: vec![ModelFile {
            url: format!("{QWEN_BASE}/{LLM_MODEL_FILE}"),
            sha256: "72c5c3cb38fa32d5256e2fe30d03e7a64c6c79e668ad84057e3bd66e250b24fb".to_string(),
            size: 1_282_439_584,
            rel_path: LLM_MODEL_FILE.to_string(),
        }],
    }
}

/// Cheap size and file-type check for the local polish model.
pub fn llm_model_present(dir: &Path) -> bool {
    manifest_present(dir, &default_llm_manifest())
}

/// Cheap size and file-type check for a Parakeet bundle.
pub fn model_present(dir: &Path, precision: Precision) -> bool {
    manifest_present(dir, &manifest_for(precision))
}

/// How many tries in a row may fail before a download gives up.
const MAX_TRIES: u32 = 5;
/// Backoff cap between download retries (2s, 4s, 8s, 16s, 30s… deterministic).
const BACKOFF_CAP: Duration = Duration::from_secs(30);
/// What a download has to gain for its tries to count from the start again. A
/// server that sends a few bytes each time does not keep it going forever.
const REAL_PROGRESS: u64 = 1 << 20; // 1 MiB

/// Counts the failed tries of one download. A long one over a weak connection
/// can break off many times and still arrive, because [`download_model`] goes on
/// where it stopped. So only tries without progress in between add up.
pub struct Tries {
    failed: u32,
    /// The most that was on the disk when the count last began. After a file that
    /// starts over, the same bytes again are no progress.
    most: u64,
}

impl Tries {
    pub fn new(manifest: &ModelManifest, dest_dir: &Path) -> Self {
        Self {
            failed: 0,
            most: bytes_on_disk(manifest, dest_dir),
        }
    }

    /// After a failed try: how long to wait before the next one, or `None` to
    /// give up.
    pub fn failed(&mut self, manifest: &ModelManifest, dest_dir: &Path) -> Option<Duration> {
        let bytes = bytes_on_disk(manifest, dest_dir);
        if bytes >= self.most + REAL_PROGRESS {
            self.failed = 0;
            self.most = bytes;
        }
        self.failed += 1;
        (self.failed < MAX_TRIES).then(|| Duration::from_secs(1 << self.failed).min(BACKOFF_CAP))
    }
}

/// How much of a model has arrived, in finished files and partial ones.
fn bytes_on_disk(manifest: &ModelManifest, dest_dir: &Path) -> u64 {
    let size = |path: &Path| std::fs::metadata(path).map_or(0, |file| file.len());
    manifest
        .files
        .iter()
        .map(|file| dest_dir.join(&file.rel_path))
        .map(|path| size(&path) + size(&partial_of(&path)))
        .sum()
}

/// `<path>.partial` sibling used for in-progress downloads.
fn partial_of(final_path: &Path) -> PathBuf {
    let mut s = final_path.as_os_str().to_owned();
    s.push(".partial");
    PathBuf::from(s)
}

/// Atomically move a verified `.partial` onto its final path.
fn rename_into_place(partial: &Path, final_path: &Path) -> Result<()> {
    std::fs::rename(partial, final_path)
        .with_context(|| format!("rename {} -> {}", partial.display(), final_path.display()))
}

/// Stream a file through SHA-256 and return the lowercase hex digest.
fn hash_file(path: &Path) -> Result<String> {
    let file = File::open(path).with_context(|| format!("open {}", path.display()))?;
    Ok(model_hash::finish(model_hash::read(file)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A unique temp dir (the repo already avoids a `tempfile` dev-dep; mirror
    /// the pattern used by `tests/model_fetch.rs`).
    fn unique_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "keebye_present_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("system clock before UNIX epoch")
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn touch(path: &Path) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("create parent");
        }
        std::fs::write(path, b"x").expect("write stub file");
    }

    #[test]
    fn a_download_gives_up_only_after_tries_that_bring_nothing() {
        let dir = unique_dir();
        let file = |name: &str| ModelFile {
            url: String::new(),
            sha256: String::new(),
            size: 0,
            rel_path: name.into(),
        };
        let manifest = ModelManifest {
            name: "test".into(),
            files: vec![file("a.onnx"), file("b.onnx")],
        };
        let has = |name: &str, bytes: u64| {
            let file = File::create(dir.join(name)).unwrap();
            file.set_len(bytes).unwrap();
        };
        let waits = |tries: &mut Tries| tries.failed(&manifest, &dir).map(|wait| wait.as_secs());
        const MB: u64 = 1 << 20;

        // Without a connection it waits a little longer each time, then ends.
        has("a.onnx", 5 * MB);
        has("b.onnx.partial", 10 * MB);
        let mut tries = Tries::new(&manifest, &dir);
        let all: Vec<_> = (0..5).map(|_| waits(&mut tries)).collect();
        assert_eq!(all, [Some(2), Some(4), Some(8), Some(16), None]);

        // Each break after more of the file is the first one again.
        let mut tries = Tries::new(&manifest, &dir);
        for more in 11..40 {
            has("b.onnx.partial", more * MB);
            assert_eq!(waits(&mut tries), Some(2));
            assert_eq!(waits(&mut tries), Some(4));
        }
        // The last byte of a file gives it its name, and nothing is lost by that.
        std::fs::rename(dir.join("b.onnx.partial"), dir.join("b.onnx")).unwrap();
        assert_eq!(waits(&mut tries), Some(8));
        std::fs::remove_file(dir.join("b.onnx")).unwrap();

        // Little by little counts once it is a megabyte, byte by byte does not.
        has("b.onnx.partial", 10 * MB);
        let mut tries = Tries::new(&manifest, &dir);
        let little: Vec<_> = (1..=6)
            .map(|n| {
                has("b.onnx.partial", 10 * MB + n * MB / 3 + n);
                waits(&mut tries)
            })
            .collect();
        assert_eq!(little, [2, 4, 2, 4, 8, 2].map(Some));
        has("b.onnx.partial", 10 * MB);
        let mut tries = Tries::new(&manifest, &dir);
        let bytes: Vec<_> = (1..=5)
            .map(|n| {
                has("b.onnx.partial", 10 * MB + n);
                waits(&mut tries)
            })
            .collect();
        assert_eq!(bytes[4], None);

        // A server that starts the file over each time brings nothing new.
        let mut tries = Tries::new(&manifest, &dir);
        for part in [3, 8, 2, 9] {
            has("b.onnx.partial", part * MB);
            assert!(waits(&mut tries).is_some());
        }
        has("b.onnx.partial", 7 * MB);
        assert_eq!(waits(&mut tries), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn canary_versions_are_distinct_but_share_the_input_format_and_vocabulary() {
        let old = SttEngineKind::parse("canary");
        let new = SttEngineKind::parse("canary_202612");
        assert_ne!(old, new);
        assert!(old.is_canary() && new.is_canary());
        assert!(!SttEngineKind::parse("canary_other").is_canary());
        let a = old.download_manifest().unwrap();
        let b = new.download_manifest().unwrap();
        assert_ne!(a.name, b.name);
        assert_eq!(b.files.iter().map(|f| f.size).sum::<u64>(), 1_050_267_495);
        assert_eq!(b.files.len(), 4);
        for (old, new) in a.files.iter().zip(&b.files) {
            assert_eq!(old.rel_path, new.rel_path);
            let shared = matches!(new.rel_path.as_str(), "vocab.txt" | "nemo128.onnx");
            assert_eq!(old.sha256 == new.sha256, shared);
            assert_eq!(old.size == new.size, shared);
        }
    }

    #[test]
    fn model_urls_pin_the_revision_that_matches_the_checksums() {
        for bundle in [
            default_manifest(),
            december_manifest(),
            default_manifest_fp32(),
            canary_manifest(),
            canary_december_manifest(),
            default_llm_manifest(),
        ] {
            for file in bundle.files {
                let (revision, path) = file
                    .url
                    .split_once("/resolve/")
                    .unwrap()
                    .1
                    .split_once('/')
                    .unwrap();
                assert_eq!(revision.len(), 40, "expected a commit in {}", file.url);
                assert!(revision.bytes().all(|c| c.is_ascii_hexdigit()));
                assert_eq!(path, file.rel_path);
            }
        }
    }

    #[test]
    fn offline_check_catches_equal_length_damage_in_every_speech_file() {
        for mut manifest in [
            default_manifest(),
            december_manifest(),
            default_manifest_fp32(),
            canary_manifest(),
            canary_december_manifest(),
        ] {
            let dir = unique_dir();
            for entry in &mut manifest.files {
                entry.size = 1;
                entry.sha256 = model_hash::bytes(b"x");
                touch(&dir.join(&entry.rel_path));
            }
            assert!(verify_installed_files(&dir, &manifest).unwrap());
            for entry in &manifest.files {
                let path = dir.join(&entry.rel_path);
                std::fs::write(&path, b"y").unwrap();
                // Routine readiness stays fast. Only an explicit check reads the bytes.
                assert!(manifest_present(&dir, &manifest));
                assert!(
                    !verify_installed_files(&dir, &manifest).unwrap(),
                    "{}",
                    entry.rel_path
                );
                assert_eq!(std::fs::read(&path).unwrap(), b"y");
                touch(&path);
            }
            assert!(verify_installed_files(&dir, &manifest).unwrap());
            std::fs::remove_file(dir.join(&manifest.files[0].rel_path)).unwrap();
            assert!(!verify_installed_files(&dir, &manifest).unwrap());
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn model_readiness_rejects_missing_truncated_oversized_and_non_file_entries() {
        let dir = unique_dir();
        let mut bundle = default_manifest();
        // Exercise the real check without allocating a multi-gigabyte file.
        for f in &mut bundle.files {
            f.size = 1;
        }
        let path = dir.join(&bundle.files[0].rel_path);
        for f in &bundle.files[1..] {
            touch(&dir.join(&f.rel_path));
        }
        assert!(!manifest_present(&dir, &bundle));
        std::fs::create_dir(&path).unwrap();
        assert!(!manifest_present(&dir, &bundle));
        std::fs::remove_dir(&path).unwrap();
        std::fs::write(&path, []).unwrap();
        assert!(!manifest_present(&dir, &bundle));
        std::fs::write(&path, b"xx").unwrap();
        assert!(!manifest_present(&dir, &bundle));
        touch(&path);
        assert!(manifest_present(&dir, &bundle));
        assert!(!model_present(&dir, Precision::Int8));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn llm_manifest_is_single_file_and_rejects_truncation() {
        let dir = unique_dir();
        let m = default_llm_manifest();
        assert_eq!(m.files.len(), 1);
        assert_eq!(m.files[0].rel_path, LLM_MODEL_FILE);

        assert!(!llm_model_present(&dir));
        touch(&dir.join(LLM_MODEL_FILE));
        assert!(!llm_model_present(&dir));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn stt_engine_kind_parse_maps_to_precision_and_dir_with_int8_default() {
        assert_eq!(SttEngineKind::parse("native"), SttEngineKind::Native);
        assert_eq!(
            SttEngineKind::parse("parakeet_int8"),
            SttEngineKind::Parakeet(Precision::Int8)
        );
        assert_eq!(
            SttEngineKind::parse("parakeet_fp32"),
            SttEngineKind::Parakeet(Precision::Fp32)
        );
        // fp16 is not published upstream; it and any unknown value fall back to
        // the shipped int8 default rather than erroring.
        assert_eq!(
            SttEngineKind::parse("parakeet_fp16"),
            SttEngineKind::Parakeet(Precision::Int8)
        );
        assert_eq!(
            SttEngineKind::parse("nonsense"),
            SttEngineKind::Parakeet(Precision::Int8)
        );
        assert_eq!(SttEngineKind::parse("canary"), SttEngineKind::Canary);

        // Native downloads nothing; the model engines each yield a manifest.
        assert!(SttEngineKind::Native.download_manifest().is_none());
        assert!(SttEngineKind::Canary.download_manifest().is_some());
        assert!(SttEngineKind::Parakeet(Precision::Int8)
            .download_manifest()
            .is_some());

        // Precision → on-disk model subdir suffix (int8 keeps the base layout,
        // fp32 lives in the `-fp32` sibling so both coexist).
        assert_eq!(Precision::Int8.dir_suffix(), None);
        assert_eq!(Precision::Fp32.dir_suffix(), Some("fp32"));
    }

    #[test]
    fn fp32_manifest_lists_external_data_and_reuses_shared_hashes() {
        let fp32 = default_manifest_fp32();
        let int8 = default_manifest();
        // The fp32 encoder ships weights in an external-data sidecar.
        assert!(fp32
            .files
            .iter()
            .any(|f| f.rel_path == "encoder-model.onnx.data"));
        // Shared preprocessor/vocab hashes are identical across precisions.
        let shared = |m: &ModelManifest, name: &str| {
            m.files
                .iter()
                .find(|f| f.rel_path == name)
                .map(|f| f.sha256.clone())
        };
        assert_eq!(shared(&fp32, "nemo128.onnx"), shared(&int8, "nemo128.onnx"));
        assert_eq!(shared(&fp32, "vocab.txt"), shared(&int8, "vocab.txt"));
    }
}
