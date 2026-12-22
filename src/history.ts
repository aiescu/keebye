// Dictation-history window. Lists saved dictations (newest first) from the local
// SQLite store via IPC, with search, per-row copy/delete, and a two-click
// "Clear all". Refreshes live when the session records a new dictation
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

const listEl = document.getElementById("list") as HTMLUListElement;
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
  statusTimer = window.setTimeout(() => (statusEl.textContent = ""), 1600);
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

function render(items: Dictation[], canEdit: boolean): void {
  const fragment = document.createDocumentFragment();
  emptyEl.hidden = items.length > 0;
  for (const d of items) {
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
    fragment.append(li);
  }
  listEl.replaceChildren(fragment);
}

// A new search or deletion can finish before the previous IPC call returns.
let generation = 0;
async function refresh(): Promise<void> {
  const request = ++generation;
  const q = searchEl.value.trim();
  try {
    const items = q
      ? await invoke<Dictation[]>("history_search", { query: q })
      : await invoke<Dictation[]>("history_list", { limit: 200, offset: 0 });
    const canEdit = await sessionReady;
    if (request !== generation) return;
    emptyEl.textContent = q ? "No matching dictations. Try a different word or phrase." : emptyHistory;
    render(items, canEdit);
  } catch (e) {
    const problem = await historyProblem();
    if (request !== generation) return;
    if (!problem) { flash(`Could not load history: ${e}`, true); return; }
    // It lasts until Keebye starts again, so it stays on screen. There is
    // nothing to clear either.
    emptyEl.textContent = problem;
    emptyEl.classList.add("problem");
    clearEl.disabled = true;
    render([], false);
  }
}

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
