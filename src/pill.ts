// Persistent pill widget controller. Unlike a hide-on-idle toast, this widget is
// ALWAYS visible (small, subtle, bottom-center — Wispr-Flow style) and reflects a
// clear state machine driven by the main-process events (see
// src-tauri/src/app_state.rs). It layers two independent states:
//
//   * pipeline — the live dictation state (idle/recording/transcribing/injecting)
//   * model    — the STT model lifecycle (ready/downloading/error)
//
// When the pipeline is active it wins; when idle, the widget shows the model
// resting state: a compact mic when ready, or download progress / a retry hint
// while the model is still setting up. Transient errors/refusals flash briefly,
// then revert to the persistent resting state (never to hidden). Pure DOM + CSS.
//
// Event contract mirrored from app_state.rs:
//   pill-state          : "idle" | "loading" | "recording" | "transcribing" | "injecting"
//                         | "dispatching" | "updating"
//   audio-level         : number (f32, ~0.0..1.0)
//   model-status        : { model: string, status: "ready" | "downloading" | "error", pct?, message? }
//   model-progress      : { model: string, pct: number, bytes: number, total: number }
//   model-download-done : { model: string }
//   model-download-error: { model: string, message: string }
//   session-error       : { message: string }
//   inject-refused      : { reason: string }
//   inject-fallback     : ()  (no payload)
//   factory-sent        : { message: string }  ("Sent to Factory ✓ · …")
//   live-preview        : { text: string }  (last words heard; "" clears)
//   secure-input-active : { culprit: string | null }
//   ask-question        : { question: string | null }  (an agent's question; null = ended)

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

type PipelineState =
  | "idle"
  | "loading"
  | "recording"
  | "transcribing"
  | "injecting"
  | "dispatching"
  | "updating";
type ModelStatus = "ready" | "downloading" | "error";

const pill = document.getElementById("pill") as HTMLElement;
const status = document.getElementById("pill-status") as HTMLElement;
const bars = Array.from(pill.querySelectorAll<HTMLElement>(".bars span"));
const label = pill.querySelector(".label") as HTMLElement;
const preview = pill.querySelector(".preview") as HTMLElement;

const PIPELINE_LABEL: Record<Exclude<PipelineState, "idle">, string> = {
  loading: "Preparing dictation…",
  updating: "Installing update…",
  recording: "Listening. Press Escape to cancel.",
  transcribing: "Transcribing…",
  injecting: "Inserting…",
  dispatching: "Sending to AI Factory…",
};

/** How long a transient message stays up before reverting to the live state. */
const MESSAGE_MS = 2600;
/** Mirrors hotkey::MAX_UTTERANCE. The native hotkey still decides when to stop. */
const RECORDING_LIMIT_SECONDS = 300;

let pipeline: PipelineState = "idle";
// Distinguish the initial status check from a failed model load.
let model: ModelStatus | undefined;
let cloudBlocked = false;
let availability = { available: false, reason: "Checking dictation…" };
let recordedAt = 0;
let lastLevelAt: number | undefined;
let recordingTimer: number | undefined;
let pipelineGeneration = 0;
let liveDictation = false;
let availabilityGeneration = 0;
let modelGeneration = 0;
const RETRY_DELAYS = [250, 750];
let pipelineRetryTimer: number | undefined;
let pipelineQueryFailed = false;
const failedListeners = new Set<string>();
const reasons: Record<string, string> = { signed_out: "Sign in to dictate", disabled: "Dictation is turned off", permissions: "Allow access in Settings", busy: "Dictation is busy" };
let downloadPct: number | undefined;
let messageTimer: number | undefined;

function announce(text: string): void {
  if (status.textContent !== text) status.textContent = text;
}

