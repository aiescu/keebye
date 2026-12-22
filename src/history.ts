// Dictation-history window. Lists saved dictations (newest first) from the local
// SQLite store via IPC, 200 at a time, with search, per-row copy/delete, and a
// two-click "Clear all". Refreshes live when the session records a new dictation
// (`history-updated`). History rows contain text and metadata only.

import { wireHover } from "./hover";
import { glide, wireThemeChange } from "./motion";
import { preventHeldActivation } from "./activation";
import { canaryLabel, isCanary } from "./canary";
import { correctionButton, syncCorrectionSession, type CorrectionSession } from "./correction";
import { appName } from "./app-name";
import { appLabel, glyph } from "./app-icons";
import { copyShortcut, copyText, firstWords } from "./copy";
import { historyProblem } from "./history-problem";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

/** Mirrors `db::Dictation` in src-tauri/src/db.rs (serde snake_case). */
interface Dictation {
  id: number;
  created_at: number;
  text: string;
  engine: string;
  language: string;
  translated: boolean;
  target_bundle: string | null;
  char_count: number;
}

/** Rows read at a time. */
const PAGE = 200;
/** `history_search` returns the newest matches, never more than this. */
const SEARCH_LIMIT = 500;

const barEl = document.querySelector<HTMLElement>(".bar")!;
const listEl = document.getElementById("list") as HTMLElement;
const noteEl = document.getElementById("note") as HTMLElement;
const olderEl = document.getElementById("older") as HTMLButtonElement;
const retryEl = document.getElementById("retry") as HTMLButtonElement;
const emptyEl = document.getElementById("empty") as HTMLElement;
const searchEl = document.getElementById("search") as HTMLInputElement;
const emptyHistory = emptyEl.textContent;
const clearEl = document.getElementById("clear") as HTMLButtonElement;
const statusEl = document.getElementById("status") as HTMLElement;

/** The rows are gone, but their words may still be in the file. Any later deletion cleans all of it. */
const NOT_CLEANED = "Deleted, but the history file could not be cleaned completely. Free up disk space, then delete another dictation or clear all.";

let statusTimer: number | undefined;
function flash(text: string, error = false): void {
  statusEl.textContent = text;
  statusEl.dataset.tone = error ? "error" : "ok";
  if (statusTimer !== undefined) clearTimeout(statusTimer);
  // An error says what to do about it, which takes longer to read than "History cleared".
  statusTimer = window.setTimeout(() => (statusEl.textContent = ""), error ? 6000 : 1600);
}

// A format keeps the time zone it was made in, so none is kept.
function dayName(date: Date): string {
  const now = new Date();
  const yesterday = new Date(now.getFullYear(), now.getMonth(), now.getDate() - 1);
  if (date.toDateString() === now.toDateString()) return "Today";
  if (date.toDateString() === yesterday.toDateString()) return "Yesterday";
  const year = date.getFullYear() === now.getFullYear() ? undefined : "numeric";
  return new Intl.DateTimeFormat(undefined, { weekday: "long", month: "long", day: "numeric", year }).format(date);
}

function engineLabel(engine: string, language: string, translated: boolean): string {
  if (isCanary(engine)) return `${canaryLabel(engine)} · ${language}${translated ? " → en" : ""}`;
  switch (engine) {
    case "native":
      return "Apple Speech";
    case "cloud":
      return "Cloud";
    case "parakeet_int8_202612":
      return "Parakeet · Dec 2026";
    case "parakeet_fp32":
      return "Parakeet FP32";
    default:
      return "Parakeet";
  }
}

/** The copy button of Home's rows. A refused clipboard only relabels it. */
function copyButton(text: string): HTMLButtonElement {
  const button = document.createElement("button");
  button.type = "button";
  button.className = "copy";
  const label = `Copy dictation: ${firstWords(text)}`;
  button.setAttribute("aria-label", label);
  button.title = "Copy";
  button.dataset.hover = "Copies this dictation";
  button.append(glyph("content-copy"));
  let timer: number | undefined;
  button.addEventListener("click", async () => {
    const ok = await copyText(text);
    button.setAttribute("aria-label", ok ? "Copied" : "Could not copy");
    button.title = button.dataset.hover = ok ? "Copied" : `Could not copy. Select the text and press ${copyShortcut()}.`;
    button.dataset.copied = String(ok);
    if (timer !== undefined) clearTimeout(timer);
    timer = window.setTimeout(() => {
      button.setAttribute("aria-label", label);
      button.title = "Copy";
      button.dataset.hover = "Copies this dictation";
      delete button.dataset.copied;
    }, 1600);
  });
  return button;
}

