//! Session state machine — the orchestrator that turns hotkey commands into
//! record → transcribe → post-process → inject cycles. Whole-utterance snippets
//! bypass post-processing; capture metrics never count generated expansions.
//!
//! Each recording carries a [`Gesture`], latched when it starts: a plain
//! dictation is injected, a [`Gesture::SendToFactory`] transcript goes to the
//! [`Dispatcher`] port instead and is never pasted.
//!
//! A plain dictation that starts while a local agent's question is waiting
//! ([`Answerer::pending`]) is latched as that question's answer
//! ([`crate::ask::route`]): its transcript goes back to the agent through the
//! [`Answerer`] port and is never pasted. Cancelling such a recording leaves
//! the question waiting. For as long as such a recording runs the question
//! is held ([`Answerer::hold`]) so that it cannot time out under the answer;
//! the hold is given back ([`Answerer::release`]) whenever the session
//! returns to idle, however it got there.
//!
//! A dictation is transcribed while it is still being recorded: at each
//! pause [`Session::tick`] looks at the audio so far (decisions in
//! [`crate::segment`]). Finished sentences are kept for good, and if the
//! speaker says nothing more before release the look is already the answer.
//! Release then waits for the last sentence or two, or for nothing. A panic or
//! lost samples discard the preview. Only a same-language draft at the cursor
//! may recover the remaining audio when the capture is incomplete. Translations,
//! tasks and replies require a complete recording.
//!
//! A complete recording whose first words only *may* be missing
//! ([`Start::InDoubt`]) is never thrown away. It goes where it was meant to
//! go, and unless that is a plain dictation, the user is told. No key is
//! pressed and no snippet expanded. Whenever the start had to wait for its
//! microphone, even if nothing seems to be missing, a reply to an agent waits
//! for the user's approval and no key is pressed.
//!
//! Each look also gives the words heard so far, which go to [`Ui::preview`]
//! for the pill to show. Nothing is inserted before release; the preview is
//! cleared when the recording ends, and is not sent at all while
//! [`Policy::preview_allowed`] says no (the setting is off, or secure input
//! is on). A preview already showing when that changes is taken away at the
//! next tick, not at the next look: with secure input on, a look may be a
//! long time coming.
//!
//! A recording that gives nothing to insert says why, through [`Ui::error`]:
//! the microphone delivered only silence ([`NO_SOUND`]), there was sound but
//! the engine recognised no words ([`NO_WORDS`]), cleanup left no text,
//! or the engine failed. A recording that was not meant as a dictation
//! shows no error ([`meant`]): one too short to hold an utterance, or one made
//! while the hotkey was being used as a modifier for a shortcut.
//!
//! Side effects are expressed through PORT traits (implemented natively in the
//! Tauri layer), so the whole machine is deterministic and testable with fakes.
//! It runs synchronously: `handle` drives one command to completion. Threading
//! is a concern of the host, not of this pure machine.

use std::time::Duration;

use crate::ask::{self, Destination, QuestionId};
use crate::gesture::Gesture;
use crate::hotkey;
use crate::languages::Languages;
use crate::{
    cleanup, devtext, gain, hints, lexicon,
    metrics::{self, DictationMetrics},
    segment, snippets, voice_command,
};

/// The most audio from before the key went down that a capture starts with:
/// 500 ms. The microphone is kept running so the first word is not clipped.
pub const PREROLL_SAMPLES: usize = 8_000;

/// How long nothing was heard after the key press, for
/// [`CapturedAudio::check_start`]. The recording began `since_press` after it
/// and `waited` for its microphone. One that is already running makes up for
/// a late beginning, but only as far as its pre-roll reaches.
pub fn unheard(waited: Duration, since_press: Duration) -> Duration {
    let preroll = Duration::from_millis(PREROLL_SAMPLES as u64 / 16);
    waited.max(since_press.saturating_sub(preroll))
}

/// Audio after the key press below which a recording was not meant as a
/// dictation: 1.2 s. The pre-roll is not counted, since it was recorded
/// before anyone pressed anything; counting it made a hold of 400 ms, which
/// is any modifier shortcut done without hurry, look like a dictation.
///
/// Why 1.2 s: a modifier held for a shortcut, an app switch or a click comes
/// up again well inside a second. Saying anything at all means pressing,
/// speaking and letting go, and even "yes" takes longer than that with the
/// tail. A shorter recording that does give words is inserted as always;
/// this only decides whether one that gave nothing shows an error.
pub const ACCIDENT_SAMPLES: usize = 16_000 * 12 / 10;

/// The same length on the recorder's clock, excluding pre-roll and release tail.
pub const ACCIDENT_MS: u64 = 1_200;

/// Shown when every part of the capture was below the silence floor
/// ([`gain::is_silent`]): a muted, disconnected or wrong input.
pub const NO_SOUND: &str =
    "No sound from the microphone. Check that it is connected and not muted.";

/// Shown when there was sound but the engine wrote nothing.
pub const NO_WORDS: &str = "No words recognised. Try again, closer to the microphone.";

/// A blank translation is not evidence that the speaker was too far away.
const NO_TRANSLATION: &str =
    "No English translation. Check the source language or try a shorter phrase.";

/// Speech was recognised, but all of it was removed during cleanup.
const NO_TEXT: &str = "No words left after cleanup. Try dictating again.";

/// Said about a recording that was kept with [`Start::InDoubt`].
const FIRST_WORDS: &str = "The first words may be missing.";

/// What the user is told when the speech engine fails on a capture.
pub fn engine_failed(error: &anyhow::Error) -> String {
    format!("Couldn't transcribe: {error}")
}

/// Why a model was refused although a server answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BadDownload {
    /// The bytes are not the model this version was built for.
    Damaged,
    /// The answer was not the file.
    Unavailable,
}

impl std::fmt::Display for BadDownload {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Damaged => "not the expected model",
            Self::Unavailable => "the server did not send the file",
        })
    }
}

impl std::error::Error for BadDownload {}

/// What the user is told when a model could not be downloaded. The error
/// itself names web addresses and files, so it belongs in the log.
pub fn download_failed(error: &anyhow::Error) -> &'static str {
    // The network library wraps the system errors of a connection. One that
    // stands on its own is about a file on this computer.
    if let Some(file) = error.downcast_ref::<std::io::Error>() {
        return if file.kind() == std::io::ErrorKind::StorageFull {
            "Not enough disk space. Free some space and try again."
        } else {
            "Keebye could not save the model. Check that your user folder can be written to and try again."
        };
    }
    match error.downcast_ref() {
        Some(BadDownload::Damaged) => "The model arrived damaged, so Keebye did not keep it.",
        Some(BadDownload::Unavailable) => {
            "The server did not send the model. Try again in a few minutes."
        }
        None => "The download stopped. Check your internet connection and try again.",
    }
}

/// What is known about the first words of a recording.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    /// The microphone was running, so they are all there.
    Whole,
    /// The recording had to wait for its microphone. What was said meanwhile
    /// is lost. Nothing suggests that anything was, but [`segment`] does not
    /// notice every start that was cut.
    Waited,
    /// It had to wait and begins in the middle of a voice. That proves
    /// nothing: a whole sentence that began at once looks the same. So the
    /// words are kept, but nothing may act on them before the user has seen
    /// them.
    InDoubt,
}

/// One capture; privacy eligibility is snapshotted when the microphone gate opens.
pub struct CapturedAudio {
    pub samples: Vec<i16>,
    /// No chunk was dropped and the buffer never ran full. What is left of a
    /// recording that did lose something can say the opposite of what was said.
    pub complete: bool,
    pub start: Start,
    pub history_enabled_at_start: bool,
    /// How long the recording ran, from its start to the key coming up, by
    /// the recorder's clock. Used for empty streams and short pre-rolls.
    pub open_ms: u64,
    /// The hotkey was used as a modifier for another key or a mouse button
    /// while this was recorded (see [`crate::hotkey::Note::Chord`]).
    pub chorded: bool,
}

/// Whether a capture was meant as a dictation, so that one which gave
/// nothing deserves an error. A modifier shortcut never qualifies.
pub fn meant(capture: &CapturedAudio) -> bool {
    if capture.chorded {
        return false;
    }
    if capture.samples.is_empty() {
        return capture.open_ms >= ACCIDENT_MS;
    }
    // A cold device, recent cancellation or a resume can leave less than
    // 500 ms in the pre-roll. A deliberate hold can still qualify when the
    // clock and the captured audio both cover the full threshold.
    let len = capture.samples.len();
    len >= PREROLL_SAMPLES + ACCIDENT_SAMPLES
        || (len >= ACCIDENT_SAMPLES && capture.open_ms >= ACCIDENT_MS)
}

impl CapturedAudio {
    /// Preserve loss/overflow before draining resets the ring. Duration includes
    /// all retained PCM, including actual pre-roll; never add an assumed 500 ms.
    pub fn take(
        ring: &mut crate::ring::RingBuffer,
        losses_at_start: u64,
        history_enabled_at_start: bool,
    ) -> Self {
        let complete = !ring.overflowed()
            && ring.loss_events().load(std::sync::atomic::Ordering::SeqCst) == losses_at_start;
        Self {
            samples: ring.drain_all(),
            complete,
            start: Start::Whole,
            history_enabled_at_start,
            open_ms: 0,
            chorded: false,
        }
    }

    /// What was said while the start `waited` for its microphone may be
    /// missing, although no chunk was dropped. For the finished recording.
    pub fn check_start(&mut self, waited: Duration) {
        self.start = if segment::missed_the_start(waited, &self.samples) {
            Start::InDoubt
        } else if waited > segment::RUNNING {
            Start::Waited
        } else {
            Start::Whole
        };
    }
}

/// Running prose as it is pasted: with one trailing space, so the next
/// dictation does not run into it ("first.Second"). Used by an [`Injector`]
/// for [`Injector::inject_prose`]; a snippet's literal text and a shell
/// command go through [`Injector::inject`] and are pasted exactly as they are.
pub fn spaced_for_paste(text: &str) -> String {
    match !text.is_empty() && !text.ends_with(char::is_whitespace) {
        true => format!("{text} "),
        false => text.to_string(),
    }
}

/// Captures/records microphone audio.
pub trait Recorder {
    fn start(&mut self) -> anyhow::Result<()>;
    fn stop_and_take(&mut self) -> CapturedAudio;

    /// Called once after start. Hosts can opt out when the selected engine
    /// only recognizes a complete recording. Preview visibility is separate.
    fn supports_live_parts(&self) -> bool {
        true
    }

    /// The audio of the recording in flight from sample `from` onward, without
    /// ending it. `None` when that audio can no longer be addressed by position
    /// (the buffer overflowed) or the recorder cannot look ahead at all.
    fn peek(&mut self, _from: usize) -> Option<Vec<i16>> {
        None
    }
}

/// Turns PCM samples into text.
pub trait Stt {
    fn transcribe(&mut self, samples: &[i16]) -> anyhow::Result<String>;
    /// The same transcription as [`Stt::transcribe`], word by word with each
    /// word's position in `samples`. `None` when the engine in use cannot time
    /// its words; the session then never transcribes ahead.
    fn transcribe_words(&mut self, _samples: &[i16]) -> anyhow::Result<Option<Vec<segment::Word>>> {
        Ok(None)
    }
    /// Whether the last transcription used translation.
    fn translated(&self) -> bool {
        false
    }
    /// Also queried before inference on incomplete audio. Engines that
    /// switch modes or only flag successful translations must report the
    /// current capture's request here, even when no words were produced.
    fn translation_requested(&self) -> bool {
        self.translated()
    }
}

/// Inserts the final text into the frontmost app.
pub trait Injector {
    fn inject(
        &mut self,
        text: &str,
        metrics: Option<DictationMetrics>,
        history_enabled_at_start: bool,
    );
    /// Insert running prose (a dictated sentence, as opposed to a snippet's
    /// literal text or a shell command). An injector that pastes into an app
    /// follows it with a space (see [`spaced_for_paste`]); the default is
    /// [`Injector::inject`] unchanged.
    fn inject_prose(
        &mut self,
        text: &str,
        metrics: Option<DictationMetrics>,
        history_enabled_at_start: bool,
    ) {
        self.inject(text, metrics, history_enabled_at_start);
    }
    /// Press the key a spoken command stands for (see [`voice_command`])
    /// instead of inserting text. The secure-context rules that guard
    /// insertion guard this too. An injector that cannot press keys ignores
    /// it.
    fn press(&mut self, _command: voice_command::VoiceCommand, _history_enabled_at_start: bool) {}
}

/// Routes a finished draft only to the explicitly selected destination.
/// Capture-time history consent must still hold when delivery completes.
pub trait Dispatcher {
    fn dispatch(&mut self, text: &str, history_enabled_at_start: bool) -> Result<String, String>;
}

/// The dispatcher a [`Session`] starts with: refuses every send, so a
/// [`Gesture::SendToFactory`] can never fall through to pasting.
struct NoDispatcher;

impl Dispatcher for NoDispatcher {
    fn dispatch(&mut self, _text: &str, _history_enabled_at_start: bool) -> Result<String, String> {
        Err("Draft handoff is unavailable. Check your destination in Settings.".to_string())
    }
}

/// Returns a dictated answer to the local agent that asked a question (see
/// [`crate::ask`]).
pub trait Answerer {
    /// The question waiting for an answer as a recording starts, if any,
    /// and when it was shown.
    fn pending(&mut self) -> Option<ask::Pending>;
    /// The time now, on the clock [`ask::Pending::since_ms`] is read from.
    fn now_ms(&mut self) -> u64;
    /// A recording that will answer `question` has started. Until
    /// [`Answerer::release`] the question must not time out.
    fn hold(&mut self, _question: QuestionId) {}
    /// That recording is over, with or without an answer delivered.
    fn release(&mut self, _question: QuestionId) {}
    /// Deliver `text` as the answer to `question`. `Ok` carries the
    /// confirmation to show; `Err` carries a plain, user-visible reason (the
    /// question is gone, or nothing was heard). Nothing is pasted either way.
    ///
    /// Unless its `start` is [`Start::Whole`], the text can say the opposite
    /// of what was said. It must not reach the agent before the user has
    /// approved it.
    fn answer(
        &mut self,
        question: QuestionId,
        text: &str,
        history_enabled_at_start: bool,
        start: Start,
    ) -> Result<String, String>;
}

/// The answerer a [`Session`] starts with: no question is ever waiting.
struct NoAnswerer;

impl Answerer for NoAnswerer {
    fn pending(&mut self) -> Option<ask::Pending> {
        None
    }
    fn now_ms(&mut self) -> u64 {
        0
    }
    fn answer(&mut self, _: QuestionId, _: &str, _: bool, _: Start) -> Result<String, String> {
        Err("No question is waiting for an answer".to_string())
    }
}

/// Drives the pill/overlay UI.
pub trait Ui {
    fn set_state(&mut self, s: PillState);
    /// The actual destination was latched when this recording was accepted.
    /// A pending question or a modifier pressed later cannot change it.
    fn recording(&mut self, _destination: Destination) {
        self.set_state(PillState::Recording);
    }
    fn error(&mut self, msg: &str);
    /// A brief confirmation such as "Review your draft in Keebye".
    fn notice(&mut self, _msg: &str) {}
    /// The end of what has been heard so far in the recording in flight, to
    /// show while it goes on. An empty `text` takes the preview away.
    fn preview(&mut self, _text: &str) {}
}

/// Most characters of the transcript so far handed to [`Ui::preview`].
pub const PREVIEW_CHARS: usize = 80;

/// Resolves the post-processing policy, evaluated fresh at StopAndInsert time.
pub trait Policy {
    /// A recording just started. The host can begin reading whatever
    /// [`Policy::context`] will need, so it is ready by release.
    fn begin(&mut self) {}
    /// Whether the words heard so far may be shown while recording. Asked at
    /// each look, so a change takes effect within the recording.
    fn preview_allowed(&mut self) -> bool {
        true
    }
    fn context(&mut self) -> PipelineContext;
}

/// Final text-polish stage, applied after dictionary substitution and before
/// injection. Replaces the previous inline `cleanup::cleanup` call so the polish
/// strategy (rule-based vs. local LLM) can be swapped at the port boundary.
pub trait Polisher: Send {
    /// Transform a raw (already dictionary-applied) transcript into final text.
    /// Implementations must be safe to call on every utterance and must not
    /// panic. `enhancement_enabled` mirrors the per-app enhancement gate: when
    /// `false`, implementations must return the input unchanged. `languages`
    /// are the ones the speaker chose.
    fn polish(&mut self, text: &str, languages: &Languages, enhancement_enabled: bool) -> String;
}

/// The default [`Polisher`]: the zero-dependency rule-based [`cleanup::cleanup`]
/// pass when enhancement is enabled, else the input verbatim. Preserves the
/// exact pre-port behavior.
#[derive(Default)]
pub struct RuleBasedPolisher;

impl Polisher for RuleBasedPolisher {
    fn polish(&mut self, text: &str, languages: &Languages, enhancement_enabled: bool) -> String {
        if enhancement_enabled {
            cleanup::cleanup(text, languages)
        } else {
            text.to_string()
        }
    }
}

