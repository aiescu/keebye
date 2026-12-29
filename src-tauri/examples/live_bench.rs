//! Release-time wait: one pass over the whole recording vs. looking at the
//! audio while the user is still talking.
//!
//! Drives the real `keebye_core::session::Session` with the real Parakeet
//! engine, default gain and a 16 kHz mono WAV. A virtual clock advances
//! during each real preview, including any wait for it after key release.
//! Timing ends at a mock injector, without OS paste or UI rendering. The
//! simulated release point and the worker's next timeout can land on
//! different sides of a pause on a busy machine. Always read the text too.
//!
//! Three releases are timed, because they are different cases:
//!
//! - **one pass**: looking ahead disabled, the behavior before this existed.
//! - **mid-speech**: the key comes up the instant the speaker stops.
//! - **after a pause**: the key comes up `KEEBYE_BENCH_TRAIL_MS` (default
//!   800) after the speaker stops, long enough for one last look.
//!
//! Both transcripts are printed so a difference in the text is visible, not
//! assumed away.
//!
//! The recorder also plays the part of the microphone gate
//! (`keebye_core::tail`): it reports each 20 ms of the clip to a real
//! `MicGate`, stamps the release on it, and at the stop does what the app's
//! recorder does with the gate's plan, including really waiting out the
//! tail. So the release-to-text numbers include the tail where one is kept,
//! and every case is also timed with the tail switched off, which is what
//! the tail costs. A last case releases `KEEBYE_BENCH_EARLY_MS` (default 150)
//! before the end of the last word and prints how the transcript ends with
//! and without the tail. Each figure is the median of `KEEBYE_BENCH_RUNS`
//! (default 5) dictations.
//!
//! ```bash
//! KEEBYE_MODEL_DIR="$HOME/Library/Application Support/com.keebye.app/models/parakeet-v3" \
//! KEEBYE_BENCH_WAV=/abs/path/long_16k.wav \
//!   cargo run -p keebye --release --example live_bench
//! ```

