//! Microphone capture → 16 kHz mono `i16` ring buffer, with a level meter and
//! device hot-swap handling.
//!
//! macOS mics only offer their native rate (typically 44.1/48 kHz) and cpal will
//! **not** resample, so we resample to 16 kHz ourselves with [`rubato`]. The
//! resampled `i16` samples are pushed into the shared [`RingBuffer`]; a throttled
//! (~10 Hz) RMS level is emitted on `level_tx` to drive a UI meter.
//!
//! ## Thread & `!Send` ownership
//!
//! A cpal [`Stream`] is `!Send` on macOS, so it must be built, owned, and dropped
//! on a single thread. We therefore spawn one dedicated **audio thread** that owns
//! the stream for its whole lifetime. [`start_capture`] never moves a stream across
//! threads: it hands the shared `ring`/`level_tx` to that thread, which builds the
//! stream locally and reports the first build's success/failure back over a oneshot
//! channel. The recording worker includes this first build in the same deadline
//! as the device check. [`CaptureHandle`] never owns the stream.
//!
//! ## The gate
//!
//! The stream runs all the time; [`MicGate`] says which of it is a recording.
//! The session worker opens it, the hotkey tap marks the key coming up, and
//! this module's callback asks it about every chunk and reports each chunk's
//! loudness to it. After a release the gate keeps accepting for a short tail
//! and then refuses by itself (see `keebye_core::tail`), so the callback
//! needs no timer of its own: it only supplies the time, from [`clock_ms`].
//!
//! ## Hot-swap
//!
//! cpal exposes no device-change notification, so the audio thread watches
//! for a change itself and rebuilds the stream when it sees one:
//!
//! 1. the stream's `error_callback` sets a rebuild flag (fires on disconnect,
//!    but not for the default input on macOS), acted on within 100 ms;
//! 2. on macOS, the system's default input device id and that device's
//!    sample rate are read every 100 ms ([`QuickId`]: two CoreAudio property
//!    reads, tens of microseconds). Two devices with the same name have
//!    different ids, and a device switched to another rate keeps its id but
//!    not its rate, so both are seen. So is an only microphone that was
//!    unplugged: there is no id any more;
//! 3. the default device's whole [`Signature`] (also its name, channel count
//!    and sample format, through cpal) is compared with the one the stream
//!    was built on: every second where there is no quick id, every five
//!    seconds where there is, because asking cpal costs tens of
//!    milliseconds;
//! 4. when a recording starts, [`CaptureHandle::ensure_current`] has the
//!    thread run the quick check at once and waits for it, so a recording
//!    that begins inside the 100 ms window is not made on a device that is
//!    no longer the default. The pre-roll keeps rolling meanwhile; the gate
//!    opens after the check. If there is no stream at that moment (a
//!    rebuild failed, say because the microphone was unplugged) the check
//!    tries to build one, and answers [`StreamCheck::NoStream`] if it still
//!    cannot: the recording is then refused with [`NO_MICROPHONE`] instead
//!    of starting over a capture that delivers nothing. A late reply also
//!    stops this take.
//!
//! ## A start that has to wait
//!
//! A running stream confirms a start at once. A device that is still being
//! opened (the first dictation, one after an idle spell, a headset that just
//! connected) gets up to [`OPEN_PATIENCE`]. The driver's open, the device
//! check and the stream's first sound share that time, so the gate opens and
//! the pill says "Listening" only when sound is coming in. A wait longer than
//! [`CONNECTING_AFTER`] is explained in the pill. A gesture that ends first
//! ends the wait too ([`StreamCheck::Ended`]), and the device stays open for
//! the next one.
//!
//! What was said during the wait is lost. The start of a recording that then
//! begins in the middle of speech is in doubt (`CapturedAudio::check_start`),
//! so an answer to an agent waits for the user's approval.
//!
//! What is still not handled, on purpose rather than by a risky rewrite:
//!
//! - There is no CoreAudio property listener. A swap *during* a recording is
//!   seen up to 100 ms late on macOS. Until then audio comes from the old
//!   device, or from nowhere if it is gone.
//! - A rebuild takes as long as opening the new device takes, and nothing is
//!   captured meanwhile. The loss is counted, so the recording in flight is
//!   marked incomplete; it is not hidden. A rebuilt stream starts with an
//!   empty pre-roll, so the first word right after a swap can be clipped.
//! - Between two devices macOS can have no default input for a moment. A
//!   rebuild waits 250 ms for the next one. If it takes longer, a recording
//!   in flight tries again every second, and a new one is refused.
//! - Off macOS there is no quick id. A change is seen up to a second late,
//!   a recording's start checks nothing, and two devices with the same name
//!   and the same format are still indistinguishable.
//! - A change of channel count or sample format alone, with the same device
//!   and rate, waits for the slow comparison (up to five seconds on macOS).
//! - There is no choosing a microphone in the app: capture always follows
//!   the system default.
//!
//! ## Letting the microphone go when idle
//!
//! With the `mic_idle_release` setting on (the default), the audio thread
//! drops the stream after five minutes without a recording, so macOS stops
//! showing the microphone as in use (`keebye_core::mic_idle` decides). The
//! next recording's [`CaptureHandle::ensure_current`] builds it again before
//! the gate opens; that recording has no pre-roll, and does not include what
//! was said while the device was opening. Turning the setting off
//! reopens a released stream at once. The setting is read live from
//! [`set_idle_release`]. A release or a reopen is not a loss event.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, SampleFormat, Stream};

/// The default device's human-readable name, if resolvable.
///
/// cpal 0.18 exposes the name via `Device::description()` rather than a `name()`
/// method. One part of the [`Signature`] compared by the hot-swap poll.
fn device_name(device: &Device) -> Option<String> {
    device.description().ok().map(|d| d.name().to_string())
}

/// The microphone the system has selected, by the name it goes by there.
pub(crate) fn default_input_name() -> Option<String> {
    device_name(&cpal::default_host().default_input_device()?)
}

/// What the system itself says the default input is: cheap to read, and
/// enough to tell one device from another of the same name, and one sample
/// rate from another on the same device. macOS only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct QuickId {
    device: u32,
    /// The device's nominal sample rate in Hz; 0 if it would not say.
    rate: u32,
}

/// What identifies the input a stream was built on. When the default input
/// no longer matches it, the stream is rebuilt.
#[derive(Debug, Clone, PartialEq)]
struct Signature {
    quick: Option<QuickId>,
    name: Option<String>,
    sample_rate: usize,
    channels: usize,
    format: SampleFormat,
}

/// The signature of `device` as the default input, with the configuration a
/// stream on it would use.
fn signature_of(device: &Device, config: &cpal::SupportedStreamConfig) -> Signature {
    Signature {
        quick: quick_id(),
        name: device_name(device),
        sample_rate: config.sample_rate() as usize,
        channels: config.channels() as usize,
        format: config.sample_format(),
    }
}

/// The signature of the current default input, or `None` when there is no
/// default input or it cannot be asked for its configuration.
fn default_signature(host: &cpal::Host) -> Option<Signature> {
    let device = host.default_input_device()?;
    let config = device.default_input_config().ok()?;
    Some(signature_of(&device, &config))
}

/// Whether the stream has to be rebuilt, given the signature it was `built`
/// on (`None`: there is no stream) and the default input `now`.
///
/// No default input at all is not a reason: there is nothing to build on,
/// and the stream that exists is left alone until it reports an error, or
/// on macOS until the quick check misses its device.
fn needs_rebuild(built: Option<&Signature>, now: Option<&Signature>, stream_error: bool) -> bool {
    if stream_error {
        return true;
    }
    match (built, now) {
        (None, _) => true,
        (Some(_), None) => false,
        (Some(built), Some(now)) => built != now,
    }
}

/// The cheap check between full ones: the stream was built on a known device
/// that is not the system's default input any more. Having none counts too:
/// unplugging a Mac's only microphone silences the stream without an error.
fn quick_changed(built: Option<&Signature>, now: Option<QuickId>) -> bool {
    built
        .and_then(|b| b.quick)
        .is_some_and(|built| now != Some(built))
}

/// Whether the cheap check has to rebuild. As [`quick_changed`], and also
/// when a recording is `starting` with no stream at all: it must not wait
/// for the next full comparison to find that out.
fn quick_needs_rebuild(
    built: Option<&Signature>,
    now: Option<QuickId>,
    stream_error: bool,
    starting: bool,
) -> bool {
    stream_error || (starting && built.is_none()) || quick_changed(built, now)
}

/// What a recording's start learned from [`CaptureHandle::ensure_current`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamCheck {
    /// A stream is running on the current default input.
    Live,
    /// There is no stream, and building one just failed.
    NoStream,
    /// Timed out waiting for the device. It may still be rebuilding.
    Late,
    /// The gesture ended while the device was opening. Nothing to report.
    Ended,
}

impl StreamCheck {
    /// A rebuild can begin before the loss counter is sampled. Only a
    /// confirmed stream can capture the whole instruction after we open.
    pub(crate) fn require_live(self) -> Result<()> {
        match self {
            Self::Live => Ok(()),
            Self::NoStream => Err(anyhow!(NO_MICROPHONE)),
            Self::Late | Self::Ended => Err(anyhow!(
                "The microphone is still connecting. Wait a moment and try again."
            )),
        }
    }

    /// From what the audio thread answered (`Some(live)`), or its silence.
    fn of(answer: Option<bool>) -> StreamCheck {
        match answer {
            Some(true) => StreamCheck::Live,
            Some(false) => StreamCheck::NoStream,
            None => StreamCheck::Late,
        }
    }
}