impl Polisher for Box<dyn Polisher> {
    fn polish(&mut self, text: &str, languages: &Languages, enhancement_enabled: bool) -> String {
        (**self).polish(text, languages, enhancement_enabled)
    }
}

/// Per-utterance policy: whether the enhancement (cleanup) stage runs and the
/// dictionary entries to apply.
pub struct PipelineContext {
    pub enhancement_enabled: bool,
    pub dictionary: Vec<(String, String)>,
    pub voice_snippets: Vec<(String, String)>,
    /// Set when the dictation is going into a terminal Keebye could read: the
    /// transcript is shaped for what is running there (see [`devtext`]).
    pub terminal: Option<devtext::Context>,
    /// What runs in the focused terminal, set only while the `voice_commands`
    /// setting is on: a dictation that is one command word for it becomes a
    /// key press ([`voice_command`]). Independent of terminal mode.
    pub command_target: Option<devtext::Target>,
    /// Names the speaker is likely to say (see [`hints`]), corrected in the
    /// transcript after the dictionary. Empty when there are none.
    pub names: Vec<hints::Hint>,
    /// The languages the speaker chose, for the rules that change words.
    pub languages: Languages,
}

/// A History selection can span a name we corrected or words joined by
/// removing a filler. Retry phrase rules only when the entire displayed
/// draft is reproducible without any user replacements or model rewrites.
/// This keeps one rule's output from feeding another and never reruns AI.
fn displayed_phrases(raw: &str, displayed: String, ctx: &PipelineContext) -> String {
    if raw == displayed
        || !ctx
            .dictionary
            .iter()
            .any(|(heard, _)| heard.split_whitespace().nth(1).is_some())
    {
        return displayed;
    }
    let names = hints::apply(raw, &ctx.names, &ctx.languages);
    let automatic = lexicon::apply(&names, &[], &ctx.languages, ctx.terminal.is_some());
    let polished = RuleBasedPolisher.polish(&automatic, &ctx.languages, ctx.enhancement_enabled);
    if polished != displayed {
        return displayed;
    }
    crate::dictionary::apply_phrases(&displayed, &ctx.dictionary)
}

/// Visible pipeline state, mirrored to the UI.
#[derive(Debug, PartialEq, Clone, Copy)]
pub enum PillState {
    Idle,
    Recording,
    Transcribing,
    Injecting,
    /// Handing the transcript to the [`Dispatcher`] instead of injecting.
    Dispatching,
}

pub struct Session<R, S, I, U, P> {
    recorder: R,
    stt: S,
    injector: I,
    ui: U,
    policy: P,
    polisher: Box<dyn Polisher>,
    dispatcher: Box<dyn Dispatcher>,
    answerer: Box<dyn Answerer>,
    /// Where the transcript of the recording in flight goes, latched at its
    /// start together with the gesture (see [`ask::route`]).
    destination: Destination,
    state: PillState,
    /// The gesture of the recording in flight, latched at its start so the
    /// release routes the same way whatever the modifiers do meanwhile.
    gesture: Gesture,
    admitted_start_seen: bool,
    deferred_terminal: Option<hotkey::Cmd>,
    /// Parts of the recording in flight that are already transcribed.
    live: LiveParts,
}

/// What [`Session::tick`] has transcribed ahead of release.
#[derive(Default)]
struct LiveParts {
    /// Finished sentences transcribed so far, one entry per cut, in order.
    texts: Vec<String>,
    /// Samples of the capture those transcripts cover.
    consumed: usize,
    /// Audio seen since the last cut.
    pending: Vec<i16>,
    /// RMS measurements of complete frames from the start of `pending`.
    levels: Vec<f32>,
    /// How much of `pending` the last look covered. A pause inside it has
    /// already been looked at; only a later one is worth another look.
    examined: usize,
    /// What the last look heard in `pending[..examined]`: the transcript of
    /// the recording's remainder, if nothing is said after it.
    ahead: Option<String>,
    /// No more looking for this recording. What is in `texts` stays valid.
    stopped: bool,
    /// A preview of this recording is on screen and has to be taken away.
    previewed: bool,
}

