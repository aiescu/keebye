// What else Keebye does, on Home below the banner: a list, and beside it a small
// stage that plays the chosen line. The parts on the stage look like the app's
// own, drawn with HTML and features.css.
//
// A scene is a drawing and a few beats. A part with `data-from` and `data-to` is
// there between two of them, and the last beat is the moment that says the most.
// A scene plays once when it is chosen or first seen, and then stands still there.

import { write } from "./activation";
import { CAPTIONS } from "./dictation-words";
import { altGrHint, conflictingKeys, customHint, destinations, draftGesture, isDestination, reservedForAltGr } from "./factory-route";
import { factoryKeys, formatHotkey, physicalKey, shortcutFailure } from "./custom-hotkey";
import { figure, setFigure, type FigureState } from "./figures";
import { prefersMotion } from "./motion";
import { isWindows } from "./platform";
import { isPro, type Plan } from "./pro";
import { giveWay } from "./stage";
import type { Settings } from "./settings-types";

/** `KEY` is there once the panel was put away, `PLAYED` once a scene has played. */
const KEY = "keebye.features", PLAYED = "keebye.features.played";
const recall = (key: string): string | null => { try { return localStorage.getItem(key); } catch { return null; } };
const el = (id: string) => document.getElementById(id)!;
const all = (selector: string) => [...document.querySelectorAll<HTMLElement>(selector)];

// --- The keys that are set ------------------------------------------------------

let settings: Settings | null = null;
/** Signed in without Pro, which coding tasks need, or with an online check of Pro that is overdue. */
let codingNeedsPro = false, proCheckDue = false;

/** Why the second shortcut makes no draft now, or "" when it does. */
function draftProblem(): string {
  if (!settings) return "Draft for ChatGPT or Claude.";
  const locked = codingNeedsPro && settings.factory_destination === "tasks";
  return shortcutFailure(settings) ? "Check your dictation shortcut in Settings before drafting by voice."
    : locked && proCheckDue && settings.factory_target ? "Coding tasks are paused. Check Pro access in Account, or choose ChatGPT or Claude."
    : locked || !settings.factory_target ? "The draft shortcut is off. Turn it on to draft for ChatGPT or Claude."
    : settings.hotkey === "Custom" ? customHint("draft")
    : reservedForAltGr(settings) ? altGrHint
    : conflictingKeys(settings) ? "Choose two different keys in Drafts to dictate a draft."
    : "";
}

/** The key that dictates now. */
function dictationKey(): string {
  const refused = settings && shortcutFailure(settings);
  return !settings ? "" : refused ? physicalKey(refused.armed) : formatHotkey(settings);
}

/** The keys that begin a draft, or none while they are no pair. */
function draftKeys(): string[] {
  return !settings || shortcutFailure(settings) || settings.hotkey === "Custom" || conflictingKeys(settings) ? [] : factoryKeys(settings);
}

/** The line for drafts: the gesture, or what to do instead. */
function sayDraft(): void {
  const problem = draftProblem(), dest = settings?.factory_destination, task = dest === "tasks";
  write(el("home-talk-title"), problem || !isDestination(dest) ? "Draft by voice" : task ? "Start a coding task" : "Draft in " + destinations[dest]);
  write(el("home-talk-text"), problem || draftGesture(settings!) + (task ? " Review before starting." : " Review before sending."));
}

// --- The scenes -----------------------------------------------------------------

/** `beats` says when each step after the first begins, in milliseconds. */
interface Scene { beats: number[]; draw(): string; poses?: FigureState[] }

const app = (name: string) => `<img class="app-icon" src="/icons/apps/${name}.png" alt="" draggable="false">`;
/** There from one beat on, until another one or to the end. */
const during = (from: number, to?: number) => `data-from="${from}"` + (to === undefined ? "" : ` data-to="${to}"`);
/** The pill, there while somebody speaks. `words` are the last ones it heard. */
const pill = (when: string, words = "", caption = "Listening") =>
  `<div class="fs-pill" ${when}><i class="fs-mic"></i><span class="fs-bars">${"<i></i>".repeat(10)}</span><b class="fs-label">${caption}</b>${words && `<span class="fs-heard">${words}</span>`}</div>`;
