//! Qwen3-1.7B local polisher via `llama-cpp-2` (llama.cpp + Metal).
//!
//! The lifecycle follows OpenWhispr's local cleanup (one resident llama.cpp
//! model, prompt-prefix KV reuse, a warm-up before the first dictation, greedy
//! decoding with thinking disabled, and the raw text kept on any failure):
//!
//! - The weights are loaded **once** and one llama context is kept for the life
//!   of the polisher. Creating a context per utterance cost 130–1250 ms on an
//!   M2 (KV cache plus Metal compute buffers), more than the whole budget.
//! - The KV cache keeps whatever prompt it last saw. Each utterance reuses the
//!   longest common token prefix (llama-server's prompt cache), so the
//!   ~740-token system prompt and examples are evaluated once at load and only
//!   the transcript is prefilled per dictation.
//! - The prompt, validation and budgets live in [`keebye_core::polish_prompt`]
//!   (model-free and unit tested). Every failure — an error, the deadline, the
//!   token budget, or an output the validation rejects — returns the
//!   rule-based [`keebye_core::cleanup`] result, so the model can never block,
//!   drop, or replace what the user said.

use std::num::NonZeroU32;
use std::path::Path;
use std::ptr::NonNull;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use anyhow::{bail, ensure, Context, Result};

use llama_cpp_2::context::params::LlamaContextParams;
use llama_cpp_2::context::LlamaContext;
use llama_cpp_2::llama_backend::LlamaBackend;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::model::params::LlamaModelParams;
use llama_cpp_2::model::{AddBos, LlamaModel};
use llama_cpp_2::sampling::LlamaSampler;
use llama_cpp_2::token::LlamaToken;

use keebye_core::cleanup;
use keebye_core::languages::Languages;
use keebye_core::polish_prompt::{self, Rejection};
use keebye_core::session::Polisher;

use super::{set_state, PolishState};

/// Context window: the ~740-token system prompt and examples, a long
/// dictation, and its cleanup. Longer dictations skip the model (rule-based cleanup).
const CONTEXT_TOKENS: u32 = 2048;
/// CPU threads. All layers run on Metal, so CPU threads only add contention
/// (OpenWhispr starts llama-server with 4).
const MAX_THREADS: i32 = 4;

/// Process-global llama.cpp backend. Initialized once and never freed (it lives
/// for the process), so re-loading the model never re-inits the backend.
static BACKEND: OnceLock<LlamaBackend> = OnceLock::new();

/// Whether llama.cpp can run on this processor. Its x86-64 code is compiled
/// for the four features below, with nothing slower to fall back to. Without
/// one of them the first call ends the whole app, and does so at every start,
/// because the installed model loads on its own.
pub(super) fn processor_supported() -> bool {
    #[cfg(target_arch = "x86_64")]
    let supported = is_x86_feature_detected!("avx2")
        && is_x86_feature_detected!("fma")
        && is_x86_feature_detected!("f16c")
        && is_x86_feature_detected!("bmi2");
    #[cfg(not(target_arch = "x86_64"))]
    let supported = true;
    supported
}

fn shared_backend() -> Result<&'static LlamaBackend> {
    if let Some(backend) = BACKEND.get() {
        return Ok(backend);
    }
    let backend = LlamaBackend::init().context("init llama backend")?;
    Ok(BACKEND.get_or_init(|| backend))
}

/// The resident context and the tokens currently in its KV cache (sequence 0,
/// positions `0..cached.len()`).
struct Session {
    ctx: LlamaContext<'static>,
    cached: Vec<LlamaToken>,
}

/// Resident Qwen3 polisher: the model and one reused context.
pub struct LocalLlmPolisher {
    /// Borrows `*model`. Always dropped before it (see `Drop`).
    session: Option<Session>,
    /// Owned model (from `Box::into_raw`), at a stable address for `session`.
    model: NonNull<LlamaModel>,
}

// SAFETY: the llama model and context are only used through `&mut self`, so
// never from two threads at once; llama.cpp allows a context to move between
// threads. The polisher is loaded on one thread and handed to the session
// worker.
unsafe impl Send for LocalLlmPolisher {}

