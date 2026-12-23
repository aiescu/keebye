// First-run onboarding: one focused step per screen.
//
//   languages → microphone → typing (Mac only) → shortcut → first dictation → done
//   beside it, for another speech model: setup (machine + models) → downloads
//
// The standard speech model downloads from the first Continue on.
// Every step can be left and found again: a missing permission is asked for
// where it is needed next. Returning users can get back to Settings during a
// repair without enabling capture or changing any grants.
// Everything is best-effort: a command the native side does not have yet
// (`system_profile`, `model_download_status`) or a failed optional save falls
// back to defaults and never blocks the flow. The current step is saved to
// `onboarding_step` (and mirrored locally) because granting Accessibility can
// restart the app; on load the wizard resumes where the user left off.

import { wireHover } from "./hover";
import { write } from "./activation";
import { afterPress } from "./press";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { chordFromEvent, formatHotkey, isWindows } from "./custom-hotkey";
import { hotkeyActive, hotkeyId, type HotkeyStatus } from "./hotkey-status";
import {
  LANGUAGES, MODIFIER_CODES, PRESETS,
  keycapsFor, matchesLanguage, practiceExample, practiceExamples, selectedLanguages, speechLanguage,
  type Keycap, type PracticeExample, type PresetHotkey,
  boardRow, keyName,
} from "./onboarding-data";
import { isCanary } from "./canary";
import { canTranslate, sameSpeechSelection, selectSpeechEngine } from "./speech-language";
import { prefersMotion, splitWords, wireThemeChange } from "./motion";
import { createRateMeter, formatBytes, formatBytesPair, formatEta, formatSpeed, type RateMeter } from "./onboarding-progress";
import type { CustomHotkey, Settings } from "./settings-types";
import { checkPermissions } from "./permissions";
import { uiError } from "./ui-error";
import { loudness } from "./dictation-words";
import { appName } from "./app-name";

// A saved step number outlives a version, so the steps keep their places.
const STEPS = ["languages", "microphone", "typing", "shortcut", "setup", "download", "try", "done"] as const;
type StepId = (typeof STEPS)[number];
/** Pages beside the path: only who wants another speech model sees them. */
const BESIDE: readonly StepId[] = ["setup", "download"];
/** The numbers of the steps a new user goes through, in order. Windows lets
 * an app type without asking. */
const PATH = STEPS.flatMap((id, i) => BESIDE.includes(id) || (id === "typing" && isWindows()) ? [] : [i]);
const after = (index: number) => PATH.find(i => i > index) ?? PATH[PATH.length - 1];
const before = (index: number) => PATH.filter(i => i < index).pop() ?? PATH[0];
const STEP_NAMES: Record<StepId, string> = {
  languages: "Languages", microphone: "Microphone", typing: "Typing", shortcut: "Key",
  setup: "Speech", download: "Downloads", try: "Practice", done: "Your app",
};
const MICROPHONE = STEPS.indexOf("microphone");
const TYPING = STEPS.indexOf("typing");
const STEP_KEY = "keebye.onboarding_step";
const MB = 1_000_000;

const $ = <T extends HTMLElement = HTMLElement>(id: string) => document.getElementById(id) as T;
const nextBtn = $<HTMLButtonElement>("ob-next");
const backBtn = $<HTMLButtonElement>("ob-back");

let current: Settings | undefined;
let step = 0;

/** Invoke a command that may not exist yet; any failure yields `fallback`. */
async function quiet<T>(command: string, fallback: T, args?: Record<string, unknown>): Promise<T> {
  try { return (await invoke<T>(command, args)) ?? fallback; }
  catch (e) { console.warn(`keebye onboarding: ${command} unavailable`, e); return fallback; }
}

function note(text: string): void { $("ob-note").textContent = text; }

// --- Settings ---------------------------------------------------------------

// Re-read before every write so this window only changes the fields it owns,
// and serialize writes so two quick saves cannot race each other.
let writes: Promise<unknown> = Promise.resolve();
function saveChange(mutate: (s: Settings) => void | false, opts: { quiet?: boolean; onError?: (message: string) => void } = {}): Promise<boolean> {
  const result = writes.then(async () => {
    try {
      const fresh = await invoke<Settings>("get_settings");
      const next = structuredClone(fresh);
      if (mutate(next) !== false) await invoke("set_settings", { new: next, expected: fresh });
      current = next;
      if (!opts.quiet) note("");
      return true;
    } catch (e) {
      if (opts.quiet) console.warn("keebye onboarding: optional save failed", e);
      else if (opts.onError) opts.onError(uiError(e));
      else note(`Could not save your changes. ${uiError(e)}`);
      // Show what is really saved (another window may have changed it).
      try { current = await invoke<Settings>("get_settings"); } catch { /* keep the last known values */ }
      return false;
    }
  });
  writes = result;
  return result;
}

function rememberStep(index: number): void {
  try { localStorage.setItem(STEP_KEY, String(index)); } catch { /* storage is a convenience */ }
}
function saveStep(index: number): Promise<boolean> {
  rememberStep(index);
  return saveChange(s => { s.onboarding_step = index; }, { quiet: true });
}

function savedStep(settings: Settings | undefined): number {
  let value: number | undefined = settings?.onboarding_step;
  if (typeof value !== "number") {
    try { value = Number(localStorage.getItem(STEP_KEY) ?? 0); } catch { value = 0; }
  }
  return Number.isInteger(value) ? Math.min(Math.max(value, 0), STEPS.length - 1) : 0;
}

// --- Navigation -------------------------------------------------------------

interface StepSpec {
  label?: () => string;
  ready?: () => boolean;
  /** Whether Continue only passes this step by. Then the step's own button leads. */
  passes?: () => boolean;
  enter?: () => void;
  leave?: () => void;
  next?: () => void | Promise<void>;
  focus?: () => HTMLElement | null;
}
const specs: Partial<Record<StepId, StepSpec>> = {};

function renderNav(): void {
  const spec = specs[STEPS[step]] ?? {};
  write(nextBtn, spec.label?.() ?? "Continue");
  nextBtn.disabled = spec.ready ? !spec.ready() : false;
  nextBtn.classList.toggle("primary", !spec.passes?.());
  backBtn.hidden = step === 0 || repairOnly;
  document.querySelectorAll<HTMLElement>("#ob-dots li").forEach((dot, place) => {
    const i = PATH[place];
    dot.dataset.state = i < step ? "done" : i === step ? "current" : "upcoming";
    if (i === step) dot.setAttribute("aria-current", "step");
    else dot.removeAttribute("aria-current");
  });
}

// Keep each example short enough for the speech curve. The personal note,
// dictionary and actual dictated text are never replayed in the header.
function showRibbon(example?: PracticeExample): void {
  const phrase = example?.ribbon ?? "Can we meet on Friday?";
  const typed = $("ob-typed-text");
  $("ob-sky").classList.toggle("tailored", Boolean(example));
  if (typed.textContent === phrase) return;
  typed.textContent = phrase;
  $("ob-said-text").textContent = phrase.replace(/[.?!¿¡]/gu, "").trim().toLowerCase();
}

function showScrollHint(): void {
  const stage = $("ob-stage");
  const more = $("ob-more");
  const overflow = stage.scrollHeight - stage.clientHeight;
  const end = overflow - stage.scrollTop < 6;
  stage.classList.toggle("is-scrolled", overflow > 0 && stage.scrollTop > 0);
  more.hidden = overflow < 6;
  const label = end ? "Top ↑" : "More ↓";
  if (more.textContent !== label) more.textContent = label;
}

/** Whether the page before was Downloads, which is beside the path. */
let fromDownloads = false;
/** Where Back leads. */
function previous(): number {
  if (STEPS[step] === "download") return STEPS.indexOf("setup");
  if (STEPS[step] === "setup") return setupFrom ?? before(step);
  return fromDownloads && STEPS[step] === "try" ? STEPS.indexOf("download") : before(step);
}

function show(index: number): void {
  const to = PATH.includes(index) || BESIDE.includes(STEPS[index]) ? index : after(index);
  // Which way the step slides in: CSS reads it from the stage.
  $("ob-stage").dataset.dir = to < step ? "back" : "forward";
  if (to !== step) {
    specs[STEPS[step]]?.leave?.();
    fromDownloads = STEPS[step] === "download";
  }
  step = to;
  const id = STEPS[step];
  $("ob-progress").textContent = repairOnly ? "Restore access"
    : BESIDE.includes(id) ? STEP_NAMES[id] : `${STEP_NAMES[id]}, ${PATH.indexOf(step) + 1} of ${PATH.length}`;
  $("ob-dots").hidden = repairOnly;
  $("ob-stage").scrollTop = 0;
  showRibbon(step >= STEPS.indexOf("shortcut") ? practiceExample(current) : undefined);
  document.querySelectorAll<HTMLElement>(".ob-step").forEach(section => { section.hidden = section.dataset.step !== id; });
  note("");
  $("ob-discard").hidden = true;
  specs[id]?.enter?.();
  renderModel(true);
  renderNav();
  const target = specs[id]?.focus?.() ?? document.querySelector<HTMLElement>(`[data-step="${id}"] h1`);
  target?.focus({ preventScroll: true });
  showScrollHint();
}

function go(index: number): void {
  // A shortcut repair is a detour, not a restart of model selection. Back
  // and Continue both return to the original page without rewriting its step.
  if (STEPS[step] === "shortcut" && shortcutReturn !== undefined) { show(shortcutReturn); return; }
  if (index === MICROPHONE || index === TYPING) checkAgain();
  show(index);
  void saveStep(step);
}

function wireNav(): void {
  const stage = $("ob-stage");
  for (const id of ["try-recover", "done-recover"]) {
    const button = $(id);
    button.addEventListener("click", () => {
      if (button.hidden || finishing) return;
      if (button.dataset.action === "shortcut") {
        shortcutReturn = step;
        show(STEPS.indexOf("shortcut"));
        return;
      }
      if (button.dataset.action !== "permissions") { openSetup(); return; }
      // Keep the saved step intact if granting access restarts the app.
      permissionReturn = step;
      checkAgain();
      seeking = true;
      show(MICROPHONE);
    });
  }
  window.addEventListener("focus", () => {
    if (!nextBtn.isConnected) return;
    if (asking()) {
      if (micAsked) micAsked = "refused";
      void pollPermissions();
    }
    else if (STEPS[step] === "shortcut") { void teach(); void checkShortcut(); }
    else if (STEPS[step] === "setup" && !savingSetup) setupLook = loadSetup("model-status", undefined, setup !== null && !checkingSetup);
    else if (STEPS[step] === "download" && downloadAuth && !restoring) void planFromStatus(true, downloadAuth);
    else void showSpeechReadiness();
  });
  stage.addEventListener("scroll", showScrollHint, { passive: true });
  // WebKit can leave the edge of a focused chip or its label outside nested
  // scrollers. Keep the whole option visible as the keyboard moves through it.
  stage.addEventListener("focusin", event => {
    const target = event.target as HTMLElement;
    if (target.matches(":active:not(:focus-visible)")) return;
    const option = target.closest<HTMLElement>(".ob-picked button, .ob-lang, #try-field");
    // Native focus scrolling can stop inside the top fade. Respect the
    // stage's scroll padding, without moving the step's opening heading.
    if (option || (stage.scrollTop > 0 && target.tabIndex >= 0)) {
      (option ?? target).scrollIntoView?.({ block: "nearest", inline: "nearest" });
    }
  });
  if (typeof ResizeObserver !== "undefined") {
    const observer = new ResizeObserver(showScrollHint);
    observer.observe(stage);
    stage.querySelectorAll(".ob-step").forEach(section => observer.observe(section));
  }
  $("ob-more").addEventListener("click", () => {
    const end = stage.scrollHeight - stage.clientHeight - stage.scrollTop < 6;
    const top = end ? -stage.scrollTop : Math.max(stage.clientHeight - 36, 1);
    stage.scrollBy({ top, behavior: prefersMotion() ? "smooth" : "auto" });
  });
  $("ob-dots").innerHTML = PATH.map((index, i) => `<li aria-label="Step ${i + 1} of ${PATH.length}" data-hover="Step ${i + 1} of ${PATH.length}: ${STEP_NAMES[STEPS[index]]}"></li>`).join("");
  nextBtn.addEventListener("click", () => {
    const spec = specs[STEPS[step]] ?? {};
    if (spec.ready && !spec.ready()) return;
    if (spec.next) void spec.next();
    else go(after(step));
  });
  $("ob-discard").addEventListener("click", () => {
    if (!$("ob-discard").hidden && !profileBusy) go(after(step));
  });
  backBtn.addEventListener("click", () => {
    if (step > 0) go(previous());
  });
}

// --- 2. Microphone and typing ---------------------------------------------------------

let micOk = false;
let axOk = false;
/** Whether a check has answered since the page was opened. */
let checked = false;
/** Whether the page showed its permission as given. */
let showedAllowed = false;
let insertion: string | undefined;
/** What the question for the microphone came to. macOS asks only once. */
let micAsked: "asked" | "refused" | undefined;
let micHint = "";
let axHint = "";
/** When System Settings was opened for the access to type, if it was. */
let typingAsked: number | undefined;
/** After this long without the access, name the way that is left. */
const TYPING_WAIT_MS = 20_000;
let permissionApp = "Keebye";
let permissionCheckFailed = false;
let permissionGeneration = 0;
let permissionReturn: number | undefined;
let repairOnly = false;
let repairError = "";

/** After "Review permissions" the first check finds the page with the gap. */
let seeking = false;
const asking = () => step === MICROPHONE || step === TYPING;
const allowed = () => step === MICROPHONE ? micOk : axOk;

// Back and recovery can both return after a grant was revoked. Hide stale
// badges and prevent Continue until the first fresh check has answered.
function checkAgain(): void {
  micOk = axOk = checked = false;
  insertion = undefined;
}

/** Where Continue leads from a permission: the other one, if it is missing
 * or on the way, else back to where the user came from. */
function afterPermission(): number {
  if (step === MICROPHONE && !isWindows() && !(axOk && permissionReturn !== undefined)) return TYPING;
  return permissionReturn ?? after(step);
}

