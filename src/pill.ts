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
//   pill-state          : { state: PipelineState, destination?: Destination }
//                         or a bare PipelineState from an older app
//   audio-level         : number (f32, ~0.0..1.0)
//   model-status        : { model: string, status: "ready" | "downloading" | "error", pct?, message? }
//   model-progress      : { model: string, pct: number, bytes: number, total: number }
//   model-download-done : { model: string }
//   model-download-error: { model: string, message: string }
//   session-error       : { message: string }
//   inject-refused      : { reason: string }
//   inject-fallback     : { rest: boolean }  (the beginning has arrived, only the rest is there)
//   factory-sent        : { message: string }  ("Sent to Factory ✓ · …")
//   live-preview        : { text: string }  (last words heard; "" clears)
//   secure-input-active : { culprit: string | null }
//   ask-question        : recheck the waiting question in the pill only

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { appIcon } from "./app-icons";

type PipelineState =
  | "idle"
  | "loading"
  | "connecting"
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
  connecting: "Connecting microphone…",
  recording: "Listening.",
  transcribing: "Transcribing…",
  injecting: "Inserting…",
  dispatching: "Preparing your draft…",
};

// Only the session knows which gesture was accepted. Never infer a
// destination from the settings, an open question, or the user's words.
const CAPTIONS = {
  chatgpt: { title: "ChatGPT draft", announcement: "Listening for a ChatGPT draft." },
  claude: { title: "Claude draft", announcement: "Listening for a Claude draft." },
  task: { title: "Task for review", announcement: "Listening for a coding task to review." },
  answer: { title: "Reply to agent", announcement: "Recording your reply to the agent." },
  english: { title: "Translate to English", announcement: "Listening for translation into English." },
  factory: { title: "Factory draft", announcement: "Listening for a Factory draft." },
};
type Destination = keyof typeof CAPTIONS;
interface PipelineSnapshot { state: PipelineState; destination?: Destination; elapsedMs?: number }
type PipelinePayload = PipelineSnapshot | PipelineState;

function readPipeline(value: PipelinePayload): PipelineSnapshot | undefined {
  const next = typeof value === "string" ? { state: value } : value;
  if (typeof next?.state !== "string" ||
      (next.state !== "idle" && !Object.prototype.hasOwnProperty.call(PIPELINE_LABEL, next.state))) return;
  return next;
}

const caption = document.createElement("span");
caption.className = "recording-caption";
const elapsed = document.createTextNode("");

/** How long a transient message stays up before reverting to the live state. */
const MESSAGE_MS = 2600;
/** Reading time per character for longer messages, about 170 words a minute. */
const MESSAGE_MS_PER_CHAR = 60;
const LONGEST_MESSAGE_MS = 10_000;
/** Mirrors hotkey::MAX_UTTERANCE. The native hotkey still decides when to stop. */
const RECORDING_LIMIT_SECONDS = 300;

let pipeline: PipelineState = "idle";
let destination: Destination | undefined;
// Distinguish the initial status check from a failed model load.
let model: ModelStatus | undefined;
let modelName: string | undefined;
let progressGeneration = -1;
let modelAdvice: string | undefined;
let questionId: number | undefined;
let reviewingReply = false;
const REVIEW_REPLY = "Review your reply in Keebye. Dictation types at the cursor.";
let availability = { available: false, reason: "Checking dictation…" };
// Revocation can arrive before an in-flight recognizer finishes. Do not
// redisplay that recording if the user signs back in while it winds down.
let previewBlocked = false;
function blockPreview(): void {
  previewBlocked = true;
  preview.textContent = "";
}

function accessLost(value: typeof availability): boolean {
  return !value.available && ["signed_out", "permissions", "secure_input", "disabled", "shortcut"].includes(value.reason);
}

function applyAvailability(value: typeof availability): void {
  availability = value;
  if (accessLost(value)) blockPreview();
}