/** Render the model resting state (idle pipeline, no active message). */
function renderResting(): void {
  pill.dataset.mode = "status";
  delete pill.dataset.tone;
  if (!availability.available) {
    pill.dataset.rest = "error";
    label.textContent = reasons[availability.reason] ?? availability.reason;
  } else if (model === undefined) {
    pill.dataset.rest = "checking";
    label.textContent = "Checking speech model…";
  } else if (model === "downloading") {
    pill.dataset.rest = "downloading";
    label.textContent = `Downloading speech model…${downloadPct === undefined ? "" : ` ${downloadPct}%`}`;
  } else if (model === "error") {
    pill.dataset.rest = "error";
    label.textContent = cloudBlocked
      ? "Cloud unavailable. Choose an on-device engine in Settings → Speech."
      : "Speech model unavailable — open Settings to download or retry";
  } else {
    // Ready: compact, glanceable mic. No text — the glyph is the whole widget.
    pill.dataset.rest = "mic";
    label.textContent = "";
  }
}

/** Render an active pipeline state (recording/transcribing/injecting). */
function renderPipeline(state: Exclude<PipelineState, "idle">): void {
  pill.dataset.mode = "status";
  pill.dataset.rest = "active";
  delete pill.dataset.tone;
  if (state === "recording") updateClock();
  else label.textContent = PIPELINE_LABEL[state];
}