/// Why a recording did not start when there is no stream to record from.
pub const NO_MICROPHONE: &str = no_microphone(cfg!(windows));

const fn no_microphone(windows: bool) -> &'static str {
    if windows {
        "No microphone to record from. Check that one is connected and selected in Windows Settings."
    } else {
        "No microphone to record from. Check that one is connected and selected in System Settings."
    }
}

/// How long between full comparisons: [`DEVICE_POLL`] where only they can
/// see a change, [`SLOW_POLL`] where the quick check already sees most.
fn full_check_interval(built: Option<&Signature>) -> Duration {
    match built.and_then(|b| b.quick) {
        Some(_) => SLOW_POLL,
        None => DEVICE_POLL,
    }
}

/// One fixed-size CoreAudio property of `object`, or `None` if the system
/// refuses or answers with another size.
#[cfg(target_os = "macos")]
fn audio_property<T: Copy + Default>(object: u32, selector: &[u8; 4]) -> Option<T> {
    #[repr(C)]
    struct Address {
        selector: u32,
        scope: u32,
        element: u32,
    }
    #[link(name = "CoreAudio", kind = "framework")]
    extern "C" {
        fn AudioObjectGetPropertyData(
            object: u32,
            address: *const Address,
            qualifier_size: u32,
            qualifier: *const std::ffi::c_void,
            size: *mut u32,
            data: *mut std::ffi::c_void,
        ) -> i32;
    }
    // kAudioObjectPropertyScopeGlobal, kAudioObjectPropertyElementMain.
    let address = Address {
        selector: u32::from_be_bytes(*selector),
        scope: u32::from_be_bytes(*b"glob"),
        element: 0,
    };
    let wanted = std::mem::size_of::<T>() as u32;
    let mut size = wanted;
    let mut value = T::default();
    // SAFETY: a property read into a value we own, `size` telling the system
    // how many bytes it may write; `T` is plain data. Nothing is retained.
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            &address,
            0,
            std::ptr::null(),
            &mut size,
            (&mut value as *mut T).cast(),
        )
    };
    (status == 0 && size == wanted).then_some(value)
}

/// The system's default input device and its sample rate.
#[cfg(target_os = "macos")]
fn quick_id() -> Option<QuickId> {
    // <CoreAudio/AudioHardware.h>: kAudioObjectSystemObject is 1,
    // kAudioHardwarePropertyDefaultInputDevice is 'dIn ' (an AudioDeviceID,
    // a u32, where 0 means none), kAudioDevicePropertyNominalSampleRate is
    // 'nsrt' (a Float64).
    let device = audio_property::<u32>(1, b"dIn ").filter(|&id| id != 0)?;
    let rate = audio_property::<f64>(device, b"nsrt").map_or(0, |hz| hz.round() as u32);
    Some(QuickId { device, rate })
}

#[cfg(not(target_os = "macos"))]
fn quick_id() -> Option<QuickId> {
    None
}

/// Whether there is a default input, now or within [`INPUT_GAP`].
#[cfg(any(target_os = "macos", test))]
fn has_input(mut now: impl FnMut() -> Option<QuickId>) -> bool {
    let until = Instant::now() + INPUT_GAP;
    loop {
        if now().is_some() {
            return true;
        }
        if Instant::now() >= until {
            return false;
        }
        thread::sleep(OPEN_SLICE);
    }
}
use rubato::{FftFixedIn, Resampler};

use keebye_core::mic_idle::{warmth, Warmth};
use keebye_core::ring::RingBuffer;
use keebye_core::tail::MicGate;
use keebye_core::vad::rms;

/// Whether an idle stream is released (`mic_idle_release`). Read by the
/// audio thread every slice, so a settings change applies without a restart.
static IDLE_RELEASE: AtomicBool = AtomicBool::new(true);

/// Set whether the microphone is released after five idle minutes.
pub fn set_idle_release(on: bool) {
    IDLE_RELEASE.store(on, Ordering::SeqCst);
}

/// Milliseconds on the one clock the [`MicGate`] is driven by. The hotkey
/// tap stamps a release with it and the capture callback every chunk, so
/// both must read the same clock.
pub fn clock_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// Target sample rate of the ring buffer / STT pipeline.
const TARGET_RATE: usize = 16_000;
/// Fixed input chunk (frames) fed to `FftFixedIn`. Small enough to keep latency
/// low, large enough to amortize FFT overhead across cpal callbacks.
const CHUNK_IN: usize = 1024;
/// Level-meter cadence: emit at most one RMS reading per this interval (~10 Hz).
const LEVEL_INTERVAL: Duration = Duration::from_millis(100);
/// How often the hot-swap watcher compares the default input device's full
/// signature with the one the stream was built on, where that is the only
/// way to see a change.
const DEVICE_POLL: Duration = Duration::from_secs(1);
/// The same, where the quick check runs every slice and the full comparison
/// is only for what the quick one cannot see.
const SLOW_POLL: Duration = Duration::from_secs(5);
/// How often the watcher wakes for the cheap checks: the stream's error flag,
/// the quick id, and whether it has been told to stop.
const WATCH_SLICE: Duration = Duration::from_millis(100);
/// How long a recording's start waits for its microphone. A running stream
/// answers in well under a millisecond. Opening a device can take a second
/// or two, most of all a Bluetooth headset.
pub(crate) const OPEN_PATIENCE: Duration = Duration::from_secs(3);
/// A start that waits longer than this says that it is connecting.
const CONNECTING_AFTER: Duration = Duration::from_millis(300);
/// How often a waiting start looks whether its gesture has ended.
const OPEN_SLICE: Duration = Duration::from_millis(20);
/// How long opening a stream waits for a default input. While a Mac changes
/// from one device to another there can be none for a moment. Without any
/// microphone the user is told so before [`CONNECTING_AFTER`].
#[cfg(any(target_os = "macos", test))]
const INPUT_GAP: Duration = Duration::from_millis(250);
/// Rolling pre-roll retained ahead of a keypress. Because the mic is kept warm
/// (the stream runs continuously), the audio from just *before* the user presses
/// the hotkey is flushed into the utterance on record-start, so the first word is
/// never clipped by mic cold-start latency.
///
/// 500 ms. The length lives in the core because the session also needs it,
/// to tell an accidental tap from a real recording.
const PREROLL_SAMPLES: usize = keebye_core::session::PREROLL_SAMPLES;
/// The most recorded audio kept back while the session is reading the ring:
/// a pre-roll and half a second. A look at the ring takes microseconds.
const WAITING_SAMPLES: usize = PREROLL_SAMPLES + TARGET_RATE / 2;

/// Live capture session. Dropping or calling [`CaptureHandle::stop`] tears the
/// audio thread (and its stream) down cleanly.
pub struct CaptureHandle {
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
    /// Asks the audio thread for the quick device check now; it answers on
    /// the sender it is handed once the check (and any rebuild) is done,
    /// with whether a stream is running.
    check: Option<Sender<Sender<bool>>>,
}

impl CaptureHandle {
    /// Make sure the stream is on the current default input before a
    /// recording starts: have the audio thread run its quick check now and,
    /// if the default changed, or there is no stream, rebuild. Waits at most
    /// `patience` for it. [`StreamCheck::Late`] leaves the stream check
    /// running for the next press. Where there is no quick id
    /// (off macOS) only the missing stream is looked for.
    pub fn ensure_current(&self, patience: Duration) -> StreamCheck {
        self.check_with(|answer| answer.recv_timeout(patience))
    }

    fn check_with(
        &self,
        wait: impl FnOnce(&mpsc::Receiver<bool>) -> Result<bool, mpsc::RecvTimeoutError>,
    ) -> StreamCheck {
        let Some(check) = &self.check else {
            return StreamCheck::NoStream;
        };
        let (done_tx, done_rx) = mpsc::channel();
        if check.send(done_tx).is_err() {
            return StreamCheck::NoStream;
        }
        let answer = match wait(&done_rx) {
            Ok(live) => Some(live),
            Err(mpsc::RecvTimeoutError::Disconnected) => Some(false),
            Err(mpsc::RecvTimeoutError::Timeout) => None,
        };
        StreamCheck::of(answer)
    }

    /// Signals the audio thread to stop, drops the stream, and joins the thread.
    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Disconnect the sole sender before joining. A suspended owner has
        // no timer and must be able to exit without a subsequent key press.
        self.check.take();
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

impl Drop for CaptureHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Opens the default input device and captures audio continuously (a **warm
/// mic**): it resamples to 16 kHz mono `i16` and keeps a rolling pre-roll at all
/// times, but only accumulates into `ring` (and emits levels on `level_tx`) while
/// `gate` accepts it. When the gate opens the pre-roll is flushed into `ring`
/// so the word spoken just before the keypress is not clipped. See the module
/// docs for the threading model.
pub fn start_capture(
    ring: Arc<Mutex<RingBuffer>>,
    level_tx: mpsc::SyncSender<f32>,
    gate: Arc<MicGate>,
) -> Result<CaptureHandle> {
    // The standalone recording probe expects the first build result here.
    let (handle, ready) = spawn_capture(ring, level_tx, gate, Arc::default())?;
    ready
        .recv()
        .map_err(|_| anyhow!(START_DISCONNECTED))?
        .map_err(|e| anyhow!(e))?;
    Ok(handle)
}

const START_DISCONNECTED: &str = "audio thread exited before reporting first build";
type FirstBuild = mpsc::Receiver<Result<(), String>>;

/// One gesture waiting for its microphone, a short slice at a time: the
/// gesture may end first, or the wait become long enough to explain.
struct Wait<'a> {
    deadline: Instant,
    gate: &'a MicGate,
    /// When to call `connecting`. `None` once that was done.
    notice: Option<Instant>,
    connecting: &'a dyn Fn(),
}

impl Wait<'_> {
    /// Why there is nothing left to wait for, if so.
    fn over(&self) -> Option<StreamCheck> {
        if !self.gate.is_armed() {
            Some(StreamCheck::Ended)
        } else if Instant::now() >= self.deadline {
            Some(StreamCheck::Late)
        } else {
            None
        }
    }