/** A key that is down between two beats. What stands on it is filled in afterwards, as text. */
const key = (which: "dictate" | "first" | "second", from: number, to: number) => `<kbd class="fs-key" data-key="${which}" data-from="${from}" data-to="${to}"></kbd>`;
/** On the left what one does, with the pill below it and then `after` in its place. On the right the app where it lands. */
const beside = (hands: string, spoken: string, after: string, lands: string) =>
  `<div class="fs-beside"><div class="fs-hands">${hands}</div><div class="fs-below">${spoken}${after}</div><div class="fs-window">${lands}</div></div>`;
const pane = (icon: string, project: string, state: string, body: string, asked = "") =>
  `<div class="fs-pane"${asked}><div class="fs-pane-head">${app(icon)}<b>${project}</b>${state}</div><pre>${body}</pre></div>`;
const chip = (state: string, word: string, when = "") => `<span class="fs-chip" data-state="${state}"${when}>${word}</span>`;

/** A draft on its way to the app that is chosen, or to the task that waits for a check. */
function draft(): string {
  const dest = settings?.factory_destination, keys = `${key("first", 1, 3)}<span>then</span>${key("second", 2, 3)}`;
  if (dest === "tasks" && !draftProblem()) {
    const codex = settings?.task_agent === "codex";
    return beside(keys, pill(during(2, 3), "", CAPTIONS.task.title), `<q data-from="3">Sort the list by date</q>`,
      `<div class="fs-window-head">${app(codex ? "codex" : "claude-code")}<b>${codex ? "Codex" : "Claude Code"}</b></div>
      <div class="fs-field"><p data-from="3">Sort the list by date.</p></div><span class="fs-start" data-from="3">Start task</span>`);
  }
  const claude = dest === "claude";
  return beside(keys, pill(during(2, 3), "", app(claude ? "claude" : "chatgpt") + (claude ? CAPTIONS.claude : CAPTIONS.chatgpt).title), `<q data-from="3">Plan three days in Lisbon</q>`,
    `<div class="fs-window-head">${app(claude ? "claude" : "chatgpt")}<b>${claude ? "Claude" : "ChatGPT"}</b></div>
    <div class="fs-field"><p data-from="3">Plan three days in Lisbon.</p><span class="fs-send" data-from="3"><i class="glyph g-arrow-forward"></i></span></div>`);
}

