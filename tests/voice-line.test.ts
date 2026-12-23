// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { Availability, PipelinePayload, SpeechModel } from "../src/dictation-words";

const bridge = vi.hoisted(() => ({ invoke: undefined as any, listen: undefined as any }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: (command: string) => bridge.invoke(command) }));
vi.mock("@tauri-apps/api/event", () => ({ listen: (name: string, run: unknown) => bridge.listen(name, run) }));

type Answers = {
  dictation_availability: Availability; effective_model_status: SpeechModel; pipeline_snapshot: PipelinePayload;
  hotkey_status: { requested: string; armed: string | null };
  get_settings: { hotkey: string; custom_hotkey?: unknown; dictation_mode: string; translate_to_english: boolean };
  question_pending: boolean;
};
const READY: Availability = { available: true, reason: "ready" };
const no = (reason: string): Availability => ({ available: false, reason });

/** The app's side. An answer can be held back, refused, or changed. */
let app: Answers;
let refused: Set<string>;
let held: Map<string, Array<() => void>>;
let asked: string[];
let handlers: Map<string, (event: { payload: unknown }) => void>;
let unheard: Set<string>;
let left: string[];
let name: string | false | null;
let inFront: boolean;
let line: { refresh(): void; dispose(): void };
let fixed: ReturnType<typeof vi.fn>;

const root = () => document.getElementById("voice-line")!;
const part = <T extends HTMLElement = HTMLElement>(selector: string) => root().querySelector<T>(selector)!;
const look = () => root().dataset.look;
const words = () => [...part(".voice-words").children].filter(node => !(node as HTMLElement).hidden && !node.classList.contains("voice-time")).map(node => node.textContent!.trim()).join(" ");
const time = () => part(".voice-time").hidden ? "" : part(".voice-time").textContent;
const said = () => part("[role=status]").textContent;
const hovers = () => part(".voice-capsule").dataset.hover;
const fix = () => part<HTMLButtonElement>(".voice-fix");
const wave = () => part(".voice-wave").getAttribute("style") ?? "";
const bars = () => [...wave().matchAll(/--b\d: ?([\d.]+)/g)].map(([, height]) => Number(height));
const settle = async (ms = 20) => { await vi.advanceTimersByTimeAsync(ms); await vi.advanceTimersByTimeAsync(20); };
const send = (event: string, payload: unknown = undefined) => handlers.get(event)?.({ payload });
const focus = (to: string | false | null) => { name = null; line.refresh(); name = to; line.refresh(); };
const custom = (code: string, more = {}) => ({ code, ctrl: false, alt: false, shift: false, meta: false, ...more });
const count = (command: string) => asked.filter(each => each === command).length;

/** What the app sends when a dictation starts and ends, in its order. */
const record = (more = {}) => { const began = Date.now(); app.pipeline_snapshot = { state: "recording", ...more, get elapsedMs() { return Date.now() - began; } }; app.dictation_availability = no("busy"); send("pill-state", app.pipeline_snapshot); send("dictation-availability", no("busy")); };
const phase = (state: string) => { app.pipeline_snapshot = { state } as PipelinePayload; send("pill-state", { state }); send("dictation-availability", no("busy")); };
const rest = () => { phase("idle"); app.dictation_availability = READY; send("dictation-availability", READY); };

async function start(onFix: (() => void) | undefined = fixed) {
  const { wireVoiceLine } = await import("../src/voice-line");
  line = wireVoiceLine(root(), () => name, onFix);
  await settle();
}