    fn goes_on(&mut self) -> bool {
        if self.over().is_some() {
            return false;
        }
        if self.notice.is_some_and(|at| Instant::now() >= at) {
            self.notice = None;
            (self.connecting)();
        }
        true
    }

    /// The answer on `rx`, or a timeout once the wait is over.
    fn recv<T>(&mut self, rx: &mpsc::Receiver<T>) -> Result<T, mpsc::RecvTimeoutError> {
        loop {
            let left = self.deadline.saturating_duration_since(Instant::now());
            match rx.recv_timeout(OPEN_SLICE.min(left)) {
                Err(mpsc::RecvTimeoutError::Timeout) if self.goes_on() => {}
                answer => return answer,
            }
        }
    }
}

/// One audio worker per recorder, including while its first device is opening.
/// A missed deadline rejects only that gesture. The next one must still perform
/// its own device check, even if the first build succeeded in the meantime.
pub(crate) struct PressCapture {
    handle: CaptureHandle,
    starting: Option<FirstBuild>,
    /// Whether the current stream has delivered any audio yet.
    delivering: Arc<AtomicBool>,
    /// Armed for as long as the gesture still wants its recording.
    gate: Arc<MicGate>,
    /// Called once per start that has to wait for its microphone.
    connecting: Box<dyn Fn() + Send>,
}

impl PressCapture {
    pub(crate) fn begin(
        ring: Arc<Mutex<RingBuffer>>,
        level_tx: mpsc::SyncSender<f32>,
        gate: Arc<MicGate>,
        connecting: impl Fn() + Send + 'static,
    ) -> Result<Self> {
        let delivering = Arc::new(AtomicBool::new(false));
        let (handle, ready) =
            spawn_capture(ring, level_tx, Arc::clone(&gate), Arc::clone(&delivering))?;
        Ok(Self {
            handle,
            starting: Some(ready),
            delivering,
            gate,
            connecting: Box::new(connecting),
        })
    }

    /// Wait until this gesture can record from the current microphone, at
    /// most until `deadline`.
    pub(crate) fn ensure_current(&mut self, deadline: Instant) -> Result<StreamCheck> {
        let mut wait = Wait {
            deadline,
            gate: &self.gate,
            notice: Some(Instant::now() + CONNECTING_AFTER),
            connecting: &self.connecting,
        };
        if let Some(ready) = &self.starting {
            match wait.recv(ready) {
                Ok(Ok(())) => self.starting = None,
                Ok(Err(message)) if message == NO_MICROPHONE => return Ok(StreamCheck::NoStream),
                Ok(Err(message)) => return Err(anyhow!(message)),
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(anyhow!(START_DISCONNECTED))
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    return Ok(wait.over().unwrap_or(StreamCheck::Late))
                }
            }
        }
        if let Some(over) = wait.over() {
            return Ok(over);
        }
        let check = self.handle.check_with(|answer| wait.recv(answer));
        if check == StreamCheck::NoStream {
            return Ok(check);
        }
        // Starting a stream does not wait for the device to produce sound.
        // Until it has, a recording would only look as if it were running.
        while check == StreamCheck::Live
            && !self.delivering.load(Ordering::SeqCst)
            && wait.goes_on()
        {
            thread::sleep(OPEN_SLICE);
        }
        // A ready reply can win recv_timeout after a delayed thread resumes.
        Ok(wait.over().unwrap_or(check))
    }
}

impl Drop for PressCapture {
    fn drop(&mut self) {
        // The driver can be opening a device during shutdown. Signal the
        // owner to tear it down as soon as the OS returns without joining a
        // blocked driver on the session worker. Dropping check wakes its wait.
        self.handle.stop.store(true, Ordering::SeqCst);
        drop(self.handle.join.take());
    }
}

fn spawn_capture(
    ring: Arc<Mutex<RingBuffer>>,
    level_tx: mpsc::SyncSender<f32>,
    gate: Arc<MicGate>,
    delivering: Arc<AtomicBool>,
) -> Result<(CaptureHandle, FirstBuild)> {
    let stop = Arc::new(AtomicBool::new(false));
    let stop_thread = Arc::clone(&stop);

    // Keep the first device error available even if it arrives after a timeout.
    let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
    let (check_tx, check_rx) = mpsc::channel::<Sender<bool>>();

    let join = thread::Builder::new()
        .name("keebye-audio".into())
        .spawn(move || {
            audio_thread(
                ring,
                level_tx,
                gate,
                delivering,
                stop_thread,
                ready_tx,
                check_rx,
            )
        })
        .context("spawn audio thread")?;

    Ok((
        CaptureHandle {
            stop,
            join: Some(join),
            check: Some(check_tx),
        },
        ready_rx,
    ))
}

/// A hotkey can re-arm the gate before the recorder checks permissions.
/// After a pause, wait for that recorder request even if the gate is armed.
/// Normal idle release still watches the always-warm preference.
fn next_device_check(
    rx: &mpsc::Receiver<Sender<bool>>,
    suspended: bool,
) -> Result<Sender<bool>, mpsc::RecvTimeoutError> {
    if suspended {
        rx.recv().map_err(|_| mpsc::RecvTimeoutError::Disconnected)
    } else {
        rx.recv_timeout(WATCH_SLICE)
    }
}

/// Owns the cpal stream for the session's lifetime, rebuilding it on hot-swap.
fn audio_thread(
    ring: Arc<Mutex<RingBuffer>>,
    level_tx: mpsc::SyncSender<f32>,
    gate: Arc<MicGate>,
    delivering: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    ready_tx: Sender<Result<(), String>>,
    check_rx: mpsc::Receiver<Sender<bool>>,
) {
    let host = cpal::default_host();
    let rebuild = Arc::new(AtomicBool::new(false));

    // Initial build. Report the outcome exactly once.
    let mut current: Option<(Stream, Signature)> =
        match build_stream(&host, &ring, &level_tx, &gate, &delivering, &rebuild, &stop) {
            Ok(built) => {
                let _ = ready_tx.send(Ok(()));
                built
            }
            Err(e) => {
                let _ = ready_tx.send(Err(format!("{e:#}")));
                return;
            }
        };
    let mut last_full_check = Instant::now();
    // The stream was dropped on purpose after an idle spell (see the module
    // docs); no device checks run until it is wanted again.
    let mut suspended = current.is_none();
    let mut released = suspended;
    // When the gate was last seen open, or a recording last asked.
    let mut last_active = Instant::now();

    while !stop.load(Ordering::SeqCst) {
        // Wake every slice for the cheap checks and the stop flag, or at once
        // when a recording is about to start and wants them now.
        let asked = match next_device_check(&check_rx, suspended) {
            Ok(done) => Some(done),
            Err(mpsc::RecvTimeoutError::Timeout) => None,
            // The handle is gone; `stop` is set or about to be.
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };
        if stop.load(Ordering::SeqCst) {
            break;
        }

        // Pausing, signing out or losing access also releases an always-warm
        // microphone. A new authorized keypress runs the usual device check.
        suspended = gate.is_suspended();
        if suspended {
            current = None;
            released = true;
            rebuild.store(false, Ordering::SeqCst);
            if let Some(done) = asked {
                let _ = done.send(false);
            }
            continue;
        }
        let recording = asked.is_some() || gate.is_open();
        if recording {
            last_active = Instant::now();
        }
        let idle_ms = last_active.elapsed().as_millis() as u64;
        let mut reopened = false;
        match warmth(
            IDLE_RELEASE.load(Ordering::SeqCst),
            released,
            recording,
            idle_ms,
        ) {
            Warmth::Keep => {}
            Warmth::Release => {
                current = None;
                released = true;
                rebuild.store(false, Ordering::SeqCst);
            }
            Warmth::Reopen => {
                released = false;
                reopened = true;
                last_active = Instant::now();
                last_full_check = Instant::now();
                rebuild.store(false, Ordering::SeqCst);
                match build_stream(&host, &ring, &level_tx, &gate, &delivering, &rebuild, &stop) {
                    Ok(built) => {
                        suspended = built.is_none();
                        released = suspended;
                        current = built;
                    }
                    // Not released any more: the hot-swap checks retry.
                    Err(e) => eprintln!("keebye audio: reopening the microphone failed: {e:#}"),
                }
            }
        }
        if released {
            if let Some(done) = asked {
                let _ = done.send(current.is_some());
            }
            continue;
        }

        let built = current.as_ref().map(|(_, signature)| signature);
        let stream_error = rebuild.swap(false, Ordering::SeqCst);
        // A start is never made to wait for the full comparison.
        let full = asked.is_none() && last_full_check.elapsed() >= full_check_interval(built);
        let changed = if reopened {
            // Just built (or just failed to build) on the current default; a
            // failure is retried by the next slice's checks.
            asked.is_some() && current.is_none()
        } else if full {
            last_full_check = Instant::now();
            needs_rebuild(built, default_signature(&host).as_ref(), stream_error)
        } else {
            quick_needs_rebuild(built, quick_id(), stream_error, asked.is_some())
        };

        if changed {
            // A reopen that failed and is retried for a waiting recording
            // lost nothing: there was no stream to lose audio from.
            if !reopened {
                ring.lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .loss_events()
                    .fetch_add(1, Ordering::SeqCst);
            }
            // Drop the old stream first (frees the device) before rebuilding.
            current = None;
            match build_stream(&host, &ring, &level_tx, &gate, &delivering, &rebuild, &stop) {
                Ok(built) => {
                    suspended = built.is_none();
                    released = suspended;
                    current = built;
                }
                Err(e) => {
                    // Transient during a swap; the next full check retries
                    // (with no stream, that is a second away).
                    eprintln!("keebye audio: rebuild failed, retrying: {e:#}");
                }
            }
        }
        if let Some(done) = asked {
            let _ = done.send(current.is_some());
        }
    }

    // Explicitly drop the stream on this thread before exiting.
    drop(current);
}