impl Drop for LocalLlmPolisher {
    fn drop(&mut self) {
        // The context borrows the model: free it first.
        self.session = None;
        // SAFETY: `model` came from `Box::into_raw` in `load` and is freed once.
        drop(unsafe { Box::from_raw(self.model.as_ptr()) });
        set_state(PolishState::Off);
    }
}

impl LocalLlmPolisher {
    /// Load the GGUF once (offloaded to Metal), create the resident context,
    /// evaluate the system prompt into its KV cache, and run one warm-up polish
    /// so the first real dictation is warm. Returns an error if the file is
    /// missing or not loadable, or the processor cannot run llama.cpp — the
    /// caller then stays on rule-based cleanup.
    pub fn load(model_path: &Path) -> Result<Self> {
        set_state(PolishState::Loading);
        let result = Self::load_inner(model_path, processor_supported());
        set_state(if result.is_ok() {
            PolishState::Ready
        } else {
            PolishState::Failed
        });
        result
    }

    fn load_inner(model_path: &Path, supported: bool) -> Result<Self> {
        // Ahead of the backend, whose own setup already runs that code.
        ensure!(supported, "this processor cannot run the cleanup model");
        let backend = shared_backend()?;
        let model_params = LlamaModelParams::default().with_n_gpu_layers(1000);
        let model = LlamaModel::load_from_file(backend, model_path, &model_params)
            .with_context(|| format!("load gguf {}", model_path.display()))?;
        let model = NonNull::from(Box::leak(Box::new(model)));
        let mut polisher = LocalLlmPolisher {
            session: None,
            model,
        };

        let n_threads = std::thread::available_parallelism()
            .map(|n| n.get() as i32)
            .unwrap_or(MAX_THREADS)
            .min(MAX_THREADS);
        let n_ctx = NonZeroU32::new(CONTEXT_TOKENS).context("nonzero context size")?;
        let ctx_params = LlamaContextParams::default()
            .with_n_ctx(Some(n_ctx))
            .with_n_batch(CONTEXT_TOKENS)
            .with_n_threads(n_threads)
            .with_n_threads_batch(n_threads);
        // SAFETY: the model lives at a stable heap address until `Drop`, which
        // frees this context first; the 'static lifetime never escapes `self`.
        let model_ref: &'static LlamaModel = unsafe { &*polisher.model.as_ptr() };
        let ctx = model_ref
            .new_context(backend, ctx_params)
            .context("create llama context")?;
        polisher.session = Some(Session {
            ctx,
            cached: Vec::new(),
        });

        // Warm the Metal pipelines and leave the system prompt in the cache.
        let warm = polisher.generate("um so this is a quick warm up of the model");
        if let Err(e) = warm {
            bail!("warm-up failed: {e:#}");
        }
        Ok(polisher)
    }

    fn model(&self) -> &LlamaModel {
        // SAFETY: valid from `load` until `Drop`.
        unsafe { self.model.as_ref() }
    }

    /// Diagnostic: run one generation and report raw output, timings, the
    /// final text `polish` would return, and why it fell back (if it did).
    pub fn trace(&mut self, text: &str, languages: &Languages) -> PolishTrace {
        let start = Instant::now();
        let generation = self.generate(text);
        let decision = decide(text, languages, &generation);
        PolishTrace {
            generation: generation.map_err(|e| format!("{e:#}")),
            fallback: decision.as_ref().err().cloned(),
            final_text: decision.unwrap_or_else(|_| cleanup::cleanup(text, languages)),
            total: start.elapsed(),
        }
    }

