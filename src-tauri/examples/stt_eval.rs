//! Accuracy and latency evaluation of the local speech engines.
//!
//! Runs every case of `tests/fixtures/stt_eval/cases.json` (English and
//! Romanian, synthesised with macOS `say`) through each engine available on
//! this machine, under several audio conditions and decoding options, and
//! prints word error rate (WER, see `stt::wer`), how many technical terms
//! survived, the median wall time per utterance and the real-time factor
//! (wall time / audio length). Results are written up in `docs/stt-accuracy.md`.
//!
//! ```bash
//! KEEBYE_MODEL_DIR="$HOME/Library/Application Support/com.keebye.app/models/parakeet-v3" \
//!   cargo run -p keebye --release --example stt_eval -- [engines] [-v]
//! ```
//!
//! `engines` is a comma list of `parakeet`, `shipped`, `apple`, `canary`
//! (default: all available). `shipped` is Keebye's own `ParakeetOrt` (TDT
//! decoder and silence trim): as is, with non-Latin text written out in
//! Latin letters (what the app does for Latin-only `languages`), and with
//! non-Latin tokens masked while decoding (`keebye_core::script`). `-v` prints every transcript of the reference
//! condition; `--reference` runs only that condition.
//!
//! Use `shipped-default` to load only the standard local model.
//! Each row scores the engine, product names, then rule-based cleanup for
//! prose, with an empty personal dictionary and no per-app overrides.
//! Timings measure inference only. Terms must match complete words.
//!
//! - `KEEBYE_EVAL_CASES` — another directory laid out like the fixture
//!   (`cases.json` plus `<id>.wav`), e.g. real recordings kept out of the repo.
//!
//! - `KEEBYE_MODEL_DIR` — Parakeet v3 int8 directory (absolute).
//! - `KEEBYE_MODEL_DIR_FP32` — optional Parakeet fp32 directory.
//! - `KEEBYE_CANARY_DIR` — optional Canary 1B v2 int8 directory.
//! - `KEEBYE_EVAL_RUNS` — timed runs per case (default 1; the median is kept).
//!
//! Apple Speech needs Speech Recognition permission for the terminal that
//! runs this; it is skipped with a note when that is missing.

#[cfg(target_os = "macos")]
fn main() -> anyhow::Result<()> {
    eval::main()
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("stt_eval is macOS-only");
}

#[cfg(target_os = "macos")]
mod eval {
    use std::path::{Path, PathBuf};
    use std::time::Instant;

    use anyhow::Context;
    use keebye_core::languages::Languages;
    use keebye_core::{cleanup, gain, lexicon};
    use keebye_lib::model_fetch::Precision;
    use keebye_lib::stt::parakeet_ort::ParakeetOrt;
    use keebye_lib::stt::{trim, wer, SttEngine};
    use transcribe_rs::onnx::canary::CanaryModel;
    use transcribe_rs::onnx::parakeet::ParakeetModel;
    use transcribe_rs::onnx::Quantization;
    use transcribe_rs::{SpeechModel, TranscribeOptions};

    const RATE: usize = 16_000;

    struct Case {
        id: String,
        lang: String,
        references: Vec<String>,
        terms: Vec<String>,
        /// Speech only: `say`'s own leading and trailing silence removed.
        speech: Vec<i16>,
    }

    /// How the buffer handed to the engine is built from a case's speech.
    #[derive(Clone, Copy)]
    struct Audio {
        /// Silence before the first word, in ms.
        lead_ms: usize,
        /// Silence after the last word, in ms.
        trail_ms: usize,
        /// Linear scale applied to the speech (1.0 = `say`'s level).
        scale: f32,
        /// White noise RMS relative to full scale (0 = none), added everywhere.
        noise_rms: f32,
        /// Run `keebye_core::gain::normalize` first, as the app does.
        gain: bool,
        /// Cut long silence with `stt::trim::speech_range`, as `ParakeetOrt` does.
        trim: bool,
    }

    const APP_LIKE: Audio = Audio {
        lead_ms: 300,
        trail_ms: 0,
        scale: 1.0,
        noise_rms: 0.0,
        gain: true,
        trim: false,
    };

    /// A slow release or tap mode: 3 s of -60 dBFS room tone after the speech.
    const LONG_HOLD: Audio = Audio {
        lead_ms: 500,
        trail_ms: 3000,
        noise_rms: 0.001,
        ..APP_LIKE
    };