beforeEach(() => {
  vi.useFakeTimers();
  vi.stubGlobal("navigator", { userAgent: "Macintosh; Intel Mac OS X" });
  app = {
    dictation_availability: READY, effective_model_status: { model: "parakeet_int8", status: "ready" }, pipeline_snapshot: { state: "idle" },
    hotkey_status: { requested: "RightCmd", armed: "RightCmd" },
    get_settings: { hotkey: "RightCmd", custom_hotkey: null, dictation_mode: "hold", translate_to_english: false },
    question_pending: false,
  };
  refused = new Set(); held = new Map(); asked = []; handlers = new Map(); unheard = new Set(); left = [];
  name = null; inFront = true; fixed = vi.fn();
  bridge.invoke = (command: keyof Answers) => {
    asked.push(command);
    const answer = structuredClone(app[command]), fails = refused.has(command);
    return new Promise((done, fail) => {
      const reply = () => fails || answer === undefined ? fail("no answer") : done(answer);
      if (held.has(command)) held.get(command)!.push(reply); else reply();
    });
  };
  bridge.listen = async (event: string, run: (event: { payload: unknown }) => void) => {
    if (unheard.has(event)) throw "no events";
    handlers.set(event, run);
    return () => { left.push(event); handlers.delete(event); };
  };
  document.body.innerHTML = '<button id="before">Before</button><div id="voice-line" class="voice-line"></div>';
  vi.spyOn(document, "hasFocus").mockImplementation(() => inFront);
  vi.spyOn(document, "hidden", "get").mockReturnValue(false);
});
afterEach(() => { line?.dispose(); vi.restoreAllMocks(); vi.unstubAllGlobals(); vi.useRealTimers(); });

// --- Ready ---------------------------------------------------------------------

test("at rest it says which key to hold, and stands still", async () => {
  await start();
  expect(look()).toBe("ready");
  expect(words()).toBe("Hold Right ⌘ to talk");
  expect(part(".voice-words .voice-key").textContent).toBe("Right ⌘");
  expect(time()).toBe("");
  expect(said()).toBe("Ready to dictate");
  expect(fix().hidden).toBe(true);
  const still = wave();
  send("audio-level", 0.2);
  await settle(300);
  expect(wave()).toBe(still);
});

test("with tap to talk it says tap", async () => {
  app.get_settings.dictation_mode = "tap";
  await start();
  expect(words()).toBe("Tap Right ⌘ to talk");
  expect(hovers()).toBe("Tap Right ⌘, speak, then tap it again. Your words go where the cursor is.");
});

test.each([
  ["Claude Code", "Hold Right ⌘ to talk to Claude Code", "Claude Code"],
  ["Codex", "Hold Right ⌘ to talk to Codex", "Codex"],
  ["Shell", "Hold Right ⌘ to talk to the shell", "the shell"],
])("with the keyboard in %s it says that the words go there", async (terminal, sentence, called) => {
  name = terminal;
  await start();
  expect(words()).toBe(sentence);
  expect(hovers()).toBe(`Hold Right ⌘ while you speak. Your words go into ${called}.`);
});

test("it follows the keyboard from terminal to terminal, without a word from the screen reader", async () => {
  await start();
  const changes = vi.fn();
  const watcher = new MutationObserver(changes);
  watcher.observe(part("[role=status]"), { childList: true, characterData: true, subtree: true });
  for (const [to, sentence] of [["Codex", "Hold Right ⌘ to talk to Codex"], ["Claude Code", "Hold Right ⌘ to talk to Claude Code"], [null, "Hold Right ⌘ to talk"]] as const) {
    focus(to);
    await settle();
    expect(words()).toBe(sentence);
  }
  expect(changes).not.toHaveBeenCalled();
  watcher.disconnect();
});

test("behind another app's window it names no terminal, because the words go to that app", async () => {
  name = "Claude Code";
  await start();
  inFront = false;
  window.dispatchEvent(new Event("blur"));
  await settle();
  expect(words()).toBe("Hold Right ⌘ to talk");
  inFront = true;
  window.dispatchEvent(new Event("focus"));
  await settle();
  expect(words()).toBe("Hold Right ⌘ to talk to Claude Code");
});

test("while an agent waits for an answer, the line says that the words go there and not into the terminal", async () => {
  name = "Claude Code";
  app.question_pending = true;
  await start();
  expect(words()).toBe("Hold Right ⌘ to answer an agent");
  expect(hovers()).toBe("Hold Right ⌘ while you speak. Your words answer the question of an agent.");
  send("question-pending", false);
  await settle();
  expect(words()).toBe("Hold Right ⌘ to talk to Claude Code");
  send("question-pending", true);
  await settle();
  expect(words()).toBe("Hold Right ⌘ to answer an agent");
  // Once it listens, the app has said that this one is no answer.
  await settle(1000);
  record();
  await settle();
  expect(words()).toBe("Listening for Claude Code");
});