function clockText(seconds: number): string {
  return `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;
}

function updateClock(): void {
  // Flatten a stale waveform if the device stopped producing samples.
  if (lastLevelAt !== undefined && performance.now() - lastLevelAt > 600) clearMeter();
  if (messageTimer !== undefined) return;
  const seconds = Math.floor((performance.now() - recordedAt) / 1000);
  const nearLimit = seconds >= RECORDING_LIMIT_SECONDS - 30;
  pill.classList.toggle("near-limit", nearLimit);
  const limit = nearLimit ? ` / ${clockText(RECORDING_LIMIT_SECONDS)}` : "";
  label.textContent = `Listening ${clockText(seconds)}${limit}`;
  announce(nearLimit ? "Recording stops at five minutes. Press Escape to cancel." : PIPELINE_LABEL.recording);
}

/** Render the current persistent (non-message) state. */
function render(): void {
  if ((pipeline === "idle" || pipeline === "loading") && (failedListeners.size > 0 || pipelineQueryFailed)) {
    pill.dataset.mode = "status";
    pill.dataset.rest = "error";
    pill.dataset.tone = "error";
    label.textContent = "Live dictation status unavailable — reopen Keebye";
  } else if (pipeline === "idle") renderResting();
  else renderPipeline(pipeline);
  if (pipeline !== "recording") {
    announce(pill.dataset.rest === "downloading" ? "Downloading speech model." : label.textContent || "Ready to dictate");
  }
}

/** Show a brief message, then revert to whatever the persistent state is. */
function showMessage(text: string, tone: "error" | "warn" | "ok"): void {
  if (messageTimer !== undefined) clearTimeout(messageTimer);
  pill.dataset.mode = "message";
  pill.dataset.tone = tone;
  label.textContent = text;
  announce(text);
  messageTimer = window.setTimeout(() => {
    messageTimer = undefined;
    render();
  }, MESSAGE_MS);
}

/** Re-render the persistent state unless a transient message is showing. */
function refresh(): void {
  if (messageTimer === undefined) render();
}

// --- Pipeline events ------------------------------------------------------

// Resolve after the first registration attempt, even on failure, so snapshots
// remain usable. Losing the meter or preview must not hide a live recording.
async function listenWithRecovery<T>(
  name: string,
  handler: (event: { payload: T }) => void,
  onRecovered?: () => void,
  attempt = 0,
): Promise<void> {
  const critical = name === "pill-state" || name === "dictation-availability";
  try {
    await listen<T>(name, handler);
  } catch {
    if (critical) {
      failedListeners.add(name);
      refresh();
    }
    if (attempt < RETRY_DELAYS.length) {
      window.setTimeout(() => void listenWithRecovery(name, handler, onRecovered, attempt + 1), RETRY_DELAYS[attempt]);
    }
    return;
  }
  if (critical) {
    failedListeners.delete(name);
    if (attempt > 0) {
      void queryAvailability();
      void queryPipeline();
    }
    refresh();
  }
  if (attempt > 0) onRecovered?.();
}

function cancelPipelineRetry(): void {
  if (pipelineRetryTimer !== undefined) clearTimeout(pipelineRetryTimer);
  pipelineRetryTimer = undefined;
}

/** A new recording must always be visible, even just after a failed paste.
 * The idle event after an error, on the other hand, keeps its explanation. */
function applyPipeline(state: PipelineState): void {
  if (state === "recording" && pipeline !== "recording") {
    window.clearTimeout(messageTimer);
    messageTimer = undefined;
    recordedAt = performance.now();
    recordingTimer = window.setInterval(updateClock, 1000);
  } else if (state !== "recording" && pipeline === "recording") {
    window.clearInterval(recordingTimer);
    recordingTimer = undefined;
    preview.textContent = "";
    clearMeter();
  }
  pipeline = state;
  pill.dataset.state = state;
  pipelineQueryFailed = false;
  refresh();
}

const pipelineListening = listenWithRecovery<PipelineState>("pill-state", (event) => {
  ++pipelineGeneration;
  cancelPipelineRetry();
  liveDictation = event.payload !== "idle" && event.payload !== "loading" && event.payload !== "updating";
  applyPipeline(event.payload);
});

// The words heard so far, while recording only. Plain text: a transcript is
// never markup. Anything arriving outside a recording is dropped, so a late
// event cannot leave words on an idle pill.
void listenWithRecovery<{ text: string }>("live-preview", (event) => {
  preview.textContent = pipeline === "recording" ? event.payload.text : "";
});

// Initialization, updates and the final release of a busy slot may send only
// availability events. Resync snapshot-only states on those notifications,
// while a live dictation's own events always win.
async function queryPipeline(attempt = 0): Promise<void> {
  const generation = ++pipelineGeneration;
  cancelPipelineRetry();
  if (liveDictation) return;
  try {
    // Register the event listener before querying so no live transition is lost.
    await pipelineListening;
    if (generation !== pipelineGeneration) return;
    const snapshot = await invoke<{ state: PipelineState }>("pipeline_snapshot");
    // An active snapshot without a listener could strand the pill on
    // Listening forever. Recovery takes a fresh snapshot after it connects.
    if (generation !== pipelineGeneration || failedListeners.has("pill-state")) return;
    applyPipeline(snapshot.state);
  } catch {
    if (generation !== pipelineGeneration) return;
    if (attempt < RETRY_DELAYS.length) {
      pipelineRetryTimer = window.setTimeout(() => {
        pipelineRetryTimer = undefined;
        if (generation === pipelineGeneration && !liveDictation) {
          void queryPipeline(attempt + 1);
        }
      }, RETRY_DELAYS[attempt]);
    } else {
      pipelineQueryFailed = true;
      refresh();
    }
  }
}

function clearMeter(): void {
  lastLevelAt = undefined;
  for (const bar of bars) bar.style.removeProperty("transform");
}

// Each bar represents one input sample (~100 ms), newest on the right.
// The mic sends raw RMS before gain. Plot -60 to -14 dBFS so even a quiet
// voice at -43 dBFS is legible. Never infer activity from the clock.
void listenWithRecovery<number>("audio-level", ({ payload }) => {
  if (pipeline !== "recording") return;
  lastLevelAt = performance.now();
  const db = Number.isFinite(payload) && payload > 0 ? 20 * Math.log10(payload) : -60;
  const level = Math.max(0, Math.min(1, (db + 60) / 46));
  for (let i = 0; i < bars.length - 1; i++) {
    bars[i].style.transform = bars[i + 1].style.transform;
  }
  bars[bars.length - 1].style.transform = `scaleY(${(0.16 + 0.84 * level).toFixed(2)})`;
});

// --- Model lifecycle events ----------------------------------------------

async function queryModel(): Promise<void> {
  const generation = ++modelGeneration;
  try {
    const status = await invoke<{ model?: string; status: ModelStatus; pct?: number }>("effective_model_status");
    if (generation !== modelGeneration) return;
    cloudBlocked = status.model === "cloud" && status.status === "error";
    model = status.status; downloadPct = status.pct; refresh();
  } catch { if (generation === modelGeneration) { cloudBlocked = false; model = "error"; refresh(); } }
}
const modelListening = Promise.all([
  "auth-state-changed", "settings-changed", "model-status",
  "model-progress", "model-download-done", "model-download-error",
].map((name) => listenWithRecovery(name, queryModel, queryModel)));
const availabilityListening = listenWithRecovery<{ available: boolean; reason: string }>("dictation-availability", event => {
  ++availabilityGeneration; availability = event.payload; refresh();
  void queryPipeline();
});

// --- Transient messages ---------------------------------------------------

void listenWithRecovery<{ message: string }>("session-error", (event) => {
  showMessage(event.payload.message, "error");
});

void listenWithRecovery<{ reason: string }>("inject-refused", (event) => {
  showMessage(`Couldn't insert: ${event.payload.reason}`, "warn");
});

