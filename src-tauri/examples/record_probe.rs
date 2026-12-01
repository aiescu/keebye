//! Records ~3 s from the default mic through the capture pipeline and writes a
//! 16 kHz mono WAV so a human can verify resample correctness by ear.
//!
//! Usage: `cargo run -p keebye --example record_probe`
//!
//! Prints the captured sample count and a few level-meter readings, then writes
//! `/tmp/keebye_probe.wav`. Listen with `afplay /tmp/keebye_probe.wav` — speech
//! must sound natural (NOT chipmunked/fast = rate too high, NOT slow = too low).
//! Mic permission may be required; if capture fails on permission the probe
//! reports it and exits. INTELLIGIBILITY and real hot-swap are DEFERRED to a human.

#[cfg(target_os = "macos")]
fn main() -> anyhow::Result<()> {
    use std::sync::mpsc;
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::Duration;

    use keebye_core::ring::RingBuffer;
    use keebye_core::tail::MicGate;
    use keebye_lib::audio::start_capture;

    println!("== keebye record_probe ==");

    let ring = Arc::new(Mutex::new(RingBuffer::with_default_capacity()));
    let (level_tx, level_rx) = mpsc::channel::<f32>();
    // Warm mic gate: record immediately for the probe's ~3 s window.
    let gate = Arc::new(MicGate::new());
    gate.open();

    let handle = match start_capture(Arc::clone(&ring), level_tx, Arc::clone(&gate)) {
        Ok(h) => h,
        Err(e) => {
            eprintln!("capture failed to start (mic permission?): {e:#}");
            return Err(e);
        }
    };

    // Collect level readings on a side thread while we capture.
    let level_thread = thread::spawn(move || {
        let mut levels = Vec::new();
        while let Ok(level) = level_rx.recv() {
            levels.push(level);
        }
        levels
    });

    // What a recording's start pays to make sure the stream is on the
    // current default microphone (see `audio::CaptureHandle::ensure_current`).
    for _ in 0..3 {
        let asked = std::time::Instant::now();
        let confirmed = handle.ensure_current(Duration::from_secs(1));
        println!(
            "device check: {:.1} ms ({confirmed:?})",
            asked.elapsed().as_secs_f64() * 1000.0
        );
    }

    println!("capturing ~3 s...");
    thread::sleep(Duration::from_secs(3));
    handle.stop();

    // Dropping the level sender happened inside start_capture's pipeline; the
    // level thread ends once all senders are gone (stream torn down by stop()).
    let levels = level_thread.join().expect("level thread");

    let samples = ring.lock().expect("ring lock").drain_all();
    println!(
        "captured {} samples (~{:.2}s @ 16 kHz)",
        samples.len(),
        samples.len() as f64 / 16_000.0
    );

    if levels.is_empty() {
        println!("levels: (none — silence or no callbacks)");
    } else {
        let preview: Vec<String> = levels.iter().take(8).map(|l| format!("{l:.3}")).collect();
        let max = levels.iter().cloned().fold(0.0f32, f32::max);
        println!(
            "levels: {} readings, first={:?}, max={:.3}",
            levels.len(),
            preview,
            max
        );
    }

    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 16_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let path = "/tmp/keebye_probe.wav";
    let mut writer = hound::WavWriter::create(path, spec)?;
    for &s in &samples {
        writer.write_sample(s)?;
    }
    writer.finalize()?;
    println!(
        "wrote {path} ({} samples). Listen: afplay {path}",
        samples.len()
    );

    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("record_probe is macOS-only");
}