#[cfg(target_os = "macos")]
fn main() -> anyhow::Result<()> {
    use std::cell::{Cell, RefCell};
    use std::path::Path;
    use std::rc::Rc;
    use std::time::{Duration, Instant};

    use keebye_core::gain;
    use keebye_core::hotkey::Cmd;
    use keebye_core::languages::Languages;
    use keebye_core::metrics::DictationMetrics;
    use keebye_core::segment::Word;
    use keebye_core::session::{
        CapturedAudio, Injector, PillState, PipelineContext, Policy, Recorder, RuleBasedPolisher,
        Session, Stt, Ui,
    };
    use keebye_core::tail::{MicGate, Plan, TAIL_MS};
    use keebye_core::vad::rms;
    use keebye_lib::model_fetch::Precision;
    use keebye_lib::stt::parakeet_ort::ParakeetOrt;
    use keebye_lib::stt::SttEngine;

    /// Plays `audio[..have]` as the recording so far. `have` stops at the
    /// release; the audio after it is what a tail would capture.
    struct Playback {
        audio: Rc<Vec<i16>>,
        have: Rc<RefCell<usize>>,
        look_ahead: bool,
        /// The gate to consult at the stop, or `None` to close at release as
        /// the app did before it kept a tail.
        gate: Option<Rc<MicGate>>,
        /// How long the stop waited for the tail, in ms.
        waited: Rc<Cell<u64>>,
        busy_ms: Rc<Cell<f64>>,
    }
    impl Recorder for Playback {
        fn start(&mut self) -> anyhow::Result<()> {
            if let Some(gate) = &self.gate {
                gate.open();
            }
            Ok(())
        }
        fn stop_and_take(&mut self) -> CapturedAudio {
            let mut have = *self.have.borrow();
            if let Some(gate) = &self.gate {
                // The gate uses the release clock. Time spent finishing a
                // preview already counts toward the maximum captured tail.
                match gate.plan((have / 16) as u64 + self.busy_ms.get() as u64) {
                    Plan::After(ms) => {
                        std::thread::sleep(Duration::from_millis(ms));
                        have = (have + TAIL_MS as usize * 16).min(self.audio.len());
                        self.waited.set(ms);
                    }
                    plan => have = plan.keep(have),
                }
                gate.close();
            }
            CapturedAudio {
                samples: self.audio[..have].to_vec(),
                complete: true,
                start: keebye_core::session::Start::Whole,
                history_enabled_at_start: false,
                open_ms: (have / 16) as u64,
                chorded: false,
            }
        }
        fn peek(&mut self, from: usize) -> Option<Vec<i16>> {
            self.look_ahead
                .then(|| self.audio[from..*self.have.borrow()].to_vec())
        }
    }

    struct Engine(Rc<RefCell<ParakeetOrt>>, Rc<RefCell<(usize, f64)>>);
    impl Stt for Engine {
        fn transcribe(&mut self, samples: &[i16]) -> anyhow::Result<String> {
            self.0.borrow_mut().transcribe(&gain::normalize(samples))
        }
        fn transcribe_words(&mut self, samples: &[i16]) -> anyhow::Result<Option<Vec<Word>>> {
            let t = Instant::now();
            let words = self
                .0
                .borrow_mut()
                .transcribe_words(&gain::normalize(samples));
            let mut looks = self.1.borrow_mut();
            looks.0 += 1;
            looks.1 = looks.1.max(t.elapsed().as_secs_f64() * 1000.0);
            words
        }
    }

    struct Out(Rc<RefCell<String>>);
    impl Injector for Out {
        fn inject(&mut self, text: &str, _: Option<DictationMetrics>, _: bool) {
            *self.0.borrow_mut() = text.to_string();
        }
    }
    struct Quiet;
    impl Ui for Quiet {
        fn set_state(&mut self, _: PillState) {}
        fn error(&mut self, msg: &str) {
            eprintln!("error: {msg}");
        }
    }
    struct Plain;
    impl Policy for Plain {
        fn context(&mut self) -> PipelineContext {
            PipelineContext {
                enhancement_enabled: false,
                dictionary: Vec::new(),
                voice_snippets: Vec::new(),
                terminal: None,
                command_target: None,
                names: Vec::new(),
                languages: Languages::default(),
            }
        }
    }

    let model_dir = std::env::var("KEEBYE_MODEL_DIR")
        .expect("set KEEBYE_MODEL_DIR (absolute) to the int8 Parakeet model directory");
    let wav = std::env::var("KEEBYE_BENCH_WAV").unwrap_or_else(|_| {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/harvard_16k.wav")
            .display()
            .to_string()
    });
    let env_ms = |name: &str, default: usize| -> usize {
        std::env::var(name)
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(default)
    };
    let trail_ms = env_ms("KEEBYE_BENCH_TRAIL_MS", 800);
    let early_ms = env_ms("KEEBYE_BENCH_EARLY_MS", 150);
    let mut reader = hound::WavReader::open(&wav)?;
    let spec = reader.spec();
    anyhow::ensure!(
        spec.sample_rate == 16_000 && spec.channels == 1,
        "need 16 kHz mono"
    );
    let speech: Vec<i16> = reader.samples::<i16>().collect::<Result<_, _>>()?;
    println!("clip: {wav} ({:.1}s)", speech.len() as f64 / 16_000.0);

    // Faint room noise, not digital silence: what the microphone hears when
    // nobody is talking.
    let room = |ms: usize| (0..16 * ms).map(|n| if n % 2 == 0 { 12 } else { -12 });
    // What follows a release in each case, so a tail has something to capture.
    const AFTER_MS: usize = 400;

    // Where the last word ends: the last 20 ms frame at a tenth of the
    // clip's loud frames or more.
    let frames: Vec<f32> = speech.chunks(320).map(rms).collect();
    let loud = {
        let mut sorted = frames.clone();
        sorted.sort_by(|a, b| a.total_cmp(b));
        sorted[sorted.len() * 95 / 100]
    };
    let speech_end = frames
        .iter()
        .rposition(|&l| l >= loud * 0.1)
        .map_or(speech.len(), |f| ((f + 1) * 320).min(speech.len()));

    // Case 1: the key comes up the instant the speaker stops.
    let mut mid = speech[..speech_end].to_vec();
    mid.extend(room(AFTER_MS));
    let mid_release = speech_end;
    // Case 2: the key is held a little longer.
    let mut trailed = speech[..speech_end].to_vec();
    trailed.extend(room(trail_ms + AFTER_MS));
    let trailed_release = speech_end + 16 * trail_ms;
    // Case 3: the key comes up before the last word is over.
    let early_release = speech_end.saturating_sub(16 * early_ms);

    let engine = Rc::new(RefCell::new(ParakeetOrt::load(
        Path::new(&model_dir),
        Precision::Int8,
    )?));
    let _ = engine
        .borrow_mut()
        .transcribe(&speech[..speech.len().min(32_000)])?; // warm-up

    struct Run {
        /// Release to text, in ms.
        ms: f64,
        text: String,
        looks: usize,
        slowest_look_ms: f64,
        /// How much of `ms` was the stop waiting for the tail.
        tail_ms: u64,
        busy_ms: f64,
    }

    // One dictation: `audio` is recorded up to `release` (in samples), where
    // the key comes up; what follows is only heard if a tail is kept.
    let dictate = |audio: &Vec<i16>, release: usize, look_ahead: bool, tail: bool| -> Run {
        let have = Rc::new(RefCell::new(0usize));
        let text = Rc::new(RefCell::new(String::new()));
        let looks = Rc::new(RefCell::new((0usize, 0.0f64)));
        let gate = Rc::new(MicGate::new());
        let waited = Rc::new(Cell::new(0));
        let busy = Rc::new(Cell::new(0.0));
        let mut session = Session::new(
            Playback {
                audio: Rc::new(audio.clone()),
                have: Rc::clone(&have),
                look_ahead,
                gate: tail.then(|| Rc::clone(&gate)),
                waited: Rc::clone(&waited),
                busy_ms: Rc::clone(&busy),
            },
            Engine(Rc::clone(&engine), Rc::clone(&looks)),
            Out(Rc::clone(&text)),
            Quiet,
            Plain,
            RuleBasedPolisher,
        );
        session.handle(Cmd::StartRecording);
        let mut heard = 0;
        let busy_ms = playback_clock(
            release,
            |next| {
                // The capture reports every chunk to the gate as it arrives.
                while heard + 320 <= next {
                    gate.heard(((heard + 320) / 16) as u64, rms(&audio[heard..heard + 320]));
                    heard += 320;
                }
                *have.borrow_mut() = next;
            },
            || {
                let start = Instant::now();
                session.tick();
                start.elapsed()
            },
        );
        busy.set(busy_ms);
        gate.release((release / 16) as u64);
        let t = Instant::now();
        session.handle(Cmd::StopAndInsert);
        let ms = busy_ms + t.elapsed().as_secs_f64() * 1000.0;
        let (count, slowest) = *looks.borrow();
        let text = text.borrow().clone();
        Run {
            ms,
            text,
            looks: count,
            slowest_look_ms: slowest,
            tail_ms: waited.get(),
            busy_ms,
        }
    };

    // The median of this many dictations is reported. `KEEBYE_BENCH_RUNS=1`
    // is enough to compare transcripts on a busy machine.
    let runs = env_ms("KEEBYE_BENCH_RUNS", 5).max(1);
    let timed = |audio: &Vec<i16>, release: usize, look_ahead: bool, tail: bool| {
        let mut all: Vec<Run> = (0..runs)
            .map(|_| dictate(audio, release, look_ahead, tail))
            .collect();
        all.sort_by(|a, b| a.ms.total_cmp(&b.ms));
        all.swap_remove(runs / 2)
    };
    let same = |a: &str, b: &str| if a == b { "yes" } else { "NO" };

    let case = |title: &str, audio: &Vec<i16>, release: usize| -> (Run, Run) {
        let one = timed(audio, release, false, true);
        let ahead = timed(audio, release, true, true);
        let one_cut = timed(audio, release, false, false);
        let ahead_cut = timed(audio, release, true, false);
        println!("\n{title}");
        println!(
            "  one pass    : {:.0} ms  (of which tail {} ms; {:.0} ms with no tail)",
            one.ms, one.tail_ms, one_cut.ms
        );
        println!(
            "  look ahead  : {:.0} ms  (of which tail {} ms, busy {:.0} ms; {:.0} ms with no tail; {} looks while recording, slowest {:.0} ms)",
            ahead.ms, ahead.tail_ms, ahead.busy_ms, ahead_cut.ms, ahead.looks, ahead.slowest_look_ms
        );
        println!("  same text   : {}", same(&one.text, &ahead.text));
        println!(
            "  tail changed the text: {}",
            if ahead.text == ahead_cut.text {
                "no"
            } else {
                "YES"
            }
        );
        (one, ahead)
    };

    let (one, mid_run) = case("release the instant speech stops", &mid, mid_release);
    let (_, trail_run) = case(
        &format!("release {trail_ms} ms after speech stops"),
        &trailed,
        trailed_release,
    );

    // The case the tail exists for.
    let ending = |text: &str| {
        let words: Vec<&str> = text.split_whitespace().collect();
        words[words.len().saturating_sub(6)..].join(" ")
    };
    let cut = timed(&mid, early_release, true, false);
    let kept = timed(&mid, early_release, true, true);
    let kept_one = timed(&mid, early_release, false, true);
    println!("\nrelease {early_ms} ms before the last word ends");
    println!(
        "  no tail     : {:.0} ms   ...{}",
        cut.ms,
        ending(&cut.text)
    );
    println!(
        "  with tail   : {:.0} ms   ...{}   (of which tail {} ms)",
        kept.ms,
        ending(&kept.text),
        kept.tail_ms
    );
    println!("  whole clip  :          ...{}", ending(&one.text));
    println!(
        "  same text   : {}  (one pass vs look ahead, both with the tail)",
        same(&kept_one.text, &kept.text)
    );

    println!(
        "\n[one pass]\n{}\n\n[look ahead, mid-speech]\n{}\n\n[look ahead, after a pause]\n{}",
        one.text, mid_run.text, trail_run.text
    );
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("live_bench is macOS-only");
}

