// What Keebye says about dictation, in one place: for the pill, for Home and
// for the line in the title bar of Terminals. Only words and small sums, no
// calls to the app and no page, so that the pill stays small.

export type PipelineState =
  | "idle"
  | "loading"
  | "connecting"
  | "recording"
  | "transcribing"
  | "injecting"
  | "dispatching"
  | "updating";

export const PIPELINE_LABEL: Record<Exclude<PipelineState, "idle">, string> = {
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
export const CAPTIONS = {
  chatgpt: { title: "ChatGPT draft", announcement: "Listening for a ChatGPT draft." },
  claude: { title: "Claude draft", announcement: "Listening for a Claude draft." },
  task: { title: "Task for review", announcement: "Listening for a coding task to review." },
  answer: { title: "Reply to agent", announcement: "Recording your reply to the agent." },
  english: { title: "Translate to English", announcement: "Listening for translation into English." },
  factory: { title: "Factory draft", announcement: "Listening for a Factory draft." },
};
export type Destination = keyof typeof CAPTIONS;
export const isCaption = (value: unknown): value is Destination =>
  typeof value === "string" && Object.prototype.hasOwnProperty.call(CAPTIONS, value);

/** `pill-state` and `pipeline_snapshot`. An older app sends the bare state. */
export interface PipelineSnapshot { state: PipelineState; destination?: Destination; elapsedMs?: number }
export type PipelinePayload = PipelineSnapshot | PipelineState;

export function readPipeline(value: PipelinePayload): PipelineSnapshot | undefined {
  const next = typeof value === "string" ? { state: value } : value;
  if (typeof next?.state !== "string" ||
      (next.state !== "idle" && !Object.prototype.hasOwnProperty.call(PIPELINE_LABEL, next.state))) return;
  return next;
}

/** `dictation_availability` and its event. */
export interface Availability { available: boolean; reason: string }
export const CHECKING = "Checking dictation…";
export const UNKNOWN = "Could not check dictation status";

/** Why one cannot dictate, as Home says it beside the button that helps. */
export const HOME_REASONS: Record<string, string> = {
  signed_out: "Sign in to dictate", disabled: "Dictation is paused", permissions: "Allow access to start dictating",
  insertion: "Text insertion needs permission",
  secure_input: "Dictation paused for secure input", shortcut: "Dictation shortcut unavailable", busy: "Keebye is busy",
};
export const SECURE_INPUT_HINT = "An app is taking protected input, such as a password, so Keebye does not listen";
/** The same in the pill, which has no button and says where to go. */
export const PILL_REASONS: Record<string, string> = {
  signed_out: "Sign in to dictate", disabled: "Dictation is paused", permissions: "Allow access in Settings",
  insertion: "Check typing access in Settings",
  secure_input: "Paused for secure input", shortcut: "Choose a shortcut in Settings", busy: "Dictation is busy",
};

/** `effective_model_status`. `pct` is there while the model is downloading. */
export interface SpeechModel { model?: string; status: string; reason?: string; pct?: number }
/** Why the speech model cannot be used yet. */
export function modelProblem({ model, status, reason }: SpeechModel, translate = false): string {
  if (status === "downloading") return "Speech model is downloading";
  if (status === "error") {
    if (model === "cloud") return "Cloud unavailable. Choose an on-device engine.";
    if (reason === "damaged") return "Repair your speech model";
    if (translate) return "Translation unavailable";
    if (reason === "configuration") return "Check speech settings";
  }
  return "Set up your speech model";
}

/** Mirrors hotkey::MAX_UTTERANCE. The native hotkey still decides when to stop. */
export const RECORDING_LIMIT_SECONDS = 300;
/** From here on the clock shows the limit too. */
export const NEAR_LIMIT_SECONDS = RECORDING_LIMIT_SECONDS - 30;

export function clockText(seconds: number): string {
  return `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;
}

// The mic sends raw RMS before gain. Plot -60 to -14 dBFS so even a quiet
// voice at -43 dBFS is legible. Never infer activity from the clock.
export function loudness(rms: number): number {
  const db = Number.isFinite(rms) && rms > 0 ? 20 * Math.log10(rms) : -60;
  return Math.max(0, Math.min(1, (db + 60) / 46));
}