/** A repair ends at the dashboard, with or without the access. */
const closesRepair = () => repairOnly && !(step === MICROPHONE && micOk && !axOk);

function permissionLabel(): string {
  if (closesRepair()) return "Open dashboard";
  if (checked && !allowed()) return "Skip for now";
  return afterPermission() === TYPING ? "Continue" : returnLabel(permissionReturn);
}

function returnLabel(target?: number): string {
  if (target === undefined || target === STEPS.indexOf("shortcut")) return "Continue";
  if (STEPS[target] === "try") return "Return to practice";
  return STEPS[target] === "done" ? "Finish setup" : "Resume setup";
}

function renderPermissions(): void {
  // Don't advertise an unavailable service or refresh the account just for
  // this step. If cloud was selected previously, explain the transfer here.
  $("perm-cloud").hidden = current?.stt_engine !== "cloud";
  if (!isWindows()) {
    const blocked = insertion === "blocked";
    const limited = insertion === "selected";
    write($("perm-ax-ok"), limited ? "Selected apps" : "Allowed");
    write($("perm-ax-btn"), blocked ? "Request typing access" : "Open System Settings");
    document.querySelectorAll("[data-app-name]").forEach(name => write(name as HTMLElement, permissionApp));
    write($("perm-ax-info"), limited ? `${permissionApp} types only in the apps you chose. You can add more in System Settings.`
      : axOk ? `${permissionApp} can type where your cursor is.`
      : blocked ? `${permissionApp} is in the list, but may not type yet.`
      : typingAsked === undefined ? "macOS wants your permission for this."
      : Date.now() - typingAsked < TYPING_WAIT_MS ? "Waiting for your choice in System Settings."
      : `Already allowed? Turn ${permissionApp} off and on again there, or quit and reopen ${permissionApp}. You come back to this page.`);
    $("typing-way").hidden = $("typing-why").hidden = axOk;
  }
  // Only a grant that was taken back moves the keyboard away from Continue.
  let advanceFocus = document.activeElement === nextBtn && showedAllowed && !allowed();
  showedAllowed = allowed();
  for (const [name, ok] of [["mic", micOk], ["ax", axOk]] as const) {
    const button = $<HTMLButtonElement>(`perm-${name}-btn`);
    if (ok && document.activeElement === button) advanceFocus = true;
    button.hidden = ok;
    $(`perm-${name}-ok`).hidden = !ok;
  }
  $("perm-windows").hidden = !isWindows() || micOk || permissionCheckFailed;
  renderMicrophone();
  if (!asking()) return;
  const hint = permissionCheckFailed ? "Couldn’t check permissions. Keebye will try again automatically."
    : repairError || (step === MICROPHONE ? micHint : axHint);
  if ($("ob-note").textContent !== hint) note(hint);
  renderNav();
  if (advanceFocus) {
    if (allowed()) nextBtn.focus();
    else $(step === MICROPHONE ? "perm-mic-btn" : "perm-ax-btn").focus();
  }
}

async function pollPermissions(): Promise<void> {
  const generation = ++permissionGeneration;
  try {
    const status = await checkPermissions(isWindows());
    if (generation !== permissionGeneration) return;
    insertion = status.scope;
    permissionApp = status.appName;
    micOk = status.microphone;
    axOk = isWindows() || (status.accessibility && insertion !== "blocked");
    permissionCheckFailed = false;
    if (micOk) { micHint = ""; micAsked = undefined; }
    if (axOk) axHint = "";
  } catch (e) {
    if (generation !== permissionGeneration) return;
    console.warn("keebye onboarding: permissions check failed", e);
    insertion = undefined;
    micOk = axOk = false;
    permissionCheckFailed = true;
  }
  checked = true;
  if (micOk && axOk) stopPermissionPolling();
  else if (asking()) startPermissionPolling();
  if (seeking && !permissionCheckFailed) {
    seeking = false;
    if (step === MICROPHONE && micOk && !axOk) { show(TYPING); return; }
  }
  renderPermissions();
  void listenToMicrophone();
}

// --- The microphone, heard ---

interface MicReading { name: string | null; level: number; state: string }
/** The last reading of the check that runs, if one does. */
let reading: MicReading | undefined;
let listening = false;

const MIC_STATES: Record<string, string> = {
  connecting: "Opening the microphone…",
  listening: "Say something, for example good morning.",
  heard: "Keebye hears you.",
  quiet: "Your voice arrives very quietly. Come closer or raise the input level.",
  silent: "No sound arrives. The microphone may be muted, or another one is selected.",
  none: "No microphone is connected. Connect one or choose one in the sound settings.",
};
/** For what the sound settings can help with. */
const micFault = () => ["quiet", "silent", "none"].includes(reading?.state ?? "");

function renderMicrophone(): void {
  write($("mic-name"), (micOk && reading?.name) || "Microphone");
  write($("perm-mic-info"), micOk ? MIC_STATES[reading?.state ?? ""] ?? "Keebye listens while you dictate."
    : isWindows() || !micAsked ? "Keebye listens while you dictate."
    : micAsked === "asked" ? `Choose Allow in the window macOS shows. If there is none, turn on ${permissionApp} in System Settings.`
    : `macOS keeps the microphone closed. Turn on ${permissionApp} under Privacy & Security, Microphone. If macOS wants to reopen Keebye, let it. You come back to this page.`);
  if (!isWindows()) write($("perm-mic-btn"), micAsked ? "Open System Settings" : "Allow microphone");
  $("mic-sound").hidden = !micOk || !micFault();
  $("perm-mic-ok").hidden = !micOk || micFault();
  write($("perm-mic-ok"), reading?.state === "heard" ? "Works" : isWindows() && !reading ? "On first use" : "Allowed");
}

/** The drawn voice line and the tile follow the real voice while the page listens. */
const drawnBars = [...document.querySelectorAll<SVGPathElement>("#ob-sky .ob-sound path")]
  .map(bar => ({ bar, shape: bar.getAttribute("d")!, x: /^M([\d.]+)/.exec(bar.getAttribute("d")!)![1] }));
let voice: number[] = [];
function drawVoice(level?: number): void {
  if (level === undefined || !prefersMotion()) {
    voice = [];
    drawnBars.forEach(({ bar, shape }) => bar.setAttribute("d", shape));
  } else {
    voice = [...voice, loudness(level)].slice(-drawnBars.length);
    drawnBars.forEach(({ bar, x }, i) => {
      const height = 3 + 29 * (voice[i - drawnBars.length + voice.length] ?? 0);
      bar.setAttribute("d", `M${x} ${(103 - height / 2).toFixed(1)}v${height.toFixed(1)}`);
    });
  }
  $("ob-sky").classList.toggle("is-live", voice.length > 0);
  $("perm-mic").style.setProperty("--level", (voice[voice.length - 1] ?? 0).toFixed(2));
}

/** Listen while the page shows and the window has the focus: the app lets go
 * of the microphone by itself when the window loses it. */
async function listenToMicrophone(): Promise<void> {
  if (listening || step !== MICROPHONE || !micOk || !document.hasFocus()) return;
  listening = true;
  try { await invoke("microphone_check", { on: true }); }
  catch (e) {
    console.warn("keebye onboarding: microphone check unavailable", e);
    listening = false;
  }
}
function stopListening(tell: boolean): void {
  if (tell && listening) void quiet("microphone_check", null, { on: false });
  listening = false;
  reading = undefined;
  drawVoice();
}

function wireMicrophone(): void {
  $("mic-note").textContent = "To catch your first word, Keebye also keeps up to half a second before you press the key. "
    + (isWindows() ? "Windows shows a microphone near the clock" : "macOS shows an orange dot") + " while the microphone is open. "
    + (current?.mic_idle_release === false ? "It stays open while Keebye runs, as you chose in Settings." : "Keebye closes it after five minutes without a dictation.");
  $("mic-sound").addEventListener("click", () => openPage("sound"));
  window.addEventListener("blur", () => { stopListening(false); if (step === MICROPHONE) renderPermissions(); });
  void listen<MicReading>("microphone-check", ({ payload }) => {
    if (!listening || step !== MICROPHONE) return;
    reading = payload;
    drawVoice(payload.level);
    renderMicrophone();
  }).catch(() => { /* The page also works without a level. */ });
}

async function openPage(page: "microphone" | "sound"): Promise<void> {
  try { await invoke("open_system_page", { page }); note(""); }
  catch (e) { note(uiError(e)); }
}

function wirePermissions(): void {
  specs.microphone = specs.typing = {
    ready: () => repairOnly ? !finishing : checked,
    passes: () => !allowed() && !repairOnly,
    label: permissionLabel,
    enter: () => {
      renderPermissions();
      startPermissionPolling();
      if (!allowed()) void pollPermissions();
      else void listenToMicrophone();
    },
    leave: () => { ++permissionGeneration; stopPermissionPolling(); seeking = false; stopListening(true); },
    next: async () => {
      if (closesRepair()) {
        finishing = true;
        repairError = "";
        renderPermissions();
        try {
          await invoke("open_dashboard");
          await getCurrentWindow().close();
        } catch (e) {
          repairError = `Could not return to the dashboard. ${uiError(e)} Try again.`;
        } finally {
          finishing = false;
          renderPermissions();
        }
        return;
      }
      const target = afterPermission();
      if (target === TYPING) { show(TYPING); if (!repairOnly) void saveStep(permissionReturn ?? TYPING); return; }
      permissionReturn = undefined;
      go(target);
    },
  };
  const mic = $("perm-mic-btn");
  mic.addEventListener("click", async () => {
    if (mic.hidden || mic.hasAttribute("aria-busy")) return;
    // macOS shows its question only once. After that the switch is in Settings.
    if (micAsked) { void openPage("microphone"); return; }
    mic.setAttribute("aria-busy", "true");
    micHint = "";
    try { await invoke("request_microphone"); }
    catch { if (isWindows()) micHint = "Search Windows Settings for microphone privacy."; }
    finally { mic.removeAttribute("aria-busy"); }
    if (step !== MICROPHONE) return;
    if (!isWindows()) micAsked = "asked";
    await pollPermissions();
  });
  if (isWindows()) return;
  const showWay = (page: string) => document.querySelectorAll<HTMLElement>("[data-typing-page]").forEach(way => { way.hidden = way.dataset.typingPage !== page; });
  showWay("accessibility");
  void quiet<string>("typing_page", "accessibility").then(page => { if (page === "override") showWay(page); });
  const ax = $("perm-ax-btn");
  ax.addEventListener("click", async () => {
    if (ax.hidden || ax.hasAttribute("aria-busy")) return;
    ax.setAttribute("aria-busy", "true");
    const requestTyping = insertion === "blocked";
    axHint = "";
    typingAsked = Date.now();
    renderPermissions();
    try {
      // Granting the access can restart Keebye. Save the resume step first.
      if (!repairOnly) await saveStep(permissionReturn ?? TYPING);
      if (requestTyping) await invoke("request_accessibility", { typing: true });
      else await invoke("request_accessibility");
    } catch {
      axHint = `Open System Settings, then Privacy & Security, then ${document.querySelector<HTMLElement>('[data-typing-page]:not([hidden]) .ob-sys-title')!.textContent}.`;
    } finally {
      ax.removeAttribute("aria-busy");
    }
    await pollPermissions();
  });
}

// Polled only while one of the steps shows, until both are granted: the user grants
// access in System Settings, which sends no event.
let permissionTimer: number | undefined;
function startPermissionPolling(): void {
  if (permissionTimer !== undefined) return;
  permissionTimer = window.setInterval(() => void pollPermissions(), 1500);
}
function stopPermissionPolling(): void {
  if (permissionTimer !== undefined) window.clearInterval(permissionTimer);
  permissionTimer = undefined;
}

// Commit a deliberate edit and the resume step together. An untouched list
// only moves the wizard forward, so it cannot overwrite another window.
let profileBusy = false;
function lockProfile(busy: boolean): void {
  profileBusy = backBtn.disabled = busy;
  $<HTMLFieldSetElement>("languages-controls").disabled = busy;
  renderNav();
}

function languageStep(selected: () => string[]): StepSpec {
  let saved = JSON.stringify(selected());
  return {
    ready: () => !profileBusy && selected().length > 0,
    next: async () => {
      const chosen = selected();
      const signature = JSON.stringify(chosen);
      const edited = saved !== signature;
      // The native default is an empty language list. Accepting the visibly
      // selected English default should persist it, unless another window
      // already supplied a language. Older clients may lack the field.
      if (!edited && current?.languages?.length) {
        go(after(step));
        void fetchModel();
        return;
      }
      const target = after(step);
      $("ob-discard").hidden = true;
      lockProfile(true);
      const ok = await saveChange(s => {
        if (edited || !s.languages?.length) s.languages = [...chosen, ...(s.languages ?? []).filter(entry => !speechLanguage(entry))];
        s.onboarding_step = target;
      }, { quiet: !edited });
      lockProfile(false);
      if (!ok && edited) {
        $("ob-discard").hidden = false;
        nextBtn.focus();
        return;
      }
      saved = signature;
      rememberStep(target);
      show(target);
      void fetchModel();
    },
  };
}

// --- 1. Languages -----------------------------------------------------------

/** The languages of this computer, the preferred one first. */
async function systemLanguages(): Promise<string[]> {
  const listed = isWindows() ? [] : await quiet<string[]>("system_languages", []);
  return listed.length ? listed : [...navigator.languages];
}

/** What to say about a language of this computer that no engine hears. */
function unknownLanguage(tag?: string): string {
  if (!tag || speechLanguage(tag)) return "";
  try {
    const name = new Intl.DisplayNames(["en"], { type: "language", fallback: "none" }).of(tag.split("-")[0]);
    return name ? `Keebye does not understand ${name} yet.` : "";
  } catch { return ""; }
}

