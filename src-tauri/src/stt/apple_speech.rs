//! Apple Speech (Native) STT engine — free, on-device `SFSpeechRecognizer`.
//!
//! This is the zero-download, zero-model stability fallback for machines that
//! can't run Parakeet + LLM well. It uses Apple's Speech framework with
//! **on-device** recognition (`requiresOnDeviceRecognition = true`), available
//! since macOS 10.15, so it serves the "works on old / weak hardware" goal that
//! Parakeet's heavier ONNX pipeline can't.
//!
//! A request honours that flag only when macOS has a model for the language on
//! this Mac (`supportsOnDeviceRecognition`). Without one the audio goes to
//! Apple, and `isAvailable` is true all the same. Such a language is refused:
//! before the microphone opens ([`check_before_recording`]) and again before
//! every recognition.
//!
//! ## Route: objc2, not a Swift shim
//!
//! We bind `SFSpeechRecognizer` via the `objc2-speech` crate (plus
//! `objc2-avf-audio` for `AVAudioPCMBuffer`), consistent with the rest of this
//! codebase's native glue (pasteboard, focus, overlay all use `objc2`). The
//! `objc2-speech` bindings are complete for our needs, so no `swift-rs` C-ABI
//! shim / extra toolchain is required. `SFSpeechRecognizer` (10.15+) is chosen
//! over the macOS-26-only `SpeechAnalyzer` precisely because the wider OS
//! support is the whole point of a fallback engine.
//!
//! ## async → sync bridge
//!
//! `recognitionTask(with:resultHandler:)` is asynchronous: the result handler
//! is invoked later on the recognizer's queue (the main queue), off the calling
//! (session-worker) thread. Dictation transcribes a whole utterance
//! synchronously on key-release, so [`AppleSpeechEngine::transcribe`] must block
//! until the final result. We do that with a `std::sync::mpsc` channel: the
//! `RcBlock` result handler extracts an **owned** `String` (or error text) and
//! sends it; `transcribe` blocks on `recv_timeout` with a hard 15 s cap so it
//! can never hang the session worker. Because the block captures an owned
//! `Sender` and copies out an owned `String`, a late callback that fires *after*
//! a timeout just fails to send into a dropped receiver — no use-after-free, no
//! dangling borrow.
//!
//! ## Locale limitation (documented, not solved here)
//!
//! `SFSpeechRecognizer` is **locale-bound**: one recognizer recognizes exactly
//! ONE language (the one passed to `new`, or the system default). Unlike
//! Parakeet's automatic multilingual recognition, Native only transcribes the
//! user's system-default language well. So: **Native = best for single-language
//! + weak hardware; Parakeet = best for multilingual.** A future improvement
//! could expose a Native-locale picker in Settings; out of scope for now.
//!
//! ## Permission
//!
//! Speech recognition needs authorization (separate from the microphone grant).
//! [`request_speech_authorization`] fires the system prompt when the status is
//! still undetermined. That happens on the first press with this engine, before
//! the microphone opens, so nobody loses a spoken sentence to the prompt. Until
//! the user grants it, [`check_before_recording`] and
//! [`AppleSpeechEngine::transcribe`] return a clear, non-crashing error surfaced
//! to the UI as `session-error`.
//! The `NSSpeechRecognitionUsageDescription` key in `Info.plist` is what lets the
//! prompt appear.

use std::sync::mpsc;
use std::time::Duration;

use anyhow::{anyhow, Result};
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::AllocAnyThread;
use objc2_avf_audio::{AVAudioFormat, AVAudioPCMBuffer};
use objc2_foundation::{NSError, NSLocale, NSString};
use objc2_speech::{
    SFSpeechAudioBufferRecognitionRequest, SFSpeechRecognitionResult, SFSpeechRecognizer,
    SFSpeechRecognizerAuthorizationStatus,
};

/// Hard cap on how long [`AppleSpeechEngine::transcribe`] blocks the session
/// worker waiting for the recognition result. On-device recognition of a short
/// dictation utterance completes in well under a second; 15 s is a generous
/// backstop so a wedged daemon can never hang the worker forever.
const RECOGNITION_TIMEOUT: Duration = Duration::from_secs(15);

/// The user-facing error shown when Speech Recognition authorization is missing.
/// Names the exact System Settings path so the user can self-serve.
const PERMISSION_HINT: &str = "Speech Recognition permission needed. Turn on Keebye under \
     System Settings › Privacy & Security › Speech Recognition.";