function createRow(d: Dictation, at: string, canEdit: boolean): HTMLLIElement {
  const li = document.createElement("li");
  li.className = "entry";

  const time = document.createElement("time");
  time.dateTime = new Date(d.created_at).toISOString();
  time.textContent = at;
  const engine = engineLabel(d.engine, d.language, d.translated);
  // The badge with the engine fades as soon as the pointer is on the row, so its words are here too.
  time.dataset.hover = `${d.text.startsWith("[command] ") ? "Spoken command" : "Dictated"} on ${new Date(d.created_at).toLocaleDateString(undefined, { dateStyle: "medium" })} at ${at} with ${engine}`;
  li.append(time);
  const name = d.target_bundle ? appName(d.target_bundle) : "";
  if (name) {
    // Only the icon is drawn, or the first letter. The name is its tooltip.
    const app = appLabel(name);
    app.className = "app";
    app.title = name;
    app.dataset.hover = `Dictated into ${name}`;
    if (!app.querySelector("img")) app.dataset.initial = Array.from(name)[0].toLocaleUpperCase();
    li.append(app);
  }

  const body = document.createElement("p");
  body.className = "text";
  body.dir = "auto";
  body.textContent = d.text;
  const badge = document.createElement("span");
  badge.className = "badge";
  badge.textContent = engine;

  const actions = document.createElement("div");
  actions.className = "actions";
  if (canEdit && (d.translated || !d.text.startsWith("[command] "))) actions.append(correctionButton(d.text, d.translated));
  const del = document.createElement("button");
  del.type = "button";
  del.className = "danger";
  del.textContent = "Delete";
  del.dataset.hover = "Deletes this dictation at once. There is no undo.";
  // After a delete the keyboard is on the next one, where this is all a screen reader says.
  del.setAttribute("aria-label", `Delete dictation: ${firstWords(d.text)}`);
  del.addEventListener("click", async event => {
    // The list moves up after a delete, so a double-click would take the next one too.
    if (event.detail > 1) return;
    try {
      const cleaned = await invoke<boolean>("history_delete", { id: d.id });
      await refresh();
      if (!cleaned) flash(NOT_CLEANED, true);
    } catch (e) {
      flash(`Delete failed: ${e}`, true);
    }
  });
  actions.append(copyButton(d.text), del);

  li.append(body, badge, actions);
  return li;
}

interface Day { date: Date; heading: HTMLElement; list: HTMLElement }

function createDay(date: Date): Day {
  const heading = document.createElement("h2");
  heading.className = "day";
  const list = document.createElement("ul");
  list.className = "entries";
  return { date, heading, list };
}

/** Make `nodes` the children of `parent`. What is already in place is left alone, with its focus and any press on it. */
function arrange(parent: Element, nodes: Element[]): void {
  const kept = new Set(nodes);
  for (const child of Array.from(parent.children)) if (!kept.has(child)) child.remove();
  let next = parent.firstElementChild;
  for (const node of nodes) {
    if (node === next) next = next.nextElementSibling;
    else parent.insertBefore(node, next);
  }
}

// The mounted rows by everything they show. An id alone is not enough: SQLite
// gives the id of a deleted newest dictation to the next one.
let rows = new Map<string, HTMLLIElement>();
let days = new Map<string, Day>();

function nameDays(): void {
  for (const { date, heading } of days.values()) {
    const name = dayName(date);
    if (heading.textContent !== name) heading.textContent = name;
  }
}

/**
 * What the keyboard is on. Chromium also leaves the focus on a button that was
 * clicked, without showing it. Moving that one on would let the next space,
 * meant to scroll, delete another dictation.
 */
const keyboardAt = () => document.activeElement?.matches(":focus-visible") ? document.activeElement : null;