test("with the keyboard in a terminal that has ended it does not promise a place for the words", async () => {
  name = false;
  // Not what is in the way here.
  app.dictation_availability = no("insertion");
  await start();
  expect([look(), words(), said()]).toEqual(["wait", "This terminal has ended", "This terminal has ended"]);
  expect(hovers()).toBe("Start it again, or click another terminal to talk to that one");
  expect(fix().hidden).toBe(true);
  // The question of an agent is somewhere else.
  send("question-pending", true);
  await settle();
  expect(words()).toBe("Hold Right ⌘ to answer an agent");
  send("question-pending", false);
  // It ends while one speaks. Those words do not go to the next one either.
  focus("Codex");
  await settle(1000);
  record();
  await settle();
  expect(words()).toBe("Listening for Codex");
  focus(false);
  await settle();
  expect(words()).toBe("Listening");
  rest();
  await settle();
  expect(words()).toBe("This terminal has ended");
});

test("a key of one's own has the name Settings gives it, also on Windows", async () => {
  app.get_settings.hotkey = "Custom";
  app.get_settings.custom_hotkey = custom("Space", { ctrl: true, alt: true });
  app.hotkey_status = { requested: "Custom:Ctrl+Alt+Space", armed: "Custom:Ctrl+Alt+Space" };
  await start();
  expect(part(".voice-words .voice-key").textContent).toBe("⌃ + ⌥ + Space");
  line.dispose();
  vi.stubGlobal("navigator", { userAgent: "Windows NT 10.0" });
  app.get_settings.hotkey = "Fn";
  app.hotkey_status = { requested: "Fn", armed: "Fn" };
  await start();
  expect(words()).toBe("Hold Right Ctrl to talk");
});

test("a refused new shortcut leaves the old one working, and that one is named", async () => {
  app.get_settings.hotkey = "Fn";
  app.hotkey_status = { requested: "Fn", armed: "LeftOption" };
  await start();
  expect(words()).toBe("Hold Left ⌥ to talk");
  send("hotkey-armed", { requested: "Fn", armed: "Fn" });
  await settle();
  expect(words()).toBe("Hold Fn to talk");
  send("hotkey-armed", { requested: "Fn", armed: null });
  await settle();
  expect([look(), words()]).toEqual(["blocked", "Dictation shortcut unavailable"]);
});

test("a change in Settings shows at once", async () => {
  await start();
  app.get_settings = { ...app.get_settings, hotkey: "Fn", dictation_mode: "tap" };
  app.hotkey_status = { requested: "Fn", armed: "Fn" };
  send("settings-changed");
  await settle();
  expect(words()).toBe("Tap Fn to talk");
});

// --- Not possible ----------------------------------------------------------------

test.each([
  ["signed_out", "Sign in to dictate"], ["disabled", "Dictation is paused"], ["permissions", "Allow access to start dictating"],
  ["insertion", "Text insertion needs permission"], ["shortcut", "Dictation shortcut unavailable"], ["something_new", "Dictation unavailable"],
])("%s: it says why, as Home does, and a click goes there", async (reason, sentence) => {
  app.dictation_availability = no(reason);
  await start();
  expect([look(), words(), said()]).toEqual(["blocked", sentence, sentence]);
  expect(fix().hidden).toBe(false);
  expect(fix().getAttribute("aria-label")).toBe(`${sentence}. Go to the main window`);
  // Nothing has a size here, as in a window with room for the wave only: pointing at it says why.
  expect(fix().dataset.hover).toBe(`${sentence}. Click to solve this in the main window.`);
  fix().click();
  expect(fixed).toHaveBeenCalledTimes(1);
});

test("a password field elsewhere pauses it, and there is nothing to click", async () => {
  await start();
  send("dictation-availability", no("secure_input"));
  await settle();
  expect([look(), words()]).toEqual(["wait", "Dictation paused for secure input"]);
  expect(fix().hidden).toBe(true);
  expect(hovers()).toContain("such as a password");
  send("dictation-availability", READY);
  await settle();
  expect(look()).toBe("ready");
});

test("words for a terminal need no permission to paste, so there it stays ready", async () => {
  app.dictation_availability = no("insertion");
  name = "Codex";
  await start();
  expect([look(), words()]).toEqual(["ready", "Hold Right ⌘ to talk to Codex"]);
  focus(null);
  await settle();
  expect([look(), words()]).toEqual(["blocked", "Text insertion needs permission"]);
});

