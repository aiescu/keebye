//! Integration hub: wires the pure [`Session`] state machine to the real macOS
//! subsystems (audio capture, STT, injection, focus) and to Tauri events.
//!
//! ## Threading model
//!
//! Three long-lived background threads plus the hotkey tap thread cooperate; the
//! Tauri main thread only runs the UI event loop.
//!
//! - **Session worker** (`keebye-session`): owns the [`Session`] and its
//!   ports and processes `(Cmd, Gesture)` pairs off an `mpsc::Receiver`. Transcription
//!   (~100 ms) runs here so it never blocks the tap thread (dropping key events)
//!   or the UI thread. The `Session` is `!Send` (it holds an `Rc`), so it is
//!   *constructed inside this thread* and never crosses a boundary.
//! - **Level forwarder** (`keebye-level`): drains the `mpsc::Receiver<f32>` fed
//!   by the audio callback and re-emits each RMS level as an `audio-level` event.
//! - **Secure-input poll** (`keebye-secure-poll`): every 5 s checks
//!   [`focus::secure_input_active`] and, on a rising edge, emits
//!   `secure-input-active` to identify the app that paused the shortcut.
//!   The availability watcher separately reports when it is safe to resume.
//! - **Hotkey tap** (spawned by [`hotkey_tap::spawn_tap`]): its closure only
//!   picks the gesture from the held modifiers ([`gesture::select`]) and does
//!   `cmd_tx.send(WorkerMsg(cmd, gesture, permit))`, keeping the tap thread
//!   free of heavy work. A second closure tells the tap whether the key is
//!   held or tapped (the `dictation_mode` setting), read at each gesture. A
//!   third passes what the hotkey machine noticed besides commands
//!   (`hotkey::Note`) to the microphone gate: the hotkey was used as a
//!   modifier, or the press that may end a tap recording went down.
//! - **Tap controller** (`keebye-tap-controller`): owns the `!Send`
//!   [`hotkey_tap::TapHandle`] for the whole process lifetime and swaps it when
//!   a settings change re-keys the hotkey. It receives [`TapMsg`]s over a
//!   channel; on `RestartWith(key)` it reconciles the latest shared settings,
//!   replacing the tap only when the installed key differs.
//!
//! The tap [`hotkey_tap::TapHandle`] is `!Send` (it holds a `CFRunLoop`), so it
//! cannot live in the `Send + Sync` managed [`AppState`] and cannot cross a
//! thread boundary. Instead of leaking it (`mem::forget`, which would strand the
//! tap so a re-key would race a second tap against it), the controller thread
//! owns it end to end: it is created, stopped, and dropped only on that thread.
//! Only the controller's `Send` [`std::sync::mpsc::Sender`] lives in
//! [`AppState`].
//!
//! Ask by voice ([`crate::ask`]) keeps the one question a local agent may have
//! waiting in an [`ask::Desk`] shared between its loopback listener (async
//! runtime) and the session worker, whose [`AppAnswerer`] port asks the desk
//! at each recording's start and delivers that recording's transcript to it.

use std::path::{Path, PathBuf};
mod cleanup;
#[cfg(target_os = "macos")]
pub(crate) mod insertion_check;
mod maintenance;
mod models;
mod pane;
pub(crate) mod speech_menu;
#[cfg(test)]
mod upgrade_tests;
mod utterance;
#[cfg(target_os = "windows")]
mod windows_microphone;

use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use utterance::Utterance;
pub(crate) use utterance::{CapturePermit, Recognition};

use keebye_core::admission::Admission;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_autostart::ManagerExt;

use keebye_core::ask::{self as ask_rules, QuestionId};
use keebye_core::dictionary;
use keebye_core::gain;
use keebye_core::gesture::{self, Gesture, Modifiers};
use keebye_core::hotkey::{Cmd, Note, Trigger};
use keebye_core::inject_plan::{
    may_continue, not_inserted, plan_injection, FocusInfo, InjectPlan, Stop,
};
use keebye_core::languages::Languages;
use keebye_core::ring::RingBuffer;
use keebye_core::session::{
    Answerer, CapturedAudio, Dispatcher, Injector, PillState, PipelineContext, Policy, Recorder,
    Session, Start, Stt, Ui,
};

use crate::db::{self, Db};
use crate::db_key;
use crate::hotkey_tap::{self, HotKey, TapError, TapHandle};
use crate::injector::{InjectEvent, InjectionOutcome, InsertMode};
use crate::model_fetch::{ModelManifest, Precision, SttEngineKind};
use crate::model_progress::{model_name, LLM_MODEL};
use crate::polish::PolishState;
use crate::settings::{self, Settings};
use crate::stt::{self, SttEngine};
use crate::{ask, audio, focus, injector, model_fetch, pasteboard};
use keebye_core::metrics::DictationMetrics;
use keebye_core::segment::Word;
use keebye_core::tail::{MicGate, Plan};

const MISSING_SPEECH_MODEL: &str = "The selected speech model is unavailable. Open Settings → Speech to download it or choose another model.";

/// How often the secure-input poll thread re-checks the fail-closed guard.
const SECURE_INPUT_POLL: Duration = Duration::from_secs(5);
/// How often the tap controller re-checks the grant so the hotkey
/// tap can self-arm once the user grants access (no restart needed).
const ACCESSIBILITY_POLL: Duration = Duration::from_secs(2);
/// How often the session worker checks whether the recording in flight has
/// finished sentences to transcribe ahead of release (see `Session::tick`).
const LIVE_PART_INTERVAL: Duration = Duration::from_millis(250);
/// How long a release waits for a terminal read that is still running.
const TERMINAL_READ_GRACE: Duration = Duration::from_millis(150);
/// Application-support subdirectory for this product (mirrors `settings.rs`).
const APP_DIR: &str = "com.keebye.app";
/// Model directory under the app-support base (`<app-support>/com.keebye.app/`).
const MODEL_SUBDIR: &str = "models/parakeet-v3";
/// Last-resort model directory (relative to the process CWD) when neither
/// `KEEBYE_MODEL_DIR` nor the platform config dir resolve.
const DEFAULT_MODEL_DIR: &str = "models/parakeet-v3";
/// Sibling directory (next to the STT model dir) holding the local LLM polish
/// model (`<app-support>/com.keebye.app/models/llm`).
const LLM_SUBDIR_NAME: &str = "llm";
/// Last-resort LLM model directory when the platform config dir cannot resolve.
const DEFAULT_LLM_DIR: &str = "models/llm";
/// Setting value that selects the local-LLM polish path.
const POLISH_MODE_LOCAL_LLM: &str = "local_llm";

// ---------------------------------------------------------------------------
// Event payloads
// ---------------------------------------------------------------------------

#[derive(Clone, Serialize)]
struct MessagePayload {
    message: String,
}

/// Payload of `live-preview`: the last words heard in the recording in
/// flight, or an empty string to take the preview away.
#[derive(Clone, Serialize)]
struct PreviewPayload {
    text: String,
}

#[derive(Clone, Serialize)]
struct ReasonPayload {
    reason: String,
}

#[derive(Clone, Serialize)]
struct FallbackPayload {
    rest: bool,
}

#[derive(Clone, Serialize)]
struct CulpritPayload {
    culprit: Option<String>,
}

/// High-level model lifecycle for the pill, sent as the
/// `model-status` payload and returned by [`model_status`]. Completion and
/// error events use the same identifier as progress, even after switching
/// the selected engine or losing access to a paid model.
#[derive(Clone, Serialize)]
pub struct ModelStatusPayload {
    model: &'static str,
    status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pct: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
    /// Setup can only offer Download when a local model is missing. Account
    /// or language errors need a different action, regardless of UI copy.
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'static str>,
}

impl ModelStatusPayload {
    fn ready(model: &'static str) -> Self {
        ModelStatusPayload {
            model,
            status: "ready",
            pct: None,
            reason: None,
            message: None,
        }
    }

    fn downloading(model: &'static str) -> Self {
        ModelStatusPayload {
            model,
            status: "downloading",
            pct: None,
            reason: None,
            message: None,
        }
    }

    fn error(model: &'static str, message: &str) -> Self {
        ModelStatusPayload {
            model,
            status: "error",
            pct: None,
            reason: None,
            message: Some(message.to_string()),
        }
    }
}

static MODEL_PROGRESS: Mutex<Option<(PathBuf, u8)>> = Mutex::new(None);

/// Single-flight guard for the optional LLM polish-model download, independent
/// of [`maintenance::FILES`] (different file, different directory) so the two can
/// never clobber each other's flag.
static LLM_DOWNLOADING: AtomicBool = AtomicBool::new(false);

/// RAII reset for the LLM download: releases the single-flight flag on drop
/// so a task panic (today there is none) can never strand a `true` flag and
/// permanently block re-download. Acquired right after the winning CAS.
struct DownloadGuard(&'static AtomicBool);

impl Drop for DownloadGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Mic + accessibility grant snapshot, returned by [`permissions_status`].
#[derive(Clone, Serialize)]
pub struct PermissionsStatus {
    pub(crate) microphone: bool,
    accessibility: bool,
}

impl PermissionsStatus {
    /// Whether every grant Keebye needs is present.
    pub(crate) fn all_granted(&self) -> bool {
        self.microphone && self.accessibility
    }
}

/// Message to the tap-controller thread: swap the live tap to a new hotkey.
enum TapMsg {
    RestartWith(HotKey),
}

// Always notify: an older request may be queued or installing even when the
// installed key currently matches. The controller skips identical live taps.
/// Work for the session worker thread.
struct WorkerMsg(Cmd, Gesture, Option<CapturePermit>);

fn queue_rekey(tx: &Sender<TapMsg>, wanted: HotKey) {
    let _ = tx.send(TapMsg::RestartWith(wanted));
}

// Messages are wakeups, not authoritative snapshots: a save or the AX watch
// may have sent an obsolete key while a replacement was being installed.
fn tap_replacement_key(
    _queued: HotKey,
    desired: HotKey,
    installed: Option<HotKey>,
) -> Option<HotKey> {
    (installed != Some(desired)).then_some(desired)
}

/// Serialized name for a pill state, sent as the `pill-state` payload.
fn pill_state_name(state: PillState) -> &'static str {
    match state {
        PillState::Idle => "idle",
        PillState::Recording => "recording",
        PillState::Transcribing => "transcribing",
        PillState::Injecting => "injecting",
        PillState::Dispatching => "dispatching",
    }
}

/// Whether the process currently holds Accessibility trust.
///
/// macOS-only concept; Windows has no equivalent gate for synthetic input, so it
/// always reports `true` (the hotkey hook and paste work without a trust prompt).
fn ax_trusted() -> bool {
    #[cfg(target_os = "macos")]
    {
        unsafe { accessibility_sys::AXIsProcessTrusted() }
    }
    #[cfg(not(target_os = "macos"))]
    {
        true
    }
}

// ---------------------------------------------------------------------------
// Port implementations
// ---------------------------------------------------------------------------

/// [`Recorder`] port over the cpal capture pipeline.
///
/// The mic is kept **warm**: the cpal stream is started on the first record and
/// then left running for the app's lifetime (`warm`), so every subsequent
/// dictation avoids the 2-5 s mic cold-start delay that clips the first word. The
/// gate decides whether the stream accumulates into the ring; when it opens
/// the capture pipe flushes its pre-roll so pre-keypress audio is included, and
/// after the key comes up it keeps a short tail so the last word is whole
/// (`keebye_core::tail`). (Trade-off: a warm mic keeps the macOS mic indicator on after first
/// use — an accepted decision for reliable first-word capture. With
/// `mic_idle_release` on, the capture thread lets the device go after five
/// idle minutes and `ensure_current` reopens it at the next start; see
/// `audio`'s module docs. A start waits for a device that is still opening,
/// and the pill says "Connecting microphone…" until it can record.)
struct AppRecorder {
    app: AppHandle,
    utterance: Rc<Utterance>,
    ring: Arc<Mutex<RingBuffer>>,
    level_tx: mpsc::SyncSender<f32>,
    /// Gates ring accumulation; shared with the capture pipe and the hotkey
    /// tap, which marks the release on it.
    gate: Arc<MicGate>,
    /// One worker from the first press, including while its device is opening.
    warm: Option<audio::PressCapture>,
    /// Effective recognizer at key-down, including the Free fallback.
    timed_words: bool,
    history_enabled_at_start: bool,
    loss_events_at_start: u64,
    /// How long the recording in flight heard nothing after its key press.
    waited: Duration,
    /// When the gate was opened for the recording in flight.
    opened_at: Option<Instant>,
}

/// The synchronous recorder lives on the dedicated keebye-session OS thread.
/// The injected read can enter the async runtime only from outside it. Read
/// fresh grants on every press, even if the availability watcher says ready.
#[cfg(any(target_os = "macos", test))]
fn check_mac_capture_grants(
    gate: &MicGate,
    read: impl FnOnce() -> PermissionsStatus,
) -> anyhow::Result<()> {
    if tokio::runtime::Handle::try_current().is_ok() {
        gate.suspend();
        anyhow::bail!("Couldn’t check microphone access. Try again.");
    }
    let grants = read();
    if grants.all_granted() {
        return Ok(());
    }
    gate.suspend();
    if !grants.accessibility {
        anyhow::bail!(
            "Accessibility permission was revoked. Allow Keebye again in System Settings."
        );
    }
    anyhow::bail!("Allow microphone access for Keebye in System Settings.");
}

impl AppRecorder {
    fn prepare_ring(&self) {
        self.ring
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .prepare_capture();
    }

    fn start_checked(&mut self) -> anyhow::Result<()> {
        self.opened_at = None;
        self.timed_words = false;
        self.history_enabled_at_start = false;
        self.prepare_ring();
        if !self.gate.is_armed() {
            // The gesture ended in the queue. Its pending stop will receive
            // empty audio without starting a device or reporting a mic error.
            return Ok(());
        }
        let selection = if let Some(state) = self.app.try_state::<AppState>() {
            let caps = capabilities(&self.app);
            let settings = state.settings.lock().unwrap_or_else(|e| e.into_inner());
            let kind = speech_engine(&settings, caps).map_err(anyhow::Error::msg)?;
            self.history_enabled_at_start = settings.history_enabled;
            drop(settings);
            anyhow::ensure!(
                self.utterance.active(&self.app) && state.auth_ok.load(Ordering::Acquire),
                "Dictation is disabled or signed out"
            );
            Some((state, kind))
        } else {
            None
        };
        // The tap may outlive either grant. Read the same non-prompting
        // AVFoundation and Accessibility status as onboarding before opening
        // a device, asking a warm stream to resume, or reading terminal context.
        #[cfg(target_os = "macos")]
        check_mac_capture_grants(&self.gate, || {
            tauri::async_runtime::block_on(permissions_status())
        })?;
        #[cfg(not(target_os = "macos"))]
        anyhow::ensure!(
            ax_trusted(),
            "Accessibility permission was revoked. Allow Keebye again in System Settings."
        );
        #[cfg(target_os = "windows")]
        if !windows_microphone::available() {
            self.gate.suspend();
            anyhow::bail!("Allow microphone access for desktop apps in Windows Settings.");
        }
        self.utterance.pin_pane(&self.app);
        if focus::secure_input_active() || self.utterance.at_password(&self.app) {
            self.gate.suspend();
            anyhow::bail!("Secure input is on. Leave the password field and try again.");
        }
        if let Some((state, kind)) = selection {
            state
                .models
                .check_before_recording(kind, model_status_for_kind)
                .map_err(anyhow::Error::msg)?;
            #[cfg(target_os = "macos")]
            if kind == SttEngineKind::Native {
                stt::apple_speech::check_before_recording()?;
            }
            self.timed_words = supports_timed_words(kind);
        }
        if !self.gate.is_armed() {
            return Ok(());
        }
        self.utterance.start_terminal(&self.app);
        // The first driver open and the device check share one budget. A
        // microphone that opens later is kept for the next press. One that
        // opens in time can have missed the first words: `stop_and_take`
        // looks whether it did.
        let deadline = Instant::now() + audio::OPEN_PATIENCE;
        if self.warm.is_none() {
            let app = self.app.clone();
            match audio::PressCapture::begin(
                Arc::clone(&self.ring),
                self.level_tx.clone(),
                Arc::clone(&self.gate),
                // The session publishes a state however this start ends, so
                // the pill cannot be left saying that it is connecting.
                move || {
                    let _ = app.emit("pill-state", PipelineSnapshot::plain("connecting"));
                },
            ) {
                Ok(handle) => self.warm = Some(handle),
                Err(e) => return Err(anyhow::anyhow!("Microphone capture failed: {e:#}")),
            }
        }
        // The default microphone may have changed since the stream was built
        // (the capture thread only looks every so often). Have it look now,
        // before the gate opens, so this recording is not made on the old
        // device. The pre-roll keeps rolling while it does.
        //
        // The check also says whether there is a stream at all. After a
        // rebuild that failed (the microphone went away) there is none; the
        // check has just tried once more, and if that failed too the
        // recording must not start: the pill would say "Recording" over a
        // microphone that delivers nothing.
        if let Some(warm) = &mut self.warm {
            let asked = Instant::now();
            let check = warm.ensure_current(deadline);
            self.waited = asked.elapsed();
            if matches!(check, Err(_) | Ok(audio::StreamCheck::NoStream)) {
                // A disconnected capture thread cannot answer future checks.
                self.warm = None;
            }
            let check = check.map_err(|e| anyhow::anyhow!("Microphone capture failed: {e:#}"))?;
            if check == audio::StreamCheck::Ended {
                // As above: the pending stop or cancel receives empty audio.
                return Ok(());
            }
            check.require_live()?;
        }
        self.loss_events_at_start = self
            .ring
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .loss_events()
            .load(Ordering::SeqCst);
        // A release during device setup also leaves the ring empty. Only a
        // successful open starts the clock used to diagnose a silent mic.
        self.opened_at = self.gate.open().then(Instant::now);
        // The checks above take time too. What was said meanwhile is lost
        // once it is older than the pre-roll.
        if let Some(state) = self.app.try_state::<AppState>() {
            let desk = state.ask_desk();
            let since_press = desk.now_ms().saturating_sub(desk.pressed_ms());
            self.waited =
                keebye_core::session::unheard(self.waited, Duration::from_millis(since_press));
        }
        Ok(())
    }
}

fn supports_timed_words(kind: SttEngineKind) -> bool {
    matches!(kind, SttEngineKind::Parakeet(_))
}

impl Recorder for AppRecorder {
    fn supports_live_parts(&self) -> bool {
        self.timed_words
    }

    fn start(&mut self) -> anyhow::Result<()> {
        let result = self.start_checked();
        if result.is_err() {
            // A rejected start has no matching stop. Prevent its pre-roll
            // from being reused if the user retries immediately.
            if self.utterance.active(&self.app) {
                self.gate.close();
            } else {
                self.gate.suspend();
            }
        }
        result
    }

    fn peek(&mut self, from: usize) -> Option<Vec<i16>> {
        // The capture callback only `try_lock`s the ring and keeps back what
        // it could not push, half a second at most, so this must be brief: the
        // session asks only for what arrived since its last look, a fraction
        // of a second of samples.
        self.ring
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .copy_from(from)
    }

    fn stop_and_take(&mut self) -> CapturedAudio {
        // The gate knows whether the key came up mid-word. If it did, the
        // capture is still taking in the last syllable: wait out what is left
        // of that tail (none, if this worker was busy for longer). If the
        // speaker had already stopped, take now and drop whatever arrived
        // after the release. A tap that ended the recording is cut back to
        // before its own key click. The wait is never under the ring lock.
        let open_ms = self
            .opened_at
            .take()
            .map_or(0, |at| at.elapsed().as_millis() as u64);
        if let Plan::After(ms) = self.gate.plan(audio::clock_ms()) {
            thread::sleep(Duration::from_millis(ms));
        }
        let mut ring = self.ring.lock().unwrap_or_else(|p| p.into_inner());
        let plan = self.gate.finish(audio::clock_ms());
        let mut capture = CapturedAudio::take(
            &mut ring,
            self.loss_events_at_start,
            std::mem::take(&mut self.history_enabled_at_start),
        );
        drop(ring);
        let keep = plan.keep(capture.samples.len());
        capture.samples.truncate(keep);
        capture.check_start(self.waited);
        capture.open_ms = open_ms;
        capture.chorded = self.gate.chorded();
        capture
    }
}

/// Routes one utterance through the current speech settings. Downloadable
/// engines live in the shared slot. Only Apple Speech is thread-bound.
struct AppStt {
    app: AppHandle,
    utterance: Rc<Utterance>,
    /// Shared live settings, read per-utterance for `auto_gain` + `stt_engine`.
    settings: Arc<Mutex<Settings>>,
    translated: bool,
    /// The lazily-constructed Apple Speech (Native) engine, kept resident across
    /// dictations once built. `None` until `native` is first selected and used.
    /// `!Send`, but `AppStt` lives entirely on the session-worker thread.
    #[cfg(target_os = "macos")]
    apple: Option<stt::apple_speech::AppleSpeechEngine>,
}

impl AppStt {
    fn new(app: AppHandle, settings: Arc<Mutex<Settings>>, utterance: Rc<Utterance>) -> Self {
        Self {
            app,
            utterance,
            settings,
            translated: false,
            #[cfg(target_os = "macos")]
            apple: None,
        }
    }

    fn recognize<T>(
        &self,
        expected: SttEngineKind,
        run: impl FnOnce(&mut dyn SttEngine) -> anyhow::Result<T>,
    ) -> anyhow::Result<T> {
        self.app
            .state::<AppState>()
            .with_model(|kind, engine| {
                // Access or the active account could change while a cold model loads.
                anyhow::ensure!(self.utterance.active(&self.app), utterance::CHANGED);
                anyhow::ensure!(
                    kind == expected && (!kind.is_canary() || capabilities(&self.app).canary),
                    MISSING_SPEECH_MODEL
                );
                run(engine)
            })
            .unwrap_or_else(|| Err(anyhow::anyhow!(MISSING_SPEECH_MODEL)))
    }

    /// Transcribe via the Apple Speech (Native) engine, lazily constructing the
    /// resident recognizer (system default locale) on first use. macOS only.
    ///
    /// A construction failure (unsupported system locale, on-device model not
    /// installed) or a per-utterance failure (missing Speech authorization,
    /// timeout, empty result) is returned as `Err` and surfaced by the session
    /// as a `session-error` toast — it never crashes the worker.
    #[cfg(target_os = "macos")]
    fn transcribe_native(&mut self, samples: &[i16]) -> anyhow::Result<String> {
        if self.apple.is_none() {
            self.apple = Some(stt::apple_speech::AppleSpeechEngine::new(None)?);
        }
        match self.apple {
            Some(ref engine) => engine.transcribe(samples),
            // Unreachable: constructed just above, or the `?` returned early.
            None => Err(anyhow::anyhow!("Apple Speech engine unavailable")),
        }
    }

    /// Off macOS the `Native` slot is Windows Speech — a later task. Until then
    /// it returns a clear, non-crashing error so the user picks Parakeet.
    #[cfg(not(target_os = "macos"))]
    fn transcribe_native(&mut self, _samples: &[i16]) -> anyhow::Result<String> {
        Err(anyhow::anyhow!(
            "Apple Speech needs macOS. Choose Parakeet in Settings → Speech."
        ))
    }
}

/// A cloud selection may be revoked while preparing the WAV. Check again
/// at dispatch and release the lock before the HTTP request starts.
fn authorize_cloud_dispatch(settings: &Mutex<Settings>) -> anyhow::Result<()> {
    let current = settings.lock().unwrap_or_else(|p| p.into_inner());
    anyhow::ensure!(
        SttEngineKind::parse(&current.stt_engine) == SttEngineKind::Cloud,
        "Cloud transcription was turned off. Dictate again with the selected local engine."
    );
    Ok(())
}