/** Show `items`. With `inPlace`, what the user is looking at stays where it is. */
function render(items: Dictation[], canEdit: boolean, inPlace: boolean): void {
  const before = [...rows.values()];
  const settle = inPlace ? glide(() => rows.values()) : undefined;
  // Once the first row is under the header, rows added above would push the
  // others down. WebKit does not correct that by itself. At the very top
  // nothing is held, so a new dictation comes into view.
  const edge = barEl.getBoundingClientRect().bottom;
  const scrolled = inPlace && before.length > 0 && before[0].getBoundingClientRect().top < edge;
  const held = scrolled ? before.findIndex(row => row.getBoundingClientRect().bottom > edge) : -1;
  const top = held < 0 ? 0 : before[held].getBoundingClientRect().top;
  const button = keyboardAt();
  const focused = before.findIndex(row => row.contains(button));

  const nextRows: typeof rows = new Map();
  const nextDays: typeof days = new Map();
  const entries = new Map<string, HTMLLIElement[]>();
  const clock = new Intl.DateTimeFormat(undefined, { hour: "numeric", minute: "2-digit" });
  for (const d of items) {
    const date = new Date(d.created_at);
    const at = clock.format(date);
    const key = JSON.stringify([d, at]);
    const row = rows.get(key) ?? createRow(d, at, canEdit);
    nextRows.set(key, row);
    const day = date.toDateString();
    if (!nextDays.has(day)) {
      const known = days.get(day) ?? createDay(date);
      known.date = date;
      nextDays.set(day, known);
      entries.set(day, []);
    }
    entries.get(day)!.push(row);
  }
  rows = nextRows;
  days = nextDays;
  days.forEach(({ list }, day) => arrange(list, entries.get(day)!));
  arrange(listEl, [...days.values()].flatMap(({ heading, list }) => [heading, list]));
  nameDays();
  emptyEl.hidden = items.length > 0;

  if (!inPlace) document.documentElement.scrollTop = 0;
  // If the row that was held is gone, the next one takes its place.
  const anchor = held < 0 ? undefined : before.slice(held).find(row => row.isConnected);
  const moved = anchor ? anchor.getBoundingClientRect().top - top : 0;
  if (moved) document.documentElement.scrollTop += moved;
  settle?.();

  // The keyboard goes on at the same button of the next row, or of the one
  // before. Without such a button that is never the one that deletes.
  if (focused >= 0 && !before[focused].isConnected) {
    const near = before.slice(focused).find(row => row.isConnected) ?? before.slice(0, focused).reverse().find(row => row.isConnected);
    (near?.querySelector<HTMLElement>(`.${button!.className}`) ?? near?.querySelector<HTMLElement>(".copy") ?? searchEl).focus();
  }
}

/** What follows the last row: the way to older ones, or a sentence. */
function renderEnd(more: boolean, note = ""): void {
  olderEl.hidden = !more;
  olderEl.textContent = "Show older";
  olderEl.removeAttribute("aria-disabled");
  retryEl.hidden = true;
  noteEl.textContent = note;
}

// Rows must not move away from under a press, or the click that ends it is lost.
let pressed = false;
document.addEventListener("pointerdown", event => { pressed = event.button === 0 && !!(event.target as Element).closest("button"); });
for (const end of ["pointerup", "pointercancel"]) document.addEventListener(end, () => { pressed = false; });
/** Waits for the press to end, but not for one that never does. */
async function released(): Promise<void> {
  for (let i = 0; pressed && i < 40; i++) await new Promise(resolve => setTimeout(resolve, 50));
}

// A new search or deletion can finish before the previous IPC call returns.
let generation = 0;
/** What is on screen, and the search it answers. */
let shown: Dictation[] = [];
let shownQuery = "";
/** False from the moment the whole list has to be read again until that has worked. */
let upToDate = false;
/** How many rows the list reads. "Show older" raises it. */
let wanted = PAGE;