const ASKED = "Write a friendly note to Nora. Her order comes on Thursday.";
const scenes: Record<string, Scene> = {
  "feature-kee": {
    beats: [500, 2000, 2800, 3700, 4900, 6300],
    poses: ["resting", "ready", "ready", "working", "ready", "ready", "ready"],
    draw: () => `<div class="fs-chat">
      <p class="fs-said" ${during(3)}>${ASKED}</p>
      <div class="fs-reply">
        <div class="fs-field" data-to="3"><p class="fs-empty" data-to="2">Ask a question or describe the work</p><p ${during(2, 3)}>${ASKED}</p><span class="fs-send" ${during(2)}><i class="glyph g-arrow-forward"></i></span></div>
        <p class="fs-step" ${during(3, 4)}>Thinking</p>
        <p class="fs-letter" ${during(4)}>Hi Nora, your order arrives on Thursday. Thanks for waiting.</p>
      </div>${pill(during(1, 2), "comes on Thursday")}${pill(during(5), "And now in French")}</div>`,
  },
  "feature-agents": {
    beats: [600, 1500, 2200, 4400],
    draw: () => `<div class="fs-panes">
      ${pane("claude-code", "harbor-web", chip("working", "Working"), "<b>> Fix the cart total</b>\n<i>●</i> Edit total.ts\n<i>●</i> Run npm test")}
      ${pane("codex", "search", chip("working", "Working", ` data-to="1"`) + chip("needs", "Needs you", " " + during(1)),
        `<b>> Import large files</b>\n<i>●</i> Edit import.ts\n<span ${during(1)}><i>●</i> Rebuild the index?</span>`, " " + during(2))}
      ${pane("claude-code", "field-notes", chip("ready", "Finished"), "<b>> Check the links</b>\n<i>●</i> Two dead links in\n  setup.md")}
      </div>${pill(during(3), "Yes, rebuild it now")}`,
  },
  "feature-draft": { beats: [500, 1000, 2900], draw: draft },
  "feature-name": {
    beats: [700, 1500, 2500, 3900],
    draw: () => beside(`<b class="fs-word" data-from="1">Shivon</b><i class="glyph g-arrow-forward" data-from="1"></i><b class="fs-word" data-from="2">Siobhan</b>`,
      pill(during(3, 4)), `<span data-from="2" data-to="3">In your dictionary</span><span data-from="4">In your dictionary</span>`,
      `<p>${app("slack")}<span><mark data-from="1" data-to="3">Shivon</mark> can join at three.</span></p>
      <p data-from="4">${app("slack")}<span><mark data-from="4">Siobhan</mark> would like the notes first.</span></p>`),
  },
  "feature-text": {
    beats: [600, 2200, 2500],
    draw: () => beside(key("dictate", 1, 2), pill(during(1, 2)), `<q data-from="2">my sign off</q>`,
      `<p>${app(isWindows() ? "chrome" : "mail")}<span>Thanks for the photos. See you soon.</span></p>
      <p class="fs-landed" data-from="3">Best wishes,\nNora Berg\nHarbor Studio, Dublin</p>`),
  },
};

// --- The stage ------------------------------------------------------------------

const last = () => scenes[chosen].beats.length;
let chosen = "feature-kee";
/** Where the scene stands. The first one waits at its beginning until most of it is in view. */
let step = 0;
let timers: ReturnType<typeof setTimeout>[] = [];
/** The first scene plays by itself once, not once per start: every opening of the window is a new page.
 * Nothing is drawn before somebody can see it. */
let greeted = false, inView = false, seen = false;

const stage = () => el(chosen + "-panel").querySelector<HTMLElement>(".feature-stage")!;

function show(to: number): void {
  step = to;
  for (const part of stage().querySelectorAll<HTMLElement>("[data-from], [data-to]")) {
    part.toggleAttribute("data-on", to >= Number(part.dataset.from ?? 0) && to < Number(part.dataset.to ?? Infinity));
  }
  stage().toggleAttribute("data-playing", to < last());
  const kee = stage().querySelector<HTMLElement>(".figure"), poses = scenes[chosen].poses;
  if (kee && poses) setFigure(kee, poses[to]);
}

const drawn = new WeakMap<HTMLElement, string>();
/** Draw the chosen scene, or what changed on it, at the beat where it stands. */
function draw(): void {
  if (!seen) return;
  const node = stage(), { draw, poses } = scenes[chosen], html = draw();
  if (drawn.get(node) !== html) {
    drawn.set(node, html);
    node.innerHTML = html;
    if (poses) node.firstElementChild!.append(figure(poses[step], "notice"));
  }
  const [first, second] = draftKeys(), names: Record<string, string | undefined> = { dictate: dictationKey(), first, second };
  for (const cap of node.querySelectorAll<HTMLElement>("[data-key]")) {
    cap.textContent = names[cap.dataset.key!] ?? "";
    // Without the keys nobody has to be told in which order they come.
    cap.closest<HTMLElement>(".fs-hands")!.hidden = !cap.textContent;
  }
  show(step);
}

/** What still moves goes to its result, at once. */
function rest(): void {
  if (!timers.length) return;
  timers.forEach(clearTimeout);
  timers = [];
  show(last());
}

