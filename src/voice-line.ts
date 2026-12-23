// The line in the title bar of Terminals: Keebye is running, one can talk now,
// and the words go there. It says "ready" only when a press of the key starts a
// dictation, and names a terminal only when the words arrive in it. Whatever is
// not known yet, or not known any more, is said to be so.

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { formatHotkey, physicalKey } from "./custom-hotkey";
import {
  CAPTIONS, CHECKING, clockText, HOME_REASONS, isCaption, loudness, modelProblem, NEAR_LIMIT_SECONDS, PIPELINE_LABEL, readPipeline, RECORDING_LIMIT_SECONDS,
  SECURE_INPUT_HINT, UNKNOWN, type Availability, type PipelinePayload, type PipelineSnapshot, type PipelineState, type SpeechModel,
} from "./dictation-words";
import { spokenKey } from "./factory-route";
import { hotkeyId, type HotkeyStatus } from "./hotkey-status";
import type { Settings } from "./settings-types";
import { describe, hover, make, symbol, write } from "./terminal-dom";
import { AGENTS } from "./terminal-state";

/** The terminal that has the keyboard. False if its program has ended, and null if there is none. */
export type Target = string | false | null;

export interface VoiceLine {
  /** The keyboard has moved to another terminal, or out of all of them. */
  refresh(): void;
  dispose(): void;
}

type Look = "wait" | "ready" | "listening" | "writing" | "blocked";
interface View {
  look: Look;
  text: string;
  /** The key to press, and what follows it. While a model is on its way, how far it is. */
  key?: string;
  rest?: string;
  /** Where the words go. Left out when there is little room. */
  to?: string;
  /** For the screen reader: the state, without what changes all the time. */
  say: string;
  hint: string;
}

/** What the app has said so far. A part that is missing is not known. */
interface Facts {
  availability?: Availability;
  model?: SpeechModel;
  hotkey?: HotkeyStatus;
  // Only what is needed here, never a copy of all settings.
  settings?: Pick<Settings, "hotkey" | "custom_hotkey" | "dictation_mode" | "translate_to_english">;
  pipeline?: PipelineSnapshot;
  /** Whether the next dictation answers the question of an agent. */
  question?: boolean;
}
type Fact = keyof Facts;

const RETRY_DELAYS = [250, 750];
const BARS = 7;
/** A small wave that stands still. It is a picture, not a level. */
const STILL = [.3, .52, .84, 1, .68, .44, .28];
const FLAT = .16;
/** Samples come ten times a second. After this long without one there is no sound to show. */
const SILENT_MS = 600;
/** Around a dictation the app is busy for a moment. That is not worth a word. */
const BUSY_MS = 500;
/** Between the press and the news of it. The words belong to the terminal of the press. */
const PRESS_MS = 500;
/** Without these events the line could go stale and still say "ready". */
const NEEDED = ["pill-state", "dictation-availability", "settings-changed", "hotkey-armed", "model-status", "auth-state-changed", "question-pending"];

const plain = (look: Look, text: string, hint: string, more: Partial<View> = {}): View => ({ look, text, say: text, hint, ...more });
const sentence = (text: string) => text.endsWith(".") ? text : text + ".";
const called = (terminal: string) => terminal === AGENTS.shell ? "the shell" : terminal;

/** The key that works now. After a refused change that is still the one before. */
const keyName = (settings: NonNullable<Facts["settings"]>, armed: string) => armed === hotkeyId(settings) ? formatHotkey(settings) : physicalKey(armed);