    /// One greedy, no-think generation for `text`, reusing the cached prompt
    /// prefix. Stops at end-of-turn, the token budget, or the deadline.
    fn generate(&mut self, text: &str) -> Result<Generation> {
        let t0 = Instant::now();
        let prompt = polish_prompt::build_prompt(text);
        let tokens = self
            .model()
            .str_to_token(&prompt, AddBos::Never)
            .context("tokenize prompt")?;
        let input_tokens = self
            .model()
            .str_to_token(text.trim(), AddBos::Never)
            .context("tokenize transcript")?
            .len();
        let max_new = polish_prompt::max_new_tokens(input_tokens);
        let deadline = t0 + polish_prompt::deadline(input_tokens);
        if tokens.len() + max_new > CONTEXT_TOKENS as usize {
            bail!("dictation too long for the polish context");
        }

        // SAFETY: see `load_inner`; the reference never outlives `self`.
        let model: &LlamaModel = unsafe { &*self.model.as_ptr() };
        let session = self.session.as_mut().context("no llama context")?;

        // Reuse the longest common prefix of what is cached; keep at least the
        // last prompt token to decode, since its logits start the answer.
        let reuse = common_prefix(&session.cached, &tokens).min(tokens.len() - 1);
        session
            .ctx
            .clear_kv_cache_seq(Some(0), Some(reuse as u32), None)
            .context("trim kv cache")?;
        session.cached.truncate(reuse);

        let mut batch = LlamaBatch::new(CONTEXT_TOKENS as usize, 1);
        let last = tokens.len() - 1;
        for (pos, tok) in tokens.iter().enumerate().skip(reuse) {
            batch
                .add(*tok, pos as i32, &[0], pos == last)
                .context("add prompt token")?;
        }
        session.ctx.decode(&mut batch).context("decode prompt")?;
        session.cached.extend_from_slice(&tokens[reuse..]);
        let prefill = t0.elapsed();

        let mut sampler = LlamaSampler::chain_simple([LlamaSampler::greedy()]);
        let mut decoder = encoding_rs::UTF_8.new_decoder();
        let mut raw = String::new();
        let mut completed = false;
        let mut timed_out = false;
        let mut generated = 0usize;
        let mut logits_at = batch.n_tokens() - 1;

        while generated < max_new {
            if Instant::now() >= deadline {
                timed_out = true;
                break;
            }
            let token = sampler.sample(&session.ctx, logits_at);
            sampler.accept(token);
            if model.is_eog_token(token) {
                completed = true;
                break;
            }
            generated += 1;
            let piece = model
                .token_to_piece(token, &mut decoder, false, None)
                .context("detokenize")?;
            raw.push_str(&piece);

            batch.clear();
            batch
                .add(token, session.cached.len() as i32, &[0], true)
                .context("add generated token")?;
            session
                .ctx
                .decode(&mut batch)
                .context("decode generated token")?;
            session.cached.push(token);
            logits_at = 0;
        }

        Ok(Generation {
            raw,
            completed,
            timed_out,
            prompt_tokens: tokens.len(),
            reused_tokens: reuse,
            generated_tokens: generated,
            prefill,
            total: t0.elapsed(),
        })
    }
}

impl Polisher for LocalLlmPolisher {
    fn polish(&mut self, text: &str, languages: &Languages, enhancement_enabled: bool) -> String {
        if !enhancement_enabled {
            return text.to_string();
        }
        if text.trim().is_empty() {
            return cleanup::cleanup(text, languages);
        }
        let generation = self.generate(text);
        match decide(text, languages, &generation) {
            Ok(polished) => {
                if let Ok(g) = &generation {
                    eprintln!(
                        "keebye: polish: local LLM in {} ms ({} new tokens)",
                        g.total.as_millis(),
                        g.generated_tokens
                    );
                }
                polished
            }
            Err(reason) => {
                eprintln!("keebye: polish: using rule-based cleanup ({reason})");
                cleanup::cleanup(text, languages)
            }
        }
    }
}

/// The polished text, or why the rule-based cleanup is used instead.
fn decide(
    text: &str,
    languages: &Languages,
    generation: &Result<Generation>,
) -> std::result::Result<String, String> {
    match generation {
        Err(e) => Err(format!("model error: {e:#}")),
        Ok(g) if g.timed_out => Err(Rejection::TimedOut.to_string()),
        Ok(g) => {
            polish_prompt::accept(text, &g.raw, languages, g.completed).map_err(|r| r.to_string())
        }
    }
}