test("an answer for an agent needs no permission to paste either", async () => {
  app.dictation_availability = no("insertion");
  app.question_pending = true;
  await start();
  expect([look(), words()]).toEqual(["ready", "Hold Right ⌘ to answer an agent"]);
  send("question-pending", false);
  await settle();
  expect([look(), words()]).toEqual(["blocked", "Text insertion needs permission"]);
});

test.each<[SpeechModel, boolean, string]>([
  [{ model: "parakeet_int8", status: "error", reason: "missing" }, false, "Set up your speech model"],
  [{ model: "parakeet_int8", status: "error", reason: "damaged" }, false, "Repair your speech model"],
  [{ model: "canary", status: "error", reason: "configuration" }, false, "Check speech settings"],
  [{ model: "canary", status: "error", reason: "configuration" }, true, "Translation unavailable"],
  [{ model: "cloud", status: "error" }, false, "Cloud unavailable. Choose an on-device engine."],
])("without a speech model that works it is not ready: %j", async (model, translate, sentence) => {
  app.effective_model_status = model;
  app.get_settings.translate_to_english = translate;
  await start();
  // The line has room for one sentence. All of it is said and can be read by pointing at it.
  expect([look(), words(), said()]).toEqual(["blocked", sentence.split(". ")[0], sentence]);
  expect(fix().getAttribute("aria-label")).toContain(sentence);
  expect(fix().dataset.hover).toContain(sentence);
});

test("a model on its way shows how far it is, and is ready when it is there", async () => {
  app.effective_model_status = { model: "parakeet_int8", status: "downloading", pct: 12 };
  await start();
  expect([look(), words(), said()]).toEqual(["wait", "Speech model is downloading 12%", "Speech model is downloading"]);
  const questions = count("effective_model_status");
  send("model-progress", { model: "parakeet_int8", pct: 13 });
  send("model-progress", { model: "local_llm", pct: 80 });
  send("model-progress", { model: "canary", pct: 70 });
  await settle();
  expect(words()).toBe("Speech model is downloading 13%");
  expect(count("effective_model_status")).toBe(questions);
  app.effective_model_status = { model: "parakeet_int8", status: "ready" };
  send("model-download-done", { model: "parakeet_int8" });
  await settle();
  expect(look()).toBe("ready");
});

test("pointing at a reason that is there to read does not repeat it", async () => {
  app.dictation_availability = no("signed_out");
  const wide = vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockReturnValue(100);
  await start();
  expect(fix().dataset.hover).toBe("Click to solve this in the main window");
  // Its end is cut off.
  vi.spyOn(Element.prototype, "scrollWidth", "get").mockReturnValue(120);
  line.refresh();
  await settle();
  expect(fix().dataset.hover).toBe("Sign in to dictate. Click to solve this in the main window.");
  wide.mockRestore();
});

test("the line stays in the middle of the window when the bar moves it", async () => {
  let left = 300;
  vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockReturnValue(240);
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(() => ({ left, width: 340 }) as DOMRect);
  const from = () => left + parseInt(document.querySelector<HTMLElement>(".voice-capsule")!.style.getPropertyValue("--x"));
  await start();
  expect(from()).toBe(window.innerWidth / 2 - 120);
  left = 330;
  line.refresh();
  await settle();
  expect(from()).toBe(window.innerWidth / 2 - 120);
});

test("without a way back there is no button", async () => {
  app.dictation_availability = no("signed_out");
  const { wireVoiceLine } = await import("../src/voice-line");
  line = wireVoiceLine(root(), () => null);
  await settle();
  expect(words()).toBe("Sign in to dictate");
  expect(fix().hidden).toBe(true);
});

test("the keyboard is not lost when the problem goes away under it", async () => {
  app.dictation_availability = no("disabled");
  await start();
  fix().focus();
  send("dictation-availability", READY);
  await settle();
  expect(fix().hidden).toBe(true);
  expect(document.activeElement).toBe(root());
});

// --- A dictation -------------------------------------------------------------------