async function refresh(older = false): Promise<void> {
  // Only the next page is missing, unless the rows above it are being read again too.
  const from = older && upToDate ? shown.length : 0;
  if (!from) upToDate = false;
  const request = ++generation;
  const q = searchEl.value.trim();
  try {
    // A dictation saved between two pages moves the last row of one to the top
    // of the next. Each is listed once here, and `history-updated` reads all again.
    const found = new Map(shown.slice(0, from).map(d => [d.id, d]));
    let more = false;
    if (q) {
      for (const d of await invoke<Dictation[]>("history_search", { query: q })) found.set(d.id, d);
    } else {
      // Back from a search the list starts at its top again, so hundreds of older rows need not be built first.
      if (!older && q !== shownQuery) wanted = PAGE;
      let count = wanted;
      for (let offset = from; offset < count; offset += PAGE) {
        const page = await invoke<Dictation[]>("history_list", { limit: PAGE, offset });
        if (request !== generation) return;
        // New ones at the top must not push the last ones off the end.
        if (!offset && !shownQuery) count += Math.max(0, page.findIndex(d => d.id === shown[0]?.id));
        for (const d of page) if (found.size < count) found.set(d.id, d);
        more = page.length >= PAGE || offset + page.length > count;
        if (page.length < PAGE) break;
      }
    }
    const canEdit = await sessionReady;
    await released();
    if (request !== generation) return;
    emptyEl.textContent = q ? "No matching dictations. Try a different word or phrase." : emptyHistory;
    const asked = [olderEl, retryEl].find(button => button === keyboardAt());
    const loading = olderEl.hasAttribute("aria-disabled");
    const had = shown.length;
    const items = [...found.values()];
    render(items, canEdit, q === shownQuery);
    shown = items;
    shownQuery = q;
    upToDate = true;
    if (!q) wanted = Math.max(PAGE, items.length);
    renderEnd(more, q && items.length >= SEARCH_LIMIT
      ? `Only the newest ${SEARCH_LIMIT} matches are shown. Use a longer phrase to find older ones.` : "");
    // The button that was pressed has moved down or gone, so the keyboard goes on at the first row that was added.
    if (asked && (asked.hidden || loading)) {
      const mounted = [...rows.values()];
      const row = mounted[had] ?? mounted[mounted.length - 1];
      (row?.querySelector("button") ?? searchEl).focus({ preventScroll: true });
    }
  } catch (e) {
    const problem = await historyProblem();
    if (request !== generation) return;
    if (problem) {
      // It lasts until Keebye starts again, so it stays on screen. There is
      // nothing to clear either.
      emptyEl.textContent = problem;
      emptyEl.classList.add("problem");
      clearEl.disabled = true;
      render([], false, false);
      renderEnd(false);
      return;
    }
    // The sentence below stays the same when trying again fails too, so say that it was tried.
    if (!older && (shown.length || !retryEl.hidden)) flash(`Could not load history: ${e}`, true);
    if (shown.length) {
      renderEnd(!olderEl.hidden, older ? "Could not load older dictations. Try again." : noteEl.textContent ?? "");
      return;
    }
    // There are no rows to look at, so this stays until a load works.
    emptyEl.textContent = "Could not load your dictations. If this keeps happening, restart Keebye.";
    emptyEl.hidden = false;
    retryEl.hidden = false;
  }
}

// A held key must not press the button the focus moves to.
for (const el of [listEl, olderEl, retryEl] as HTMLElement[]) el.addEventListener("keydown", preventHeldActivation);
retryEl.addEventListener("click", () => void refresh());
olderEl.addEventListener("click", () => {
  // It keeps the focus while it loads, so it is not really disabled.
  if (olderEl.getAttribute("aria-disabled") === "true") return;
  olderEl.setAttribute("aria-disabled", "true");
  olderEl.textContent = "Loading…";
  wanted = shown.length + PAGE;
  void refresh(true);
});

// Two-click confirm for the destructive clear (no dialog dependency).
let clearArmed = false;
let clearTimer: number | undefined;
function disarmClear(): void {
  if (clearTimer !== undefined) clearTimeout(clearTimer);
  clearTimer = undefined;
  clearArmed = false;
  clearEl.textContent = "Clear all";
  clearEl.dataset.hover = "Deletes all saved text on this device. Keebye asks once more.";
}
disarmClear();
clearEl.addEventListener("keydown", preventHeldActivation);
clearEl.addEventListener("blur", disarmClear);
window.addEventListener("blur", disarmClear);
clearEl.addEventListener("click", async event => {
  if (event.detail > 1) return;
  if (!clearArmed) {
    clearArmed = true;
    clearEl.textContent = "Click again to confirm";
    clearEl.dataset.hover = "Click now to delete everything. There is no undo.";
    clearTimer = window.setTimeout(disarmClear, 3000);
    return;
  }
  disarmClear();
  try {
    const cleaned = await invoke<boolean>("history_clear");
    await refresh();
    if (cleaned) flash("History cleared");
    else flash(NOT_CLEANED, true);
  } catch (e) {
    flash(`Clear failed: ${e}`, true);
  }
});

// Subscribe before reading the baseline so an account switch cannot slip
// between them. A late snapshot loses to a newer session revision.
async function observeSession(): Promise<boolean> {
  try {
    await listen<CorrectionSession>("auth-state-changed", event => {
      disarmClear();
      syncCorrectionSession(event.payload);
    });
  } catch {
    flash("Reopen History to enable editing.", true);
    return false;
  }
  try {
    syncCorrectionSession(await invoke<CorrectionSession>("auth_get_state"));
  } catch {
    // The next account event will conservatively dismiss an unbound draft.
  }
  return true;
}
const sessionReady = observeSession();
searchEl.addEventListener("input", () => void refresh());
// A window left open overnight still calls yesterday "Today".
window.addEventListener("focus", nameDays);

// Live-refresh when a new dictation is recorded while the window is open.
void listen("history-updated", () => {
  disarmClear();
  void refresh();
});

void refresh();
wireHover();
wireThemeChange();