/// Shown while macOS has the permission prompt on the screen.
const PERMISSION_ASKED: &str = "Allow speech recognition when macOS asks, then dictate again.";

/// Shown when Apple Speech could only work by sending the audio to Apple.
const NOT_ON_DEVICE: &str = "Apple Speech has no on-device model for your system language. \
     Choose another engine in Settings → Speech.";

/// Shown when the service is down although this Mac has the language.
const UNAVAILABLE: &str = "Apple Speech is unavailable right now. \
     Choose another engine in Settings → Speech.";

/// A resident, reusable on-device `SFSpeechRecognizer` bound to a single locale.
///
/// `!Send` on purpose: it holds a `Retained<SFSpeechRecognizer>` (not marked
/// `Send`). It is therefore **not** a `dyn SttEngine` (that trait is `Send`);
/// instead it is held directly by the session-worker-owned `AppStt` and only
/// ever touched from that one thread. The recognition *result handler* runs on
/// the main queue, but it only moves a `Send` `Sender`/`String` across the
/// boundary, which is sound.
pub struct AppleSpeechEngine {
    recognizer: Retained<SFSpeechRecognizer>,
}

/// The language that an engine without a locale of its own listens in: "en_US".
pub fn system_language() -> String {
    NSLocale::currentLocale().localeIdentifier().to_string()
}

impl AppleSpeechEngine {
    /// Construct an on-device recognizer for `locale` (a BCP-47 identifier such
    /// as `"en-US"`), or the **system default locale** when `None`.
    ///
    /// Fails when Speech has no recognizer for the locale (unsupported language),
    /// macOS has no model for it on this Mac, or the service is unavailable.
    pub fn new(locale: Option<&str>) -> Result<Self> {
        // Build the target NSLocale: the requested identifier, else the user's
        // current locale so Native "just works" on their installed language.
        let ns_locale: Retained<NSLocale> = match locale {
            Some(id) => {
                let ident = NSString::from_str(id);
                NSLocale::initWithLocaleIdentifier(NSLocale::alloc(), &ident)
            }
            None => NSLocale::currentLocale(),
        };

        let recognizer =
            unsafe { SFSpeechRecognizer::initWithLocale(SFSpeechRecognizer::alloc(), &ns_locale) }
                .ok_or_else(|| anyhow!(NOT_ON_DEVICE))?;

        let available = unsafe { recognizer.isAvailable() };
        let on_device = unsafe { recognizer.supportsOnDeviceRecognition() };
        if let Some(reason) = refusal(available, on_device) {
            return Err(anyhow!(reason));
        }

        Ok(AppleSpeechEngine { recognizer })
    }

