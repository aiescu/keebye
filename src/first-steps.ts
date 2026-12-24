import { watchLanding } from "./landing";
import type { Settings } from "./settings-types";

/** What a new user did so far, as a list of steps, or "gone" once they put the
 * list away. Absent for everyone who set Keebye up before the list existed. */
const KEY = "keebye.first_steps";
const STEPS = ["app", "word", "cleanup"] as const;
type Step = (typeof STEPS)[number];

function read(): Step[] | null {
  try {
    const saved: unknown = JSON.parse(localStorage.getItem(KEY) ?? "null");
    return Array.isArray(saved) ? STEPS.filter(step => saved.includes(step)) : null;
  } catch { return null; }
}

function write(value: Step[] | "gone"): void {
  try { localStorage.setItem(KEY, JSON.stringify(value)); } catch { /* The list is a convenience. */ }
}

/** Setup ends for the first time. Home greets the person with the list. */
export function openFirstSteps(landed: boolean): void {
  try { if (localStorage.getItem(KEY) !== null) return; } catch { return; }
  write(landed ? ["app"] : []);
}

/** Told whether the list asks for a word now. */
let asksForWord: (open: boolean) => void = () => {};

function render(done = read()): void {
  const list = document.getElementById("first-steps")!;
  const hidden = !done || done.length === STEPS.length;
  asksForWord(!hidden && !done.includes("word"));
  if (hidden && list.contains(document.activeElement)) document.getElementById("tab-home")!.focus();
  list.hidden = hidden;
  for (const row of list.querySelectorAll<HTMLElement>("[data-first]")) {
    const ticked = done?.includes(row.dataset.first as Step) ?? false;
    row.toggleAttribute("data-done", ticked);
    row.querySelector(".visually-hidden")!.textContent = ticked ? "Done." : "";
    for (const part of row.querySelectorAll<HTMLElement>("p, button")) part.hidden = ticked;
  }
}

/** A tick stays, also when the word is taken out again. */
function tick(...steps: Step[]): void {
  const done = read();
  if (!done || steps.every(step => done.includes(step))) return;
  write([...done, ...steps]);
  render();
}

export function renderFirstSteps(settings: Settings): void {
  render();
  if (settings.dictionary?.length) tick("word");
  if (settings.polish_mode !== "rule_based" || settings.enhancement_default === false
    || Object.keys(settings.per_app_enhancement ?? {}).length) tick("cleanup");
}

/** History knows a dictation that ended while this window was closed. */
export function landedBefore(items: Array<{ target_bundle?: string | null }>): void {
  if (items.some(item => item.target_bundle && !/keebye/i.test(item.target_bundle))) tick("app");
}

export function wireFirstSteps(onWord = asksForWord): void {
  asksForWord = onWord;
  watchLanding(() => read() !== null, () => tick("app"));
  document.querySelector('[data-first="cleanup"] button')!.addEventListener("click", () => tick("cleanup"));
  document.getElementById("first-steps-hide")!.addEventListener("click", () => { write("gone"); render(); });
}