void listenWithRecovery<{ message: string }>("factory-sent", (event) => {
  showMessage(event.payload.message, "ok");
});

void listenWithRecovery("inject-fallback", () => {
  showMessage("Text left on clipboard — paste manually", "warn");
});

void listenWithRecovery<{ culprit: string | null }>("secure-input-active", (event) => {
  const who = event.payload.culprit ? ` (${event.payload.culprit})` : "";
  showMessage(`Dictation paused: secure input on${who}`, "warn");
});

// --- Boot -----------------------------------------------------------------

// Recover the initial model state via a command: events emitted at launch (the
// `model-status` from `ensure_model`) can fire before this webview registered
// its listeners, and Tauri does not buffer them. Then reveal the always-on pill.
async function queryAvailability(): Promise<void> {
  const generation = ++availabilityGeneration;
  await availabilityListening;
  try {
    const value = await invoke<typeof availability>("dictation_availability");
    if (generation === availabilityGeneration) availability = value;
  } catch {
    if (generation === availabilityGeneration) availability = { available: false, reason: "Could not check dictation status" };
  }
  refresh();
}

async function boot(): Promise<void> {
  // Show status even if registration or an initial command is unavailable.
  refresh(); pill.classList.add("visible");
  // Initialization may finish with only an availability event. Attach both
  // listeners before taking the boot snapshot; failed attempts resolve too.
  await Promise.all([pipelineListening, availabilityListening]);
  await Promise.all([
    // Let pipeline and permissions proceed while model listeners attach.
    modelListening.then(queryModel),
    queryAvailability(),
    queryPipeline(),
  ]);
  refresh(); pill.classList.add("visible");
}
void boot();

// --- Agent question (ask_user_by_voice) -----------------------------------

// A local agent may put one question to the user (src-tauri/src/ask.rs); the
// next plain dictation answers it. The card is its own element with its own
// event, independent of the pill's state machine above. The question is
// untrusted text from the agent: it is only ever set with `textContent`.
const ask = document.getElementById("ask");
const askText = ask?.querySelector(".ask-text");
let askGeneration = 0;

function showQuestion(question: unknown): void {
  if (!ask || !askText) return;
  const text = typeof question === "string" ? question.slice(0, 500) : "";
  askText.textContent = text;
  ask.hidden = text === "";
}

// Subscribe before checking for a waiting question, or one arriving while
// registration is in progress could silently redirect the next dictation.
void listenWithRecovery<{ question: string | null }>("ask-question", (event) => {
  ++askGeneration;
  showQuestion(event.payload?.question);
}, queryQuestion).then(queryQuestion);

ask?.querySelector(".ask-dismiss")?.addEventListener("click", () => {
  void (async () => {
    try {
      await invoke("ask_dismiss");
    } catch {
      // The question stays; the next `ask-question` event is the truth.
    }
  })();
});

async function queryQuestion(): Promise<void> {
  const generation = ++askGeneration;
  try {
    const question = await invoke<string | null>("ask_pending");
    if (generation === askGeneration) showQuestion(question);
  } catch {
    // No snapshot; events still arrive.
  }
}