/** `terminal` has the keyboard now. `heard` is the one the words of this recording go to. */
function viewOf({ availability, model, hotkey, settings, pipeline, question }: Facts, lost: boolean, terminal: Target, heard: string | null): View {
  // The line has room for one sentence. A second one is in the name of the button and in its hover text.
  const blocked = (text: string) => plain("blocked", text.split(". ")[0], "Click to solve this in the main window", { say: text });
  const state = pipeline?.state ?? "idle";
  if (state === "recording") {
    const title = isCaption(pipeline!.destination) ? CAPTIONS[pipeline!.destination] : null;
    return { look: "listening", text: title?.title ?? "Listening", to: !title && heard ? "for " + called(heard) : undefined, say: title?.announcement ?? PIPELINE_LABEL.recording, hint: "Press Escape to cancel. Recording stops at five minutes." };
  }
  if (state === "transcribing" || state === "injecting") return plain("writing", "Writing your words…", "Keebye turns what you said into text");
  if (state === "dispatching") return plain("writing", PIPELINE_LABEL.dispatching, "Keebye turns what you said into a draft");
  if (state === "connecting") return plain("wait", PIPELINE_LABEL.connecting, "Speak as soon as this line lights up");
  if (lost) return blocked(UNKNOWN);
  if (!availability) return plain("wait", CHECKING, "Keebye finds out whether you can dictate");
  // Words for a terminal are typed by the app itself, which needs no permission to paste. An answer is not pasted at all.
  const able = availability.available || (availability.reason === "insertion" && (terminal !== null || !!question));
  if (!able && availability.reason === "secure_input") return plain("wait", HOME_REASONS.secure_input, SECURE_INPUT_HINT);
  if (!able && availability.reason !== "busy") return blocked(HOME_REASONS[availability.reason] ?? "Dictation unavailable");
  if (!model || !hotkey || !settings || !pipeline || question === undefined) return plain("wait", CHECKING, "Keebye finds out whether you can dictate");
  if (state !== "idle") return plain("wait", PIPELINE_LABEL[state], state === "updating" ? "Keebye does not listen while it installs an update" : "Speak as soon as this line lights up");
  if (!able) return plain("wait", HOME_REASONS.busy, "Keebye has to finish something else before you can dictate");
  if (model.status !== "ready") {
    const problem = modelProblem(model, settings.translate_to_english);
    if (model.status !== "downloading") return blocked(problem);
    return plain("wait", problem, "You can talk when the speech model is there", { rest: model.pct === undefined ? undefined : model.pct + "%" });
  }
  if (!hotkey.armed) return blocked(HOME_REASONS.shortcut);
  if (terminal === false && !question) return plain("wait", "This terminal has ended", "Start it again, or click another terminal to talk to that one");
  const key = keyName(settings, hotkey.armed), tap = settings.dictation_mode === "tap";
  const goes = question ? "Your words answer the question of an agent."
    : `Your words go ${terminal ? "into " + called(terminal) : "where the cursor is"}.`;
  return {
    look: "ready", text: tap ? "Tap" : "Hold", key, rest: question ? "to answer an agent" : "to talk", to: terminal && !question ? "to " + called(terminal) : undefined,
    say: "Ready to dictate", hint: `${tap ? `Tap ${key}, speak, then tap it again.` : `Hold ${key} while you speak.`} ${goes}`,
  };
}

/**
 * Fill `root` and keep it true. `target` says where the keyboard is.
 * `onFix` leads to where a problem can be solved.
 */