    /// Engine-side padding (transcribe-rs `TranscribeOptions`); `None` = the
    /// engine default (Parakeet: 250 ms lead, 0 ms trail).
    #[derive(Clone, Copy)]
    struct Pads {
        lead: Option<u32>,
        trail: Option<u32>,
    }

    const DEFAULT_PADS: Pads = Pads {
        lead: None,
        trail: None,
    };

    struct Scenario {
        name: &'static str,
        audio: Audio,
        pads: Pads,
    }

    fn scenarios() -> Vec<Scenario> {
        let a = APP_LIKE;
        vec![
            Scenario {
                name: "reference: lead 300, trail 0, gain, default pads",
                audio: a,
                pads: DEFAULT_PADS,
            },
            Scenario {
                name: "lead 0 (first-word clipping)",
                audio: Audio { lead_ms: 0, ..a },
                pads: DEFAULT_PADS,
            },
            Scenario {
                name: "lead 0, engine lead pad 0",
                audio: Audio { lead_ms: 0, ..a },
                pads: Pads {
                    lead: Some(0),
                    trail: None,
                },
            },
            Scenario {
                name: "trail 200 (app tail)",
                audio: Audio { trail_ms: 200, ..a },
                pads: DEFAULT_PADS,
            },
            Scenario {
                name: "engine trail pad 250",
                audio: a,
                pads: Pads {
                    lead: None,
                    trail: Some(250),
                },
            },
            Scenario {
                name: "engine trail pad 500",
                audio: a,
                pads: Pads {
                    lead: None,
                    trail: Some(500),
                },
            },
            Scenario {
                name: "engine lead pad 500",
                audio: a,
                pads: Pads {
                    lead: Some(500),
                    trail: None,
                },
            },
            Scenario {
                name: "gain off",
                audio: Audio { gain: false, ..a },
                pads: DEFAULT_PADS,
            },
            Scenario {
                name: "quiet -34 dB, gain on",
                audio: Audio { scale: 0.02, ..a },
                pads: DEFAULT_PADS,
            },
            Scenario {
                name: "quiet -34 dB, gain off",
                audio: Audio {
                    scale: 0.02,
                    gain: false,
                    ..a
                },
                pads: DEFAULT_PADS,
            },
            Scenario {
                name: "noise ~20 dB SNR, gain on",
                audio: Audio {
                    noise_rms: 0.01,
                    ..a
                },
                pads: DEFAULT_PADS,
            },
            Scenario {
                name: "long hold: 500 + 3000 ms room tone",
                audio: LONG_HOLD,
                pads: DEFAULT_PADS,
            },
            Scenario {
                name: "long hold, trimmed (shipped)",
                audio: Audio {
                    trim: true,
                    ..LONG_HOLD
                },
                pads: DEFAULT_PADS,
            },
            Scenario {
                name: "reference, trimmed (shipped)",
                audio: Audio { trim: true, ..a },
                pads: DEFAULT_PADS,
            },
        ]
    }

    fn fixture_dir() -> PathBuf {
        std::env::var("KEEBYE_EVAL_CASES")
            .map(PathBuf::from)
            .unwrap_or_else(|_| {
                Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/stt_eval")
            })
    }

    fn read_wav(path: &Path) -> anyhow::Result<Vec<i16>> {
        let mut reader =
            hound::WavReader::open(path).with_context(|| format!("open {}", path.display()))?;
        let spec = reader.spec();
        anyhow::ensure!(
            spec.sample_rate == RATE as u32 && spec.channels == 1,
            "{} must be 16 kHz mono",
            path.display()
        );
        Ok(reader.samples::<i16>().collect::<Result<_, _>>()?)
    }

    /// Cut leading and trailing samples quieter than ~-40 dBFS.
    fn trim(samples: &[i16]) -> Vec<i16> {
        const LOUD: i16 = 330;
        let first = samples.iter().position(|s| s.abs() >= LOUD).unwrap_or(0);
        let last = samples
            .iter()
            .rposition(|s| s.abs() >= LOUD)
            .map_or(samples.len(), |i| i + 1);
        samples[first..last.max(first)].to_vec()
    }