fn common_prefix(a: &[LlamaToken], b: &[LlamaToken]) -> usize {
    a.iter().zip(b).take_while(|(x, y)| x == y).count()
}

/// One generation's raw result and timings (diagnostics and probe output).
#[derive(Debug, Clone)]
pub struct Generation {
    pub raw: String,
    pub completed: bool,
    pub timed_out: bool,
    pub prompt_tokens: usize,
    /// Prompt tokens served from the KV cache instead of being prefilled.
    pub reused_tokens: usize,
    pub generated_tokens: usize,
    /// Time to the first sampled token (tokenize + prefill).
    pub prefill: Duration,
    pub total: Duration,
}

/// What one [`LocalLlmPolisher::trace`] call saw.
#[derive(Debug)]
pub struct PolishTrace {
    pub generation: std::result::Result<Generation, String>,
    pub final_text: String,
    /// Why the rule-based fallback was used, or `None` when the LLM won.
    pub fallback: Option<String>,
    pub total: Duration,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn generation(raw: &str, completed: bool, timed_out: bool) -> Result<Generation> {
        Ok(Generation {
            raw: raw.to_string(),
            completed,
            timed_out,
            prompt_tokens: 0,
            reused_tokens: 0,
            generated_tokens: 0,
            prefill: Duration::ZERO,
            total: Duration::ZERO,
        })
    }

    const INPUT: &str = "um please review the release checklist and confirm that the download resumes correctly after a network interruption. Then check the account settings and verify that the selected model remains available after restarting the application. Finally send the complete report tomorrow.";
    const PREFIX: &str = "Please review the release checklist and confirm that the download resumes correctly after a network interruption. Then check the account settings and verify that the selected model";

    #[test]
    fn a_processor_that_cannot_run_the_model_is_refused_before_loading_starts() {
        let model = Path::new("not-installed.gguf");
        let error = LocalLlmPolisher::load_inner(model, false).err().unwrap();
        assert!(error.to_string().contains("processor"), "{error:#}");
    }

    #[test]
    fn budget_exhaustion_rejects_plausible_prefix() {
        let decision = decide(
            INPUT,
            &Languages::default(),
            &generation(PREFIX, false, false),
        );
        assert!(decision.unwrap_err().contains("token budget"));
    }

    #[test]
    fn deadline_falls_back() {
        let decision = decide(
            INPUT,
            &Languages::default(),
            &generation(PREFIX, false, true),
        );
        assert_eq!(decision.unwrap_err(), Rejection::TimedOut.to_string());
    }

    #[test]
    fn model_error_falls_back() {
        let decision = decide(
            INPUT,
            &Languages::default(),
            &Err(anyhow::anyhow!("decode failed")),
        );
        assert!(decision.unwrap_err().contains("decode failed"));
    }

    #[test]
    fn completed_cleanup_is_used() {
        let complete = INPUT.trim_start_matches("um ");
        assert_eq!(
            decide(
                INPUT,
                &Languages::default(),
                &generation(complete, true, false)
            ),
            Ok(polish_prompt::sweep(complete, &Languages::default()))
        );
    }

    #[test]
    fn echoed_transcript_falls_back() {
        let decision = decide(
            "hello what's up",
            &Languages::default(),
            &generation("hello what's up", true, false),
        );
        assert_eq!(decision.unwrap_err(), Rejection::Unchanged.to_string());
    }

    #[test]
    fn common_prefix_counts_matching_tokens() {
        let t = |v: &[i32]| v.iter().map(|&x| LlamaToken::new(x)).collect::<Vec<_>>();
        assert_eq!(common_prefix(&t(&[1, 2, 3]), &t(&[1, 2, 4])), 2);
        assert_eq!(common_prefix(&t(&[]), &t(&[1])), 0);
        assert_eq!(common_prefix(&t(&[1, 2]), &t(&[1, 2, 3])), 2);
    }
}