export function wireVoiceLine(root: HTMLElement, target: () => Target, onFix?: () => void): VoiceLine {
  const facts: Facts = {};
  const failed = new Set<Fact>(), turns: Partial<Record<Fact, number>> = {};
  const heardEvents = new Map<string, () => void>();
  const waiting = new Set<ReturnType<typeof setTimeout>>();
  const levels = Array<number>(BARS).fill(0);
  let gone = false, connected = false, connecting = false, frame = 0;
  let startedAt = 0, sampleAt = 0, askedForSample = false;
  let clock: ReturnType<typeof setTimeout> | undefined, busy: ReturnType<typeof setTimeout> | undefined, busyLong = false;
  let terminal: Target = null, movedAt = -Infinity, heard: string | null = null;

  const { capsule, text, key, rest, to, time, sizeKey, wave, status, fix } = build(root);
  const later = (run: () => void, ms: number) => {
    const timer = setTimeout(() => { waiting.delete(timer); run(); }, ms);
    waiting.add(timer);
    return timer;
  };
  const cancel = (timer?: ReturnType<typeof setTimeout>) => { clearTimeout(timer); waiting.delete(timer!); };
  const state = (): PipelineState => facts.pipeline?.state ?? "idle";

  // --- What the app says --------------------------------------------------------

  /** An event is newer than any answer that is still on its way. */
  function learn<K extends Fact>(fact: K, value: Facts[K]): void {
    turns[fact] = (turns[fact] ?? 0) + 1;
    failed.delete(fact);
    facts[fact] = value;
  }

  async function ask<K extends Fact>(fact: K, command: string, read: (answer: any) => Facts[K] | undefined, attempt = 0): Promise<void> {
    const turn = turns[fact] = (turns[fact] ?? 0) + 1;
    const late = () => gone || turn !== turns[fact];
    try {
      const value = read(await invoke(command));
      if (late()) return;
      if (value === undefined) throw new Error("Unrecognized answer to " + command);
      failed.delete(fact);
      if (fact === "pipeline") enter(value as PipelineSnapshot, false);
      else facts[fact] = value;
    } catch {
      if (late()) return;
      if (attempt < RETRY_DELAYS.length) later(() => { if (!late()) void ask(fact, command, read, attempt + 1); }, RETRY_DELAYS[attempt]);
      else failed.add(fact);
    }
    draw();
  }

  const readAvailability = (value: any): Availability | undefined => typeof value?.available === "boolean" ? value : undefined;
  const askAvailability = () => void ask("availability", "dictation_availability", readAvailability);
  const askModel = () => void ask("model", "effective_model_status", value => typeof value?.status === "string" ? value : undefined);
  const askHotkey = () => void ask("hotkey", "hotkey_status", readHotkey);
  const askPipeline = () => void ask("pipeline", "pipeline_snapshot", readPipeline);
  const askSettings = () => void ask("settings", "get_settings", (value: Settings) => value?.hotkey ? {
    hotkey: value.hotkey, custom_hotkey: value.custom_hotkey, dictation_mode: value.dictation_mode, translate_to_english: value.translate_to_english,
  } : undefined);
  const readHotkey = (value: any): HotkeyStatus | undefined => value?.requested ? value : undefined;
  const readQuestion = (value: any): boolean | undefined => typeof value === "boolean" ? value : undefined;
  const askQuestion = () => void ask("question", "question_pending", readQuestion);
  const askAll = () => { askAvailability(); askModel(); askHotkey(); askSettings(); askPipeline(); askQuestion(); };

  /** A new state of the dictation. An event tells it as it happens, an answer some time later. */
  function enter(next: PipelineSnapshot, now: boolean): void {
    const before = state();
    // While the microphone opens, the app itself answers only that something is loading.
    if (!now && next.state === "loading" && before === "connecting") return;
    const begins = next.state === "connecting" || (next.state === "recording" && before !== "connecting" && (now || before !== "recording"));
    if (begins) heard = now && performance.now() - movedAt > PRESS_MS && terminal || null;
    if (next.state === "recording") {
      const known = Number.isFinite(next.elapsedMs), fresh = now || before !== "recording";
      if (known || fresh) startedAt = performance.now() - (known ? Math.max(0, next.elapsedMs!) : 0);
      if (fresh) { levels.fill(0); sampleAt = performance.now(); }
    }
    askedForSample = false;
    facts.pipeline = next;
    tick();
  }

  const events: Record<string, (payload: any) => void> = {
    "pill-state": (payload: PipelinePayload) => {
      const next = readPipeline(payload);
      if (!next) return;
      learn("pipeline", facts.pipeline);
      enter(next, true);
    },
    "dictation-availability": payload => {
      const next = readAvailability(payload);
      if (!next) return;
      learn("availability", next);
      // Loading, an update and the end of a busy moment come with this event only. And when
      // a dictation could start, none is running, whatever was heard last.
      if (next.reason !== "busy" || state() === "idle" || state() === "loading" || state() === "updating") askPipeline();
    },
    "audio-level": (rms: number) => {
      if (state() !== "recording") {
        // Samples come only from a recording. The news of its start got lost.
        if (!askedForSample) askPipeline();
        askedForSample = true;
        return;
      }
      sampleAt = performance.now();
      levels.shift();
      levels.push(loudness(rms));
    },
    "hotkey-armed": payload => { const next = readHotkey(payload); if (next) learn("hotkey", next); },
    "question-pending": payload => { const next = readQuestion(payload); if (next !== undefined) learn("question", next); },
    "settings-changed": () => { askSettings(); askHotkey(); askModel(); },
    "auth-state-changed": () => { askModel(); askAvailability(); },
    "model-status": askModel,
    "model-download-done": askModel,
    "model-download-error": askModel,
    "model-progress": (payload?: { model?: string; pct?: number }) => {
      const { model } = facts;
      if (!payload?.model || payload.model === "local_llm" || (model?.model && payload.model !== model.model)) return;
      if (model?.status === "downloading" && Number.isInteger(payload.pct)) learn("model", { ...model, pct: payload.pct });
      else askModel();
    },
  };

  async function hear(name: string, attempt = 0): Promise<void> {
    if (gone || heardEvents.has(name)) return;
    try {
      const stop = await listen(name, ({ payload }) => { if (!gone) { events[name](payload); draw(); } });
      if (gone) stop(); else heardEvents.set(name, stop);
    } catch {
      if (gone || attempt >= RETRY_DELAYS.length) return;
      await new Promise<void>(done => later(done, RETRY_DELAYS[attempt]));
      await hear(name, attempt + 1);
    }
  }

  /** Listen before asking, so that nothing falls between them. */
  async function connect(): Promise<void> {
    if (connecting) return;
    connecting = true;
    await Promise.all(Object.keys(events).map(name => hear(name)));
    connecting = false;
    if (gone) return;
    connected = true;
    askAll();
  }
  const deaf = () => connected && NEEDED.some(name => !heardEvents.has(name));

  // --- The page --------------------------------------------------------------------

  /** One drawing a frame, however much has happened, and none out of sight. */
  function draw(): void {
    if (gone || frame || document.hidden) return;
    frame = requestAnimationFrame(() => { frame = 0; paint(); });
  }

  function paint(): void {
    // The bar can move the line without changing its size.
    place();
    const quiet = state() === "idle" || state() === "loading";
    if (quiet && facts.availability?.reason === "busy") {
      if (!busyLong && root.dataset.look && text.textContent !== CHECKING) {
        busy ??= later(() => { busyLong = true; draw(); }, BUSY_MS);
        return;
      }
    } else { cancel(busy); busy = undefined; busyLong = false; }

    const view = viewOf(facts, failed.size > 0 || deaf(), terminal, heard);
    if (root.dataset.look !== view.look) root.dataset.look = view.look;
    write(text, view.text);
    show(key, view.key);
    show(rest, view.rest);
    show(to, view.to);
    if (view.key) write(sizeKey, view.key);
    // The words themselves are left out where there is no room. The name of the line always has them.
    const label = [view.text, view.key && spokenKey(view.key), view.rest, view.to].filter(Boolean).join(" ");
    if (root.getAttribute("aria-label") !== label) root.setAttribute("aria-label", label);
    write(status, view.say);
    const listening = view.look === "listening";
    const seconds = Math.min(RECORDING_LIMIT_SECONDS, Math.floor((performance.now() - startedAt) / 1000)), near = listening && seconds >= NEAR_LIMIT_SECONDS;
    show(time, listening ? clockText(seconds) + (near ? " / " + clockText(RECORDING_LIMIT_SECONDS) : "") : undefined);
    if (time.hasAttribute("data-near") !== near) time.toggleAttribute("data-near", near);
    // All bars in one write.
    const heights = listening ? levels.map(level => FLAT + (1 - FLAT) * level) : view.look === "ready" || view.look === "writing" ? STILL : STILL.map(() => FLAT);
    const style = heights.map((height, i) => `--b${i}:${+height.toFixed(2)}`).join(";");
    if (wave.getAttribute("style") !== style) wave.setAttribute("style", style);

    const solvable = view.look === "blocked" && !!onFix, held = document.activeElement === fix;
    if (fix.hidden === solvable) fix.hidden = !solvable;
    // Pointing at it adds to what is written. Where the reason is not written, or not in full, it says that first.
    if (solvable) describe(fix, sentence(view.say) + " Go to the main window", text.offsetWidth && text.scrollWidth <= text.offsetWidth && view.say === view.text ? view.hint : `${sentence(view.say)} ${view.hint}.`);
    // Not to the page: a key press would go nowhere from there.
    else if (held) root.focus();
    hover(capsule, view.hint);
  }

  function show(node: HTMLElement, value: string | undefined): void {
    if (value !== undefined) write(node, value);
    if (node.hidden !== (value === undefined)) node.hidden = value === undefined;
  }

  /** In the middle of the window as long as there is room, and never on its neighbours. */
  function place(): void {
    const room = root.getBoundingClientRect(), width = capsule.offsetWidth;
    const x = Math.round(Math.max(0, Math.min(window.innerWidth / 2 - room.left - width / 2, room.width - width))) + "px";
    if (capsule.style.getPropertyValue("--x") !== x) capsule.style.setProperty("--x", x);
  }

  /** Once a second while something goes on: the clock, and a question to the app if it has gone silent. */
  function tick(): void {
    cancel(clock);
    clock = undefined;
    if (gone || document.hidden || state() === "idle") return;
    const recording = state() === "recording";
    clock = later(() => {
      const silent = performance.now() - sampleAt > SILENT_MS;
      if (recording && silent) levels.fill(0);
      if (!recording || silent) askPipeline();
      draw();
      tick();
    }, recording ? Math.ceil(1000 - (performance.now() - startedAt) % 1000) : 1000);
  }

  function refresh(): void {
    if (gone) return;
    const now = document.hasFocus() ? target() : null;
    if (now !== terminal) { terminal = now; movedAt = performance.now(); }
    // The words of a recording never follow the keyboard to another terminal.
    if (heard !== null && now !== heard) heard = null;
    draw();
  }

  const back = () => { refresh(); if (deaf()) void connect(); else if (connected) askAll(); };
  const seen = () => { tick(); if (!document.hidden) back(); };
  fix.addEventListener("click", () => onFix?.());
  window.addEventListener("focus", back);
  window.addEventListener("blur", refresh);
  document.addEventListener("visibilitychange", seen);
  const sized = typeof ResizeObserver === "function" ? new ResizeObserver(() => { place(); draw(); }) : null;
  sized?.observe(root);
  sized?.observe(capsule);
  refresh();
  paint();
  void connect();

  return {
    refresh,
    dispose() {
      gone = true;
      cancelAnimationFrame(frame);
      for (const timer of waiting) clearTimeout(timer);
      for (const stop of heardEvents.values()) stop();
      window.removeEventListener("focus", back);
      window.removeEventListener("blur", refresh);
      document.removeEventListener("visibilitychange", seen);
      sized?.disconnect();
    },
  };
}

