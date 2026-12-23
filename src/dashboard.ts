import { preventHeldActivation, write } from "./activation";
import { afterPress, released } from "./press";
import { canaryLabel, isCanary } from "./canary";
import { correctionButton, syncCorrectionSession } from "./correction";
import { appIcon, appLabel, destinationIcon, glyph, terminalIcon } from "./app-icons";
import { appName } from "./app-name";
import { altGrHint, conflictingKeys, destinations, isDestination, reservedForAltGr, shortcutOrder, tapStopHint } from "./factory-route";
import { factoryKeys, formatHotkey, isWindows, physicalKey, shortcutFailure } from "./custom-hotkey";
import { speechLanguage, type Language } from "./onboarding-data";
import { readStats, refreshInsights, type InsightsStats } from "./insights";
import { HOME_REASONS, modelProblem, SECURE_INPUT_HINT, UNKNOWN, type Availability, type SpeechModel } from "./dictation-words";
import { historyProblem } from "./history-problem";
import { copyShortcut, copyText, firstWords } from "./copy";
import { countChange, glide, prefersMotion, TRAVEL } from "./motion";
import { wireSpotlight } from "./spotlight";
import { landedBefore, renderFirstSteps, wireFirstSteps } from "./first-steps";
import { giveWay, wireDashboardStage } from "./stage";
import { invoke } from "@tauri-apps/api/core";
import { emit, listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import type { Settings } from "./settings-types";
import type { Job } from "./tasks";

const byId = (id: string) => document.getElementById(id)!;
const COLLAPSE_KEY = "keebye.sidebar.collapsed";
let readinessGeneration = 0;
let historyGeneration = 0;
let summaryGeneration = 0;
let shortcutWarning = "";

// Home already reads all three. Keep only the language label and booleans
// needed here, never a copy of the user's settings, account or history.
let effectiveSpeech: SpeechModel | undefined;
let savedSpeech: { engine: string; language?: Language; translate: boolean } | undefined;
let speechAccess: { signedIn: boolean; canary: boolean; cloud: boolean } | undefined;

function speechRoute() {
  const saved = savedSpeech;
  const model = effectiveSpeech?.model;
  if (!saved || effectiveSpeech?.status !== "ready" || !model || speechAccess?.signedIn === false) return;
  // The only ordinary fallback is an unverified Canary preference without
  // translation. A retained request to translate must never look like dictation.
  const fallback = isCanary(saved.engine) && !saved.translate
    && speechAccess?.canary === false && model === "parakeet_int8";
  if (model !== saved.engine && !fallback) return;
  if (isCanary(model)) {
    if (!speechAccess?.canary || !saved.language) return;
    if (!saved.translate) return { label: saved.language.name + " dictation", detail: canaryLabel(model) + " · On device", focus: "stt-language" };
    if (saved.language.code === "en") return;
    return { label: saved.language.name + " → English", detail: "Translation on · " + canaryLabel(model), focus: "translate-english" };
  }
  if (saved.translate) return;
  if (model === "native" && !isWindows()) return { label: "System language", detail: "Apple Speech · On device" };
  if (model === "cloud" && speechAccess?.cloud) return { label: "Cloud dictation", detail: "Sends audio to Keebye" };
  const build = model === "parakeet_int8" ? "Standard"
    : model === "parakeet_int8_202612" ? "Dec 2026" : model === "parakeet_fp32" ? "Max" : null;
  if (build) return { label: "Auto-detect language", detail: "Parakeet " + build + " · On device" };
}

function renderSpeechRoute(): void {
  const button = byId("home-speech");
  const status = byId("home-status");
  const route = speechRoute();
  const ready = status.dataset.ready === "true" && speechAccess?.signedIn !== false;
  // Keep the row and its focus during dictation. A busy response cannot
  // identify how the active recording will be routed, so drop the details.
  const showSpeech = ready || (status.dataset.busy === "true" && speechAccess?.signedIn !== false);
  const label = route?.label ?? (showSpeech ? "Speech settings" : "");
  const detail = route?.detail ?? "";
  const instruction = byId("home-instruction");
  status.toggleAttribute("data-shortcut-warning", ready && !!shortcutWarning);
  if (ready) {
    const message = shortcutWarning || "Ready to dictate";
    if (status.textContent !== message) status.textContent = message;
  }
  instruction.hidden = !ready || !instruction.textContent;
  renderTodayCue();
  if (effectiveSpeech?.status === "error" && effectiveSpeech.model !== "cloud") status.textContent = modelProblem(effectiveSpeech, savedSpeech?.translate);
  // Keep the focused control mounted and avoid repeating announcements when
  // an unrelated save or a routine window focus refresh returns the same data.
  if (byId("home-language").textContent === label && byId("home-engine").textContent === detail) return;
  write(byId("home-language"), label);
  write(byId("home-engine"), detail);
  if (!showSpeech && document.activeElement === button) byId("home-status-action").focus({ preventScroll: true });
  button.hidden = !showSpeech;
  button.dataset.focus = route?.focus ?? "stt-engine";
  button.setAttribute("aria-label", route
    ? label.replace(" → ", " to ") + ". " + detail + ". Open Speech settings." : "Speech settings");
}

interface TerminalsOverview { open: number; needsYou: number; waiting: number }

let terminals: TerminalsOverview = { open: 0, needsYou: 0, waiting: 0 };
let jobs: Pick<Job, "state" | "limit">[] = [];
let jobsGeneration = 0;

/** What goes on in the Factory, on the button that opens it. Terminals and tasks count alike. */
function renderFactory(): void {
  const count = (which: (job: (typeof jobs)[number]) => boolean) => jobs.filter(which).length;
  const { open } = terminals, tasks = count(job => ["queued", "running", "needs_you"].includes(job.state));
  const needs = terminals.needsYou + count(job => job.state === "needs_you");
  const waiting = terminals.waiting + count(job => job.state === "running" && !!job.limit);
  const badge = byId("factory-badge"), need = needs === 1 ? "1 needs you" : `${needs} need you`;
  badge.hidden = !needs;
  write(badge, String(needs));
  badge.setAttribute("aria-label", need);
  const parts = [open && (open === 1 ? "1 terminal is open" : `${open} terminals are open`),
    tasks && (tasks === 1 ? "1 task is in the background" : `${tasks} tasks are in the background`),
    needs && need, waiting && (waiting === 1 ? "1 waits for a usage limit" : `${waiting} wait for a usage limit`)].filter(Boolean);
  setHover("open-factory", parts.length ? parts.join(", ") + "." : "Opens your agents, in terminals and in the background");
}

async function refreshJobs(): Promise<void> {
  const generation = ++jobsGeneration;
  // Signed out, or without an answer, nothing is known to wait.
  const list = await invoke<typeof jobs>("tasks_list").catch(() => []);
  if (generation !== jobsGeneration) return;
  jobs = Array.isArray(list) ? list : [];
  renderFactory();
}

export function renderHomeSettings(settings: Settings, failed: boolean): void {
  ++summaryGeneration;
  savedSpeech = !failed && typeof settings.translate_to_english === "boolean" ? {
    engine: settings.stt_engine,
    language: typeof settings.stt_language === "string" ? speechLanguage(settings.stt_language) : undefined,
    translate: settings.translate_to_english,
  } : undefined;
  const refused = failed ? undefined : shortcutFailure(settings);
  shortcutWarning = !refused ? "" : refused.armed ? "Using your previous shortcut" : "Dictation shortcut unavailable";
  byId("home-hotkey").textContent = failed ? "—" : refused ? physicalKey(refused.armed) : formatHotkey(settings);
  setHover("home-hotkey", failed ? "" : !refused ? "Your dictation shortcut. You can change it in Settings."
    : refused.armed ? "This one works until your new choice can be set." : "This one does not work right now. Choose another in Settings.");
  byId("home-instruction").textContent = failed ? "" : refused ? "Choose a working shortcut in Settings." : settings.dictation_mode === "tap"
    ? "Tap your key in any text field, speak, then tap again." : "Hold your key in any text field and speak.";
  historyPaused = !failed && settings.history_enabled === false;
  renderSpeechRoute();
  renderToday();
  const note = byId("home-history-note");
  note.textContent = failed ? "Could not check whether history is enabled."
    : settings.history_enabled ? "History saves text on this device and discards the audio."
    : "History is paused. Dictations saved earlier stay here.";
  // A pause explains why the list stopped growing, so it goes above it.
  note.parentElement!.querySelector(historyPaused ? ".today-head" : ".today-card")!.after(note);
  renderTalkHint(failed ? null : settings);
  if (!failed) renderFirstSteps(settings);
}

/** The two keys for a draft as keycaps, in the order they are pressed. */
function factoryKeycaps(settings: Settings): HTMLElement {
  const keys = document.createElement("span");
  keys.id = "home-factory-keys";
  keys.className = "key-combo";
  keys.setAttribute("role", "img");
  keys.setAttribute("aria-label", shortcutOrder(settings));
  keys.dataset.hover = `${factoryKeys(settings)[0]} first. The other way round starts a normal dictation.`;
  const [modifier, hotkey] = factoryKeys(settings);
  const kbd = (label: string) => { const node = document.createElement("kbd"); node.textContent = label; return node; };
  const then = document.createElement("span"); then.className = "plus"; then.textContent = "then";
  keys.append(kbd(modifier), then, kbd(hotkey));
  return keys;
}

let talkSettings: Settings | null = null;
/** Signed in without Pro, which coding tasks need, or with an online check of Pro that is overdue. */
let codingNeedsPro = false;
let proCheckDue = false;

/** Home's row for drafts: the gesture as keycaps, or what to do instead. */
function renderTalkHint(settings: Settings | null): void {
  talkSettings = settings;
  const text = byId("home-talk-text");
  const dest = settings?.factory_destination;
  const target = isDestination(dest) ? destinations[dest] : "Factory";
  const unavailable = settings && shortcutFailure(settings);
  const locked = codingNeedsPro && dest === "tasks";
  const usable = !locked && !unavailable && !!settings && settings.factory_target && settings.hotkey !== "Custom" && !conflictingKeys(settings);
  const logos = byId("home-talk-icons");
  setHover("home-talk-icons", !usable ? "Apps that can take a spoken draft" : dest === "tasks" ? "The coding agent that gets your task" : `Your drafts go to ${target}`);
  if (usable && isDestination(dest)) {
    logos.replaceChildren(destinationIcon(dest, settings.task_agent));
  } else {
    logos.replaceChildren(appIcon("chatgpt"), appIcon("claude"));
    if (!codingNeedsPro) logos.append(terminalIcon());
  }
  byId("home-talk-title").textContent = !usable ? "Draft by voice" : dest === "tasks" ? "Start a coding task" : "Draft in " + target;
  if (usable) {
    text.replaceChildren(factoryKeycaps(settings),
      settings.dictation_mode === "tap" ? "Hold the first key and tap the second to speak." : "Hold both keys in order and speak.",
      tapStopHint(settings), dest === "tasks" ? " Review before starting." : " Review before sending.");
  } else {
    const apps = codingNeedsPro ? "ChatGPT or Claude" : "ChatGPT, Claude, Claude Code or Codex";
    text.replaceChildren(!settings ? `Draft for ${apps}.`
      : unavailable ? "Check your dictation shortcut in Settings before drafting by voice."
      : !settings.factory_target ? `The draft shortcut is off. Turn it on to draft for ${apps}.`
      : locked && proCheckDue ? "Coding tasks are paused. Check Pro access in Account, or choose ChatGPT or Claude."
      : locked ? "Coding tasks need Keebye Pro. Choose ChatGPT or Claude in Drafts to draft by voice."
      : settings.hotkey !== "Custom" && reservedForAltGr(settings) ? altGrHint
      : "Choose two different keys in Drafts to dictate a draft.");
  }
}

async function refreshSavedSummary(): Promise<void> {
  const generation = ++summaryGeneration;
  try {
    const settings = await invoke<Settings>("get_settings");
    if (generation === summaryGeneration) renderHomeSettings(settings, false);
  } catch {
    if (generation !== summaryGeneration) return;
    savedSpeech = undefined;
    shortcutWarning = "";
    renderTalkHint(null);
    byId("home-hotkey").textContent = "—";
    setHover("home-hotkey", "");
    byId("home-instruction").textContent = "";
    renderSpeechRoute();
  }
}

export interface HomeAuth {
  authenticated: boolean;
  session_revision?: number;
  capabilities?: { canary: boolean; cloudStt?: boolean };
  user: { name: string | null } | null;
  entitlement: { status: string } | null;
  premium_verification_required?: boolean;
  premium_valid_until_ms?: number | null;
  /** The backend's own wording for the plan, e.g. "Pro (dev)". */
  plan_label?: string | null;
}

/** Whether the account has Pro, verified or not. The backend's plan label
 * decides when it sends one ("Pro (dev)" has no Pro entitlement). */
export const isPro = (auth: HomeAuth): boolean => {
  if (!auth.authenticated) return false;
  const label = auth.plan_label?.trim();
  return label ? /^pro\b/i.test(label) : auth.entitlement?.status === "pro";
};

/** Many accounts store the name in lower case. Any other spelling is the user's own. */
const displayName = (name: string): string => name !== name.toLocaleLowerCase() ? name
  : name.replace(/(^|[\s-])(\p{L})/gu, (_, gap: string, letter: string) => gap + letter.toLocaleUpperCase());

export function renderHomeAccount(auth: HomeAuth, paymentDue = false): void {
  syncCorrectionSession(auth);
  const verified = auth.authenticated && !auth.premium_verification_required;
  speechAccess = {
    signedIn: auth.authenticated,
    canary: verified && auth.capabilities?.canary === true,
    cloud: verified && auth.capabilities?.cloudStt === true,
  };
  renderSpeechRoute();
  proCheckDue = auth.authenticated && auth.premium_verification_required === true;
  codingNeedsPro = auth.authenticated && (proCheckDue || !isPro(auth));
  renderTalkHint(talkSettings);
  const name = auth.authenticated ? displayName(auth.user?.name?.trim() ?? "") : "";
  const first = name.split(/\s+/)[0];
  write(byId("sidebar-name"), name || (auth.authenticated ? "Your account" : "Sign in"));
  write(byId("sidebar-avatar"), name ? Array.from(name)[0].toLocaleUpperCase() : "K");
  write(byId("sidebar-plan"), !auth.authenticated ? "Account"
    : paymentDue ? "Payment due"
    : auth.premium_verification_required ? "Pro, check needed"
    : auth.plan_label?.trim() ? auth.plan_label.trim()
    : auth.entitlement?.status === "pro" ? "Pro plan" : "Free plan");
  const greeting = byId("home-greeting");
  if (first) {
    const em = document.createElement("em");
    em.textContent = first;
    greeting.replaceChildren("Welcome back, ", em);
  } else greeting.replaceChildren("Welcome back");
  const pro = isPro(auth);
  // "Pro, check needed" takes the whole line and says Pro itself, so the badge makes room for it.
  byId("sidebar-pro").hidden = !pro || proCheckDue || paymentDue;
  byId("sidebar-plan").hidden = pro && !proCheckDue && !paymentDue;
  write(byId("sidebar-pro"), auth.plan_label?.trim() || "Pro");
}

async function refreshReadiness(): Promise<void> {
  const generation = ++readinessGeneration;
  const status = byId("home-status");
  const action = byId("home-status-action");
  try {
    const [availability, model] = await Promise.all([
      invoke<Availability>("dictation_availability"),
      invoke<SpeechModel>("effective_model_status"),
    ]);
    await released();
    if (generation !== readinessGeneration) return;
    const ready = availability.available && model.status === "ready";
    status.textContent = ready ? "Ready to dictate" : !availability.available ? HOME_REASONS[availability.reason] ?? "Dictation unavailable" : modelProblem(model);
    status.dataset.ready = String(ready);
    status.dataset.busy = String(!availability.available && availability.reason === "busy");
    effectiveSpeech = availability.available ? model : undefined;
    const routes: Record<string, [string, string, string]> = {
      ready: ["Change shortcut", "settings", "hotkey-group"],
      signed_out: ["Open account", "account", ""],
      disabled: ["Resume dictation", "resume", ""],
      secure_input: ["Check again", "recheck", ""],
      permissions: ["Review permissions", "settings", "permissions-retry"],
      insertion: ["Review permissions", "settings", "permissions-retry"],
      shortcut: ["Choose a shortcut", "settings", "hotkey-group"],
      speech: ["Open speech settings", "settings", "stt-engine"],
    };
    const reason = availability.available ? (ready ? "ready" : "speech") : availability.reason;
    setHover("home-status", {
      ready: "Sign-in, permissions, shortcut and speech model are all in order",
      disabled: "Dictation was switched off in the Keebye menu",
      secure_input: SECURE_INPUT_HINT,
    }[reason]);
    setHover("home-status-action", {
      ready: "Pick a different dictation key in Settings", busy: "Pick a different dictation key in Settings",
      signed_out: "Sign in on the Account page", disabled: "Switches dictation on again",
      permissions: "See what is allowed in Settings", insertion: "See what is allowed in Settings",
      speech: "Choose or download a speech model",
    }[reason]);
    byId("home-paste-hint").hidden = reason !== "insertion";
    // While Keebye listens there is nothing to repair, so the button stays as it was.
    const [label, page, field] = routes[reason === "busy" ? "ready" : reason] ?? ["Open settings", "settings", ""];
    write(action, label); action.dataset.navigate = page; action.dataset.focus = field;
    byId("home-retry").hidden = true;
    renderSpeechRoute();
  } catch {
    if (generation !== readinessGeneration) return;
    effectiveSpeech = undefined;
    status.textContent = UNKNOWN;
    status.dataset.ready = "false";
    delete status.dataset.busy;
    setHover("home-status", ""); setHover("home-status-action", "");
    byId("home-retry").hidden = false;
    byId("home-paste-hint").hidden = true;
    write(action, "Open settings"); action.dataset.navigate = "account"; action.dataset.focus = "";
    renderSpeechRoute();
  }
}

/** A hover text that depends on what is going on. Without one the element says nothing. */
function setHover(id: string, text = ""): void {
  const node = byId(id);
  if (text) node.dataset.hover = text; else delete node.dataset.hover;
}

export { appName };

const sameDay = (a: Date, b: Date) => a.getFullYear() === b.getFullYear() && a.getMonth() === b.getMonth() && a.getDate() === b.getDate();
const dayKey = (d: Date) => `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
/** The typing speed "time saved" is measured against. */
export const TYPING_WPM = 40;

export interface TodayStats { words: number; dictations: number; wpm: number | null; savedMinutes: number | null }

/**
 * Today's totals. The local insights count every dictation of the day; the
 * recent list (at most 50 items) stands in when that command is missing.
 */
export function todayStats(stats: InsightsStats | null, todays: Array<{ text: string }>, now = new Date()): TodayStats {
  const day = stats?.days.find(entry => entry.date === dayKey(now));
  const words = day ? day.words : todays.reduce((sum, item) => sum + (item.text.match(/\S+/g)?.length ?? 0), 0);
  const dictations = day ? day.dictations : todays.length;
  const wpm = stats?.wpm != null && stats.wpm > 0 ? Math.round(stats.wpm) : null;
  const savedMinutes = wpm === null ? null : Math.max(0, words / TYPING_WPM - words / wpm);
  return { words, dictations, wpm, savedMinutes };
}

/** "22 min", "1 h 5 min", "<1 min". */
export function formatSaved(minutes: number): string {
  if (minutes <= 0) return "0 min";
  if (minutes < 1) return "<1 min";
  const whole = Math.round(minutes);
  return whole < 60 ? `${whole} min` : `${Math.floor(whole / 60)} h${whole % 60 ? ` ${whole % 60} min` : ""}`;
}

function updateTotal(id: string, value: number | null, format = (n: number) => n.toLocaleString()): void {
  const node = byId(id);
  node.closest<HTMLElement>(".today-stat")!.hidden = value === null;
  countChange(node, value, format);
}

let today: TodayStats | null = null;
let historyPaused = false;
/** Settings and history replies can arrive in any order. */
function renderToday(): void {
  // The totals come from History. While it is paused, no rows means unknown, not zero.
  const counted = historyPaused && today?.dictations === 0 ? null : today;
  // An empty day is described by the list. A line of zeros would add nothing.
  byId("home-stats").hidden = !today?.dictations;
  const count = (id: string, value: number | undefined, one: string) => {
    updateTotal(id, value ?? null);
    byId(id).previousElementSibling!.textContent = value === 1 ? one : one + "s";
  };
  count("home-words", counted?.words, "word");
  count("home-dictations", counted?.dictations, "dictation");
  updateTotal("home-wpm", today?.wpm ?? null);
  updateTotal("home-saved", counted?.savedMinutes ?? null, formatSaved);
  const say = (id: string, text: string) => { byId(id).closest<HTMLElement>(".today-stat")!.dataset.hover = text; };
  if (counted) {
    say("home-words", `Words spoken today: ${counted.words.toLocaleString()}. Counted on this device.`);
    say("home-dictations", `Dictations saved today: ${counted.dictations.toLocaleString()}. Spoken commands are not counted.`);
    say("home-saved", `Time saved today: ${formatSaved(counted.savedMinutes ?? 0)}, compared with typing ${TYPING_WPM} words per minute`);
  }
  // Not today's pace: the average covers everything History still holds.
  if (today?.wpm) say("home-wpm", `Speaking pace: average of your saved dictations, ${today.wpm.toLocaleString()} words per minute`);
}

/** The copy button of one Today row. A refused clipboard only relabels it. */
function copyButton(text: string): HTMLButtonElement {
  const button = document.createElement("button");
  button.type = "button";
  button.className = "recent-copy";
  const label = `Copy dictation: ${firstWords(text)}`;
  button.setAttribute("aria-label", label);
  button.title = "Copy";
  button.dataset.hover = "Copies this dictation";
  button.append(glyph("content-copy"));
  let timer: ReturnType<typeof setTimeout> | undefined;
  button.addEventListener("click", () => {
    void copyText(text).then(ok => {
      button.setAttribute("aria-label", ok ? "Copied" : "Could not copy");
      button.title = button.dataset.hover = ok ? "Copied" : "Could not copy. Select the text and press " + copyShortcut() + ".";
      button.dataset.copied = String(ok);
      if (timer) clearTimeout(timer);
        timer = setTimeout(() => { button.setAttribute("aria-label", label); button.title = "Copy"; button.dataset.hover = "Copies this dictation"; delete button.dataset.copied; }, 1600);
    });
  });
  return button;
}

/** History, gesture and readiness replies can arrive in any order. */
function renderTodayCue(): void {
  const message = byId("home-history-message");
  if (message.hidden || message.dataset.kind !== "empty") return;
  const instruction = byId("home-instruction");
  const text = historyPaused ? "Today’s dictations are not listed or counted while history is paused."
    : "Nothing dictated yet today." + (instruction.hidden ? "" : " " + instruction.textContent);
  if (message.textContent !== text) message.textContent = text;
}

/** Today's dictations, newest first, from the local history, and today's totals. */
async function refreshHistory(): Promise<void> {
  const generation = ++historyGeneration;
  const message = byId("home-history-message");
  const list = byId("home-recent");
  try {
    const [items, stats] = await Promise.all([
      invoke<Array<{ id: number; text: string; created_at: number; translated?: boolean; target_bundle?: string | null }>>("history_list", { limit: 50, offset: 0 }),
      Promise.resolve().then(() => invoke<unknown>("insights_stats")).then(readStats, () => null),
    ]);
    await released();
    if (generation !== historyGeneration) return;
    const now = new Date();
    const todays = (Array.isArray(items) ? items : []).filter(item => sameDay(new Date(item.created_at), now));
    const clock = new Intl.DateTimeFormat(undefined, { hour: "numeric", minute: "2-digit" });
    // A window focus event can fire between pointer-down and click. Keep
    // unchanged buttons mounted so the first click and keyboard focus survive.
    const unchanged = list.children.length === todays.length && todays.every((item, index) => {
      const row = list.children[index] as HTMLElement;
      return row.dataset.id === String(item.id)
        && row.hasAttribute("data-translated") === (item.translated === true)
        && row.querySelector("time")?.dateTime === new Date(item.created_at).toISOString()
        && row.querySelector(".recent-text")?.textContent === item.text
        && (row.querySelector(".recent-app")?.textContent ?? "") === (item.target_bundle ? appName(item.target_bundle) : "");
    });
    const settle = glide(() => list.children);
    if (!unchanged) list.replaceChildren(...todays.map(item => {
      const row = document.createElement("li");
      row.dataset.id = String(item.id);
      row.toggleAttribute("data-translated", item.translated === true);
      row.className = "recent-card";
      const time = document.createElement("time");
      const date = new Date(item.created_at);
      time.dateTime = date.toISOString();
      time.textContent = clock.format(date);
      const spoken = item.text.match(/\S+/g)?.length ?? 0, words = `${spoken.toLocaleString()} ${spoken === 1 ? "word" : "words"}`;
      time.dataset.hover = item.text.startsWith("[command] ") ? `Spoken command at ${time.textContent}` : `Dictated at ${time.textContent}: ${words}`;
      row.append(time);
      const name = typeof item.target_bundle === "string" ? appName(item.target_bundle) : "";
      if (name) {
        // Only the icon is drawn, or the first letter. The name is its tooltip.
        const app = appLabel(name);
        app.className = "recent-app";
        app.title = name;
        app.dataset.hover = `Dictated into ${name}`;
        if (!app.querySelector("img")) app.dataset.initial = Array.from(name)[0].toLocaleUpperCase();
        row.append(app);
      }
      const text = document.createElement("p"); text.className = "recent-text"; text.dir = "auto"; text.textContent = item.text; text.dataset.words = words;
      const actions = document.createElement("div"); actions.className = "recent-actions";
      if (item.translated || !item.text.startsWith("[command] ")) actions.append(correctionButton(item.text, item.translated));
      actions.append(copyButton(item.text));
      row.append(text, actions);
      return row;
    }));
    settle();
    for (const text of list.querySelectorAll<HTMLElement>(".recent-text")) {
      if (text.scrollHeight > text.clientHeight + 1) text.dataset.hover = `${text.dataset.words} in all. View all shows the whole text.`;
    }
    landedBefore(Array.isArray(items) ? items : []);
    today = todayStats(stats, todays, now);
    renderToday();
    message.hidden = todays.length > 0;
    message.dataset.kind = "empty";
    renderTodayCue();
    byId("home-history-retry").hidden = true;
  } catch {
    // Lasts until Keebye starts again: no retry, and no claim that it saves.
    const unavailable = await historyProblem() !== null;
    if (generation !== historyGeneration) return;
    list.replaceChildren(); message.hidden = false;
    message.dataset.kind = "error";
    message.textContent = unavailable ? "Saved history is not available. Choose View all to see why."
      : "Could not load recent dictations.";
    byId("home-history-retry").hidden = unavailable;
    byId("home-history-note").hidden = unavailable;
    today = null;
    renderToday();
  }
}

/**
 * The frameless window's own traffic lights. They act on click like macOS's:
 * the drag region never covers them (Tauri only drags from an element that
 * carries `data-tauri-drag-region` itself, never through a button), they dim
 * while the window is inactive, and the frame drops its rounded corners while
 * the window is maximized, so a zoomed window has no transparent corners.
 */
function wireWindowControls(reportError: (message: string) => void): void {
  const maximize = byId("window-maximize");
  const syncMaximized = async () => {
    try {
      const maximized = await getCurrentWindow().isMaximized();
      document.body.dataset.maximized = String(maximized);
      maximize.setAttribute("aria-label", maximized ? "Restore dashboard size" : "Maximize dashboard");
      maximize.dataset.hover = maximized ? "Return to the size before" : "Make this window fill the screen";
    } catch { /* Older permissions: the frame simply keeps its corners. */ }
  };
  for (const [id, action] of [["window-close", "close"], ["window-minimize", "minimize"], ["window-maximize", "toggleMaximize"]] as const) {
    const button = byId(id);
    // A press on a light must not start a window drag or focus the button.
    button.addEventListener("mousedown", event => event.preventDefault());
    button.addEventListener("click", () => {
      void Promise.resolve().then(() => getCurrentWindow()[action]()).then(() => { if (action === "toggleMaximize") void syncMaximized(); })
        .catch(() => reportError("Could not change the window. Try again."));
    });
  }
  const focused = (on: boolean) => { document.body.dataset.windowFocused = String(on); };
  focused(document.hasFocus());
  window.addEventListener("focus", () => focused(true));
  window.addEventListener("blur", () => focused(false));
  try { void getCurrentWindow().onResized(() => void syncMaximized()).catch(() => {}); } catch { /* Not in a Tauri window. */ }
  void syncMaximized();
}

/**
 * Slide the sidebar's one selection marker to the chosen page, so the change
 * reads as a move. The Account entry sits outside the list and has none.
 */
function moveIndicator(tab: HTMLElement): void {
  const nav = document.querySelector<HTMLElement>(".tabs");
  if (!nav) return;
  const inside = nav.contains(tab);
  nav.dataset.indicator = inside ? "on" : "off";
  if (!inside) return;
  nav.style.setProperty("--indicator-y", `${tab.offsetTop}px`);
  nav.style.setProperty("--indicator-h", `${tab.offsetHeight || 34}px`);
}

let navigate: (page: string, focusId?: string) => boolean = () => false;
/**
 * Open a page by its short name ("settings" for `tab-settings`) and, when
 * given, scroll to and focus one control on it. False for an unknown page.
 */
export const openPage = (page: string, focusId?: string): boolean => navigate(page, focusId);

/**
 * Wire the window chrome, the sidebar views and the dictation summaries.
 * `onView` is told which view was just opened so its owner can re-read what it
 * shows (drafts live in `factory.ts`, coding tasks in `tasks.ts`).
 */
export function wireDashboard(reportError: (message: string) => void, onView?: (tabId: string) => void): void {
  const tabs = [...document.querySelectorAll<HTMLButtonElement>('[role="tab"]')];
  const select = (index: number) => {
    tabs.forEach((tab, i) => {
      tab.setAttribute("aria-selected", String(i === index)); tab.tabIndex = i === index ? 0 : -1;
      byId(tab.getAttribute("aria-controls")!).hidden = i !== index;
    });
    byId("context-title").textContent = tabs[index].getAttribute("aria-label");
    moveIndicator(tabs[index]);
    const id = tabs[index].id;
    if (id === "tab-home") { void refreshReadiness(); void refreshSavedSummary(); void refreshHistory(); }
    if (id === "tab-insights") void refreshInsights();
    onView?.(id);
  };
  navigate = (page, focusId) => {
    const target = focusId ? document.getElementById(focusId) : null;
    // A control can have moved to another page since the link was written.
    const home = target?.closest('[role="tabpanel"]')?.id;
    const index = tabs.findIndex(tab => home ? tab.getAttribute("aria-controls") === home : tab.id === `tab-${page}`);
    if (index < 0) return false;
    select(index);
    if (target) {
      target.scrollIntoView?.({ block: "center" });
      // A row's first control can be a hidden filter or a switch that needs Pro.
      // Use the first one that takes focus, or the row itself. Never signing out.
      const controls = [target, ...target.querySelectorAll<HTMLElement>("*")]
        .filter(node => node.matches("input, select, textarea, button:not(#sign-out)") && !node.closest("[hidden]"));
      const focused = controls.some(control => { control.focus({ preventScroll: true }); return document.activeElement === control; });
      if (!focused) { target.tabIndex = -1; target.focus({ preventScroll: true }); }
    } else tabs[index].focus();
    return true;
  };
  tabs.forEach((tab, i) => {
    tab.addEventListener("click", () => select(i));
    tab.addEventListener("keydown", event => {
      const index = event.key === "Home" ? 0 : event.key === "End" ? tabs.length - 1 : ["ArrowRight", "ArrowDown"].includes(event.key) ? (i + 1) % tabs.length : ["ArrowLeft", "ArrowUp"].includes(event.key) ? (i + tabs.length - 1) % tabs.length : -1;
      if (index < 0) return;
      event.preventDefault(); select(index); tabs[index].focus();
    });
  });
  byId("open-factory").addEventListener("click", () => { void giveWay().catch(() => reportError("Could not open the Factory. Try again.")); });
  wireDashboardStage();
  const sayTerminals = (now?: TerminalsOverview) => { if (now) terminals = now; renderFactory(); };
  void listen<TerminalsOverview>("terminals-overview", event => sayTerminals(event.payload)).catch(() => {})
    .then(() => invoke<TerminalsOverview>("terminals_overview")).then(sayTerminals).catch(() => {});
  void Promise.all(["tasks-changed", "auth-state-changed"].map(name => listen(name, () => void refreshJobs()).catch(() => {}))).then(refreshJobs);
  for (const button of document.querySelectorAll<HTMLButtonElement>("[data-navigate]")) {
    button.addEventListener("click", async event => {
      // Once Resume has worked, the same button opens Settings. A double click is still only for Resume.
      if (event.detail > 1) return;
      if (button.id === "home-status-action" && button.dataset.navigate === "recheck") {
        await refreshReadiness();
        return;
      }
      if (button.id === "home-status-action" && button.dataset.navigate === "resume") {
        if (button.disabled) return;
        const held = button.matches(":focus-visible");
        button.disabled = true;
        try {
          await invoke("resume_dictation");
        } catch {
          reportError("Couldn’t resume. Try Enable Dictation in the Keebye menu.");
        } finally {
          button.disabled = false;
          // Switched off, the button lost the keyboard. It comes back unless the person went on.
          if (held && document.activeElement === document.body) button.focus({ preventScroll: true });
          void refreshReadiness();
        }
        return;
      }
      navigate(button.dataset.navigate ?? "", button.dataset.focus || undefined);
    });
  }
  byId("home-status-action").addEventListener("keydown", preventHeldActivation);
  wireFirstSteps();
  wireSpotlight(document);
  const toggle = byId("sidebar-toggle");
  const railTexts = tabs.map(button => [button, button.getAttribute("aria-label") ?? "", button.dataset.hover ?? ""] as const);
  let collapsed = false;
  try { const saved = localStorage.getItem(COLLAPSE_KEY); if (saved !== null) collapsed = saved === "true"; } catch { /* UI remains usable without storage. */ }
  const renderCollapse = (animate = false) => {
    const compact = collapsed || window.innerWidth <= 700;
    // Restore the saved width without first showing the full sidebar.
    document.body.toggleAttribute("data-animate-sidebar", animate);
    const moving = animate && prefersMotion() ? [...document.querySelectorAll<HTMLElement>('.context-bar, [role="tabpanel"]:not([hidden])')] : [];
    const before = moving[0]?.getBoundingClientRect().left ?? 0;
    document.body.dataset.collapsed = String(compact);
    toggle.setAttribute("aria-expanded", String(!compact));
    toggle.setAttribute("aria-label", compact ? "Expand sidebar" : "Collapse sidebar");
    toggle.dataset.hover = compact ? "Show the page names" : "Show only icons in the sidebar";
    // Without the names beside the icons the text says which page it is.
    for (const [button, name, text] of railTexts) button.dataset.hover = compact ? `${name}. ${text}` : text;
    const selected = tabs.find(tab => tab.getAttribute("aria-selected") === "true");
    if (selected) moveIndicator(selected);
    const way = before - (moving[0]?.getBoundingClientRect().left ?? 0);
    if (way) for (const part of moving) part.animate([{ transform: `translateX(${way}px)` }, { transform: "none" }], TRAVEL);
  };
  renderCollapse();
  window.addEventListener("resize", () => renderCollapse());
  // WebKit can run this file before the style sheet is there. The marker is measured again once it is.
  window.addEventListener("load", () => renderCollapse());
  toggle.addEventListener("click", () => {
    collapsed = !collapsed;
    renderCollapse(true);
    try { localStorage.setItem(COLLAPSE_KEY, String(collapsed)); } catch { /* Session preference still applies. */ }
  });
  wireWindowControls(reportError);
  const speech = byId("home-speech");
  speech.addEventListener("click", () => {
    const target = speech.dataset.focus ?? "stt-engine";
    const canFocus = !byId("canary-options").hidden && !byId(target).matches(":disabled");
    navigate("settings", canFocus ? target : "stt-engine");
  });
  byId("home-history").addEventListener("click", () => { void emit("open-history").catch(() => reportError("Could not open history. Try again.")); });
  byId("home-retry").addEventListener("click", () => { void refreshReadiness(); void refreshSavedSummary(); });
  byId("home-history-retry").addEventListener("click", () => void refreshHistory());
  const insightsOpen = () => !byId("panel-insights").hidden;
  // Attach before querying: the boot snapshot must not miss a transition.
  void Promise.all(["dictation-availability", "model-status", "model-download-done", "model-download-error", "auth-state-changed", "settings-changed"].map(name =>
    listen(name, () => afterPress(() => {
      // Discard both halves on a settings event so a new model reply cannot
      // expose the previous language while the new settings are in flight.
      effectiveSpeech = undefined;
      if (name === "settings-changed") {
        savedSpeech = undefined;
        void refreshSavedSummary();
      }
      renderSpeechRoute();
      void refreshReadiness();
    })).catch(() => { byId("home-retry").hidden = false; })
  )).then(() => void refreshReadiness());
  void listen("history-updated", () => { void refreshHistory(); if (insightsOpen()) void refreshInsights(); }).catch(() => {}).then(() => { void refreshHistory(); });
  // Regaining focus reconciles events missed while the window was inactive.
  window.addEventListener("focus", () => { void refreshJobs(); void refreshHistory(); void refreshSavedSummary(); void refreshReadiness(); if (insightsOpen()) void refreshInsights(); });
}
