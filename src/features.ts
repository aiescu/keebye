// What else Keebye does, on Home below the banner: a list, and beside it one
// sentence and one button for the chosen line.

import { write } from "./activation";
import { altGrHint, conflictingKeys, destinations, draftGesture, isDestination, reservedForAltGr } from "./factory-route";
import { shortcutFailure } from "./custom-hotkey";
import { isPro, type Plan } from "./pro";
import { giveWay } from "./stage";
import type { Settings } from "./settings-types";

const KEY = "keebye.features";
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
    : settings.hotkey !== "Custom" && reservedForAltGr(settings) ? altGrHint
    : settings.hotkey === "Custom" || conflictingKeys(settings) ? "Choose two different keys in Drafts to dictate a draft."
    : "";
}

/** The line for drafts: the gesture, or what to do instead. */
function sayDraft(): void {
  const problem = draftProblem(), dest = settings?.factory_destination, task = dest === "tasks";
  write(el("home-talk-title"), problem || !isDestination(dest) ? "Draft by voice" : task ? "Start a coding task" : "Draft in " + destinations[dest]);
  write(el("home-talk-text"), problem || draftGesture(settings!) + (task ? " Review before starting." : " Review before sending."));
}

// --- The list -------------------------------------------------------------------

function choose(id: string): void {
  for (const tab of all("#features [aria-selected]")) {
    tab.setAttribute("aria-selected", String(tab.id === id));
    tab.tabIndex = tab.id === id ? 0 : -1;
    el(tab.id + "-panel").hidden = tab.id !== id;
  }
}

// --- What Home calls ------------------------------------------------------------

/** The settings, or null when they could not be read. */
export function renderFeatures(next: Settings | null): void {
  settings = next;
  sayDraft();
}

export function renderFeaturePlan(auth: Plan): void {
  const pro = isPro(auth);
  proCheckDue = auth.authenticated && auth.premium_verification_required === true;
  codingNeedsPro = auth.authenticated && (proCheckDue || !pro);
  for (const word of all(".feature-pro")) word.hidden = pro;
  sayDraft();
}

const wanted = (): boolean => { try { return localStorage.getItem(KEY) !== "hidden"; } catch { return true; } };

export function wireFeatures(reportError: (message: string) => void): void {
  const panel = el("features"), again = el("features-shown") as HTMLInputElement;
  const showPanel = (on: boolean) => {
    if (!on && panel.contains(document.activeElement)) el("tab-home").focus();
    panel.hidden = !on;
    again.checked = on;
  };
  const keep = (on: boolean) => {
    try { if (on) localStorage.removeItem(KEY); else localStorage.setItem(KEY, "hidden"); } catch { /* It is back the next time. */ }
    showPanel(on);
  };
  showPanel(wanted());
  el("features-hide").addEventListener("click", () => keep(false));
  again.addEventListener("change", () => keep(again.checked));

  const tabs = all("#features [aria-selected]");
  tabs.forEach((tab, i) => {
    tab.addEventListener("click", () => choose(tab.id));
    tab.addEventListener("keydown", event => {
      const next = { ArrowDown: i + 1, ArrowRight: i + 1, ArrowUp: i - 1, ArrowLeft: i - 1, Home: 0, End: tabs.length - 1 }[event.key];
      if (next === undefined) return;
      event.preventDefault();
      const to = tabs[(next + tabs.length) % tabs.length];
      choose(to.id);
      to.focus();
    });
  });
  for (const button of all("#features [data-open-factory]")) {
    button.addEventListener("click", () => { void giveWay().catch(() => reportError("Could not open the Factory. Try again.")); });
  }
}