async function wireLanguages(): Promise<void> {
  const guessed = current?.languages?.length ? [] : await systemLanguages();
  const languages = selectedLanguages(guessed.length ? guessed : current?.languages);
  const unknown = unknownLanguage(guessed[0]);
  if (guessed.length && languages.size) {
    $("lang-lede").textContent = "We started with the languages of your computer. Add every language you will dictate in.";
  }
  if (!languages.size) languages.add(LANGUAGES[0]);
  const list = $("lang-list");
  list.innerHTML = LANGUAGES.map(lang => `
    <li><label class="ob-lang">
      <input type="checkbox" value="${lang.code}" ${languages.has(lang) ? "checked" : ""} />
      <span class="ob-lang-name">${lang.name}</span>
      ${lang.native !== lang.name ? `<span class="ob-lang-native" lang="${lang.code}">${lang.native}</span>` : ""}
    </label></li>`).join("");
  const search = $<HTMLInputElement>("lang-search");
  const picked = $("lang-picked");
  // Give each group one Tab stop, even with all 25 languages selected.
  // Keep the native checkboxes and buttons for selection and announcements.
  for (const group of [picked, list]) {
    group.addEventListener("focusin", event => {
      const target = event.target as HTMLElement;
      if (!target.matches("button, input")) return;
      const previous = group.querySelector<HTMLElement>('[tabindex="0"]');
      if (previous) previous.tabIndex = -1;
      target.tabIndex = 0;
    });
    group.addEventListener("keydown", event => {
      if (profileBusy || event.isComposing || event.metaKey || event.ctrlKey || event.altKey || event.shiftKey) return;
      if (!["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "Home", "End", "Escape"].includes(event.key)) return;
      const items = [...group.querySelectorAll<HTMLElement>("button, li:not([hidden]) input")];
      const index = items.indexOf(event.target as HTMLElement);
      if (index < 0) return;
      event.preventDefault();
      if (event.key === "Escape" || (group === picked && event.key === "ArrowDown")) { search.focus(); return; }
      let to = index;
      if (event.key === "Home") to = 0;
      else if (event.key === "End") to = items.length - 1;
      else if (event.key === "ArrowLeft") --to;
      else if (event.key === "ArrowRight") ++to;
      else if (group === list) {
        // Measure the grid cells, since a long native name can wrap.
        const columns = items[1]?.closest("li")?.offsetTop === items[0].closest("li")!.offsetTop ? 2 : 1;
        to += event.key === "ArrowDown" ? columns : -columns;
        if (to < 0) { search.focus(); return; }
      }
      items[Math.min(items.length - 1, Math.max(to, 0))].focus();
    });
  }
  function showSelected(): void {
    const choices = [...languages];
    picked.innerHTML = choices.map((lang, i) => `<button type="button" data-code="${lang.code}" tabindex="${i ? -1 : 0}"
      aria-label="Remove ${lang.name}" data-hover="Takes ${lang.name} off your list">${lang.name}<span aria-hidden="true">×</span></button>`).join("");
    $("lang-hint").textContent = !choices.length ? "Select at least one language to continue."
      : unknown;
  }
  list.addEventListener("change", event => {
    const input = event.target as HTMLInputElement;
    const language = speechLanguage(input.value);
    if (!language) return;
    if (input.checked) languages.add(language); else languages.delete(language);
    $("lang-status").textContent = `${language.name} ${input.checked ? "added" : "removed"}.`;
    showSelected();
    if (input.checked) picked.querySelector<HTMLElement>(`[data-code="${input.value}"]`)?.scrollIntoView?.({ inline: "nearest", block: "nearest" });
    renderNav();
  });
  picked.addEventListener("click", event => {
    const chip = (event.target as HTMLElement).closest<HTMLButtonElement>("[data-code]");
    if (!chip?.dataset.code) return;
    const index = Array.from(picked.children).indexOf(chip);
    const input = list.querySelector<HTMLInputElement>(`[value="${chip.dataset.code}"]`)!;
    input.click();
    (picked.querySelectorAll("button")[Math.min(index, picked.children.length - 1)] ?? search).focus();
  });
  showSelected();
  function filter(): void {
    let shown = 0;
    const locale = speechLanguage(search.value);
    list.querySelectorAll<HTMLLIElement>("li").forEach((li, i) => {
      li.hidden = LANGUAGES[i] !== locale && !matchesLanguage(LANGUAGES[i], search.value);
      li.querySelector("input")!.tabIndex = !li.hidden && shown === 0 ? 0 : -1;
      if (!li.hidden) shown++;
    });
    list.scrollTop = 0;
    $("lang-empty").hidden = shown > 0;
  }
  filter();
  search.addEventListener("input", filter);
  search.addEventListener("keydown", event => {
    if (event.isComposing || event.repeat || profileBusy) return;
    if (event.key === "ArrowDown" || event.key === "Enter") {
      const results = [...list.querySelectorAll<HTMLInputElement>("li:not([hidden]) input")];
      const code = speechLanguage(search.value)?.code;
      const match = results.find(input => input.value === code)
        ?? (results.length === 1 || event.key === "ArrowDown" ? results[0] : undefined);
      if (!match) return;
      event.preventDefault();
      if (event.key === "ArrowDown") { match.focus(); return; }
      if (!match.checked) match.click();
      else $("lang-status").textContent = "Already selected.";
    } else if (event.key === "Escape" && search.value) event.preventDefault();
    else return;
    search.value = "";
    filter();
  });
  specs.languages = {
    ...languageStep(() => [...languages].map(lang => lang.code)),
    enter: () => { announcement = announceModel(); },
  };
}

// --- 4. Shortcut ------------------------------------------------------------

interface ShortcutCapture {
  lease?: number;
  timer?: number;
  modifier?: string;
  rightAlt?: boolean;
  validating?: boolean;
}
let capture: ShortcutCapture | undefined;
let hotkeySaving = 0;
let shortcutReturn: number | undefined;
/** What the user has done with the key on this page. */
let lesson: "waiting" | "late" | "down" | "latched" | "done" = "waiting";
let lessonTimer: number | undefined;
/** Why the key cannot be heard, if it cannot. */
let keyIssue = "";
/** After this long without a press, the keyboard may not have the key. */
const NO_PRESS_MS = 15_000;
/** A key that is down for longer was tapped, or belongs to a long sentence. */
const LATCH_MS = 2_500;

const hotkeyOf = (): Pick<Settings, "hotkey" | "custom_hotkey" | "factory_modifier"> => ({
  hotkey: current?.hotkey ?? "RightCmd", custom_hotkey: current?.custom_hotkey ?? null, factory_modifier: current?.factory_modifier ?? "Option",
});

function drawKeys(id: string, keys: Keycap[]): void {
  const box = $(id);
  // Keep the key stable across mode changes, save acknowledgements and
  // repeated model status events. Replacing it restarts the entrance effect.
  const shown = box.querySelectorAll("kbd");
  if (shown.length === keys.length && keys.every(({ glyph, label }, i) => shown[i].textContent === glyph + label)) return;
  box.replaceChildren();
  keys.forEach(({ glyph, label }, index) => {
    if (index) {
      const plus = document.createElement("span");
      plus.className = "ob-plus"; plus.textContent = "+"; plus.setAttribute("aria-hidden", "true");
      box.append(plus);
    }
    const key = document.createElement("kbd");
    key.className = "ob-keycap";
    for (const [part, text] of [["glyph", glyph], ["keylabel", label]]) {
      if (!text) continue;
      const span = document.createElement("span");
      span.className = "ob-" + part;
      span.textContent = text;
      key.append(span);
    }
    box.append(key);
  });
}

function drawBoard(hotkey: string): void {
  const board = $("hk-board");
  if (board.dataset.key === hotkey) return;
  board.dataset.key = hotkey;
  const keys = boardRow(hotkey);
  // The row above has no letters: they differ from country to country.
  board.innerHTML = `<div class="ob-board-row">${"<i></i>".repeat(12)}</div><div class="ob-board-row">${keys.map(({ glyph, label, hotkey: id, wide }) =>
    `<i class="${[wide && `is-${wide}`, id === hotkey && "is-key"].filter(Boolean).join(" ")}">${glyph ? `<b>${glyph}</b>` : ""}${label ? `<small>${label}</small>` : ""}</i>`).join("")}</div>`;
}

// --- The key, pressed once before anything is recorded ---

function learn(next: typeof lesson): void {
  lesson = next;
  clearTimeout(lessonTimer);
  if (next === "waiting") lessonTimer = window.setTimeout(() => learn("late"), NO_PRESS_MS);
  if (next === "down" && current?.dictation_mode !== "tap") lessonTimer = window.setTimeout(() => learn("latched"), LATCH_MS);
  if (STEPS[step] !== "shortcut") return;
  $("hk-teach").classList.toggle("is-down", next === "down" || next === "latched");
  setCaptureStatus();
  renderNav();
}

function lessonText(): string {
  const tap = current?.dictation_mode === "tap";
  return lesson === "waiting" ? "Waiting for your key."
    : lesson === "late" ? "No press yet. If your keyboard has no such key, choose another one below."
    : lesson === "down" ? `Keebye would listen now. ${tap ? "Tap again" : "Let go"} when you are done.`
    : lesson === "latched" ? "Still on. After a quick tap Keebye keeps listening. Press the key once more to stop."
    : `That works. Keebye types ${tap ? "after the second tap" : "when you let go"}.`;
}

/** The app reports the key to this page instead of dictating with it. It
 * stops that by itself when the window loses the focus. */
let teaching = false;
async function teach(): Promise<void> {
  if (STEPS[step] !== "shortcut" || capture) return;
  teaching = true;
  try { await invoke("key_lesson", { on: true }); }
  catch (e) { console.warn("keebye onboarding: key lesson unavailable", e); }
}
async function endLesson(): Promise<void> {
  if (!teaching) return;
  teaching = false;
  letGo();
  await quiet("key_lesson", null, { on: false });
}
function letGo(): void {
  if (lesson === "down" || lesson === "latched") learn("waiting");
}

function renderShortcut(): void {
  const settings = hotkeyOf();
  const own = Boolean(capture) || hotkeySaving > 0 || settings.hotkey === "Custom";
  $("hk-board").hidden = own;
  $("hk-keys").hidden = !own;
  drawBoard(settings.hotkey);
  const name = keyName(settings);
  write($("hk-lede"), current?.dictation_mode === "tap" ? `Tap ${name}, then tap it again. Nothing is recorded here.`
    : `Hold ${name} for a moment, then let go. Nothing is recorded here.`);
  if (!capture && !hotkeySaving) drawKeys("hk-keys", keycapsFor(settings));
  $<HTMLButtonElement>("hk-capture").disabled = hotkeySaving > 0;
  document.querySelectorAll<HTMLButtonElement>("#hk-chips button").forEach(chip => {
    chip.disabled = hotkeySaving > 0;
    chip.setAttribute("aria-pressed", String(chip.dataset.hotkey === settings.hotkey));
  });
  const mode = current?.dictation_mode ?? "hold";
  document.querySelectorAll<HTMLInputElement>('input[name="dictation-mode"]').forEach(radio => {
    radio.disabled = hotkeySaving > 0;
    if (!hotkeySaving) radio.checked = radio.value === mode;
  });
  $("hk-altgr").hidden = !isWindows() || settings.hotkey !== "RightOption";
  $("hk-capture").setAttribute("aria-pressed", String(settings.hotkey === "Custom"));
  if (STEPS[step] === "shortcut") {
    backBtn.disabled = hotkeySaving > 0;
    renderNav();
  }
}

/** The one line under the key: `text`, or how the lesson stands. */
function setCaptureStatus(text = keyIssue || lessonText(), saved = !keyIssue && lesson === "done"): void {
  $("hk-teach").classList.toggle("is-saved", saved);
  write($("hk-status"), text);
}

function shortcutIssue(status: HotkeyStatus | null): string {
  if (!status) return "Couldn’t verify this shortcut. Check it in Settings.";
  if (!status.armed) return isWindows() ? "This key isn’t active. Choose another one." : "Keebye could not start to listen for the key.";
  const preset = PRESETS.find(item => item.id === status.armed);
  const active = preset ? formatHotkey({ hotkey: preset.id }) : "Your previous shortcut";
  return `${active} is still active. Try another key.`;
}

// Saving a preference queues a separate listener change. A refused switch
// can leave the old key active. Re-read after events, even superseded ones.
let keyCheck = 0;
let savedKey: string | null = null;
async function checkShortcut(): Promise<void> {
  if (capture || hotkeySaving || STEPS[step] !== "shortcut") return;
  const check = ++keyCheck;
  const status = await quiet<HotkeyStatus | null>("hotkey_status", null);
  const access = !isWindows() && status && !status.armed
    ? await quiet<string>("shortcut_access", "retry") : null;
  if (check !== keyCheck || capture || hotkeySaving || STEPS[step] !== "shortcut") return;
  const repair = $("hk-access");
  const active = hotkeyActive(hotkeyOf(), status);
  repair.hidden = !access || access === "retry";
  if (access === "monitoring") write(repair, "Open Input Monitoring");
  else write(repair, "Allow typing");
  repair.dataset.action = access === "monitoring" ? "monitoring" : "typing";
  keyIssue = access === "monitoring" ? `Turn on ${permissionApp} under Input Monitoring, so that it hears your key.`
    : access === "accessibility" ? "Keebye hears the key only after you let it type for you."
    : access ? "Keebye could not start to listen for the key. It tries again by itself. If this stays, quit and reopen Keebye."
    : active ? "" : shortcutIssue(status);
  if (keyIssue && !access) $<HTMLDetailsElement>("hk-more").open = true;
  if (!keyIssue && savedKey === status?.requested && lesson !== "done") setCaptureStatus("Saved. Press it now to try it.", true);
  else setCaptureStatus();
  renderNav();
}

async function releaseLease(lease: number): Promise<void> {
  try { await invoke("set_hotkey_capture", { active: false, lease }); }
  catch { note("Shortcut recording ended. Dictation will resume shortly."); }
}

async function endCapture(status?: string): Promise<void> {
  const request = capture;
  if (!request) return;
  capture = undefined;
  clearTimeout(request.timer);
  $("hk-teach").classList.remove("is-listening");
  write($("hk-capture"), "Record your own");
  setCaptureStatus(status);
  renderShortcut();
  if (request.lease !== undefined) await releaseLease(request.lease);
  void teach();
}

async function startCapture(): Promise<void> {
  ++keyCheck;
  const request: ShortcutCapture = {};
  capture = request;
  // End before the native 30-second admission lease expires, even when
  // validation stalls. Returning a late lease cannot end a newer capture.
  request.timer = window.setTimeout(() => {
    if (capture === request) void endCapture("Recording timed out. Try again.");
  }, 25_000);
  setCaptureStatus("Preparing shortcut recorder…");
  renderShortcut();
  try {
    await endLesson();
    if (capture !== request) return;
    const lease = await invoke<number>("set_hotkey_capture", { active: true });
    if (!Number.isSafeInteger(lease)) throw new Error("Could not pause dictation. Try again.");
    if (capture !== request) { await releaseLease(lease); return; }
    request.lease = lease;
    $("hk-teach").classList.add("is-listening");
    write($("hk-capture"), "Stop recording");
    $("hk-keys").innerHTML = '<span class="ob-listening">Press your shortcut</span>';
    setCaptureStatus("Escape keeps your current shortcut.");
  } catch (e) {
    if (capture === request) void endCapture(uiError(e));
  }
}

async function saveHotkey(mutate: (s: Settings) => void): Promise<void> {
  ++keyCheck;
  const previous = current;
  const focused = document.activeElement;
  const recorded = Boolean(capture);
  ++hotkeySaving;
  const released = endCapture("Saving…");
  if (!recorded) {
    setCaptureStatus("Saving…");
    renderShortcut();
  }
  await released;
  const saved = await saveChange(mutate);
  --hotkeySaving;
  savedKey = saved && (recorded || previous?.hotkey !== current?.hotkey) ? hotkeyId(hotkeyOf()) : null;
  if (saved) learn("waiting");
  setCaptureStatus(savedKey ? "Checking your key…" : undefined);
  renderShortcut();
  void checkShortcut();
  if (focused instanceof HTMLElement && document.activeElement === document.body && STEPS[step] === "shortcut") {
    focused.focus({ preventScroll: true });
  }
}

async function useChord(request: ShortcutCapture, chord: CustomHotkey): Promise<void> {
  request.validating = true;
  try { await invoke("validate_custom_hotkey", { hotkey: chord }); }
  catch (e) {
    if (capture === request) { request.validating = false; setCaptureStatus(uiError(e)); }
    return;
  }
  if (capture !== request) return;
  await saveHotkey(s => { s.hotkey = "Custom"; s.custom_hotkey = chord; });
}

function wireShortcut(): void {
  const repair = $("hk-access");
  repair.addEventListener("click", async () => {
    if (repair.hidden) return;
    if (repair.dataset.action === "typing") {
      permissionReturn = step;
      checkAgain();
      show(TYPING);
      return;
    }
    try { await invoke("open_input_monitoring"); }
    catch { setCaptureStatus("Open System Settings, then Privacy & Security, then Input Monitoring."); }
  });
  void listen<boolean>("key-lesson", ({ payload }) => {
    if (!teaching || STEPS[step] !== "shortcut" || capture) return;
    if (payload) { keyIssue = ""; learn("down"); }
    else if (lesson === "down" || lesson === "latched") learn("done");
  }).catch(() => { /* Continue works without the lesson. */ });
  // Right Ctrl comes first on Windows, where it is the usual key.
  const offered = isWindows() ? [...PRESETS].sort((a, b) => Number(b.id === "Fn") - Number(a.id === "Fn")) : PRESETS;
  $("hk-chips").innerHTML = offered.map(preset => `<button type="button" class="ob-chip" data-hotkey="${preset.id}" aria-pressed="false">${isWindows() ? formatHotkey({ hotkey: preset.id }) : preset.chip}</button>`).join("");
  $("hk-chips").addEventListener("click", event => {
    const chip = (event.target as HTMLElement).closest<HTMLButtonElement>("button[data-hotkey]");
    if (!chip) return;
    const id = chip.dataset.hotkey as PresetHotkey;
    void saveHotkey(s => { s.hotkey = id; });
  });
  document.querySelectorAll<HTMLInputElement>('input[name="dictation-mode"]').forEach(radio => radio.addEventListener("change", () => {
    if (!radio.checked) return;
    const mode = radio.value as Settings["dictation_mode"];
    void saveHotkey(s => { s.dictation_mode = mode; });
  }));
  const box = $<HTMLButtonElement>("hk-capture");
  box.addEventListener("click", () => {
    if (capture) { void endCapture(); return; }
    // A pointer click in WKWebView can leave focus on the preceding control.
    // Keydown and keyup belong to this button while capture is active.
    box.focus({ preventScroll: true });
    if (document.activeElement === box) void startCapture();
  });
  box.addEventListener("keydown", event => {
    const request = capture;
    if (!request) return;
    if (event.code === "Tab") { endCapture(); return; }
    event.preventDefault(); event.stopPropagation();
    if (event.code === "Escape") { endCapture(`Kept ${formatHotkey(hotkeyOf())}.`); return; }
    if (request.lease === undefined || request.validating || event.repeat) return;
    request.modifier = undefined;
    if (isWindows() && (event.code === "AltRight" || request.rightAlt || event.getModifierState("AltGraph"))) {
      if (event.code === "AltRight") request.rightAlt = true;
      setCaptureStatus("Use Left Alt for shortcuts. Right Alt can type AltGr characters.");
      return;
    }
    const preset = MODIFIER_CODES[event.code];
    if (preset && [event.altKey, event.ctrlKey, event.metaKey, event.shiftKey].filter(Boolean).length <= 1) {
      request.modifier = event.code;
      drawKeys("hk-keys", keycapsFor({ hotkey: preset }));
      return;
    }
    const chord = chordFromEvent(event);
    if (chord) {
      drawKeys("hk-keys", keycapsFor({ hotkey: "Custom", custom_hotkey: chord }));
      void useChord(request, chord);
      return;
    }
    if (!/^(Control|Shift|Alt|Meta)/.test(event.code)) setCaptureStatus("Try a suggested key or combine a modifier with a letter.");
  });
  box.addEventListener("keyup", event => {
    if (capture && event.code === "AltRight") capture.rightAlt = false;
    if (!capture?.modifier || event.code !== capture.modifier) return;
    const id = MODIFIER_CODES[capture.modifier];
    void saveHotkey(s => { s.hotkey = id; });
  });
  box.addEventListener("blur", () => endCapture());
  window.addEventListener("blur", () => { void endCapture(); letGo(); });
  window.addEventListener("pagehide", () => void endCapture());
  specs.shortcut = {
    ready: () => !capture && hotkeySaving === 0,
    label: () => returnLabel(shortcutReturn),
    // The key is the thing to press here, not Continue.
    passes: () => lesson !== "done",
    enter: () => { keyIssue = ""; learn("waiting"); renderShortcut(); void teach(); void checkShortcut(); },
    leave: () => { shortcutReturn = undefined; ++keyCheck; clearTimeout(lessonTimer); void endCapture(); void endLesson(); },
  };
}

// --- First dictation -----------------------------------------------------

let practice: PracticeExample[] = [];
let exampleIndex = 0;
const practicePanel = document.querySelector('[data-step="try"]')!;

function practiceStatus(text: string): void {
  const status = $("try-cheer");
  status.textContent = text;
  // Feedback can wrap below the field at high zoom. Keep keyboard focus
  // in the editor and leave the page alone if the user has moved on.
  if (text && document.activeElement === $("try-field")) {
    status.scrollIntoView?.({ block: "nearest", inline: "nearest" });
  }
}

function showPracticeResult(celebrate: boolean): void {
  practicePanel.classList.toggle("is-celebrating", celebrate);
  practiceStatus(celebrate ? "Your words are here. Try another sentence." : "");
}

function showExample(): void {
  const item = practice[exampleIndex];
  const example = $("try-example");
  showRibbon(item);
  if (example.lang === item.lang && example.textContent === item.text) return;
  if (practicePanel.classList.contains("is-celebrating")) showPracticeResult(false);
  $("try-label").textContent = `Try saying in ${speechLanguage(item.lang)?.name}`;
  example.lang = item.lang;
  example.textContent = item.text;
  if (prefersMotion()) example.animate?.([{ opacity: 0 }, { opacity: 1 }], { duration: 220 });
}

function wireTry(): void {
  const field = $<HTMLTextAreaElement>("try-field");
  const another = $<HTMLButtonElement>("try-another");
  const status = $("try-cheer");
  const labels = { recording: "Listening…", transcribing: "Transcribing…", injecting: "Inserting text…" };
  let phase: keyof typeof labels | undefined;
  let received = false;
  let leaving = false;
  let timer: number;
  /** Why the last try brought no words. It stays until the next one. */
  let trouble = "";
  const tell = () => { if (trouble) { showPracticeResult(false); status.dataset.trouble = ""; practiceStatus(trouble); } };
  function forget(): void { trouble = ""; delete status.dataset.trouble; $("try-mic").hidden = true; }
  const hasText = () => Boolean(field.value.trim());
  const label = () => hasText() ? "Continue" : "Skip for now";
  another.addEventListener("click", () => {
    if (STEPS[step] !== "try" || phase || field.disabled || !practice.length) return;
    exampleIndex = (exampleIndex + 1) % practice.length;
    showExample();
    field.focus();
  });
  function release(completed = false): void {
    if (!phase) return;
    clearTimeout(timer);
    phase = undefined;
    leaving = false;
    delete status.dataset.waiting;
    another.disabled = backBtn.disabled = false;
    showPracticeResult(completed && received && hasText());
    tell();
    renderNav();
  }
  // Only protect a paste that began in this field. Never redirect a user's
  // focus, and release the controls even if a native completion event is lost.
  void listen<{ state: string; destination?: string }>("pill-state", ({ payload }) => {
    const state = payload?.state;
    if (state === phase) return;
    if (state === "recording") {
      release();
      if (STEPS[step] !== "try" || field.disabled || document.activeElement !== field || !document.hasFocus()
          || (payload.destination && payload.destination !== "english")) return;
      received = false;
      forget();
    } else if (!phase) return;
    else if (state !== "transcribing" && state !== "injecting") { release(state === "idle"); return; }
    phase = state;
    clearTimeout(timer);
    timer = window.setTimeout(() => release(), 5000);
    another.disabled = backBtn.disabled = true;
    practicePanel.classList.remove("is-celebrating");
    status.dataset.waiting = "true";
    if (!leaving) practiceStatus(labels[phase] + " Esc to use controls.");
    renderNav();
  }).catch(() => { /* Keep practice editable on an older event bridge. */ });
  window.addEventListener("blur", () => release());
  field.addEventListener("blur", () => release());
  field.addEventListener("keydown", event => {
    if (!phase || event.isComposing) return;
    // With the buttons disabled a single Tab would leave the webview and
    // lose the paste target. A second Tab deliberately resumes navigation.
    if (event.key === "Escape") release();
    else if (event.key === "Tab") {
      if (leaving && !event.repeat) { release(); return; }
      event.preventDefault();
      leaving = true;
      practiceStatus("Press Tab again to leave before the text arrives.");
    }
  });
  for (const name of ["session-error", "inject-refused", "inject-fallback"]) {
    void listen<{ message?: string; reason?: string; rest?: boolean } | null>(name, ({ payload }) => {
      if (STEPS[step] !== "try" || field.disabled) return;
      trouble = name === "inject-fallback"
        ? `${payload?.rest ? "The rest of your words is" : "Your words are"} on the clipboard. Press ${isWindows() ? "Ctrl+V" : "⌘V"} to paste ${payload?.rest ? "it" : "them"} here.`
        : payload?.message || payload?.reason || "Your words did not arrive. Try once more.";
      $("try-mic").hidden = !/microphone/i.test(trouble);
      if (!phase) tell();
    }).catch(() => { /* The pill shows the message too. */ });
  }
  $("try-mic").addEventListener("click", () => {
    if (phase) return;
    permissionReturn = step;
    checkAgain();
    show(MICROPHONE);
  });
  field.addEventListener("input", event => {
    if (field.disabled) return;
    if (phase) {
      if (phase === "injecting" && !(event as InputEvent).inputType?.startsWith("delete")) received = true;
      return;
    }
    // Typing or correcting a phrase is allowed, but only a native insertion
    // into the focused practice field earns a dictation confirmation.
    if (practicePanel.classList.contains("is-celebrating")) showPracticeResult(false);
    if (nextBtn.textContent !== label()) renderNav();
  });
  specs.try = {
    label,
    ready: () => !phase,
    passes: () => !hasText(),
    enter: () => {
      forget();
      showPracticeResult(false);
      void showSpeechReadiness(true);
      void planModel().then(() => showSpeechReadiness());
    },
    leave: release,
  };
}

// --- 5. Setup ---------------------------------------------------------------

interface SystemProfile {
  chip: string;
  memory_gb: number | null;
  cores: number | null;
  recommended: { engine: string; label: string; size_mb: number; reason: string };
}
const ENGINES: Record<string, { label: string; size_mb: number }> = {
  parakeet_int8: { label: "Parakeet, fast and accurate on-device speech", size_mb: 671 },
  parakeet_int8_202612: { label: "Parakeet · December 2026", size_mb: 660 },
  parakeet_fp32: { label: "Parakeet full precision", size_mb: 2550 },
  canary: { label: "Canary, multilingual with translation", size_mb: 1029 },
  canary_202612: { label: "Canary · December 2026", size_mb: 1050 },
  native: { label: "Apple Speech, built into macOS", size_mb: 0 },
  cloud: { label: "Each dictation is sent to Keebye's servers and a speech provider. You need an internet connection.", size_mb: 0 },
};
const LLM_SIZE_MB = 1282;
// Keep the December build's 1.05 GB estimate consistent with Settings.
const gbDigits = (model: string) => model === "canary_202612" ? 2 : 1;
// Keep transfer rows and retry buttons consistent on first setup and resume.
const downloadNames: Record<string, string> = {
  parakeet_int8: "Parakeet Standard",
  parakeet_int8_202612: ENGINES.parakeet_int8_202612.label,
  parakeet_fp32: "Parakeet Max",
  canary: "Canary",
  canary_202612: ENGINES.canary_202612.label,
  native: "Apple Speech",
  cloud: "Cloud",
};
const CLOUD_UNAVAILABLE = "Cloud dictation is unavailable. Choose an on-device engine in Settings → Speech.";

const APPLE_UNAVAILABLE = "Apple Speech needs macOS. Choose Parakeet in Settings → Speech.";
const unsupported = (model?: string) => isWindows() && model === "native";
const needsChoice = (model?: string, issue?: string) => model === "cloud" || unsupported(model) || Boolean(issue);

interface ModelStatus { model?: string; status?: string; pct?: number; message?: string; reason?: "configuration" | "missing" }
// Older clients returned these errors without a reason. Keep ordinary missing
// files and transfer failures retryable, even on an engine with a paid plan.
const legacyIssues = new Set([
  "English translation needs Canary access. Turn off translation or check your plan.",
  "Choose a supported spoken language in Settings.",
  "Choose a non-English source or turn off translation.",
]);
function speechIssue({ status, reason, message, model }: ModelStatus): string | undefined {
  if (status !== "error" || needsChoice(model)) return;
  if (reason === "configuration") return message || "Check your speech language and plan in Settings → Speech.";
  if (!reason && message && legacyIssues.has(message)) return message;
}
interface SetupAuth {
  session_revision?: number;
  authenticated?: boolean;
  user?: { email: string } | null;
  capabilities?: { localLlm?: boolean; cloudStt?: boolean };
  premium_verification_required?: boolean;
}
const canUsePolish = (auth: SetupAuth): boolean =>
  Boolean(auth.authenticated && auth.capabilities?.localLlm && !auth.premium_verification_required);
let accountRevision = -1;
function accountOf(auth: SetupAuth): string | undefined {
  if (auth.session_revision !== undefined) accountRevision = Math.max(accountRevision, auth.session_revision);
  if (!auth.authenticated) return;
  return auth.session_revision === undefined ? auth.user?.email ?? "" : String(auth.session_revision);
}
interface SetupState { account?: string; profile: SystemProfile; localLlm: boolean; cloudStt: boolean; dictModel: string | null; dictReady: boolean; dictProgress?: number; llmReady: boolean; issue?: string }
let setup: SetupState | null = null;
let setupGeneration = 0;
let checkingSetup = false;
let savingSetup = false;
let pickedCleanup = false;
/** Keep the speech selection the user saw when they picked a replacement. */
let pickedEngine: { engine: string; from?: Settings } | null = null;

/** The engine already in settings, if it is one this step knows. */
const knownEngine = (model?: string): string | null => model && Object.prototype.hasOwnProperty.call(ENGINES, model) ? model : null;
const savedEngine = (): string | null => knownEngine(current?.stt_engine);

/**
 * The engine this step shows and downloads: the one the user picked, else the
 * effective model (which can differ from a saved Pro preference), else the
 * recommendation. Showing a Free fallback does not replace a Pro preference.
 */
function shownEngine(): { engine: string; label: string; size_mb: number; reason: string; ready: boolean; pct?: number; issue?: string } {
  const { recommended } = setup!.profile;
  const engine = pickedEngine?.engine ?? setup!.dictModel ?? recommended.engine;
  const issue = engine === setup!.dictModel ? setup!.issue : undefined;
  if (issue) return { engine, label: downloadNames[engine], size_mb: 0, ready: false, issue, reason: issue };
  if (unsupported(engine)) return { engine, label: "Apple Speech needs macOS.", size_mb: 0,
    reason: "Choose Parakeet to dictate on this PC.", ready: false };
  // Cloud has no on-device fallback. Only a deliberate pick can change it.
  if (engine === "cloud") return setup!.cloudStt
    ? { engine, ...ENGINES.cloud, reason: "", ready: true }
    : { engine, label: "Cloud dictation is unavailable.", size_mb: 0, ready: false,
        reason: "Choose an on-device engine here or in Settings → Speech." };
  const ready = engine === setup!.dictModel && setup!.dictReady;
  const pct = !ready && engine === setup!.dictModel ? setup!.dictProgress : undefined;
  if (engine === recommended.engine) return { ...recommended, ready, pct };
  return { engine, ...ENGINES[engine], reason: "", ready, pct };
}

function fallbackProfile(): SystemProfile {
  const saved = savedEngine();
  const engine = saved && !needsChoice(saved) ? saved : "parakeet_int8";
  return { chip: isWindows() ? "Your PC" : "Your Mac", memory_gb: null, cores: null, recommended: { engine, ...ENGINES[engine], reason: "" } };
}

const setupEvents = ["settings-changed", "auth-state-changed", "model-status"] as const;
// A profile request runs hardware probes. auth_get_state also starts a network
// refresh. Reuse these reads across model notifications, including in flight.
// Consent before a queued download always rechecks the native account.
let setupAuth: Promise<SetupAuth> | undefined;
let setupProfile: Promise<Partial<SystemProfile> | null> | undefined;

/** The look back when the window comes to the front. Continue stays usable meanwhile, for the click that brought it there, and waits. */
let setupLook: Promise<void> | undefined;

async function loadSetup(event?: typeof setupEvents[number], account?: SetupAuth, quietly = false): Promise<void> {
  const generation = ++setupGeneration;
  if (!quietly) { checkingSetup = true; renderNav(); }
  const fallback = fallbackProfile();
  if (!setupProfile || !event || event === "settings-changed") {
    setupProfile = quiet<Partial<SystemProfile> | null>("system_profile", null);
  }
  if (!setupAuth || !event || event === "auth-state-changed") {
    setupAuth = account ? Promise.resolve(account) : quiet<SetupAuth>("auth_get_state", {});
  }
  const [raw, auth, dict, llm, settings] = await Promise.all([
    setupProfile,
    setupAuth,
    quiet<ModelStatus>("effective_model_status", {}),
    quiet<{ status?: string }>("llm_model_status", {}),
    quiet<Settings | undefined>("get_settings", current),
  ]);
  if (generation !== setupGeneration) return;
  checkingSetup = false;
  const owner = accountOf(auth);
  downloadAuth = auth;
  if (setup && setup.account !== owner) {
    // Uncommitted picks from one account do not authorize another account.
    pickedCleanup = false;
    pickedEngine = null;
  } else if (pickedEngine?.from && settings
      && (isCanary(pickedEngine.from.stt_engine) || isCanary(settings.stt_engine))
      && !sameSpeechSelection(pickedEngine.from, settings)) {
    // Replaying an older pick could turn off a new translation or put it
    // on the wrong build, even after a failed save refreshed current.
    pickedEngine = null;
  }
  current = settings;
  let recommended = unsupported(raw?.recommended?.engine)
    ? fallback.recommended : { ...fallback.recommended, ...(raw?.recommended ?? {}) };
  const issue = speechIssue(dict);
  if (issue && !recommended.engine.startsWith("parakeet_")) {
    recommended = { engine: "parakeet_int8", label: downloadNames.parakeet_int8, size_mb: ENGINES.parakeet_int8.size_mb, reason: "" };
  }
  if (isWindows() && recommended.engine === "parakeet_int8" && /\b(?:Mac|macOS|Apple)\b/i.test(recommended.reason)) {
    recommended.reason = "The compact model uses less memory than full precision.";
  }
  if (!raw?.recommended?.size_mb && ENGINES[recommended.engine]) recommended.size_mb = ENGINES[recommended.engine].size_mb;
  setup = {
    account: owner,
    profile: {
      chip: raw?.chip && raw.chip !== "Unknown" ? raw.chip : fallback.chip,
      memory_gb: typeof raw?.memory_gb === "number" ? raw.memory_gb : null,
      cores: typeof raw?.cores === "number" ? raw.cores : null,
      recommended,
    },
    localLlm: canUsePolish(auth),
    cloudStt: Boolean(auth?.authenticated && auth.capabilities?.cloudStt)
      && !(dict.model === "cloud" && dict.status === "error"),
    dictModel: knownEngine(dict.model) ?? savedEngine(),
    issue,
    dictReady: dict.status === "ready",
    dictProgress: dict.status === "downloading" ? dict.pct ?? 0 : undefined,
    llmReady: llm.status === "ready",
  };
  if (!setup.localLlm) pickedCleanup = false;
  if (!pickedCleanup) {
    $<HTMLInputElement>("setup-cleanup").checked = setup.localLlm && current?.polish_mode === "local_llm";
  }
  renderSetup();
}

function renderSetup(): void {
  if (!setup) return;
  const { profile, localLlm, llmReady } = setup;
  $("mac-chip").textContent = profile.chip;
  $("mac-memory").textContent = profile.memory_gb ? `${profile.memory_gb} GB memory` : "";
  $("mac-cores").textContent = profile.cores ? `${profile.cores} cores` : "";
  const shown = shownEngine();
  const translating = !shown.issue && current?.stt_engine === shown.engine && current.translate_to_english && canTranslate(current);
  const source = translating ? speechLanguage(current?.stt_language) : undefined;
  $("setup-dictation-label").textContent = shown.label;
  $("setup-dictation-reason").textContent = source
    ? `Speak in ${source.name}. Keebye writes in English.` : shown.reason;
  const cloud = shown.engine === "cloud";
  $("setup-dictation-size").textContent = needsChoice(shown.engine, shown.issue) ? (shown.ready ? "No download" : "Unavailable")
    : shown.ready ? "Ready" : shown.pct !== undefined ? "Downloading"
    : shown.size_mb ? formatBytes(shown.size_mb * MB, gbDigits(shown.engine)) : "No download";
  // The choice of where dictation runs is shown only when there is a choice.
  $("setup-where").hidden = !setup.cloudStt;
  for (const radio of document.querySelectorAll<HTMLInputElement>('input[name="setup-where"]')) {
    radio.checked = (radio.value === "cloud") === cloud;
    radio.disabled = savingSetup || (radio.value === "cloud" && !setup.cloudStt);
  }
  const use = $<HTMLButtonElement>("setup-use-recommended");
  use.disabled = savingSetup;
  // Only offer the dictation-only fallback when translation needs recovery.
  use.hidden = translating || (cloud && shown.ready) || shown.engine === profile.recommended.engine || !profile.recommended.label;
  use.textContent = `Use ${profile.recommended.label}`;
  const reason = $("setup-recommended-reason");
  const explanation = shown.issue && current?.translate_to_english
    ? "Choosing Parakeet turns off English translation. It types in the language you speak."
    : profile.recommended.reason;
  reason.hidden = use.hidden || !explanation;
  reason.textContent = reason.hidden ? "" : explanation;
  const cleanup = $<HTMLInputElement>("setup-cleanup");
  $("setup-cleanup-row").hidden = Boolean(shown.issue);
  cleanup.disabled = savingSetup || !localLlm;
  $("setup-cleanup-size").textContent = llmReady ? "Ready" : formatBytes(LLM_SIZE_MB * MB);
  $("setup-cleanup-note").textContent = localLlm ? "" : "Included with Pro.";
  if (STEPS[step] === "setup") {
    showRibbon(practiceExample(current, shown.engine));
    backBtn.disabled = savingSetup;
    renderNav();
  }
}

function needsDownload(): { dictation: boolean; cleanup: boolean } {
  if (!setup) return { dictation: false, cleanup: false };
  const shown = shownEngine();
  return {
    dictation: !shown.ready && shown.pct === undefined && shown.size_mb > 0,
    cleanup: $<HTMLInputElement>("setup-cleanup").checked && !setup.llmReady,
  };
}

/** Where the page for another speech model was opened from. Back returns there. */
let setupFrom: number | undefined;
function openSetup(): void {
  setupFrom = step;
  go(STEPS.indexOf("setup"));
}

function wireSetup(): void {
  $("setup-cleanup").addEventListener("change", () => { pickedCleanup = true; renderNav(); });
  for (const radio of document.querySelectorAll<HTMLInputElement>('input[name="setup-where"]')) {
    radio.addEventListener("change", () => {
      if (!setup || radio.disabled || !radio.checked) return;
      // Leaving the cloud returns to the on-device engine saved before, else
      // the recommendation for this machine.
      const saved = savedEngine();
      const local = saved && !needsChoice(saved) ? saved : setup.profile.recommended.engine;
      pickedEngine = { engine: radio.value === "cloud" ? "cloud" : local, from: current };
      renderSetup();
    });
  }
  $("setup-use-recommended").addEventListener("click", () => {
    if (!setup || savingSetup || $("setup-use-recommended").hidden) return;
    pickedEngine = { engine: setup.profile.recommended.engine, from: current };
    renderSetup();
    nextBtn.focus();
  });
  specs.setup = {
    ready: () => setup !== null && !savingSetup && !checkingSetup,
    label: () => {
      const shown = setup && shownEngine();
      if (shown && needsChoice(shown.engine, shown.issue) && !shown.ready) return "Set up later";
      const need = needsDownload();
      return need.dictation && need.cleanup ? "Download models" : need.dictation || need.cleanup ? "Download model" : "Continue";
    },
    enter: () => { void loadSetup(); },
    leave: () => {
      ++setupGeneration;
      setupAuth = setupProfile = undefined;
    },
    next: async () => {
      const said = nextBtn.textContent;
      await setupLook;
      // What was found may ask for another button than the one that was clicked.
      if (!setup || savingSetup || checkingSetup || STEPS[step] !== "setup" || nextBtn.textContent !== said) return;
      const shown = shownEngine();
      if (needsChoice(shown.engine, shown.issue) && !shown.ready) {
        go(STEPS.indexOf("done"));
        return;
      }
      const cleanup = $<HTMLInputElement>("setup-cleanup");
      const usePolish = setup.localLlm && cleanup.checked;
      const polish = usePolish ? "local_llm" : "rule_based";
      // Persist both choices together before requesting either download.
      // A disabled switch does not overwrite a retained Pro preference.
      // Compare against a fresh read even when the choice matches the last
      // snapshot. An unobserved switch to Cloud must never pass as local.
      const explicitEngine = pickedEngine !== null || !savedEngine();
      const lastSelection = current;
      const lastPolish = current?.polish_mode;
      const canPolish = setup.localLlm;
      // A transfer observed in Settings can finish before the Downloads
      // rows exist. A failed transfer leaves no native progress snapshot.
      const handover = shown.pct === undefined ? null : new Map<string, Partial<Download>>();
      restoring = handover;
      savingSetup = true;
      renderSetup();
      const saved = await saveChange(s => {
        const checkSpeech = !explicitEngine || isCanary(s.stt_engine) || isCanary(lastSelection?.stt_engine);
        if ((checkSpeech && lastSelection && !sameSpeechSelection(s, lastSelection))
          || (canPolish && !pickedCleanup && s.polish_mode !== lastPolish)) {
          throw new Error("Speech settings changed in another window. Review the current choices.");
        }
        const changeEngine = explicitEngine && s.stt_engine !== shown.engine;
        const changePolish = canPolish && s.polish_mode !== polish;
        if (!changeEngine && !changePolish) return false;
        if (changeEngine) selectSpeechEngine(s, shown.engine);
        if (changePolish) s.polish_mode = polish;
      });
      restoring = null;
      savingSetup = false;
      if (saved) {
        setup.dictModel = shown.engine;
        setup.issue = shown.issue;
        setup.dictReady = shown.ready;
        setup.dictProgress = shown.pct;
        pickedEngine = null;
        pickedCleanup = false;
        cleanup.checked = usePolish;
      }
      renderSetup();
      if (!saved) {
        void loadSetup();
        return;
      }
      if (STEPS[step] !== "setup" || checkingSetup || cleanup.checked !== usePolish) return;
      if (shown.engine === "cloud" && !setup.cloudStt) return;
      const need = needsDownload();
      // On Back, load what is currently saved instead of replaying this pick.
      pickedCleanup = false;
      pickedEngine = null;
      const update = handover?.get(shown.engine);
      planJustChosen = update ? "live" : handover ? "observed" : "requested";
      planDownloads([
        { id: "dictation", model: shown.engine, title: "Dictation", name: downloadNames[shown.engine] ?? shown.label,
          size: shown.size_mb * MB, pct: shown.pct, state: shown.pct !== undefined ? "downloading" : need.dictation ? "waiting" : "ready",
          ...update },
        ...(usePolish
          ? [{ id: "cleanup" as const, model: "local_llm", title: "Cleanup", name: "Local AI polish", size: LLM_SIZE_MB * MB, state: (need.cleanup ? "waiting" : "ready") as DownloadState }]
          : []),
      ], setup.account, current);
      go(STEPS.indexOf("download"));
    },
  };
}

// --- 6. Downloads -----------------------------------------------------------

// Only an explicit user action can move a missing model into the queue.
type DownloadState = "missing" | "waiting" | "downloading" | "ready" | "error";
interface Download {
  id: "dictation" | "cleanup";
  model: string;
  title: string;
  name: string;
  size: number;
  state: DownloadState;
  bytes?: number;
  total?: number;
  pct?: number;
  message?: string;
  issue?: string;
  meter?: RateMeter;
  accepting?: Promise<void>;
  revision?: number;
}
interface ProgressPayload { pct?: number; bytes?: number; total?: number; model?: string; done?: boolean }

let downloads: Download[] = [];
let active: Download | null = null;
let progressRevision = 0;
let planRead = 0;
let planJustChosen: "live" | "observed" | "requested" | undefined;
// Reuse the last confirmed snapshot on foreground. auth_get_state would
// trigger another network refresh. Queued premium work checks access again.
let downloadAuth: SetupAuth | undefined;
// Tagged events can arrive after an individual status read but before
// account and settings reads settle. Retain only the newest update per model.
let restoring: Map<string, Partial<Download>> | null = null;

// This identity is in-memory only. A resumed step can observe a transfer,
// but only the same active session and plan can retain a queued request.
let plan: { account?: string; engine?: string; polish?: string } = {};
function samePlan(account: string | undefined, settings?: Settings): boolean {
  return account === plan.account && settings !== undefined
    && settings.stt_engine === plan.engine && settings.polish_mode === plan.polish;
}

function planDownloads(list: Download[], account: string | undefined, settings?: Settings): void {
  plan = { account, engine: settings?.stt_engine, polish: settings?.polish_mode };
  ++progressRevision;
  downloads = list.map(item => ({ ...item, meter: createRateMeter() }));
  active = downloads.find(item => item.state === "downloading") ?? null;
  $("dl-list").hidden = false;
  $("dl-list").innerHTML = downloads.map(item => `
    <li class="dl-row" data-model="${item.id}">
      <div class="dl-head"><strong>${item.title}</strong><span class="dl-name" id="dl-${item.id}-name"></span><span class="dl-pct tabular"></span><span class="dl-check" aria-hidden="true"><span class="glyph g-check" aria-hidden="true"></span></span></div>
      <div class="dl-bar" role="progressbar" aria-label="${item.title} download" aria-describedby="dl-${item.id}-name" aria-valuemin="0" aria-valuemax="100" aria-valuenow="0"><span></span></div>
      <div class="dl-meta tabular"><span class="dl-bytes"></span><span class="dl-speed"></span><span class="dl-eta"></span></div>
      <button type="button" class="dl-retry" aria-label="Try again, ${item.id} download" aria-describedby="dl-${item.id}-name" hidden>Try again</button>
    </li>`).join("");
  downloads.forEach(item => {
    row(item).querySelector(".dl-name")!.textContent = item.name;
    row(item).querySelector(".dl-retry")!.addEventListener("click", () => {
      if (item.state !== "missing" && item.state !== "error") return;
      if (needsChoice(item.model, item.issue)) {
        go(STEPS.indexOf("setup"));
        return;
      }
      again(item);
    });
    renderDownload(item);
  });
  startNext();
}

/** Only after a press on Download, Try again or Continue. */
function again(item: Download): void {
  if (item.state !== "missing" && item.state !== "error") return;
  item.state = "waiting"; item.message = undefined; item.meter = createRateMeter();
  item.bytes = item.pct = item.total = undefined;
  renderDownload(item);
  if (!active) startNext();
}

const row = (item: Download) => document.querySelector<HTMLElement>(`#dl-list [data-model="${item.id}"]`)!;

// A planned or completed download may refer to a different engine or account.
// Check the effective model and actual access. A model can finish downloading
// after microphone access was revoked, dictation was paused or sign-out began.
let readinessGeneration = 0;
interface Availability { available: boolean; reason: string }

function accessHint(reason: string): string {
  switch (reason) {
    case "secure_input": return "Secure input is on. Leave the password field or close the security prompt to resume.";
    case "insertion": return "macOS is blocking text insertion. Review the apps Keebye can control.";
    case "permissions": return isWindows() ? "Allow desktop apps to use your microphone in Windows Settings."
      : "Check microphone and typing permissions before dictating.";
    case "shortcut": return isWindows() ? "Your key does not work here. Choose another one, then try again." : "Keebye cannot hear your key yet.";
    case "disabled": return "Dictation is paused. Choose Enable Dictation in the Keebye menu.";
    case "signed_out": return "Sign in from Account on the dashboard to start dictating.";
    case "busy": return "Finish the current dictation first.";
    default: return "Keebye couldn’t check access. Review permissions on the dashboard.";
  }
}

async function checkAvailability(): Promise<Availability> {
  const live = await quiet<Availability | null>("dictation_availability", null);
  if (typeof live?.available === "boolean") return live;
  const permissions = await checkPermissions(isWindows()).catch(() => null);
  if (!permissions) return { available: false, reason: "unknown" };
  const granted = permissions.microphone && (isWindows() || permissions.accessibility);
  if (granted && permissions.scope === "blocked") return { available: false, reason: "insertion" };
  return { available: granted, reason: granted ? "ready" : "permissions" };
}
async function showSpeechReadiness(entering = false, change?: Availability): Promise<void> {
  const page = STEPS[step];
  if (page !== "try" && page !== "done") return;
  const generation = ++readinessGeneration;
  if (entering) renderSpeechReadiness(page, { status: "checking" }, current);
  const [model, settings, access, keyStatus] = await Promise.all([
    quiet<ModelStatus>("effective_model_status", {}),
    quiet<Settings | undefined>("get_settings", current),
    change?.available === false ? change : checkAvailability(),
    change?.available === false ? null : quiet<HotkeyStatus | null>("hotkey_status", null),
  ]);
  if (generation !== readinessGeneration || page !== STEPS[step]) return;
  const keyIssue = access.available && model.status === "ready" && (!settings || !hotkeyActive(settings, keyStatus))
    ? shortcutIssue(keyStatus) : "";
  renderSpeechReadiness(page, model, settings, access, keyIssue);
}

function renderSpeechReadiness(page: "try" | "done", model: ModelStatus, settings?: Settings, access?: Availability, keyIssue = ""): void {
  const unavailable = unsupported(model.model ?? settings?.stt_engine);
  const issue = speechIssue(model);
  const field = $<HTMLTextAreaElement>("try-field");
  const active = document.activeElement;
  // Recording and injection both report busy. Never disable their paste target.
  if (page === "try" && !field.disabled && access?.reason === "busy") return;
  const blocked = keyIssue ? "shortcut" : access && !access.available ? access.reason || "unknown" : undefined;
  const permission = blocked === "permissions" || blocked === "insertion";
  const shortcut = blocked === "shortcut";
  const recover = $(page + "-recover");
  const cloud = model.model === "cloud" && model.status === "error";
  // The speech model has its own row, with its own button, if it is the one in use.
  const item = speechRow();
  const fetchable = Boolean(item) && !blocked && !issue && !unavailable && !cloud && model.status !== "ready" && model.status !== "checking"
    && item!.state !== "ready" && (!model.model || item!.model === model.model);
  const absentHere = !blocked && !issue && !unavailable && model.status === "error";
  recover.hidden = blocked ? !(permission || shortcut) : !issue && !unavailable && !cloud && !(page === "try" && absentHere && !fetchable);
  recover.dataset.action = permission ? "permissions" : shortcut ? "shortcut" : "setup";
  recover.textContent = permission ? "Review permissions" : shortcut ? (isWindows() ? "Choose a shortcut" : "Review shortcut") : "Choose a speech model";
  const ready = !blocked && !unavailable && model.status === "ready";
  const checking = model.status === "checking";
  const busy = !blocked && model.status === "downloading";
  const key = formatHotkey(settings ?? hotkeyOf());
  const tap = settings?.dictation_mode === "tap";
  const help = blocked ? keyIssue || accessHint(blocked) : issue ? issue : unavailable ? APPLE_UNAVAILABLE
    : checking ? "Checking dictation…"
    : model.model === "cloud" && !ready ? model.message || CLOUD_UNAVAILABLE
    : busy ? "Your speech model is downloading. You can dictate when it’s ready."
    : model.status === "error" ? "Dictation needs a speech model on this computer. You can also get it later in Settings, under Speech."
    : "Keebye couldn’t check dictation. Check your model in Settings → Speech.";
  if (page === "try") {
    const engine = model.model ?? settings?.stt_engine;
    if (ready) {
      const options = practiceExamples(settings, engine);
      if (practice.length !== options.length || options.some((item, i) =>
        item.lang !== practice[i].lang || item.text !== practice[i].text)) exampleIndex = 0;
      practice = options;
      showExample();
    } else if (practicePanel.classList.contains("is-celebrating")) {
      // Showing a hidden step restarts its CSS animations. Only a fresh
      // insertion should play the success cue when the editor returns.
      showPracticeResult(false);
    }
    $("try-wait").hidden = $("try-choose").hidden = !fetchable;
    $("try-model").hidden = ready;
    $("try-model").textContent = ready ? "" : busy ? "Your speech model is downloading. Practice opens by itself when it is here."
      : absentHere && !cloud ? "Dictation needs a speech model on this computer." : help;
    const how = tap ? `Tap ${key}, speak, then tap it again.` : `Hold ${key}, speak, then let go.`;
    const context = isCanary(engine) && settings?.stt_engine === engine && settings.translate_to_english && canTranslate(settings)
      ? " Canary writes in English." : engine === "native" ? " Use your Mac’s speech language."
      : engine === "cloud" ? " Cloud dictation sends audio for processing." : "";
    $("try-how").textContent = ready ? how + context : "";
    $("try-practice").hidden = field.disabled = !ready;
    if (ready && (active === $("t-try") || active === recover)) field.focus({ preventScroll: true });
    if (!ready && active && (active === recover || $("try-practice").contains(active))) {
      (recover.hidden ? $("t-try") : recover).focus();
    }
    return;
  }
  if (active === recover && recover.hidden) $("t-done").focus({ preventScroll: true });
  if (landedReady !== ready) { landedReady = ready; renderNav(); }
  $("t-done").textContent = ready ? (landed ? "You’re set." : "Now in your own app") : blocked === "busy" ? "Dictation in progress"
    : shortcut ? "Shortcut unavailable" : blocked ? "Dictation paused" : checking ? "Checking dictation"
    : busy ? "Almost ready" : "Finish setup later";
  $("done-keys").hidden = $("done-status").hidden = !ready;
  $("done-draft").hidden = !ready || !landed;
  $("done-wait").hidden = !fetchable;
  if (ready) drawKeys("done-keys", keycapsFor(settings ?? hotkeyOf()));
  const name = keyName(settings ?? hotkeyOf());
  const instructions = landed ? `${tap ? `Tap ${name}` : `Hold ${name}`} wherever you write, and speak.`
    : `Open a note, a mail or a chat and click where you write. Then ${tap ? `tap ${name}, speak, and tap it again.` : `hold ${name} and speak.`}`;
  const polishFailed = downloads.some(item => item.id === "cleanup" && item.state === "error");
  $("done-how").textContent = ready
    ? instructions + (polishFailed ? " Standard cleanup is on. Retry local AI polish in Settings → Speech." : "")
    : help;
}

function updateDownloadGuide(): void {
  if (STEPS[step] !== "download") return;
  const blocked = downloads.find(item => needsChoice(item.model, item.issue) && item.state === "error");
  if (blocked) {
    $("t-download").textContent = "Choose a speech engine";
    $("dl-help").textContent = blocked.issue || (unsupported(blocked.model) ? APPLE_UNAVAILABLE : CLOUD_UNAVAILABLE);
    renderNav();
    return;
  }
  const dictation = downloads.find(item => item.id === "dictation")?.state;
  const complete = downloads.every(item => item.state === "ready");
  const failed = downloads.some(item => item.state === "error");
  const missing = downloads.filter(item => item.state === "missing").length;
  const one = downloads.length === 1;
  $("t-download").textContent = complete ? `Your ${one ? "model is" : "models are"} ready`
    : failed ? "Your download stopped" : missing > 1 ? "Choose your downloads" : missing ? "Download your model" : `Downloading your ${one ? "model" : "models"}`;
  $("dl-help").textContent = complete ? "Try your first dictation on the next screen."
    : dictation === "error" ? "Try again here or finish later in Settings → Speech. You need a speech model to dictate."
    : dictation === "missing" ? "Download your speech model to dictate, or finish later in Settings → Speech."
    : missing ? "Local AI polish is optional. You can continue with standard cleanup."
    : failed ? "Standard cleanup is available while local AI polish is offline."
    : `You can continue while your ${one ? "model downloads" : "models download"}.`;
  renderNav();
}

function renderDownload(item: Download): void {
  if (item.id === "dictation") renderModel();
  const el = row(item);
  if (!el) return;
  if (el.dataset.state !== item.state) updateDownloadGuide();
  el.dataset.state = item.state;
  if (needsChoice(item.model, item.issue)) {
    el.querySelector<HTMLElement>(".dl-bar")!.hidden = true;
    el.querySelector<HTMLElement>(".dl-meta")!.hidden = true;
    el.querySelector<HTMLElement>(".dl-pct")!.hidden = true;
    const choose = el.querySelector<HTMLButtonElement>(".dl-retry")!;
    choose.hidden = item.state !== "error";
    choose.removeAttribute("aria-label");
    choose.textContent = "Choose an on-device engine";
    delete choose.dataset.hover;
    return;
  }
  const total = item.total || item.size;
  const pct = item.state === "ready" ? 100 : Math.round(item.pct ?? (total ? ((item.bytes ?? 0) / total) * 100 : 0));
  const missing = item.state === "missing";
  el.querySelector(".dl-pct")!.textContent = missing || item.state === "waiting" ? "" : `${pct}%`;
  const bar = el.querySelector<HTMLElement>(".dl-bar")!;
  bar.hidden = missing;
  bar.setAttribute("aria-valuenow", String(pct));
  bar.querySelector<HTMLElement>("span")!.style.width = `${pct}%`;
  const now = item.state === "ready" ? total : item.bytes ?? 0;
  const precision = gbDigits(item.model);
  const size = formatBytes(total, precision);
  el.querySelector(".dl-bytes")!.textContent = missing ? size
    : item.state === "waiting" ? `Waiting, ${size}`
    : item.state !== "ready" && item.pct && item.bytes === undefined ? `${size} total` : formatBytesPair(now, total, precision);
  const downloading = item.state === "downloading";
  el.querySelector(".dl-speed")!.textContent = downloading ? formatSpeed(item.meter?.speed() ?? null) : "";
  const eta = el.querySelector(".dl-eta")!;
  if (item.state === "error") eta.setAttribute("role", "alert");
  else eta.removeAttribute("role");
  eta.textContent = downloading
    ? formatEta(item.meter?.secondsLeft(item.bytes ?? 0, total) ?? null)
    : item.state === "ready" ? "Ready" : item.state === "error" ? item.message ?? "Download failed." : "";
  const action = el.querySelector<HTMLButtonElement>(".dl-retry")!;
  const hideAction = !missing && item.state !== "error";
  if (hideAction && document.activeElement === action && STEPS[step] === "download") nextBtn.focus();
  action.hidden = hideAction;
  if (missing) {
    action.removeAttribute("aria-label");
    action.textContent = `Download ${item.name}`;
    delete action.dataset.hover;
  } else {
    action.setAttribute("aria-label", `Try again, ${item.id} download`);
    action.textContent = "Try again";
    action.dataset.hover = "Starts this download again";
  }
}

function startNext(): void {
  if (active && active.state === "downloading") return;
  active = downloads.find(item => item.state === "waiting") ?? null;
  if (active) startDownload(active);
}

// Only a deliberate Download or Retry creates a waiting row. Share its native
// acknowledgement if setup finishes while that request is already in flight.
function startDownload(item: Download): Promise<void> | undefined {
  if (item.state !== "waiting") return item.accepting;
  item.revision = ++progressRevision;
  item.state = "downloading";
  active ??= item;
  renderDownload(item);
  // Retry reuses the row. Only the current attempt may start or fail it.
  let accepting: Promise<void>;
  const isCurrent = () => item.accepting === accepting && downloads.includes(item) && item.state === "downloading";
  accepting = requestDownload(item, isCurrent).finally(() => {
    if (item.accepting === accepting) item.accepting = undefined;
  });
  item.accepting = accepting;
  return accepting;
}

async function requestDownload(item: Download, isCurrent: () => boolean): Promise<void> {
  try {
    if (item.id === "dictation") {
      await invoke("start_effective_model_download", { model: item.model });
    } else {
      // Speech downloads can take minutes. Recheck the request even when the
      // user has already moved on to Practice, where no plan is re-rendered.
      const [auth, dict, llm] = await Promise.all([
        invoke<SetupAuth>("auth_get_state"), invoke<ModelStatus>("effective_model_status"),
        invoke<ModelStatus>("llm_model_status"),
      ]);
      const settings = await invoke<Settings>("get_settings");
      if (!isCurrent()) return;
      if (!canUsePolish(auth) || !samePlan(accountOf(auth), settings)
          || settings.polish_mode !== "local_llm" || (dict.model && dict.model !== downloads[0]?.model)) {
        item.state = "missing";
        if (active === item) active = null;
        renderDownload(item);
        if (STEPS[step] === "download") void planFromStatus();
        return;
      }
      if (llm.status === "ready") { finishActive("ready", { model: item.model }); return; }
      if (llm.status === "downloading") return;
      if (llm.status !== "error" && llm.status !== "missing") throw new Error("Couldn’t check local AI polish. Try again.");
      const expected = auth.session_revision === undefined ? undefined
        : { expectedSessionRevision: auth.session_revision, expectedEngine: settings.stt_engine };
      await invoke("start_llm_download", expected);
    }
  } catch (e) {
    if (!isCurrent()) return;
    item.state = "error"; item.message = uiError(e);
    if (item.id === "dictation") item.issue = speechIssue({ status: "error", message: item.message });
    renderDownload(item);
    void showSpeechReadiness();
    active = downloads.find(entry => entry.state === "downloading") ?? null;
    startNext();
  }
}

// --- The speech model beside the other steps ---

const MODEL_KEY = "keebye.onboarding_model";
/** Whether the user agreed to the download. macOS can restart Keebye for a
 * permission in the middle of it. */
function wanted(set?: boolean): boolean {
  try {
    if (set === true) localStorage.setItem(MODEL_KEY, "wanted");
    else if (set === false) localStorage.removeItem(MODEL_KEY);
    return localStorage.getItem(MODEL_KEY) === "wanted";
  } catch { return false; }
}

const speechRow = () => downloads.find(item => item.id === "dictation");
const engineOf = (status: ModelStatus) => knownEngine(status.model) ?? savedEngine() ?? "parakeet_int8";
/** Whether this engine is a download that is not here yet. */
const absent = (engine: string, status: ModelStatus) =>
  status.status !== "ready" && !needsChoice(engine, speechIssue(status)) && ENGINES[engine].size_mb > 0;

let announcement: Promise<boolean> = Promise.resolve(false);
/** Say on the first step what Continue also does. Resolves to whether it
 * downloads anything. */
async function announceModel(): Promise<boolean> {
  const status = await quiet<ModelStatus>("effective_model_status", {});
  const engine = engineOf(status);
  const size = ENGINES[engine].size_mb;
  const here = "It runs on this computer, so your voice stays here.";
  const missing = absent(engine, status);
  $("lang-model").textContent = engine === "cloud" && status.status === "ready" ? "Dictation runs in the cloud, as you chose in Settings."
    : !size || needsChoice(engine, speechIssue(status)) ? ""
    : !missing ? "The speech model is already on this computer."
    : status.status === "downloading" ? `The speech model is downloading. ${here}`
    : `Continue also downloads the speech model, about ${formatBytes(Math.round(size / 10) * 10 * MB, gbDigits(engine))}. ${here}`;
  return missing;
}

/** Continue on the first step: fetch the model while the user goes on, if
 * the page said so. */
async function fetchModel(): Promise<void> {
  if (!await announcement) return;
  const status = await quiet<ModelStatus>("effective_model_status", {});
  const standard = "parakeet_int8";
  // Nobody has chosen an engine yet. Another one can hear these languages
  // better, but it must not be larger than the page said.
  if (!current?.onboarding_done && current?.stt_engine === standard && status.status !== "downloading" && absent(standard, status)) {
    const profile = await quiet<Partial<SystemProfile> | null>("system_profile", null);
    const better = knownEngine(profile?.recommended?.engine);
    if (better?.startsWith("parakeet_") && better !== standard && ENGINES[better].size_mb <= ENGINES[standard].size_mb) {
      await saveChange(s => {
        if (s.stt_engine !== standard) return false;
        selectSpeechEngine(s, better);
      }, { quiet: true });
    }
  }
  wanted(true);
  await planModel(true);
}

/** Put the speech model where every step shows it. It starts by itself only
 * after the user agreed. */
async function planModel(anew = false): Promise<void> {
  const held = speechRow()?.state;
  if (held && (!anew || held === "waiting" || held === "downloading")) return;
  const status = await quiet<ModelStatus>("effective_model_status", {});
  const engine = engineOf(status);
  if (!absent(engine, status)) return;
  planDownloads([{ id: "dictation", model: engine, title: "Dictation", name: downloadNames[engine], size: ENGINES[engine].size_mb * MB,
    pct: status.pct, state: status.status === "downloading" ? "downloading" : wanted() ? "waiting" : "missing" }], undefined, current);
  void catchUp();
}

/** The model as the steps beside Downloads show it. */
function renderModel(entered = false): void {
  const item = speechRow();
  const strip = $("ob-model");
  const beside = step === MICROPHONE || step === TYPING || STEPS[step] === "shortcut";
  // Good news stays until the next step. It is not announced twice.
  strip.hidden = !beside || !item || needsChoice(item.model, item.issue) || (item.state === "ready" && (entered || strip.hidden));
  if (!item) return;
  const total = item.total || item.size;
  const pct = item.state === "ready" ? 100 : Math.round(item.pct ?? (total ? ((item.bytes ?? 0) / total) * 100 : 0));
  const moving = item.state === "downloading" || item.state === "waiting";
  document.querySelectorAll<HTMLElement>("[data-model-view]").forEach(view => {
    const part = <T extends HTMLElement>(name: string) => view.querySelector<T>(`[data-part="${name}"]`)!;
    view.dataset.state = item.state;
    write(part("text"), item.state === "ready" ? "The speech model is ready."
      : item.state === "missing" ? "The speech model is not on this computer yet."
      : item.state === "error" ? item.message ?? "The speech model could not be downloaded."
      : "Downloading the speech model");
    write(part("amount"), moving ? [`${pct}%`, formatEta(item.meter?.secondsLeft(item.bytes ?? 0, total) ?? null)].filter(Boolean).join(", ") : "");
    const act = part<HTMLButtonElement>("act");
    if (act.contains(document.activeElement) && moving) nextBtn.focus();
    act.hidden = moving || item.state === "ready";
    write(act, item.state === "missing" ? `Download ${formatBytes(total, gbDigits(item.model))}` : "Try again");
    const bar = view.querySelector<HTMLElement>(".dl-bar")!;
    bar.hidden = !moving;
    bar.setAttribute("aria-valuenow", String(pct));
    bar.querySelector("span")!.style.width = `${pct}%`;
  });
}

function wireModel(): void {
  $("try-choose").addEventListener("click", openSetup);
  document.querySelectorAll<HTMLElement>('[data-model-view] [data-part="act"]').forEach(button => button.addEventListener("click", () => {
    const item = speechRow();
    if (!item) return;
    wanted(true);
    again(item);
  }));
}

/** Other windows may already have started both downloads. Only an observed
 * or requested download can accept events. Legacy events have no model key. */
function targetOf(payload: { model?: string }): Download | null {
  if (!payload.model) return downloads.some(item => item !== active && item.state === "downloading") ? null : active;
  return downloads.find(item => item.state === "downloading" && item.model === payload.model) ?? null;
}

async function observeTransfer(payload: ProgressPayload): Promise<void> {
  if (needsChoice(payload.model)) return;
  if (payload.model) {
    const { model, pct, bytes, total } = payload;
    const item = downloads.find(row => row.model === model);
    if (item?.issue) return;
    if (item?.state === "error") {
      // Delayed progress from the failed attempt must not hide Retry. Confirm
      // that another window actually restarted this model.
      const revision = progressRevision;
      const command = item.id === "cleanup" ? "llm_model_status" : "effective_model_status";
      const status = await quiet<ModelStatus>(command, {});
      if (revision !== progressRevision || status.model !== model || status.status !== "downloading") return;
      item.message = item.bytes = item.total = item.pct = undefined;
      item.meter = createRateMeter();
      item.state = "missing";
    }
    restoring?.set(model, { state: "downloading", pct, bytes, total });
    if (item && (item.state === "missing" || item.state === "waiting")) {
      item.state = "downloading";
      active ??= item;
    }
  }
  applyProgress(payload);
}

function applyProgress(payload: ProgressPayload): void {
  const item = targetOf(payload);
  if (!item) return;
  if (!payload.model) restoring?.set(item.model, { state: "downloading", pct: payload.pct, bytes: payload.bytes, total: payload.total });
  item.revision = ++progressRevision;
  if (typeof payload.total === "number" && payload.total > 0) item.total = payload.total;
  if (typeof payload.bytes === "number") { item.bytes = payload.bytes; item.meter?.sample(payload.bytes, Date.now()); }
  if (typeof payload.pct === "number") item.pct = payload.pct;
  renderDownload(item);
}

function finishActive(state: "ready" | "error", payload: { model?: string; message?: string }): void {
  // Even a model started in another window can make dictation available.
  void showSpeechReadiness();
  // Cloud and an unsupported system engine have no installable speech files.
  // A stale event cannot grant access or make either one ready on its own.
  if (needsChoice(payload.model)) return;
  if (payload.model) restoring?.set(payload.model, { state, message: payload.message });
  // A cached install can complete without emitting progress. Never regress an
  // installed row on a late failure, or infer a model from an untagged event.
  const item = targetOf(payload) ?? downloads.find(entry => entry.model === payload.model
    && (entry.state === "missing" || entry.state === "waiting" || (state === "ready" && entry.state === "error")));
  if (!item || item.issue) return;
  if (!payload.model) restoring?.set(item.model, { state, message: payload.message });
  item.revision = ++progressRevision;
  item.state = state; item.message = payload.message;
  if (state === "ready" && item.id === "dictation") wanted(false);
  if (state === "ready" && setup) {
    if (item.id === "cleanup") setup.llmReady = true;
    else if (item.model === setup.dictModel) setup.dictReady = true;
  }
  renderDownload(item);
  active = downloads.find(entry => entry.state === "downloading") ?? null;
  startNext();
}

async function catchUp(eligible?: ReadonlySet<Download>): Promise<void> {
  if (!active) return;
  // A retry or a live event may overtake one row while the other is
  // still waiting for its initial progress. Only restore those we asked for.
  const pending = new Map(downloads.filter(item => item.state === "downloading" && (!eligible || eligible.has(item)))
    .map(item => [item, item.revision] as const));
  if (!pending.size) return;
  const read = planRead;
  const status = await quiet<unknown>("model_download_status", null);
  // A new plan read owns the next byte snapshot too. An older response
  // cannot masquerade as a live event and cancel a foreground correction.
  if (read !== planRead) return;
  const entries = Array.isArray(status) ? status
    : status && typeof status === "object" && Array.isArray((status as { downloads?: unknown }).downloads) ? (status as { downloads: unknown[] }).downloads
    : status ? [status] : [];
  for (const entry of entries) {
    if (!entry || typeof entry !== "object") continue;
    const snapshot = entry as ProgressPayload;
    if (!snapshot.model && pending.size !== 1) continue;
    const item = targetOf(snapshot);
    if (!item || !pending.has(item) || pending.get(item) !== item.revision) continue;
    applyProgress(snapshot);
    if (snapshot.done) finishActive("ready", snapshot);
  }
}

function observedState(status: ModelStatus): DownloadState {
  return status.status === "ready" || status.status === "downloading" ? status.status : "missing";
}

async function planFromStatus(external = false, account?: SetupAuth): Promise<void> {
  // Restoring a saved step or going Back is not a request to download. Read
  // the current engine again in case another window changed the selection.
  ++planRead;
  const refresh = external && !$("dl-list").hidden;
  const revision = progressRevision;
  const starting = new Set(downloads.filter(item => item.accepting));
  const updates = new Map<string, Partial<Download>>(restoring ?? []);
  restoring = updates;
  if (!refresh) {
    $("dl-list").hidden = true;
    $("t-download").textContent = "Checking your models";
    $("dl-help").textContent = "";
  }
  const [dict, llm, auth, settings] = await Promise.all([
    quiet<ModelStatus>("effective_model_status", {}),
    quiet<ModelStatus>("llm_model_status", {}),
    account ?? quiet<SetupAuth>("auth_get_state", {}),
    quiet<Settings | undefined>("get_settings", current),
  ]);
  if (updates !== restoring || STEPS[step] !== "download") return;
  restoring = null;
  downloadAuth = auth;
  const engine = knownEngine(dict.model) ?? knownEngine(settings?.stt_engine) ?? "parakeet_int8";
  const issue = speechIssue(dict);
  const list: Download[] = [{
    id: "dictation", model: engine, title: "Dictation", name: downloadNames[engine] ?? ENGINES[engine].label,
    size: ENGINES[engine].size_mb * MB, issue, state: issue ? "error" : engine === "cloud"
      ? (auth.authenticated && auth.capabilities?.cloudStt && dict.status === "ready" ? "ready" : "error")
      : unsupported(engine) ? "error" : engine === "native" ? "ready" : observedState(dict),
    pct: dict.status === "downloading" ? dict.pct : undefined,
  }];
  if (canUsePolish(auth) && settings?.polish_mode === "local_llm") {
    list.push({ id: "cleanup", model: "local_llm", title: "Cleanup", name: "Local AI polish",
      size: LLM_SIZE_MB * MB, state: observedState(llm), pct: llm.pct });
  }
  const owner = accountOf(auth);
  const same = samePlan(owner, settings) && downloads[0]?.model === engine && downloads[0].issue === issue;
  // Saving the current onboarding step also emits settings-changed. Keep
  // progress, rate history and keyboard focus when the choices are unchanged.
  if (refresh && same && list.length === downloads.length
      && (engine !== "cloud" || list[0].state === downloads[0].state)) {
    // Another window may have started or completed a transfer while setup
    // was asleep. Reconcile cleanup first so finishing speech cannot start
    // a duplicate. Live events received during the read take precedence.
    const observed = new Set<Download>();
    for (const item of list.reverse()) {
      const row = downloads.find(entry => entry.model === item.model);
      if (!row || updates.has(item.model) || starting.has(row) || row.accepting
          || (row.revision ?? 0) > revision) continue;
      const status = item.id === "dictation" ? dict : llm;
      if (status.model && status.model !== row.model) continue;
      if (item.state === "ready") finishActive("ready", { model: item.model });
      else if (item.state === "downloading") {
        if (row.state !== "downloading" || (item.pct !== undefined && item.pct !== row.pct)) {
          // A percentage alone cannot describe the previous byte count.
          row.bytes = undefined;
          void observeTransfer({ model: item.model, pct: item.pct });
        }
        observed.add(row);
      } else if (row.state === "downloading" && status.model === row.model
          && (status.status === "missing" || status.status === "error")) {
        const message = status.reason !== "missing" && status.message ? status.message : "Download stopped. Try again.";
        finishActive("error", { model: row.model, message });
      }
    }
    void catchUp(observed);
    return;
  }
  for (const item of list) {
    if (item.issue) continue;
    Object.assign(item, updates.get(item.model));
    if (same && item.state === "missing") {
      const previous = downloads.find(row => row.model === item.model);
      if (previous?.state === "waiting") item.state = "waiting";
      if (previous?.state === "error") {
        item.state = "error";
        item.message = previous.message;
      }
    }
  }
  planDownloads(list, owner, settings);
  void catchUp(updates.size ? new Set(downloads.filter(item => !updates.has(item.model))) : undefined);
}

function wireDownloads(): void {
  specs.download = {
    label: () => downloads.some(item => item.id === "dictation" && (item.state === "error" || item.state === "missing")) ? "Set up later" : "Continue",
    enter: () => {
      if (!planJustChosen) { void planFromStatus(); return; }
      const chosen = planJustChosen;
      planJustChosen = undefined;
      updateDownloadGuide();
      if (chosen === "observed") void planFromStatus(true, downloadAuth);
      else if (chosen === "requested") void catchUp();
    },
    leave: () => { restoring = null; downloadAuth = undefined; },
  };
}

async function listenDownloads(): Promise<void> {
  try {
    await Promise.all([
      listen<HotkeyStatus>("hotkey-armed", () => STEPS[step] === "shortcut" ? checkShortcut() : showSpeechReadiness()),
      listen<Availability>("dictation-availability", ({ payload }) => showSpeechReadiness(false, payload)),
      listen<ProgressPayload>("model-progress", event => observeTransfer(event.payload ?? {})),
      listen<{ model?: string }>("model-download-done", event => finishActive("ready", event.payload ?? {})),
      listen<{ model?: string; message?: string }>("model-download-error", event => finishActive("error", event.payload ?? {})),
      ...setupEvents.map(name =>
        listen<SetupAuth | null>(name, ({ payload }) => {
          // A successful auth_get_state refresh emits auth-state-changed.
          // Use its snapshot rather than requesting another refresh in a loop.
          const account = name === "auth-state-changed" && typeof payload?.authenticated === "boolean" ? payload : undefined;
          if (account?.session_revision !== undefined) {
            if (account.session_revision < accountRevision) return;
            accountRevision = account.session_revision;
          }
          // A delayed account read cannot revive consent after access changed,
          // even if the same signed-in session later regains Pro.
          if (account && downloads.some(item => item.id === "cleanup")
              && (!canUsePolish(account) || accountOf(account) !== plan.account)) plan = {};
          if (STEPS[step] === "setup" && (name === "auth-state-changed" || !savingSetup)) {
            // How far a model is changes often, and must not take Continue away under a press.
            if (name === "model-status") afterPress(() => void loadSetup(name)); else void loadSetup(name, account);
          }
          if (STEPS[step] === "download" && name !== "model-status") void planFromStatus(true, account);
          void showSpeechReadiness();
        })),
    ]);
  } catch (e) { console.warn("keebye onboarding: download events unavailable", e); }
}

// --- 8. Done ----------------------------------------------------------------

let finishing = false;
/** The app that got the first words outside setup. Home reads it as well. */
const FIRST_APP = "keebye.first_app";
let landed = "";
let landedReady = false;

function renderLanding(trouble = ""): void {
  const status = $("done-status");
  status.toggleAttribute("data-trouble", Boolean(trouble));
  status.toggleAttribute("data-waiting", !trouble && !landed);
  status.textContent = trouble || (!landed ? "This page notices when your words arrive."
    : landed === "another app" ? "Your words arrived." : `Your words arrived in ${landed}.`);
}

/** Watch for a dictation that ends in another app. The app reports each step
 * of it to every window, with History on or off. */
function wireLanding(): void {
  let watching = false, inserting = false, trouble = "", app: Promise<string | null> = Promise.resolve(null);
  void listen<{ state: string; destination?: string }>("pill-state", ({ payload }) => {
    const state = payload?.state;
    if (state === "recording") {
      watching = STEPS[step] === "done" && !document.hasFocus() && (!payload.destination || payload.destination === "english");
      inserting = false;
      trouble = "";
      if (watching) app = quiet<string | null>("current_frontmost_bundle", null);
    } else if (!watching) return;
    else if (state === "injecting") inserting = true;
    else if (state === "idle") {
      watching = false;
      if (!inserting || trouble) return;
      void app.then(bundle => {
        landed = (bundle && appName(bundle)) || "another app";
        try { localStorage.setItem(FIRST_APP, landed); } catch { /* Home looks into History too. */ }
        renderLanding();
        void showSpeechReadiness();
        renderNav();
      });
    }
  }).catch(() => { /* Open dashboard works without it. */ });
  for (const name of ["session-error", "inject-refused", "inject-fallback"]) {
    void listen<{ message?: string; reason?: string; rest?: boolean } | null>(name, ({ payload }) => {
      if (!watching) return;
      trouble = name === "inject-fallback"
        ? `${payload?.rest ? "The rest of your words is" : "Your words are"} on the clipboard. Press ${isWindows() ? "Ctrl+V" : "⌘V"} where you write to paste ${payload?.rest ? "it" : "them"}.`
        : payload?.message || payload?.reason || "Your words did not arrive. Try once more.";
      renderLanding(trouble);
    }).catch(() => { /* The pill shows the message too. */ });
  }
}

function wireDone(): void {
  wireLanding();
  specs.done = {
    label: () => "Open dashboard",
    passes: () => landedReady && !landed,
    ready: () => !finishing,
    enter: () => {
      renderLanding();
      void showSpeechReadiness(true);
      void planModel().then(() => showSpeechReadiness());
    },
    next: async () => {
      if (finishing) return;
      backBtn.disabled = finishing = true; renderNav();
      try {
        if (!await saveChange(s => { s.onboarding_done = true; })) return;
        // Closing this webview ends its speech completion listener. Hand off
        // only the approved queue entry, without waiting for either transfer.
        const cleanup = downloads.find(item => item.id === "cleanup");
        const accepting = cleanup && startDownload(cleanup);
        if (accepting) {
          await accepting;
          if (cleanup.state === "error") {
            note("Local AI polish couldn’t start. Retry in Settings → Speech. Choose Open dashboard again to continue.");
            return;
          }
        }
        try { await invoke("open_dashboard"); }
        catch (e) {
          note(`Setup saved. Could not open the dashboard. ${uiError(e)} Try again.`);
          return;
        }
        await getCurrentWindow().close();
      } catch (e) {
        note(`Could not close setup: ${uiError(e)}. Try again.`);
      } finally { backBtn.disabled = finishing = false; renderNav(); }
    },
  };
}

// --- Boot -------------------------------------------------------------------

async function boot(): Promise<void> {
  try { current = await invoke<Settings>("get_settings"); }
  catch (e) { console.warn("keebye onboarding: settings unavailable, using defaults", e); }
  // Windows handles microphone access on use.
  if (isWindows()) {
    $("perm-mic-btn").textContent = "Open settings";
    $("perm-mic-btn").setAttribute("aria-label", "Open settings for microphone access");
    $("perm-mic-btn").setAttribute("aria-describedby", "perm-mic-info perm-windows");
    $("perm-mic-btn").dataset.hover = $("perm-mic-btn").dataset.hoverWindows;
  }
  const problem = current?.onboarding_done ? null : await quiet<string | null>("settings_problem", null);
  $("settings-problem").textContent = problem;
  $("settings-problem").hidden = !problem;
  document.querySelectorAll<HTMLElement>(".ob-step h1").forEach(splitWords);
  wireNav();
  wirePermissions();
  wireMicrophone();
  await wireLanguages();
  wireShortcut();
  wireTry();
  wireSetup();
  wireDownloads();
  wireDone();
  wireModel();
  void listenDownloads();
  await pollPermissions();
  let start = savedStep(current);
  // An interrupted check is not a grant. Preserve the exact step even if
  // Accessibility restarts the app before the user can resume.
  const gap = micOk ? TYPING : MICROPHONE;
  if (start > gap && !(micOk && axOk)) {
    // Re-run setup explicitly stores step zero. Only shortcut the repair
    // that follows a previously completed wizard, never a partial setup.
    repairOnly = current?.onboarding_done === true && STEPS[start] === "done";
    if (repairOnly) {
      $("perm-intro").textContent = "Your settings are saved. Dictation needs your microphone.";
      $("typing-intro").textContent = "Your settings are saved. Dictation needs permission to type.";
    }
    if (start > TYPING) permissionReturn = start;
    start = gap;
  }
  show(start);
  if (step > 0 && step < STEPS.indexOf("setup") && !repairOnly) void planModel();
}

void boot();
wireHover();
wireThemeChange();
