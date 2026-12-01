//! Probe: exercise the Apple Speech (Native) on-device STT engine end to end.
//!
//! It reports the current Speech Recognition authorization status, constructs an
//! [`AppleSpeechEngine`] for the **system default locale**, and transcribes the
//! bundled 16 kHz mono fixture (`tests/fixtures/harvard_16k.wav`, "the quick
//! brown fox…"), printing the transcript. This is the evidence that the objc2
//! `SFSpeechRecognizer` machinery + the async→sync bridge are wired correctly.
//!
//! ```bash
//! cargo run -p keebye --example apple_speech_probe
//! ```
//!
//! ## Why the run-loop pump
//!
//! `SFSpeechRecognizer`'s result handler is dispatched on the recognizer's queue
//! (the main queue), so it only fires while the main thread's run loop is
//! pumping. In the real app the Tauri event loop pumps it and the session worker
//! (a background thread) blocks on the channel. This probe reproduces that shape:
//! a worker thread constructs the engine and calls the blocking `transcribe`,
//! while `main` pumps the run loop until the result lands (or an overall
//! timeout). If authorization is `notDetermined`/`denied`, `transcribe` returns
//! the permission hint quickly (no recognition runs) — that's reported, not a
//! crash: the machinery is what's being verified.

#[cfg(target_os = "macos")]
fn main() {
    use std::path::Path;
    use std::sync::mpsc;
    use std::thread;
    use std::time::{Duration, Instant};

    use core_foundation_sys::runloop::{kCFRunLoopDefaultMode, CFRunLoopRunInMode};
    use keebye_lib::stt::apple_speech::{authorization_status_name, AppleSpeechEngine};
    use objc2_speech::SFSpeechRecognizer;

    // Report the current authorization status up front.
    let status = unsafe { SFSpeechRecognizer::authorizationStatus() };
    println!(
        "Speech Recognition authorization: {}",
        authorization_status_name(status)
    );

    // Read the 16 kHz mono fixture (Send: crosses into the worker thread).
    let wav_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/harvard_16k.wav");
    let mut reader = match hound::WavReader::open(&wav_path) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("failed to open fixture {}: {e}", wav_path.display());
            std::process::exit(1);
        }
    };
    let spec = reader.spec();
    assert_eq!(spec.sample_rate, 16_000, "fixture must be 16 kHz");
    assert_eq!(spec.channels, 1, "fixture must be mono");
    let samples: Vec<i16> = match reader.samples::<i16>().collect::<Result<_, _>>() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("failed to read fixture samples: {e}");
            std::process::exit(1);
        }
    };
    println!(
        "fixture: {} samples ({:.2}s)",
        samples.len(),
        samples.len() as f64 / 16_000.0
    );

    // Worker thread: construct the (!Send) engine here and run the blocking
    // transcribe. The result handler fires on the main queue, drained by the
    // run-loop pump in `main` below.
    let (tx, rx) = mpsc::channel::<anyhow::Result<String>>();
    thread::spawn(move || {
        let result = (|| -> anyhow::Result<String> {
            let engine = AppleSpeechEngine::new(None)?;
            println!("engine constructed: {} (isAvailable=true)", engine.name());
            engine.transcribe(&samples)
        })();
        let _ = tx.send(result);
    });

    // Pump the main run loop until the worker reports a result (or we give up).
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        match rx.try_recv() {
            Ok(Ok(text)) => {
                println!("\nTRANSCRIPT: {text}");
                break;
            }
            Ok(Err(e)) => {
                println!("\nTRANSCRIBE ERROR (engine machinery OK, see message): {e:#}");
                break;
            }
            Err(mpsc::TryRecvError::Disconnected) => {
                println!("\nworker thread exited without a result");
                break;
            }
            Err(mpsc::TryRecvError::Empty) => {}
        }
        if Instant::now() >= deadline {
            println!("\nprobe timed out waiting for the worker (20s)");
            break;
        }
        // Drain the main dispatch queue for up to 100 ms so a main-queue result
        // handler can fire. `returnAfterSourceHandled = false` (0) runs the full
        // interval regardless of activity.
        unsafe { CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.1, 0) };
    }
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("apple_speech_probe is macOS-only (SFSpeechRecognizer)");
}
