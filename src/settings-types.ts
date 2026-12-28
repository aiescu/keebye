// Shape mirrors `Settings` in src-tauri/src/settings.rs exactly. `set_settings`
// takes the whole object; `get_settings` returns it.

/** Must match `ACCEPTED_HOTKEYS` in src-tauri/src/settings.rs and the radio
 * `value`s in settings.html / onboarding.html. */
export type Hotkey =
  | "Fn"
  | "LeftCmd"
  | "RightCmd"
  | "LeftOption"
  | "RightOption"
  | "Custom";

export interface CustomHotkey {
  code: string;
  ctrl: boolean;
  alt: boolean;
  shift: boolean;
  meta: boolean;
}

/** Must match `ACCEPTED_FACTORY_MODIFIERS` in src-tauri/src/settings.rs. */
export type FactoryModifier = "Option" | "Control" | "Shift" | "RightOption" | "RightShift";

export interface Settings {
  hotkey: Hotkey;
  /** Optional in older settings; native serialization defaults to null. */
  custom_hotkey?: CustomHotkey | null;
  engine: string;
  /** (from → to) substitutions; serde encodes `Vec<(String,String)>` as pairs. */
  dictionary: [string, string][];
  /** Whole-dictation trigger → literal text, available on Free. */
  voice_snippets: [string, string][];
  enhancement_default: boolean;
  per_app_enhancement: Record<string, boolean>;
  restore_clipboard: boolean;
  onboarding_done: boolean;
  /** RMS gain normalization before STT (boosts quiet/whispered speech). */
  auto_gain: boolean;
  /** STT engine: `"native"` (Apple Speech — free, on-device, no download;
   * single system-locale language only), `"parakeet_int8"` (default, ~671 MB),
   * `"parakeet_int8_202612"` (optional December 2026 build, ~660 MB),
   * `"parakeet_fp32"` (~2.55 GB), `"cloud"`, `"canary"` (~1 GB) or
   * `"canary_202612"` (optional December 2026 build, ~1.05 GB). Both Canary
   * builds use one spoken language with optional translation to English.
   * A missing model requires the Download button. `native` never downloads. */
  stt_engine: string;
  /** Final polish stage: `"rule_based"` (default) or `"local_llm"` (on-device
   * Qwen3-1.7B via llama.cpp; opt-in, explicit ~1.28 GB model download). */
  polish_mode: string;
  /** Source language for the Canary engine (BCP-47, e.g. `"en"`, `"ro"`).
   * Ignored by Parakeet/Native. */
  stt_language: string;
  /** Translate speech to English before insertion — Canary only. */
  translate_to_english: boolean;
  /** Native menu history. Changed only by an explicit spoken language switch. */
  previous_canary_language?: { source: string; translate: boolean };
  /** Save each dictation's text to the local history DB (text only, 30-day
   * retention). Off = store nothing. */
  history_enabled: boolean;
  /** Encrypt the local history DB at rest (SQLCipher) with a key kept in the OS
   * keychain. Default on. Turning it off decrypts the DB; takes effect on
   * restart. */
  history_encrypted: boolean;
  /** Insertion method: `"paste"` (clipboard + Cmd/Ctrl-V) or `"type"`
   * (synthesized Unicode keystrokes — works in terminals/SSH, any layout). */
  insert_mode: string;
  /** Shape dictation for the focused terminal: commands and real paths at a
   * shell prompt, `@path` mentions inside a coding agent. Default on. */
  terminal_mode: boolean;
  /** The most a voice task may do without a second confirmation. */
  task_autonomy_cap: Autonomy;
  /** One-click tasks on the dashboard's Start tab. */
  easy_start_tasks: EasyTask[];
  /** Let local agents ask the user a question by voice. Default off. */
  agents_can_ask: boolean;
  /** `"hold"` (default) or `"tap"` (tap to start, tap to stop). */
  dictation_mode: "hold" | "tap";
  /** Show the words heard so far in the pill while recording. */
  live_preview: boolean;
  /** Correct names against the project and git branch. */
  recognition_hints: boolean;
  /** Enables the optional draft shortcut and reviewed local coding tasks. */
  factory_target: boolean;
  /** Desktop destinations receive a draft only. Older profiles open review. */
  factory_destination?: "tasks" | "chatgpt" | "claude";
  /** Modifier that selects Send to Factory. Default `"Option"`. */
  factory_modifier: FactoryModifier;
  /** Which local agent Keebye runs tasks on: `"auto"` (default: the one
   * named in the speech, else Claude Code, else Codex), `"claude"` or
   * `"codex"`. Optional: older settings files predate it. */
  task_agent?: TaskAgent;
  /** Release the microphone after five idle minutes so macOS stops showing
   * it in use. Default on. Optional: older settings files predate it. */
  mic_idle_release?: boolean;
  /** Say out loud when a task finishes or fails, and "Task in X needs you"
   * when it waits (never the question), with the system voice. Default on. Optional: older settings files predate it. */
  task_voice_alerts?: boolean;
  /** Which cards at the bottom of the screen say how the agents stand. Default
   * `"everything"`. Optional: older settings files predate it. */
  notices?: "everything" | "needs_me" | "off";
  /** A notice comes with the figure or the mark of its agent. Default on. Optional: older settings files predate it. */
  notice_figures?: boolean;
  /** A notice shows the agent's question itself. Default off. Optional: older settings files predate it. */
  notice_question?: boolean;
  /** A soft tone comes with a notice that needs you. Default off. Optional: older settings files predate it. */
  notice_sound?: boolean;
  /** Preselect a single follow-up review in new coding drafts, off by default. */
  task_review_by_default?: boolean;
  /** Preselect waiting for the reset at the usage limit in new coding drafts,
   * off by default. The card's switch saves its last choice here. */
  task_keep_going?: boolean;
  /** A dictation of only "send" presses Return (at a shell prompt it runs the
   * typed command); in Claude Code or Codex "approve", "deny" or "stop" press
   * the matching key. Default off.
   * Optional: older settings files predate it. */
  voice_commands?: boolean;
  /** Languages the user speaks, ISO 639-1 codes (onboarding). Default ["en"]. */
  languages?: string[];
  /** What the user said they will use Keebye for (onboarding): "write", "meetings", "transcribe", "agents", "terminal". */
  use_cases?: string[];
  /** Onboarding step to resume at after a restart (Accessibility restarts the app). 0 = not started; a step id string is kept by the onboarding page. */
  onboarding_step?: number;
}

export type TaskAgent = "auto" | "claude" | "codex";

export type Autonomy = "read" | "edit" | "edit_pr";

export interface EasyTask {
  label: string;
  task: string;
  project: string | null;
  autonomy: Autonomy;
}

export interface PermissionsStatus {
  microphone: boolean;
  accessibility: boolean;
}