let recordedAt = 0;
let lastLevelAt: number | undefined;
let recordingTimer: number | undefined;
let nextClockAt = Infinity;
let pipelineGeneration = 0;
let liveDictation = false;
let availabilityGeneration = 0;
let modelGeneration = 0;
const RETRY_DELAYS = [250, 750];
let pipelineRetryTimer: number | undefined;
let pipelineQueryFailed = false;
const failedListeners = new Set<string>();
const reasons: Record<string, string> = {
  signed_out: "Sign in to dictate", disabled: "Dictation is paused", permissions: "Allow access in Account",
  insertion: "Check typing access in Account",
  secure_input: "Paused for secure input", shortcut: "Choose a shortcut in Settings", busy: "Dictation is busy",
};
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
    label.textContent = modelAdvice ?? "Speech model unavailable — open Settings to download or retry";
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

// A newly attached pill can start partway through a second. Recalculate
// the next boundary after every tick, including late WebKit callbacks.
function scheduleClock(): void {
  const withinSecond = Math.max(0, performance.now() - recordedAt) % 1000;
  recordingTimer = window.setTimeout(() => {
    if (pipeline !== "recording") return;
    updateClock();
    scheduleClock();
  }, Math.ceil(1000 - withinSecond));
}

function updateClock(): void {
  // Flatten a stale waveform if the device stopped producing samples.
  if (lastLevelAt !== undefined && performance.now() - lastLevelAt > 600) clearMeter();
  if (messageTimer !== undefined) return;
  const seconds = Math.min(RECORDING_LIMIT_SECONDS, Math.floor((performance.now() - recordedAt) / 1000));
  nextClockAt = recordedAt + (seconds + 1) * 1000;
  const nearLimit = seconds >= RECORDING_LIMIT_SECONDS - 30;
  pill.classList.toggle("near-limit", nearLimit);
  const limit = nearLimit ? ` / ${clockText(RECORDING_LIMIT_SECONDS)}` : "";
  const route = destination && CAPTIONS[destination];
  if (label.lastChild !== elapsed) label.replaceChildren(caption, elapsed);
  const title = route?.title ?? "Listening";
  if (caption.textContent !== title) {
    caption.textContent = title;
    if (destination === "chatgpt" || destination === "claude") caption.prepend(appIcon(destination));
  }
  elapsed.data = ` ${clockText(seconds)}${limit}`;
  const question = questionId !== undefined && !reviewingReply && destination !== "answer" ? "Agent question open. " : "";
  const warning = nearLimit ? " Recording stops at five minutes." : "";
  announce(question + (route?.announcement ?? PIPELINE_LABEL.recording) + warning + " Press Escape to cancel.");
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
    const resting = pill.dataset.rest === "downloading" ? "Downloading speech model." : label.textContent || "Ready to dictate";
    announce(questionId !== undefined && pipeline === "idle"
      ? reviewingReply ? REVIEW_REPLY : "An agent is waiting for a voice answer. Dismiss the question before dictating elsewhere."
      : resting);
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
  }, Math.min(LONGEST_MESSAGE_MS, Math.max(MESSAGE_MS, text.length * MESSAGE_MS_PER_CHAR)));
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

/** A new recording must always be visible, even just after a failed paste,
 * and so must the wait for its microphone. The idle event after an error, on
 * the other hand, keeps its explanation. */
function applyPipeline({ state, destination: target, elapsedMs = 0 }: PipelineSnapshot): void {
  if (state === "connecting" || (state === "recording" && pipeline !== "recording")) {
    window.clearTimeout(messageTimer);
    messageTimer = undefined;
  }
  if (state === "recording" && pipeline !== "recording") {
    previewBlocked = accessLost(availability);
    const offset = Number.isFinite(elapsedMs) ? Math.min(RECORDING_LIMIT_SECONDS * 1000, Math.max(0, elapsedMs)) : 0;
    recordedAt = performance.now() - offset;
    scheduleClock();
  } else if (state !== "recording" && pipeline === "recording") {
    window.clearTimeout(recordingTimer);
    recordingTimer = undefined;
    pill.classList.remove("near-limit");
    preview.textContent = "";
    clearMeter();
  }
  pipeline = state;
  destination = state === "recording" && typeof target === "string" &&
    Object.prototype.hasOwnProperty.call(CAPTIONS, target) ? target : undefined;
  pill.dataset.state = state;
  pipelineQueryFailed = false;
  refresh();
}