impl AppStt {
    /// Send the utterance to Keebye's cloud transcription and wait for the
    /// text. Blocks the session thread, like every engine; the wait is bounded
    /// by [`stt::cloud::timeout_for`].
    fn transcribe_cloud(&mut self, samples: &[i16], language: &str) -> anyhow::Result<String> {
        use stt::cloud;
        let (base_url, token) = self
            .app
            .state::<crate::auth::AuthState>()
            .backend_session()
            .ok_or_else(|| anyhow::anyhow!("Sign in to use cloud transcription."))?;
        // Building the future prepares the WAV, but sends nothing until
        // the first poll, after the final consent check.
        let request = cloud::transcribe(
            cloud::client(),
            &base_url,
            &token,
            cloud::wav_16k_mono(samples),
            cloud::language_param(language),
            cloud::timeout_for(samples.len()),
        );
        tauri::async_runtime::block_on(async {
            authorize_cloud_dispatch(&self.settings)?;
            anyhow::ensure!(self.utterance.active(&self.app), utterance::CHANGED);
            request.await.map_err(|e| anyhow::anyhow!("{e}"))
        })
    }

    fn run(&mut self, samples: &[i16]) -> anyhow::Result<String> {
        self.translated = false;
        let caps = capabilities(&self.app);
        anyhow::ensure!(self.utterance.active(&self.app), utterance::CHANGED);
        let (auto_gain, kind, mut source) = {
            let settings = self.settings.lock().unwrap_or_else(|p| p.into_inner());
            let kind = speech_engine(&settings, caps).map_err(anyhow::Error::msg)?;
            (
                settings.auto_gain,
                kind,
                Recognition::from_engine(kind, &settings),
            )
        };

        let normalized;
        let samples: &[i16] = if auto_gain {
            normalized = gain::normalize(samples);
            &normalized
        } else {
            samples
        };

        // Diagnostic: when `KEEBYE_DUMP_AUDIO` is set, tee the exact (post-gain)
        // buffer that feeds the engine to a WAV so audio quality can be inspected
        // independently of the model. No-op unless the env var is set.
        maybe_dump_audio(samples);

        let text = match kind {
            SttEngineKind::Cloud => {
                if !capabilities(&self.app).cloud_stt {
                    anyhow::bail!(CLOUD_UNAVAILABLE);
                }
                self.transcribe_cloud(samples, &source.language)?
            }
            SttEngineKind::Native => self.transcribe_native(samples)?,
            _ => {
                let (text, translated) = self.recognize(kind, |engine| {
                    let text = engine.transcribe(samples)?;
                    Ok((text, engine.translated()))
                })?;
                self.translated = translated;
                text
            }
        };
        source.translated = self.translated;
        self.utterance.heard(source);
        Ok(text)
    }

    /// Word-timed transcription for [`Session::tick`], through the same gain
    /// stage and engine as [`AppStt::run`]. `None` when the effective engine
    /// is not loaded or cannot time its words (Apple Speech, Canary).
    fn run_words(&mut self, samples: &[i16]) -> anyhow::Result<Option<Vec<Word>>> {
        self.translated = false;
        let caps = capabilities(&self.app);
        if !self.utterance.active(&self.app) {
            return Ok(None);
        }
        let (auto_gain, kind, source) = {
            let settings = self.settings.lock().unwrap_or_else(|p| p.into_inner());
            let kind = speech_engine(&settings, caps).map_err(anyhow::Error::msg)?;
            if !supports_timed_words(kind) {
                return Ok(None);
            }
            (
                settings.auto_gain,
                kind,
                Recognition::from_engine(kind, &settings),
            )
        };
        let words = self.recognize(kind, |engine| {
            if auto_gain {
                engine.transcribe_words(&gain::normalize(samples))
            } else {
                engine.transcribe_words(samples)
            }
        })?;
        if words.is_some() {
            self.utterance.heard(source);
        }
        Ok(words)
    }
}

impl Stt for AppStt {
    fn translated(&self) -> bool {
        self.translated
    }
    fn translation_requested(&self) -> bool {
        // Speech settings are pinned through delivery by reserve_settings.
        self.settings
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .translate_to_english
    }
    fn transcribe_words(&mut self, samples: &[i16]) -> anyhow::Result<Option<Vec<Word>>> {
        self.run_words(samples)
    }
    fn transcribe(&mut self, samples: &[i16]) -> anyhow::Result<String> {
        self.run(samples)
    }
}

/// Utterance counter for the `KEEBYE_DUMP_AUDIO` diagnostic dump.
static AUDIO_DUMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// When `KEEBYE_DUMP_AUDIO` is set, write the exact 16 kHz mono i16 buffer that
/// feeds the STT engine to a WAV file, so audio-capture quality can be inspected
/// on its own (garbled output = model confusion vs. bad audio). The env var's
/// Use `1` for the profile's `debug/` directory or specify a directory.
/// Empty and disabled flags do not enable recording. Any errors are nonfatal.
fn maybe_dump_audio(samples: &[i16]) {
    let Some(val) = std::env::var_os("KEEBYE_DUMP_AUDIO") else {
        return;
    };
    let Some(dir) = diagnostic_dir(val, dirs::config_dir()) else {
        return;
    };
    if let Err(e) = std::fs::create_dir_all(&dir) {
        eprintln!(
            "keebye: KEEBYE_DUMP_AUDIO: cannot create {}: {e}",
            dir.display()
        );
        return;
    }
    let seq = AUDIO_DUMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let path = dir.join(format!(
        "utterance-{seq:04}-{}.wav",
        uuid::Uuid::new_v4().simple()
    ));
    match write_wav_16k_mono(&path, samples) {
        Ok(()) => eprintln!(
            "keebye: KEEBYE_DUMP_AUDIO: wrote {} ({} samples)",
            path.display(),
            samples.len()
        ),
        Err(e) => eprintln!(
            "keebye: KEEBYE_DUMP_AUDIO: cannot write {}: {e}",
            path.display()
        ),
    }
}

// Speech weights are shared, diagnostic speech recordings are private
// to this profile. Never fall back to writing audio into the working tree.
fn diagnostic_dir(value: std::ffi::OsString, config: Option<PathBuf>) -> Option<PathBuf> {
    if value.to_str().is_some_and(|s| {
        matches!(
            s.trim().to_ascii_lowercase().as_str(),
            "" | "0" | "false" | "off" | "no"
        )
    }) {
        return None;
    }
    if value == "1" {
        config.map(|base| base.join(settings::data_dir_name()).join("debug"))
    } else {
        Some(PathBuf::from(value))
    }
}

/// Write `samples` as a 16 kHz mono 16-bit PCM WAV, for the
/// [`maybe_dump_audio`] diagnostic.
fn write_wav_16k_mono(path: &Path, samples: &[i16]) -> std::io::Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
        .open(path)?
        .write_all(&stt::cloud::wav_16k_mono(samples))
}

/// [`Injector`] port over the clipboard-paste orchestrator.
struct AppInjector {
    app: AppHandle,
    utterance: Rc<Utterance>,
    settings: Arc<Mutex<Settings>>,
    /// Local dictation-history store; `None` if the DB failed to open (history
    /// silently disabled — dictation still works).
    history: Option<Arc<Db>>,
}

impl Injector for AppInjector {
    fn inject(
        &mut self,
        text: &str,
        metrics: Option<DictationMetrics>,
        history_enabled_at_start: bool,
    ) {
        self.insert(text, text, metrics, history_enabled_at_start);
    }

    fn inject_prose(
        &mut self,
        text: &str,
        metrics: Option<DictationMetrics>,
        history_enabled_at_start: bool,
    ) {
        // The space is part of what is pasted, not of what was said: history
        // keeps the sentence without it.
        let pasted = keebye_core::session::spaced_for_paste(text);
        self.insert(&pasted, text, metrics, history_enabled_at_start);
    }

    /// A spoken command: press its key. The secure-context check dictation
    /// uses runs first, so nothing is pressed into a password field or under
    /// secure input. History keeps `"[command] <word>"`, under the same
    /// rules as a dictation (on at the start and still on), and is never
    /// counted for words per minute.
    fn press(
        &mut self,
        command: keebye_core::voice_command::VoiceCommand,
        history_enabled_at_start: bool,
    ) {
        #[cfg(target_os = "macos")]
        let permit = self.utterance.take_command();
        let pane = self.utterance.take_pane();
        let Some((recording, source)) = self.source() else {
            return;
        };
        let initial_focus = match &pane {
            Some(pane) => pane::focus_info(&self.app, pane),
            None => focus::focus_info(),
        };
        let plan = plan_injection(&initial_focus, command.word);
        let outcome = match (plan, pane) {
            (InjectPlan::Skip, _) => InjectionOutcome::Skipped,
            (InjectPlan::Refuse { reason }, _) => {
                let _ = self.app.emit("inject-refused", ReasonPayload { reason });
                InjectionOutcome::Refused
            }
            (_, Some(pane)) => self.press_in_pane(&pane, command, recording, source.translated),
            (InjectPlan::PasteWhole | InjectPlan::PasteChunked { .. }, None) => {
                #[cfg(target_os = "macos")]
                let sent = crate::paste_key::press_key_checked(command.key, || {
                    let (account, guard) = permit?;
                    guard.recipient(command, |key| {
                        let auth = self.app.state::<crate::auth::AuthState>();
                        let still_configured = self
                            .settings
                            .lock()
                            .is_ok_and(|s| s.voice_commands && s.hotkey_enum() == key);
                        !source.translated
                            && still_configured
                            && recording.active(&self.app)
                            && auth.capabilities().agent_tools
                            && auth.task_session_epoch() == Some(account)
                    })
                });
                #[cfg(target_os = "windows")]
                let sent: Result<bool, crate::paste_key::PasteError> = Ok(false);
                match sent {
                    Ok(true) => InjectionOutcome::Inserted,
                    Ok(false) => {
                        let _ = self.app.emit("inject-refused", ReasonPayload {
                            reason: "Keebye couldn’t verify the same terminal session and command access. No key was pressed. Keep one terminal tab open and try again.".into(),
                        });
                        InjectionOutcome::Refused
                    }
                    Err(e) => {
                        eprintln!("keebye: voice command key press failed: {e:?}");
                        let _ = self.app.emit(
                            "session-error",
                            MessagePayload {
                                message: "Could not press the key. Check Accessibility access."
                                    .into(),
                            },
                        );
                        InjectionOutcome::Failed
                    }
                }
            }
        };
        if !recording.active(&self.app) {
            return;
        }
        if let Some(db) = &self.history {
            let mut record = db::NewDictation {
                metrics: None,
                text: keebye_core::voice_command::history_text(command),
                engine: source.engine.into(),
                language: source.language,
                translated: false,
                target_bundle: initial_focus.bundle_id,
            };
            let s = self.settings.lock().unwrap_or_else(|p| p.into_inner());
            let saved = record_session_history(
                db,
                &mut record,
                history_enabled_at_start,
                s.history_enabled,
                outcome,
            );
            drop(s);
            match saved {
                Ok(Some(_)) => {
                    let _ = self.app.emit("history-updated", ());
                }
                Ok(None) => {}
                Err(e) => eprintln!("keebye: failed to record dictation history: {e:#}"),
            }
        }
    }
}

impl AppInjector {
    fn source(&self) -> Option<(CapturePermit, Recognition)> {
        match self.utterance.finish(&self.app) {
            Ok(result) => Some(result),
            Err(reason) => {
                let _ = self.app.emit(
                    "inject-refused",
                    ReasonPayload {
                        reason: reason.into(),
                    },
                );
                None
            }
        }
    }

    /// Paste `pasted` into the focused app. Returns also which app that is.
    fn paste(&self, pasted: &str, recording: CapturePermit) -> (InjectionOutcome, Option<String>) {
        let (restore_clipboard, insert_mode) = {
            let s = self.settings.lock().unwrap_or_else(|p| p.into_inner());
            (s.restore_clipboard, InsertMode::parse(&s.insert_mode))
        };
        // The app that gets the words: the one in front, or a floating panel
        // above it. The plan, every check and history all mean this one.
        let to = focus::recipient();
        let target = FocusInfo {
            bundle_id: to.bundle_id.clone(),
            ..focus::focus_info()
        };
        let ready = || {
            // Snapshotting the clipboard or typing a long message can take
            // time. Stop if the application has changed in the meantime.
            may_continue(
                recording.active(&self.app) && to.unchanged(),
                focus::secure_input_active(),
            )
        };
        let app = self.app.clone();
        let outcome = injector::inject_while(
            pasted,
            target,
            to.pid(),
            restore_clipboard,
            insert_mode,
            &ready,
            &move |event| match event {
                InjectEvent::Refused { reason } => {
                    let _ = app.emit("inject-refused", ReasonPayload { reason });
                }
                InjectEvent::Fallback { rest } => {
                    let _ = app.emit("inject-fallback", FallbackPayload { rest });
                }
                InjectEvent::CopyReplaced => {
                    let _ = app.emit(
                        "session-error",
                        MessagePayload {
                            message: "Your copied item was replaced. Copy it again if you need it."
                                .into(),
                        },
                    );
                }
            },
        );
        (outcome, to.bundle_id)
    }

    /// Give `pasted` to the Keebye terminal of this recording or else to the
    /// focused app, and record `text` in history.
    fn insert(
        &mut self,
        pasted: &str,
        text: &str,
        metrics: Option<DictationMetrics>,
        history_enabled_at_start: bool,
    ) {
        let pane = self.utterance.take_pane();
        let Some((recording, source)) = self.source() else {
            return;
        };
        let (outcome, target_bundle) = self
            .type_in_pane(pane, pasted, recording)
            .unwrap_or_else(|| self.paste(pasted, recording));

        // A cancelled or paused recording is never saved.
        let history = self.history.as_ref();
        let mut saved = false;
        // Keep recovery history on insertion failure, but never count it as WPM.
        // Hold the settings lock through persistence so history-off cannot race a save.
        if let Some(db) = history.filter(|_| recording.active(&self.app)) {
            let settings_at_end = self.settings.lock().unwrap_or_else(|p| p.into_inner());
            let mut record = db::NewDictation {
                metrics,
                text: text.to_string(),
                engine: source.engine.into(),
                language: source.language,
                translated: source.translated,
                target_bundle,
            };
            let result = record_session_history(
                db,
                &mut record,
                history_enabled_at_start,
                settings_at_end.history_enabled,
                outcome,
            );
            drop(settings_at_end);
            match result {
                Ok(Some(_)) => {
                    saved = true;
                    let _ = self.app.emit("history-updated", ());
                }
                Ok(None) => {}
                Err(e) => eprintln!("keebye: failed to record dictation history: {e:#}"),
            }
        }
        match outcome {
            InjectionOutcome::Stopped(stop) => {
                let reason = stop.message(saved).into();
                let _ = self.app.emit("inject-refused", ReasonPayload { reason });
            }
            InjectionOutcome::Failed => {
                let message = not_inserted(saved).into();
                let _ = self.app.emit("session-error", MessagePayload { message });
            }
            _ => {}
        }
    }
}

/// Privacy and success decisions are kept testable without a native app handle.
fn record_session_history(
    db: &Db,
    record: &mut db::NewDictation,
    enabled_at_start: bool,
    enabled_at_end: bool,
    outcome: InjectionOutcome,
) -> anyhow::Result<Option<i64>> {
    if !enabled_at_start
        || !enabled_at_end
        || record.text.trim().is_empty()
        || matches!(
            outcome,
            InjectionOutcome::Refused
                | InjectionOutcome::Skipped
                | InjectionOutcome::Stopped(Stop::SecureInput)
        )
    {
        return Ok(None);
    }
    if outcome != InjectionOutcome::Inserted {
        record.metrics = None;
    }
    db.record(record).map(Some)
}

/// Save one transcript to the local history DB (no-op for empty text or when
/// the DB is unavailable) and tell the history window. Returns whether it was
/// really saved.
fn record_history(
    app: &AppHandle,
    history: Option<&Db>,
    text: &str,
    source: Recognition,
    target_bundle: Option<String>,
) -> bool {
    let Some(db) = history else {
        return false;
    };
    if text.trim().is_empty() {
        return false;
    }
    let record = db::NewDictation {
        metrics: None,
        text: text.to_string(),
        engine: source.engine.into(),
        language: source.language,
        translated: source.translated,
        target_bundle,
    };
    match db.record(&record) {
        Ok(_) => {
            let _ = app.emit("history-updated", ());
            true
        }
        Err(e) => {
            eprintln!("keebye: failed to record dictation history: {e:#}");
            false
        }
    }
}

/// The same focused-field checks apply to ordinary and directed dictation.
/// An unsuccessful handoff must never be routed to a different recipient.
struct AppDispatcher {
    app: AppHandle,
    utterance: Rc<Utterance>,
    settings: Arc<Mutex<Settings>>,
    history: Option<Arc<Db>>,
}

impl Dispatcher for AppDispatcher {
    fn dispatch(&mut self, text: &str, history_enabled_at_start: bool) -> Result<String, String> {
        let (permit, source) = self.utterance.finish(&self.app)?;
        match plan_injection(&focus::focus_info().away_from_the_cursor(), text) {
            InjectPlan::Skip => return Err("No speech detected. Try again.".to_string()),
            InjectPlan::Refuse { reason } => return Err(format!("Not sent: {reason}")),
            InjectPlan::PasteWhole | InjectPlan::PasteChunked { .. } => {}
        }
        let s = self.settings.lock().unwrap_or_else(|p| p.into_inner());
        if !s.factory_target {
            return Err("The draft shortcut is off. Nothing was sent.".into());
        }
        let destination = s.factory_destination;
        let translated = source.translated;
        if !permit.active(&self.app) {
            return Err(utterance::CHANGED.into());
        }
        if s.history_enabled && history_enabled_at_start {
            record_history(
                &self.app,
                self.history.as_deref(),
                text,
                source,
                Some("Factory".to_string()),
            );
        }
        drop(s);
        crate::assistant::dispatch(&self.app, permit, destination, text, translated)
    }
}

/// History "target" for a dictation that answered an agent's question.
const ASK_HISTORY_TARGET: &str = "Agent question";

/// [`Answerer`] port: ask by voice.
///
/// The secure-context rule is the same one dictation uses
/// ([`plan_injection`]): with a password field focused or secure input on,
/// nothing is returned and the question keeps waiting. No field needs to have
/// the cursor. An answer is saved to history only when history was on at the
/// recording's start and still is. A translation, or an answer whose start had
/// to wait for the microphone, waits for the user's approval, and the approved
/// text is saved.
///
/// While the answer is being recorded the desk holds the question, so it
/// cannot time out under the user's words. It can still go away: the user
/// dismisses it, or the agent hangs up. The answer then has nowhere to go.
/// It is not pasted (it was not dictation); `keebye_core::ask::orphaned`
/// says to tell the user and, with history on, to keep the words there.
struct AppAnswerer {
    app: AppHandle,
    utterance: Rc<Utterance>,
    settings: Arc<Mutex<Settings>>,
    history: Option<Arc<Db>>,
    desk: Arc<ask::Desk>,
}

impl Answerer for AppAnswerer {
    fn pending(&mut self) -> Option<ask_rules::Pending> {
        self.desk.waiting()
    }

    fn now_ms(&mut self) -> u64 {
        self.desk.pressed_ms()
    }

    fn hold(&mut self, question: QuestionId) {
        self.desk.hold(question);
    }

    fn release(&mut self, question: QuestionId) {
        self.desk.release(question);
    }

    fn answer(
        &mut self,
        question: QuestionId,
        text: &str,
        history_enabled_at_start: bool,
        start: Start,
    ) -> Result<String, String> {
        match plan_injection(&focus::focus_info().away_from_the_cursor(), text) {
            InjectPlan::Skip => {
                return Err("Nothing heard. The question is still waiting.".to_string())
            }
            InjectPlan::Refuse { reason } => return Err(format!("Not answered: {reason}")),
            InjectPlan::PasteWhole | InjectPlan::PasteChunked { .. } => {}
        }
        let text = text.trim();
        let (permit, source) = self.utterance.finish(&self.app)?;
        if let Some(draft) = ask::review::Draft::needed(text, source.translated, start) {
            let confirmation = draft.confirmation();
            let history = (history_enabled_at_start
                && lock_settings(&self.settings).history_enabled)
                .then_some(source);
            let staged = self
                .desk
                .stage_review(question, draft, history, || permit.active(&self.app));
            return match staged {
                Ok(()) => Ok(confirmation.into()),
                Err(review) => Err(self.app.state::<AppState>().keep_unsent(review).into()),
            };
        }
        let delivered = self.desk.answer(question, text);
        let s = self.settings.lock().unwrap_or_else(|p| p.into_inner());
        if !delivered {
            let save = || {
                record_history(
                    &self.app,
                    self.history.as_deref(),
                    text,
                    source,
                    Some(ASK_HISTORY_TARGET.to_string()),
                )
            };
            let message = ask_rules::orphaned(history_enabled_at_start, s.history_enabled, save);
            return Err(message.to_string());
        }
        if history_enabled_at_start && s.history_enabled {
            record_history(
                &self.app,
                self.history.as_deref(),
                text,
                source,
                Some(ASK_HISTORY_TARGET.to_string()),
            );
        }
        Ok("Answer sent ✓".to_string())
    }
}

/// [`Ui`] port: mirrors pill state and errors to the webview via events.
struct AppUi {
    app: AppHandle,
    phase: Arc<Mutex<PipelineSnapshot>>,
}

impl AppUi {
    fn publish(&self, snapshot: PipelineSnapshot) {
        *self.phase.lock().unwrap_or_else(|p| p.into_inner()) = snapshot;
        let _ = self.app.emit("pill-state", snapshot);
        emit_availability(&self.app);
    }
}

impl Ui for AppUi {
    fn set_state(&mut self, state: PillState) {
        self.publish(PipelineSnapshot::plain(pill_state_name(state)));
    }

    fn recording(&mut self, route: ask_rules::Destination) {
        let state = self.app.state::<AppState>();
        let snapshot = {
            let settings = state.settings.lock().unwrap_or_else(|p| p.into_inner());
            PipelineSnapshot::recording(route, &settings)
        };
        self.publish(snapshot);
    }

    fn error(&mut self, msg: &str) {
        let _ = self.app.emit(
            "session-error",
            MessagePayload {
                message: msg.to_string(),
            },
        );
    }

    fn notice(&mut self, msg: &str) {
        let _ = self.app.emit(
            "factory-sent",
            MessagePayload {
                message: msg.to_string(),
            },
        );
    }

    fn preview(&mut self, text: &str) {
        self.app.state::<AppState>().show_preview(text);
    }
}

/// [`Policy`] port: resolves per-utterance enhancement + dictionary from the
/// live settings and the frontmost app.
struct AppPolicy {
    app: AppHandle,
    settings: Arc<Mutex<Settings>>,
    utterance: Rc<Utterance>,
}

impl Policy for AppPolicy {
    fn preview_allowed(&mut self) -> bool {
        // Words on screen are words a bystander can read: never while the
        // system says a password is being typed.
        let wanted = self
            .settings
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .live_preview;
        wanted
            && !focus::secure_input_active()
            && !self.utterance.at_password(&self.app)
            && self.utterance.active(&self.app)
            && self.app.state::<AppState>().mic_gate.is_open()
    }