function play(): void {
  greeted = true;
  if (!prefersMotion() || document.hidden) return;
  try { localStorage.setItem(PLAYED, "yes"); } catch { /* It plays again the next time. */ }
  show(0);
  timers = scenes[chosen].beats.map((at, i) => setTimeout(() => { show(i + 1); if (step === last()) timers = []; }, at));
}

/** Somebody can see the stage now, or no longer. */
function look(): void {
  if (!inView || document.hidden) rest(); else if (!greeted) play();
}

function turnTo(id: string): void {
  rest();
  chosen = id;
  step = last();
  for (const tab of all("#features [aria-selected]")) {
    tab.setAttribute("aria-selected", String(tab.id === id));
    tab.tabIndex = tab.id === id ? 0 : -1;
    el(tab.id + "-panel").hidden = tab.id !== id;
  }
  draw();
}

function choose(id: string): void {
  seen = true;
  turnTo(id);
  play();
}

// --- What Home calls ------------------------------------------------------------

/** The settings, or null when they could not be read. */
export function renderFeatures(next: Settings | null): void {
  settings = next;
  sayDraft();
  draw();
}

export function renderFeaturePlan(auth: Plan): void {
  const pro = isPro(auth);
  proCheckDue = auth.authenticated && auth.premium_verification_required === true;
  codingNeedsPro = auth.authenticated && (proCheckDue || !pro);
  for (const word of all(".feature-pro")) word.hidden = pro;
  sayDraft();
  draw();
}

/** Whether the list offers to teach Keebye a name. "First steps" above it may be asking for a word already. */
export function offerName(on: boolean): void {
  el("feature-name").hidden = !on;
  if (!on && chosen === "feature-name") turnTo("feature-kee");
}

export function wireFeatures(reportError: (message: string) => void): void {
  const panel = el("features"), again = el("features-shown") as HTMLInputElement;
  const showPanel = (on: boolean) => {
    if (!on && panel.contains(document.activeElement)) el("tab-home").focus();
    panel.hidden = !on;
    again.checked = on;
    if (!on) rest();
  };
  const keep = (on: boolean) => {
    try { if (on) localStorage.removeItem(KEY); else localStorage.setItem(KEY, "hidden"); } catch { /* It is back the next time. */ }
    showPanel(on);
  };
  greeted ||= recall(PLAYED) !== null;
  if (greeted || !prefersMotion()) step = last();
  showPanel(recall(KEY) !== "hidden");
  el("features-hide").addEventListener("click", () => keep(false));
  again.addEventListener("change", () => keep(again.checked));

  for (const tab of all("#features [aria-selected]")) {
    tab.addEventListener("click", () => choose(tab.id));
    tab.addEventListener("keydown", event => {
      const tabs = all("#features [aria-selected]:not([hidden])"), i = tabs.indexOf(tab);
      const next = { ArrowDown: i + 1, ArrowRight: i + 1, ArrowUp: i - 1, ArrowLeft: i - 1, Home: 0, End: tabs.length - 1 }[event.key];
      if (next === undefined) return;
      event.preventDefault();
      const to = tabs[(next + tabs.length) % tabs.length];
      choose(to.id);
      to.focus();
    });
  }
  for (const button of all("#features [data-open-factory]")) {
    button.addEventListener("click", () => { void giveWay(button.dataset.openFactory).catch(() => reportError("Could not open the Factory. Try again.")); });
  }

  document.addEventListener("visibilitychange", look);
  if (typeof IntersectionObserver === "function") {
    new IntersectionObserver(entries => {
      const { isIntersecting, intersectionRatio } = entries[entries.length - 1];
      if (isIntersecting && !seen) { seen = true; draw(); }
      inView = intersectionRatio >= .6;
      look();
    }, { threshold: [0, .6] }).observe(panel.querySelector(".features-card")!);
  }
}