/// Replay a single worker without sleeping through the recording. The 250 ms
/// receive timeout begins again after each tick finishes. The microphone
/// keeps capturing during inference. A stop already queued wins over a tick.
/// Returns the time in milliseconds that release spent behind an active tick.
#[cfg(any(target_os = "macos", test))]
fn playback_clock(
    release: usize,
    mut capture: impl FnMut(usize),
    mut tick: impl FnMut() -> std::time::Duration,
) -> f64 {
    let mut free = 0;
    while free + 4_000 < release {
        let start = free + 4_000;
        capture(start);
        free = start + (tick().as_secs_f64() * 16_000.0).round() as usize;
    }
    capture(release);
    free.saturating_sub(release) as f64 / 16.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn release_is_not_an_extra_preview_tick() {
        for release in [1, 3999, 4000, 4001, 8000] {
            let mut looks = 0;
            let mut cursor = 0;
            let wait = playback_clock(
                release,
                |n| cursor = n,
                || {
                    looks += 1;
                    Duration::ZERO
                },
            );
            assert_eq!(cursor, release);
            assert_eq!(looks, (release - 1) / 4000);
            assert_eq!(wait, 0.0);
        }
    }

    #[test]
    fn busy_worker_skips_timeouts_and_delays_stop() {
        let mut captured = Vec::new();
        // Previews start at 250 and 900 ms. Stop arrives at 1 s, with
        // another 300 ms of work left on the second preview.
        let wait = playback_clock(16_000, |n| captured.push(n), || Duration::from_millis(400));
        assert_eq!(captured, [4_000, 14_400, 16_000]);
        assert_eq!(wait, 300.0);
    }
}