    fn context(&mut self) -> PipelineContext {
        // Normally long done. A read still running this late is abandoned and
        // the dictation is inserted as plain text rather than held up.
        let (reading, command_target) = self.utterance.terminal(TERMINAL_READ_GRACE);
        // This asks another app, so not while the settings are locked.
        let bundle = self.utterance.app_in_front();
        let settings = lock_settings(&self.settings);
        let caps = capabilities(&self.app);
        let (terminal_mode, voice_commands) =
            pro_switches(settings.terminal_mode, settings.voice_commands, caps);
        let enhancement_enabled = bundle
            .and_then(|bundle| settings.per_app_enhancement.get(&bundle).copied())
            .unwrap_or(settings.enhancement_default);
        // Both uses of the read have their own switch. The last argument of
        // `hints::names` is the seam for Factory project names: nothing here
        // asks Factory for them yet.
        let names = match &reading {
            Some(reading) if settings.recognition_hints => keebye_core::hints::names(
                &reading.place.projects,
                reading.place.branch.as_deref(),
                &[],
            ),
            _ => Vec::new(),
        };
        // Voice commands only need what runs there, not terminal mode.
        let command_target = command_target.filter(|_| voice_commands);
        let terminal = reading
            .filter(|_| terminal_mode)
            .map(|reading| reading.context);
        PipelineContext {
            enhancement_enabled,
            dictionary: settings.dictionary.clone(),
            voice_snippets: settings.voice_snippets.clone(),
            terminal,
            command_target,
            names,
            languages: written_languages(&settings, caps.canary),
        }
    }
}

/// Terminal mode and voice commands as they apply: each needs its setting and
/// Keebye Pro (`terminalMode`, `agentTools`). Off, a terminal gets plain
/// dictation and a spoken "send" is typed as a word.
fn pro_switches(
    terminal_mode: bool,
    voice_commands: bool,
    caps: crate::entitlements::Capabilities,
) -> (bool, bool) {
    (
        terminal_mode && caps.terminal_mode,
        voice_commands && caps.agent_tools,
    )
}

/// Mark the audio boundary on the hotkey thread before the worker checks the
/// mic. A cloud gesture starts fresh even if the previous one also used cloud.
fn begin_capture(settings: &Mutex<Settings>, gate: &MicGate) -> Option<gesture::Modifier> {
    let settings = settings.lock().unwrap_or_else(|p| p.into_inner());
    if SttEngineKind::parse(&settings.stt_engine) == SttEngineKind::Cloud {
        gate.begin_fresh();
    } else {
        gate.begin();
    }
    settings.factory_modifier_enum()
}

/// Clone the current settings, recovering the guard if the lock is poisoned.
fn lock_settings(settings: &Arc<Mutex<Settings>>) -> Settings {
    match settings.lock() {
        Ok(guard) => guard.clone(),
        Err(poisoned) => poisoned.into_inner().clone(),
    }
}

// ---------------------------------------------------------------------------
// Managed state + commands
// ---------------------------------------------------------------------------

/// Tauri-managed application state. Deliberately small: the heavy machinery
/// lives on background threads (see the module docs). This holds a
/// `Sender<TapMsg>` to a dedicated tap-controller thread that owns the `!Send`
/// [`TapHandle`] for the process lifetime and re-keys the hotkey on demand.
/// Result of a hotkey re-key, emitted as `hotkey-armed` so the settings window
/// can report a refusal instead of leaving a hopeful "Saved" on screen over a
/// hotkey that never installed.
#[derive(Clone, Serialize)]
pub struct HotkeyArmedPayload {
    /// The key the user asked for, as the `HotKey` variant name.
    pub requested: String,
    /// The key the tap is actually on now; `None` when no tap is installed.
    pub armed: Option<String>,
}

pub struct AppState {
    app: AppHandle,
    models: models::LocalModels,
    cleanup: cleanup::Cleanup,
    pub(crate) admission: Arc<Admission>,
    auth_ok: Arc<AtomicBool>,
    microphone_ok: AtomicBool,
    /// [`pane::at_password`] at the last look.
    password_prompt: AtomicBool,
    phase: Arc<Mutex<PipelineSnapshot>>,
    /// The microphone gate the capture pipe accumulates under. The session
    /// worker opens it at a recording's start; the hotkey tap marks the
    /// moment the key comes up on it. From then the capture keeps at most a
    /// short tail and stops by itself, so nothing said after release is
    /// captured even while the worker is still busy transcribing ahead.
    mic_gate: Arc<MicGate>,
    capture_generation: AtomicU64,
    preview_visible: Mutex<bool>,
    cmd_tx: Sender<WorkerMsg>,
    settings: Arc<Mutex<Settings>>,
    /// Why this launch began with default settings, for the setup window.
    settings_problem: Option<String>,
    /// Whether the global hotkey tap is currently installed. Shared with the
    /// tap-controller thread (an `Arc` clone), which updates it on every spawn
    /// attempt — including a re-key that finally succeeds after the user grants
    /// Accessibility.
    permissions_ok: Arc<AtomicBool>,
    installed_hotkey: Arc<Mutex<Option<HotKey>>>,
    capture_lease: keebye_core::hotkey_capture::CaptureLease,
    capture_clock: Instant,
    /// Master on/off for dictation, toggled from the tray. Shared with the
    /// hotkey-tap closure (via an `Arc` clone) so it can drop `Cmd`s while off.
    dictation_enabled: Arc<AtomicBool>,
    /// Sender to the tap-controller thread. `mpsc::Sender` is `Send` but not
    /// `Sync`, so it is wrapped in a `Mutex` to keep [`AppState`] `Sync`.
    tap_tx: Mutex<Sender<TapMsg>>,
    /// Last frontmost app bundle id that was **not** our own — sampled by the
    /// secure-input poll. Backs the settings "add current app" button: when that
    /// button is clicked, Keebye's own settings window is frontmost, so we hand
    /// back the app the user was in just before, not `com.keebye.app` itself.
    last_frontmost: Arc<Mutex<Option<String>>>,
    /// Local, on-device dictation-history store; `None` if the DB failed to open
    /// (history disabled, dictation unaffected). Shared with the session worker's
    /// injector, which records into it.
    history: Option<Arc<Db>>,
    /// Why there is no `history`, for the History and Settings windows.
    history_problem: Option<String>,
    /// Ask by voice: the waiting question and its loopback listener, on while
    /// `agents_can_ask` is on.
    ask: ask::Service,
}

impl AppState {
    /// The history database, when it opened (the dashboard's insights).
    pub(crate) fn history_db(&self) -> Option<Arc<Db>> {
        self.history.clone()
    }

    /// Takes words that have become too old out of its file. Rebuilding the file
    /// of a full month can take a moment, so nobody waits for it.
    pub(crate) fn prune_history(&self) {
        if let Some(db) = self.history_db() {
            tauri::async_runtime::spawn_blocking(move || {
                if let Err(e) = db.prune() {
                    eprintln!("keebye: could not clear old history ({e:#})");
                }
            });
        }
    }

    /// Why it did not, in the words of the History window.
    pub(crate) fn history_problem(&self) -> Option<String> {
        self.history_problem.clone()
    }

    /// The history database, or why it could not be opened. An isolated debug
    /// session has neither.
    fn saved_history(&self) -> Result<Option<&Db>, String> {
        match &self.history_problem {
            Some(problem) => Err(problem.clone()),
            None => Ok(self.history.as_deref()),
        }
    }

    /// Stop outstanding work before native model libraries leave the process.
    pub fn shutdown(&self) {
        self.dictation_enabled.store(false, Ordering::Release);
        self.ask_desk().keep_review();
        self.suspend_capture();
        self.ask.sync(false);
        self.models.close();
        self.cleanup.close();
        // Last, so that the time all this took already counts.
        injector::finish_restore();
    }

    /// The desk holding the question an agent may have waiting.
    pub(crate) fn ask_desk(&self) -> &Arc<ask::Desk> {
        self.ask.desk()
    }

    /// The question ended before this reply was approved. Keeps the words in
    /// history if it is on, and returns what the user is told.
    pub(crate) fn keep_unsent(&self, review: ask::review::Review) -> &'static str {
        let settings = self.settings.lock().unwrap_or_else(|p| p.into_inner());
        review.orphaned(settings.history_enabled, |source, text| {
            record_history(
                &self.app,
                self.history.as_deref(),
                text,
                source,
                Some(ASK_HISTORY_TARGET.to_string()),
            )
        })
    }

    pub(crate) fn save_reviewed_answer(&self, source: Recognition, text: &str) {
        if lock_settings(&self.settings).history_enabled {
            record_history(
                &self.app,
                self.history.as_deref(),
                text,
                source,
                Some(ASK_HISTORY_TARGET.to_string()),
            );
        }
    }

    pub(crate) fn end_hotkey_capture(&self, owner: keebye_core::hotkey_capture::CaptureOwner) {
        self.capture_lease.blur(owner, &self.admission);
    }
    fn expire_hotkey_capture(&self) {
        self.capture_lease.expire(
            self.capture_clock.elapsed().as_millis() as u64,
            &self.admission,
        );
    }
    /// A pause or account transition also affects an idle microphone. Keep
    /// the device suspended until the next permitted press, even if the
    /// user's preference normally keeps it warm.
    pub(crate) fn suspend_capture(&self) {
        self.stop_capture();
        self.ask_desk().cancel_review();
    }

    /// Nothing can be recorded for now. A reply that waits to be approved
    /// needs no microphone or shortcut and stays.
    fn stop_capture(&self) {
        // A stop already being decoded can no longer be dequeued by Cancel.
        // Invalidate it as well as a press waiting for the worker to start.
        self.capture_generation.fetch_add(1, Ordering::AcqRel);
        self.mic_gate.suspend();
        self.show_preview("");
        self.cancel_recording();
    }

    // A shutdown or account change can clear the preview on a different
    // thread while inference is in progress. Serialize that clear with the
    // last gate check and target only the recording window.
    fn show_preview(&self, text: &str) {
        let mut visible = self
            .preview_visible
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if text.is_empty() {
            if !*visible {
                return;
            }
        } else if !self.mic_gate.is_open()
            || !self
                .settings
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .live_preview
        {
            return;
        }
        let _ = self.app.emit_to(
            crate::windows::PILL,
            "live-preview",
            PreviewPayload {
                text: text.to_string(),
            },
        );
        *visible = !text.is_empty();
    }

    pub(crate) fn cancel_recording(&self) {
        if self.admission.admit(Cmd::Cancel) {
            // The session may still be decoding a preview on another thread.
            self.mic_gate.close();
            self.show_preview("");
            if self
                .cmd_tx
                .send(WorkerMsg(Cmd::Cancel, Gesture::Dictate, None))
                .is_err()
            {
                self.admission.release();
            }
        }
    }
    pub(crate) fn current_settings(&self) -> Settings {
        lock_settings(&self.settings)
    }

    pub(crate) fn speech_suggestion(&self) -> keebye_core::insights::Recommendation {
        let preferences = self.settings.lock().unwrap_or_else(|p| p.into_inner());
        keebye_core::insights::recommend_engine(&preferences.languages, &preferences.use_cases)
    }

    pub(crate) fn allows_destination(&self, destination: settings::FactoryDestination) -> bool {
        if !self.auth_ok.load(Ordering::Acquire) || !self.dictation_enabled() || !ax_trusted() {
            return false;
        }
        let settings = self.settings.lock().unwrap_or_else(|p| p.into_inner());
        settings.factory_target && settings.factory_destination == destination
    }

    /// The most a voice task may do without a second confirmation.
    /// Read by `factory_tasks::tasks_start`.
    pub(crate) fn task_autonomy_cap(&self) -> String {
        lock_settings(&self.settings).task_autonomy_cap.clone()
    }

    /// Which coding agent AI Factory prefers (`"auto"`, `"claude"`, `"codex"`).
    /// Read by `factory_tasks` when composing and for `tasks_agents`.
    pub(crate) fn task_agent(&self) -> String {
        lock_settings(&self.settings).task_agent.clone()
    }

    fn permissions_ok(&self) -> bool {
        self.permissions_ok.load(Ordering::Relaxed)
    }

    /// The best bundle id to attach a per-app enhancement override to: the
    /// current frontmost app if it isn't Keebye, else the last non-Keebye app we
    /// saw (so the settings window being frontmost doesn't capture our own id).
    fn frontmost_for_override(&self) -> Option<String> {
        match focus::frontmost_bundle_id() {
            Some(b) if !settings::is_own_app(&b) => Some(b),
            _ => self
                .last_frontmost
                .lock()
                .map(|g| g.clone())
                .unwrap_or(None),
        }
    }

    /// Request the tap controller re-key the global hotkey. Best-effort: a send
    /// failure only happens if the controller thread is gone (process exiting).
    fn rekey(&self, key: HotKey) {
        if let Ok(tx) = self.tap_tx.lock() {
            queue_rekey(&tx, key);
        }
    }

    /// Copy the most recent saved dictation back onto the clipboard and return
    /// its text (best-effort; `None` if history is empty/unavailable). Shared by
    /// the tray "Copy Last Dictation" item and the `history_recover_last` command.
    pub fn recover_last_to_clipboard(&self) -> Option<String> {
        let latest = self.history.as_ref()?.latest().ok().flatten()?;
        pasteboard::set_plain_text(&latest.text);
        Some(latest.text)
    }

    /// Whether dictation is currently enabled (tray checkbox).
    pub fn dictation_enabled(&self) -> bool {
        self.dictation_enabled.load(Ordering::Relaxed)
    }

    /// Whether first-run onboarding has completed (drives showing the wizard).
    pub fn onboarding_done(&self) -> bool {
        lock_settings(&self.settings).onboarding_done
    }

    /// Enable/disable dictation. When disabled the hotkey tap drops incoming
    /// `Cmd`s, so the hotkey does nothing until re-enabled.
    pub fn set_dictation_enabled(&self, enabled: bool) {
        self.dictation_enabled.store(enabled, Ordering::Release);
        if !enabled {
            self.suspend_capture();
        }
        self.prepare_model();
        self.prepare_cleanup(false);
        crate::tray::sync_enabled(&self.app, enabled);
        emit_availability(&self.app);
    }
}

/// Home can resume the same paused session as the tray. This only enables
/// the shortcut. It never simulates a press or requests microphone access.
#[tauri::command]
pub fn resume_dictation(
    webview: tauri::Webview,
    state: tauri::State<'_, AppState>,
) -> Result<(), String> {
    crate::windows::only_from(
        webview.label(),
        crate::windows::SETTINGS,
        "Resume dictation from Home.",
    )?;
    if !state.auth_ok.load(Ordering::Acquire)
        || state
            .app
            .state::<crate::auth::AuthState>()
            .session_epoch()
            .is_none()
    {
        return Err("Sign in before resuming dictation.".into());
    }
    if !state.dictation_enabled() {
        state.set_dictation_enabled(true);
    }
    Ok(())
}

/// Check a proposed spelling locally, without changing settings or history.
#[tauri::command]
pub fn preview_correction(
    text: String,
    heard: String,
    written: String,
) -> Result<Vec<String>, String> {
    dictionary::preview(&text, heard, written)
}

/// Read the current settings (for onboarding / settings UI in Chunk 5).
#[tauri::command]
pub fn get_settings(state: tauri::State<'_, AppState>) -> Settings {
    state.current_settings()
}

/// What to tell the user when the saved settings could not be read at launch.
#[tauri::command]
pub fn settings_problem(state: tauri::State<'_, AppState>) -> Option<String> {
    state.settings_problem.clone()
}

/// Validate without saving; Settings saves run this same Rust policy.
#[tauri::command]
pub fn validate_custom_hotkey(hotkey: settings::CustomHotkey) -> Result<(), String> {
    hotkey.chord().map(|_| ())
}

#[tauri::command]
pub fn hotkey_status(state: tauri::State<'_, AppState>) -> HotkeyArmedPayload {
    HotkeyArmedPayload {
        requested: state.current_settings().hotkey_enum().id(),
        armed: (*lock_installed(&state.installed_hotkey)).map(HotKey::id),
    }
}

/// Reserve idle shortcut capture for a focused Settings or setup window.
/// Release requires its returned ID, even after losing focus.
#[tauri::command]
pub fn set_hotkey_capture(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, AppState>,
    active: bool,
    lease: Option<u32>,
) -> Result<Option<u32>, String> {
    let owner = crate::windows::capture_owner(window.label())
        .ok_or("Shortcut capture is available only in Settings or setup")?;
    if !active {
        let id = lease.ok_or("A shortcut capture ID is required")?;
        state.capture_lease.end(owner, id, &state.admission);
        return Ok(None);
    }
    if !window
        .is_focused()
        .map_err(|_| "Could not check window focus")?
    {
        return Err("Focus this window before recording a shortcut".into());
    }
    state.expire_hotkey_capture();
    let id = state
        .capture_lease
        .begin(
            owner,
            state.capture_clock.elapsed().as_millis() as u64,
            &state.admission,
        )
        .ok_or("Wait until dictation is idle before recording a shortcut")?;
    // A blur can arrive between the first focus check and reserving admission.
    if !window.is_focused().unwrap_or(false) {
        state.capture_lease.end(owner, id, &state.admission);
        return Err("Focus this window before recording a shortcut".into());
    }
    Ok(Some(id))
}

/// Whether the global hotkey tap is installed (Accessibility trust granted).
#[tauri::command]
pub fn permissions_ok(state: tauri::State<'_, AppState>) -> bool {
    state.permissions_ok()
}

/// Persist a whole new [`Settings`] object (settings/onboarding UI).
///
/// Validates the hotkey, writes to disk, updates the shared live settings (read
/// by [`AppPolicy`] / [`AppInjector`] on the next utterance — no restart needed
/// for enhancement / dictionary / restore-clipboard), and re-keys the tap when
/// it is not already installed on the requested key.
///
/// Called on every change from the settings window, so it must stay cheap and
/// free of surprises: it never starts a model download. Fetching the STT model
/// is an explicit user action (`start_model_download`).
#[tauri::command]
pub fn set_settings(
    app: AppHandle,
    state: tauri::State<'_, AppState>,
    new: Settings,
    expected: Option<Settings>,
) -> Result<(), String> {
    let caps = capabilities(&app);
    let (old, prepare_model) = {
        let mut guard = state.settings.lock().unwrap_or_else(|p| p.into_inner());
        let old = persist_settings_update(
            &mut guard,
            &new,
            expected.as_ref(),
            caps,
            &state.admission,
            |value| settings::save(value).map_err(|e| format!("{e:#}")),
        )?;
        // Compare with the normalized settings actually saved.
        let prepare = should_prepare_model(&old, &guard, caps);
        (old, prepare)
    };
    // The switch means only the second shortcut. Running tasks go on.
    if old.factory_target && !new.factory_target {
        crate::assistant::forget_drafts(&app);
    }
    if old.agents_can_ask != new.agents_can_ask {
        state.ask.sync(new.agents_can_ask);
    }
    audio::set_idle_release(new.mic_idle_release);
    crate::local_agents::set_voice_alerts(new.task_voice_alerts);
    if old.polish_mode != new.polish_mode {
        state.prepare_cleanup(true);
    }
    if prepare_model {
        state.prepare_model();
    }
    #[cfg(target_os = "macos")]
    if chose_apple_speech(Some(&old), &new) {
        stt::apple_speech::warm_up();
    }
    if old.live_preview && !new.live_preview {
        state.show_preview("");
    }
    if old.hotkey_enum() != new.hotkey_enum() {
        state.cancel_recording();
    }
    state.rekey(new.hotkey_enum());
    // The settings mutex was dropped above; listeners may immediately re-query.
    let _ = app.emit("settings-changed", ());
    Ok(())
}

/// Caller holds the settings mutex across comparison, validation, and persistence.
/// Omitted expectations retain compatibility with older IPC callers.
fn persist_settings_update(
    current: &mut Settings,
    new: &Settings,
    expected: Option<&Settings>,
    caps: crate::entitlements::Capabilities,
    admission: &Admission,
    persist: impl FnOnce(&Settings) -> Result<(), String>,
) -> Result<Settings, String> {
    if expected.is_some_and(|expected| expected != current) {
        return Err(
            "Settings conflict: settings changed in another window. Reload and retry your changes."
                .into(),
        );
    }
    let mut new = new.clone();
    new.prepare_speech_change(current)?;
    new.validate_hotkey()?;
    if !matches!(new.task_agent.as_str(), "auto" | "claude" | "codex") {
        return Err("Choose Automatic, Claude Code or Codex for coding tasks.".into());
    }
    if !matches!(new.task_autonomy_cap.as_str(), "read" | "edit")
        || new
            .easy_start_tasks
            .iter()
            .any(|task| !matches!(task.autonomy.as_str(), "read" | "edit"))
    {
        return Err("Choose read-only access or local edits for coding tasks.".into());
    }
    if !settings::ACCEPTED_FACTORY_MODIFIERS.contains(&new.factory_modifier.as_str()) {
        return Err(format!(
            "unknown Factory modifier: {}",
            new.factory_modifier
        ));
    }
    dictionary::validate_update(&current.dictionary, &new.dictionary)?;
    keebye_core::snippets::validate(&new.voice_snippets)?;
    validate_premium_change(current, &new, caps)?;
    // The trigger is latched at key-down. Never change its destination or
    // transcription mode behind the user's back between key-down and paste.
    // Cloud consent and the handoff switch can always be revoked immediately.
    let old_engine = SttEngineKind::parse(&current.stt_engine);
    let next_engine = SttEngineKind::parse(&new.stt_engine);
    let leaving_cloud = old_engine == SttEngineKind::Cloud && next_engine != SttEngineKind::Cloud;
    let changes_speech = old_engine != next_engine
        || current.stt_language != new.stt_language
        || current.translate_to_english != new.translate_to_english
        || current.languages != new.languages;
    let changes_target = new.factory_target
        && (!current.factory_target
            || current.factory_destination != new.factory_destination
            || current.task_agent != new.task_agent);
    let _reservation = if changes_target || (changes_speech && !leaving_cloud) {
        Some(admission.reserve_settings().ok_or(
            "Finish or cancel the current dictation before changing its language, model or destination.",
        )?)
    } else {
        None
    };
    persist(&new)?;
    Ok(std::mem::replace(current, new))
}

/// Bundle id to attach a per-app enhancement override to (settings "add current
/// app" button). Never returns Keebye's own bundle id: when the settings window
/// is frontmost we hand back the last non-Keebye app instead, so the override
/// targets the app the user actually dictates into.
#[tauri::command]
pub fn current_frontmost_bundle(state: tauri::State<'_, AppState>) -> Option<String> {
    state.frontmost_for_override()
}

// ---------------------------------------------------------------------------
// Dictation history (local SQLite; text-only; 30-day retention)
// ---------------------------------------------------------------------------

/// Most-recent dictations first. `limit` is clamped to [1, 500]. The error says
/// why history storage is unavailable.
#[tauri::command]
pub fn history_list(
    state: tauri::State<'_, AppState>,
    limit: i64,
    offset: i64,
) -> Result<Vec<db::Dictation>, String> {
    match state.saved_history()? {
        Some(db) => db
            .list(limit.clamp(1, 500), offset.max(0))
            .map_err(|e| format!("{e:#}")),
        None => Ok(Vec::new()),
    }
}

/// Weighted capture speed over measured history retained in the last 30 days,
/// and what else of the account is in its file.
#[tauri::command]
pub fn history_stats(
    state: tauri::State<'_, AppState>,
    auth: tauri::State<'_, crate::auth::AuthState>,
) -> Result<db::HistoryStats, String> {
    let recording_enabled = lock_settings(&state.settings).history_enabled;
    match &state.history {
        Some(db) => db
            .stats(recording_enabled)
            .and_then(|mut stats| {
                if let Some(account) = auth.account_key() {
                    (stats.chats, stats.runs) = db.keeps(&account)?;
                }
                Ok(stats)
            })
            .map_err(|e| format!("{e:#}")),
        None => Ok(db::HistoryStats {
            problem: state.history_problem.clone(),
            ..db::HistoryStats::unavailable(recording_enabled)
        }),
    }
}

/// Substring search over saved dictations, newest first (clamped to 500).
/// Async to stay off the main thread: a very full month takes a moment to read.
#[tauri::command]
pub async fn history_search(
    state: tauri::State<'_, AppState>,
    query: String,
) -> Result<Vec<db::Dictation>, String> {
    match state.saved_history()? {
        Some(db) => db.search(&query, 500).map_err(|e| format!("{e:#}")),
        None => Ok(Vec::new()),
    }
}