const pipelineListening = listenWithRecovery<PipelinePayload>("pill-state", (event) => {
  const next = readPipeline(event.payload);
  if (!next) return;
  ++pipelineGeneration;
  cancelPipelineRetry();
  liveDictation = next.state !== "idle" && next.state !== "loading" && next.state !== "updating";
  applyPipeline(next);
});

// The words heard so far, while recording only. Plain text: a transcript is
// never markup. Anything arriving outside a recording is dropped, so a late
// event cannot leave words on an idle pill.
void listenWithRecovery<{ text: string }>("live-preview", (event) => {
  preview.textContent = pipeline === "recording" && !previewBlocked ? event.payload.text : "";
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
    const snapshot = readPipeline(await invoke<PipelinePayload>("pipeline_snapshot"));
    // An active snapshot without a listener could strand the pill on
    // Listening forever. Recovery takes a fresh snapshot after it connects.
    if (generation !== pipelineGeneration || failedListeners.has("pill-state")) return;
    if (!snapshot) throw new Error("Unrecognized dictation state");
    applyPipeline(snapshot);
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
  // WebKit can delay a timer when the pill is not the active window. Catch
  // up on the next meter sample without scheduling another callback.
  if (lastLevelAt >= nextClockAt) updateClock();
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
    const status = await invoke<{ model?: string; status: ModelStatus; reason?: string; pct?: number }>("effective_model_status");
    if (generation !== modelGeneration) return;
    modelAdvice = status.model === "cloud"
      ? "Cloud unavailable. Choose an on-device engine in Settings → Speech."
      : status.reason === "damaged" ? "Repair your speech model in Settings → Speech."
      : status.reason === "configuration" ? "Check your model and language in Settings → Speech." : undefined;
    // A transfer can advance after the native snapshot was taken.
    if (modelName !== status.model || progressGeneration !== generation) downloadPct = status.pct;
    modelName = status.model;
    model = status.status;
    refresh();
  } catch { if (generation === modelGeneration) { modelName = undefined; modelAdvice = undefined; model = "error"; refresh(); } }
}

// Model availability still comes from native lifecycle snapshots. Progress
// already carries a model ID and percentage, even during parallel downloads.
function showProgress({ payload }: { payload: { model?: string; pct: number } }): void {
  if (payload?.model === "local_llm" || (payload?.model && modelName && payload.model !== modelName)) return;
  if (!payload?.model || !modelName || model !== "downloading" ||
      !Number.isInteger(payload.pct) || payload.pct < 0 || payload.pct > 100) {
    void queryModel();
    return;
  }
  progressGeneration = modelGeneration;
  if (downloadPct === payload.pct) return;
  downloadPct = payload.pct;
  if (pipeline === "idle" && availability.available) refresh();
}