    fn load_cases() -> anyhow::Result<Vec<Case>> {
        let dir = fixture_dir();
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("cases.json"))?)?;
        let strings = |v: &serde_json::Value| -> Vec<String> {
            v.as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|s| s.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default()
        };
        json["cases"]
            .as_array()
            .context("cases.json: no cases")?
            .iter()
            .map(|c| {
                let id = c["id"].as_str().context("case id")?.to_string();
                let speech = trim(&read_wav(&dir.join(format!("{id}.wav")))?);
                Ok(Case {
                    lang: c["lang"].as_str().context("case lang")?.to_string(),
                    references: strings(&c["references"]),
                    terms: strings(&c["terms"]),
                    speech,
                    id,
                })
            })
            .collect()
    }

    /// Deterministic white noise (xorshift), uniform with the given RMS.
    fn noise(len: usize, rms: f32, seed: u64) -> Vec<f32> {
        let mut x = seed | 1;
        let amp = rms * 3f32.sqrt();
        (0..len)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                ((x >> 11) as f32 / (1u64 << 53) as f32 * 2.0 - 1.0) * amp
            })
            .collect()
    }

    fn build(case: &Case, audio: Audio, seed: u64) -> Vec<i16> {
        let lead = audio.lead_ms * RATE / 1000;
        let trail = audio.trail_ms * RATE / 1000;
        let mut buf = vec![0f32; lead];
        buf.extend(
            case.speech
                .iter()
                .map(|&s| f32::from(s) / 32768.0 * audio.scale),
        );
        buf.resize(buf.len() + trail, 0.0);
        if audio.noise_rms > 0.0 {
            for (s, n) in buf.iter_mut().zip(noise(
                lead + case.speech.len() + trail,
                audio.noise_rms,
                seed,
            )) {
                *s += n;
            }
        }
        let pcm: Vec<i16> = buf
            .iter()
            .map(|s| (s.clamp(-1.0, 1.0) * 32767.0) as i16)
            .collect();
        let pcm = if audio.gain {
            gain::normalize(&pcm)
        } else {
            pcm
        };
        if audio.trim {
            pcm[trim::speech_range(&pcm)].to_vec()
        } else {
            pcm
        }
    }

    fn to_f32(pcm: &[i16]) -> Vec<f32> {
        pcm.iter().map(|&s| f32::from(s) / 32768.0).collect()
    }

    /// Samples clipped at full scale (|x| >= 32767) in a buffer.
    fn clipped(pcm: &[i16]) -> usize {
        pcm.iter().filter(|s| s.unsigned_abs() >= 32_767).count()
    }

    enum Engine {
        Parakeet(String, ParakeetModel),
        Shipped(String, Box<ParakeetOrt>),
        Canary(CanaryModel),
        Apple(String, keebye_lib::stt::apple_speech::AppleSpeechEngine),
    }

    impl Engine {
        fn label(&self) -> String {
            match self {
                Engine::Parakeet(label, _) => format!("parakeet-v3 {label}"),
                Engine::Shipped(label, _) => format!("keebye ParakeetOrt int8 {label}"),
                Engine::Canary(_) => "canary-1b-v2 int8".into(),
                Engine::Apple(locale, _) => format!("apple-speech {locale}"),
            }
        }

        /// Languages this engine instance is evaluated on.
        fn langs(&self) -> &'static [&'static str] {
            match self {
                Engine::Apple(locale, _) if locale.starts_with("ro") => &["ro"],
                Engine::Apple(_, _) => &["en"],
                _ => &["en", "ro"],
            }
        }

        fn has_pads(&self) -> bool {
            !matches!(self, Engine::Apple(..) | Engine::Shipped(..))
        }

        fn run(&mut self, pcm: &[i16], lang: &str, pads: Pads) -> anyhow::Result<String> {
            let options = TranscribeOptions {
                language: Some(lang.to_string()),
                leading_silence_ms: pads.lead,
                trailing_silence_ms: pads.trail,
                ..Default::default()
            };
            Ok(match self {
                Engine::Parakeet(_, m) => m.transcribe(&to_f32(pcm), &options)?.text,
                Engine::Shipped(_, e) => e.transcribe(pcm)?,
                Engine::Canary(m) => m.transcribe(&to_f32(pcm), &options)?.text,
                Engine::Apple(_, e) => e.transcribe(pcm)?,
            })
        }
    }

    fn load_engines(wanted: &[String]) -> Vec<Engine> {
        let want = |name: &str| wanted.is_empty() || wanted.iter().any(|w| w == name);
        let mut engines = Vec::new();
        if want("parakeet") {
            if let Ok(dir) = std::env::var("KEEBYE_MODEL_DIR") {
                match ParakeetModel::load(Path::new(&dir), &Quantization::Int8) {
                    Ok(m) => engines.push(Engine::Parakeet("int8".into(), m)),
                    Err(e) => eprintln!("parakeet int8 skipped: {e}"),
                }
            } else {
                eprintln!("parakeet skipped: KEEBYE_MODEL_DIR not set");
            }
            if let Ok(dir) = std::env::var("KEEBYE_MODEL_DIR_FP32") {
                match ParakeetModel::load(Path::new(&dir), &Quantization::FP32) {
                    Ok(m) => engines.push(Engine::Parakeet("fp32".into(), m)),
                    Err(e) => eprintln!("parakeet fp32 skipped: {e}"),
                }
            }
        }
        if want("shipped") || want("shipped-default") {
            if let Ok(dir) = std::env::var("KEEBYE_MODEL_DIR") {
                for (label, latin, mask) in [
                    ("all scripts", false, false),
                    ("latin: written out", true, false),
                    ("latin: masked decode", false, true),
                ] {
                    if !want("shipped") && (latin || mask) {
                        continue;
                    }
                    match ParakeetOrt::load(Path::new(&dir), Precision::Int8) {
                        Ok(mut e) => {
                            e.set_latin_only(latin);
                            e.set_latin_mask(mask);
                            engines.push(Engine::Shipped(label.into(), Box::new(e)));
                        }
                        Err(e) => eprintln!("shipped engine skipped: {e}"),
                    }
                }
            }
        }
        if want("canary") {
            match std::env::var("KEEBYE_CANARY_DIR") {
                Ok(dir) => match CanaryModel::load(Path::new(&dir), &Quantization::Int8) {
                    Ok(m) => engines.push(Engine::Canary(m)),
                    Err(e) => eprintln!("canary skipped: {e}"),
                },
                Err(_) => eprintln!("canary skipped: KEEBYE_CANARY_DIR not set"),
            }
        }
        if want("apple") {
            use keebye_lib::stt::apple_speech as apple;
            let status = apple::request_speech_authorization();
            eprintln!(
                "apple speech authorization: {}",
                apple::authorization_status_name(status)
            );
            for locale in ["en-US", "ro-RO"] {
                match apple::AppleSpeechEngine::new(Some(locale)) {
                    Ok(e) => engines.push(Engine::Apple(locale.into(), e)),
                    Err(e) => eprintln!("apple-speech {locale} skipped: {e}"),
                }
            }
        }
        engines
    }

    #[derive(Default)]
    struct TextScore {
        errors: usize,
        words: usize,
        terms_kept: usize,
    }

    impl TextScore {
        fn add(&mut self, refs: &[&str], text: &str, terms: &[String]) -> (usize, usize) {
            // Different written forms (e.g. digits) can make a different
            // reference the best one after a correction. Keep its own count.
            let (errors, words) = wer::best_errors(refs, text);
            self.errors += errors;
            self.words += words;
            let words_out = wer::normalize(text);
            for name in terms {
                let term = wer::normalize(name);
                if !term.is_empty() && words_out.windows(term.len()).any(|w| w == term) {
                    self.terms_kept += 1;
                }
            }
            (errors, words)
        }

        fn percent(&self) -> f64 {
            100.0 * self.errors as f64 / self.words.max(1) as f64
        }
    }

    #[cfg(test)]
    #[test]
    fn score_uses_whole_terms_and_each_stages_best_reference() {
        let terms = ["git".into(), "unit test".into(), "...".into()];
        let refs = ["GitHub unit test one two", "GitHub unit test 12"];
        let mut raw = TextScore::default();
        let mut clean = TextScore::default();
        raw.add(&refs, refs[0], &terms);
        clean.add(&refs, refs[1], &terms);
        assert_eq!((raw.words, clean.words), (5, 4));
        assert_eq!((raw.terms_kept, clean.terms_kept), (1, 1));
        assert_eq!(clean.percent(), 0.0);
    }

    #[derive(Default)]
    struct Score {
        raw: TextScore,
        lex: TextScore,
        clean: TextScore,
        terms: usize,
        latency_ms: Vec<f64>,
        rtf: Vec<f64>,
        failures: usize,
        clipped: usize,
    }

    fn median(v: &mut [f64]) -> f64 {
        if v.is_empty() {
            return f64::NAN;
        }
        v.sort_by(|a, b| a.partial_cmp(b).expect("no NaN"));
        v[v.len() / 2]
    }

    fn evaluate(
        engine: &mut Engine,
        cases: &[Case],
        lang: &str,
        scenario: &Scenario,
        runs: usize,
        verbose: bool,
    ) -> Score {
        let mut score = Score::default();
        let languages = Languages::new(&[lang.to_string()]);
        for (i, case) in cases.iter().filter(|c| c.lang == lang).enumerate() {
            let pcm = build(case, scenario.audio, i as u64 + 1);
            score.clipped += clipped(&pcm);
            let mut text = String::new();
            let mut times = Vec::new();
            for _ in 0..runs {
                let t = Instant::now();
                match engine.run(&pcm, lang, scenario.pads) {
                    Ok(out) => text = out,
                    Err(e) => {
                        text.clear();
                        if verbose {
                            println!("    {} error: {e}", case.id);
                        }
                    }
                }
                times.push(t.elapsed().as_secs_f64() * 1000.0);
            }
            if text.is_empty() {
                score.failures += 1;
            }
            let ms = median(&mut times);
            score.latency_ms.push(ms);
            // Real-time factor against the recording, not the trimmed buffer.
            let recorded = (scenario.audio.lead_ms + scenario.audio.trail_ms) as f64 / 1000.0
                + case.speech.len() as f64 / RATE as f64;
            score.rtf.push(ms / 1000.0 / recorded);
            let refs: Vec<&str> = case.references.iter().map(String::as_str).collect();
            let (errors, words) = score.raw.add(&refs, &text, &case.terms);
            let fixed = lexicon::apply(&text, &[], &languages, false);
            let cleaned = cleanup::cleanup(&fixed, &languages);
            score.lex.add(&refs, &fixed, &case.terms);
            score.clean.add(&refs, &cleaned, &case.terms);
            score.terms += case.terms.len();
            if verbose {
                println!("    {} [{errors}/{words}] {text}", case.id);
                if fixed != text {
                    println!("    {} lexicon: {fixed}", case.id);
                }
                if fixed != cleaned {
                    println!("    {} cleanup: {cleaned}", case.id);
                }
            }
        }
        score
    }

    pub fn main() -> anyhow::Result<()> {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let verbose = args.iter().any(|a| a == "-v");
        let reference_only = args.iter().any(|a| a == "--reference");
        let wanted: Vec<String> = args
            .iter()
            .filter(|a| !a.starts_with('-'))
            .flat_map(|a| a.split(',').map(str::to_string))
            .collect();
        let runs: usize = std::env::var("KEEBYE_EVAL_RUNS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(1)
            .max(1);

        let cases = load_cases()?;
        let mut engines = load_engines(&wanted);
        println!(
            "{} cases ({} en, {} ro), {runs} timed run(s) per case",
            cases.len(),
            cases.iter().filter(|c| c.lang == "en").count(),
            cases.iter().filter(|c| c.lang == "ro").count()
        );

        for engine in &mut engines {
            // Warm-up: first inference pays one-off allocation costs.
            let _ = engine.run(&build(&cases[0], APP_LIKE, 0), "en", DEFAULT_PADS);
            println!("\n== {} ==", engine.label());
            println!(
                "{:<46} {:>4} {:>7} {:>8} {:>7} {:>8} {:>8} {:>8} {:>9} {:>6} {:>5} {:>7}",
                "condition",
                "lang",
                "WER %",
                "terms",
                "+lex %",
                "+lex",
                "+clean %",
                "+clean",
                "median ms",
                "RTF",
                "fail",
                "clipped"
            );
            for scenario in scenarios() {
                if reference_only && !scenario.name.starts_with("reference:") {
                    continue;
                }
                let default_pads = scenario.pads.lead.is_none() && scenario.pads.trail.is_none();
                if !engine.has_pads() && !default_pads {
                    continue;
                }
                for &lang in engine.langs() {
                    let show = verbose && scenario.name.starts_with("reference");
                    if show {
                        println!("  -- {lang} transcripts --");
                    }
                    let mut s = evaluate(engine, &cases, lang, &scenario, runs, show);
                    if s.raw.words == 0 {
                        continue;
                    }
                    println!(
                        "{:<46} {:>4} {:>7.1} {:>8} {:>7.1} {:>8} {:>8.1} {:>8} {:>9.0} {:>6.3} {:>5} {:>7}",
                        scenario.name,
                        lang,
                        s.raw.percent(),
                        format!("{}/{}", s.raw.terms_kept, s.terms),
                        s.lex.percent(),
                        format!("{}/{}", s.lex.terms_kept, s.terms),
                        s.clean.percent(),
                        format!("{}/{}", s.clean.terms_kept, s.terms),
                        median(&mut s.latency_ms),
                        median(&mut s.rtf),
                        s.failures,
                        s.clipped,
                    );
                }
            }
        }
        Ok(())
    }
}