/// Delete one saved dictation by id. Returns whether the file is rid of its
/// words too (see [`Db::delete`]).
#[tauri::command]
pub fn history_delete(
    app: AppHandle,
    state: tauri::State<'_, AppState>,
    id: i64,
) -> Result<bool, String> {
    let Some(db) = state.saved_history()? else {
        return Ok(true);
    };
    let cleaned = db.delete(id).map_err(|e| format!("{e:#}"))?;
    let _ = app.emit("history-updated", ());
    Ok(cleaned)
}

/// Delete all saved dictations. Answers like [`history_delete`].
#[tauri::command]
pub fn history_clear(app: AppHandle, state: tauri::State<'_, AppState>) -> Result<bool, String> {
    let Some(db) = state.saved_history()? else {
        return Ok(true);
    };
    let cleaned = db.clear().map_err(|e| format!("{e:#}"))?;
    let _ = app.emit("history-updated", ());
    Ok(cleaned)
}

/// Copy the most recent dictation back onto the clipboard ("recover last") and
/// return its text, or `None` if there is no history.
#[tauri::command]
pub fn history_recover_last(state: tauri::State<'_, AppState>) -> Option<String> {
    state.recover_last_to_clipboard()
}

/// Current mic + accessibility grant state (onboarding / settings live status).
///
/// On Windows this reports whether Keebye may attempt capture. There is
/// no separate Accessibility grant. WASAPI still has to open the device.
#[tauri::command]
pub async fn permissions_status() -> PermissionsStatus {
    #[cfg(target_os = "macos")]
    let microphone = tauri_plugin_macos_permissions::check_microphone_permission().await;
    #[cfg(target_os = "windows")]
    let microphone = windows_microphone::available();
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let microphone = true;

    PermissionsStatus {
        microphone,
        accessibility: ax_trusted(),
    }
}

/// Request microphone access on macOS, or open the microphone privacy
/// settings on Windows after an explicit click.
#[tauri::command]
pub async fn request_microphone() -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        tauri_plugin_macos_permissions::request_microphone_permission().await
    }
    #[cfg(target_os = "windows")]
    {
        tauri_plugin_opener::open_url("ms-settings:privacy-microphone", None::<&str>).map_err(
            |_| "Open Windows Settings and search for Microphone privacy settings.".to_owned(),
        )
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        Ok(())
    }
}

/// An enabled AX switch can still mean only a subset of applications.
/// Check the scope when asked, off the high-frequency availability watcher.
#[cfg(target_os = "macos")]
#[tauri::command]
pub fn insertion_access() -> &'static str {
    crate::paste_key::insertion_access()
}

/// Open the Accessibility pane in System Settings. macOS
/// shows the pane; the grant is then observed by polling [`permissions_status`].
/// No-op on Windows (no Accessibility equivalent).
#[tauri::command]
pub async fn request_accessibility(typing: Option<bool>) -> Result<(), String> {
    #[cfg(not(target_os = "macos"))]
    let _ = typing;
    #[cfg(target_os = "macos")]
    {
        // Register with macOS even on first use. Later trust requests can be silent.
        if !ax_trusted() {
            tauri_plugin_macos_permissions::request_accessibility_permission().await;
        } else if typing == Some(true) {
            // A working event tap does not mean macOS will let us type.
            crate::paste_key::request_posting();
        }
        if crate::paste_key::insertion_access() != "granted" {
            tauri_plugin_opener::open_url(
                "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility",
                None::<&str>,
            )
            .map_err(|_| "Open System Settings → Privacy & Security → Accessibility.".to_owned())?;
        }
    }
    Ok(())
}

/// Diagnose an unarmed listener without prompting or treating every key as a conflict.
#[cfg(target_os = "macos")]
#[tauri::command]
pub async fn shortcut_access() -> &'static str {
    if !ax_trusted() {
        "accessibility"
    } else if !tauri_plugin_macos_permissions::check_input_monitoring_permission().await {
        "monitoring"
    } else {
        "retry"
    }
}

#[cfg(target_os = "macos")]
#[tauri::command]
pub async fn open_input_monitoring() -> Result<(), String> {
    tauri_plugin_macos_permissions::request_input_monitoring_permission().await
}

/// Enable/disable launch-at-login via the autostart plugin.
#[tauri::command]
pub fn set_autostart(app: AppHandle, enabled: bool) -> Result<(), String> {
    let manager = app.autolaunch();
    let result = if enabled {
        manager.enable()
    } else {
        manager.disable()
    };
    result.map_err(|e| e.to_string())
}

/// Whether launch-at-login is currently enabled.
#[tauri::command]
pub fn get_autostart(app: AppHandle) -> Result<bool, String> {
    app.autolaunch().is_enabled().map_err(|e| e.to_string())
}

/// Start (or resume) the background model download, emitting `model-progress`
/// while running and `model-download-done` / `model-download-error` at the end.
/// Returns immediately; the download runs on the async runtime. Downloads into
/// [`model_dir_for`] the selected precision — the exact directory the STT engine
/// loads from when that selection is permitted.
///
/// Settings calls this for the stored selection; a single-flight guard prevents
/// duplicate downloads. Pill/onboarding use the effective-model APIs instead.
/// When the selected model is present, emits `model-download-done` immediately.
#[tauri::command]
pub fn start_model_download(app: AppHandle, model: String) -> Result<(), String> {
    let selected = app.state::<AppState>().current_settings();
    let kind = requested_download_kind(
        &selected.stt_engine,
        capabilities(&app).canary,
        false,
        &model,
    )?;
    start_download_for_kind(app, kind)
}

/// Explicit onboarding download for the engine dictation will actually execute.
/// A retained premium preference is never changed by this command.
#[tauri::command]
pub fn start_effective_model_download(app: AppHandle, model: String) -> Result<(), String> {
    let selected = app.state::<AppState>().current_settings();
    let caps = capabilities(&app);
    speech_engine(&selected, caps)?;
    let kind = requested_download_kind(&selected.stt_engine, caps.canary, true, &model)?;
    start_download_for_kind(app, kind)
}

/// Check only the current on-device speech model. Selecting a model or
/// requesting a checksum never grants permission to fetch a replacement.
#[tauri::command]
pub async fn verify_speech_model(app: AppHandle, model: String) -> Result<&'static str, String> {
    let events = app.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        if !state.auth_ok.load(Ordering::Acquire) {
            return Err("Sign in to check model files.".to_owned());
        }
        let reservation = maintenance::reserve_verification(&state.admission)?;
        emit_availability(&app);
        let selected = state.current_settings();
        let caps = capabilities(&app);
        speech_engine(&selected, caps)?;
        let kind = requested_download_kind(&selected.stt_engine, caps.canary, true, &model)?;
        let (Some(dir), Some(manifest)) = (model_dir_for_kind(kind), kind.download_manifest())
        else {
            return Err("Choose a downloaded speech model.".to_owned());
        };
        let guard = maintenance::claim(
            &maintenance::FILES,
            maintenance::Operation::Verify,
            dir.clone(),
        )?
        .ok_or("Another model operation is in progress.")?;
        if !model_fetch::manifest_present(&dir, &manifest) {
            return Err("Download the speech model before checking it.".to_owned());
        }
        let good = model_fetch::verify_installed_files(&dir, &manifest)
            .map_err(|_| "Could not read the speech model files.")?;
        guard.verified(good);
        if !good {
            // A warm-up may still be loading this model. Evict it before
            // allowing another recording or an explicit repair.
            state.models.discard(kind);
            drop(guard);
            drop(reservation);
            let _ = app.emit("model-status", model_status());
            return Ok("damaged");
        }
        Ok("verified")
    })
    .await;
    // A check can begin and end between availability polls. Always unpin
    // Home after the reservation drops, including on an I/O failure.
    emit_availability(&events);
    result.map_err(|_| "Could not finish the model check.")?
}

fn requested_download_kind(
    setting: &str,
    canary: bool,
    effective: bool,
    requested: &str,
) -> Result<SttEngineKind, String> {
    let kind = if effective {
        effective_engine(setting, canary)
    } else {
        SttEngineKind::parse(setting)
    };
    if kind.is_canary() && !canary {
        return Err("Canary requires Pro. Select Parakeet to download a Free model.".into());
    }
    // A window can still show the previous selection when a preference
    // or entitlement has just changed. Consent belongs to the shown model.
    // A malformed legacy key can resolve to the default engine for
    // dictation. It cannot grant consent to a stored-selection download.
    if requested != model_name(kind) || (!effective && requested != setting) {
        return Err("Your speech model changed. Check your selection and try again.".into());
    }
    Ok(kind)
}

fn start_download_for_kind(app: AppHandle, kind: SttEngineKind) -> Result<(), String> {
    // Recheck a premium snapshot in case capabilities changed before dispatch.
    let caps = capabilities(&app);
    if kind.is_canary() && !caps.canary {
        return Err("Canary requires Pro. Retry to use the current Free fallback.".into());
    }
    if kind == SttEngineKind::Cloud && !caps.cloud_stt {
        return Err(CLOUD_UNAVAILABLE.into());
    }
    if model_status_for_kind(kind).status == "ready" {
        app.state::<AppState>().prepare_model();
        let _ = app.emit("model-status", model_status());
        let _ = app.emit(
            "model-download-done",
            ModelStatusPayload::ready(model_name(kind)),
        );
        return Ok(());
    }
    spawn_download_if_needed(app, kind)
}

/// Query-only LLM lifecycle; never treats stored preferences as download consent.
#[tauri::command]
pub fn llm_model_status() -> ModelStatusPayload {
    let present = model_fetch::llm_model_present(&resolve_llm_model_dir());
    if present {
        ModelStatusPayload::ready(LLM_MODEL)
    } else if LLM_DOWNLOADING.load(Ordering::Acquire) {
        ModelStatusPayload::downloading(LLM_MODEL)
    } else {
        ModelStatusPayload::error(
            LLM_MODEL,
            "Polish model is not downloaded. Click Download polish model to start or retry.",
        )
    }
}

/// Where the resident cleanup model is: `"off" | "loading" | "ready" |
/// "failed"` (`crate::polish::state`). Settings rechecks on `llm-polish-changed`.
#[tauri::command]
pub fn llm_polish_status() -> &'static str {
    crate::polish::state().as_str()
}

/// Stored-selection model lifecycle for Settings, including selected-model progress.
/// Pill/onboarding query `effective_model_status` so retained premium preferences
/// do not override the Free fallback's readiness. An absent idle model reports
/// an actionable `error`; only that model's active download reports `downloading`.
#[tauri::command]
pub fn model_status() -> ModelStatusPayload {
    model_status_for_kind(current_engine_kind())
}

const CLOUD_UNAVAILABLE: &str =
    "Cloud dictation is unavailable. Choose an on-device engine in Settings → Speech.";

/// Dictation/onboarding readiness follows the same access checks as inference.
#[tauri::command]
pub fn effective_model_status(app: AppHandle) -> ModelStatusPayload {
    let selected = app.state::<AppState>().current_settings();
    effective_status_with(&selected, capabilities(&app), model_status_for_kind)
}

/// Losing access to a translation engine cannot turn a translation into
/// same-language dictation, even for a live preview or a model download.
fn speech_engine(
    settings: &Settings,
    caps: crate::entitlements::Capabilities,
) -> Result<SttEngineKind, &'static str> {
    let kind = effective_engine(&settings.stt_engine, caps.canary);
    if kind == SttEngineKind::Cloud && !caps.cloud_stt {
        return Err(CLOUD_UNAVAILABLE);
    }
    #[cfg(not(target_os = "macos"))]
    if kind == SttEngineKind::Native {
        return Err("Choose Parakeet or Canary on Windows.");
    }
    if settings.translate_to_english && !kind.is_canary() {
        return Err(
            "English translation needs Pro. Check your plan in Account, or turn off Translate into English in Settings → Speech.",
        );
    }
    if kind.is_canary() {
        let source = stt::canary::source_language(&settings.stt_language)
            .ok_or("Choose a supported spoken language in Settings.")?;
        if settings.translate_to_english && source == "en" {
            return Err("Choose a non-English source or turn off translation.");
        }
    }
    Ok(kind)
}

fn should_prepare_model(
    old: &Settings,
    saved: &Settings,
    caps: crate::entitlements::Capabilities,
) -> bool {
    old.stt_engine != saved.stt_engine
        || old.translate_to_english != saved.translate_to_english
        // A bad imported source prevented warmup. A normal switch between
        // supported Canary languages can keep using the resident engine.
        || (old.stt_language != saved.stt_language
            && speech_engine(old, caps).is_err()
            && speech_engine(saved, caps).is_ok())
}

/// Whether Apple Speech has just become the engine. At launch there is no
/// `old` one.
#[cfg(any(target_os = "macos", test))]
fn chose_apple_speech(old: Option<&Settings>, new: &Settings) -> bool {
    let native = |s: &Settings| SttEngineKind::parse(&s.stt_engine) == SttEngineKind::Native;
    native(new) && !old.is_some_and(native)
}

fn effective_status_with(
    settings: &Settings,
    caps: crate::entitlements::Capabilities,
    query: impl FnOnce(SttEngineKind) -> ModelStatusPayload,
) -> ModelStatusPayload {
    match speech_engine(settings, caps) {
        Ok(kind) => query(kind),
        Err(message) => ModelStatusPayload {
            reason: Some("configuration"),
            ..ModelStatusPayload::error(
                model_name(SttEngineKind::parse(&settings.stt_engine)),
                message,
            )
        },
    }
}

fn model_status_for_kind(kind: SttEngineKind) -> ModelStatusPayload {
    let (Some(dir), Some(manifest)) = (model_dir_for_kind(kind), kind.download_manifest()) else {
        return ModelStatusPayload::ready(model_name(kind));
    };
    let present = model_fetch::manifest_present(&dir, &manifest);
    let mut status = maintenance::status(&maintenance::FILES, model_name(kind), &dir, present);
    if status.status == "downloading" {
        status.pct = selected_progress(
            &dir,
            MODEL_PROGRESS
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .as_ref(),
        );
    }
    status
}

fn selected_progress(selected: &Path, progress: Option<&(PathBuf, u8)>) -> Option<u8> {
    progress
        .filter(|(dir, _)| dir == selected)
        .map(|(_, pct)| *pct)
}

fn model_download_requested(present: bool, explicit: bool) -> bool {
    !present && explicit
}

fn model_status_for(model: &'static str, present: bool, downloading: bool) -> ModelStatusPayload {
    if present {
        ModelStatusPayload::ready(model)
    } else if downloading {
        ModelStatusPayload::downloading(model)
    } else {
        ModelStatusPayload {
            reason: Some("missing"),
            ..ModelStatusPayload::error(
                model,
                "Selected speech model is not downloaded. Open Settings and click Download to start or retry.",
            )
        }
    }
}

/// Spawn the model download in the background unless one is already in flight.
/// Requests for the active model share its progress. A different model
/// needs an explicit retry when the slot is free. Emits `model-status`, `model-progress`,
/// `model-download-done`, and `model-download-error` throughout.
///
/// A transient first-launch network blip self-heals: the download is retried
/// with deterministic exponential backoff until too many tries in a row bring
/// nothing ([`model_fetch::Tries`]). Because `download_model` resumes partials
/// (`.partial` + HTTP `Range`), each retry continues rather than restarting. The
/// pill stays in `downloading` between attempts; only the *final* failure emits
/// `model-status: error` + `model-download-error`.
fn spawn_download_if_needed(app: AppHandle, kind: SttEngineKind) -> Result<(), String> {
    if kind.is_canary() && !capabilities(&app).canary {
        return Err("Canary requires Pro. Retry to use the current Free fallback.".into());
    }
    let (Some(dest), Some(manifest)) = (model_dir_for_kind(kind), kind.download_manifest()) else {
        return Ok(());
    };
    let Some(guard) = maintenance::claim(
        &maintenance::FILES,
        maintenance::Operation::Download,
        dest.clone(),
    )?
    else {
        return Ok(());
    };
    *MODEL_PROGRESS.lock().unwrap_or_else(|p| p.into_inner()) = Some((dest.clone(), 0));
    crate::model_progress::TRACKER.begin(model_name(kind));
    tauri::async_runtime::spawn(async move {
        // Keep the slot across retries and release it even if the task unwinds.
        let guard = guard;

        let mut tries = model_fetch::Tries::new(&manifest, &dest);
        loop {
            if kind.is_canary() && !capabilities(&app).canary {
                crate::model_progress::TRACKER.fail(model_name(kind));
                drop(guard);
                let _ = app.emit(
                    "model-download-error",
                    ModelStatusPayload::error(
                        model_name(kind),
                        "Canary requires Pro. Retry with a free model.",
                    ),
                );
                return;
            }
            // Keep the pill in "downloading" (not dead) at the start of every
            // attempt — including retries after a transient failure.
            let _ = app.emit("model-status", model_status());
            let progress_dest = dest.clone();
            let report = crate::model_progress::reporter(app.clone(), model_name(kind));
            let on_progress = move |pct, bytes, total| {
                *MODEL_PROGRESS.lock().unwrap_or_else(|p| p.into_inner()) =
                    Some((progress_dest.clone(), pct));
                report(pct, bytes, total);
            };
            match model_fetch::download_model(&manifest, &dest, on_progress).await {
                Ok(()) => {
                    guard.verified(true);
                    crate::model_progress::TRACKER.finish(model_name(kind));
                    drop(guard);
                    if let Some(state) = app.try_state::<AppState>() {
                        state.prepare_model();
                    }
                    let _ = app.emit("model-status", model_status());
                    let _ = app.emit(
                        "model-download-done",
                        ModelStatusPayload::ready(model_name(kind)),
                    );
                    return;
                }
                Err(e) => {
                    let Some(backoff) = tries.failed(&manifest, &dest) else {
                        // All attempts exhausted: the cause goes to the log, and
                        // the screen says what to do.
                        eprintln!("keebye: model download failed ({e:#})");
                        let message = keebye_core::session::download_failed(&e);
                        crate::model_progress::TRACKER.fail(model_name(kind));
                        drop(guard);
                        let _ = app.emit("model-status", model_status());
                        let _ = app.emit(
                            "model-download-error",
                            ModelStatusPayload::error(model_name(kind), message),
                        );
                        return;
                    };
                    // Transient: wait out the backoff, then resume the partial.
                    eprintln!(
                        "keebye: model download failed ({e:#}); retrying in {}s",
                        backoff.as_secs()
                    );
                    tokio::time::sleep(backoff).await;
                }
            }
        }
    });
    Ok(())
}

/// Publish the selected STT model state at launch. Persisting a selection is
/// not download consent, including after onboarding or an interrupted download.
/// Only `start_model_download` may initiate/resume an absent model download.
pub fn ensure_model(app: &AppHandle) {
    if model_download_requested(selected_model_present(), false) {
        let _ = spawn_download_if_needed(app.clone(), current_engine_kind());
    } else {
        let _ = app.emit("model-status", model_status());
    }
}

// ---------------------------------------------------------------------------
// Launch
// ---------------------------------------------------------------------------

/// The engine currently selected in settings (read fresh from disk so every
/// free-function caller agrees on the variant).
fn current_engine_kind() -> SttEngineKind {
    SttEngineKind::parse(&settings::load().stt_engine)
}

/// The engine to download/load for the current selection, or `None` when
/// `native` is selected (nothing to download — the Apple recognizer is on-device).
fn current_download_kind() -> Option<SttEngineKind> {
    match current_engine_kind() {
        SttEngineKind::Native | SttEngineKind::Cloud => None,
        other => Some(other),
    }
}

/// Model directory for a downloadable engine kind, or `None` for `Native` (no
/// model dir). Each Canary export has a separate sibling directory so changing
/// versions never overwrites the other model or resumes its partial download.
fn model_dir_for_kind(kind: SttEngineKind) -> Option<PathBuf> {
    match kind {
        SttEngineKind::Native | SttEngineKind::Cloud => None,
        SttEngineKind::Parakeet(precision) => Some(model_dir_for(precision)),
        SttEngineKind::Canary => Some(base_model_dir().with_file_name("canary-v2")),
        SttEngineKind::CanaryDec2026 => Some(base_model_dir().with_file_name("canary-v2-2026-12")),
    }
}

/// The `(dir, manifest)` to download for the current selection, or `None` when
/// the selected engine needs no download (`Native`).
fn selected_download() -> Option<(PathBuf, ModelManifest)> {
    let kind = current_download_kind()?;
    Some((model_dir_for_kind(kind)?, kind.download_manifest()?))
}

/// Whether the currently-selected engine's model is fully present on disk.
/// `Native` reports `true` (nothing to download).
fn selected_model_present() -> bool {
    match selected_download() {
        None => true,
        Some((dir, manifest)) => model_fetch::manifest_present(&dir, &manifest),
    }
}

/// The base (int8) model directory, before any precision suffix:
///
/// 1. `KEEBYE_MODEL_DIR` if set (dev override; the repo ships the int8 model
///    under `models/parakeet-v3` — point this at it for a `cargo run`).
/// 2. else `<app-support>/com.keebye.app/models/parakeet-v3`.
/// 3. else the bare relative path, if the platform config dir cannot resolve.
fn base_model_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("KEEBYE_MODEL_DIR") {
        return PathBuf::from(dir);
    }
    dirs::config_dir()
        .map(|base| base.join(APP_DIR).join(MODEL_SUBDIR))
        .unwrap_or_else(|| PathBuf::from(DEFAULT_MODEL_DIR))
}

/// Append `-{suffix}` to the final path component so precision variants live
/// side by side (`models/parakeet-v3` → `models/parakeet-v3-fp32`).
fn with_dir_suffix(base: &std::path::Path, suffix: &str) -> PathBuf {
    let mut name = base
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push("-");
    name.push(suffix);
    base.with_file_name(name)
}

/// Resolve the STT model directory for a specific `precision`, shared by the STT
/// loader and the onboarding/launch/download-on-save downloader so the model
/// lands exactly where the engine looks for it. The int8 default keeps the
/// historical `models/parakeet-v3` layout. Other exports live in sibling
/// directories to avoid overwriting cached models.
pub fn model_dir_for(precision: Precision) -> PathBuf {
    let base = base_model_dir();
    match precision.dir_suffix() {
        None => base,
        Some(suffix) => with_dir_suffix(&base, suffix),
    }
}

/// Resolve the local LLM polish-model directory: a `llm` sibling of the STT
/// model base (`<app-support>/com.keebye.app/models/llm`). `KEEBYE_LLM_MODEL_DIR`
/// overrides it for dev, mirroring `KEEBYE_MODEL_DIR` for STT.
pub fn resolve_llm_model_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("KEEBYE_LLM_MODEL_DIR") {
        return PathBuf::from(dir);
    }
    base_model_dir()
        .parent()
        .map(|base| base.join(LLM_SUBDIR_NAME))
        .unwrap_or_else(|| PathBuf::from(DEFAULT_LLM_DIR))
}

/// Settings starts a download directly. A delayed onboarding request also
/// carries the sign-in and engine for which the user chose both downloads.
fn cleanup_request_owner(
    current: Option<u64>,
    settings: &Settings,
    expected_session: Option<u64>,
    expected_engine: Option<&str>,
) -> Result<u64, &'static str> {
    let owner = current.ok_or("Local AI polish requires Pro.")?;
    match (expected_session, expected_engine) {
        (None, None) => Ok(owner),
        (Some(session), Some(engine))
            if session == owner
                && engine == settings.stt_engine
                && settings.polish_mode == POLISH_MODE_LOCAL_LLM =>
        {
            Ok(owner)
        }
        _ => Err("Your account or model choice changed. Review the download in Settings."),
    }
}