const modelListening = Promise.all([
  "auth-state-changed", "settings-changed", "model-status",
  "model-progress", "model-download-done", "model-download-error",
].map((name) => listenWithRecovery(name, name === "model-progress" ? showProgress : queryModel, queryModel)));
const availabilityListening = listenWithRecovery<{ available: boolean; reason: string }>("dictation-availability", event => {
  ++availabilityGeneration; applyAvailability(event.payload); refresh();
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

void listenWithRecovery<{ rest: boolean }>("inject-fallback", (event) => {
  showMessage(`${event.payload.rest ? "The rest is" : "Text left"} on clipboard — paste manually`, "warn");
});

void listenWithRecovery<{ culprit: string | null }>("secure-input-active", (event) => {
  blockPreview();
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
    if (generation === availabilityGeneration) applyAvailability(value);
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

// The event is only an invalidation. The native command returns the ID and
// question together, only to the pill. An agent's text is never markup.
interface QuestionCard { id: number; question: string; review?: boolean }
const ask = document.getElementById("ask");
const askText = ask?.querySelector(".ask-text");
const askHint = ask?.querySelector(".ask-hint");
let askGeneration = 0;
let paintGeneration = 0;
let graceTimer: number | undefined;

function cardInView(): boolean {
  if (!ask || ask.hidden || document.hidden) return false;
  const rect = ask.getBoundingClientRect();
  return rect.height > 0 && rect.width > 0 && rect.top >= 0 && rect.bottom <= window.innerHeight;
}

function reportCard(): void {
  const id = questionId;
  const generation = ++paintGeneration;
  clearTimeout(graceTimer);
  if (!askHint || id === undefined) return;
  if (reviewingReply) {
    askHint.textContent = REVIEW_REPLY;
    return;
  }
  const hint = askHint;
  const current = () => generation === paintGeneration && questionId === id;
  hint.textContent = "Wait a moment before answering. Dismiss to dictate elsewhere.";
  if (!cardInView()) {
    void invoke("ask_visibility", { id, visible: false }).catch(() => {});
    return;
  }

  // The event and the native resize may arrive in either order. Wait for
  // a complete paint before starting the native minimum display time.
  requestAnimationFrame(() => requestAnimationFrame(async () => {
    if (!current() || !cardInView()) return;
    // Only the card takes clicks. Say where it is as parts of the window,
    // which hold at any display scale and system text size.
    const { left, top, right, bottom } = ask!.getBoundingClientRect();
    const card = [left / innerWidth, top / innerHeight, right / innerWidth, bottom / innerHeight];
    const grace = await invoke<number | null>("ask_visibility", { id, visible: true, card }).catch(() => null);
    if (!current()) return;
    if (typeof grace !== "number") {
      hint.textContent = "Voice answer unavailable. Dismiss this question.";
      return;
    }
    graceTimer = window.setTimeout(() => {
      if (current()) hint.textContent = "Your next dictation answers this agent. Dismiss to dictate elsewhere.";
    }, grace);
  }));
}

async function queryQuestion(): Promise<void> {
  const generation = ++askGeneration;
  if (!ask || !askText) return;
  try {
    const card = await invoke<QuestionCard | null>("ask_pending");
    if (generation !== askGeneration) return;
    const text = card && Number.isSafeInteger(card.id) && card.id > 0 && typeof card.question === "string"
      ? [...card.question].slice(0, 500).join("") : "";
    const id = text ? card!.id : undefined;
    const review = id !== undefined && card?.review === true;
    if (questionId === id && reviewingReply === review) return;
    questionId = id;
    reviewingReply = review;
    askText.textContent = text;
    ask.hidden = id === undefined;
    reportCard();
    refresh();
  } catch {
    // No readable snapshot means no new acknowledgment.
  }
}

// Register first, then recover anything already pending. Recheck after a
// retry too, without allowing an older read to replace a newer card.
void listenWithRecovery("ask-question", queryQuestion, queryQuestion).then(queryQuestion);
window.addEventListener("resize", reportCard);
document.addEventListener("visibilitychange", reportCard);
window.addEventListener("pagehide", () => {
  ++paintGeneration;
  if (questionId !== undefined) void invoke("ask_visibility", { id: questionId, visible: false }).catch(() => {});
});

ask?.querySelector(".ask-dismiss")?.addEventListener("click", async () => {
  const id = questionId;
  if (id === undefined) return;
  try {
    await invoke("ask_dismiss", { id });
    await queryQuestion();
  } catch {
    if (askHint && questionId === id) askHint.textContent = "Could not dismiss. Try again from the Keebye menu.";
  }
});