test("a dictation into a terminal, from the press to the next one", async () => {
  name = "Claude Code";
  await start();
  await settle(1000);
  phase("connecting");
  await settle();
  expect([look(), words()]).toEqual(["wait", "Connecting microphone…"]);
  record();
  await settle();
  expect([look(), words(), time(), said()]).toEqual(["listening", "Listening for Claude Code", "0:00", "Listening."]);
  for (let i = 0; i < 70; i++) { send("audio-level", 0.05); await vi.advanceTimersByTimeAsync(100); }
  expect(time()).toBe("0:07");
  expect(said()).toBe("Listening.");
  phase("transcribing");
  await settle();
  expect([look(), words(), time(), said()]).toEqual(["writing", "Writing your words…", "", "Writing your words…"]);
  phase("injecting");
  await settle();
  expect(words()).toBe("Writing your words…");
  rest();
  await settle();
  expect([look(), words()]).toEqual(["ready", "Hold Right ⌘ to talk to Claude Code"]);
});

test.each([["chatgpt", "ChatGPT draft"], ["task", "Task for review"], ["answer", "Reply to agent"], ["english", "Translate to English"]])("a recording for %s says so and names no terminal", async (destination, title) => {
  name = "Claude Code";
  await start();
  await settle(1000);
  record({ destination });
  await settle();
  expect(words()).toBe(title);
  phase("dispatching");
  await settle();
  expect([look(), words()]).toEqual(["writing", "Preparing your draft…"]);
});

test("the wave shows what the microphone hears, newest on the right, in one write a frame", async () => {
  await start();
  record();
  await settle();
  expect(new Set(bars()).size).toBe(1);
  const writes = vi.fn();
  const watcher = new MutationObserver(list => writes(list.length));
  watcher.observe(part(".voice-wave"), { attributes: true, subtree: true });
  // Three samples between two frames.
  for (const level of [0.001, 0.02, 0.2]) send("audio-level", level);
  await settle(1);
  expect(writes.mock.calls).toEqual([[1]]);
  const heights = bars();
  expect(heights).toHaveLength(7);
  expect(heights[6]).toBe(1);
  expect(heights[5]).toBeGreaterThan(heights[4]);
  expect(heights[3]).toBe(heights[0]);
  watcher.disconnect();
});

test("without samples the wave lies flat, and moves for nothing else", async () => {
  await start();
  record();
  send("audio-level", 0.2);
  await settle();
  expect(Math.max(...bars())).toBe(1);
  await settle(2000);
  expect(new Set(bars()).size).toBe(1);
  expect(look()).toBe("listening");
});

test("near the limit of a recording the clock shows it", async () => {
  await start();
  record();
  await settle(269_000);
  expect(time()).toBe("4:29");
  expect(part(".voice-time").hasAttribute("data-near")).toBe(false);
  await settle(1000);
  expect(time()).toBe("4:30 / 5:00");
  expect(part(".voice-time").hasAttribute("data-near")).toBe(true);
  await settle(60_000);
  expect(time()).toBe("5:00 / 5:00");
});

test("a page that opens during a recording takes over its clock and names no terminal", async () => {
  name = "Claude Code";
  app.pipeline_snapshot = { state: "recording", elapsedMs: 41_500 };
  app.dictation_availability = no("busy");
  await start();
  expect([look(), words(), time()]).toEqual(["listening", "Listening", "0:41"]);
});

test("words do not follow the keyboard to another terminal, so its name goes for good", async () => {
  name = "Claude Code";
  await start();
  await settle(1000);
  record();
  await settle();
  expect(words()).toBe("Listening for Claude Code");
  // Another pane with the same agent.
  focus("Claude Code");
  await settle();
  expect(words()).toBe("Listening");
});

test("a press just before the keyboard moved belongs to the terminal before", async () => {
  name = "Claude Code";
  await start();
  await settle(1000);
  focus("Codex");
  record();
  await settle();
  expect(words()).toBe("Listening");
});

test("the short busy moment before and after a dictation does not flash", async () => {
  name = "Codex";
  await start();
  await settle(1000);
  const seen: string[] = [];
  const watcher = new MutationObserver(() => { if (seen[seen.length - 1] !== words()) seen.push(words()); });
  watcher.observe(root(), { subtree: true, childList: true, characterData: true, attributes: true });
  // The key is down, and the app has not opened the microphone yet.
  app.pipeline_snapshot = { state: "loading" };
  send("dictation-availability", no("busy"));
  await settle(200);
  record();
  await settle(500);
  phase("transcribing");
  await settle(500);
  phase("idle");
  await settle(100);
  send("dictation-availability", READY);
  await settle();
  expect(seen).toEqual(["Listening for Codex", "Writing your words…", "Hold Right ⌘ to talk to Codex"]);
  watcher.disconnect();
});

