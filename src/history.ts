// Dictation-history window. Lists saved dictations (newest first) from the local
// SQLite store via IPC, 200 at a time, with search, per-row copy/delete, and a
// two-click "Clear all". Refreshes live when the session records a new dictation
// (`history-updated`). History rows contain text and metadata only.

import { preventHeldActivation } from "./activation";
import { canaryLabel, isCanary } from "./canary";
import { correctionButton, syncCorrectionSession, type CorrectionSession } from "./correction";
import { appName } from "./app-name";
import { appLabel } from "./app-icons";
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
const listEl = document.getElementById("list") as HTMLUListElement;
const noteEl = document.getElementById("note") as HTMLElement;
const olderEl = document.getElementById("older") as HTMLButtonElement;
const retryEl = document.getElementById("retry") as HTMLButtonElement;
const emptyEl = document.getElementById("empty") as HTMLElement;
const searchEl = document.getElementById("search") as HTMLInputElement;
const emptyHistory = emptyEl.textContent;
const clearEl = document.getElementById("clear") as HTMLButtonElement;
const statusEl = document.getElementById("status") as HTMLElement;

let statusTimer: number | undefined;
function flash(text: string, error = false): void {
  statusEl.textContent = text;
  statusEl.dataset.tone = error ? "error" : "ok";
  if (statusTimer !== undefined) clearTimeout(statusTimer);
  // An error says what to do about it, which takes longer to read than "Copied".
  statusTimer = window.setTimeout(() => (statusEl.textContent = ""), error ? 6000 : 1600);
}

const timestamp = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });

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

async function copyText(text: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(text);
    flash("Copied");
  } catch {
    flash("Copy failed", true);
  }
}

function createRow(d: Dictation, canEdit: boolean): HTMLLIElement {
  const li = document.createElement("li");
  li.className = "card";

  const meta = document.createElement("div");
  meta.className = "meta";
  const time = document.createElement("span");
  time.className = "time";
  time.textContent = timestamp.format(d.created_at);
  const badge = document.createElement("span");
  badge.className = "badge";
  badge.textContent = engineLabel(d.engine, d.language, d.translated);
  meta.append(time, badge);
  if (d.target_bundle) {
    const app = appLabel(appName(d.target_bundle));
    app.className = "app";
    app.title = d.target_bundle;
    meta.append(app);
  }

  const body = document.createElement("p");
  body.className = "text";
  body.textContent = d.text;

  const actions = document.createElement("div");
  actions.className = "actions";
  const copy = document.createElement("button");
  copy.type = "button";
  copy.textContent = "Copy";
  copy.addEventListener("click", () => void copyText(d.text));
  const del = document.createElement("button");
  del.type = "button";
  del.className = "danger";
  del.textContent = "Delete";
  del.addEventListener("click", async event => {
    // The list moves up after a delete, so a double-click would take the next one too.
    if (event.detail > 1) return;
    try {
      await invoke("history_delete", { id: d.id });
      await refresh();
    } catch (e) {
      flash(`Delete failed: ${e}`, true);
    }
  });
  actions.append(copy);
  if (canEdit && (d.translated || !d.text.startsWith("[command] "))) actions.append(correctionButton(d.text, d.translated));
  actions.append(del);

  li.append(meta, body, actions);
  return li;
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

/** Show `items`. With `inPlace`, what the user is looking at stays where it is. */
function render(items: Dictation[], canEdit: boolean, inPlace: boolean): void {
  const before = [...rows.values()];
  // Once the first row is under the header, rows added above would push the
  // others down. WebKit does not correct that by itself. At the very top
  // nothing is held, so a new dictation comes into view.
  const edge = barEl.getBoundingClientRect().bottom;
  const scrolled = inPlace && before.length > 0 && before[0].getBoundingClientRect().top < edge;
  const first = scrolled ? before.findIndex(row => row.getBoundingClientRect().bottom > edge) : -1;
  const top = first < 0 ? 0 : before[first].getBoundingClientRect().top;

  const mounted = rows;
  rows = new Map(items.map(d => {
    const key = JSON.stringify(d);
    return [key, mounted.get(key) ?? createRow(d, canEdit)];
  }));
  arrange(listEl, [...rows.values()]);
  emptyEl.hidden = items.length > 0;

  if (!inPlace) document.documentElement.scrollTop = 0;
  const anchor = first < 0 ? undefined : before.slice(first).find(row => row.isConnected);
  const moved = anchor ? anchor.getBoundingClientRect().top - top : 0;
  if (moved) document.documentElement.scrollTop += moved;
}

/** What follows the last row: the way to older ones, or a sentence. */
function renderEnd(more: boolean, note = ""): void {
  olderEl.hidden = !more;
  olderEl.textContent = "Show older";
  olderEl.removeAttribute("aria-disabled");
  retryEl.hidden = true;
  noteEl.textContent = note;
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
    if (request !== generation) return;
    emptyEl.textContent = q ? "No matching dictations. Try a different word or phrase." : emptyHistory;
    const pressed = [olderEl, retryEl].find(button => button === document.activeElement);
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
    if (pressed && (pressed.hidden || loading)) {
      const row = listEl.children[had] ?? listEl.lastElementChild;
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
}
clearEl.addEventListener("keydown", preventHeldActivation);
clearEl.addEventListener("blur", disarmClear);
window.addEventListener("blur", disarmClear);
clearEl.addEventListener("click", async event => {
  if (event.detail > 1) return;
  if (!clearArmed) {
    clearArmed = true;
    clearEl.textContent = "Click again to confirm";
    clearTimer = window.setTimeout(disarmClear, 3000);
    return;
  }
  disarmClear();
  try {
    await invoke("history_clear");
    await refresh();
    flash("History cleared");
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

// Live-refresh when a new dictation is recorded while the window is open.
void listen("history-updated", () => {
  disarmClear();
  void refresh();
});

void refresh();