/// Builds and starts an input stream on the default device, returning it with
/// the [`Signature`] of what it was built on (for hot-swap comparison).
/// A pause or shutdown during slow device I/O releases it without an error.
fn build_stream(
    host: &cpal::Host,
    ring: &Arc<Mutex<RingBuffer>>,
    level_tx: &mpsc::SyncSender<f32>,
    gate: &Arc<MicGate>,
    delivering: &Arc<AtomicBool>,
    rebuild: &Arc<AtomicBool>,
    stop: &AtomicBool,
) -> Result<Option<(Stream, Signature)>> {
    if !may_run_stream(gate, stop) {
        return Ok(None);
    }
    // On a Mac without an input, cpal hands out a device that fails later
    // with an error only a developer can read.
    #[cfg(target_os = "macos")]
    anyhow::ensure!(has_input(quick_id), NO_MICROPHONE);
    let device = host
        .default_input_device()
        .ok_or_else(|| anyhow!(NO_MICROPHONE))?;

    let supported = device
        .default_input_config()
        .context("query default input config")?;
    let signature = signature_of(&device, &supported);
    let sample_rate = supported.sample_rate() as usize;
    let channels = supported.channels() as usize;
    let format = supported.sample_format();
    let config = supported.config();

    let mut pipe = Pipe::new(
        sample_rate,
        channels,
        Arc::clone(ring),
        level_tx.clone(),
        Arc::clone(gate),
    )?;
    // Any previous stream is gone by now, and with it its callback.
    delivering.store(false, Ordering::SeqCst);
    pipe.delivering = Arc::clone(delivering);

    let losses = Arc::clone(&pipe.loss_events);
    let err_flag = Arc::clone(rebuild);
    let err_cb = move |err| {
        eprintln!("keebye audio: stream error: {err}");
        losses.fetch_add(1, Ordering::SeqCst);
        err_flag.store(true, Ordering::SeqCst);
    };

    let stream = match format {
        SampleFormat::F32 => device.build_input_stream(
            &config,
            move |data: &[f32], _: &_| pipe.feed_f32(data),
            err_cb,
            None,
        ),
        SampleFormat::I16 => device.build_input_stream(
            &config,
            move |data: &[i16], _: &_| pipe.feed_i16(data),
            err_cb,
            None,
        ),
        SampleFormat::U16 => device.build_input_stream(
            &config,
            move |data: &[u16], _: &_| pipe.feed_u16(data),
            err_cb,
            None,
        ),
        other => return Err(anyhow!("unsupported input sample format: {other:?}")),
    }
    .context("build input stream")?;

    if !may_run_stream(gate, stop) {
        return Ok(None);
    }
    stream.play().context("start input stream")?;
    Ok(may_run_stream(gate, stop).then_some((stream, signature)))
}

fn may_run_stream(gate: &MicGate, stop: &AtomicBool) -> bool {
    !stop.load(Ordering::SeqCst) && !gate.is_suspended()
}

/// The meter is visual feedback only. Keep at most one level queued if the
/// UI stalls. The audio callback may skip a level but must never wait for it.
pub fn level_channel() -> (mpsc::SyncSender<f32>, mpsc::Receiver<f32>) {
    mpsc::sync_channel(1)
}

/// Per-stream capture pipeline: interleaved device samples → mono f32 →
/// fixed-chunk `rubato` resample → 16 kHz `i16` into the ring + throttled RMS.
struct Pipe {
    resampler: FftFixedIn<f32>,
    /// Scratch for the single output channel, allocated when the device opens.
    resampled: Vec<f32>,
    pcm: Vec<i16>,
    /// Fixed input frame count per resampling call.
    required: usize,
    /// Accumulates mono f32 between variable cpal callbacks and the fixed resampler.
    in_buf: Vec<f32>,
    channels: usize,
    ring: Arc<Mutex<RingBuffer>>,
    level_tx: mpsc::SyncSender<f32>,
    last_level: Instant,
    loss_events: Arc<AtomicU64>,
    /// Samples accumulate into `ring` (and levels emit) only while this
    /// accepts them.
    gate: Arc<MicGate>,
    /// Generation of the input, resampler overlap and rolling samples.
    input_epoch: u64,
    /// Rolling pre-roll of the most recent [`PREROLL_SAMPLES`] samples, flushed
    /// into `ring` when the gate opens.
    preroll: VecDeque<i16>,
    /// Recorded audio that met a busy ring. It goes in ahead of the next
    /// chunk, and counts as one loss event until it does, so a recording
    /// taken without it is not mistaken for a complete one.
    waiting: Vec<i16>,
    /// Whether the gate was open at the last chunk, for edge detection.
    was_recording: bool,
    /// Set as soon as this stream delivers anything.
    delivering: Arc<AtomicBool>,
}

impl Pipe {
    fn new(
        sample_rate: usize,
        channels: usize,
        ring: Arc<Mutex<RingBuffer>>,
        level_tx: mpsc::SyncSender<f32>,
        gate: Arc<MicGate>,
    ) -> Result<Self> {
        let resampler = FftFixedIn::<f32>::new(sample_rate, TARGET_RATE, CHUNK_IN, 1, 1)
            .context("construct FftFixedIn resampler")?;
        let required = resampler.input_frames_next();
        let max_output = resampler.output_frames_max();
        let loss_events = ring.lock().unwrap_or_else(|p| p.into_inner()).loss_events();
        Ok(Self {
            loss_events,
            resampler,
            resampled: vec![0.0; max_output],
            pcm: Vec::with_capacity(max_output),
            required,
            in_buf: Vec::with_capacity(required * 4),
            channels,
            ring,
            level_tx,
            // Emit the first reading immediately once audio arrives.
            last_level: Instant::now() - LEVEL_INTERVAL,
            input_epoch: gate.input_epoch(),
            gate,
            preroll: VecDeque::with_capacity(PREROLL_SAMPLES),
            waiting: Vec::with_capacity(WAITING_SAMPLES),
            was_recording: false,
            delivering: Arc::default(),
        })
    }

    /// Push `samples` into the shared ring, never blocking the RT audio callback
    /// (see the note in [`Pipe::emit`]). The gate is asked under the ring lock,
    /// with the recording's length, so its note of where the recording stood
    /// at release lines up with what the worker later takes.
    fn push_ring(&mut self, samples: &[i16]) {
        if samples.is_empty() {
            return;
        }
        let mut ring = match self.ring.try_lock() {
            Ok(ring) => ring,
            Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => {
                let fits = self.waiting.len() + samples.len() <= WAITING_SAMPLES;
                if self.waiting.is_empty() || !fits {
                    self.loss_events.fetch_add(1, Ordering::SeqCst);
                }
                if fits {
                    self.waiting.extend_from_slice(samples);
                }
                return;
            }
        };
        // A callback already in flight can outlast a close and reopen.
        // Verify its generation after observing the gate under the lock.
        if self.input_epoch == self.gate.input_epoch()
            && self
                .gate
                .accepts(clock_ms(), ring.len() + self.waiting.len())
        {
            if !self.waiting.is_empty() {
                ring.push_slice(&self.waiting);
                self.loss_events.fetch_sub(1, Ordering::SeqCst);
            }
            ring.push_slice(samples);
        }
        self.waiting.clear();
    }

    /// The first device callback received after a fresh start is new input.
    /// Device/OS buffering precedes this boundary. Drop all earlier app-side
    /// audio, including partial frames and the FFT filter's saved overlap.
    fn sync_input_epoch(&mut self) -> bool {
        let epoch = self.gate.input_epoch();
        if self.input_epoch != epoch {
            self.input_epoch = epoch;
            self.in_buf.clear();
            self.resampler.reset();
            self.preroll.clear();
            self.waiting.clear();
            self.was_recording = false;
        }
        !self.gate.is_suspended()
    }

    fn feed_f32(&mut self, data: &[f32]) {
        if !self.sync_input_epoch() {
            return;
        }
        for frame in data.chunks(self.channels) {
            let sum: f32 = frame.iter().copied().sum();
            self.in_buf.push(sum / self.channels as f32);
        }
        self.drain();
    }

    fn feed_i16(&mut self, data: &[i16]) {
        if !self.sync_input_epoch() {
            return;
        }
        for frame in data.chunks(self.channels) {
            let sum: f32 = frame.iter().map(|&s| s as f32 / 32_768.0).sum();
            self.in_buf.push(sum / self.channels as f32);
        }
        self.drain();
    }

    fn feed_u16(&mut self, data: &[u16]) {
        if !self.sync_input_epoch() {
            return;
        }
        for frame in data.chunks(self.channels) {
            let sum: f32 = frame
                .iter()
                .map(|&s| (s as f32 - 32_768.0) / 32_768.0)
                .sum();
            self.in_buf.push(sum / self.channels as f32);
        }
        self.drain();
    }