fn cleanup_owner(
    app: &AppHandle,
    session: Option<u64>,
    engine: Option<&str>,
) -> Result<u64, &'static str> {
    let current = app.state::<crate::auth::AuthState>().cleanup_epoch();
    let state = app.state::<AppState>();
    let settings = state.settings.lock().unwrap_or_else(|p| p.into_inner());
    cleanup_request_owner(current, &settings, session, engine)
}

/// A speech download may still be running when setup closes. Keep a
/// separate single flight for cleanup and warm it as soon as it lands.
fn spawn_llm_download_if_needed(app: AppHandle, owner: u64, engine: Option<String>) {
    if LLM_DOWNLOADING
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }
    let dest = resolve_llm_model_dir();
    tauri::async_runtime::spawn(async move {
        let guard = DownloadGuard(&LLM_DOWNLOADING);
        let manifest = model_fetch::default_llm_manifest();
        crate::model_progress::TRACKER.begin(LLM_MODEL);

        let mut tries = model_fetch::Tries::new(&manifest, &dest);
        loop {
            // Revalidate at dispatch and on each retry. A new Pro account
            // cannot inherit the first account's download request.
            let expected = engine.as_ref().map(|_| owner);
            let accepted = cleanup_owner(&app, expected, engine.as_deref());
            if accepted != Ok(owner) {
                crate::model_progress::TRACKER.fail(LLM_MODEL);
                drop(guard);
                let message = accepted
                    .err()
                    .unwrap_or("Your account changed. Retry from Settings.");
                let _ = app.emit(
                    "model-download-error",
                    ModelStatusPayload::error(LLM_MODEL, message),
                );
                return;
            }
            let _ = app.emit("model-status", model_status());
            let on_progress = crate::model_progress::reporter(app.clone(), LLM_MODEL);
            match model_fetch::download_model(&manifest, &dest, on_progress).await {
                Ok(()) => {
                    crate::model_progress::TRACKER.finish(LLM_MODEL);
                    drop(guard);
                    app.state::<AppState>().prepare_cleanup(true);
                    let _ = app.emit("model-download-done", ModelStatusPayload::ready(LLM_MODEL));
                    let _ = app.emit("model-status", model_status());
                    return;
                }
                Err(e) => {
                    let Some(backoff) = tries.failed(&manifest, &dest) else {
                        crate::model_progress::TRACKER.fail(LLM_MODEL);
                        drop(guard);
                        eprintln!("keebye: LLM model download failed ({e:#})");
                        let message = keebye_core::session::download_failed(&e);
                        let _ = app.emit("model-status", model_status());
                        let _ = app.emit(
                            "model-download-error",
                            ModelStatusPayload::error(LLM_MODEL, message),
                        );
                        return;
                    };
                    eprintln!(
                        "keebye: LLM model download failed ({e:#}); retrying in {}s",
                        backoff.as_secs()
                    );
                    tokio::time::sleep(backoff).await;
                }
            }
        }
    });
}

/// A model that this processor can never run is not worth its download.
fn check_processor(polish: PolishState) -> Result<(), &'static str> {
    match polish {
        PolishState::Unsupported => {
            Err("This PC’s processor can’t run AI polish. Dictation uses standard cleanup.")
        }
        _ => Ok(()),
    }
}

/// Start the LLM polish model download (Pro), or report it ready when it is
/// already on disk.
#[tauri::command]
pub fn start_llm_download(
    app: AppHandle,
    load_only: Option<bool>,
    expected_session_revision: Option<u64>,
    expected_engine: Option<String>,
) -> Result<(), String> {
    let owner = cleanup_owner(&app, expected_session_revision, expected_engine.as_deref())?;
    check_processor(crate::polish::state())?;
    if model_fetch::llm_model_present(&resolve_llm_model_dir()) {
        app.state::<AppState>().prepare_cleanup(true);
        let _ = app.emit("model-download-done", ModelStatusPayload::ready(LLM_MODEL));
        return Ok(());
    }
    if load_only.unwrap_or(false) {
        return Err(
            "The cleanup model is no longer installed. Choose Download to install it.".into(),
        );
    }
    spawn_llm_download_if_needed(app, owner, expected_engine);
    Ok(())
}

/// Boot the whole dictation pipeline and return the managed [`AppState`].
///
/// Spawns the session worker, level forwarder, secure-input poll, and hotkey
/// tap. Never panics on a missing model or absent Accessibility grant — those
/// degrade gracefully and emit events that onboarding (Chunk 5) handles.
pub fn launch(app: &AppHandle, auth_ok: Arc<AtomicBool>) -> AppState {
    let (settings, settings_problem) = settings::load_at_start();
    let settings = Arc::new(Mutex::new(settings));
    let ring = Arc::new(Mutex::new(RingBuffer::with_default_capacity()));
    let dictation_enabled = Arc::new(AtomicBool::new(true));
    let admission = Arc::new(Admission::default());
    let phase = Arc::new(Mutex::new(PipelineSnapshot::plain("loading")));
    let (cmd_tx, cmd_rx) = mpsc::channel::<WorkerMsg>();
    let (level_tx, level_rx) = audio::level_channel();

    // Local dictation-history DB. A failure to open is non-fatal: history is
    // simply unavailable and dictation keeps working. Encryption (default on) is
    // resolved here at startup, migrating the on-disk file if the setting changed.
    let history_encrypted = {
        let guard = settings.lock().unwrap_or_else(|p| p.into_inner());
        guard.history_encrypted
    };
    let (history, history_problem) = match open_history_db(history_encrypted) {
        Ok(db) => (Some(db), None),
        Err(problem) => (None, problem),
    };
    audio::set_idle_release(lock_settings(&settings).mic_idle_release);
    crate::local_agents::set_voice_alerts(lock_settings(&settings).task_voice_alerts);
    #[cfg(target_os = "macos")]
    if chose_apple_speech(None, &lock_settings(&settings)) {
        stt::apple_speech::warm_up();
    }

    // Ask by voice. Synced even when off, so a file left by a crash is removed.
    let ask = ask::Service::new(Arc::new(ask::AppHost {
        app: app.clone(),
        settings: Arc::clone(&settings),
    }));
    ask.sync(lock_settings(&settings).agents_can_ask);

    let mic_gate = Arc::new(MicGate::new());
    spawn_session_worker(
        app.clone(),
        Arc::clone(&settings),
        Arc::clone(&ring),
        Arc::clone(&mic_gate),
        level_tx,
        cmd_rx,
        history.clone(),
        Arc::clone(&admission),
        Arc::clone(&phase),
        Arc::clone(ask.desk()),
    );
    spawn_level_forwarder(app.clone(), level_rx);
    let last_frontmost = Arc::new(Mutex::new(None));
    spawn_secure_input_poll(app.clone(), Arc::clone(&last_frontmost));

    // Report model availability without treating a saved selection as consent.
    // Onboarding and Settings retain their explicit start_model_download path.
    ensure_model(app);

    let permissions_ok = Arc::new(AtomicBool::new(false));
    let installed_hotkey: Arc<Mutex<Option<HotKey>>> = Arc::new(Mutex::new(None));
    let initial_hotkey = lock_settings(&settings).hotkey_enum();
    let tap_tx = spawn_tap_controller(
        app.clone(),
        initial_hotkey,
        cmd_tx.clone(),
        Arc::clone(&dictation_enabled),
        Arc::clone(&auth_ok),
        Arc::clone(&permissions_ok),
        Arc::clone(&installed_hotkey),
        Arc::clone(&settings),
        Arc::clone(&admission),
    );

    AppState {
        app: app.clone(),
        models: models::LocalModels::default(),
        cleanup: cleanup::Cleanup::default(),
        admission,
        auth_ok,
        microphone_ok: AtomicBool::new(false),
        password_prompt: AtomicBool::new(false),
        phase,
        mic_gate,
        capture_generation: AtomicU64::new(0),
        preview_visible: Mutex::new(false),
        cmd_tx,
        settings,
        settings_problem,
        permissions_ok,
        installed_hotkey,
        capture_lease: keebye_core::hotkey_capture::CaptureLease::default(),
        capture_clock: Instant::now(),
        dictation_enabled,
        tap_tx: Mutex::new(tap_tx),
        last_frontmost,
        history,
        history_problem,
        ask,
    }
}

/// Resolve the history DB path: `KEEBYE_DB_PATH` (dev/test override) else
/// `<app-support>/com.keebye.app/keebye.db`.
fn history_db_path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("KEEBYE_DB_PATH") {
        return Some(PathBuf::from(p));
    }
    dirs::config_dir().map(|base| {
        base.join(crate::settings::data_dir_name())
            .join("keebye.db")
    })
}

#[cfg(any(debug_assertions, test))]
fn skip_history_for_isolated_auth(debug_build: bool, auth_storage_path_present: bool) -> bool {
    debug_build && auth_storage_path_present
}

/// Why saved history cannot be used. It holds until Keebye starts again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HistoryProblem {
    /// History is locked, and the secret store no longer has its key.
    KeyMissing,
    /// The secret store could not be read, or did not keep a new key.
    KeyUnavailable,
    /// The file did not open: a different key, damage, no access.
    CannotOpen,
}

impl HistoryProblem {
    /// What the History and Settings windows say for as long as it lasts.
    fn message(self, path: &Path) -> String {
        let store = if cfg!(windows) {
            "Windows Credential Manager"
        } else {
            "your keychain"
        };
        let start_over = format!(
            "To start a new history, quit Keebye, open the folder {} and move every file \
             that starts with keebye.db somewhere else.",
            path.parent().unwrap_or(path).display()
        );
        match self {
            Self::KeyMissing => format!(
                "Your saved history is locked, and its key is no longer in {store}. \
                 Nothing was deleted, but new dictations and chats are not being saved. \
                 If you can restore the key from a backup, do that and restart Keebye. {start_over}"
            ),
            Self::KeyUnavailable => format!(
                "Keebye could not get the key to your saved history from {store}. \
                 Nothing was deleted, but new dictations and chats are not being saved. \
                 Restart Keebye, and allow access if you are asked."
            ),
            Self::CannotOpen => format!(
                "Keebye could not open your saved history. \
                 Nothing was deleted, but new dictations and chats are not being saved. \
                 Restart Keebye to try again. {start_over}"
            ),
        }
    }
}

/// Open the local history DB, or say why it cannot be opened — in which case
/// dictation still works, just without saved history. `Err(None)` is a session
/// without a place for one, such as an isolated debug session.
fn open_history_db(encrypt: bool) -> Result<Arc<Db>, Option<String>> {
    // Isolated debug auth must not prompt for the real history key or open a DB.
    // Compile the environment lookup and bypass out of production builds.
    #[cfg(debug_assertions)]
    if skip_history_for_isolated_auth(
        cfg!(debug_assertions),
        std::env::var_os("KEEBYE_AUTH_STORAGE_PATH").is_some(),
    ) {
        eprintln!("keebye: isolated debug auth; history initialization disabled");
        return Err(None);
    }
    let path = history_db_path().ok_or(None)?;
    open_history_at(&path, encrypt, db_key::load, db_key::create)
        .map(Arc::new)
        .map_err(|problem| Some(problem.message(&path)))
}

/// When `encrypt` is on (the default), the DB is opened with the SQLCipher key
/// from the OS secret store, migrating an existing plaintext file to encrypted
/// first. When off, an existing encrypted file is decrypted back to plaintext.
/// All migration happens here, at startup, so the DB is never re-keyed while a
/// connection is live. Fail-closed: if encryption is requested but the key is
/// unavailable, history is disabled rather than written in plaintext, and a
/// file that does not open is left as it is.
fn open_history_at(
    path: &Path,
    encrypt: bool,
    load_key: impl FnOnce() -> anyhow::Result<Option<String>>,
    create_key: impl FnOnce() -> anyhow::Result<String>,
) -> Result<Db, HistoryProblem> {
    let locked = db::is_locked(path);
    let key = if encrypt || locked {
        let no_key = |e: anyhow::Error| {
            eprintln!("keebye: {e:#}; history disabled (no plaintext fallback)");
            HistoryProblem::KeyUnavailable
        };
        match load_key().map_err(no_key)? {
            Some(key) => Some(key),
            // Only the key it was locked with opens it. A new one would not
            // help, and would sit in the place the old one may come back to.
            None if locked => {
                eprintln!("keebye: history DB is encrypted but its key is gone; history disabled");
                return Err(HistoryProblem::KeyMissing);
            }
            None => Some(create_key().map_err(no_key)?),
        }
    } else {
        None
    };
    let open = || match key.as_deref() {
        Some(key) if encrypt => {
            // Migrate a legacy plaintext DB up to encrypted before opening it keyed.
            if db::is_plaintext_sqlite(path) {
                db::encrypt_in_place(path, key)?;
            }
            Db::open_keyed(path, Some(key))
        }
        Some(key) => {
            // Encryption off: decrypt an existing encrypted file back to plaintext.
            db::decrypt_in_place(path, key)?;
            Db::open(path)
        }
        None => Db::open(path),
    };
    open().map_err(|e| {
        eprintln!("keebye: history DB unavailable ({e:#}); dictations won't be saved");
        HistoryProblem::CannotOpen
    })
}

/// Spawn the session worker thread that owns the `Session` and drives one
/// `Cmd` to completion at a time.
fn spawn_session_worker(
    app: AppHandle,
    settings: Arc<Mutex<Settings>>,
    ring: Arc<Mutex<RingBuffer>>,
    mic_gate: Arc<MicGate>,
    level_tx: mpsc::SyncSender<f32>,
    cmd_rx: Receiver<WorkerMsg>,
    history: Option<Arc<Db>>,
    admission: Arc<Admission>,
    phase: Arc<Mutex<PipelineSnapshot>>,
    ask_desk: Arc<ask::Desk>,
) {
    let build = thread::Builder::new()
        .name("keebye-session".into())
        .spawn(move || {
            let utterance = Rc::new(Utterance::default());
            let recorder = AppRecorder {
                app: app.clone(),
                utterance: utterance.clone(),
                ring,
                level_tx,
                gate: mic_gate,
                warm: None,
                timed_words: false,
                history_enabled_at_start: false,
                loss_events_at_start: 0,
                waited: Duration::ZERO,
                opened_at: None,
            };
            let stt = AppStt::new(app.clone(), Arc::clone(&settings), utterance.clone());
            let injector = AppInjector {
                app: app.clone(),
                utterance: utterance.clone(),
                settings: Arc::clone(&settings),
                history: history.clone(),
            };
            let answerer = AppAnswerer {
                app: app.clone(),
                utterance: utterance.clone(),
                settings: Arc::clone(&settings),
                history: history.clone(),
                desk: ask_desk,
            };
            let dispatcher = AppDispatcher {
                app: app.clone(),
                utterance: utterance.clone(),
                settings: Arc::clone(&settings),
                history,
            };
            let ui = AppUi {
                app: app.clone(),
                phase,
            };
            let policy = AppPolicy {
                app: app.clone(),
                settings: Arc::clone(&settings),
                utterance: utterance.clone(),
            };
            let polisher = cleanup::AppPolisher(app.clone());
            let mut session = Session::new(recorder, stt, injector, ui, policy, polisher)
                .with_dispatcher(dispatcher)
                .with_answerer(answerer);
            admission.release();
            emit_availability(&app);
            // Only wake for timed recognition or to hide an existing
            // preview. Other engines consume the final capture at release.
            loop {
                let msg = if session.needs_tick() {
                    match cmd_rx.recv_timeout(LIVE_PART_INTERVAL) {
                        Ok(msg) => msg,
                        Err(mpsc::RecvTimeoutError::Timeout) => {
                            // Same supervision as a command: a panicking engine
                            // must not take the worker with it. What was
                            // transcribed ahead is dropped; release does one pass.
                            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                session.tick()
                            }))
                            .is_err()
                            {
                                session.abandon_live_parts();
                            }
                            continue;
                        }
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                } else {
                    match cmd_rx.recv() {
                        Ok(msg) => msg,
                        Err(_) => break,
                    }
                };
                let WorkerMsg(cmd, gesture, permit) = msg;
                if cmd == Cmd::StartRecording {
                    utterance.begin(permit);
                }
                // Supervise the dispatch: a panic in `handle` (e.g. the native
                // transcribe-rs / CoreML FFI aborting or unwrapping) must not
                // kill this thread — that would leave `cmd_tx.send` silently
                // failing and the app's only feature permanently wedged with no
                // user feedback. Catch it, tell the user, reset the state
                // machine to Idle (cleaning up any in-flight capture), and keep
                // looping so the next hotkey press works.
                //
                // `AssertUnwindSafe` is required because `Session` holds ports
                // that aren't `UnwindSafe`; acceptable here because we are
                // recovering, not continuing to trust shared state across the
                // panic — `reset()` forces a clean slate below.
                if !session.handle_admitted_for(cmd, gesture, &admission) {
                    let _ = app.emit(
                        "session-error",
                        MessagePayload {
                            message: "Dictation hit an internal error and was reset. \
                                      Please try again."
                                .to_string(),
                        },
                    );
                }
                emit_availability(&app);
            }
        });
    if let Err(e) = build {
        eprintln!("keebye: failed to spawn session worker: {e}");
    }
}

/// Spawn the thread that re-emits audio RMS levels to the webview.
fn spawn_level_forwarder(app: AppHandle, level_rx: Receiver<f32>) {
    let build = thread::Builder::new()
        .name("keebye-level".into())
        .spawn(move || {
            while let Ok(level) = level_rx.recv() {
                let _ = app.emit("audio-level", level);
            }
        });
    if let Err(e) = build {
        eprintln!("keebye: failed to spawn level forwarder: {e}");
    }
}

/// Spawn the 5 s secure-input poll thread, emitting `secure-input-active` on a
/// false→true rising edge. Also samples the frontmost app, remembering the last
/// non-Keebye bundle id so the settings "add current app" button can target the
/// app the user was in before opening settings (see [`AppState::last_frontmost`]).
fn spawn_secure_input_poll(app: AppHandle, last_frontmost: Arc<Mutex<Option<String>>>) {
    let build = thread::Builder::new()
        .name("keebye-secure-poll".into())
        .spawn(move || {
            let mut was_active = false;
            loop {
                thread::sleep(SECURE_INPUT_POLL);
                let active = focus::secure_input_active();
                if active && !was_active {
                    let _ = app.emit(
                        "secure-input-active",
                        CulpritPayload {
                            culprit: focus::secure_input_culprit(),
                        },
                    );
                }
                was_active = active;

                // Remember the last app that wasn't us, for "add current app".
                if let Some(bundle) = focus::frontmost_bundle_id() {
                    if !settings::is_own_app(&bundle) {
                        if let Ok(mut guard) = last_frontmost.lock() {
                            *guard = Some(bundle);
                        }
                    }
                }
            }
        });
    if let Err(e) = build {
        eprintln!("keebye: failed to spawn secure-input poll: {e}");
    }
}

/// A live incumbent may survive a refused key change. Never advertise it
/// as active after macOS revokes trust or its native run loop has exited.
fn keep_listener(trusted: bool, running: bool) -> bool {
    trusted && running
}

/// Spawn the tap-controller thread that owns the `!Send` [`TapHandle`] for the
/// process lifetime and swaps it on [`TapMsg::RestartWith`].
///
/// Returns a `Send` [`Sender`] a settings change uses to re-key the hotkey.
/// Blocks until the initial spawn attempt finishes so `permissions_ok` reflects
/// the current Accessibility grant on return. A `NotTrusted` initial spawn does
/// not crash — the controller stays alive and a later re-key (after the user
/// grants Accessibility) installs the tap.
fn spawn_tap_controller(
    app: AppHandle,
    initial_hotkey: HotKey,
    cmd_tx: Sender<WorkerMsg>,
    dictation_enabled: Arc<AtomicBool>,
    auth_ok: Arc<AtomicBool>,
    permissions_ok: Arc<AtomicBool>,
    installed_hotkey: Arc<Mutex<Option<HotKey>>>,
    settings: Arc<Mutex<Settings>>,
    admission: Arc<Admission>,
) -> Sender<TapMsg> {
    let (msg_tx, msg_rx) = mpsc::channel::<TapMsg>();
    let (ready_tx, ready_rx) = mpsc::channel::<()>();
    let build = thread::Builder::new()
        .name("keebye-tap-controller".into())
        .spawn(move || {
            // The `!Send` handle is created, stopped, and dropped only here.
            let mut current: Option<TapHandle> = try_spawn_tap(
                &app,
                &cmd_tx,
                &dictation_enabled,
                &auth_ok,
                initial_hotkey,
                &permissions_ok,
                &installed_hotkey,
                &settings,
                &admission,
            );
            let _ = ready_tx.send(());
            loop {
                // Check the actual owner instead of polling an installation
                // flag from a separate thread. A stopped tap used to keep
                // reporting "ready" until the user chose a different key.
                let queued = match msg_rx.recv_timeout(ACCESSIBILITY_POLL) {
                    Ok(TapMsg::RestartWith(key)) => Some(key),
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    Err(mpsc::RecvTimeoutError::Timeout) => None,
                };
                let trusted = ax_trusted();
                if let Some(tap) = &current {
                    if !keep_listener(trusted, tap.is_running()) {
                        permissions_ok.store(false, Ordering::Release);
                        *lock_installed(&installed_hotkey) = None;
                        if let Some(state) = app.try_state::<AppState>() {
                            state.cancel_recording();
                        }
                        drop(current.take());
                        emit_availability(&app);
                    } else if queued.is_none() {
                        continue;
                    }
                }
                if !trusted && queued.is_none() {
                    continue;
                }
                let key = queued.unwrap_or_else(|| lock_settings(&settings).hotkey_enum());
                let Some(key) = tap_replacement_key(
                    key,
                    lock_settings(&settings).hotkey_enum(),
                    *lock_installed(&installed_hotkey),
                ) else {
                    continue;
                };
                // Supervise the re-key like the session worker supervises its
                // dispatch: a panic here (e.g. in the native tap FFI) must not
                // kill the controller — that would silently make every future
                // re-key a no-op with no user feedback. Catch it, log, and keep
                // looping. `AssertUnwindSafe` is acceptable because a panic
                // leaves `current` as `None` (taken below) — a clean slate.
                // Inhibit starts before cancelling: the worker can finish Cancel
                // while the incumbent tap is still installed. Keep inhibition
                // through retirement, failed replacement, and panic cleanup.
                let rekey_guard = admission.block_starts_for_rekey();
                emit_availability(&app);
                if let Some(state) = app.try_state::<AppState>() {
                    state.cancel_recording();
                }
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    // Spawn the replacement BEFORE retiring the incumbent. Each
                    // tap filters on its own keycode, so two taps on different
                    // keys cannot race for the same event — whereas stopping
                    // first and then failing to install (no Accessibility grant,
                    // tap creation refused) would leave the user with no hotkey
                    // at all, which is worse than the key they asked to change.
                    let previous = *lock_installed(&installed_hotkey);
                    match try_spawn_tap(
                        &app,
                        &cmd_tx,
                        &dictation_enabled,
                        &auth_ok,
                        key,
                        &permissions_ok,
                        &installed_hotkey,
                        &settings,
                        &admission,
                    ) {
                        Some(fresh) => {
                            if let Some(old) = current.take() {
                                old.stop();
                            }
                            current = Some(fresh);
                        }
                        None => {
                            // Refused. Keep the working tap on the old key and
                            // restore the cell `try_spawn_tap` just cleared, so
                            // it keeps naming the key that is actually armed.
                            if current
                                .as_ref()
                                .is_some_and(|tap| keep_listener(ax_trusted(), tap.is_running()))
                            {
                                *lock_installed(&installed_hotkey) = previous;
                                permissions_ok.store(previous.is_some(), Ordering::Release);
                            }
                            eprintln!("keebye: re-key to {key:?} refused; keeping {previous:?}");
                        }
                    }
                    // Report what is actually armed so the settings window can
                    // correct a hopeful "Saved" instead of lying to the user.
                    let armed = *lock_installed(&installed_hotkey);
                    let _ = app.emit(
                        "hotkey-armed",
                        HotkeyArmedPayload {
                            requested: key.id(),
                            armed: armed.map(HotKey::id),
                        },
                    );
                }));
                if result.is_err() {
                    eprintln!("keebye: tap-controller re-key panicked; controller continues");
                }
                drop(rekey_guard);
                emit_availability(&app);
            }
            // Every sender dropped (process exiting): tear the tap down.
            drop(current);
        });
    match build {
        Ok(_) => {
            // Bounded: the initial `spawn_tap` blocks only until its tap thread
            // reports its run loop ready (or fails).
            let _ = ready_rx.recv();
        }
        Err(e) => eprintln!("keebye: failed to spawn tap controller: {e}"),
    }
    msg_tx
}