    /// Stable identifier for logging / metrics (mirrors [`crate::stt::SttEngine::name`]).
    pub fn name(&self) -> &'static str {
        "apple-speech"
    }

    /// Transcribe a 16 kHz mono i16 PCM utterance into text, blocking until the
    /// final result (or an error / the [`RECOGNITION_TIMEOUT`]).
    ///
    /// Returns `Err` on: missing Speech authorization, an empty utterance, an
    /// allocation failure, a recognizer error, an empty transcript, or a
    /// timeout. The caller (the session state machine) surfaces the message as a
    /// `session-error` toast — it never crashes the worker.
    pub fn transcribe(&self, samples_16k_mono: &[i16]) -> Result<String> {
        // Gate on authorization first (also fires the prompt when undetermined).
        ensure_permitted(request_speech_authorization())?;

        if samples_16k_mono.is_empty() {
            return Err(anyhow!("Apple Speech: empty audio buffer"));
        }
        // AVAudioFrameCount is u32; a dictation utterance never approaches that.
        let frame_count: u32 = u32::try_from(samples_16k_mono.len())
            .map_err(|_| anyhow!("Apple Speech: utterance too long for one buffer"))?;

        // Float32, 16 kHz, mono, non-interleaved — exactly what the request wants
        // and the format the i16 PCM is converted into below.
        let format = unsafe {
            AVAudioFormat::initStandardFormatWithSampleRate_channels(
                AVAudioFormat::alloc(),
                16_000.0,
                1,
            )
        }
        .ok_or_else(|| anyhow!("Apple Speech: failed to build 16 kHz mono audio format"))?;

        let buffer = unsafe {
            AVAudioPCMBuffer::initWithPCMFormat_frameCapacity(
                AVAudioPCMBuffer::alloc(),
                &format,
                frame_count,
            )
        }
        .ok_or_else(|| anyhow!("Apple Speech: failed to allocate PCM buffer"))?;

        // A freshly-allocated buffer has frameLength 0; declare the real length
        // so `appendAudioPCMBuffer` sees all the frames.
        unsafe { buffer.setFrameLength(frame_count) };

        // Fill the (single) float channel with the i16 → f32 [-1, 1] conversion.
        let channels = unsafe { buffer.floatChannelData() };
        if channels.is_null() {
            return Err(anyhow!(
                "Apple Speech: PCM buffer exposed no float channel data"
            ));
        }
        // SAFETY: `channels` points to an array of per-channel pointers; channel
        // 0 is the mono channel, valid for `frame_count` f32 samples (the
        // capacity we just allocated).
        let channel0 = unsafe { (*channels).as_ptr() };
        for (i, &sample) in samples_16k_mono.iter().enumerate() {
            unsafe { *channel0.add(i) = f32::from(sample) / 32_768.0_f32 };
        }

        // macOS can remove a language while this engine is kept. The request
        // would then ignore `setRequiresOnDeviceRecognition`.
        if !unsafe { self.recognizer.supportsOnDeviceRecognition() } {
            return Err(anyhow!(NOT_ON_DEVICE));
        }

        let request = unsafe { SFSpeechAudioBufferRecognitionRequest::new() };
        unsafe {
            request.setRequiresOnDeviceRecognition(true);
            request.setShouldReportPartialResults(false);
            request.appendAudioPCMBuffer(&buffer);
            request.endAudio();
        }

        // The async→sync bridge: the result handler (invoked on the main queue)
        // sends an owned outcome; we block on the receiver below.
        let (tx, rx) = mpsc::channel::<Result<String, String>>();
        let handler = RcBlock::new(
            move |result: *mut SFSpeechRecognitionResult, error: *mut NSError| {
                if !error.is_null() {
                    // SAFETY: non-null per the guard; borrowed only for this call.
                    let err: &NSError = unsafe { &*error };
                    let msg = err.localizedDescription().to_string();
                    let _ = tx.send(Err(msg));
                    return;
                }
                if result.is_null() {
                    return;
                }
                // SAFETY: non-null per the guard; borrowed only for this call.
                let result: &SFSpeechRecognitionResult = unsafe { &*result };
                // With partial results disabled the handler still may be called
                // before `isFinal`; only the final result carries the answer.
                if !unsafe { result.isFinal() } {
                    return;
                }
                let text = unsafe { result.bestTranscription().formattedString() }.to_string();
                let _ = tx.send(Ok(text));
            },
        );

        // Hold the task alive for the whole wait; dropping it would cancel it.
        let task = unsafe {
            self.recognizer
                .recognitionTaskWithRequest_resultHandler(&request, &handler)
        };

        let outcome = rx.recv_timeout(RECOGNITION_TIMEOUT);
        // Best-effort cleanup: cancel the task so a late callback can't linger.
        // (Safe even if it already finished.)
        unsafe { task.cancel() };

        match outcome {
            Ok(Ok(text)) => {
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    Err(anyhow!("Apple Speech recognized no speech"))
                } else {
                    Ok(trimmed.to_string())
                }
            }
            Ok(Err(msg)) => Err(anyhow!("Apple Speech recognition failed: {msg}")),
            Err(mpsc::RecvTimeoutError::Timeout) => Err(anyhow!(
                "Apple Speech timed out after {}s",
                RECOGNITION_TIMEOUT.as_secs()
            )),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                Err(anyhow!("Apple Speech result channel closed unexpectedly"))
            }
        }
    }
}

/// Why a recognizer that reports this about itself cannot be used, if so.
fn refusal(available: bool, on_device: bool) -> Option<&'static str> {
    if !on_device {
        Some(NOT_ON_DEVICE)
    } else if !available {
        Some(UNAVAILABLE)
    } else {
        None
    }
}

/// Refuse a dictation that could not be recognized on this Mac, before the
/// microphone opens rather than after the user has spoken. The first press with
/// this engine is therefore also when macOS asks for the permission.
pub fn check_before_recording() -> Result<()> {
    AppleSpeechEngine::new(None)?;
    ensure_permitted(request_speech_authorization())
}