    /// Feeds every complete `required`-frame chunk through the resampler.
    fn drain(&mut self) {
        self.delivering.store(true, Ordering::SeqCst);
        if self.in_buf.len() < self.required {
            return;
        }
        // Keep the output allocation across callbacks. A fixed input size
        // can produce different output lengths at 44.1 kHz.
        let mut output = std::mem::take(&mut self.resampled);
        let mut consumed = 0;
        while self.in_buf.len() - consumed >= self.required {
            let chunk = &self.in_buf[consumed..consumed + self.required];
            match self
                .resampler
                .process_into_buffer(&[chunk], &mut [output.as_mut_slice()], None)
            {
                Ok((_, written)) => self.emit(&output[..written]),
                Err(e) => {
                    self.loss_events.fetch_add(1, Ordering::SeqCst);
                    eprintln!("keebye audio: resample error: {e}");
                }
            }
            consumed += self.required;
        }
        self.resampled = output;
        self.in_buf.drain(..consumed);
    }

    /// Converts a resampled 16 kHz mono f32 frame to `i16`, then — depending on
    /// the gate — accumulates it into the ring (flushing the pre-roll when the
    /// gate opens), tells the gate how loud it was, and emits a throttled RMS
    /// level. While not recording,
    /// samples only roll through the pre-roll buffer; nothing reaches the ring and
    /// no level is emitted (the pill stays idle and the utterance stays clean).
    fn emit(&mut self, mono: &[f32]) {
        if mono.is_empty() {
            return;
        }
        // Taken out while it is read, and put back to keep its allocation.
        let mut pcm = std::mem::take(&mut self.pcm);
        pcm.clear();
        pcm.extend(mono.iter().map(|&x| (x.clamp(-1.0, 1.0) * 32_767.0) as i16));
        let samples = pcm.as_slice();

        // RT-safety: `push_ring` never blocks this real-time callback on the ring
        // Mutex — what meets a busy ring waits for the next chunk rather than
        // stalling and risking a priority-inversion dropout.
        let recording = self.gate.is_open() && self.input_epoch == self.gate.input_epoch();
        if recording {
            let level = rms(samples);
            if !self.was_recording {
                // Rising edge: prepend the pre-keypress audio so the first word is
                // not clipped by mic cold-start latency.
                let mut preroll = std::mem::take(&mut self.preroll);
                self.push_ring(preroll.make_contiguous());
                preroll.clear();
                self.preroll = preroll;
            }
            self.push_ring(samples);
            // What the gate hears decides whether a release gets a tail.
            self.gate.heard(clock_ms(), level);
            if self.last_level.elapsed() >= LEVEL_INTERVAL {
                let _ = self.level_tx.try_send(level);
                self.last_level = Instant::now();
            }
        }
        self.was_recording = recording;
        // Current speech belongs only to the active recording.
        if !recording {
            // Evict old audio before appending. The rolling buffer never needs
            // space for more than the history that can reach the next recording.
            let recent = &samples[samples.len().saturating_sub(PREROLL_SAMPLES)..];
            let discard = (self.preroll.len() + recent.len()).saturating_sub(PREROLL_SAMPLES);
            self.preroll.drain(..discard);
            self.preroll.extend(recent.iter().copied());
        }
        self.pcm = pcm;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use keebye_core::session::CapturedAudio;

    #[test]
    fn preallocated_capture_matches_a_fresh_resampler_and_keeps_wrapped_pre_roll_in_order() {
        for rate in [8_000, 16_000, 44_100, 48_000, 96_000] {
            let ring = Arc::new(Mutex::new(RingBuffer::new(80_000)));
            let gate = Arc::new(MicGate::new());
            let (tx, _rx) = level_channel();
            let mut pipe = Pipe::new(rate, 2, ring.clone(), tx, gate.clone()).unwrap();
            let capacity = pipe.preroll.capacity();
            let mut reference = FftFixedIn::<f32>::new(rate, TARGET_RATE, CHUNK_IN, 1, 1).unwrap();
            let mut expected = Vec::new();
            // The input varies on every frame. Drive the actual callback in
            // uneven pieces so stale samples or a missing suffix are visible.
            let blocks = rate.div_ceil(CHUNK_IN);
            for block in 0..blocks + 3 {
                if block == blocks {
                    expected = expected.split_off(expected.len() - PREROLL_SAMPLES);
                    assert!(gate.open());
                }
                let mono: Vec<f32> = (0..CHUNK_IN)
                    .map(|n| ((n + block * CHUNK_IN) % 97) as f32 / 64.0 - 0.75)
                    .collect();
                let stereo: Vec<_> = mono.iter().flat_map(|x| [*x, *x]).collect();
                for callback in stereo.chunks(222) {
                    pipe.feed_f32(callback);
                }
                let out = reference.process(&[mono], None).unwrap();
                expected.extend(
                    out[0]
                        .iter()
                        .map(|s| (s.clamp(-1.0, 1.0) * 32_767.0) as i16),
                );
            }
            assert_eq!(
                pipe.preroll.capacity(),
                capacity,
                "pre-roll grew at {rate} Hz"
            );
            let actual = ring.lock().unwrap().drain_all();
            assert_eq!(actual.len(), expected.len(), "length at {rate} Hz");
            assert!(actual == expected, "PCM changed at {rate} Hz");
        }
    }

    #[test]
    fn paused_meter_drops_stale_levels_without_losing_audio_and_can_resume() {
        let ring = Arc::new(Mutex::new(RingBuffer::new(32_000)));
        let gate = Arc::new(MicGate::new());
        let (tx, rx) = level_channel();
        let mut pipe = Pipe::new(16_000, 1, ring.clone(), tx, gate.clone()).unwrap();
        assert!(gate.open());

        // The meter thread can stall while a window is suspended.
        for _ in 0..100 {
            pipe.last_level = Instant::now() - LEVEL_INTERVAL;
            pipe.emit(&[0.25; 160]);
        }
        assert_eq!(rx.try_iter().count(), 1);
        assert_eq!(ring.lock().unwrap().drain_all().len(), 16_000);

        pipe.last_level = Instant::now() - LEVEL_INTERVAL;
        pipe.emit(&[0.5; 160]);
        assert!((rx.try_recv().unwrap() - 0.5).abs() < 0.01);
        drop(rx);
        pipe.last_level = Instant::now() - LEVEL_INTERVAL;
        pipe.emit(&[0.125; 160]);
        assert_eq!(ring.lock().unwrap().drain_all().len(), 320);
    }

    #[test]
    fn immediate_local_retry_does_not_repeat_the_previous_recording() {
        for rate in [16_000, 44_100, 48_000] {
            for escape in [true, false] {
                for gap_ms in [0, 100] {
                    let ring = Arc::new(Mutex::new(RingBuffer::new(32_000)));
                    let gate = Arc::new(MicGate::new());
                    let (tx, _rx) = level_channel();
                    let mut pipe = Pipe::new(rate, 1, ring.clone(), tx, gate.clone()).unwrap();
                    assert!(gate.open());
                    // Include both resampler overlap and an incomplete device packet.
                    pipe.feed_i16(&vec![16_000; rate * 380 / 1000 + 37]);
                    if escape {
                        gate.close();
                    }
                    // Covers the worker finishing a canceled or completed take.
                    let mut buffer = ring.lock().unwrap();
                    gate.finish(clock_ms());
                    assert!(buffer.drain_all().iter().any(|&v| v > 4_000));
                    drop(buffer);
                    if gap_ms > 0 {
                        pipe.feed_i16(&vec![0; rate * gap_ms / 1000]);
                    }

                    gate.begin();
                    assert!(gate.open());
                    // Simulate an old callback that outlasted the immediate reopen.
                    if gap_ms == 0 {
                        pipe.push_ring(&[12_000]);
                    }
                    pipe.feed_i16(&vec![0; rate * 3 / 2]);
                    let next = ring.lock().unwrap().drain_all();
                    assert!(!next.is_empty());
                    assert!(
                        next.iter().all(|&s| s == 0),
                        "replayed speech at {rate} Hz, escape={escape}, gap={gap_ms} ms"
                    );
                }
            }
        }
    }

    #[test]
    fn ordinary_split_keeps_only_the_new_words_spoken_before_the_next_press() {
        let ring = Arc::new(Mutex::new(RingBuffer::new(32_000)));
        let gate = Arc::new(MicGate::new());
        let (tx, _rx) = level_channel();
        let mut pipe = Pipe::new(16_000, 1, ring.clone(), tx, gate.clone()).unwrap();
        gate.open();
        pipe.feed_i16(&vec![20_000; CHUNK_IN * 3 + 41]);
        gate.release(clock_ms());
        gate.finish(clock_ms());
        ring.lock().unwrap().drain_all();

        // Pre-roll between takes must still catch the first word.
        pipe.feed_i16(&vec![-10_000; CHUNK_IN * 3]);
        gate.begin();
        gate.open();
        pipe.feed_i16(&vec![0; CHUNK_IN * 3]);
        let second = ring.lock().unwrap().drain_all();
        assert!(second.iter().any(|&x| x < -5_000));
        assert!(second.iter().all(|&x| x < 5_000));
    }

    #[test]
    fn a_suspended_warm_microphone_cannot_supply_the_next_local_press() {
        for active in [false, true] {
            let ring = Arc::new(Mutex::new(RingBuffer::new(32_000)));
            let gate = Arc::new(MicGate::new());
            let (tx, _rx) = level_channel();
            let mut pipe = Pipe::new(16_000, 1, ring.clone(), tx, gate.clone()).unwrap();
            gate.open();
            pipe.feed_i16(&vec![12_000; CHUNK_IN * 3 + 9]);
            if !active {
                gate.finish(clock_ms());
            }
            gate.suspend();
            gate.finish(clock_ms());
            ring.lock().unwrap().drain_all();
            // The hardware can still issue callbacks before the stream drops.
            pipe.feed_i16(&[20_000; 6080]);
            pipe.feed_f32(&[0.75; 1537]);
            pipe.feed_u16(&[60_000; 1067]);
            assert!(pipe.in_buf.is_empty() && pipe.preroll.is_empty());
            gate.begin();
            assert!(gate.open());
            pipe.feed_i16(&vec![0; CHUNK_IN * 3]);
            let next = ring.lock().unwrap().drain_all();
            assert!(!next.is_empty() && next.iter().all(|&s| s == 0));
        }
    }

    #[test]
    fn late_open_discards_buffered_and_partial_audio_before_the_next_press() {
        for fresh in [false, true] {
            let ring = Arc::new(Mutex::new(RingBuffer::new(32000)));
            let gate = Arc::new(MicGate::new());
            let (tx, _rx) = level_channel();
            let mut pipe = Pipe::new(16000, 1, ring.clone(), tx, gate.clone()).unwrap();
            pipe.feed_f32(&vec![0.1; PREROLL_SAMPLES]);
            if fresh {
                gate.begin_fresh();
            } else {
                gate.begin();
            }
            pipe.feed_i16(&vec![6000; CHUNK_IN + 37]);
            gate.release(clock_ms());
            pipe.feed_i16(&vec![24000; CHUNK_IN * 3 + 41]);
            gate.open(); // the worker finally finished checking the device
            pipe.feed_i16(&vec![28000; CHUNK_IN * 3]);
            gate.close();
            let capture = CapturedAudio::take(&mut ring.lock().unwrap(), 0, true);
            assert!(capture.samples.is_empty());

            // Even a local press immediately afterward starts clean, without
            // the missed gesture's rolling buffer, partial PCM or FFT overlap.
            gate.begin();
            gate.open();
            pipe.feed_i16(&vec![0; CHUNK_IN * 2]);
            let quiet = ring.lock().unwrap().drain_all();
            assert!(!quiet.is_empty() && quiet.iter().all(|&sample| sample == 0));
            pipe.feed_i16(&vec![-18000; CHUNK_IN * 2]);
            assert!(ring.lock().unwrap().drain_all().iter().any(|&v| v < -10000));
        }
    }

    #[test]
    fn fresh_gesture_excludes_old_pcm_partial_input_and_resampler_overlap() {
        for rate in [16_000, 44_100, 48_000] {
            let record = |warm: bool| {
                let ring = Arc::new(Mutex::new(RingBuffer::new(32000)));
                let gate = Arc::new(MicGate::new());
                let (tx, _rx) = level_channel();
                let mut pipe = Pipe::new(rate, 1, ring.clone(), tx, gate.clone()).unwrap();
                if warm {
                    // A half-second of local audio plus an unfinished packet.
                    pipe.feed_f32(&vec![0.9; rate + 37]);
                    assert_eq!(pipe.preroll.len(), PREROLL_SAMPLES);
                    assert!(!pipe.in_buf.is_empty());
                }
                gate.begin_fresh();
                // Speech while the worker checks the mic must be preserved.
                pipe.feed_i16(&vec![8000; CHUNK_IN * 3]);
                gate.open();
                pipe.feed_u16(&vec![32768; CHUNK_IN * 3]);
                let samples = ring.lock().unwrap().drain_all();
                assert!(samples.iter().any(|&v| v > 4000));
                samples
            };
            let fresh = record(false);
            let warm = record(true);
            assert_eq!(fresh.len(), warm.len(), "{rate}");
            assert!(fresh == warm, "stale audio at {rate} Hz");
        }
    }

    #[test]
    fn fresh_gesture_rejects_an_old_callback_even_across_a_rapid_reopen() {
        let ring = Arc::new(Mutex::new(RingBuffer::new(32000)));
        let gate = Arc::new(MicGate::new());
        let (tx, _rx) = level_channel();
        let mut pipe = Pipe::new(16000, 1, ring.clone(), tx, gate.clone()).unwrap();
        gate.open();
        pipe.feed_f32(&vec![0.9; CHUNK_IN * 3]);
        gate.close();
        ring.lock().unwrap().drain_all();
        gate.begin_fresh();
        gate.open();
        // Simulate an already-resampled chunk racing the new gate opening.
        pipe.push_ring(&[27000]);
        assert!(ring.lock().unwrap().is_empty());
        pipe.feed_f32(&vec![0.0; CHUNK_IN * 3]);
        let samples = ring.lock().unwrap().drain_all();
        assert!(!samples.is_empty());
        assert!(samples.iter().all(|&s| s == 0));
    }

    #[test]
    fn pipe_preroll_counts_actual_pcm_and_contention_invalidates_measurement() {
        let ring = Arc::new(Mutex::new(RingBuffer::new(32000)));
        let gate = Arc::new(MicGate::new());
        let (tx, _rx) = level_channel();
        let mut pipe = Pipe::new(16000, 1, ring.clone(), tx, gate.clone()).unwrap();
        pipe.emit(&vec![0.1; 4000]); // only 250 ms exists, not the maximum 500 ms
        gate.open();
        pipe.emit(&vec![0.1; 16000]);
        {
            let mut buffer = ring.lock().unwrap();
            let capture = CapturedAudio::take(&mut buffer, 0, true);
            assert_eq!(capture.samples.len(), 20000);
            assert!(capture.complete);
            pipe.push_ring(&[1, 2]); // RT callback never blocks, records loss instead
            assert!(!CapturedAudio::take(&mut buffer, 0, true).complete);
        }
        gate.close();
        pipe.push_ring(&[1, 2]); // stale callback after stop cannot append to next session
        assert!(ring.lock().unwrap().is_empty());
    }

    #[test]
    fn a_chunk_that_meets_a_busy_ring_goes_in_ahead_of_the_next_one() {
        let ring = Arc::new(Mutex::new(RingBuffer::new(32_000)));
        let gate = Arc::new(MicGate::new());
        let (tx, _rx) = level_channel();
        let mut pipe = Pipe::new(16_000, 1, ring.clone(), tx, gate.clone()).unwrap();
        let level = |n: usize| n as f32 / 10.0;
        pipe.emit(&[level(1); 160]); // the pre-roll
        gate.open();
        for (busy, chunks) in [(true, 2..3), (false, 3..4), (true, 4..7), (false, 7..8)] {
            let look = busy.then(|| ring.lock().unwrap());
            for n in chunks {
                pipe.emit(&[level(n); 160]);
            }
            drop(look);
        }
        let capture = CapturedAudio::take(&mut ring.lock().unwrap(), 0, true);
        let expected: Vec<i16> = (1..8)
            .flat_map(|n| [(level(n) * 32_767.0) as i16; 160])
            .collect();
        assert_eq!(capture.samples.len(), expected.len());
        assert!(capture.samples == expected, "out of order");
        assert!(capture.complete);
    }

    #[test]
    fn audio_that_waits_for_the_ring_too_long_is_lost_and_never_piles_up() {
        let ring = Arc::new(Mutex::new(RingBuffer::new(64_000)));
        let gate = Arc::new(MicGate::new());
        let (tx, _rx) = level_channel();
        let mut pipe = Pipe::new(16_000, 1, ring.clone(), tx, gate.clone()).unwrap();
        let room = pipe.waiting.capacity();
        pipe.emit(&vec![0.1; PREROLL_SAMPLES]);
        gate.open();
        let look = ring.lock().unwrap();
        for _ in 0..200 {
            pipe.emit(&[0.1; 160]); // two seconds
        }
        drop(look);
        pipe.emit(&[0.1; 160]);
        assert_eq!(pipe.waiting.capacity(), room);
        let capture = CapturedAudio::take(&mut ring.lock().unwrap(), 0, true);
        // The pre-roll, half a second and the chunk that found the ring free.
        assert_eq!(capture.samples.len(), PREROLL_SAMPLES + 8_000 + 160);
        assert!(!capture.complete);
    }

    #[test]
    fn a_recording_taken_without_its_waiting_audio_is_incomplete_and_the_next_is_clean() {
        for in_flight in [false, true] {
            let ring = Arc::new(Mutex::new(RingBuffer::new(32_000)));
            let gate = Arc::new(MicGate::new());
            let (tx, _rx) = level_channel();
            let mut pipe = Pipe::new(16_000, 1, ring.clone(), tx, gate.clone()).unwrap();
            gate.open();
            pipe.feed_i16(&vec![12_000; CHUNK_IN * 2]);
            let mut worker = ring.lock().unwrap();
            pipe.feed_i16(&vec![12_000; CHUNK_IN * 2]);
            gate.finish(clock_ms());
            assert!(!CapturedAudio::take(&mut worker, 0, true).complete);

            // The next one starts before the capture has noticed.
            let losses = worker.loss_events().load(Ordering::SeqCst);
            drop(worker);
            gate.begin();
            assert!(gate.open());
            if in_flight {
                pipe.push_ring(&[12_000]);
            }
            pipe.feed_i16(&vec![0; CHUNK_IN * 2]);
            let next = CapturedAudio::take(&mut ring.lock().unwrap(), losses, true);
            assert!(next.complete);
            assert!(!next.samples.is_empty() && next.samples.iter().all(|&s| s == 0));
        }
    }

    fn built_in() -> Signature {
        Signature {
            quick: Some(QuickId {
                device: 71,
                rate: 48_000,
            }),
            name: Some("MacBook Pro Microphone".to_string()),
            sample_rate: 48_000,
            channels: 1,
            format: SampleFormat::F32,
        }
    }

    #[test]
    fn the_stream_is_rebuilt_when_anything_about_the_default_input_changed() {
        let built = built_in();
        assert!(!needs_rebuild(Some(&built), Some(&built.clone()), false));

        // Another device with the same name and format: only the id differs.
        let twin = Signature {
            quick: Some(QuickId {
                device: 84,
                rate: 48_000,
            }),
            ..built.clone()
        };
        assert!(needs_rebuild(Some(&built), Some(&twin), false));
        // The same device, now running at another rate.
        let retuned = Signature {
            sample_rate: 44_100,
            ..built.clone()
        };
        assert!(needs_rebuild(Some(&built), Some(&retuned), false));
        for other in [
            Signature {
                name: Some("AirPods".to_string()),
                ..built.clone()
            },
            Signature {
                channels: 2,
                ..built.clone()
            },
            Signature {
                format: SampleFormat::I16,
                ..built.clone()
            },
        ] {
            assert!(
                needs_rebuild(Some(&built), Some(&other), false),
                "{other:?}"
            );
        }
    }

    #[test]
    fn a_stream_error_or_a_missing_stream_rebuilds_and_a_missing_device_does_not() {
        let built = built_in();
        assert!(needs_rebuild(Some(&built), Some(&built.clone()), true));
        assert!(needs_rebuild(Some(&built), None, true));
        // No stream: keep trying, device or not.
        assert!(needs_rebuild(None, Some(&built), false));
        assert!(needs_rebuild(None, None, false));
        // A stream, and no default input to move it to.
        assert!(!needs_rebuild(Some(&built), None, false));
    }

    #[test]
    fn the_quick_check_sees_another_device_or_another_rate_and_nothing_unknown() {
        let built = built_in();
        let same = QuickId {
            device: 71,
            rate: 48_000,
        };
        assert!(!quick_changed(Some(&built), Some(same)));
        // A second microphone of the same name.
        assert!(quick_changed(
            Some(&built),
            Some(QuickId { device: 84, ..same })
        ));
        // The same microphone switched to another rate.
        assert!(quick_changed(
            Some(&built),
            Some(QuickId {
                rate: 44_100,
                ..same
            })
        ));
        // The only microphone was unplugged. A Mac's stream does not report it.
        assert!(quick_changed(Some(&built), None));
        // Not knowing what the stream was built on (as off macOS) is no change.
        let unidentified = Signature {
            quick: None,
            ..built.clone()
        };
        for now in [Some(same), None] {
            assert!(!quick_changed(Some(&unidentified), now));
            assert!(!quick_changed(None, now));
        }
    }

    #[test]
    fn a_vanished_input_is_given_a_moment_to_be_replaced() {
        // There at once, or not yet: one device is taking over from another.
        for gap in [0, 1] {
            let mut looks = 0;
            assert!(has_input(|| {
                looks += 1;
                built_in().quick.filter(|_| looks > gap)
            }));
            assert_eq!(looks, gap + 1);
        }
        let start = Instant::now();
        assert!(!has_input(|| None));
        assert!(start.elapsed() >= INPUT_GAP);
        // Without any microphone the pill never says that it is connecting.
        assert!(INPUT_GAP + OPEN_SLICE < CONNECTING_AFTER);
    }

    #[test]
    fn a_press_without_any_microphone_gets_the_same_reason_as_the_one_before() {
        let (ready, opened) = mpsc::channel();
        let (check, _answers) = mpsc::channel();
        ready.send(Err(NO_MICROPHONE.to_string())).unwrap();
        let answer = pending_press(check, opened)
            .ensure_current(Instant::now() + Duration::from_secs(2))
            .map_err(|e| e.to_string());
        assert_eq!(answer, Ok(StreamCheck::NoStream));
    }

    #[test]
    fn the_full_comparison_runs_often_only_where_nothing_else_can_see_a_change() {
        let built = built_in();
        assert_eq!(full_check_interval(Some(&built)), SLOW_POLL);
        let unidentified = Signature {
            quick: None,
            ..built.clone()
        };
        assert_eq!(full_check_interval(Some(&unidentified)), DEVICE_POLL);
        // No stream: retry at the short interval.
        assert_eq!(full_check_interval(None), DEVICE_POLL);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_recording_starting_with_no_stream_rebuilds_at_once() {
        let built = built_in();
        let same = built.quick.unwrap();
        // The stream is there and unchanged: nothing to do, start or not.
        assert!(!quick_needs_rebuild(Some(&built), Some(same), false, true));
        assert!(!quick_needs_rebuild(Some(&built), Some(same), false, false));
        // No stream (the last rebuild failed). Between recordings that waits
        // for the full comparison; a recording about to start cannot.
        assert!(!quick_needs_rebuild(None, Some(same), false, false));
        assert!(quick_needs_rebuild(None, Some(same), false, true));
        assert!(quick_needs_rebuild(None, None, false, true));
        // What already forced a rebuild still does.
        assert!(quick_needs_rebuild(Some(&built), Some(same), true, false));
    }

    #[test]
    fn a_missing_microphone_names_the_settings_of_this_system() {
        assert!(no_microphone(false).ends_with("selected in System Settings."));
        assert!(no_microphone(true).ends_with("selected in Windows Settings."));
    }

    #[test]
    fn a_start_requires_positive_confirmation_from_the_current_microphone() {
        assert_eq!(StreamCheck::of(Some(true)), StreamCheck::Live);
        assert_eq!(StreamCheck::of(Some(false)), StreamCheck::NoStream);
        // A slow answer is not a missing microphone.
        assert_eq!(StreamCheck::of(None), StreamCheck::Late);
        assert!(StreamCheck::Live.require_live().is_ok());
        assert_eq!(
            StreamCheck::NoStream
                .require_live()
                .unwrap_err()
                .to_string(),
            NO_MICROPHONE
        );
        assert!(StreamCheck::Late
            .require_live()
            .unwrap_err()
            .to_string()
            .contains("try again"));
    }

    #[test]
    fn a_late_open_can_stay_warm_only_while_enabled() {
        let stop = AtomicBool::new(false);
        let gate = MicGate::new();
        gate.close();
        assert!(may_run_stream(&gate, &stop));
        gate.suspend();
        assert!(!may_run_stream(&gate, &stop));
        gate.begin();
        assert!(may_run_stream(&gate, &stop));
        stop.store(true, Ordering::SeqCst);
        assert!(!may_run_stream(&gate, &stop));
    }

    fn pending_press(check: Sender<Sender<bool>>, ready: FirstBuild) -> PressCapture {
        PressCapture {
            handle: CaptureHandle {
                check: Some(check),
                stop: Arc::new(AtomicBool::new(false)),
                join: None,
            },
            starting: Some(ready),
            delivering: Arc::new(AtomicBool::new(true)),
            gate: Arc::new(MicGate::new()),
            connecting: Box::new(|| {}),
        }
    }

    #[test]
    fn a_late_first_open_is_reused_but_never_confirms_a_press() {
        let (ready, opened) = mpsc::channel();
        let (check, answers) = mpsc::channel();
        let mut capture = pending_press(check, opened);
        for _ in 0..2 {
            let result = capture.ensure_current(Instant::now()).unwrap();
            assert_eq!(result, StreamCheck::Late);
            assert!(result.require_live().is_err());
            assert!(matches!(answers.try_recv(), Err(mpsc::TryRecvError::Empty)));
        }
        ready.send(Ok(())).unwrap();
        // Even a queued success cannot give the device check a fresh budget.
        assert_eq!(
            capture.ensure_current(Instant::now()).unwrap(),
            StreamCheck::Late
        );
        assert!(matches!(answers.try_recv(), Err(mpsc::TryRecvError::Empty)));
        thread::scope(|s| {
            let press = s.spawn(|| capture.ensure_current(Instant::now() + Duration::from_secs(2)));
            answers
                .recv_timeout(Duration::from_secs(2))
                .unwrap()
                .send(true)
                .unwrap();
            assert_eq!(press.join().unwrap().unwrap(), StreamCheck::Live);
        });
    }

    #[test]
    fn a_microphone_that_is_slow_to_open_is_waited_for() {
        let (ready, opened) = mpsc::channel();
        let (check, answers) = mpsc::channel::<Sender<bool>>();
        let mut capture = pending_press(check, opened);
        let (tell, told) = mpsc::channel();
        capture.connecting = Box::new(move || tell.send(()).unwrap());
        thread::scope(|s| {
            s.spawn(move || {
                // About what AirPods need.
                thread::sleep(Duration::from_millis(600));
                let _ = ready.send(Ok(()));
                if let Ok(answer) = answers.recv_timeout(Duration::from_secs(2)) {
                    let _ = answer.send(true);
                }
            });
            let check = capture.ensure_current(Instant::now() + OPEN_PATIENCE);
            assert_eq!(check.unwrap(), StreamCheck::Live);
        });
        assert_eq!(told.try_iter().count(), 1, "the user is told once");
    }

    #[test]
    fn an_answer_that_is_there_is_taken_without_mentioning_a_connection() {
        let (answer, answers) = mpsc::channel();
        answer.send(true).unwrap();
        let mut wait = Wait {
            deadline: Instant::now() + Duration::from_secs(2),
            gate: &MicGate::new(),
            notice: Some(Instant::now()),
            connecting: &|| panic!("a running microphone is not connecting"),
        };
        assert_eq!(wait.recv(&answers), Ok(true));
    }

    #[test]
    fn a_stream_confirms_a_start_only_once_it_has_delivered_sound() {
        let (ready, opened) = mpsc::channel();
        let (check, answers) = mpsc::channel::<Sender<bool>>();
        let mut capture = pending_press(check, opened);
        capture.delivering = Arc::default();
        ready.send(Ok(())).unwrap();
        thread::spawn(move || {
            for answer in answers {
                let _ = answer.send(true);
            }
        });

        // The device was opened and started, but nothing comes from it yet.
        let silent = capture.ensure_current(Instant::now() + Duration::from_millis(100));
        assert_eq!(silent.unwrap(), StreamCheck::Late);

        let ring = Arc::new(Mutex::new(RingBuffer::new(16_000)));
        let (tx, _rx) = level_channel();
        let mut pipe = Pipe::new(48_000, 1, ring, tx, Arc::clone(&capture.gate)).unwrap();
        pipe.delivering = Arc::clone(&capture.delivering);
        pipe.feed_i16(&[0; 64]);
        let heard = capture.ensure_current(Instant::now() + Duration::from_secs(2));
        assert_eq!(heard.unwrap(), StreamCheck::Live);
    }

    #[test]
    fn a_gesture_that_ends_while_the_microphone_opens_is_not_kept_waiting() {
        let endings: [fn(&MicGate); 3] = [
            |gate| gate.release(clock_ms()), // the key came up
            |gate| gate.close(),             // Escape
            |gate| gate.suspend(),           // signed out or turned off
        ];
        // Before the device opened, before it was checked, before any sound.
        for stage in 0..3 {
            for end in endings {
                let (ready, opened) = mpsc::channel();
                let (check, answers) = mpsc::channel::<Sender<bool>>();
                let mut capture = pending_press(check, opened);
                capture.delivering = Arc::default();
                let gate = Arc::clone(&capture.gate);
                if stage > 0 {
                    ready.send(Ok(())).unwrap();
                }
                let ending = Arc::clone(&gate);
                let (returned, start) = mpsc::channel::<()>();
                let user = thread::spawn(move || {
                    let answer =
                        (stage > 0).then(|| answers.recv_timeout(Duration::from_secs(2)).unwrap());
                    if stage > 1 {
                        answer.as_ref().unwrap().send(true).unwrap();
                    }
                    thread::sleep(Duration::from_millis(50));
                    end(&ending);
                    // Leave an unanswered request open until the start returns.
                    let _ = start.recv();
                });
                let started = Instant::now();
                let check = capture.ensure_current(started + OPEN_PATIENCE).unwrap();
                assert_eq!(check, StreamCheck::Ended, "stage {stage}");
                assert!(started.elapsed() < OPEN_PATIENCE / 2);
                drop(returned);
                user.join().unwrap();
                assert!(!gate.open(), "an ended gesture started recording");
            }
        }
    }

    #[test]
    fn first_device_errors_and_disconnections_survive_a_late_start() {
        for message in [Some("unavailable input"), None] {
            let (ready, opened) = mpsc::channel();
            let (check, answers) = mpsc::channel();
            let mut capture = pending_press(check, opened);
            assert_eq!(
                capture.ensure_current(Instant::now()).unwrap(),
                StreamCheck::Late
            );
            if let Some(message) = message {
                ready.send(Err(message.to_string())).unwrap();
            }
            drop(ready);
            let failure = capture
                .ensure_current(Instant::now() + Duration::from_secs(2))
                .unwrap_err();
            assert_eq!(failure.to_string(), message.unwrap_or(START_DISCONNECTED));
            assert!(matches!(answers.try_recv(), Err(mpsc::TryRecvError::Empty)));
        }
    }

    #[test]
    fn dropping_a_pending_press_signals_the_owner_before_the_driver_returns() {
        let (_ready, opened) = mpsc::channel();
        let (check, _answers) = mpsc::channel();
        let mut capture = pending_press(check, opened);
        let stopped = Arc::clone(&capture.handle.stop);
        let (unblock, blocked) = mpsc::channel();
        let (exited, done) = mpsc::channel();
        capture.handle.join = Some(thread::spawn(move || {
            let released = blocked.recv_timeout(Duration::from_secs(2)).is_ok();
            let _ = exited.send(released && stopped.load(Ordering::SeqCst));
        }));
        drop(capture);
        unblock.send(()).unwrap();
        assert!(done.recv_timeout(Duration::from_secs(2)).unwrap());
    }

    #[test]
    fn suspended_owner_wakes_on_a_request_and_disconnects_before_join() {
        let (check, requests) = mpsc::channel();
        let (entered, waiting) = mpsc::channel();
        let (outcome, result) = mpsc::channel();
        let join = thread::spawn(move || {
            let gate = MicGate::new();
            gate.suspend();
            let suspended = gate.is_suspended();
            // Re-arming alone cannot grant access before the recorder checks.
            gate.begin();
            entered.send(()).unwrap();
            let Ok(answer) = next_device_check(&requests, suspended) else {
                let _ = outcome.send(false);
                return;
            };
            gate.suspend();
            answer.send(false).unwrap();
            let disconnected = matches!(
                next_device_check(&requests, gate.is_suspended()),
                Err(mpsc::RecvTimeoutError::Disconnected)
            );
            let _ = outcome.send(disconnected);
        });
        let handle = CaptureHandle {
            check: Some(check),
            stop: Arc::new(AtomicBool::new(false)),
            join: Some(join),
        };
        let limit = Duration::from_secs(2);
        waiting.recv_timeout(limit).unwrap();
        assert_eq!(
            result.recv_timeout(WATCH_SLICE * 2),
            Err(mpsc::RecvTimeoutError::Timeout)
        );
        assert_eq!(handle.ensure_current(limit), StreamCheck::NoStream);
        let stopping = thread::spawn(move || handle.stop());
        assert!(result.recv_timeout(limit).unwrap());
        stopping.join().unwrap();
    }

    #[test]
    fn a_late_rebuild_cannot_confirm_the_next_keypress() {
        let (check, answers) = mpsc::channel();
        let handle = CaptureHandle {
            check: Some(check),
            stop: Arc::new(AtomicBool::new(false)),
            join: None,
        };
        // The slow device cannot confirm until after the patience deadline.
        let late = handle.ensure_current(Duration::ZERO);
        assert_eq!(late, StreamCheck::Late);
        assert!(late.require_live().is_err());
        assert!(answers.recv().unwrap().send(true).is_err());

        std::thread::scope(|s| {
            let second = s.spawn(|| handle.ensure_current(Duration::from_secs(2)));
            answers.recv().unwrap().send(true).unwrap();
            assert!(second.join().unwrap().require_live().is_ok());
        });
        drop(answers);
        assert_eq!(handle.ensure_current(Duration::ZERO), StreamCheck::NoStream);
    }

    #[test]
    fn the_quick_id_is_stable_between_reads() {
        // Whatever this machine has (possibly no input at all), two reads in
        // a row agree: it describes the device, not the call.
        assert_eq!(quick_id(), quick_id());
        // Only Core Audio exposes the native object property probe.
        #[cfg(not(target_os = "macos"))]
        assert_eq!(quick_id(), None);
        #[cfg(target_os = "macos")]
        assert_eq!(audio_property::<u32>(u32::MAX, b"dIn "), None);
    }

    #[test]
    fn after_a_release_the_pipe_keeps_the_tail_and_then_stops_by_itself() {
        use keebye_core::tail::{Plan, TAIL_MS};
        let ring = Arc::new(Mutex::new(RingBuffer::new(160_000)));
        let gate = Arc::new(MicGate::new());
        let (tx, _rx) = level_channel();
        let mut pipe = Pipe::new(16000, 1, ring.clone(), tx, gate.clone()).unwrap();
        gate.open();
        pipe.emit(&vec![0.1; 16000]); // a second of speech, key still down
        assert_eq!(ring.lock().unwrap().len(), 16000);

        // Released just now, mid-word: the next chunk is tail and is kept.
        gate.release(clock_ms());
        pipe.emit(&vec![0.1; 320]);
        assert_eq!(ring.lock().unwrap().len(), 16320);
        assert!(matches!(gate.plan(clock_ms()), Plan::After(ms) if ms <= TAIL_MS));

        // The worker is busy; the tail runs out; nothing more gets in.
        std::thread::sleep(Duration::from_millis(TAIL_MS + 20));
        pipe.emit(&vec![0.1; 16000]);
        assert_eq!(ring.lock().unwrap().len(), 16320);
        assert_eq!(gate.plan(clock_ms()), Plan::After(0));
    }

    #[test]
    fn a_release_after_the_speaker_stopped_marks_where_to_cut() {
        use keebye_core::tail::{Plan, QUIET_BEFORE_MS};
        // The same place, also when the last chunk before it met a busy ring.
        for busy in [false, true] {
            let ring = Arc::new(Mutex::new(RingBuffer::new(160_000)));
            let gate = Arc::new(MicGate::new());
            let (tx, _rx) = level_channel();
            let mut pipe = Pipe::new(16000, 1, ring.clone(), tx, gate.clone()).unwrap();
            gate.open();
            pipe.emit(&vec![0.1; 16000]); // speech
            std::thread::sleep(Duration::from_millis(QUIET_BEFORE_MS + 40));
            let look = busy.then(|| ring.lock().unwrap());
            pipe.emit(&vec![0.0001; 3200]); // then quiet
            drop(look);
            gate.release(clock_ms());
            // Someone speaks right after the key came up, while the worker is busy.
            pipe.emit(&vec![0.1; 1600]);
            assert_eq!(ring.lock().unwrap().len(), 20800);
            // The recording is cut back to where it stood at release.
            assert_eq!(gate.plan(clock_ms()), Plan::Now(Some(19200)));
        }
    }
}