impl<R, S, I, U, P> Session<R, S, I, U, P>
where
    R: Recorder,
    S: Stt,
    I: Injector,
    U: Ui,
    P: Policy,
{
    pub fn new(
        recorder: R,
        stt: S,
        injector: I,
        ui: U,
        policy: P,
        polisher: impl Polisher + 'static,
    ) -> Self {
        Session {
            recorder,
            stt,
            injector,
            ui,
            policy,
            polisher: Box::new(polisher),
            dispatcher: Box::new(NoDispatcher),
            answerer: Box::new(NoAnswerer),
            destination: Destination::Paste,
            state: PillState::Idle,
            gesture: Gesture::Dictate,
            admitted_start_seen: false,
            deferred_terminal: None,
            live: LiveParts::default(),
        }
    }

    /// Install the port that [`Gesture::SendToFactory`] transcripts go to.
    pub fn with_dispatcher(mut self, dispatcher: impl Dispatcher + 'static) -> Self {
        self.dispatcher = Box::new(dispatcher);
        self
    }

    /// Install the port that answers to a local agent's question go to.
    pub fn with_answerer(mut self, answerer: impl Answerer + 'static) -> Self {
        self.answerer = Box::new(answerer);
        self
    }

    pub fn state(&self) -> PillState {
        self.state
    }

    /// Dispatch one admitted plain-dictation queue entry (see
    /// [`Session::handle_admitted_for`]).
    pub fn handle_admitted(
        &mut self,
        cmd: hotkey::Cmd,
        admission: &crate::admission::Admission,
    ) -> bool {
        self.handle_admitted_for(cmd, Gesture::Dictate, admission)
    }

    /// Dispatch one admitted queue entry, including panic cleanup and reservation release.
    /// `gesture` is latched by a `StartRecording` (see [`Session::handle_for`]).
    /// Returns false after a recovered panic so the host can surface an error.
    pub fn handle_admitted_for(
        &mut self,
        cmd: hotkey::Cmd,
        gesture: Gesture,
        admission: &crate::admission::Admission,
    ) -> bool {
        // A different producer (disable/rekey) can enqueue Cancel between
        // the tap's start CAS and send. Keep its slot until Start arrives.
        if matches!(cmd, hotkey::Cmd::StopAndInsert | hotkey::Cmd::Cancel)
            && !self.admitted_start_seen
        {
            self.deferred_terminal = Some(cmd);
            return true;
        }
        if cmd == hotkey::Cmd::StartRecording {
            self.admitted_start_seen = true;
            if let Some(terminal) = self.deferred_terminal.take() {
                // The whole gesture ended before capture began. Discard it.
                self.admitted_start_seen = false;
                admission.finished(terminal, true);
                return true;
            }
        }
        let ok = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.handle_for(cmd, gesture)
        }))
        .is_ok();
        if !ok {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.reset()));
        }
        // A new gesture or settings change may reserve the slot immediately.
        // Use the completion's own transition, never a later idle snapshot.
        if admission.finished(cmd, self.state == PillState::Idle) {
            self.admitted_start_seen = false;
        }
        ok
    }

    /// Drive a plain dictation command (see [`Session::handle_for`]).
    pub fn handle(&mut self, cmd: hotkey::Cmd) {
        self.handle_for(cmd, Gesture::Dictate);
    }

    /// Drive one command. `gesture` only matters for `StartRecording`: it is
    /// latched for that recording and decides where its transcript goes.
    pub fn handle_for(&mut self, cmd: hotkey::Cmd, gesture: Gesture) {
        match cmd {
            hotkey::Cmd::StartRecording => self.on_start(gesture),
            hotkey::Cmd::StopAndInsert => self.on_stop_and_insert(),
            hotkey::Cmd::Cancel => self.on_cancel(),
            hotkey::Cmd::None => {}
        }
    }

    /// Hosts can sleep until the next command unless a recording can still
    /// yield timed words or an existing preview may need to be hidden.
    pub fn needs_tick(&self) -> bool {
        self.state == PillState::Recording && (!self.live.stopped || self.live.previewed)
    }

    /// Look at the recording in flight if a pause has made it worth it. The
    /// host calls this while it waits for the next command; it does nothing
    /// outside a recording.
    pub fn tick(&mut self) {
        if self.state != PillState::Recording {
            return;
        }
        // Words on screen must go the moment they are no longer allowed
        // there (secure input came on), not when the next look happens.
        if self.live.previewed && !self.policy.preview_allowed() {
            self.clear_preview();
        }
        if self.live.stopped {
            return;
        }
        let live = &mut self.live;
        let Some(fresh) = self.recorder.peek(live.consumed + live.pending.len()) else {
            live.stopped = true;
            return;
        };
        if fresh.is_empty() {
            return;
        }
        if live.pending.len() + fresh.len() > segment::MAX_PART {
            // Check before scanning for pauses: uninterrupted speech would
            // otherwise copy and rescan the entire capture on every tick.
            // Release can still check the last look against the recorder.
            live.stopped = true;
            live.pending = Vec::new();
            live.levels = Vec::new();
            return;
        }
        live.pending.extend_from_slice(&fresh);
        match segment::pause_start_cached(&live.pending, &mut live.levels) {
            Some(pause) if pause >= live.examined => {}
            _ => return,
        }
        let words = match self.stt.transcribe_words(&live.pending) {
            Ok(Some(words)) => words,
            Ok(None) | Err(_) => {
                live.stopped = true;
                return;
            }
        };
        let mut kept = 0;
        if let Some((count, cut)) = segment::closed_sentences(&words) {
            let cut = cut.min(live.pending.len());
            live.texts.push(segment::text(&words[..count]));
            live.consumed += cut;
            live.pending.drain(..cut);
            live.levels.clear();
            kept = count;
        }
        live.examined = live.pending.len();
        let ahead = segment::text(&words[kept..]);
        if self.policy.preview_allowed() {
            let mut heard = live.texts.clone();
            heard.push(ahead.clone());
            let so_far = segment::stitch(&heard);
            self.ui
                .preview(&segment::preview_tail(&so_far, PREVIEW_CHARS));
            live.previewed = true;
        } else if std::mem::take(&mut live.previewed) {
            self.ui.preview("");
        }
        live.ahead = Some(ahead);
    }

    /// Take the preview of the recording in flight off the screen.
    fn clear_preview(&mut self) {
        if std::mem::take(&mut self.live.previewed) {
            self.ui.preview("");
        }
    }

    /// Throw away what was transcribed ahead for the recording in flight;
    /// release then does one pass. For a host that caught a panic inside
    /// [`Self::tick`] and can no longer trust its state.
    pub fn abandon_live_parts(&mut self) {
        self.clear_preview();
        self.live = LiveParts {
            stopped: true,
            ..LiveParts::default()
        };
    }

    fn start_recording(&mut self, gesture: Gesture) {
        self.gesture = gesture;
        let now_ms = self.answerer.now_ms();
        self.destination = ask::route(gesture, self.answerer.pending(), now_ms);
        self.live = LiveParts::default();
        // Before the microphone opens: that can take seconds, and the
        // question's time must not run out under a reply already begun.
        if let Destination::Answer(question) = self.destination {
            self.answerer.hold(question);
        }
        match self.recorder.start() {
            Ok(()) => {
                self.live.stopped = !self.recorder.supports_live_parts();
                self.policy.begin();
                self.set_state(PillState::Recording);
            }
            Err(error) => {
                self.ui.error(&error.to_string());
                self.set_state(PillState::Idle);
            }
        }
    }

    fn set_state(&mut self, s: PillState) {
        self.state = s;
        if s == PillState::Idle {
            // Whatever ended the recording, a question it was answering is
            // no longer being answered.
            if let Destination::Answer(question) = std::mem::take(&mut self.destination) {
                self.answerer.release(question);
            }
        }
        if s == PillState::Recording {
            self.ui.recording(self.destination);
        } else {
            self.ui.set_state(s);
        }
    }

    fn on_start(&mut self, gesture: Gesture) {
        match self.state {
            PillState::Idle => self.start_recording(gesture),
            // Already recording — ignore the redundant press.
            PillState::Recording => {}
            // Busy gestures are rejected, never replayed.
            PillState::Transcribing | PillState::Injecting | PillState::Dispatching => {}
        }
    }

    /// Keep the user's words if an optional polisher produces a blank
    /// response. A recording containing only fillers can still clean to
    /// nothing, which the session handles before routing the result.
    fn polish(&mut self, text: &str, languages: &Languages, enabled: bool) -> String {
        let polished = self.polisher.polish(text, languages, enabled);
        if polished.trim().is_empty() {
            RuleBasedPolisher.polish(text, languages, enabled)
        } else {
            polished
        }
    }

    fn reject_incomplete_audio(&mut self) {
        self.ui.error(match self.destination {
            Destination::Paste => "Audio cut out. No translation was pasted. Try again.",
            _ => "Audio cut out. Nothing was sent. Try again.",
        });
        self.set_state(PillState::Idle);
    }

    fn on_stop_and_insert(&mut self) {
        if self.state != PillState::Recording {
            return;
        }

        self.clear_preview();
        let capture = self.recorder.stop_and_take();
        let samples = &capture.samples;
        let live = std::mem::take(&mut self.live);
        // A recording that was not meant as one never earns an error,
        // whatever it captured.
        let meant = meant(&capture);
        if gain::is_silent(samples) {
            // Nothing to transcribe or inject. A real recording of nothing
            // means the microphone is not delivering sound.
            if meant {
                self.ui.error(NO_SOUND);
            }
            self.set_state(PillState::Idle);
            return;
        }

        // A dropped chunk can turn "do not approve" into "approve".
        // Keep recoverable same-language drafts at the cursor. A fluent
        // translation can hide the gap, and tasks and replies go to an agent.
        // A start that is only in doubt is no reason to lose the words.
        if !capture.complete
            && (self.destination != Destination::Paste || self.stt.translation_requested())
        {
            return self.reject_incomplete_audio();
        }

        // A stopping tap can trim its click *after* a look has heard it.
        // Trust neither the kept sentences nor the preview unless the
        // entire look is still in the final, lossless capture. A start in
        // doubt moves nothing in it.
        let keep_live = capture.complete && live.consumed + live.examined <= samples.len();
        let (mut texts, rest) = if keep_live {
            (live.texts, &samples[live.consumed..])
        } else {
            (Vec::new(), &samples[..])
        };

        self.set_state(PillState::Transcribing);
        // The last look already heard everything there is, if the speaker
        // stayed quiet after it.
        let ahead = live
            .ahead
            .filter(|_| keep_live && segment::quiet_after(rest, live.examined));
        // The timed preview is always a transcription. Only a new batch
        // result may carry the engine's translation flag on this gesture.
        let mut translated = false;
        if let Some(text) = ahead {
            texts.push(text);
        } else if texts.is_empty() || rest.iter().any(|&s| s != 0) {
            match self.stt.transcribe(rest) {
                Ok(text) => {
                    translated = self.stt.translated();
                    // Some engines identify translated output only at this point.
                    if !capture.complete && translated {
                        return self.reject_incomplete_audio();
                    }
                    texts.push(text);
                }
                Err(err) => {
                    self.ui.error(&engine_failed(&err));
                    self.set_state(PillState::Idle);
                    return;
                }
            }
        }
        let raw = segment::stitch(&texts);
        if raw.is_empty() {
            // Sound, but no words in it. Nothing to insert or send.
            if meant {
                self.ui.error(if self.stt.translation_requested() {
                    NO_TRANSLATION
                } else {
                    NO_WORDS
                });
            }
            self.set_state(PillState::Idle);
            return;
        }

        // The translation is already written prose. Its wording was chosen
        // by the model, so "approve" cannot authorize Return, expand a
        // snippet, or be interpreted as spoken shell syntax.
        if translated {
            if capture.start == Start::InDoubt && self.destination == Destination::Paste {
                // Before the insertion: the pill keeps the last message, and
                // that must be what went wrong there, if anything does.
                self.ui.notice(FIRST_WORDS);
            }
            self.deliver(&raw, true, None, &capture);
            return;
        }

        let ctx = self.policy.context();
        // A dropped chunk or a late start can leave only "send" from a
        // longer sentence. Keep recoverable dictation, but only an intact
        // utterance can trigger a snippet.
        let intact = capture.complete && capture.start != Start::InDoubt;
        let snippet = if intact {
            snippets::expand(&raw, &ctx.voice_snippets)
        } else {
            None
        };
        let metrics = metrics::measure(&raw, samples.len(), intact, snippet.is_some(), translated);
        // A dictation that is only a command word, into a terminal program
        // that takes it, presses its key instead. A snippet the user defined
        // for the same word wins; an idea or an answer is never a command.
        // Nobody sees a key press before it acts, and not every cut start is
        // noticed. So a start that had to wait never presses one, even if
        // nothing seems to be missing: the word is typed instead.
        if capture.complete
            && capture.start == Start::Whole
            && snippet.is_none()
            && self.gesture == Gesture::Dictate
            && self.destination == Destination::Paste
        {
            if let Some(command) = ctx
                .command_target
                .and_then(|target| voice_command::voice_command(&raw, target))
            {
                self.set_state(PillState::Injecting);
                self.injector
                    .press(command, capture.history_enabled_at_start);
                self.set_state(PillState::Idle);
                return;
            }
        }
        // Whether the text is running prose, as opposed to a snippet's literal
        // text or a shell command: prose gets a space after it when pasted.
        let mut prose = snippet.is_none();
        let text = match snippet {
            Some(literal) => literal.to_string(),
            None => {
                let mut initial = crate::dictionary::Initial::default();
                let dictionaried = hints::apply_with_dictionary(
                    &raw,
                    &ctx.names,
                    &ctx.dictionary,
                    &ctx.languages,
                    &mut initial,
                );
                // Product and agent names the model has never seen; after
                // the user's own entries, which win.
                let dictionaried = lexicon::apply_with_initial(
                    &dictionaried,
                    &ctx.dictionary,
                    &ctx.languages,
                    ctx.terminal.is_some(),
                    &mut initial,
                );
                // Only a plain dictation can become a terminal command.
                // Drafts and answers keep their original wording.
                let mut text = match ctx
                    .terminal
                    .as_ref()
                    .filter(|_| self.destination == Destination::Paste)
                {
                    Some(terminal) => {
                        let (shaped, still_prose) = devtext::apply(&dictionaried, terminal);
                        if still_prose {
                            let polished =
                                self.polish(&shaped, &ctx.languages, ctx.enhancement_enabled);
                            devtext::finish(&polished, terminal)
                        } else {
                            prose = false;
                            shaped
                        }
                    }
                    None => self.polish(&dictionaried, &ctx.languages, ctx.enhancement_enabled),
                };
                if ctx.enhancement_enabled || !prose {
                    initial.restore(&mut text);
                }
                text
            }
        };

        // A History correction is for editable prose only. It must not
        // change a snippet, a shell command, or anything sent immediately.
        let text = if prose && self.destination == Destination::Paste {
            displayed_phrases(&raw, text, &ctx)
        } else {
            text
        };

        if text.trim().is_empty() {
            if meant {
                self.ui.error(NO_TEXT);
            }
            self.set_state(PillState::Idle);
            return;
        }

        self.deliver(&text, prose, metrics, &capture);
    }

    fn deliver(
        &mut self,
        text: &str,
        prose: bool,
        metrics: Option<DictationMetrics>,
        capture: &CapturedAudio,
    ) {
        let history_enabled_at_start = capture.history_enabled_at_start;
        let start = capture.start;
        if let Destination::Answer(question) = self.destination {
            let delivered = self
                .answerer
                .answer(question, text, history_enabled_at_start, start);
            self.report(delivered, start);
            self.set_state(PillState::Idle);
            return;
        }

        match self.gesture {
            Gesture::Dictate => {
                self.set_state(PillState::Injecting);
                if prose {
                    self.injector
                        .inject_prose(text, metrics, history_enabled_at_start);
                } else {
                    self.injector
                        .inject(text, metrics, history_enabled_at_start);
                }
            }
            Gesture::SendToFactory => {
                self.set_state(PillState::Dispatching);
                let dispatched = self.dispatcher.dispatch(text, history_enabled_at_start);
                self.report(dispatched, start);
            }
        }

        self.set_state(PillState::Idle);
    }

    /// Say where the words went, and whether the first may be missing, or
    /// why they went nowhere.
    fn report(&mut self, outcome: Result<String, String>, start: Start) {
        match outcome {
            Ok(confirmation) if start == Start::InDoubt => {
                self.ui.notice(&format!("{confirmation}. {FIRST_WORDS}"));
            }
            Ok(confirmation) => self.ui.notice(&confirmation),
            Err(reason) => self.ui.error(&reason),
        }
    }

    fn on_cancel(&mut self) {
        // Discard whatever was captured; nothing is transcribed or injected.
        self.clear_preview();
        self.live = LiveParts::default();
        let _ = self.recorder.stop_and_take();
        self.set_state(PillState::Idle);
    }

    /// Force the state machine back to a clean [`PillState::Idle`] after the
    /// host caught a panic mid-`handle`. Discards any in-flight capture so a
    /// leaked capture handle from a mid-Recording panic is cleaned up, and
    /// clears any queued start. Does **not** transcribe or inject — the
    /// interrupted utterance is abandoned deliberately.
    pub fn reset(&mut self) {
        // Reset logical state before native cleanup, which may itself panic.
        self.state = PillState::Idle;
        let previewed = std::mem::take(&mut self.live.previewed);
        self.live = LiveParts::default();
        if previewed {
            self.ui.preview("");
        }
        let _ = self.recorder.stop_and_take();
        self.set_state(PillState::Idle);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hotkey::Cmd;

    #[test]
    fn a_failed_download_says_what_to_do_and_never_names_an_address() {
        let offline = anyhow::anyhow!("error sending request for url (https://models.example/a)")
            .context("GET https://models.example/a");
        let text = download_failed(&offline);
        assert!(text.contains("internet connection"), "{text}");
        assert!(!text.contains("http") && !text.contains("GET"), "{text}");

        let full = anyhow::Error::from(std::io::Error::from(std::io::ErrorKind::StorageFull))
            .context("write /models/encoder.partial");
        let text = download_failed(&full);
        assert!(text.contains("disk space"), "{text}");
        assert!(
            !text.contains("internet") && !text.contains("/models"),
            "{text}"
        );
    }

    #[test]
    fn a_failed_download_names_the_cause_that_is_known() {
        let told = |error: anyhow::Error| download_failed(&error.context("encoder.onnx"));
        let read_only = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        assert!(told(read_only.into()).contains("could not save"));
        assert!(told(BadDownload::Damaged.into()).contains("damaged"));
        assert!(told(BadDownload::Unavailable.into()).contains("few minutes"));

        // A firewall can deny a connection with the same system error, which
        // then sits inside the error of the network library.
        #[derive(Debug)]
        struct Network(std::io::Error);
        impl std::fmt::Display for Network {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("error sending request")
            }
        }
        impl std::error::Error for Network {
            fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
                Some(&self.0)
            }
        }
        let denied = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        assert!(told(Network(denied).into()).contains("internet connection"));
    }

    #[test]
    fn captured_duration_includes_actual_preroll_and_overflow_is_not_forgotten() {
        let mut ring = crate::ring::RingBuffer::new(24000);
        ring.push_slice(&loud(8000)); // actual 500 ms pre-roll
        ring.push_slice(&loud(16000));
        let capture = CapturedAudio::take(&mut ring, 0, true);
        assert_eq!(capture.samples.len(), 24000);
        assert!(capture.complete);
        ring.push_slice(&loud(24001));
        let capture = CapturedAudio::take(&mut ring, 0, true);
        assert_eq!(capture.samples.len(), 24000);
        assert!(!capture.complete);
        assert!(!ring.overflowed());
        ring.loss_events()
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        ring.push_slice(&[1]);
        assert!(!CapturedAudio::take(&mut ring, 0, true).complete);
        ring.push_slice(&[1]);
        assert!(CapturedAudio::take(&mut ring, 1, true).complete);
    }

    #[test]
    fn words_said_while_the_microphone_was_opening_may_be_missing_from_a_recording() {
        let at_once: Vec<_> = (0..16_000).map(tone).chain((0..8_000).map(hush)).collect();
        let after_a_moment: Vec<_> = (0..8_000).map(hush).chain((0..16_000).map(tone)).collect();
        for (said, waited, losses_at_start, start) in [
            (&at_once, 600, 0, Start::InDoubt),
            (&after_a_moment, 600, 0, Start::Waited),
            (&after_a_moment, 101, 0, Start::Waited),
            // It was already running and also has what came before the press.
            (&after_a_moment, 100, 0, Start::Whole),
            (&at_once, 100, 0, Start::Whole),
            (&at_once, 2, 0, Start::Whole),
            // A chunk was dropped later on. That is certain, and says
            // nothing about the start.
            (&at_once, 600, 1, Start::InDoubt),
            (&after_a_moment, 600, 1, Start::Waited),
            (&at_once, 2, 1, Start::Whole),
        ] {
            let mut ring = crate::ring::RingBuffer::new(24_000);
            ring.push_slice(said);
            let mut capture = CapturedAudio::take(&mut ring, losses_at_start, true);
            capture.check_start(Duration::from_millis(waited));
            let case = format!("{waited} ms, {losses_at_start}");
            assert_eq!(capture.start, start, "{case}");
            assert_eq!(capture.complete, losses_at_start == 0, "{case}");
        }
    }

    /// `n` samples well above the silence floor: a capture with sound in it.
    fn loud(n: usize) -> Vec<i16> {
        vec![900; n]
    }

    #[derive(Default)]
    struct FakeRecorder {
        fail_start: bool,
        start_calls: usize,
        stop_calls: usize,
        samples: Vec<i16>,
        incomplete: bool,
        history_off: bool,
        peekable: bool,
        release_only: bool,
        peek_calls: usize,
        open_ms: u64,
        chorded: bool,
        waited: Duration,
    }
    impl Recorder for FakeRecorder {
        fn supports_live_parts(&self) -> bool {
            !self.release_only
        }
        fn peek(&mut self, from: usize) -> Option<Vec<i16>> {
            self.peek_calls += 1;
            self.peekable.then(|| self.samples[from..].to_vec())
        }
        fn start(&mut self) -> anyhow::Result<()> {
            self.start_calls += 1;
            anyhow::ensure!(!self.fail_start, "No microphone");
            Ok(())
        }
        fn stop_and_take(&mut self) -> CapturedAudio {
            self.stop_calls += 1;
            let mut capture = CapturedAudio {
                samples: std::mem::take(&mut self.samples),
                complete: !self.incomplete,
                start: Start::Whole,
                history_enabled_at_start: !self.history_off,
                open_ms: self.open_ms,
                chorded: self.chorded,
            };
            capture.check_start(self.waited);
            capture
        }
    }

    struct FakeStt {
        response: Result<String, String>,
        transcribe_calls: usize,
        during_transcribe: Option<Box<dyn FnMut()>>,
        translated: bool,
        requested: Option<bool>,
        seen_lens: Vec<usize>,
        words: Option<Vec<segment::Word>>,
        words_fail: bool,
    }
    impl FakeStt {
        fn ok(text: &str) -> Self {
            FakeStt {
                response: Ok(text.to_string()),
                transcribe_calls: 0,
                during_transcribe: None,
                translated: false,
                requested: None,
                seen_lens: Vec::new(),
                words: None,
                words_fail: false,
            }
        }
        fn err(msg: &str) -> Self {
            FakeStt {
                response: Err(msg.to_string()),
                transcribe_calls: 0,
                during_transcribe: None,
                translated: false,
                requested: None,
                seen_lens: Vec::new(),
                words: None,
                words_fail: false,
            }
        }
    }
    impl Stt for FakeStt {
        fn translated(&self) -> bool {
            self.translated
        }
        fn translation_requested(&self) -> bool {
            self.requested.unwrap_or(self.translated)
        }
        fn transcribe_words(
            &mut self,
            samples: &[i16],
        ) -> anyhow::Result<Option<Vec<segment::Word>>> {
            self.seen_lens.push(samples.len());
            anyhow::ensure!(!self.words_fail, "engine busy");
            Ok(self.words.clone())
        }
        fn transcribe(&mut self, samples: &[i16]) -> anyhow::Result<String> {
            self.transcribe_calls += 1;
            self.seen_lens.push(samples.len());
            if let Some(action) = &mut self.during_transcribe {
                action();
            }
            match &self.response {
                Ok(text) => Ok(text.clone()),
                Err(msg) => Err(anyhow::anyhow!(msg.clone())),
            }
        }
    }

    #[derive(Default)]
    struct FakeInjector {
        injected: Vec<String>,
        pressed: Vec<(voice_command::Key, &'static str, bool)>,
        metrics: Vec<Option<DictationMetrics>>,
        history: Vec<bool>,
    }
    impl Injector for FakeInjector {
        fn inject(
            &mut self,
            text: &str,
            _metrics: Option<DictationMetrics>,
            _history_enabled_at_start: bool,
        ) {
            self.injected.push(text.to_string());
            self.metrics.push(_metrics);
            self.history.push(_history_enabled_at_start);
        }
        fn press(&mut self, command: voice_command::VoiceCommand, history: bool) {
            self.pressed.push((command.key, command.word, history));
        }
    }

    #[derive(Default)]
    struct FakeUi {
        states: Vec<PillState>,
        routes: Vec<Destination>,
        errors: Vec<String>,
        notices: Vec<String>,
        noticed_while: Option<PillState>,
        previews: Vec<String>,
    }
    impl Ui for FakeUi {
        fn recording(&mut self, destination: Destination) {
            self.routes.push(destination);
            self.set_state(PillState::Recording);
        }
        fn set_state(&mut self, s: PillState) {
            self.states.push(s);
        }
        fn error(&mut self, msg: &str) {
            self.errors.push(msg.to_string());
        }
        fn notice(&mut self, msg: &str) {
            self.notices.push(msg.to_string());
            self.noticed_while = self.states.last().copied();
        }
        fn preview(&mut self, text: &str) {
            self.previews.push(text.to_string());
        }
    }

    /// Records every dispatched text; answers with `reply`.
    struct FakeDispatcher {
        sent: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
        reply: Result<String, String>,
    }
    impl Dispatcher for FakeDispatcher {
        fn dispatch(
            &mut self,
            text: &str,
            _history_enabled_at_start: bool,
        ) -> Result<String, String> {
            self.sent.lock().expect("sent lock").push(text.to_string());
            self.reply.clone()
        }
    }

    type Sent = std::sync::Arc<std::sync::Mutex<Vec<String>>>;

    fn factory_session(
        stt: FakeStt,
        dictionary: Vec<(String, String)>,
        reply: Result<String, String>,
    ) -> (TestSession, Sent) {
        let sent = Sent::default();
        let s = session(loud(3), stt, true, dictionary).with_dispatcher(FakeDispatcher {
            sent: std::sync::Arc::clone(&sent),
            reply,
        });
        (s, sent)
    }

    struct FakePolicy {
        snippets: Vec<(String, String)>,
        enhancement_enabled: bool,
        dictionary: Vec<(String, String)>,
        terminal: Option<devtext::Context>,
        command_target: Option<devtext::Target>,
        names: Vec<hints::Hint>,
        languages: Languages,
        begun: usize,
        no_preview: bool,
    }
    impl Policy for FakePolicy {
        fn preview_allowed(&mut self) -> bool {
            !self.no_preview
        }
        fn context(&mut self) -> PipelineContext {
            PipelineContext {
                enhancement_enabled: self.enhancement_enabled,
                dictionary: self.dictionary.clone(),
                voice_snippets: self.snippets.clone(),
                terminal: self.terminal.clone(),
                command_target: self.command_target,
                names: self.names.clone(),
                languages: self.languages.clone(),
            }
        }
        fn begin(&mut self) {
            self.begun += 1;
        }
    }

    type TestSession = Session<FakeRecorder, FakeStt, FakeInjector, FakeUi, FakePolicy>;

    /// Records the exact text handed to the polisher so tests can assert the
    /// dictionary was applied *before* polish; returns the input unchanged.
    #[derive(Default)]
    struct SpyPolisher {
        seen: std::sync::Arc<std::sync::Mutex<Vec<(String, bool)>>>,
    }
    impl Polisher for SpyPolisher {
        fn polish(&mut self, text: &str, _: &Languages, enhancement_enabled: bool) -> String {
            self.seen
                .lock()
                .expect("spy lock")
                .push((text.to_string(), enhancement_enabled));
            text.to_string()
        }
    }

    fn session(
        samples: Vec<i16>,
        stt: FakeStt,
        enhancement_enabled: bool,
        dictionary: Vec<(String, String)>,
    ) -> TestSession {
        session_with(
            samples,
            stt,
            enhancement_enabled,
            dictionary,
            RuleBasedPolisher,
        )
    }

    fn session_with(
        samples: Vec<i16>,
        stt: FakeStt,
        enhancement_enabled: bool,
        dictionary: Vec<(String, String)>,
        polisher: impl Polisher + 'static,
    ) -> TestSession {
        Session::new(
            FakeRecorder {
                samples,
                ..Default::default()
            },
            stt,
            FakeInjector::default(),
            FakeUi::default(),
            FakePolicy {
                snippets: Vec::new(),
                enhancement_enabled,
                dictionary,
                terminal: None,
                command_target: None,
                names: Vec::new(),
                languages: Languages::new(&["en".into()]),
                begun: 0,
                no_preview: false,
            },
            polisher,
        )
    }

    #[test]
    fn snippet_bypasses_dictionary_and_polish_and_has_no_metrics() {
        let spy = SpyPolisher::default();
        let seen = spy.seen.clone();
        let mut s = session_with(
            loud(16000),
            FakeStt::ok("My reply!"),
            true,
            dict("Hello", "changed"),
            spy,
        );
        s.policy.snippets = vec![("my reply".into(), " Hello\n\n  World! ".into())];
        s.handle(Cmd::StartRecording);
        s.handle(Cmd::StopAndInsert);
        assert_eq!(s.injector.injected, vec![" Hello\n\n  World! "]);
        assert!(seen.lock().unwrap().is_empty());
        assert_eq!(s.injector.metrics, vec![None]);
    }

    #[test]
    fn metrics_use_capture_samples_and_raw_words_and_carry_start_privacy() {
        let mut s = session(
            loud(32000),
            FakeStt::ok("short reply"),
            false,
            dict("reply", "many expanded words"),
        );
        s.recorder.history_off = true;
        s.handle(Cmd::StartRecording);
        s.handle(Cmd::StopAndInsert);
        assert_eq!(s.injector.injected, vec!["short many expanded words"]);
        assert_eq!(
            s.injector.metrics,
            vec![Some(DictationMetrics {
                capture_samples: 32000,
                spoken_word_count: 2
            })]
        );
        assert_eq!(s.injector.history, vec![false]);
    }

    #[test]
    fn translated_transcription_inserts_without_measuring_wpm() {
        let mut stt = FakeStt::ok("hello world");
        stt.translated = true;
        let mut s = session(loud(16000), stt, false, vec![]);
        s.handle(Cmd::StartRecording);
        s.handle(Cmd::StopAndInsert);
        assert_eq!(s.injector.injected, vec!["hello world"]);
        assert_eq!(s.injector.metrics, vec![None]);
    }

    #[test]
    fn a_translation_cannot_authorize_a_key_or_expand_a_spoken_shortcut() {
        for word in ["Approve!", "Send."] {
            let mut stt = FakeStt::ok(word);
            stt.translated = true;
            let mut s = session(loud(16_000), stt, true, vec![]);
            s.policy.command_target = Some(devtext::Target::Agent);
            s.policy.snippets = dict("send", "git status\n");
            s.handle(Cmd::StartRecording);
            s.handle(Cmd::StopAndInsert);
            assert!(s.injector.pressed.is_empty());
            assert_eq!(s.injector.injected, [word]);
            assert_eq!(s.injector.metrics, [None]);
        }
    }

    #[test]
    fn translations_preserve_the_models_prose_even_in_a_shell() {
        let text = "Save dash one dot two.";
        let mut stt = FakeStt::ok(text);
        stt.translated = true;
        let spy = SpyPolisher::default();
        let seen = spy.seen.clone();
        let mut s = session_with(loud(16_000), stt, true, dict("Save", "Replace"), spy);
        s.policy.terminal = terminal(devtext::Target::Shell);
        s.recorder.history_off = true;
        s.handle(Cmd::StartRecording);
        s.handle(Cmd::StopAndInsert);
        assert_eq!(s.injector.injected, [text]);
        assert_eq!(s.injector.history, [false]);
        assert!(seen.lock().unwrap().is_empty());
    }

    #[test]
    fn canonical_user_spellings_survive_switching_translation_on_and_off() {
        let phrase = "don’t edit i\u{302}nca\u{306} 71, not 17.";
        let mut s = session(
            loud(16_000),
            FakeStt::ok(phrase),
            true,
            dict("don't edit încă", "keepText"),
        );
        for translated in [false, true, false] {
            s.recorder.samples = loud(16_000);
            s.stt.translated = translated;
            s.handle(Cmd::StartRecording);
            s.handle(Cmd::StopAndInsert);
        }
        let corrected = "keepText 71, not 17.";
        assert_eq!(s.injector.injected, [corrected, phrase, corrected]);
        assert!(s.injector.pressed.is_empty());
    }

    #[test]
    fn an_explicit_factory_gesture_keeps_the_translation_as_its_draft() {
        let mut stt = FakeStt::ok("Send.");
        stt.translated = true;
        let (mut s, sent) = factory_session(stt, dict("Send", "changed"), Ok("Ready".into()));
        s.policy.snippets = dict("send", "shortcut");
        s.handle_for(Cmd::StartRecording, Gesture::SendToFactory);
        s.handle(Cmd::StopAndInsert);
        assert_eq!(*sent.lock().unwrap(), ["Send."]);
        assert!(s.injector.injected.is_empty());
    }

    #[test]
    fn a_quiet_release_reusing_a_timed_preview_does_not_inherit_translation() {
        let mut s = live_session(FakeStt::ok("unused"));
        s.stt.translated = true; // Previous batch transcription.
        s.handle(Cmd::StartRecording);
        s.tick();
        s.handle(Cmd::StopAndInsert);
        assert_eq!(s.stt.transcribe_calls, 0);
        assert_eq!(s.injector.injected, ["First one. Second one."]);
        assert!(s.injector.metrics[0].is_some());
    }

    #[test]
    fn incomplete_translation_never_reaches_the_cursor_or_history() {
        for requested in [true, false] {
            let mut stt = FakeStt::ok("Approve!");
            stt.requested = Some(requested);
            stt.translated = !requested; // Some engines report translation only on success.
            let mut s = session(loud(16_000), stt, true, vec![]);
            s.policy.command_target = Some(devtext::Target::Agent);
            s.recorder.incomplete = true;
            s.handle(Cmd::StartRecording);
            s.handle(Cmd::StopAndInsert);
            assert_eq!(s.stt.transcribe_calls, usize::from(!requested));
            assert!(s.injector.injected.is_empty());
            assert!(s.injector.history.is_empty());
            assert!(s.injector.pressed.is_empty());
            assert_eq!(
                s.ui.errors,
                ["Audio cut out. No translation was pasted. Try again."]
            );
            assert_eq!(s.state(), PillState::Idle);

            s.recorder.incomplete = false;
            s.recorder.samples = loud(16_000);
            s.stt.translated = true;
            s.handle(Cmd::StartRecording);
            s.handle(Cmd::StopAndInsert);
            assert_eq!(s.injector.injected, ["Approve!"]);
            assert_eq!(s.injector.history, [true]);
            assert!(s.injector.pressed.is_empty());
        }
    }

    #[test]
    fn incomplete_capture_still_inserts_without_metrics_and_cancel_never_reuses_metrics() {
        let mut s = session(loud(16000), FakeStt::ok("hello"), false, vec![]);
        s.recorder.incomplete = true;
        s.handle(Cmd::StartRecording);
        s.handle(Cmd::StopAndInsert);
        assert_eq!(s.injector.metrics, vec![None]);
        s.handle(Cmd::StartRecording);
        s.handle(Cmd::Cancel);
        s.handle(Cmd::StopAndInsert);
        assert_eq!(s.injector.metrics.len(), 1);
    }

    /// Record something that begins in the middle of a voice, after a start
    /// that had to wait for its microphone.
    fn begin_late(s: &mut TestSession, gesture: Gesture) {
        s.recorder.samples = (0..16_000).map(tone).chain((0..8_000).map(hush)).collect();
        s.recorder.waited = Duration::from_millis(600);
        s.handle_for(Cmd::StartRecording, gesture);
    }

    #[test]
    fn a_draft_that_may_lack_its_first_words_is_kept_and_says_so() {
        for translated in [false, true] {
            let mut stt = FakeStt::ok("Approve the change.");
            stt.translated = translated;
            let (mut s, sent) =
                factory_session(stt, vec![], Ok("Review your task in Keebye".into()));
            begin_late(&mut s, Gesture::SendToFactory);
            s.handle(Cmd::StopAndInsert);
            assert!(s.ui.errors.is_empty(), "{:?}", s.ui.errors);
            assert_eq!(*sent.lock().unwrap(), ["Approve the change."]);
            assert_eq!(
                s.ui.notices,
                ["Review your task in Keebye. The first words may be missing."]
            );
            assert!(s.injector.injected.is_empty());

            // The microphone is running by now.
            begin_late(&mut s, Gesture::SendToFactory);
            s.recorder.waited = Duration::ZERO;
            s.handle(Cmd::StopAndInsert);
            assert_eq!(s.ui.notices[1..], ["Review your task in Keebye"]);
        }
    }

    #[test]
    fn a_draft_that_was_refused_says_only_why() {
        let reason = "Factory is off. Nothing was sent.";
        let (mut s, _) = factory_session(FakeStt::ok("add a test"), vec![], Err(reason.into()));
        begin_late(&mut s, Gesture::SendToFactory);
        s.handle(Cmd::StopAndInsert);
        assert_eq!(s.ui.errors, [reason]);
        assert!(s.ui.notices.is_empty());
    }

    #[test]
    fn a_translation_that_may_lack_its_first_words_is_inserted_and_says_so_first() {
        for requested in [true, false] {
            let mut stt = FakeStt::ok("Approve!");
            stt.requested = Some(requested); // Some engines report translation only on success.
            stt.translated = true;
            let mut s = session(vec![], stt, true, vec![]);
            s.policy.command_target = Some(devtext::Target::Agent);
            begin_late(&mut s, Gesture::Dictate);
            s.handle(Cmd::StopAndInsert);
            assert!(s.ui.errors.is_empty(), "{:?}", s.ui.errors);
            assert_eq!(s.injector.injected, ["Approve!"]);
            assert_eq!(s.injector.metrics, [None]);
            assert_eq!(s.injector.history, [true]);
            assert!(s.injector.pressed.is_empty());
            assert_eq!(s.ui.notices, ["The first words may be missing."]);
            // The pill keeps the last message. What goes wrong while
            // inserting must be the one that stays.
            assert_eq!(s.ui.noticed_while, Some(PillState::Transcribing));
        }
    }

    #[test]
    fn a_dictation_that_may_lack_its_first_words_is_inserted_without_a_word_about_it() {
        let mut s = session(vec![], FakeStt::ok("approve the change"), false, vec![]);
        begin_late(&mut s, Gesture::Dictate);
        s.handle(Cmd::StopAndInsert);
        assert_eq!(s.injector.injected, ["approve the change"]);
        assert_eq!(s.injector.metrics, [None]);
        assert_eq!(s.injector.history, [true]);
        assert!(s.ui.errors.is_empty());
        assert!(s.ui.notices.is_empty());
    }

    #[test]
    fn a_recording_that_may_lack_its_first_words_presses_no_key_and_expands_no_snippet() {
        for (target, heard) in [
            (devtext::Target::Shell, "send"),
            (devtext::Target::Agent, "approve"),
            (devtext::Target::Agent, "stop"),
        ] {
            for snippets in [vec![], dict(heard, "git status\n")] {
                let mut s = session(vec![], FakeStt::ok(heard), false, vec![]);
                s.policy.command_target = Some(target);
                s.policy.terminal = terminal(target);
                s.policy.snippets = snippets.clone();
                begin_late(&mut s, Gesture::Dictate);
                s.handle(Cmd::StopAndInsert);
                assert!(s.injector.pressed.is_empty(), "{heard}");
                assert_eq!(s.injector.injected, [heard]);
                assert_eq!(s.injector.metrics, [None]);

                let (mut s, sent) = factory_session(FakeStt::ok(heard), vec![], Ok("Ok".into()));
                s.policy.enhancement_enabled = false;
                s.policy.snippets = snippets;
                begin_late(&mut s, Gesture::SendToFactory);
                s.handle(Cmd::StopAndInsert);
                assert_eq!(*sent.lock().unwrap(), [heard]);
            }
        }
    }

    #[test]
    fn a_wait_that_seems_to_have_cost_nothing_changes_no_translation_and_no_task() {
        let quiet_start = |s: &mut TestSession, gesture| {
            begin_late(s, gesture);
            s.recorder.samples = (0..8_000).map(hush).chain((0..16_000).map(tone)).collect();
        };
        let mut stt = FakeStt::ok("Approve!");
        stt.translated = true;
        let mut s = session(vec![], stt, true, vec![]);
        quiet_start(&mut s, Gesture::Dictate);
        s.handle(Cmd::StopAndInsert);
        assert_eq!(s.injector.injected, ["Approve!"]);
        assert!(s.ui.notices.is_empty());

        let ready = Ok("Review your task in Keebye".into());
        let (mut s, sent) = factory_session(FakeStt::ok("approve"), vec![], ready);
        s.policy.snippets = dict("approve", "Ship it.");
        quiet_start(&mut s, Gesture::SendToFactory);
        s.handle(Cmd::StopAndInsert);
        assert_eq!(*sent.lock().unwrap(), ["Ship it."]);
        assert_eq!(s.ui.notices, ["Review your task in Keebye"]);
    }

    #[test]
    fn a_recording_that_had_to_wait_for_its_microphone_never_presses_a_key() {
        for (target, heard) in [
            (devtext::Target::Shell, "send"),
            (devtext::Target::Agent, "send"),
            (devtext::Target::Agent, "approve"),
            (devtext::Target::Agent, "stop"),
        ] {
            // Up to 100 ms is no wait. Nothing sounds cut in any of these.
            for (waited, pressed) in [(600, false), (101, false), (100, true), (0, true)] {
                let case = format!("{heard}, {waited} ms");
                let mut s = session(vec![], FakeStt::ok(heard), false, vec![]);
                s.policy.command_target = Some(target);
                s.recorder.samples = (0..8_000).map(hush).chain((0..16_000).map(tone)).collect();
                s.recorder.waited = Duration::from_millis(waited);
                s.handle(Cmd::StartRecording);
                s.handle(Cmd::StopAndInsert);
                assert_eq!(s.injector.pressed.len(), usize::from(pressed), "{case}");
                // Not lost either: the word is typed, for the user to see.
                let typed: &[&str] = if pressed { &[] } else { &[heard] };
                assert_eq!(s.injector.injected, typed, "{case}");
            }
        }
    }

    #[test]
    fn a_recording_that_begins_later_than_its_pre_roll_reaches_is_not_whole() {
        let ms = Duration::from_millis;
        for (waited, since_press, whole) in [
            // A microphone that is running, and the time its pre-roll covers.
            (0, 5, true),
            (1, 300, true),
            (1, 600, true),
            // Something else held up the start for too long.
            (1, 650, false),
            (1, 2_000, false),
            // The microphone was slow, as before.
            (400, 410, false),
            // The press was not seen on this clock.
            (1, 0, true),
        ] {
            let mut capture = CapturedAudio {
                samples: vec![900; 16_000],
                complete: true,
                start: Start::Whole,
                history_enabled_at_start: true,
                open_ms: 1_000,
                chorded: false,
            };
            capture.check_start(unheard(ms(waited), ms(since_press)));
            let case = format!("waited {waited} ms, pressed {since_press} ms ago");
            assert_eq!(capture.start == Start::Whole, whole, "{case}");
        }
    }

    #[test]
    fn what_was_heard_ahead_is_kept_when_only_the_start_is_in_doubt() {
        // Nothing was dropped since the recording began, so the sentences
        // heard ahead are where the finished recording has them.
        let mut s = live_session(FakeStt::ok("unused"));
        s.recorder.waited = Duration::from_millis(600);
        s.handle(Cmd::StartRecording);
        s.tick();
        s.handle(Cmd::StopAndInsert);
        assert_eq!(s.stt.seen_lens, [LOOK]);
        assert_eq!(s.injector.injected, ["First one. Second one."]);
        assert_eq!(s.injector.metrics, [None]);
    }

    #[test]
    fn a_dropped_chunk_is_treated_the_same_whatever_the_start_was_like() {
        let no_translation = Some("Audio cut out. No translation was pasted. Try again.");
        for (gesture, requested, translated, refusal) in [
            (
                Gesture::SendToFactory,
                false,
                false,
                Some("Audio cut out. Nothing was sent. Try again."),
            ),
            (Gesture::Dictate, true, true, no_translation),
            // Some engines report translation only on success.
            (Gesture::Dictate, false, true, no_translation),
            (Gesture::Dictate, false, false, None),
        ] {
            let mut stt = FakeStt::ok("approve");
            stt.requested = Some(requested);
            stt.translated = translated;
            let (mut s, sent) = factory_session(stt, vec![], Ok("Ready".into()));
            s.policy.enhancement_enabled = false;
            s.policy.command_target = Some(devtext::Target::Agent);
            s.policy.snippets = dict("approve", "git push\n");
            s.recorder.incomplete = true;
            begin_late(&mut s, gesture);
            s.handle(Cmd::StopAndInsert);
            assert_eq!(s.ui.errors, Vec::from_iter(refusal));
            let heard = gesture == Gesture::Dictate && !requested;
            assert_eq!(s.stt.transcribe_calls, usize::from(heard));
            let typed: &[&str] = if refusal.is_none() { &["approve"] } else { &[] };
            assert_eq!(s.injector.injected, typed);
            assert!(s.injector.pressed.is_empty());
            assert!(sent.lock().unwrap().is_empty());
            assert!(s.ui.notices.is_empty());
        }
    }

    fn tone(n: usize) -> i16 {
        if n % 40 < 20 {
            6_000
        } else {
            -6_000
        }
    }
    fn hush(n: usize) -> i16 {
        if n.is_multiple_of(2) {
            40
        } else {
            -40
        }
    }
    /// 7 s of speech then a 0.8 s pause: what the recorder holds at the look.
    const LOOK: usize = 124_800;
    /// The same, then one more second of speech before release.
    const TOTAL: usize = 140_800;
    /// Where the fake engine's two sentences meet: midway between the end of
    /// "one." and the start of "Second".
    const CUT: usize = 60_000;

    fn at_the_look() -> Vec<i16> {
        (0..112_000)
            .map(tone)
            .chain((0..12_800).map(hush))
            .collect()
    }

    fn timed(spec: &[(&str, usize, usize)]) -> Vec<segment::Word> {
        spec.iter()
            .map(|&(text, start, end)| segment::Word {
                text: text.to_string(),
                start,
                end,
            })
            .collect()
    }

    /// A recorder that can be looked into, holding speech and then a pause,
    /// and an engine that hears two sentences in it: "First one." is finished,
    /// "Second one." may not be.
    fn live_session(stt: FakeStt) -> TestSession {
        let mut s = session(at_the_look(), stt, false, vec![]);
        s.recorder.peekable = true;
        s.stt.words = Some(timed(&[
            ("First", 0, 30_000),
            ("one.", 30_000, 50_000),
            ("Second", 70_000, 100_000),
            ("one.", 100_000, 112_000),
        ]));
        s
    }

    /// The speaker goes on for another second after the look.
    fn keep_talking(s: &mut TestSession) {
        s.recorder.samples.extend((0..16_000).map(tone));
    }

    #[test]
    fn a_speaker_who_had_finished_waits_for_nothing_at_release() {
        let mut s = live_session(FakeStt::ok("unused"));
        s.handle(Cmd::StartRecording);
        s.tick();
        assert_eq!(s.stt.seen_lens, vec![LOOK]);
        assert_eq!(s.state(), PillState::Recording);

        s.tick(); // same pause, already looked at
        s.recorder.samples.extend((0..8_000).map(hush)); // released half a second later
        s.handle(Cmd::StopAndInsert);

        // No transcription after release: the look was the answer.
        assert_eq!(s.stt.seen_lens, vec![LOOK]);
        assert_eq!(s.stt.transcribe_calls, 0);
        assert_eq!(
            s.injector.injected,
            vec!["First one. Second one.".to_string()]
        );
        assert_eq!(
            s.injector.metrics[0].unwrap().capture_samples,
            LOOK as u64 + 8_000
        );
    }

    #[test]
    fn a_speaker_who_went_on_keeps_finished_sentences_and_release_does_the_rest() {
        let mut s = live_session(FakeStt::ok("Second one and more."));
        s.handle(Cmd::StartRecording);
        s.tick();
        keep_talking(&mut s);
        s.tick(); // no new pause yet
        s.handle(Cmd::StopAndInsert);

        assert_eq!(s.stt.seen_lens, vec![LOOK, TOTAL - CUT]);
        assert_eq!(
            s.injector.injected,
            vec!["First one. Second one and more.".to_string()]
        );
    }

    #[test]
    fn a_sentence_cut_restarts_the_scan_at_the_first_uncommitted_sample() {
        let mut s = live_session(FakeStt::ok("unused"));
        s.handle(Cmd::StartRecording);
        s.tick();
        // CUT is halfway through a 20 ms frame. The next look is shorter
        // than the first, so no complete frame from that scan is reusable.
        keep_talking(&mut s);
        s.recorder.samples.extend((0..12_800).map(hush));
        s.stt.words = Some(timed(&[("Second one and more.", 0, TOTAL - CUT)]));
        s.tick();
        s.handle(Cmd::StopAndInsert);
        assert_eq!(s.stt.seen_lens, [LOOK, TOTAL + 12_800 - CUT]);
        assert_eq!(s.injector.injected, ["First one. Second one and more."]);
    }

    #[test]
    fn release_in_a_partial_frame_rechecks_even_a_short_speech_ending() {
        let mut s = live_session(FakeStt::ok("Send it."));
        s.stt.words = Some(timed(&[("Send.", 0, 112_000)]));
        s.policy.command_target = Some(devtext::Target::Agent);
        s.handle(Cmd::StartRecording);
        s.tick();
        s.recorder.samples.extend((0..160).map(tone));
        s.handle(Cmd::StopAndInsert);
        assert_eq!(s.stt.seen_lens, [LOOK, LOOK + 160]);
        assert!(s.injector.pressed.is_empty());
        assert_eq!(s.injector.injected, ["Send it."]);
    }

    #[test]
    fn a_quiet_correction_after_a_pause_cannot_submit_a_stale_approval() {
        let mut s = live_session(FakeStt::ok("Approve? Nu."));
        s.policy.command_target = Some(devtext::Target::Agent);
        s.stt.words = Some(timed(&[("Approve.", 0, 112_000)]));
        for _ in 0..2 {
            s.recorder.samples = at_the_look();
            s.handle(Cmd::StartRecording);
            s.tick();
            s.recorder.samples.extend((0..3_200).map(|i| tone(i) / 20));
            s.handle(Cmd::StopAndInsert);
            assert!(s.injector.pressed.is_empty());
        }
        assert_eq!(s.stt.transcribe_calls, 2);
        assert_eq!(s.injector.injected, ["Approve? Nu.", "Approve? Nu."]);
    }

    #[test]
    fn a_quiet_final_constraint_reaches_the_reviewed_task() {
        let final_text = "Use 15, not 50.";
        let (mut s, sent) = factory_session(FakeStt::ok(final_text), vec![], Ok("Ready".into()));
        s.recorder.peekable = true;
        s.recorder.samples = at_the_look();
        s.stt.words = Some(timed(&[("Use 15.", 0, 112_000)]));
        s.handle_for(Cmd::StartRecording, Gesture::SendToFactory);
        s.tick();
        s.recorder.samples.extend((0..7_360).map(|i| tone(i) / 20));
        s.handle(Cmd::StopAndInsert);
        assert_eq!(s.stt.seen_lens, [LOOK, LOOK + 7_360]);
        assert_eq!(*sent.lock().unwrap(), [final_text]);
        assert!(s.injector.injected.is_empty());
    }

    #[test]
    fn each_look_previews_what_was_heard_and_release_takes_it_away() {
        let mut s = live_session(FakeStt::ok("Second one and more."));
        s.handle(Cmd::StartRecording);
        assert!(s.ui.previews.is_empty());
        s.tick();
        // The kept sentence and the one still open, together.
        assert_eq!(s.ui.previews, vec!["First one. Second one."]);
        s.tick(); // no new pause, no new preview
        assert_eq!(s.ui.previews.len(), 1);

        keep_talking(&mut s);
        s.handle(Cmd::StopAndInsert);
        assert_eq!(s.ui.previews, vec!["First one. Second one.", ""]);
        // Nothing reached the target before release, and only the final text after.
        assert_eq!(s.injector.injected, vec!["First one. Second one and more."]);
    }

    #[test]
    fn a_long_preview_is_only_its_last_words() {
        let mut s = live_session(FakeStt::ok("unused"));
        let long = "word ".repeat(40);
        s.stt.words = Some(timed(&[(long.trim(), 0, 112_000)]));
        s.handle(Cmd::StartRecording);
        s.tick();
        let shown = &s.ui.previews[0];
        assert!(shown.chars().count() <= PREVIEW_CHARS, "{shown}");
        assert!(shown.starts_with('…') && shown.ends_with("word"));
    }

    #[test]
    fn cancel_and_reset_take_the_preview_away_and_a_recording_without_one_sends_nothing() {
        for reset in [false, true] {
            let mut s = live_session(FakeStt::ok("hello"));
            s.handle(Cmd::StartRecording);
            s.tick();
            if reset {
                s.reset();
            } else {
                s.handle(Cmd::Cancel);
            }
            assert_eq!(s.ui.previews.last().map(String::as_str), Some(""));
            assert_eq!(s.ui.previews.len(), 2);

            // A short dictation never looked, so there is nothing to clear.
            s.recorder.samples = loud(3);
            s.handle(Cmd::StartRecording);
            s.handle(Cmd::StopAndInsert);
            assert_eq!(s.ui.previews.len(), 2);
        }
    }

    #[test]
    fn nothing_is_previewed_while_the_policy_forbids_it() {
        let mut s = live_session(FakeStt::ok("hello"));
        s.policy.no_preview = true;
        s.handle(Cmd::StartRecording);
        s.tick();
        s.handle(Cmd::StopAndInsert);
        assert!(s.ui.previews.is_empty());
        // The look itself still counts: release had nothing left to transcribe.
        assert_eq!(s.stt.transcribe_calls, 0);
        assert_eq!(s.injector.injected, vec!["First one. Second one."]);
    }

    #[test]
    fn a_preview_on_screen_is_taken_away_when_it_stops_being_allowed() {
        let mut s = live_session(FakeStt::ok("hello"));
        s.handle(Cmd::StartRecording);
        s.tick();
        // Secure input comes on; the speaker goes on and pauses again.
        s.policy.no_preview = true;
        keep_talking(&mut s);
        s.recorder.samples.extend((0..12_800).map(hush));
        s.tick();
        assert_eq!(s.ui.previews, vec!["First one. Second one.", ""]);
        s.handle(Cmd::StopAndInsert);
        assert_eq!(s.ui.previews.len(), 2);
    }

    #[test]
    fn a_preview_goes_at_the_next_tick_not_at_the_next_look() {
        let mut s = live_session(FakeStt::ok("hello"));
        s.handle(Cmd::StartRecording);
        s.tick();
        assert_eq!(s.ui.previews.len(), 1);
        // Secure input comes on and nothing new is said: there is no pause
        // to look at, so no look. The words must still leave the screen.
        s.policy.no_preview = true;
        s.tick();
        assert_eq!(s.ui.previews, vec!["First one. Second one.", ""]);
        assert_eq!(s.stt.seen_lens, vec![LOOK], "no second look happened");
        // Cleared once, not on every tick.
        s.tick();
        assert_eq!(s.ui.previews.len(), 2);

        // Also when the looking has stopped for this recording.
        let mut s = live_session(FakeStt::ok("hello"));
        s.handle(Cmd::StartRecording);
        s.tick();
        s.live.stopped = true;
        assert!(s.needs_tick(), "a visible preview may need to be redacted");
        s.policy.no_preview = true;
        s.tick();
        assert!(!s.needs_tick());
        assert_eq!(s.ui.previews.last().map(String::as_str), Some(""));
    }

    #[test]
    fn a_look_that_finds_no_finished_sentence_keeps_nothing() {
        let mut s = live_session(FakeStt::ok("hello"));
        s.stt.words = Some(timed(&[
            ("day", 0, 50_000),
            ("one", 50_000, 100_000),
            ("and.", 100_000, 112_000),
        ]));
        s.handle(Cmd::StartRecording);
        s.tick();
        keep_talking(&mut s);
        s.handle(Cmd::StopAndInsert);

        assert_eq!(s.stt.seen_lens, vec![LOOK, TOTAL]);
        assert_eq!(s.injector.injected, vec!["hello".to_string()]);
    }

    #[test]
    fn an_engine_that_cannot_time_words_or_fails_is_not_asked_again() {
        for fails in [false, true] {
            let mut s = live_session(FakeStt::ok("hello"));
            s.stt.words = None;
            s.stt.words_fail = fails;
            s.handle(Cmd::StartRecording);
            s.tick();
            s.tick();
            assert_eq!(s.stt.seen_lens, vec![LOOK]);
            assert!(s.ui.errors.is_empty());

            s.handle(Cmd::StopAndInsert);
            assert_eq!(s.stt.seen_lens, vec![LOOK, LOOK]);
            assert_eq!(s.injector.injected, vec!["hello".to_string()]);
        }
    }

    #[test]
    fn everything_heard_ahead_is_discarded_when_the_capture_lost_audio() {
        let mut s = live_session(FakeStt::ok("hello"));
        s.recorder.incomplete = true;
        s.handle(Cmd::StartRecording);
        s.tick();
        s.handle(Cmd::StopAndInsert);

        assert_eq!(s.stt.seen_lens, vec![LOOK, LOOK]);
        assert_eq!(s.injector.injected, vec!["hello".to_string()]);
    }

    #[test]
    fn a_stopping_tap_that_cuts_into_a_look_never_pastes_discarded_audio() {
        // The stopping press can arrive while a look is due. It cuts back
        // through its own click even though the capture reports no losses.
        let mut s = live_session(FakeStt::ok("First one."));
        let keep = crate::tail::Plan::Back { end: None, ms: 160 }.keep(LOOK);
        s.recorder.samples[keep..].fill(6_000);
        s.stt.words = Some(timed(&[
            ("First", 0, 56_000),
            ("one.", 56_000, keep),
            ("Extra.", keep, LOOK),
        ]));
        s.handle(Cmd::StartRecording);
        s.tick();
        s.recorder.samples.truncate(keep);
        s.handle(Cmd::StopAndInsert);
        assert_eq!(s.stt.seen_lens, vec![LOOK, keep]);
        assert_eq!(s.injector.injected, ["First one."]);
        assert_eq!(s.injector.metrics[0].unwrap().capture_samples, keep as u64);
    }

    #[test]
    fn a_trimmed_preview_cannot_trigger_a_voice_command() {
        let mut s = live_session(FakeStt::ok("Review the plan."));
        s.policy.command_target = Some(devtext::Target::Shell);
        s.recorder.samples[LOOK - 960..].fill(6_000);
        s.stt.words = Some(timed(&[("Enter.", LOOK - 900, LOOK)]));
        s.handle(Cmd::StartRecording);
        s.tick();
        s.recorder.samples.truncate(LOOK - 960);
        s.handle(Cmd::StopAndInsert);
        assert!(s.injector.pressed.is_empty());
        assert_eq!(s.injector.injected, ["Review the plan."]);
    }

    #[test]
    fn cancel_discards_what_was_heard_and_tick_is_inert_outside_a_recording() {
        let mut s = live_session(FakeStt::ok("hello"));
        s.tick();
        assert!(s.stt.seen_lens.is_empty());

        s.handle(Cmd::StartRecording);
        s.tick();
        s.handle(Cmd::Cancel);
        s.recorder.samples = loud(3);
        s.handle(Cmd::StartRecording);
        s.handle(Cmd::StopAndInsert);

        assert_eq!(s.stt.seen_lens, vec![LOOK, 3]);
        assert_eq!(s.injector.injected, vec!["hello".to_string()]);
    }

    #[test]
    fn release_only_recordings_skip_all_audio_peeks_without_disabling_the_next_preview() {
        let mut s = live_session(FakeStt::ok("hello"));
        s.recorder.release_only = true;
        assert!(!s.needs_tick());
        s.handle(Cmd::StartRecording);
        assert!(!s.needs_tick());
        // Even a host that unconditionally ticks cannot spend time copying
        // samples or running a recognizer that cannot emit word timestamps.
        for _ in 0..1200 {
            s.tick();
        }
        assert_eq!(s.recorder.peek_calls, 0);
        assert!(s.stt.seen_lens.is_empty());
        s.handle(Cmd::StopAndInsert);
        assert_eq!(s.stt.seen_lens, vec![LOOK]);
        assert_eq!(s.stt.transcribe_calls, 1);
        assert_eq!(s.injector.injected, vec!["hello"]);
        s.recorder.release_only = false;
        s.recorder.samples = at_the_look();
        s.handle(Cmd::StartRecording);
        assert!(s.needs_tick());
        s.tick();
        assert_eq!(s.recorder.peek_calls, 1);
        assert_eq!(s.stt.seen_lens, vec![LOOK, LOOK]);
        s.handle(Cmd::Cancel);
    }

    #[test]
    fn a_recorder_that_cannot_look_ahead_keeps_the_single_pass() {
        let mut s = live_session(FakeStt::ok("hello"));
        s.recorder.peekable = false;
        s.handle(Cmd::StartRecording);
        assert!(s.needs_tick());
        s.tick();
        assert!(!s.needs_tick());
        s.handle(Cmd::StopAndInsert);
        assert_eq!(s.stt.seen_lens, vec![LOOK]);
        assert_eq!(s.stt.transcribe_calls, 1);
    }

    #[test]
    fn a_host_that_caught_a_panic_can_throw_what_was_heard_away() {
        let mut s = live_session(FakeStt::ok("hello"));
        s.handle(Cmd::StartRecording);
        s.tick();
        s.abandon_live_parts();
        s.tick();
        s.handle(Cmd::StopAndInsert);
        assert_eq!(s.stt.seen_lens, vec![LOOK, LOOK]);
        assert_eq!(s.injector.injected, vec!["hello".to_string()]);
    }

    #[test]
    fn speech_that_runs_too_long_without_a_sentence_end_stops_the_looking() {
        let mut s = live_session(FakeStt::ok("hello"));
        // 31 s of speech, then a pause.
        s.recorder.samples = (0..16_000 * 31)
            .map(tone)
            .chain((0..12_800).map(hush))
            .collect();
        s.handle(Cmd::StartRecording);
        s.tick();
        assert!(s.stt.seen_lens.is_empty());
        s.handle(Cmd::StopAndInsert);
        assert_eq!(s.stt.transcribe_calls, 1);
    }

    #[test]
    fn uninterrupted_speech_stops_copying_and_scanning_at_the_look_limit() {
        let mut s = live_session(FakeStt::ok("Full transcript."));
        s.recorder.samples = (0..segment::MAX_PART).map(tone).collect();
        s.handle(Cmd::StartRecording);
        s.tick();
        assert!(!s.live.stopped);
        s.recorder.samples.extend((0..4_000).map(tone));
        s.tick();
        assert!(s.live.stopped);
        assert_eq!(s.live.pending.capacity(), 0);
        keep_talking(&mut s);
        s.tick();
        let total = s.recorder.samples.len();
        s.handle(Cmd::StopAndInsert);
        assert_eq!(s.stt.seen_lens, [total]);
        assert_eq!(s.injector.injected, ["Full transcript."]);
    }

    #[test]
    fn a_long_hold_after_a_look_still_checks_for_new_speech_on_release() {
        for resumed in [false, true] {
            let mut s = live_session(FakeStt::ok("Second one and more."));
            s.handle(Cmd::StartRecording);
            s.tick();
            s.recorder
                .samples
                .resize(CUT + segment::MAX_PART + 4_000, 40);
            s.tick();
            assert!(s.live.stopped);
            if resumed {
                keep_talking(&mut s);
            }
            s.handle(Cmd::StopAndInsert);
            assert_eq!(s.stt.transcribe_calls, usize::from(resumed));
            let expected = if resumed {
                "First one. Second one and more."
            } else {
                "First one. Second one."
            };
            assert_eq!(s.injector.injected, [expected]);
        }
    }

    fn terminal(target: devtext::Target) -> Option<devtext::Context> {
        Some(devtext::Context {
            target,
            files: vec!["src/app_state.rs".to_string()],
        })
    }

    #[test]
    fn at_a_shell_prompt_the_transcript_is_a_command_and_skips_polish() {
        let stt = FakeStt::ok("Git add appstate.rs and and git push dash dash force.");
        let mut s = session(loud(1), stt, true, vec![]);
        s.policy.terminal = terminal(devtext::Target::Shell);
        s.handle(Cmd::StartRecording);
        s.handle(Cmd::StopAndInsert);

        assert_eq!(s.policy.begun, 1);
        assert_eq!(
            s.injector.injected,
            vec!["git add src/app_state.rs && git push --force".to_string()]
        );
    }

    #[test]
    fn in_an_agent_the_transcript_stays_polished_prose_with_a_mention() {
        let stt = FakeStt::ok("fix the bug in appstate.rs");
        let mut s = session(loud(1), stt, true, vec![]);
        s.policy.terminal = terminal(devtext::Target::Agent);
        s.handle(Cmd::StartRecording);
        s.handle(Cmd::StopAndInsert);

        // Capitalized by the polish stage; its full stop is not glued to the path.
        assert_eq!(
            s.injector.injected,
            vec!["Fix the bug in @src/app_state.rs".to_string()]
        );
    }

    #[test]
    fn a_command_word_into_an_agent_presses_its_key_and_types_nothing() {
        let mut s = session(loud(1), FakeStt::ok("Approve."), true, vec![]);
        s.policy.command_target = Some(devtext::Target::Agent);
        s.handle(Cmd::StartRecording);
        s.handle(Cmd::StopAndInsert);
        assert!(s.injector.injected.is_empty());
        assert_eq!(
            s.injector.pressed,
            vec![(voice_command::Key::Return, "approve", true)]
        );
        assert_eq!(s.ui.states.last(), Some(&PillState::Idle));
    }

    #[test]
    fn a_sentence_into_an_agent_is_dictated_even_with_commands_on() {
        let mut s = session(loud(1), FakeStt::ok("send it to bob"), true, vec![]);
        s.policy.command_target = Some(devtext::Target::Agent);
        s.handle(Cmd::StartRecording);
        s.handle(Cmd::StopAndInsert);
        assert!(s.injector.pressed.is_empty());
        assert_eq!(s.injector.injected, vec!["Send it to bob.".to_string()]);
    }

    #[test]
    fn an_incomplete_capture_never_presses_a_terminal_key() {
        for (target, heard) in [
            (devtext::Target::Shell, "send"),
            (devtext::Target::Agent, "approve"),
            (devtext::Target::Agent, "stop"),
        ] {
            let mut s = session(loud(16_000), FakeStt::ok(heard), false, vec![]);
            s.policy.command_target = Some(target);
            s.policy.terminal = terminal(target);
            s.recorder.incomplete = true;
            s.handle(Cmd::StartRecording);
            s.handle(Cmd::StopAndInsert);
            assert!(s.injector.pressed.is_empty(), "{heard}");
            assert_eq!(s.injector.injected, [heard]);
            assert_eq!(s.injector.metrics, [None]);
        }
    }

    #[test]
    fn a_voice_snippet_needs_an_intact_recording_even_if_it_overrides_send() {
        for complete in [false, true] {
            let mut s = session(loud(16_000), FakeStt::ok("send"), false, vec![]);
            s.policy.command_target = Some(devtext::Target::Shell);
            s.policy.terminal = terminal(devtext::Target::Shell);
            s.policy.snippets = dict("send", "git status\n");
            s.recorder.incomplete = !complete;
            s.handle(Cmd::StartRecording);
            s.handle(Cmd::StopAndInsert);
            assert!(s.injector.pressed.is_empty());
            assert_eq!(
                s.injector.injected,
                [if complete { "git status\n" } else { "send" }]
            );
        }
    }

    #[test]
    fn without_a_command_target_a_command_word_is_text() {
        let mut s = session(loud(1), FakeStt::ok("send"), true, vec![]);
        s.handle(Cmd::StartRecording);
        s.handle(Cmd::StopAndInsert);
        assert!(s.injector.pressed.is_empty());
        assert_eq!(s.injector.injected.len(), 1);
    }

    #[test]
    fn at_a_shell_prompt_only_send_presses_return() {
        let mut s = session(loud(1), FakeStt::ok("Yes."), true, vec![]);
        s.policy.command_target = Some(devtext::Target::Shell);
        s.handle(Cmd::StartRecording);
        s.handle(Cmd::StopAndInsert);
        assert!(s.injector.pressed.is_empty());

        let mut s = session(loud(1), FakeStt::ok("Enter."), true, vec![]);
        s.policy.command_target = Some(devtext::Target::Shell);
        s.handle(Cmd::StartRecording);
        s.handle(Cmd::StopAndInsert);
        assert_eq!(
            s.injector.pressed,
            vec![(voice_command::Key::Return, "enter", true)]
        );
        assert!(s.injector.injected.is_empty());
    }

    #[test]
    fn a_command_word_sent_to_factory_is_an_idea_not_a_key() {
        let (mut s, sent) = factory_session(FakeStt::ok("stop"), vec![], Ok("Sent".to_string()));
        s.policy.command_target = Some(devtext::Target::Agent);
        s.handle_for(Cmd::StartRecording, Gesture::SendToFactory);
        s.handle(Cmd::StopAndInsert);
        assert!(s.injector.pressed.is_empty());
        assert_eq!(sent.lock().unwrap().len(), 1);
    }

    #[test]
    fn an_idea_sent_to_factory_from_a_terminal_is_not_shaped_as_a_command() {
        let (mut s, sent) = factory_session(
            FakeStt::ok("Git push dash m appstate.rs"),
            vec![],
            Ok("Sent".to_string()),
        );
        s.policy.terminal = terminal(devtext::Target::Shell);
        s.handle_for(Cmd::StartRecording, Gesture::SendToFactory);
        s.handle(Cmd::StopAndInsert);
        assert!(s.injector.injected.is_empty());
        assert_eq!(
            *sent.lock().expect("sent lock"),
            vec!["Git push dash m appstate.rs.".to_string()]
        );
    }

    #[test]
    fn names_are_corrected_after_the_dictionary_and_before_polish() {
        // The dictionary turns "geek buy" into "geek bye"; the hint joins
        // that into the project's name; polish sees the result.
        let spy = SpyPolisher::default();
        let seen = std::sync::Arc::clone(&spy.seen);
        let mut s = session_with(
            loud(3),
            FakeStt::ok("open the geek buy repo"),
            true,
            dict("buy", "bye"),
            spy,
        );
        s.policy.names = vec![hints::Hint::project("geek-bye")];
        s.handle(Cmd::StartRecording);
        s.handle(Cmd::StopAndInsert);
        assert_eq!(
            *seen.lock().expect("spy lock"),
            vec![("open the geek-bye repo".to_string(), true)]
        );
    }

    #[test]
    fn history_spellings_survive_project_hints_without_chaining() {
        let raw = "Open shortcut and geek bye, then see `geek bye`.";
        let mut s = session(
            loud(3),
            FakeStt::ok(raw),
            false,
            vec![
                ("shortcut".into(), "geekbye".into()),
                ("GeekBye".into(), "MyRepo".into()),
                ("MyRepo".into(), "wrong".into()),
            ],
        );
        s.policy.names = vec![hints::Hint::project("GeekBye")];
        s.handle(Cmd::StartRecording);
        s.handle(Cmd::StopAndInsert);
        assert_eq!(
            s.injector.injected,
            ["Open geekbye and MyRepo, then see `geek bye`."]
        );
    }

    #[test]
    fn project_hints_respect_a_personal_phrase_and_its_spacing() {
        let mut s = session(
            loud(3),
            FakeStt::ok("Open the shortcut repo, then geek bye."),
            true,
            dict("shortcut", "geek bye"),
        );
        s.policy.names = vec![hints::Hint::project("geek-bye")];
        s.handle(Cmd::StartRecording);
        s.handle(Cmd::StopAndInsert);
        assert_eq!(
            s.injector.injected,
            ["Open the geek bye repo, then geek-bye."]
        );
    }

    #[test]
    fn names_are_corrected_before_a_command_is_shaped_for_the_shell() {
        let stt = FakeStt::ok("Git checkout kee bye");
        let mut s = session(loud(1), stt, true, vec![]);
        s.policy.terminal = terminal(devtext::Target::Shell);
        s.policy.names = vec![hints::Hint::project("keebye")];
        s.handle(Cmd::StartRecording);
        s.handle(Cmd::StopAndInsert);
        assert_eq!(s.injector.injected, vec!["git checkout keebye".to_string()]);
    }

    #[test]
    fn a_voice_snippet_is_not_touched_by_names() {
        let mut s = session(loud(16000), FakeStt::ok("geek bye"), true, vec![]);
        s.policy.snippets = vec![("geek bye".into(), "geek bye, literally".into())];
        s.policy.names = vec![hints::Hint::project("geek-bye")];
        s.handle(Cmd::StartRecording);
        s.handle(Cmd::StopAndInsert);
        assert_eq!(s.injector.injected, vec!["geek bye, literally"]);
    }

    #[test]
    fn prose_is_followed_by_one_space_and_nothing_else_is() {
        assert_eq!(spaced_for_paste("Hello there."), "Hello there. ");
        assert_eq!(spaced_for_paste("already spaced "), "already spaced ");
        assert_eq!(spaced_for_paste("line\n"), "line\n");
        assert_eq!(spaced_for_paste(""), "");
    }

    /// Records which entry point the session used for each insertion.
    #[derive(Default)]
    struct KindInjector(std::rc::Rc<std::cell::RefCell<Vec<(&'static str, String)>>>);
    impl Injector for KindInjector {
        fn inject(&mut self, text: &str, _: Option<DictationMetrics>, _: bool) {
            self.0.borrow_mut().push(("exact", text.to_string()));
        }
        fn inject_prose(&mut self, text: &str, _: Option<DictationMetrics>, _: bool) {
            self.0.borrow_mut().push(("prose", text.to_string()));
        }
    }

    #[test]
    fn a_sentence_is_prose_but_a_snippet_and_a_shell_command_are_exact() {
        let run = |heard: &str, snippets: Vec<(String, String)>, shell: bool| {
            let seen = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            let mut s = Session::new(
                FakeRecorder {
                    samples: loud(32_000),
                    ..Default::default()
                },
                FakeStt::ok(heard),
                KindInjector(std::rc::Rc::clone(&seen)),
                FakeUi::default(),
                FakePolicy {
                    snippets,
                    enhancement_enabled: false,
                    dictionary: vec![],
                    terminal: shell.then(|| devtext::Context {
                        target: devtext::Target::Shell,
                        files: vec![],
                    }),
                    command_target: None,
                    names: Vec::new(),
                    languages: Languages::default(),
                    begun: 0,
                    no_preview: false,
                },
                RuleBasedPolisher,
            );
            s.handle(Cmd::StartRecording);
            s.handle(Cmd::StopAndInsert);
            let got = seen.borrow().clone();
            got
        };
        assert_eq!(
            run("hello world", vec![], false),
            vec![("prose", "hello world".to_string())]
        );
        assert_eq!(
            run("Git status", vec![], true),
            vec![("exact", "git status".to_string())]
        );
        assert_eq!(
            run(
                "my reply",
                vec![("my reply".to_string(), "Thanks!".to_string())],
                false
            ),
            vec![("exact", "Thanks!".to_string())]
        );
    }

    fn dict(k: &str, v: &str) -> Vec<(String, String)> {
        vec![(k.to_string(), v.to_string())]
    }

    #[test]
    fn start_recording_starts_recorder_and_shows_recording() {
        let mut s = session(loud(3), FakeStt::ok(""), false, vec![]);
        s.handle(Cmd::StartRecording);

        assert_eq!(s.recorder.start_calls, 1);
        assert_eq!(s.state(), PillState::Recording);
        assert_eq!(s.ui.states, vec![PillState::Recording]);
        assert_eq!(s.ui.routes, [Destination::Paste]);
    }

    #[test]
    fn recording_reports_the_selected_recipient_even_with_a_pending_question() {
        struct Waiting;
        impl Answerer for Waiting {
            fn pending(&mut self) -> Option<ask::Pending> {
                Some(ask::Pending {
                    id: QuestionId(7),
                    since_ms: 0,
                })
            }
            fn now_ms(&mut self) -> u64 {
                60_000
            }
            fn answer(
                &mut self,
                _: QuestionId,
                _: &str,
                _: bool,
                _: Start,
            ) -> Result<String, String> {
                unreachable!()
            }
        }
        for (gesture, expected) in [
            (Gesture::SendToFactory, Destination::Factory),
            (Gesture::Dictate, Destination::Answer(QuestionId(7))),
        ] {
            let mut s = session(loud(3), FakeStt::ok(""), false, vec![]).with_answerer(Waiting);
            s.handle_for(Cmd::StartRecording, gesture);
            assert_eq!(s.ui.routes, [expected]);
            s.handle(Cmd::Cancel);
            assert_eq!(s.ui.states, [PillState::Recording, PillState::Idle]);
        }
    }

    #[test]
    fn a_phrase_preview_from_history_replays_across_cleaned_words() {
        for (speech, heard, written) in [
            ("Deploy to CubaNeets today.", "Kubernetes today", "K8s now"),
            ("repeat um this", "repeat this", "Repeat the test"),
        ] {
            let run = |entries| {
                let mut s = session(loud(3), FakeStt::ok(speech), true, entries);
                s.handle(Cmd::StartRecording);
                s.handle(Cmd::StopAndInsert);
                assert_eq!(s.stt.transcribe_calls, 1);
                s.injector.injected.remove(0)
            };
            let displayed = run(vec![]);
            let preview = crate::dictionary::preview(&displayed, heard.into(), written.into())
                .unwrap()
                .join(written);
            let entries = dict(heard, written);
            crate::dictionary::validate_update(&[], &entries).unwrap();
            assert_eq!(run(entries), preview);
        }
    }

    #[test]
    fn displayed_phrase_matching_never_chains_an_earlier_replacement() {
        for (speech, original, spelled, next, expected) in [
            (
                "Call Even today.",
                "even",
                "Evin",
                "Evin today",
                "Call Evin today.",
            ),
            (
                "Deploy to CubaNeets today.",
                "Kubernetes",
                "K8s",
                "K8s today",
                "Deploy to K8s today.",
            ),
            (
                "repeat um this",
                "repeat this",
                "Repeat the test",
                "repeat the test",
                "Repeat the test.",
            ),
        ] {
            let mut entries = dict(original, spelled);
            entries.extend(dict(next, "Wrong"));
            let mut s = session(loud(3), FakeStt::ok(speech), true, entries);
            s.handle(Cmd::StartRecording);
            s.handle(Cmd::StopAndInsert);
            assert_eq!(s.injector.injected, [expected]);
        }
    }

    #[test]
    fn an_applied_leading_alias_keeps_the_spelling_shown_in_history() {
        for (speech, heard, written) in [
            ("Jay queue can filter 25 rows, not 52.", "Jay queue", "jq"),
            (
                "Um, package runner is still slow.",
                "package runner",
                "pnpm",
            ),
            (
                "Start tool, then start tool again.",
                "start tool",
                "cargo-audit",
            ),
            ("Our compiler nu trebuie schimbat.", "our compiler", "rustc"),
            (
                "Formatter flag must stay off.",
                "formatter flag",
                "--no-format",
            ),
            ("CubaNeets cluster settings.", "Kubernetes", "kube"),
            ("Kibi is offline.", "Keebye", "kb"),
            ("Start tool, not start tool.", "start tool", "șir"),
        ] {
            for target in [None, terminal(devtext::Target::Agent)] {
                let run = |entries| {
                    let mut s = session(loud(3), FakeStt::ok(speech), true, entries);
                    s.policy.terminal = target.clone();
                    s.handle(Cmd::StartRecording);
                    s.handle(Cmd::StopAndInsert);
                    s.injector.injected.remove(0)
                };
                let expected =
                    crate::dictionary::preview(&run(vec![]), heard.into(), written.into())
                        .unwrap()
                        .join(written);
                assert_eq!(run(dict(heard, written)), expected, "{speech}");
            }
        }
    }

    #[test]
    fn a_leading_project_alias_wins_over_a_later_personal_match() {
        let mut s = session(
            loud(3),
            FakeStt::ok("Geek bye needs package runner, not version 7."),
            true,
            vec![
                ("GeekBye".into(), "myrepo".into()),
                ("package runner".into(), "pnpm".into()),
                ("myrepo".into(), "wrong".into()),
            ],
        );
        s.policy.names = vec![hints::Hint::project("GeekBye")];
        s.handle(Cmd::StartRecording);
        s.handle(Cmd::StopAndInsert);
        assert_eq!(s.injector.injected, ["myrepo needs pnpm, not version 7."]);
    }

    #[test]
    fn alias_casing_belongs_to_the_actual_match_only() {
        for (raw, expected) in [
            ("go to the park", "Go to the park."),
            ("go to the park with team alias", "Go to the park with go."),
            ("team alias must run twice", "go must run twice."),
            ("a teammate said team alias", "A teammate said go."),
            ("go, never change 15 to 50", "Go, never change 15 to 50."),
            ("nu modifica numerele", "Nu modifica numerele."),
        ] {
            let mut s = session(loud(3), FakeStt::ok(raw), true, dict("team alias", "go"));
            s.handle(Cmd::StartRecording);
            s.handle(Cmd::StopAndInsert);
            assert_eq!(s.injector.injected, [expected]);
        }
    }

    #[test]
    fn mixed_case_shell_executable_aliases_survive_command_normalization() {
        let mut s = session(
            loud(3),
            FakeStt::ok("Trade tool --no-cache -P 52."),
            true,
            dict("trade tool", "tradeCLI"),
        );
        s.policy.terminal = terminal(devtext::Target::Shell);
        s.handle(Cmd::StartRecording);
        s.handle(Cmd::StopAndInsert);
        assert_eq!(s.injector.injected, ["tradeCLI --no-cache -P 52"]);
        assert!(s.injector.pressed.is_empty());
    }

    #[test]
    fn stop_and_insert_with_enhancement_applies_dictionary_then_cleanup() {
        // raw "hello world" → dict world→World → "hello World" → cleanup → "Hello World."
        let mut s = session(
            loud(3),
            FakeStt::ok("hello world"),
            true,
            dict("world", "World"),
        );
        s.handle(Cmd::StartRecording);
        s.handle(Cmd::StopAndInsert);

        assert_eq!(s.stt.transcribe_calls, 1);
        assert_eq!(s.injector.injected, vec!["Hello World.".to_string()]);
        assert_eq!(s.state(), PillState::Idle);
        assert_eq!(
            s.ui.states,
            vec![
                PillState::Recording,
                PillState::Transcribing,
                PillState::Injecting,
                PillState::Idle,
            ]
        );
    }

    #[test]
    fn stop_and_insert_without_enhancement_applies_dictionary_only() {
        // raw "hello world" → dict world→World → "hello World"; cleanup skipped.
        let mut s = session(
            loud(3),
            FakeStt::ok("hello world"),
            false,
            dict("world", "World"),
        );
        s.handle(Cmd::StartRecording);
        s.handle(Cmd::StopAndInsert);

        assert_eq!(s.injector.injected, vec!["hello World".to_string()]);
        assert_eq!(s.state(), PillState::Idle);
    }

    #[test]
    fn product_names_are_corrected_without_any_user_entry() {
        // Verbatim from the owner's demo, 25 Nov 2026.
        let stt = FakeStt::ok("review the fixes that Cloud Call did on A factory");
        let mut s = session(loud(3), stt, false, vec![]);
        s.handle(Cmd::StartRecording);
        s.handle(Cmd::StopAndInsert);
        assert_eq!(
            s.injector.injected,
            vec!["review the fixes that Claude Code did on A factory".to_string()]
        );
    }

    #[test]
    fn the_user_dictionary_beats_the_product_lexicon() {
        let stt = FakeStt::ok("my cat kibi");
        let mut s = session(loud(3), stt, false, dict("kibi", "Kibi"));
        s.handle(Cmd::StartRecording);
        s.handle(Cmd::StopAndInsert);
        assert_eq!(s.injector.injected, vec!["my cat Kibi".to_string()]);
    }

    #[test]
    fn a_personal_factory_name_only_changes_the_phrase_the_user_chose() {
        let stt = FakeStt::ok("Ask the agent to add a factory method in shop floor.");
        let mut s = session(loud(3), stt, false, dict("shop floor", "Air Factory"));
        s.handle(Cmd::StartRecording);
        s.handle(Cmd::StopAndInsert);
        assert_eq!(
            s.injector.injected,
            vec!["Ask the agent to add a factory method in Air Factory."]
        );
    }

    #[test]
    fn cancel_stops_recorder_without_transcribing_or_injecting() {
        let mut s = session(loud(3), FakeStt::ok("hello"), true, vec![]);
        s.handle(Cmd::StartRecording);
        s.handle(Cmd::Cancel);

        assert_eq!(s.recorder.stop_calls, 1);
        assert_eq!(s.stt.transcribe_calls, 0);
        assert!(s.injector.injected.is_empty());
        assert_eq!(s.state(), PillState::Idle);
    }

    #[test]
    fn synchronous_stt_rejects_producer_gestures_and_recovers_after_panic() {
        use crate::admission::Admission;
        use std::sync::Arc;
        for panic in [false, true] {
            let admission = Arc::new(Admission::default());
            admission.release();
            let producer = admission.clone();
            let (tx, rx) = std::sync::mpsc::channel();
            let mut s = session(loud(1), FakeStt::ok("hello"), false, vec![]);
            s.stt.during_transcribe = Some(Box::new(move || {
                for cmd in [Cmd::StartRecording, Cmd::StopAndInsert] {
                    if producer.admit(cmd) {
                        tx.send(cmd).unwrap();
                    }
                }
                assert!(producer.reserve_update().is_none());
                assert!(!panic, "STT panic");
            }));
            assert!(admission.admit(Cmd::StartRecording));
            assert!(s.handle_admitted(Cmd::StartRecording, &admission));
            assert!(admission.admit(Cmd::StopAndInsert));
            assert_eq!(s.handle_admitted(Cmd::StopAndInsert, &admission), !panic);
            assert!(
                rx.try_recv().is_err(),
                "rejected gestures must never enter queue"
            );
            assert_eq!(s.state(), PillState::Idle);
            assert_eq!(admission.state(), "idle");
            assert_eq!(s.injector.injected.len(), usize::from(!panic));
            assert!(admission.admit(Cmd::StartRecording));
            assert!(s.handle_admitted(Cmd::StartRecording, &admission));
            assert_eq!(s.state(), PillState::Recording);
        }
    }

    #[test]
    fn rekey_blocks_old_tap_after_cancel_until_retirement_or_failure_cleanup() {
        use crate::admission::Admission;
        for panics in [false, true] {
            let a = Admission::default();
            a.release();
            let mut s = session(loud(1), FakeStt::ok("hello"), false, vec![]);
            assert!(a.admit(Cmd::StartRecording));
            s.handle_admitted(Cmd::StartRecording, &a);
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _rekey = a.block_starts_for_rekey();
                assert!(a.admit(Cmd::Cancel));
                s.handle_admitted(Cmd::Cancel, &a);
                assert_eq!(s.state(), PillState::Idle);
                // Worker finished, but old tap hasn't been retired yet.
                assert!(!a.gesture_allowed(false));
                assert!(!a.admit(Cmd::StartRecording));
                assert!(a.reserve_update().is_none());
                assert_eq!(s.recorder.start_calls, 1);
                assert!(!panics, "replacement failed during retirement");
                // Same scope for successful retirement or a refused replacement
                // that retains the old tap; reopening only happens on guard drop.
            }));
            assert_eq!(result.is_err(), panics);
            assert!(a.admit(Cmd::StartRecording));
            s.handle_admitted(Cmd::StartRecording, &a);
            assert_eq!(s.recorder.start_calls, 2);
        }
    }

    #[test]
    fn rekey_completion_does_not_release_still_queued_cancel() {
        let a = crate::admission::Admission::default();
        a.release();
        assert!(a.admit(Cmd::StartRecording));
        let rekey = a.block_starts_for_rekey();
        assert!(a.admit(Cmd::Cancel));
        drop(rekey);
        assert!(!a.admit(Cmd::StartRecording));
        assert_eq!(a.state(), "transcribing");
    }

    #[test]
    fn cancellation_enqueued_before_reserved_start_never_opens_microphone() {
        let a = crate::admission::Admission::default();
        a.release();
        let mut s = session(loud(1), FakeStt::ok("hello"), false, vec![]);
        assert!(a.admit(Cmd::StartRecording));
        assert!(a.admit(Cmd::Cancel));
        // External cancellation won the channel send race against the native tap.
        assert!(s.handle_admitted(Cmd::Cancel, &a));
        assert!(a.reserve_update().is_none());
        assert!(s.handle_admitted(Cmd::StartRecording, &a));
        assert_eq!(s.recorder.start_calls, 0);
        assert_eq!(s.stt.transcribe_calls, 0);
        assert_eq!(a.state(), "idle");
        assert!(a.admit(Cmd::StartRecording));
        assert!(s.handle_admitted(Cmd::StartRecording, &a));
        assert_eq!(s.state(), PillState::Recording);
    }

    #[test]
    fn cancel_before_next_start_is_deferred_after_both_failed_and_completed_cycles() {
        for fail_start in [false, true] {
            let a = crate::admission::Admission::default();
            a.release();
            let mut s = session(loud(1), FakeStt::ok("hello"), false, vec![]);
            s.recorder.fail_start = fail_start;
            assert!(a.admit(Cmd::StartRecording));
            assert!(s.handle_admitted(Cmd::StartRecording, &a));
            if !fail_start {
                assert!(a.admit(Cmd::StopAndInsert));
                assert!(s.handle_admitted(Cmd::StopAndInsert, &a));
            }
            s.recorder.fail_start = false;
            assert!(a.admit(Cmd::StartRecording));
            assert!(a.admit(Cmd::Cancel));
            assert!(s.handle_admitted(Cmd::Cancel, &a));
            assert!(a.reserve_update().is_none());
            assert!(s.handle_admitted(Cmd::StartRecording, &a));
            assert_eq!(s.recorder.start_calls, 1);
            assert_eq!(s.stt.transcribe_calls, usize::from(!fail_start));
            assert!(a.cycle_idle());
        }
    }

    #[test]
    fn queued_stop_survives_start_completion_and_failed_start() {
        for fail_start in [false, true] {
            let a = crate::admission::Admission::default();
            let (tx, rx) = std::sync::mpsc::channel();
            a.release();
            for cmd in [Cmd::StartRecording, Cmd::StopAndInsert] {
                assert!(a.admit(cmd));
                tx.send(cmd).unwrap();
            }
            let mut s = session(loud(1), FakeStt::ok("hello"), false, vec![]);
            s.recorder.fail_start = fail_start;
            assert!(s.handle_admitted(rx.recv().unwrap(), &a));
            assert_eq!(a.state(), "transcribing");
            assert!(a.reserve_update().is_none());
            assert!(!a.admit(Cmd::StartRecording));
            assert!(s.handle_admitted(rx.recv().unwrap(), &a));
            assert_eq!(a.state(), "idle");
            assert_eq!(s.stt.transcribe_calls, usize::from(!fail_start));
            assert_eq!(s.state(), PillState::Idle);
        }
    }

    #[test]
    fn busy_starts_are_rejected() {
        for state in [
            PillState::Transcribing,
            PillState::Injecting,
            PillState::Dispatching,
        ] {
            let mut s = session(loud(1), FakeStt::ok("hello"), false, vec![]);
            s.state = state;
            s.handle(Cmd::StartRecording);
            assert_eq!(s.state(), state);
            assert_eq!(s.recorder.start_calls, 0);
        }
    }

    #[test]
    fn microphone_failure_never_records_and_next_gesture_recovers() {
        let mut s = session(loud(1), FakeStt::ok("hello"), false, vec![]);
        s.recorder.fail_start = true;
        s.handle(Cmd::StartRecording);
        s.handle(Cmd::StopAndInsert);
        assert_eq!(s.state(), PillState::Idle);
        assert_eq!(s.ui.states, vec![PillState::Idle]);
        assert_eq!(s.ui.errors, vec!["No microphone"]);
        assert_eq!(s.stt.transcribe_calls, 0);
        assert!(s.injector.injected.is_empty());
        s.recorder.fail_start = false;
        s.handle(Cmd::StartRecording);
        s.handle(Cmd::StopAndInsert);
        assert_eq!(s.injector.injected, vec!["hello"]);
    }

    #[test]
    fn reset_stops_capture_returns_to_idle_and_allows_restart() {
        // A panic mid-Recording is recovered by reset(): the in-flight capture
        // is stopped/discarded, state returns to Idle, and the next hotkey
        // press starts a fresh recording normally.
        let mut s = session(loud(3), FakeStt::ok("hello"), false, vec![]);
        s.handle(Cmd::StartRecording);
        assert_eq!(s.state(), PillState::Recording);

        s.reset();
        assert_eq!(s.recorder.stop_calls, 1); // in-flight capture discarded
        assert_eq!(s.stt.transcribe_calls, 0); // not transcribed
        assert!(s.injector.injected.is_empty()); // not injected
        assert_eq!(s.state(), PillState::Idle);

        // A subsequent StartRecording works normally after the reset.
        s.handle(Cmd::StartRecording);
        assert_eq!(s.recorder.start_calls, 2);
        assert_eq!(s.state(), PillState::Recording);
    }

    #[test]
    fn stop_with_all_silence_skips_transcribe_and_inject() {
        // All-zero samples hit the silence short-circuit: nothing is
        // transcribed or injected and the session settles back at Idle.
        let mut s = session(vec![0, 0, 0], FakeStt::ok("ignored"), true, vec![]);
        s.handle(Cmd::StartRecording);
        s.handle(Cmd::StopAndInsert);

        assert_eq!(s.stt.transcribe_calls, 0);
        assert!(s.injector.injected.is_empty());
        assert_eq!(s.state(), PillState::Idle);
        assert_eq!(s.ui.states, vec![PillState::Recording, PillState::Idle]);
    }

    #[test]
    fn polisher_receives_dictionary_applied_text() {
        // The polisher must see the post-dictionary text ("hello World"), not the
        // raw transcript, and the enhancement flag from the policy.
        let spy = SpyPolisher::default();
        let seen = std::sync::Arc::clone(&spy.seen);
        let mut s = session_with(
            loud(3),
            FakeStt::ok("hello world"),
            true,
            dict("world", "World"),
            spy,
        );
        s.handle(Cmd::StartRecording);
        s.handle(Cmd::StopAndInsert);

        assert_eq!(
            *seen.lock().expect("spy lock"),
            vec![("hello World".to_string(), true)]
        );
        // SpyPolisher returns the input verbatim, so that is what gets injected.
        assert_eq!(s.injector.injected, vec!["hello World".to_string()]);
    }

    #[test]
    fn a_blank_polisher_result_falls_back_to_the_users_words() {
        struct Blank;
        impl Polisher for Blank {
            fn polish(&mut self, _: &str, _: &Languages, _: bool) -> String {
                " \t\n".into()
            }
        }
        let mut s = session_with(
            loud(16_000),
            FakeStt::ok("review the project file"),
            true,
            dict("project file", "appstate.rs"),
            Blank,
        );
        s.policy.terminal = terminal(devtext::Target::Agent);
        s.handle(Cmd::StartRecording);
        s.handle(Cmd::StopAndInsert);
        assert_eq!(s.injector.injected, ["Review the @src/app_state.rs"]);
        assert!(s.ui.errors.is_empty());
    }

    #[test]
    fn only_fillers_do_not_paste_press_keys_or_answer_an_agent() {
        for destination in [Destination::Paste, Destination::Answer(QuestionId(1))] {
            let mut s = session(three_seconds(900), FakeStt::ok("um"), true, vec![]);
            s.policy.command_target = Some(devtext::Target::Agent);
            s.handle(Cmd::StartRecording);
            s.destination = destination;
            s.handle(Cmd::StopAndInsert);
            assert!(s.injector.injected.is_empty());
            assert!(s.injector.pressed.is_empty());
            assert_eq!(s.ui.errors, [NO_TEXT]);
            assert_eq!(s.state(), PillState::Idle);
        }
    }

    #[test]
    fn only_fillers_do_not_dispatch_an_empty_idea() {
        let (mut s, sent) = factory_session(FakeStt::ok("um"), vec![], Ok("Sent".into()));
        s.recorder.samples = three_seconds(900);
        s.handle_for(Cmd::StartRecording, Gesture::SendToFactory);
        s.handle(Cmd::StopAndInsert);
        assert!(sent.lock().unwrap().is_empty());
        assert!(s.ui.notices.is_empty());
        assert!(!s.ui.states.contains(&PillState::Dispatching));
        assert_eq!(s.state(), PillState::Idle);
    }

    #[test]
    fn a_blank_replacement_does_not_paste_whitespace_into_a_shell() {
        let mut s = session(
            three_seconds(900),
            FakeStt::ok("omit"),
            false,
            dict("omit", "  "),
        );
        s.policy.terminal = terminal(devtext::Target::Shell);
        s.handle(Cmd::StartRecording);
        s.handle(Cmd::StopAndInsert);
        assert!(s.injector.injected.is_empty());
        assert_eq!(s.ui.errors, [NO_TEXT]);
    }

    #[test]
    fn disabled_enhancement_leaves_dictionary_text_unchanged() {
        // With enhancement off, RuleBasedPolisher must return the dictionary
        // output verbatim (no cleanup capitalization/punctuation).
        let mut s = session(
            loud(3),
            FakeStt::ok("hello world"),
            false,
            dict("world", "World"),
        );
        s.handle(Cmd::StartRecording);
        s.handle(Cmd::StopAndInsert);

        assert_eq!(s.injector.injected, vec!["hello World".to_string()]);
    }

    #[test]
    fn send_to_factory_dispatches_polished_text_instead_of_injecting() {
        // Dictionary and polish still apply; the result goes to the dispatcher.
        let (mut s, sent) = factory_session(
            FakeStt::ok("hello world"),
            dict("world", "World"),
            Ok("Review your draft in Keebye".to_string()),
        );
        s.handle_for(Cmd::StartRecording, Gesture::SendToFactory);
        s.handle_for(Cmd::StopAndInsert, Gesture::Dictate);

        assert_eq!(*sent.lock().unwrap(), vec!["Hello World.".to_string()]);
        assert!(s.injector.injected.is_empty(), "nothing is pasted");
        assert_eq!(s.ui.notices, vec!["Review your draft in Keebye"]);
        assert!(s.ui.errors.is_empty());
        assert_eq!(
            s.ui.states,
            vec![
                PillState::Recording,
                PillState::Transcribing,
                PillState::Dispatching,
                PillState::Idle,
            ]
        );
    }

    #[test]
    fn dispatcher_error_shows_reason_and_never_injects() {
        let (mut s, sent) = factory_session(
            FakeStt::ok("an idea"),
            vec![],
            Err("Factory is off or its destination changed.".to_string()),
        );
        s.handle_for(Cmd::StartRecording, Gesture::SendToFactory);
        s.handle(Cmd::StopAndInsert);

        assert_eq!(sent.lock().unwrap().len(), 1);
        assert!(s.injector.injected.is_empty());
        assert_eq!(
            s.ui.errors,
            vec!["Factory is off or its destination changed."]
        );
        assert!(s.ui.notices.is_empty());
        assert_eq!(s.state(), PillState::Idle);
    }

    #[test]
    fn plain_gesture_still_injects_with_a_dispatcher_installed() {
        let (mut s, sent) = factory_session(FakeStt::ok("hello"), vec![], Ok("x".into()));
        s.handle_for(Cmd::StartRecording, Gesture::Dictate);
        s.handle(Cmd::StopAndInsert);

        assert_eq!(s.injector.injected, vec!["Hello.".to_string()]);
        assert!(sent.lock().unwrap().is_empty());
    }

    #[test]
    fn gesture_is_latched_at_start_and_reset_by_the_next_start() {
        let (mut s, sent) = factory_session(FakeStt::ok("one"), vec![], Ok("ok".into()));
        // A redundant press while recording must not change the routing.
        s.handle_for(Cmd::StartRecording, Gesture::SendToFactory);
        s.handle_for(Cmd::StartRecording, Gesture::Dictate);
        s.recorder.samples = loud(3);
        s.handle(Cmd::StopAndInsert);
        assert_eq!(sent.lock().unwrap().len(), 1);
        assert!(s.injector.injected.is_empty());

        // The next plain press dictates again.
        s.recorder.samples = loud(3);
        s.handle(Cmd::StartRecording);
        s.handle(Cmd::StopAndInsert);
        assert_eq!(s.injector.injected, vec!["One.".to_string()]);
        assert_eq!(sent.lock().unwrap().len(), 1);
    }

    #[test]
    fn busy_factory_start_is_rejected_and_never_reroutes_the_cycle() {
        let (mut s, sent) = factory_session(FakeStt::ok("first"), vec![], Ok("ok".into()));
        // A Factory press arrives while the first (plain) cycle transcribes.
        s.handle(Cmd::StartRecording);
        s.state = PillState::Transcribing;
        s.handle_for(Cmd::StartRecording, Gesture::SendToFactory);
        assert_eq!(s.recorder.start_calls, 1, "busy start never opens the mic");
        s.state = PillState::Recording;
        s.handle(Cmd::StopAndInsert);
        assert_eq!(s.injector.injected, vec!["First.".to_string()]);
        assert!(sent.lock().unwrap().is_empty());
        assert_eq!(s.state(), PillState::Idle, "nothing replayed");
    }

    #[test]
    fn admitted_start_latches_its_gesture() {
        let (mut s, sent) = factory_session(FakeStt::ok("idea"), vec![], Ok("ok".into()));
        let a = crate::admission::Admission::default();
        a.release();
        assert!(a.admit(Cmd::StartRecording));
        assert!(s.handle_admitted_for(Cmd::StartRecording, Gesture::SendToFactory, &a));
        assert!(a.admit(Cmd::StopAndInsert));
        assert!(s.handle_admitted(Cmd::StopAndInsert, &a));
        assert_eq!(a.state(), "idle");
        assert_eq!(*sent.lock().unwrap(), vec!["Idea.".to_string()]);
        assert!(s.injector.injected.is_empty());
        assert_eq!(s.state(), PillState::Idle);
    }

    #[test]
    fn send_to_factory_without_a_dispatcher_refuses_instead_of_pasting() {
        let mut s = session(loud(3), FakeStt::ok("idea"), false, vec![]);
        s.handle_for(Cmd::StartRecording, Gesture::SendToFactory);
        s.handle(Cmd::StopAndInsert);

        assert!(s.injector.injected.is_empty());
        assert_eq!(s.ui.errors.len(), 1);
        assert_eq!(s.state(), PillState::Idle);
    }

    #[test]
    fn send_to_factory_silence_and_stt_errors_send_nothing() {
        let (mut s, sent) = factory_session(FakeStt::err("boom"), vec![], Ok("ok".into()));
        s.handle_for(Cmd::StartRecording, Gesture::SendToFactory);
        s.handle(Cmd::StopAndInsert);
        assert_eq!(s.ui.errors, vec!["Couldn't transcribe: boom".to_string()]);

        s.recorder.samples = vec![0, 0, 0];
        s.handle_for(Cmd::StartRecording, Gesture::SendToFactory);
        s.handle(Cmd::StopAndInsert);
        assert!(sent.lock().unwrap().is_empty());
        assert_eq!(s.state(), PillState::Idle);
    }

    #[test]
    fn stt_error_surfaces_and_returns_to_idle_without_inject() {
        let mut s = session(loud(3), FakeStt::err("boom"), true, vec![]);
        s.handle(Cmd::StartRecording);
        s.handle(Cmd::StopAndInsert);

        // An engine failure is reported however short the capture was.
        assert_eq!(s.ui.errors, vec!["Couldn't transcribe: boom".to_string()]);
        assert!(s.injector.injected.is_empty());
        assert_eq!(s.state(), PillState::Idle);
    }

    /// Three seconds of the given sample: long enough to have been meant.
    fn three_seconds(sample: i16) -> Vec<i16> {
        vec![sample; 48_000]
    }

    #[test]
    fn a_recording_of_silence_says_the_microphone_gave_no_sound() {
        // Digital zero, and a dead input with a little electrical noise.
        for sample in [0, 12] {
            let mut s = session(three_seconds(sample), FakeStt::ok("ignored"), true, vec![]);
            s.handle(Cmd::StartRecording);
            s.handle(Cmd::StopAndInsert);
            assert_eq!(s.ui.errors, vec![NO_SOUND.to_string()], "sample {sample}");
            assert_eq!(s.stt.transcribe_calls, 0);
            assert!(s.injector.injected.is_empty());
            assert_eq!(s.ui.states, vec![PillState::Recording, PillState::Idle]);
        }
    }

    #[test]
    fn blank_translation_suggests_checking_the_source_and_never_inserts() {
        let mut stt = FakeStt::ok("   ");
        stt.translated = true;
        let mut s = session(three_seconds(900), stt, true, vec![]);
        s.handle(Cmd::StartRecording);
        s.handle(Cmd::StopAndInsert);
        assert!(s.injector.injected.is_empty());
        assert_eq!(s.ui.errors.len(), 1);
        assert!(s.ui.errors[0].contains("English translation"));
        assert!(s.ui.errors[0].contains("source language"));
        assert_eq!(s.ui.states.last(), Some(&PillState::Idle));
    }

    #[test]
    fn sound_without_words_says_nothing_was_recognised() {
        for heard in ["", "   "] {
            let mut s = session(three_seconds(900), FakeStt::ok(heard), true, vec![]);
            s.handle(Cmd::StartRecording);
            s.handle(Cmd::StopAndInsert);
            assert_eq!(s.stt.transcribe_calls, 1);
            assert_eq!(s.ui.errors, vec![NO_WORDS.to_string()]);
            assert!(s.injector.injected.is_empty(), "nothing is inserted");
            assert_eq!(
                s.ui.states,
                vec![
                    PillState::Recording,
                    PillState::Transcribing,
                    PillState::Idle
                ]
            );
        }
    }

    #[test]
    fn an_engine_failure_is_told_apart_from_both() {
        let mut s = session(
            three_seconds(900),
            FakeStt::err("model file is damaged"),
            true,
            vec![],
        );
        s.handle(Cmd::StartRecording);
        s.handle(Cmd::StopAndInsert);
        assert_eq!(
            s.ui.errors,
            vec!["Couldn't transcribe: model file is damaged".to_string()]
        );
        assert_ne!(s.ui.errors[0], NO_SOUND);
        assert_ne!(s.ui.errors[0], NO_WORDS);
    }

    #[test]
    fn an_accidental_tap_shows_no_error_whatever_it_captured() {
        // The pre-roll and just under 1.2 s after the key press.
        let brief = PREROLL_SAMPLES + ACCIDENT_SAMPLES - 1;
        for (sample, heard) in [(0, "ignored"), (900, ""), (900, " ")] {
            let mut s = session(vec![sample; brief], FakeStt::ok(heard), true, vec![]);
            s.handle(Cmd::StartRecording);
            s.handle(Cmd::StopAndInsert);
            assert!(s.ui.errors.is_empty(), "{sample} {heard:?}");
            assert!(s.injector.injected.is_empty());
            assert_eq!(s.state(), PillState::Idle);
        }
        // One sample more and it counts as meant.
        let mut s = session(vec![0; brief + 1], FakeStt::ok(""), true, vec![]);
        s.handle(Cmd::StartRecording);
        s.handle(Cmd::StopAndInsert);
        assert_eq!(s.ui.errors, vec![NO_SOUND.to_string()]);
    }

    fn capture(samples: usize, open_ms: u64, chorded: bool) -> CapturedAudio {
        CapturedAudio {
            samples: vec![900; samples],
            complete: true,
            start: Start::Whole,
            history_enabled_at_start: true,
            open_ms,
            chorded,
        }
    }

    #[test]
    fn the_preroll_does_not_count_towards_a_recording_being_meant() {
        // A modifier shortcut held for 400 ms: with the 500 ms recorded
        // before the press that is 0.9 s of audio, which used to be "meant".
        let shortcut = PREROLL_SAMPLES + 400 * 16;
        assert_eq!(shortcut, 14_400);
        assert!(!meant(&capture(shortcut, 400, false)));
        // Held a second, plus the whole tail: still a key being held.
        assert!(!meant(&capture(
            PREROLL_SAMPLES + 1_000 * 16 + crate::tail::TAIL_MS as usize * 16 - 1,
            1_000,
            false
        )));
        // 1.2 s after the press is the line, whatever the pre-roll was.
        assert_eq!(ACCIDENT_SAMPLES, 19_200);
        assert_eq!(ACCIDENT_SAMPLES, ACCIDENT_MS as usize * 16);
        assert!(!meant(&capture(
            PREROLL_SAMPLES + ACCIDENT_SAMPLES - 1,
            0,
            false
        )));
        assert!(meant(&capture(
            PREROLL_SAMPLES + ACCIDENT_SAMPLES,
            0,
            false
        )));
        // The clock alone cannot turn a tiny fragment into a full recording.
        assert!(!meant(&capture(100, 60_000, false)));
    }

    #[test]
    fn deliberate_holds_after_a_cold_start_or_cancel_still_explain_empty_results() {
        for gap_ms in [0, 100, 500] {
            for (sample, message) in [(0, NO_SOUND), (900, NO_WORDS)] {
                let samples = vec![sample; (gap_ms + 1_500) * 16];
                let mut s = session(samples, FakeStt::ok(""), true, vec![]);
                s.recorder.open_ms = 1_500;
                s.handle(Cmd::StartRecording);
                s.handle(Cmd::StopAndInsert);
                assert_eq!(s.ui.errors, [message], "gap {gap_ms}");
                assert!(s.injector.injected.is_empty());
            }
        }
        assert!(!meant(&capture(ACCIDENT_SAMPLES, ACCIDENT_MS - 1, false)));
        assert!(meant(&capture(ACCIDENT_SAMPLES, ACCIDENT_MS, false)));
        assert!(!meant(&capture(ACCIDENT_SAMPLES, ACCIDENT_MS, true)));
    }

    #[test]
    fn a_recording_made_around_a_shortcut_is_never_meant() {
        assert!(meant(&capture(48_000, 3_000, false)));
        assert!(!meant(&capture(48_000, 3_000, true)));
        assert!(!meant(&capture(0, 3_000, true)));
    }

    #[test]
    fn a_shortcut_held_on_the_hotkey_shows_no_error() {
        // Command-Tab held for three seconds with Command as the hotkey.
        for (sample, heard) in [(900, ""), (0, "ignored")] {
            let mut s = session(three_seconds(sample), FakeStt::ok(heard), true, vec![]);
            s.recorder.chorded = true;
            s.handle(Cmd::StartRecording);
            s.handle(Cmd::StopAndInsert);
            assert!(s.ui.errors.is_empty(), "{sample} {heard:?}");
            assert!(s.injector.injected.is_empty());
            assert_eq!(s.state(), PillState::Idle);
        }
        // The same recording without the shortcut says what went wrong.
        let mut s = session(three_seconds(900), FakeStt::ok(""), true, vec![]);
        s.handle(Cmd::StartRecording);
        s.handle(Cmd::StopAndInsert);
        assert_eq!(s.ui.errors, vec![NO_WORDS.to_string()]);
    }

    #[test]
    fn a_capture_with_no_audio_at_all_says_the_microphone_gave_no_sound() {
        // The stream delivered nothing for a hold long enough to be meant.
        let mut s = session(Vec::new(), FakeStt::ok("ignored"), true, vec![]);
        s.recorder.open_ms = 2_000;
        s.handle(Cmd::StartRecording);
        s.handle(Cmd::StopAndInsert);
        assert_eq!(s.ui.errors, vec![NO_SOUND.to_string()]);
        assert_eq!(s.stt.transcribe_calls, 0);

        // A brush of the key with no audio says nothing, as before.
        let mut s = session(Vec::new(), FakeStt::ok("ignored"), true, vec![]);
        s.recorder.open_ms = ACCIDENT_MS - 1;
        s.handle(Cmd::StartRecording);
        s.handle(Cmd::StopAndInsert);
        assert!(s.ui.errors.is_empty());
    }

    #[test]
    fn a_short_dictation_with_words_is_still_inserted() {
        let mut s = session(vec![900; 4_000], FakeStt::ok("yes"), false, vec![]);
        s.handle(Cmd::StartRecording);
        s.handle(Cmd::StopAndInsert);
        assert_eq!(s.injector.injected, vec!["yes".to_string()]);
        assert!(s.ui.errors.is_empty());
    }

    #[test]
    fn nothing_recognised_sends_nothing_to_factory_either() {
        let (mut s, sent) = factory_session(FakeStt::ok(""), vec![], Ok("ok".into()));
        s.recorder.samples = three_seconds(900);
        s.handle_for(Cmd::StartRecording, Gesture::SendToFactory);
        s.handle(Cmd::StopAndInsert);
        assert!(sent.lock().unwrap().is_empty());
        assert_eq!(s.ui.errors, vec![NO_WORDS.to_string()]);
        assert!(s.ui.notices.is_empty());
    }

    #[test]
    fn words_heard_ahead_count_even_if_the_rest_is_empty() {
        // The look kept a sentence; what followed transcribes to nothing.
        let mut s = live_session(FakeStt::ok(""));
        s.handle(Cmd::StartRecording);
        s.tick();
        keep_talking(&mut s);
        s.handle(Cmd::StopAndInsert);
        assert_eq!(s.injector.injected, vec!["First one.".to_string()]);
        assert!(s.ui.errors.is_empty());
    }
}