/// Wake the system service behind the recognizers, on a thread of its own.
/// The first recognizer after a launch waits 0.2 seconds or more for it, and
/// the first dictation would start recording that much later. Unlike
/// [`check_before_recording`], this never makes macOS ask for the permission.
pub fn warm_up() {
    let _ = std::thread::Builder::new()
        .name("keebye-apple-speech".into())
        .spawn(|| drop(AppleSpeechEngine::new(None)));
}

fn ensure_permitted(status: SFSpeechRecognizerAuthorizationStatus) -> Result<()> {
    match status {
        SFSpeechRecognizerAuthorizationStatus::Authorized => Ok(()),
        SFSpeechRecognizerAuthorizationStatus::NotDetermined => Err(anyhow!(PERMISSION_ASKED)),
        _ => Err(anyhow!(PERMISSION_HINT)),
    }
}

/// Return the current Speech Recognition authorization status, firing the system
/// permission prompt when it is still undetermined.
///
/// This never blocks for the user's decision (that could be an unbounded wait in
/// the middle of a dictation): on `NotDetermined` it kicks off
/// `requestAuthorization` — which shows the prompt — and returns the still-
/// undetermined status, so the caller surfaces the "grant permission" hint. The
/// *next* dictation, after the user grants it, sees `Authorized` and proceeds.
pub fn request_speech_authorization() -> SFSpeechRecognizerAuthorizationStatus {
    let status = unsafe { SFSpeechRecognizer::authorizationStatus() };
    if status == SFSpeechRecognizerAuthorizationStatus::NotDetermined {
        // Fire-and-forget: we don't need the completion status here (the prompt
        // shows regardless), so the handler is a no-op. The `'static` no-capture
        // closure is sound to outlive this call.
        let handler = RcBlock::new(|_status: SFSpeechRecognizerAuthorizationStatus| {});
        unsafe { SFSpeechRecognizer::requestAuthorization(&handler) };
    }
    status
}

/// Human-readable name for an authorization status (probe / logging).
pub fn authorization_status_name(status: SFSpeechRecognizerAuthorizationStatus) -> &'static str {
    match status {
        SFSpeechRecognizerAuthorizationStatus::NotDetermined => "not-determined",
        SFSpeechRecognizerAuthorizationStatus::Denied => "denied",
        SFSpeechRecognizerAuthorizationStatus::Restricted => "restricted",
        SFSpeechRecognizerAuthorizationStatus::Authorized => "authorized",
        _ => "unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_language_that_needs_the_network_is_refused_and_names_the_choice() {
        assert_eq!(refusal(true, true), None);
        for (available, on_device) in [(true, false), (false, false), (false, true)] {
            let reason = refusal(available, on_device).unwrap_or("allowed");
            let choice = "Choose another engine in Settings → Speech.";
            assert!(
                reason.ends_with(choice),
                "{available} {on_device}: {reason}"
            );
        }
    }

    #[test]
    fn a_press_without_the_permission_is_refused_before_anyone_speaks() {
        use SFSpeechRecognizerAuthorizationStatus as Status;
        assert!(ensure_permitted(Status::Authorized).is_ok());
        for (status, next_step) in [
            (
                Status::NotDetermined,
                "when macOS asks, then dictate again.",
            ),
            (Status::Denied, "System Settings"),
            (Status::Restricted, "System Settings"),
        ] {
            let name = authorization_status_name(status);
            let refusal = ensure_permitted(status).err();
            let reason = refusal.unwrap_or_else(|| panic!("{name}: the recording starts"));
            assert!(reason.to_string().contains(next_step), "{name}: {reason}");
        }
    }

    /// Whatever languages this Mac has. Only reads properties: no permission
    /// is asked for and nothing is recorded or recognized.
    #[test]
    fn no_engine_is_made_for_a_language_that_needs_the_network() {
        for locale in ["en-US", "en-GB", "ro-RO", "de-DE", "fr-FR", "ja-JP"] {
            if let Ok(engine) = AppleSpeechEngine::new(Some(locale)) {
                let on_device = unsafe { engine.recognizer.supportsOnDeviceRecognition() };
                assert!(on_device, "{locale} would be sent to Apple");
            }
        }
    }
}