/// Install the hotkey tap for `key`, returning the owned handle on success (kept
/// by the controller thread). Updates `permissions_ok` and mirrors the previous
/// degraded-launch behavior: `NotTrusted` emits `permissions-needed`,
/// `CreateFailed` emits a `session-error`; both return `None` without crashing.
/// Poison-tolerant lock for the installed-hotkey cell, mirroring
/// [`lock_settings`]: a panic elsewhere must not make the hotkey unreadable.
fn lock_installed(m: &Arc<Mutex<Option<HotKey>>>) -> std::sync::MutexGuard<'_, Option<HotKey>> {
    match m.lock() {
        Ok(g) => g,
        Err(poisoned) => poisoned.into_inner(),
    }
}

#[allow(clippy::too_many_arguments)]
fn try_spawn_tap(
    app: &AppHandle,
    cmd_tx: &Sender<WorkerMsg>,
    dictation_enabled: &Arc<AtomicBool>,
    auth_ok: &Arc<AtomicBool>,
    key: HotKey,
    permissions_ok: &Arc<AtomicBool>,
    installed_hotkey: &Arc<Mutex<Option<HotKey>>>,
    settings: &Arc<Mutex<Settings>>,
    admission: &Arc<Admission>,
) -> Option<TapHandle> {
    // Fresh closures per spawn (`spawn_tap` consumes them): clone the `Send` bits.
    let cmd_tx = cmd_tx.clone();
    let settings = Arc::clone(settings);
    let armed_dictation = Arc::clone(dictation_enabled);
    let armed_auth = Arc::clone(auth_ok);
    let admission = Arc::clone(admission);
    let armed_admission = Arc::clone(&admission);
    let note_admission = Arc::clone(&admission);
    // Whether the hotkey should be *captured* at all. The tap consults this
    // between gestures and passes the key through to the focused app when it is
    // closed, so a disabled or unentitled Keebye never sits on the user's key —
    // which matters most for Left ⌘ / Left ⌥, where swallowing would break
    // ordinary shortcuts.
    let capture_app = app.clone();
    let gate_app = app.clone();
    // Hold or tap, read live so a change in Settings needs no new tap. Runs
    // on the tap thread, so it only reads the one field.
    let trigger_settings = Arc::clone(&settings);
    let trigger = move || {
        Trigger::parse(
            &trigger_settings
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .dictation_mode,
        )
    };
    let armed = move |active| {
        if let Some(state) = capture_app.try_state::<AppState>() {
            state.expire_hotkey_capture();
        }
        if crate::first_run::lesson_claims(active) {
            return true;
        }
        let open = if cfg!(target_os = "windows") {
            armed_admission.gesture_claimed(active)
        } else {
            armed_admission.gesture_allowed(active)
        };
        open && (active
            || (armed_dictation.load(Ordering::Relaxed) && armed_auth.load(Ordering::Relaxed)))
    };
    let on_cmd = move |cmd, held: Modifiers| {
        // A press that setup only wants to see never becomes a recording.
        if crate::first_run::lesson_took(&gate_app, cmd) {
            return true;
        }
        // Master gate (tray "Enable Dictation") plus the sign-in/entitlement
        // gate (signed in, composed in auth.rs). Re-checked
        // here because a flag can flip between the tap's arm check and this
        // send. Only StartRecording is gated: either flag can flip while a
        // dictation is live (tray toggle, sign-out, or a background 401), and swallowing the release's StopAndInsert/Cancel would
        // leave the recorder running with the mic hot.
        // A start also needs the mic gate to establish its audio boundary.
        let state = gate_app.try_state::<AppState>();
        let permit = if cmd == Cmd::StartRecording {
            let Some(permit) = CapturePermit::at_press(&gate_app) else {
                return false;
            };
            Some(permit)
        } else {
            None
        };
        if !admission.admit(cmd) {
            return false;
        }
        let mut gesture = Gesture::Dictate;
        // The recording ends here, not when the worker gets to this command,
        // which can be a moment later if it is in the middle of transcribing
        // ahead. A stop stamps the release: the capture keeps a short tail
        // from this instant and then stops by itself. A cancel closes the
        // gate outright. Under the tap trigger the first tap's key-up sends
        // no command at all, so it never reaches this.
        if let Some(state) = state {
            match cmd {
                Cmd::StopAndInsert => state.mic_gate.release(audio::clock_ms()),
                Cmd::Cancel => state.mic_gate.close(),
                Cmd::StartRecording => {
                    state.ask_desk().key_down();
                    let modifier = begin_capture(&settings, &state.mic_gate);
                    gesture = gesture::select(held, modifier);
                }
                Cmd::None => {}
            }
        }
        if cmd_tx.send(WorkerMsg(cmd, gesture, permit)).is_err() {
            admission.finished(cmd, true);
            return false;
        }
        true
    };
    // What the tap noticed besides commands goes to the gate, which the
    // recorder reads when the recording ends: a hotkey used as a modifier
    // makes a recording that gave nothing say nothing, and the press that
    // ends a tap recording marks where its key click begins. A refused press
    // goes to the pill, which knows why, unless Settings asked for that key.
    let note_app = app.clone();
    let on_note = move |note| {
        if let Some(state) = note_app.try_state::<AppState>() {
            match note {
                Note::Chord => state.mic_gate.chord(),
                Note::StopPress => state.mic_gate.stop_pressed(audio::clock_ms()),
                Note::Refused if note_admission.gesture_claimed(false) => {
                    let _ = note_app.emit_to(crate::windows::PILL, "press-refused", ());
                }
                Note::Refused => {}
            }
        }
    };
    match hotkey_tap::spawn_tap(key, armed, on_cmd, trigger, on_note) {
        Ok(handle) => {
            permissions_ok.store(true, Ordering::Relaxed);
            *lock_installed(installed_hotkey) = Some(key);
            Some(handle)
        }
        Err(TapError::NotTrusted) => {
            permissions_ok.store(false, Ordering::Relaxed);
            *lock_installed(installed_hotkey) = None;
            let _ = app.emit("permissions-needed", ());
            None
        }
        Err(TapError::CreateFailed) => {
            permissions_ok.store(false, Ordering::Relaxed);
            *lock_installed(installed_hotkey) = None;
            let _ = app.emit(
                "session-error",
                MessagePayload {
                    message: "Failed to start the global hotkey listener".to_string(),
                },
            );
            None
        }
    }
}

#[cfg(test)]
mod premerge_state_tests {
    use super::*;
    use crate::entitlements::Capabilities;