test("an app that stays busy is not called ready", async () => {
  await start();
  app.pipeline_snapshot = { state: "idle" };
  send("dictation-availability", no("busy"));
  await settle(600);
  expect([look(), words()]).toEqual(["wait", "Keebye is busy"]);
  app.pipeline_snapshot = { state: "updating" };
  send("dictation-availability", no("busy"));
  await settle(600);
  expect(words()).toBe("Installing update…");
});

// --- Late, lost and early -------------------------------------------------------------

test("before the first answers it promises nothing", async () => {
  for (const command of ["dictation_availability", "effective_model_status", "pipeline_snapshot", "hotkey_status", "get_settings"]) held.set(command, []);
  await start();
  for (const command of [...held.keys()]) {
    expect([look(), words()]).toEqual(["wait", "Checking dictation…"]);
    for (const reply of held.get(command)!) reply();
    held.delete(command);
    await settle();
  }
  expect(look()).toBe("ready");
});

test("an event is newer than an answer that was on its way", async () => {
  held.set("dictation_availability", []);
  held.set("pipeline_snapshot", []);
  await start();
  send("dictation-availability", no("signed_out"));
  for (const reply of held.get("dictation_availability")!) reply();
  await settle();
  held.delete("pipeline_snapshot");
  expect(words()).toBe("Sign in to dictate");
});

test("a recording that starts during the first answers is not hidden by them", async () => {
  held.set("pipeline_snapshot", []);
  await start();
  const late = held.get("pipeline_snapshot")!;
  held.delete("pipeline_snapshot");
  record();
  for (const reply of late) reply();
  await settle();
  expect(look()).toBe("listening");
});

test("of two answers about the settings the later question counts", async () => {
  await start();
  held.set("get_settings", []);
  send("settings-changed");
  app.get_settings = { ...app.get_settings, dictation_mode: "tap" };
  send("settings-changed");
  await settle();
  const [first, second] = held.get("get_settings")!;
  second();
  await settle();
  first();
  await settle();
  expect(words()).toBe("Tap Right ⌘ to talk");
});

test("the end of a recording that nobody told is noticed when the samples stop", async () => {
  await start();
  record();
  send("audio-level", 0.1);
  await settle();
  app.pipeline_snapshot = { state: "idle" };
  app.dictation_availability = READY;
  await settle(2100);
  send("dictation-availability", READY);
  await settle();
  expect(look()).toBe("ready");
});

test("while samples arrive nobody has to ask", async () => {
  await start();
  record();
  await settle();
  const questions = asked.length;
  for (let i = 0; i < 50; i++) { send("audio-level", 0.1); await vi.advanceTimersByTimeAsync(100); }
  expect(asked.length).toBe(questions);
});

test("a lost end of the writing is noticed too", async () => {
  await start();
  record();
  phase("transcribing");
  await settle();
  app.pipeline_snapshot = { state: "idle" };
  app.dictation_availability = READY;
  send("dictation-availability", READY);
  await settle();
  expect(look()).toBe("ready");
});

test("a recording whose start got lost is found by the other events", async () => {
  await start();
  app.pipeline_snapshot = { state: "recording", elapsedMs: 3000 };
  send("audio-level", 0.1);
  await settle();
  expect([look(), time()]).toEqual(["listening", "0:03"]);
});

test("the next recording starts at zero even if the end of the last one was lost", async () => {
  await start();
  record();
  for (let i = 0; i < 90; i++) { send("audio-level", 0.1); await vi.advanceTimersByTimeAsync(100); }
  record();
  await settle();
  expect(time()).toBe("0:00");
});

test("an answer from before the microphone opened does not undo that it connects", async () => {
  await start();
  app.pipeline_snapshot = { state: "loading" };
  send("pill-state", { state: "connecting" });
  await settle(3000);
  expect(words()).toBe("Connecting microphone…");
  app.pipeline_snapshot = { state: "idle" };
  await settle(1100);
  expect(look()).toBe("ready");
});