/** The parts, once. The window can be moved by the line like by the rest of its bar. */
function build(root: HTMLElement) {
  const drag = <T extends HTMLElement>(node: T): T => { node.setAttribute("data-tauri-drag-region", ""); return node; };
  const capsule = drag(make("div", "voice-capsule")), words = make("span", "voice-words"), wave = make("span", "voice-wave");
  const text = make("span", "voice-text"), key = make("kbd", "voice-key"), rest = make("span", "voice-rest"), to = make("span", "voice-to"), time = make("span", "voice-time");
  words.append(text, key, rest, to, time);
  // Holds the room for the longest usual sentence, so that no state moves the ends.
  const size = make("span", "voice-size"), sizeKey = make("kbd", "voice-key");
  write(sizeKey, formatHotkey({ hotkey: "RightCmd" }));
  size.append(make("span", "voice-text", "Hold"), sizeKey, make("span", "voice-rest", "to talk"), make("span", "voice-to", "to " + AGENTS.claude));
  const middle = make("span", "voice-middle");
  middle.append(size, words);
  wave.append(...Array.from({ length: BARS }, () => make("i")));
  const mark = make("span", "voice-mark");
  for (const seen of [mark, middle, wave]) seen.setAttribute("aria-hidden", "true");
  const fix = make("button", "voice-fix");
  fix.type = "button";
  fix.hidden = true;
  fix.append(symbol("keyboard-arrow-right"));
  capsule.append(mark, middle, wave, fix);
  const status = make("p", "visually-hidden");
  status.setAttribute("role", "status");
  drag(root).tabIndex = -1;
  root.setAttribute("role", "group");
  root.replaceChildren(capsule, status);
  return { capsule, text, key, rest, to, time, sizeKey, wave, status, fix };
}