    #[test]
    fn diagnostic_recordings_never_replace_files_and_are_private_by_default() {
        let path = std::env::temp_dir().join(format!("keebye-audio-{}.wav", uuid::Uuid::new_v4()));
        write_wav_16k_mono(&path, &[21, -22]).unwrap();
        let data = std::fs::read(&path).unwrap();
        assert_eq!(&data[..4], b"RIFF");
        assert_eq!(
            write_wav_16k_mono(&path, &[0]).unwrap_err().kind(),
            std::io::ErrorKind::AlreadyExists
        );
        assert_eq!(std::fs::read(&path).unwrap(), data);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o077,
                0
            );
        }
        std::fs::remove_file(path).unwrap();
    }
    #[test]
    fn diagnostic_audio_uses_only_the_active_profile_or_an_explicit_destination() {
        let root = PathBuf::from("support");
        let target = root.join(settings::data_dir_name()).join("debug");
        for value in ["", " ", "0", "False", "OFF", "no"] {
            assert_eq!(diagnostic_dir(value.into(), Some(root.clone())), None);
        }
        assert_eq!(diagnostic_dir("1".into(), Some(root.clone())), Some(target));
        assert_eq!(diagnostic_dir("1".into(), None), None);
        assert_eq!(
            diagnostic_dir("chosen".into(), Some(root)),
            Some(PathBuf::from("chosen"))
        );
    }

    #[test]
    fn mac_presses_recheck_grants_and_leave_an_approved_gate_armed() {
        let gate = MicGate::new();
        let mut reads = 0;
        for (microphone, accessibility) in [
            (false, true),
            (true, true),
            (true, false),
            (false, false),
            (true, true),
        ] {
            gate.begin();
            let result = check_mac_capture_grants(&gate, || {
                reads += 1;
                PermissionsStatus {
                    microphone,
                    accessibility,
                }
            });
            let allowed = microphone && accessibility;
            assert_eq!(result.is_ok(), allowed);
            assert_eq!(gate.is_suspended(), !allowed);
            assert_eq!(gate.is_armed(), allowed);
            assert!(!gate.is_open());
            if let Err(error) = result {
                assert!(error.to_string().contains(if accessibility {
                    "microphone"
                } else {
                    "Accessibility"
                }));
            }
        }
        assert_eq!(reads, 5);
    }

    #[test]
    fn mac_grant_read_never_enters_a_nested_runtime() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let _entered = runtime.enter();
        let gate = MicGate::new();
        assert!(check_mac_capture_grants(&gate, || panic!("unexpected grant read")).is_err());
        assert!(gate.is_suspended());
    }

    #[test]
    fn queued_cleanup_requires_the_original_login_and_settings() {
        let mut settings = Settings {
            polish_mode: POLISH_MODE_LOCAL_LLM.into(),
            ..Default::default()
        };
        let approved = settings.stt_engine.clone();
        let wanted = Some(approved.as_str());
        // Zero is a valid revision for a restored account.
        assert_eq!(
            cleanup_request_owner(Some(0), &settings, Some(0), wanted),
            Ok(0)
        );
        assert_eq!(cleanup_request_owner(Some(4), &settings, None, None), Ok(4));
        assert!(cleanup_request_owner(None, &settings, None, None).is_err());
        assert!(cleanup_request_owner(None, &settings, Some(0), wanted).is_err());
        assert!(cleanup_request_owner(Some(1), &settings, Some(0), wanted).is_err());
        assert!(cleanup_request_owner(Some(0), &settings, None, wanted).is_err());
        assert!(cleanup_request_owner(Some(0), &settings, Some(0), None).is_err());
        assert!(cleanup_request_owner(Some(0), &settings, Some(0), Some("canary")).is_err());
        settings.polish_mode = "rule_based".into();
        assert!(cleanup_request_owner(Some(0), &settings, Some(0), wanted).is_err());
    }

    #[test]
    fn history_requires_start_and_end_consent_and_only_insertions_have_metrics() {
        let path = std::env::temp_dir().join(format!(
            "keebye-history-consent-{}.db",
            uuid::Uuid::new_v4()
        ));
        let db = Db::open(&path).unwrap();
        let record = || db::NewDictation {
            text: "hello".into(),
            engine: "native".into(),
            language: "en".into(),
            translated: false,
            target_bundle: None,
            metrics: Some(DictationMetrics {
                capture_samples: 16000,
                spoken_word_count: 1,
            }),
        };
        for (start, end, outcome) in [
            (false, true, InjectionOutcome::Inserted),
            (true, false, InjectionOutcome::Inserted),
            (false, false, InjectionOutcome::Inserted),
            (true, true, InjectionOutcome::Refused),
            (true, true, InjectionOutcome::Stopped(Stop::SecureInput)),
            (true, true, InjectionOutcome::Skipped),
        ] {
            assert_eq!(
                record_session_history(&db, &mut record(), start, end, outcome).unwrap(),
                None
            );
        }
        assert!(db.list(10, 0).unwrap().is_empty());
        for outcome in [
            InjectionOutcome::Fallback,
            InjectionOutcome::Failed,
            InjectionOutcome::Stopped(Stop::Changed),
        ] {
            assert!(
                record_session_history(&db, &mut record(), true, true, outcome)
                    .unwrap()
                    .is_some()
            );
        }
        assert_eq!(db.list(10, 0).unwrap().len(), 3);
        assert_eq!(db.stats(true).unwrap().measured_sessions, 0);
        record_session_history(&db, &mut record(), true, true, InjectionOutcome::Inserted).unwrap();
        assert_eq!(db.stats(true).unwrap().wpm, Some(60.0));
        drop(db);
        let _ = std::fs::remove_file(path);
    }

    const HISTORY_KEY: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";

    /// A path in a new, empty directory.
    fn new_history_path() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("keebye-history-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("keebye.db")
    }

    fn save_a_row(db: &Db, text: &str) {
        db.record(&db::NewDictation {
            text: text.into(),
            engine: "native".into(),
            language: "en".into(),
            translated: false,
            target_bundle: None,
            metrics: None,
        })
        .unwrap();
    }

    fn locked_history() -> PathBuf {
        crashed_history(Some(HISTORY_KEY))
    }

    /// History as a crash leaves it: the last row is still in the write-ahead log.
    fn crashed_history(key: Option<&str>) -> PathBuf {
        let (source, path) = (new_history_path(), new_history_path());
        let db = Db::open_keyed(&source, key).unwrap();
        save_a_row(&db, "keep me");
        for file in ["keebye.db", "keebye.db-wal"] {
            std::fs::copy(source.with_file_name(file), path.with_file_name(file)).unwrap();
        }
        assert!(
            std::fs::metadata(path.with_file_name("keebye.db-wal"))
                .unwrap()
                .len()
                > 0
        );
        drop(db);
        let _ = std::fs::remove_dir_all(source.parent().unwrap());
        path
    }

    fn assert_old_history_opens(path: &Path) {
        let db = Db::open_keyed(path, Some(HISTORY_KEY)).unwrap();
        assert_eq!(db.latest().unwrap().unwrap().text, "keep me");
        drop(db);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_lost_history_key_is_reported_and_never_replaced() {
        for encrypt in [true, false] {
            let path = locked_history();
            let made = std::cell::Cell::new(false);
            let opened = open_history_at(
                &path,
                encrypt,
                || Ok(None),
                || {
                    made.set(true);
                    Ok("f".repeat(64))
                },
            );
            assert_eq!(opened.err(), Some(HistoryProblem::KeyMissing));
            assert!(!made.get(), "the old key may still come back");
            assert_old_history_opens(&path);
        }
    }

    #[test]
    fn history_that_does_not_open_is_left_as_it_is() {
        let refused = || -> anyhow::Result<String> { panic!("a key already exists") };
        for encrypt in [true, false] {
            let path = locked_history();
            // The store does not answer.
            let opened = open_history_at(&path, encrypt, || anyhow::bail!("denied"), refused);
            assert_eq!(opened.err(), Some(HistoryProblem::KeyUnavailable));
            // It has another key, for example one an earlier version created.
            let opened = open_history_at(&path, encrypt, || Ok(Some("f".repeat(64))), refused);
            assert_eq!(opened.err(), Some(HistoryProblem::CannotOpen));
            assert_old_history_opens(&path);
        }
    }

    #[test]
    fn a_history_key_is_created_only_while_nothing_is_locked() {
        // A new file, an empty one, and plaintext from before encryption.
        for seed in ["none", "empty", "plain"] {
            let path = new_history_path();
            match seed {
                "empty" => std::fs::write(&path, b"").unwrap(),
                "plain" => save_a_row(&Db::open(&path).unwrap(), "keep me"),
                _ => {}
            }
            let before = std::fs::read(&path).ok();
            let opened = open_history_at(&path, true, || Ok(None), || anyhow::bail!("full"));
            assert_eq!(opened.err(), Some(HistoryProblem::KeyUnavailable), "{seed}");
            assert_eq!(std::fs::read(&path).ok(), before, "{seed}");

            let db = open_history_at(&path, true, || Ok(None), || Ok(HISTORY_KEY.into())).unwrap();
            if seed != "plain" {
                save_a_row(&db, "keep me");
            }
            drop(db);
            assert!(db::is_locked(&path), "{seed}");
            assert_old_history_opens(&path);
        }
    }

    /// What stands beside the history, by name.
    fn beside(path: &Path) -> Vec<(String, Vec<u8>)> {
        let mut files: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|file| {
                let file = file.unwrap();
                let bytes = std::fs::read(file.path()).unwrap();
                (file.file_name().into_string().unwrap(), bytes)
            })
            .collect();
        files.sort();
        files
    }

    #[test]
    fn locking_or_unlocking_that_was_cut_off_loses_nothing_and_leaves_no_copy() {
        let key = || Ok(Some(HISTORY_KEY.into()));
        for locked in [true, false] {
            // The copy that Keebye was writing: locked if the history was not.
            let (copied, tag) = if locked {
                (None, "dec")
            } else {
                (Some(HISTORY_KEY), "enc")
            };
            let source = new_history_path();
            let db = Db::open_keyed(&source, copied).unwrap();
            save_a_row(&db, "keep me");
            drop(db);
            let whole = std::fs::read(&source).unwrap();
            let _ = std::fs::remove_dir_all(source.parent().unwrap());
            let copy = format!("keebye.db.{tag}-tmp");
            // Ended before the copy, in the middle of it, after it.
            for size in [None, Some(0), Some(whole.len() / 2), Some(whole.len())] {
                // The setting is as it was, or was changed back since.
                for encrypt in [true, false] {
                    let case = format!("locked {locked}, copy {size:?}, encrypt {encrypt}");
                    let path = crashed_history(locked.then_some(HISTORY_KEY));
                    if let Some(size) = size {
                        std::fs::write(path.with_file_name(&copy), &whole[..size]).unwrap();
                        let journal = path.with_file_name(format!("{copy}-journal"));
                        std::fs::write(journal, "keep me").unwrap();
                    }
                    let db = open_history_at(&path, encrypt, key, || panic!("made a key")).unwrap();
                    let rows = db.list(10, 0).unwrap();
                    assert_eq!(rows.len(), 1, "{case}");
                    assert_eq!(rows[0].text, "keep me", "{case}");
                    let files = beside(&path);
                    let names: Vec<_> = files.iter().map(|(name, _)| name.as_str()).collect();
                    assert_eq!(
                        names,
                        ["keebye.db", "keebye.db-shm", "keebye.db-wal"],
                        "{case}"
                    );
                    let readable = files.iter().any(|(_, bytes)| {
                        bytes
                            .windows(b"keep me".len())
                            .any(|part| part == b"keep me")
                    });
                    assert_eq!(readable, !encrypt, "{case}");
                    drop(db);
                    let _ = std::fs::remove_dir_all(path.parent().unwrap());
                }
            }
        }
    }

    #[test]
    fn a_copy_beside_a_history_that_does_not_open_is_left_alone() {
        // It may be all that can still be read.
        for key in [None, Some("f".repeat(64))] {
            for encrypt in [true, false] {
                let path = locked_history();
                let copy = path.with_file_name("keebye.db.dec-tmp");
                std::fs::write(&copy, "keep me").unwrap();
                let opened =
                    open_history_at(&path, encrypt, || Ok(key.clone()), || panic!("made a key"));
                assert!(opened.is_err());
                assert_eq!(std::fs::read(&copy).unwrap(), b"keep me");
                assert_old_history_opens(&path);
            }
        }
    }

    #[test]
    fn unlocked_history_never_asks_for_a_key() {
        let path = new_history_path();
        for _ in 0..2 {
            let db = open_history_at(
                &path,
                false,
                || panic!("asked for a key"),
                || panic!("created a key"),
            )
            .unwrap();
            save_a_row(&db, "keep me");
        }
        assert!(!db::is_locked(&path));
        // Turning the lock off with the right key brings the rows along.
        let locked = locked_history();
        let db = open_history_at(
            &locked,
            false,
            || Ok(Some(HISTORY_KEY.into())),
            || panic!("created a key"),
        )
        .unwrap();
        assert_eq!(db.latest().unwrap().unwrap().text, "keep me");
        assert!(!db::is_locked(&locked));
        drop(db);
        for path in [path, locked] {
            let _ = std::fs::remove_dir_all(path.parent().unwrap());
        }
    }

    #[test]
    fn every_history_problem_says_that_nothing_is_saved_and_what_to_do() {
        let folder = Path::new("keebye-data");
        for problem in [
            HistoryProblem::KeyMissing,
            HistoryProblem::KeyUnavailable,
            HistoryProblem::CannotOpen,
        ] {
            let message = problem.message(&folder.join("keebye.db"));
            assert!(message.contains("new dictations and chats are not being saved"));
            assert!(message.contains("Nothing was deleted"));
            assert!(message.contains("estart Keebye"));
            // A new history cannot be started while the key cannot be read.
            assert_eq!(
                message.contains("open the folder keebye-data and move"),
                problem != HistoryProblem::KeyUnavailable,
                "{message}"
            );
        }
    }

    #[test]
    fn isolated_debug_auth_skips_history_but_normal_and_release_keep_it() {
        assert!(skip_history_for_isolated_auth(true, true));
        assert!(!skip_history_for_isolated_auth(true, false));
        assert!(!skip_history_for_isolated_auth(false, true));
        assert!(!skip_history_for_isolated_auth(false, false));
    }

    #[test]
    fn download_consent_cannot_follow_a_stale_engine_or_entitlement() {
        for effective in [true, false] {
            assert!(
                requested_download_kind("parakeet_fp32", true, effective, "parakeet_int8").is_err()
            );
        }
        assert!(requested_download_kind("canary", false, true, "canary").is_err());
        assert!(requested_download_kind("canary", true, true, "parakeet_int8").is_err());
        assert!(requested_download_kind("parakeet_int8", true, true, "unknown").is_err());
        assert!(requested_download_kind("canary_unknown", true, false, "parakeet_int8").is_err());
    }

    #[test]
    fn download_results_identify_the_model_that_completed() {
        let done = ModelStatusPayload::ready("parakeet_int8_202612");
        let failed = ModelStatusPayload::error(LLM_MODEL, "Download interrupted");
        assert_eq!(
            serde_json::to_value(done).unwrap(),
            serde_json::json!({"model":"parakeet_int8_202612","status":"ready"})
        );
        assert_eq!(
            serde_json::to_value(failed).unwrap(),
            serde_json::json!({"model":"local_llm","status":"error","message":"Download interrupted"})
        );
    }

    fn assert_isolated_download(selected: &Path, active: PathBuf) {
        let files = Mutex::new(maintenance::SpeechFiles::default());
        let _guard = maintenance::claim(&files, maintenance::Operation::Download, active)
            .unwrap()
            .unwrap();
        assert_eq!(
            maintenance::status(&files, "speech", selected, false).reason,
            Some("missing")
        );
    }

    #[test]
    fn updated_parakeet_is_free_and_keeps_the_original_model_intact() {
        let key = "parakeet_int8_202612";
        let kind = requested_download_kind(key, false, false, key).unwrap();
        assert_eq!(effective_engine(key, false), kind);
        assert_eq!(model_name(kind), key);
        let dir = model_dir_for_kind(kind).unwrap();
        assert_ne!(dir, model_dir_for(Precision::Int8));
        assert_ne!(dir, model_dir_for(Precision::Fp32));
        assert_eq!(dir, with_dir_suffix(&base_model_dir(), "2026-12"));
        let bundle = kind.download_manifest().unwrap();
        assert_eq!(
            bundle.files.iter().map(|f| f.size).sum::<u64>(),
            660_162_990
        );
        assert!(bundle.files.iter().all(|f| f
            .url
            .contains("/resolve/2b137ccbd5ba5421c1e1391a227af0ab94a9beb5/")));
        assert_isolated_download(&dir, model_dir_for(Precision::Int8));
    }

    #[test]
    fn canary_versions_never_share_download_consent_or_progress() {
        let old = SttEngineKind::Canary;
        let new = SttEngineKind::CanaryDec2026;
        let original = model_dir_for_kind(old).unwrap();
        let december = model_dir_for_kind(new).unwrap();
        assert_eq!(original, base_model_dir().with_file_name("canary-v2"));
        assert_eq!(december, original.with_file_name("canary-v2-2026-12"));
        assert_isolated_download(&december, original.clone());
        assert_eq!(selected_progress(&december, Some(&(original, 42))), None);
        for (engine, key, other) in [
            (old, "canary", "canary_202612"),
            (new, "canary_202612", "canary"),
        ] {
            assert_eq!(model_name(engine), key);
            for effective in [false, true] {
                assert_eq!(
                    requested_download_kind(key, true, effective, key),
                    Ok(engine)
                );
                assert!(requested_download_kind(key, true, effective, other).is_err());
                assert!(requested_download_kind(key, false, effective, key).is_err());
            }
            assert!(requested_download_kind(key, false, false, "parakeet_int8").is_err());
            assert_eq!(
                effective_engine(key, false),
                SttEngineKind::Parakeet(Precision::Int8)
            );
        }
    }

    #[test]
    fn switching_canary_versions_is_atomic_across_capture_and_plan_changes() {
        let pro = Capabilities::for_status(Some("pro"));
        let free = Capabilities::default();
        let admission = Admission::default();
        admission.release();
        let original = Settings {
            stt_engine: "canary".into(),
            stt_language: "ro".into(),
            translate_to_english: true,
            ..Settings::default()
        };
        let mut current = original.clone();
        let december = Settings {
            stt_engine: "canary_202612".into(),
            ..original.clone()
        };
        assert!(admission.admit(Cmd::StartRecording));
        assert!(persist_settings_update(
            &mut current,
            &december,
            None,
            pro,
            &admission,
            |_| panic!("recording")
        )
        .is_err());
        assert_eq!(current, original);
        admission.release();
        assert!(validate_premium_change(&current, &december, free).is_err());
        persist_settings_update(
            &mut current,
            &december,
            Some(&original),
            pro,
            &admission,
            |_| Ok(()),
        )
        .unwrap();
        assert_eq!(current, december);
        assert!(should_prepare_model(&original, &current, pro));
        assert!(persist_settings_update(
            &mut current,
            &original,
            Some(&original),
            pro,
            &admission,
            |_| panic!("stale window")
        )
        .is_err());
        let paused =
            effective_status_with(&current, free, |_| panic!("translation cannot fall back"));
        assert_eq!(paused.model, "canary_202612");
        assert_eq!(paused.reason, Some("configuration"));
        let mut stale = current.clone();
        stale.stt_language = "en".into();
        stale.prepare_speech_change(&current).unwrap();
        assert!(validate_premium_change(&current, &stale, free).is_err());
        assert_eq!(current, december);
        assert_eq!(
            speech_engine(&current, pro),
            Ok(SttEngineKind::CanaryDec2026)
        );
    }

    #[test]
    fn a_paused_translation_keeps_its_source_until_access_is_restored() {
        let saved = Settings {
            stt_engine: "canary".into(),
            stt_language: "ro".into(),
            translate_to_english: true,
            ..Settings::default()
        };
        let mut stale_selection = saved.clone();
        stale_selection.stt_language = "en".into();
        stale_selection.prepare_speech_change(&saved).unwrap();
        assert!(!stale_selection.translate_to_english);
        assert!(
            validate_premium_change(&saved, &stale_selection, Capabilities::default()).is_err()
        );
        let mut plain = saved.clone();
        plain.stt_engine = "parakeet_int8".into();
        plain.prepare_speech_change(&saved).unwrap();
        assert!(validate_premium_change(&saved, &plain, Capabilities::default()).is_ok());
    }

    #[test]
    fn a_free_account_can_turn_a_saved_translation_off_and_dictate() {
        let free = Capabilities::default();
        let admission = Admission::default();
        admission.release();
        for engine in ["canary", "canary_202612"] {
            // The second language was never one that Canary knows.
            for language in ["ro", "ja"] {
                let saved = Settings {
                    stt_engine: engine.into(),
                    stt_language: language.into(),
                    translate_to_english: true,
                    ..Settings::default()
                };
                let refusal = speech_engine(&saved, free).unwrap_err();
                assert!(refusal.contains("Settings → Speech"), "{refusal}");
                assert!(refusal.contains("Translate into English"), "{refusal}");
                let plain = Settings {
                    translate_to_english: false,
                    ..saved.clone()
                };
                let mut current = saved.clone();
                persist_settings_update(&mut current, &plain, None, free, &admission, |_| Ok(()))
                    .unwrap();
                assert_eq!(current, plain);
                assert_eq!(
                    speech_engine(&current, free),
                    Ok(SttEngineKind::Parakeet(Precision::Int8))
                );
                assert!(persist_settings_update(
                    &mut current,
                    &saved,
                    None,
                    free,
                    &admission,
                    |_| { panic!("translation needs Pro") }
                )
                .is_err());
            }
        }
    }

    #[test]
    fn repairing_a_canary_source_warms_the_engine_without_reloading_on_every_language_change() {
        let pro = Capabilities::for_status(Some("pro"));
        let invalid = Settings {
            stt_engine: "canary".into(),
            stt_language: "unknown".into(),
            translate_to_english: true,
            ..Settings::default()
        };
        let mut fixed = invalid.clone();
        fixed.stt_language = "ro-RO".into();
        fixed.prepare_speech_change(&invalid).unwrap();
        assert!(should_prepare_model(&invalid, &fixed, pro));
        assert!(!should_prepare_model(
            &invalid,
            &fixed,
            Capabilities::default()
        ));
        let mut french = fixed.clone();
        french.stt_language = "fr".into();
        assert!(!should_prepare_model(&fixed, &french, pro));
        let mut english = fixed.clone();
        english.stt_language = "en-GB".into();
        english.prepare_speech_change(&fixed).unwrap();
        assert!(!english.translate_to_english);
        assert!(should_prepare_model(&fixed, &english, pro));
    }

    #[test]
    fn live_audio_scans_follow_the_effective_recognizer_even_with_previews_hidden() {
        let pro = Capabilities::for_status(Some("pro"));
        let free = Capabilities::default();
        for name in [
            "parakeet_int8",
            "parakeet_int8_202612",
            "parakeet_fp32",
            "canary",
            "canary_202612",
        ] {
            let selected = Settings {
                stt_engine: name.into(),
                stt_language: "ro".into(),
                translate_to_english: false,
                live_preview: false,
                ..Settings::default()
            };
            assert_eq!(
                supports_timed_words(speech_engine(&selected, pro).unwrap()),
                name.starts_with("parakeet")
            );
            assert!(supports_timed_words(
                speech_engine(&selected, free).unwrap()
            ));
        }
        assert!(!supports_timed_words(SttEngineKind::Native));
        assert!(!supports_timed_words(SttEngineKind::Cloud));
    }

    #[test]
    fn translation_never_routes_to_an_untranslated_engine() {
        let pro = Capabilities::for_status(Some("pro"));
        let free = Capabilities::default();
        let mut selected = Settings {
            stt_engine: "canary".into(),
            stt_language: "ro-RO".into(),
            translate_to_english: true,
            ..Settings::default()
        };
        assert_eq!(speech_engine(&selected, pro), Ok(SttEngineKind::Canary));
        let result = effective_status_with(&selected, free, |_| {
            panic!("never offer an untranslated download")
        });
        assert_eq!(result.model, "canary");
        assert_eq!(result.status, "error");
        assert_eq!(
            serde_json::to_value(&result).unwrap()["reason"],
            "configuration"
        );
        assert!(result.message.unwrap().contains("translation"));
        let mut unchanged = selected.clone();
        unchanged.history_enabled = !selected.history_enabled;
        assert!(validate_premium_change(&selected, &unchanged, free).is_ok());
        selected.stt_language = "en".into();
        assert!(speech_engine(&selected, pro).is_err());
        selected.stt_language = "unknown".into();
        assert!(speech_engine(&selected, pro).is_err());
        selected.stt_engine = "parakeet_int8".into();
        assert!(speech_engine(&selected, pro).is_err());
    }

    #[test]
    fn pill_follows_the_latched_route_and_never_replays_a_stale_destination() {
        use ask_rules::Destination;
        use settings::FactoryDestination;
        let mut settings = Settings::default();
        let mut plain = PipelineSnapshot::recording(Destination::Paste, &settings);
        plain.started = Instant::now().checked_sub(Duration::from_secs(3));
        let snapshot = serde_json::to_value(plain).unwrap();
        assert_eq!(snapshot["state"], "recording");
        assert!(snapshot.get("destination").is_none());
        assert!(snapshot["elapsedMs"].as_u64().unwrap() >= 3000);
        assert_eq!(
            serde_json::to_value(plain.reconcile("idle")).unwrap(),
            serde_json::json!({"state": "idle"})
        );
        settings.translate_to_english = true;
        assert_eq!(
            PipelineSnapshot::recording(Destination::Paste, &settings).destination,
            Some("english")
        );
        let answer = PipelineSnapshot::recording(Destination::Answer(QuestionId(42)), &settings);
        let mut data = serde_json::to_value(answer).unwrap();
        assert!(data
            .as_object_mut()
            .unwrap()
            .remove("elapsedMs")
            .unwrap()
            .is_u64());
        assert_eq!(
            data,
            serde_json::json!({"state":"recording","destination":"answer"})
        );
        settings.factory_target = true;
        for (target, label) in [
            (FactoryDestination::ChatGpt, "chatgpt"),
            (FactoryDestination::Claude, "claude"),
            (FactoryDestination::Tasks, "task"),
        ] {
            settings.factory_destination = target;
            let draft = PipelineSnapshot::recording(Destination::Factory, &settings);
            assert_eq!(draft.reconcile("recording").destination, Some(label));
            assert_eq!(draft.reconcile("idle"), PipelineSnapshot::plain("idle"));
            assert_eq!(draft.reconcile("transcribing").destination, None);
        }
        let idle = PipelineSnapshot::plain("idle");
        assert_eq!(
            idle.reconcile("recording"),
            PipelineSnapshot::plain("loading")
        );
    }

    #[test]
    fn setup_saves_languages_even_when_the_worker_is_still_loading() {
        let admission = Admission::default();
        let mut current = Settings::default();
        let updated = Settings {
            languages: vec!["ro".into(), "en".into()],
            ..current.clone()
        };
        let access = Capabilities::for_status(Some("free"));
        persist_settings_update(&mut current, &updated, None, access, &admission, |s| {
            assert_eq!(s.languages, ["ro", "en"]);
            assert!(!admission.admit(Cmd::StartRecording));
            Ok(())
        })
        .unwrap();
        assert_eq!(current.languages, ["ro", "en"]);
        assert_eq!(admission.state(), "loading");
        admission.release();
        assert!(admission.admit(Cmd::StartRecording));
    }

    #[test]
    fn changing_the_tray_source_requires_an_idle_recorder_and_persists_both_fields() {
        let access = Capabilities::for_status(Some("pro"));
        let admission = Admission::default();
        admission.release();
        let mut current = Settings {
            stt_engine: "canary".into(),
            stt_language: "ro".into(),
            translate_to_english: true,
            ..Settings::default()
        };
        let mut next = current.clone();
        next.stt_language = "en-GB".into();
        assert!(admission.admit(Cmd::StartRecording));
        assert!(persist_settings_update(
            &mut current,
            &next,
            None,
            access,
            &admission,
            |_| panic!("must not save")
        )
        .is_err());
        assert_eq!(current.stt_language, "ro");
        assert!(current.translate_to_english);
        admission.release();
        persist_settings_update(&mut current, &next, None, access, &admission, |s| {
            assert_eq!(s.stt_language, "en");
            assert!(!s.translate_to_english);
            Ok(())
        })
        .unwrap();
        assert_eq!(current.stt_language, "en");
        assert!(!current.translate_to_english);
        assert!(persist_settings_update(
            &mut current,
            &next,
            None,
            access,
            &admission,
            |_| panic!("invalid source")
        )
        .is_err());
        next.stt_language = "ro".into();
        assert!(persist_settings_update(
            &mut current,
            &next,
            None,
            Capabilities::default(),
            &admission,
            |_| panic!("missing access")
        )
        .is_err());
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_does_not_report_apple_speech_as_ready() {
        let native = Settings {
            stt_engine: "native".into(),
            ..Settings::default()
        };
        assert!(speech_engine(&native, Capabilities::default()).is_err());
        let mut requested = native;
        assert!(requested
            .prepare_speech_change(&Settings::default())
            .is_err());
    }

    #[test]
    fn cloud_readiness_requires_both_build_availability_and_current_access() {
        for (plan, offered) in [(None, true), (Some("free"), true), (Some("pro"), false)] {
            let denied = Capabilities::for_status_with_cloud(plan, offered);
            let status = effective_status_with(
                &Settings {
                    stt_engine: "cloud".into(),
                    ..Settings::default()
                },
                denied,
                |_| panic!("a blocked selection must not query or fall back to another engine"),
            );
            assert_eq!(status.model, "cloud");
            assert_eq!(status.status, "error");
            assert_eq!(status.message.as_deref(), Some(CLOUD_UNAVAILABLE));
        }
        let allowed = Capabilities::for_status_with_cloud(Some("pro"), true);
        let status = effective_status_with(
            &Settings {
                stt_engine: "cloud".into(),
                ..Settings::default()
            },
            allowed,
            model_status_for_kind,
        );
        assert_eq!(status.model, "cloud");
        assert_eq!(status.status, "ready");
        assert!(status.message.is_none());
    }

    #[test]
    fn effective_model_status_uses_free_fallback_presence_not_cached_canary() {
        let selected = Settings {
            stt_engine: "canary".into(),
            ..Settings::default()
        };
        for (canary_present, int8_present) in [(true, false), (false, true)] {
            let query = |kind| {
                model_status_for(
                    model_name(kind),
                    match kind {
                        SttEngineKind::Canary => canary_present,
                        SttEngineKind::Parakeet(Precision::Int8) => int8_present,
                        _ => panic!("unexpected model"),
                    },
                    false,
                )
            };
            let free = effective_status_with(&selected, Default::default(), query);
            assert_eq!(free.model, "parakeet_int8");
            assert_eq!(free.status, if int8_present { "ready" } else { "error" });
            let pro = effective_status_with(
                &selected,
                crate::entitlements::Capabilities::for_status(Some("pro")),
                query,
            );
            assert_eq!(pro.model, "canary");
            assert_eq!(pro.status, if canary_present { "ready" } else { "error" });
            assert_eq!(selected.stt_engine, "canary");
        }
    }

    #[test]
    fn effective_model_explicit_download_targets_int8_without_changing_preference() {
        let selected = Settings {
            stt_engine: "canary".into(),
            ..Settings::default()
        };
        let kind =
            requested_download_kind(&selected.stt_engine, false, true, "parakeet_int8").unwrap();
        assert_eq!(kind, SttEngineKind::Parakeet(Precision::Int8));
        assert_eq!(
            model_dir_for_kind(kind),
            Some(model_dir_for(Precision::Int8))
        );
        assert_eq!(selected.stt_engine, "canary");
        assert!(requested_download_kind(&selected.stt_engine, false, false, "canary").is_err());
        assert_eq!(
            requested_download_kind(&selected.stt_engine, true, true, "canary").unwrap(),
            SttEngineKind::Canary
        );
        assert_eq!(
            requested_download_kind("parakeet_fp32", false, true, "parakeet_fp32").unwrap(),
            SttEngineKind::Parakeet(Precision::Fp32)
        );
        assert_eq!(
            requested_download_kind("native", false, true, "native").unwrap(),
            SttEngineKind::Native
        );
        // The cloud engine has no model: nothing is ever requested for it.
        assert_eq!(
            requested_download_kind("cloud", false, true, "cloud").unwrap(),
            SttEngineKind::Cloud
        );
        assert!(SttEngineKind::Cloud.download_manifest().is_none());
        assert!(model_dir_for_kind(SttEngineKind::Cloud).is_none());
    }

    #[test]
    fn the_cloud_engine_is_pro_only_and_is_never_swapped_for_a_local_one() {
        let free = crate::entitlements::Capabilities::for_status_with_cloud(Some("free"), true);
        let pro = crate::entitlements::Capabilities::for_status_with_cloud(Some("pro"), true);
        // The selection stands whatever the plan: a lapsed account gets an
        // error from `run`, not a silent on-device transcription.
        assert_eq!(effective_engine("cloud", false), SttEngineKind::Cloud);
        assert_eq!(effective_engine("cloud", true), SttEngineKind::Cloud);
        assert!(pro.cloud_stt && !free.cloud_stt);
        assert_eq!(cloud_language(&["ro".into()]), "ro");
        assert_eq!(cloud_language(&[]), "");
        assert_eq!(cloud_language(&["ro".into(), "en".into()]), "");
    }

    #[test]
    fn cloud_scope_starts_fresh_on_every_cloud_press_and_preserves_local_preroll() {
        let gate = MicGate::new();
        let local = Settings::default();
        let settings = Mutex::new(local.clone());
        let before = gate.input_epoch();
        gate.chord();
        assert_eq!(
            begin_capture(&settings, &gate),
            local.factory_modifier_enum()
        );
        assert!(!gate.chorded());
        assert_eq!(gate.input_epoch(), before);
        settings.lock().unwrap().stt_engine = "cloud".into();
        begin_capture(&settings, &gate);
        let first = gate.input_epoch();
        assert_ne!(first, before);
        begin_capture(&settings, &gate);
        assert_ne!(gate.input_epoch(), first);
    }

    #[test]
    fn cloud_scope_rechecks_consent_after_preparing_audio_without_holding_the_lock() {
        let settings = Mutex::new(Settings {
            stt_engine: "cloud".into(),
            ..Settings::default()
        });
        authorize_cloud_dispatch(&settings).unwrap();
        // A local selection after the initial engine snapshot wins.
        settings.try_lock().unwrap().stt_engine = "native".into();
        assert!(authorize_cloud_dispatch(&settings).is_err());
        assert!(settings.try_lock().is_ok());
    }

    #[test]
    fn a_recording_cannot_change_assistants_or_language_mid_sentence() {
        let pro = crate::entitlements::Capabilities::for_status(Some("pro"));
        let admission = Admission::default();
        admission.release();
        let mut current = Settings {
            factory_target: true,
            ..Default::default()
        };
        assert!(admission.admit(Cmd::StartRecording));
        for change in [
            Settings {
                factory_destination: settings::FactoryDestination::Claude,
                ..current.clone()
            },
            Settings {
                task_agent: "claude".into(),
                ..current.clone()
            },
            Settings {
                stt_language: "ro".into(),
                ..current.clone()
            },
            Settings {
                stt_engine: "canary".into(),
                ..current.clone()
            },
            Settings {
                languages: vec!["ro".into()],
                ..current.clone()
            },
        ] {
            let err = persist_settings_update(&mut current, &change, None, pro, &admission, |_| {
                panic!("unexpected write")
            });
            assert!(err.unwrap_err().contains("Finish or cancel"));
        }
        let disabled = Settings {
            factory_target: false,
            ..current.clone()
        };
        persist_settings_update(&mut current, &disabled, None, pro, &admission, |_| Ok(()))
            .unwrap();
        assert!(!current.factory_target);
    }

    #[test]
    fn cloud_scope_blocks_activation_until_the_admitted_cycle_finishes() {
        let pro = crate::entitlements::Capabilities::for_status_with_cloud(Some("pro"), true);
        let admission = Admission::default();
        admission.release();
        let local = Settings::default();
        let mut current = local.clone();
        let cloud = Settings {
            stt_engine: "cloud".into(),
            ..local.clone()
        };
        for cmd in [Cmd::StartRecording, Cmd::StopAndInsert] {
            assert!(admission.admit(cmd));
            let result =
                persist_settings_update(&mut current, &cloud, None, pro, &admission, |_| {
                    panic!("an active or queued local capture must never be redirected")
                });
            assert!(result.unwrap_err().contains("Finish or cancel"));
            assert_eq!(current, local);
        }
        admission.finished(Cmd::StopAndInsert, true);
        assert!(
            persist_settings_update(&mut current, &cloud, None, pro, &admission, |_| {
                assert!(!admission.admit(Cmd::StartRecording));
                Err("disk full".into())
            })
            .is_err()
        );
        assert_eq!(current, local);
        assert!(admission.cycle_idle());
        persist_settings_update(&mut current, &cloud, None, pro, &admission, |_| {
            assert!(!admission.admit(Cmd::StartRecording));
            Ok(())
        })
        .unwrap();
        assert_eq!(current, cloud);
        assert!(admission.admit(Cmd::StartRecording));
        // Revocation and unrelated edits stay available. Re-enabling cloud
        // would include samples gathered after revocation, so must wait.
        let mut edited = cloud.clone();
        edited.auto_gain = !edited.auto_gain;
        persist_settings_update(&mut current, &edited, None, pro, &admission, |_| Ok(())).unwrap();
        persist_settings_update(&mut current, &local, None, pro, &admission, |_| Ok(())).unwrap();
        assert_eq!(current, local);
        assert!(
            persist_settings_update(&mut current, &cloud, None, pro, &admission, |_| {
                panic!("cannot reactivate during the same capture")
            })
            .is_err()
        );
    }

    #[test]
    fn settings_cas_conflict_preserves_latest_without_validation_or_persistence() {
        let expected = Settings::default();
        let mut latest = expected.clone();
        latest.dictionary.push(("latest".into(), "keep me".into()));
        let preserved = latest.clone();
        let mut stale_edit = expected.clone();
        stale_edit.hotkey = "invalid".into(); // conflict wins before validation
        let result = persist_settings_update(
            &mut latest,
            &stale_edit,
            Some(&expected),
            crate::entitlements::Capabilities::default(),
            &Admission::default(),
            |_| panic!("conflict must not write"),
        );
        assert!(result.unwrap_err().starts_with("Settings conflict:"));
        assert_eq!(latest, preserved);
    }

    #[test]
    fn invalid_snippets_never_persist_and_free_accounts_can_save_valid_snippets() {
        let mut current = Settings::default();
        let expected = current.clone();
        let mut new = current.clone();
        new.voice_snippets = vec![("Reply".into(), "a".into()), ("reply!".into(), "b".into())];
        assert!(persist_settings_update(
            &mut current,
            &new,
            Some(&expected),
            crate::entitlements::Capabilities::default(),
            &Admission::default(),
            |_| panic!("invalid entries must not persist")
        )
        .is_err());
        assert_eq!(current, expected);
        new.voice_snippets = vec![("reply".into(), "line one\nline two".into())];
        persist_settings_update(
            &mut current,
            &new,
            Some(&expected),
            crate::entitlements::Capabilities::default(),
            &Admission::default(),
            |_| Ok(()),
        )
        .unwrap();
        assert_eq!(current.voice_snippets[0].1, "line one\nline two");
    }

    #[test]
    fn settings_cas_matching_snapshot_persists_and_updates_latest() {
        let expected = Settings::default();
        let mut latest = expected.clone();
        let mut new = expected.clone();
        new.auto_gain = !new.auto_gain;
        let mut persisted = None;
        let old = persist_settings_update(
            &mut latest,
            &new,
            Some(&expected),
            crate::entitlements::Capabilities::default(),
            &Admission::default(),
            |value| {
                persisted = Some(value.clone());
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(old, expected);
        assert_eq!(persisted, Some(new.clone()));
        assert_eq!(latest, new);
    }

    #[test]
    fn the_text_is_cleaned_up_in_the_languages_it_can_be_in() {
        let new = |codes: &[&str]| {
            Languages::new(&codes.iter().map(|c| c.to_string()).collect::<Vec<_>>())
        };
        let mut settings = Settings {
            languages: vec!["en".into(), "de".into()],
            stt_language: "pt".into(),
            ..Settings::default()
        };
        assert_eq!(written_languages(&settings, true), new(&["en", "de"]));
        // Canary only hears its own language, whatever was chosen in setup.
        settings.stt_engine = "canary".into();
        assert_eq!(written_languages(&settings, true), new(&["pt"]));
        settings.translate_to_english = true;
        assert_eq!(written_languages(&settings, true), new(&["en"]));
        // Without Pro, Parakeet listens instead of Canary.
        assert_eq!(written_languages(&settings, false), new(&["en", "de"]));
        // Apple Speech hears one language, and an empty list is not "any language".
        settings.stt_engine = "native".into();
        #[cfg(target_os = "macos")]
        assert_ne!(written_languages(&settings, true), new(&["en", "de"]));
        assert_ne!(written_languages(&settings, true), new(&[]));
        let old = Settings::default();
        assert_ne!(written_languages(&old, true), new(&[]));
    }

    #[test]
    fn an_old_install_is_cleaned_up_in_the_languages_of_the_computer() {
        let typed = |computer: &[&str], said: &str| {
            let computer = computer.iter().map(|tag| tag.to_string()).collect();
            keebye_core::cleanup::cleanup(said, &never_chosen(computer))
        };
        for computer in [&["en-US"][..], &["en-GB", "ro-RO"], &[]] {
            assert_eq!(typed(computer, "Deploy um tomorrow"), "Deploy tomorrow.");
            let said = "create a a new branch";
            assert_eq!(typed(computer, said), "Create a new branch.");
        }
        let said = "Er bat um Hilfe.";
        assert_eq!(typed(&["de-DE"], said), said);
        let said = "I think um we should go.";
        assert_eq!(typed(&["de-DE"], said), "I think we should go.");
    }

    #[test]
    fn terminal_mode_and_voice_commands_are_pro_only() {
        let free = crate::entitlements::Capabilities::default();
        let pro = crate::entitlements::Capabilities::for_status(Some("pro"));
        // Free: plain dictation in a terminal, and no voice commands.
        assert_eq!(pro_switches(true, true, free), (false, false));
        assert_eq!(pro_switches(true, true, pro), (true, true));
        // Pro still follows the user's own switches.
        assert_eq!(pro_switches(false, true, pro), (false, true));
        assert_eq!(pro_switches(true, false, pro), (true, false));
    }

    #[test]
    fn onboarding_profile_fields_persist_through_set_settings_for_free_accounts() {
        let mut latest = Settings::default();
        let expected = latest.clone();
        let mut new = latest.clone();
        new.languages = vec!["en".into(), "de".into()];
        new.use_cases = vec!["coding".into()];
        new.onboarding_step = 2;
        let mut persisted = None;
        let admission = Admission::default();
        admission.release();
        persist_settings_update(
            &mut latest,
            &new,
            Some(&expected),
            crate::entitlements::Capabilities::default(),
            &admission,
            |value| {
                persisted = Some(value.clone());
                Ok(())
            },
        )
        .unwrap();
        let persisted = persisted.unwrap();
        assert_eq!(persisted.languages, new.languages);
        assert_eq!(persisted.use_cases, new.use_cases);
        assert_eq!(persisted.onboarding_step, 2);
        assert_eq!(latest, new);
    }

    #[test]
    fn settings_cas_omitted_expected_is_compatible_and_failed_save_preserves_state() {
        let mut latest = Settings::default();
        let original = latest.clone();
        let mut new = latest.clone();
        new.auto_gain = !new.auto_gain;
        let caps = crate::entitlements::Capabilities::default();
        assert!(persist_settings_update(
            &mut latest,
            &new,
            None,
            caps,
            &Admission::default(),
            |_| Err("disk full".into())
        )
        .is_err());
        assert_eq!(latest, original);
        assert!(persist_settings_update(
            &mut latest,
            &new,
            None,
            caps,
            &Admission::default(),
            |_| Ok(())
        )
        .is_ok());
        assert_eq!(latest, new);
    }

    #[test]
    fn a_live_listener_can_lack_permission_to_post_keys() {
        let ready = availability_for(true, true, true, true, true, false, false);
        assert_eq!(ready.clone().check_insertion(|| true), ready);
        let blocked = ready.check_insertion(|| false);
        assert_eq!(blocked.reason, AvailabilityReason::Insertion);
        assert!(!blocked.available);
        let busy = availability_for(true, true, true, true, false, false, false);
        assert_eq!(busy.clone().check_insertion(|| panic!("unneeded")), busy);
    }

    #[test]
    fn availability_reports_each_gate_and_only_ready_is_available() {
        use AvailabilityReason::*;
        for (auth, enabled, permissions, shortcut, idle, secure, reason) in [
            (false, true, true, true, true, false, SignedOut),
            (true, false, true, true, true, false, Disabled),
            (true, true, false, true, true, false, Permissions),
            (true, true, false, false, true, false, Permissions),
            (true, true, true, false, true, false, Shortcut),
            (true, true, true, true, false, false, Busy),
            (true, true, true, true, true, true, SecureInput),
            (true, true, true, true, false, true, SecureInput),
            (true, true, true, true, true, false, Ready),
        ] {
            let dto = availability_for(auth, enabled, permissions, shortcut, idle, secure, false);
            assert_eq!(dto.available, reason == AvailabilityReason::Ready);
            assert_eq!(dto.reason, reason);
        }
    }

    #[test]
    fn a_password_prompt_in_a_terminal_pauses_dictation_until_it_ends() {
        use super::pane::tests::{pane, Fake};
        use AvailabilityReason::*;
        let to = Fake::at(pane("a", "zsh"));
        let reason = |idle| {
            let prompt = super::pane::at_password(&to);
            availability_for(true, true, true, true, idle, false, prompt).reason
        };
        assert_eq!(reason(true), Ready);
        to.secret.borrow_mut().push("a");
        assert_eq!(reason(true), SecureInput);
        // A recording goes on, and its words are not typed into the prompt.
        assert_eq!(reason(false), Busy);
        to.focused.replace(Some(pane("b", "zsh")));
        assert_eq!(reason(true), Ready);
        to.focused.replace(Some(pane("a", "zsh")));
        assert_eq!(reason(true), SecureInput);
        to.secret.borrow_mut().clear();
        assert_eq!(reason(true), Ready);
    }

    #[test]
    fn a_reply_under_review_outlives_a_password_field_but_not_the_account() {
        use AvailabilityReason::*;
        for reason in [SecureInput, Permissions, Shortcut] {
            assert_eq!(reason.ends(true), Some(Ends::Recording), "{reason:?}");
            assert_eq!(reason.ends(false), Some(Ends::RecordingAndReview));
        }
        assert_eq!(SignedOut.ends(false), Some(Ends::RecordingAndReview));
        for reason in [Ready, Busy, Insertion, Disabled] {
            assert_eq!(reason.ends(true), None, "{reason:?}");
        }
    }

    #[test]
    fn free_preserves_cached_premium_preferences_but_uses_free_engine() {
        let caps = crate::entitlements::Capabilities::default();
        let old = Settings {
            stt_engine: "canary".into(),
            polish_mode: POLISH_MODE_LOCAL_LLM.into(),
            ..Settings::default()
        };
        let mut new = old.clone();
        new.auto_gain = !old.auto_gain;
        assert!(validate_premium_change(&old, &new, caps).is_ok());
        assert_eq!(new.stt_engine, "canary");
        assert_eq!(new.polish_mode, POLISH_MODE_LOCAL_LLM);
        assert_eq!(
            effective_engine(&new.stt_engine, false),
            SttEngineKind::Parakeet(Precision::Int8)
        );
        assert_eq!(
            effective_engine("parakeet_fp32", false),
            SttEngineKind::Parakeet(Precision::Fp32)
        );
        assert_eq!(effective_engine("canary", true), SttEngineKind::Canary);
        assert!(validate_premium_change(&Settings::default(), &new, caps).is_err());
        new.stt_engine = "cloud".into();
        assert_eq!(
            validate_premium_change(&Settings::default(), &new, caps),
            Err("Cloud transcription requires Pro.".into())
        );
        new.stt_engine = Settings::default().stt_engine;
        assert!(validate_premium_change(&Settings::default(), &new, caps).is_err());
    }

    #[test]
    fn a_processor_that_cannot_run_ai_polish_is_not_given_the_download() {
        use PolishState::*;
        let reason = check_processor(Unsupported).unwrap_err();
        assert!(reason.contains("processor"), "{reason}");
        assert!(reason.contains("standard cleanup"), "{reason}");
        for state in [Off, Loading, Ready, Failed] {
            assert_eq!(check_processor(state), Ok(()), "{state:?}");
        }
    }

    #[test]
    fn apple_speech_is_warmed_up_at_launch_and_when_it_is_chosen() {
        let with = |engine: &str| Settings {
            stt_engine: engine.into(),
            ..Settings::default()
        };
        let native = with("native");
        assert!(chose_apple_speech(None, &native));
        // Another setting was saved.
        assert!(!chose_apple_speech(Some(&native), &native));
        for other in ["parakeet_int8", "parakeet_fp32", "canary", "cloud"] {
            let other = with(other);
            assert!(chose_apple_speech(Some(&other), &native));
            assert!(!chose_apple_speech(Some(&native), &other));
            assert!(!chose_apple_speech(None, &other));
        }
    }

    #[test]
    fn selected_model_progress_never_belongs_to_another_engine() {
        let progress = (PathBuf::from("models/parakeet-v3"), 42);
        assert_eq!(
            selected_progress(Path::new("models/parakeet-v3"), Some(&progress)),
            Some(42)
        );
        assert_eq!(
            selected_progress(Path::new("models/canary-v2"), Some(&progress)),
            None
        );
        assert_eq!(
            selected_progress(Path::new("models/parakeet-v3"), None),
            None
        );
    }

    #[test]
    fn returning_to_installed_key_must_wake_controller_for_pending_rekey() {
        let (tx, rx) = mpsc::channel();
        queue_rekey(&tx, HotKey::Fn);
        // Fn may already be queued or installing when the next save returns to RightCmd.
        queue_rekey(&tx, HotKey::RightCmd);
        assert!(matches!(rx.try_recv(), Ok(TapMsg::RestartWith(HotKey::Fn))));
        assert!(matches!(
            rx.try_recv(),
            Ok(TapMsg::RestartWith(HotKey::RightCmd))
        ));
    }

    #[test]
    fn stale_request_uses_latest_desired_key_without_recreating_installed_tap() {
        assert_eq!(
            tap_replacement_key(HotKey::Fn, HotKey::RightCmd, Some(HotKey::RightCmd)),
            None
        );
    }

    #[test]
    fn save_during_install_is_reconciled_back_to_latest_key() {
        assert_eq!(
            tap_replacement_key(HotKey::Fn, HotKey::RightCmd, Some(HotKey::Fn)),
            Some(HotKey::RightCmd)
        );
    }

    #[test]
    fn only_a_trusted_live_listener_can_survive_a_refused_rekey() {
        assert!(keep_listener(true, true));
        assert!(!keep_listener(true, false));
        assert!(!keep_listener(false, true));
        assert!(!keep_listener(false, false));
    }

    #[test]
    fn failed_rekey_can_retry_with_or_without_an_incumbent() {
        for installed in [None, Some(HotKey::RightCmd)] {
            let (tx, rx) = mpsc::channel();
            queue_rekey(&tx, HotKey::Fn);
            assert!(matches!(rx.try_recv(), Ok(TapMsg::RestartWith(HotKey::Fn))));
            assert_eq!(
                tap_replacement_key(HotKey::Fn, HotKey::Fn, installed),
                Some(HotKey::Fn)
            );
        }
    }

    #[test]
    fn duplicate_requests_do_not_replace_identical_installed_taps() {
        assert_eq!(
            tap_replacement_key(HotKey::Fn, HotKey::Fn, Some(HotKey::Fn)),
            None
        );
    }

    #[test]
    fn absent_model_restart_requires_explicit_download_even_after_onboarding() {
        // Startup has no explicit download request. Onboarding completion is
        // deliberately not an input: neither completed nor interrupted setup
        // authorizes a new download on launch.
        assert!(!model_download_requested(false, false));
    }

    #[test]
    fn onboarding_and_settings_explicit_download_can_start_or_resume_missing_model() {
        assert!(model_download_requested(false, true));
        assert!(!model_download_requested(true, true));
        assert!(!model_download_requested(true, false));
    }

    #[test]
    fn absent_idle_model_reports_actionable_error_not_download_progress() {
        let status = model_status_for("parakeet_int8", false, false);
        assert_eq!(status.status, "error");
        assert_eq!(serde_json::to_value(&status).unwrap()["reason"], "missing");
        assert!(status.message.unwrap().contains("Download"));
        assert_eq!(status.pct, None);
    }

    #[test]
    fn only_active_missing_model_reports_downloading() {
        assert_eq!(
            model_status_for("parakeet_int8", false, true).status,
            "downloading"
        );
        assert_eq!(
            model_status_for("parakeet_int8", true, true).status,
            "ready"
        );
        assert_eq!(
            model_status_for("parakeet_int8", true, false).status,
            "ready"
        );
    }
}

#[cfg(test)]
mod encryption_integration_tests {
    //! Exercises the REAL `open_history_db` startup path — the same function
    //! `launch()` calls — against an isolated `KEEBYE_DB_PATH`, hitting the real
    //! OS keychain and real SQLCipher. `#[ignore]`d because it touches the
    //! keychain (`com.keebye.app`/`db-key`) and so shouldn't run in headless CI;
    //! run explicitly: `cargo test --lib encryption_integration -- --ignored`.
    use super::*;

    #[test]
    #[ignore = "touches the OS keychain; run explicitly"]
    fn startup_encrypts_an_existing_plaintext_history_db() {
        let dir = std::env::temp_dir().join("keebye_enc_integration");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("keebye.db");
        // SAFETY: single-threaded ignored test; no other test reads this env.
        std::env::set_var("KEEBYE_DB_PATH", &path);

        // Simulate an existing v0.1.0 user: a plaintext DB with one saved row.
        {
            let db = Db::open(&path).unwrap();
            db.record(&db::NewDictation {
                metrics: None,
                text: "pre-existing secret".to_string(),
                engine: "canary".to_string(),
                language: "en".to_string(),
                translated: false,
                target_bundle: None,
            })
            .unwrap();
        }
        assert!(db::is_plaintext_sqlite(&path), "seeded DB starts plaintext");

        // The real startup path with encryption on (the default).
        let history = open_history_db(true).expect("encrypted history opens");

        // On disk the file is now ciphertext, and the pre-existing row survived.
        assert!(
            !db::is_plaintext_sqlite(&path),
            "DB is encrypted after startup"
        );
        let bytes = std::fs::read(&path).unwrap();
        assert!(
            !bytes.windows(19).any(|w| w == b"pre-existing secret"),
            "no plaintext transcript left in the encrypted file"
        );
        assert_eq!(
            history.latest().unwrap().unwrap().text,
            "pre-existing secret",
            "history is readable through the encrypted connection"
        );

        std::env::remove_var("KEEBYE_DB_PATH");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

fn capabilities(app: &AppHandle) -> crate::entitlements::Capabilities {
    app.state::<crate::auth::AuthState>().capabilities()
}

fn effective_engine(setting: &str, canary: bool) -> SttEngineKind {
    match SttEngineKind::parse(setting) {
        kind if kind.is_canary() && !canary => SttEngineKind::Parakeet(Precision::Int8),
        kind => kind,
    }
}

/// The languages a transcript can be in. Canary hears only the one that is set
/// for it, and may translate it. Apple Speech hears the one of the system,
/// whatever the user chose.
fn written_languages(settings: &Settings, canary: bool) -> Languages {
    match effective_engine(&settings.stt_engine, canary) {
        #[cfg(target_os = "macos")]
        SttEngineKind::Native => Languages::new(&[stt::apple_speech::system_language()]),
        kind if !kind.is_canary() && settings.languages.is_empty() => {
            never_chosen(crate::first_run::system_languages())
        }
        kind if !kind.is_canary() => Languages::new(&settings.languages),
        _ if settings.translate_to_english => Languages::new(&["en".into()]),
        _ => Languages::new(std::slice::from_ref(&settings.stt_language)),
    }
}

/// The languages of somebody whose Keebye is older than the question: those of the
/// computer, and English, which Settings shows as chosen until then. The setting
/// stays empty, because it also decides which letters may be typed.
fn never_chosen(mut computer: Vec<String>) -> Languages {
    computer.push("en".into());
    Languages::new(&computer)
}

/// The language to name to the cloud engine: the one language the user says
/// they speak, or empty (detect it) when they named none or several.
fn cloud_language(languages: &[String]) -> String {
    match languages {
        [only] => only.clone(),
        _ => String::new(),
    }
}

fn validate_premium_change(
    old: &Settings,
    new: &Settings,
    caps: crate::entitlements::Capabilities,
) -> Result<(), String> {
    let kind = SttEngineKind::parse(&new.stt_engine);
    if !caps.canary && kind.is_canary() && new.stt_language != old.stt_language {
        return Err("Changing the Canary language requires Pro.".into());
    }
    if new.translate_to_english && !old.translate_to_english && !caps.canary {
        return Err("Translation requires Canary access.".into());
    }
    if new.stt_engine != old.stt_engine && kind.is_canary() && !caps.canary {
        return Err("Canary requires Pro.".into());
    }
    if new.stt_engine != old.stt_engine && kind == SttEngineKind::Cloud && !caps.cloud_stt {
        return Err("Cloud transcription requires Pro.".into());
    }
    if new.polish_mode != old.polish_mode
        && new.polish_mode == POLISH_MODE_LOCAL_LLM
        && !caps.local_llm
    {
        return Err("Local AI polish requires Pro.".into());
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AvailabilityReason {
    Ready,
    SignedOut,
    Disabled,
    Permissions,
    SecureInput,
    Insertion,
    Shortcut,
    Busy,
}
/// What is over when dictation becomes unavailable.
#[derive(Debug, PartialEq)]
enum Ends {
    Recording,
    RecordingAndReview,
}

impl AvailabilityReason {
    /// Only a lost account takes a reply with it that waits to be approved. A
    /// password field, a permission or the shortcut stops the recording.
    fn ends(&self, signed_in: bool) -> Option<Ends> {
        match self {
            _ if !signed_in => Some(Ends::RecordingAndReview),
            Self::Permissions | Self::SecureInput | Self::Shortcut => Some(Ends::Recording),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct DictationAvailability {
    pub available: bool,
    pub reason: AvailabilityReason,
}

#[cfg(any(target_os = "macos", test))]
impl DictationAvailability {
    // A session tap may work even when macOS refuses to post a paste.
    // Keep recording and the manual clipboard fallback available in that case.
    fn check_insertion(mut self, allowed: impl FnOnce() -> bool) -> Self {
        if self.available && !allowed() {
            self.available = false;
            self.reason = AvailabilityReason::Insertion;
        }
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct PipelineSnapshot {
    pub state: &'static str,
    // Only closed, non-identifying labels. Do not send question IDs,
    // project paths, application data or recorded words to this indicator.
    #[serde(skip_serializing_if = "Option::is_none")]
    destination: Option<&'static str>,
    #[serde(
        rename = "elapsedMs",
        skip_serializing_if = "Option::is_none",
        serialize_with = "elapsed_recording"
    )]
    started: Option<Instant>,
}

// Use a monotonic duration so a newly attached webview can recover the
// clock without receiving an absolute timestamp or polling after startup.
fn elapsed_recording<S: serde::Serializer>(
    started: &Option<Instant>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.serialize_u64(started.map_or(0, |time| time.elapsed().as_millis() as u64))
}

impl PipelineSnapshot {
    fn plain(state: &'static str) -> Self {
        Self {
            state,
            destination: None,
            started: None,
        }
    }

    fn recording(route: ask_rules::Destination, settings: &Settings) -> Self {
        use ask_rules::Destination;
        use settings::FactoryDestination;
        let destination = match route {
            Destination::Paste if settings.translate_to_english => Some("english"),
            Destination::Paste => None,
            Destination::Answer(_) => Some("answer"),
            Destination::Factory if !settings.factory_target => Some("factory"),
            Destination::Factory => Some(match settings.factory_destination {
                FactoryDestination::ChatGpt => "chatgpt",
                FactoryDestination::Claude => "claude",
                FactoryDestination::Tasks => "task",
            }),
        };
        Self {
            state: "recording",
            destination,
            started: Some(Instant::now()),
        }
    }

    fn reconcile(self, admitted: &'static str) -> Self {
        match (admitted, self.state) {
            ("recording", "recording") | ("transcribing", "injecting" | "dispatching") => self,
            ("recording", _) => Self::plain("loading"),
            _ => Self::plain(admitted),
        }
    }
}

impl AppState {
    fn availability(&self) -> DictationAvailability {
        let status = availability_for(
            self.auth_ok.load(Ordering::Acquire),
            self.dictation_enabled(),
            self.microphone_ok.load(Ordering::Acquire),
            self.permissions_ok(),
            self.admission.state() == "idle",
            focus::secure_input_active(),
            self.password_prompt.load(Ordering::Acquire),
        );
        #[cfg(target_os = "macos")]
        let status = status.check_insertion(crate::paste_key::posting_allowed);
        status
    }
}

fn availability_for(
    auth: bool,
    enabled: bool,
    permissions: bool,
    shortcut: bool,
    idle: bool,
    secure: bool,
    prompt: bool,
) -> DictationAvailability {
    let reason = if !auth {
        AvailabilityReason::SignedOut
    } else if !enabled {
        AvailabilityReason::Disabled
    } else if !permissions {
        AvailabilityReason::Permissions
    } else if secure || (prompt && idle) {
        // A recording that a prompt in a terminal interrupts goes on: the
        // shortcut still works there, and no words are typed into the prompt.
        AvailabilityReason::SecureInput
    } else if !shortcut {
        AvailabilityReason::Shortcut
    } else if !idle {
        AvailabilityReason::Busy
    } else {
        AvailabilityReason::Ready
    };
    DictationAvailability {
        available: reason == AvailabilityReason::Ready,
        reason,
    }
}

#[tauri::command]
pub async fn dictation_availability(app: AppHandle) -> DictationAvailability {
    let permissions = permissions_status().await;
    let state = app.state::<AppState>();
    state.microphone_ok.store(
        permissions.microphone && permissions.accessibility,
        Ordering::Release,
    );
    let prompt = pane::at_password(&app);
    state.password_prompt.store(prompt, Ordering::Release);
    state.availability()
}

#[tauri::command]
pub fn pipeline_snapshot(state: tauri::State<'_, AppState>) -> PipelineSnapshot {
    let admitted = state.admission.state();
    let phase = *state.phase.lock().unwrap_or_else(|p| p.into_inner());
    phase.reconcile(admitted)
}

pub(crate) fn emit_availability(app: &AppHandle) {
    if let Some(state) = app.try_state::<AppState>() {
        let _ = app.emit("dictation-availability", state.availability());
    }
}

/// OS permission checks and UI publication stay off the native callback.
pub(crate) fn watch_availability(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut previous = None;
        loop {
            app.state::<AppState>().expire_hotkey_capture();
            let current = dictation_availability(app.clone()).await;
            if previous.as_ref() != Some(&current) {
                let state = app.state::<AppState>();
                let signed_in = state.auth_ok.load(Ordering::Acquire);
                match current.reason.ends(signed_in) {
                    Some(Ends::RecordingAndReview) => state.suspend_capture(),
                    Some(Ends::Recording) => state.stop_capture(),
                    None => {}
                }
                let _ = app.emit("dictation-availability", &current);
                previous = Some(current);
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    });
}