test("coming back to the window asks for everything again", async () => {
  await start();
  app.dictation_availability = no("signed_out");
  window.dispatchEvent(new Event("focus"));
  await settle();
  expect(words()).toBe("Sign in to dictate");
});

test("out of sight it neither draws nor asks, and is right again when it is seen", async () => {
  await start();
  record();
  await settle();
  vi.spyOn(document, "hidden", "get").mockReturnValue(true);
  document.dispatchEvent(new Event("visibilitychange"));
  await settle(1100);
  const before = root().outerHTML, questions = asked.length;
  for (let i = 0; i < 40; i++) { send("audio-level", 0.2); await vi.advanceTimersByTimeAsync(100); }
  expect(root().outerHTML).toBe(before);
  expect(asked.length).toBe(questions);
  app.pipeline_snapshot = { state: "recording", elapsedMs: 5200 };
  vi.spyOn(document, "hidden", "get").mockReturnValue(false);
  document.dispatchEvent(new Event("visibilitychange"));
  await settle();
  expect(time()).toBe("0:05");
});

test("nonsense from the app is not taken for news", async () => {
  await start();
  send("pill-state", { state: "singing" });
  send("pill-state", null);
  send("dictation-availability", null);
  send("hotkey-armed", null);
  send("model-progress", null);
  await settle();
  expect(look()).toBe("ready");
});

test("an older app that sends only the name of the state is understood", async () => {
  await start();
  send("pill-state", "recording");
  await settle();
  expect(look()).toBe("listening");
});

// --- What fails ------------------------------------------------------------------------

test.each(["dictation_availability", "effective_model_status", "pipeline_snapshot", "hotkey_status", "get_settings"])("without an answer to %s it is not ready, and says so after two more tries", async command => {
  refused.add(command);
  await start();
  expect(words()).toBe("Checking dictation…");
  await settle(1100);
  expect([look(), words()]).toEqual(["blocked", "Could not check dictation status"]);
  expect(count(command)).toBe(3);
  refused.clear();
  window.dispatchEvent(new Event("focus"));
  await settle();
  expect(look()).toBe("ready");
});

test.each(["pill-state", "dictation-availability", "settings-changed", "hotkey-armed", "model-status", "auth-state-changed"])("deaf to %s, it could go stale, so it is not ready", async event => {
  unheard.add(event);
  await start();
  await settle(1100);
  expect([look(), words()]).toEqual(["blocked", "Could not check dictation status"]);
  unheard.clear();
  window.dispatchEvent(new Event("focus"));
  await settle();
  expect(look()).toBe("ready");
});

test("an event it can do without does not stop it", async () => {
  unheard.add("audio-level");
  await start();
  await settle(1100);
  expect(look()).toBe("ready");
});

test("a start that failed goes back to ready without a detour", async () => {
  await start();
  phase("connecting");
  await settle();
  const seen: string[] = [];
  const watcher = new MutationObserver(() => { if (seen[seen.length - 1] !== words()) seen.push(words()); });
  watcher.observe(root(), { subtree: true, childList: true, characterData: true, attributes: true });
  phase("idle");
  await settle(200);
  send("dictation-availability", READY);
  await settle();
  expect(seen).toEqual(["Hold Right ⌘ to talk"]);
  watcher.disconnect();
});

// --- Leaving ------------------------------------------------------------------------------

test("it leaves nothing behind", async () => {
  await start();
  record();
  await settle();
  const names = [...handlers.keys()], kept = send;
  line.dispose();
  expect(left.sort()).toEqual(names.sort());
  const before = root().outerHTML, questions = asked.length;
  kept("audio-level", 0.3);
  window.dispatchEvent(new Event("focus"));
  document.dispatchEvent(new Event("visibilitychange"));
  line.refresh();
  await settle(5000);
  expect(root().outerHTML).toBe(before);
  expect(asked.length).toBe(questions);
  expect(vi.getTimerCount()).toBe(0);
});

test("a listener that arrives after it left is let go", async () => {
  const waiting: Array<() => void> = [];
  bridge.listen = (event: string) => new Promise(done => waiting.push(() => done(() => { left.push(event); })));
  const { wireVoiceLine } = await import("../src/voice-line");
  line = wireVoiceLine(root(), () => null);
  await settle();
  line.dispose();
  for (const arrive of waiting) arrive();
  await settle();
  expect(left).toHaveLength(waiting.length);
  expect(asked).toEqual([]);
});

// --- Words ----------------------------------------------------------------------------------

test("the screen reader hears states, never seconds, samples or percent", async () => {
  await start();
  const heard: string[] = [];
  const watcher = new MutationObserver(() => heard.push(said()!));
  watcher.observe(part("[role=status]"), { childList: true, characterData: true, subtree: true });
  record();
  for (let i = 0; i < 30; i++) { send("audio-level", i / 100); await vi.advanceTimersByTimeAsync(100); }
  phase("transcribing");
  await settle();
  phase("injecting");
  await settle();
  rest();
  await settle();
  expect(heard).toEqual(["Listening.", "Writing your words…", "Ready to dictate"]);
  watcher.disconnect();
  // What moves is not read at all.
  for (const moving of [".voice-wave", ".voice-time"]) expect(part(moving).closest("[aria-hidden=true]")).not.toBeNull();
});

test("its name has all the words, also where the window has room for the wave only", async () => {
  name = "Claude Code";
  app.get_settings.hotkey = "Custom";
  app.get_settings.custom_hotkey = custom("Space", { ctrl: true, alt: true, shift: true, meta: true });
  app.hotkey_status = { requested: "Custom:Ctrl+Alt+Shift+Meta+Space", armed: "Custom:Ctrl+Alt+Shift+Meta+Space" };
  await start();
  const called = () => [root().getAttribute("role"), root().getAttribute("aria-label")];
  expect(called()).toEqual(["group", "Hold Control + Option + Shift + Command + Space to talk to Claude Code"]);
  await settle(1000);
  record();
  await settle(3000);
  expect(called()).toEqual(["group", "Listening for Claude Code"]);
  phase("transcribing");
  await settle();
  expect(called()).toEqual(["group", "Writing your words…"]);
});

test.each([["Right ⌘", "Right Command"], ["⌥ Option", "Option"], ["⇧ + Space", "Shift + Space"], ["⌃ + ⌥ + D", "Control + Option + D"], ["Ctrl + Left Alt", "Ctrl + Left Alt"]])("%s is read as %s", async (key, spoken) => {
  expect((await import("../src/factory-route")).spokenKey(key)).toBe(spoken);
});

test("only the sky and the bars move, and only for those who like movement", () => {
  const css = readFileSync("src/voice-line.css", "utf8");
  const calm = css.replace(/@media \(prefers-reduced-motion: no-preference\) \{[^@]*?\n\}/, "");
  expect(calm).not.toBe(css);
  expect(calm).not.toMatch(/transition|animation/);
  expect([...css.matchAll(/transition: ([a-z-]+)/g)].map(([, what]) => what).sort()).toEqual(["opacity", "transform"]);
  expect(css).not.toMatch(/animation|infinite/);
});

test("every hover text is short and plain", async () => {
  await start();
  const texts: string[] = [];
  const note = async () => { await settle(600); texts.push((fix().hidden ? hovers() : fix().dataset.hover)!); expect(texts.at(-1)).not.toBe(words()); };
  for (const mode of ["hold", "tap"]) for (const terminal of ["Claude Code", null]) for (const question of [true, false]) {
    app.get_settings = { ...app.get_settings, dictation_mode: mode };
    send("question-pending", question);
    send("settings-changed");
    focus(terminal);
    await note();
  }
  record(); await note();
  phase("transcribing"); await note();
  rest();
  for (const reason of ["signed_out", "disabled", "permissions", "secure_input", "shortcut", "insertion"]) { focus(null); send("dictation-availability", no(reason)); await note(); }
  send("dictation-availability", READY);
  for (const model of [{ status: "downloading", model: "canary", pct: 4 }, { status: "error", model: "cloud" }]) { app.effective_model_status = model; send("model-status"); await note(); }
  expect(new Set(texts).size).toBeGreaterThan(12);
  for (const text of texts) {
    expect(text.length, text).toBeLessThanOrEqual(90);
    expect(text, text).toMatch(/^[A-Z]/);
    expect(text, text).not.toMatch(/[—–!"]/);
  }
});
