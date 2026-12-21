import { factoryShortcut, renderCustomHotkey, wireCustomHotkey } from "./custom-hotkey";
import { wireDashboard, renderHomeSettings, renderHomeAccount, isPro } from "./dashboard";
import { createSnippetEditor } from "./voice-snippets";
import { createTasks } from "./tasks";
import { createIntegrations } from "./integrations";
import { wireRefer } from "./refer";
import { wireSearch } from "./search";
import { LANGUAGES } from "./onboarding-data";
import { AGENT_NAMES, agentName } from "./targets";
import { uiError } from "./ui-error";
// Settings window controller. Every control saves immediately: the change is
// applied to a freshly-read copy of the settings and persisted via
// `set_settings`, then the whole page re-renders from the result. There is no
// Save button — a change is either committed or the status bar says why not.
//
// Two consequences worth knowing before editing this file:
//
//   * Rollback is a re-render. Controls never hold state of their own; they are
//     rendered from `pending`, which adopts fresh reads and successful saves. A
//     rejected save therefore cannot leave a control showing a value the
//     backend refused.
//   * Saving does NOT download anything. Picking a speech engine persists the
//     choice and nothing else; fetching the model is an explicit button. That
//     separation is why auto-save is safe here — see `renderEngineModelState`.
//
// Launch-at-login is not a persisted `Settings` field (it is the autostart
// plugin) and is handled separately.

import { invoke } from "@tauri-apps/api/core";
import { emit, listen } from "@tauri-apps/api/event";
import type { Settings } from "./settings-types";

const statusEl = document.getElementById("status") as HTMLElement;

// Last known-good settings from a fresh read or successful save. Re-rendering
// from it is the rollback path.
let pending: Settings;

// Set when the initial load failed. Auto-save is refused while true: `pending`
// holds DEFAULT_SETTINGS, and writing that back would overwrite the user's real
// dictionary, per-app overrides and hotkey with defaults. With a Save button
// that took a deliberate click on a visible button while an error was on
// screen; without one, a single idle checkbox would do it.
let loadFailed = false;

// Serialises saves. Tauri IPC replies are not ordered, so two quick changes
// could otherwise land out of order and silently drop the later one.
let chain: Promise<void> = Promise.resolve();

// Fallback if the initial `get_settings` load fails, mirroring the Rust
// `Settings::default` so the window stays readable instead of blank.
const DEFAULT_SETTINGS: Settings = {
  hotkey: "RightCmd",
  engine: "auto",
  dictionary: [],
  voice_snippets: [],
  enhancement_default: true,
  per_app_enhancement: {},
  restore_clipboard: true,
  onboarding_done: false,
  auto_gain: true,
  stt_engine: "parakeet_int8",
  polish_mode: "rule_based",
  stt_language: "en",
  translate_to_english: false,
  history_enabled: true,
  history_encrypted: true,
  insert_mode: "paste",
  terminal_mode: true,
  factory_tasks: false,
  task_autonomy_cap: "edit",
  easy_start_tasks: [
    { label: "Review my changes", task: "Review my uncommitted changes and list real problems", project: null, autonomy: "read" },
    { label: "Explain failing tests", task: "Run the tests and explain what fails and why", project: null, autonomy: "read" },
    { label: "Summarise this week", task: "Summarise what changed in this repository this week", project: null, autonomy: "read" },
  ],
  agents_can_ask: false,
  dictation_mode: "hold",
  live_preview: true,
  recognition_hints: true,
  factory_target: false,
  factory_modifier: "Option",
  factory_transcribe_history: false,
  task_agent: "auto",
  mic_idle_release: true,
  task_voice_alerts: true,
  voice_commands: false,
};

/** What the cloud engine does with audio, shown while it is the selected engine. */
const CLOUD_HINT =
  "Each dictation is sent to Keebye's servers and on to a speech provider to be transcribed. Keebye does not keep the audio or the text; the provider handles them under its own terms. It needs an internet connection: with no connection, or once the month's cloud minutes are used, dictation stops until you pick an on-device engine. AI Factory phone recordings always stay on this computer.";

/** Approximate download sizes, shown on the engine's Download button. */
const ENGINE_SIZES: Record<string, string> = {
  parakeet_int8: "~671 MB",
  parakeet_int8_202612: "~660 MB",
  parakeet_fp32: "~2.55 GB",
  canary: "~1 GB",
};

function flash(text: string, error = false): void {
  // Only failures are surfaced. Every control applies on change, so a "Saved"
  // confirmation after each click was noise (founder request 2026-09-11); the
  // status bar is reserved for "your change did not stick", which stays put
  // until the next successful save clears it.
  if (!error) {
    statusEl.textContent = "";
    delete statusEl.dataset.tone;
    return;
  }
  statusEl.textContent = text;
  statusEl.dataset.tone = "error";
}

/**
 * Apply one field change and persist it.
 *
 * Re-reads the current settings first. This window is long-lived and writes the
 * whole object, while the tray language switch (`app_state::set_stt_language`)
 * and the onboarding window write settings behind our back — sending a
 * boot-time snapshot would silently revert them. `onboarding.ts` does the same
 * read-modify-write for the same reason.
 *
 * A failed re-read aborts rather than falling back to the
 * local snapshot: writing a stale whole object back is the destructive case.
 */
function apply(mutate: (s: Settings) => void): Promise<boolean> {
  if (loadFailed) {
    flash(
      "Settings could not be loaded — reopen the window before changing anything.",
      true,
    );
    renderAll();
    return Promise.resolve(false);
  }
  const result = chain.then(async () => {
    let next: Settings;
    try {
      pending = await invoke<Settings>("get_settings");
      next = structuredClone(pending);
    } catch (e) {
      flash(`Could not save: ${uiError(e)}`, true);
      renderAll();
      return false;
    }
    const before = JSON.stringify(next);
    try { mutate(next); } catch (e) {
      flash(`Could not save: ${uiError(e)}`, true);
      renderAll();
      return false;
    }
    if (JSON.stringify(next) === before) {
      // Nothing actually changed. Worth guarding rather than writing anyway:
      // with a Save button a stray `change` event cost nothing, but on
      // apply-on-change every one of them is a disk write that overwrites the
      // whole object — so a control that fires spuriously (focus handling, a
      // re-render, an assistive tool) could otherwise clobber a value the user
      // set elsewhere. No-op saves are also just pointless main-thread I/O.
      renderAll();
      return false;
    }
    try {
      await invoke("set_settings", { new: next, expected: structuredClone(pending) });
      pending = next;
      flash("Saved");
    } catch (e) {
      // A different window may have won the compare-and-swap. Reconcile without
      // replaying this edit; dictionary drafts are deliberately left untouched.
      try { pending = await invoke<Settings>("get_settings"); }
      catch (readError) { console.error("Could not refresh settings after failed save", readError); }
      flash(`Could not save: ${uiError(e)}`, true);
      renderAll();
      return false;
    }
    renderAll();
    return true;
  });
  chain = result.then(() => {});
  return result;
}

const snippets = createSnippetEditor(apply);
const tasks = createTasks(apply);
const openPricing = (): void => {
  void invoke("auth_open_site", { path: "/#pricing" }).catch(e => flash(`Could not open Pro: ${uiError(e)}`, true));
};
const integrations = createIntegrations(openPricing);

/** Re-sync every control from `pending`. */
function renderAll(): void {
  renderHomeSettings(pending, loadFailed);
  renderHotkey();
  renderCustomHotkey(pending);
  renderDictionary();
  snippets.render(pending.voice_snippets ?? []);
  renderPerApp();
  renderPremium();
  renderSttEngine();
  renderHistory();
  renderBehavior();
  renderFactory();
  renderControls();
  tasks.render(pending);
  (document.getElementById("auto-gain") as HTMLInputElement).checked = pending.auto_gain;
  (document.getElementById("polish-mode") as HTMLSelectElement).value = pending.polish_mode;
  renderLanguages();
  integrations.render();
  void renderPolishModelState();
}

// --- Account ----------------------------------------------------------------

interface AuthState {
  authenticated: boolean;
  user: { email: string; name: string | null; plan?: string } | null;
  entitlement: { status: string } | null;
  /** `aiFactory`, `terminalMode` and `agentTools` arrive with newer backends. */
  capabilities?: { canary: boolean; localLlm: boolean; aiFactory?: boolean; terminalMode?: boolean; agentTools?: boolean; cloudStt?: boolean };
  plan_label?: string | null;
  storage_error?: string | null;
  premium_verification_required?: boolean;
  premium_valid_until_ms?: number | null;
}
let capabilities: { canary: boolean; localLlm: boolean; cloudStt?: boolean } = { canary: false, localLlm: false };
const cloudOption = document.querySelector('#stt-engine option[value="cloud"]') as HTMLOptionElement;
let premiumVerificationRequired = false;
let accountGeneration = 0;
let shownStorageError: string | null = null;
function renderAccount(auth: AuthState): void {
  renderHomeAccount(auth);
  document.getElementById("account-loading")!.hidden = true;
  document.getElementById("account-error")!.hidden = true;
  premiumVerificationRequired = auth.authenticated && auth.premium_verification_required === true;
  document.getElementById("account-verification")!.hidden = !premiumVerificationRequired;
  document.getElementById("account-retry")!.hidden = !premiumVerificationRequired;
  document.getElementById("account-retry")!.textContent = premiumVerificationRequired ? "Check Pro access online" : "Retry account";
  document.getElementById("account-storage-error")!.hidden = !auth.storage_error;
  if (auth.storage_error) {
    console.error("Account storage failed", auth.storage_error);
    document.getElementById("account-storage-message")!.textContent = "Keebye could not access secure sign-in storage. Your sign-in may not be retained correctly after restarting. You can sign out, then sign in again to retry.";
    document.getElementById("storage-sign-out")!.textContent = "Sign out";
    if (shownStorageError !== auth.storage_error) document.querySelector<HTMLButtonElement>(".sidebar-account")?.click();
  }
  shownStorageError = auth.storage_error ?? null;

  document.getElementById("account-signed-in")!.hidden = !auth.authenticated;
  document.getElementById("account-signed-out")!.hidden = auth.authenticated;
  capabilities = auth.authenticated ? (auth.capabilities ?? { canary: false, localLlm: false }) : { canary: false, localLlm: false };
  integrations.setCapabilities(auth.authenticated ? auth.capabilities : null);
  document.getElementById("account-email")!.textContent = auth.user?.email ?? "Signed in";
  document.getElementById("account-plan")!.textContent = auth.plan_label?.trim() || (premiumVerificationRequired ? "Pro · verification needed" : auth.entitlement?.status === "pro" ? "Pro" : "Free");
  document.getElementById("upgrade")!.hidden = premiumVerificationRequired || isPro(auth);
  renderPremium();
  void renderPolishModelState();
  void renderEngineModelState();
}
function renderPremium(): void {
  (document.querySelector('#stt-engine option[value="canary"]') as HTMLOptionElement).disabled = !capabilities.canary;
  // The cloud engine is listed only for an account that can use it.
  const engines = document.getElementById("stt-engine") as HTMLSelectElement;
  if (capabilities.cloudStt || pending.stt_engine === "cloud") {
    if (!engines.contains(cloudOption)) engines.append(cloudOption);
  } else cloudOption.remove();
  cloudOption.disabled = !capabilities.cloudStt;
  (document.querySelector('#polish-mode option[value="local_llm"]') as HTMLOptionElement).disabled = !capabilities.localLlm;
  (document.getElementById("stt-language") as HTMLSelectElement).disabled = !capabilities.canary;
  (document.getElementById("translate-english") as HTMLInputElement).disabled = !capabilities.canary;
  document.getElementById("polish-download")!.hidden = !capabilities.localLlm || pending.polish_mode !== "local_llm";
  document.getElementById("speech-upgrade")!.hidden = premiumVerificationRequired || (capabilities.canary && capabilities.localLlm);
  document.getElementById("premium-hint")!.textContent = premiumVerificationRequired
    ? "Check Pro access online in Account. Free dictation remains available." :
    (!capabilities.canary && pending.stt_engine === "canary") || (!capabilities.localLlm && pending.polish_mode === "local_llm")
    ? "Your Pro preferences are kept. Free uses a free engine and standard cleanup. Select Native or download Parakeet if needed."
    : capabilities.canary && capabilities.localLlm ? ""
    : "Canary multilingual speech and local AI polish require Pro.";
}
async function loadAccount(): Promise<void> {
  const generation = ++accountGeneration;
  document.getElementById("account-loading")!.hidden = false;
  try {
    const auth = await invoke<AuthState>("auth_get_state");
    if (generation === accountGeneration) renderAccount(auth);
  } catch (e) {
    if (generation !== accountGeneration) return;
    document.getElementById("account-loading")!.hidden = true;
    document.getElementById("account-error")!.hidden = false;
    document.getElementById("account-retry")!.hidden = false;
    document.getElementById("account-error-message")!.textContent = `Could not check account: ${uiError(e)}`;
  }
}
function wireAccount(): void {
  document.getElementById("account-retry")!.addEventListener("click", () => void loadAccount());
  for (const id of ["sign-out", "storage-sign-out"]) document.getElementById(id)!.addEventListener("click", async () => {
    const button = document.getElementById(id) as HTMLButtonElement;
    button.disabled = true;
    try { await invoke("auth_logout"); await loadAccount(); }
    catch (e) { flash(`Could not sign out: ${uiError(e)}`, true); }
    finally { button.disabled = false; }
  });
  document.getElementById("sign-in")!.addEventListener("click", () => {
    void emit("open-login").catch(e => flash(`Could not open sign in: ${uiError(e)}`, true));
  });
  for (const id of ["upgrade", "speech-upgrade", "upgrade-plans"]) document.getElementById(id)!.addEventListener("click", openPricing);
  void listen<AuthState>("auth-state-changed", event => { ++accountGeneration; renderAccount(event.payload); }).then(loadAccount).catch(e => { flash(`Account updates unavailable: ${uiError(e)}`, true); void loadAccount(); });
}
interface UpdateState { status: string; version: string | null; body: string | null; error: string | null }
function wireUpdates(): void {
  const check = document.getElementById("update-check") as HTMLButtonElement;
  const install = document.getElementById("update-install") as HTMLButtonElement;
  const status = document.getElementById("update-state")!;
  let generation = 0;
  const render = (value: UpdateState) => {
    if (value.status === "error") console.error("Keebye update failed", value.error);
    const labels: Record<string, string> = { idle: "Check for a new version.", checking: "Checking for updates…", available: `Version ${value.version ?? ""} is available. Install when you have finished dictating.`, up_to_date: "You're up to date.", installing: "Installing update…", installed: "Update installed. Restart Keebye when you're ready.", error: "Could not update Keebye. Check again to retry." };
    status.textContent = labels[value.status] ?? "Update status unavailable.";
    document.getElementById("update-notes")!.textContent = value.body ?? "";
    check.disabled = value.status === "checking" || value.status === "installing";
    install.hidden = value.status !== "available"; install.disabled = false;
  };
  const run = async (command: string) => {
    const request = ++generation; check.disabled = true; install.disabled = true;
    try { const value = await invoke<UpdateState>(command); if (request === generation) render(value); }
    catch (e) { if (request === generation) { status.textContent = `Could not update: ${uiError(e)}. Check again to retry.`; check.disabled = false; install.disabled = false; } }
  };
  check.addEventListener("click", () => void run("check_for_updates"));
  install.addEventListener("click", () => void run("install_update"));
  void listen<UpdateState>("update-status", event => { ++generation; render(event.payload); }).then(() => run("update_status")).catch(e => { status.textContent = `Update status unavailable: ${uiError(e)}`; });
}
let polishGeneration = 0;
async function renderPolishModelState(): Promise<void> {
  const generation = ++polishGeneration;
  const status = document.getElementById("polish-status")!;
  const download = document.getElementById("polish-download") as HTMLButtonElement;
  if (!capabilities.localLlm || pending.polish_mode !== "local_llm") { status.textContent = "Standard cleanup · Free"; download.hidden = true; return; }
  try {
    const model = await invoke<{status: string; pct?: number; message?: string}>("llm_model_status");
    if (generation !== polishGeneration) return;
    download.hidden = model.status === "ready";
    download.disabled = model.status === "downloading";
    if (model.status === "ready") {
      // The weights are on disk; say whether they are loaded yet.
      const engine = await invoke<string>("llm_polish_status").catch(() => "off");
      if (generation !== polishGeneration) return;
      status.textContent = engine === "ready" ? "AI cleanup ready."
        : engine === "loading" ? "AI cleanup warming up… dictations use standard cleanup until it is ready."
        : engine === "failed" ? "AI cleanup unavailable, using standard cleanup. Restart Keebye to retry."
        : "AI cleanup loads with your next dictation.";
      if (engine === "loading") setTimeout(() => { if (generation === polishGeneration) void renderPolishModelState(); }, 3000);
      return;
    }
    status.textContent = model.status === "downloading"
      ? `Downloading polish model… ${model.pct === undefined ? "" : `${model.pct}%`}`
      : "Polish model unavailable. Download to start or retry. Standard cleanup remains available.";
  } catch (e) {
    if (generation !== polishGeneration) return;
    download.disabled = false; status.textContent = `Could not check polish model: ${uiError(e)}. Try downloading again.`;
  }
}
function wireVoice(): void {
  const download = document.getElementById("polish-download") as HTMLButtonElement;
  download.addEventListener("click", async () => {
    download.disabled = true;
    const status = document.getElementById("polish-status")!;
    try {
      await invoke("start_llm_download");
      await renderPolishModelState();
    } catch (e) { status.textContent = `Could not download polish model: ${uiError(e)}. Try again.`; }
    finally { if (status.textContent?.startsWith("Could not")) download.disabled = false; }
  });
  const gain = document.getElementById("auto-gain") as HTMLInputElement;
  gain.addEventListener("change", () => { const value = gain.checked; void apply(s => { s.auto_gain = value; }); });
  const polish = document.getElementById("polish-mode") as HTMLSelectElement;
  polish.addEventListener("change", () => { const value = polish.value; if (value === "local_llm" && !capabilities.localLlm) { renderAll(); return; } void apply(s => { s.polish_mode = value; }); });
}
function wirePermissions(): void {
  const status = document.getElementById("permissions-status")!;
  let generation = 0;
  const rows = [["mic", "microphone"], ["ax", "accessibility"]] as const;
  const check = async () => {
    const request = ++generation;
    status.textContent = "Checking permissions…";
    try {
      const p = await invoke<{ microphone: boolean; accessibility: boolean }>("permissions_status");
      if (request !== generation) return;
      for (const [id, key] of rows) {
        const state = document.getElementById(`permission-${id}-state`)!;
        state.textContent = p[key] ? "Granted" : "Needed";
        state.dataset.state = p[key] ? "granted" : "needed";
        document.getElementById(`permission-${id}`)!.hidden = p[key];
      }
      status.textContent = "";
    } catch (e) {
      if (request !== generation) return;
      for (const [id] of rows) {
        const state = document.getElementById(`permission-${id}-state`)!;
        state.textContent = "Unknown";
        state.dataset.state = "unknown";
        document.getElementById(`permission-${id}`)!.hidden = false;
      }
      status.textContent = `Could not check permissions: ${uiError(e)}. Check again to retry.`;
    }
  };
  document.getElementById("permissions-retry")!.addEventListener("click", () => void check());
  for (const [id, command] of [["permission-mic", "request_microphone"], ["permission-ax", "request_accessibility"]]) {
    document.getElementById(id)!.addEventListener("click", () => { void invoke(command).then(check).catch(e => { status.textContent = `Could not request permission: ${uiError(e)}`; }); });
  }
  void check();
}

// --- Hotkey ---------------------------------------------------------------

function hotkeyRadios(): NodeListOf<HTMLInputElement> {
  return document.querySelectorAll<HTMLInputElement>('input[name="hotkey"]');
}

function renderHotkey(): void {
  for (const radio of hotkeyRadios()) {
    radio.checked = radio.value === pending.hotkey;
  }
}

function wireHotkey(): void {
  for (const radio of hotkeyRadios()) {
    radio.addEventListener("change", () => {
      if (radio.checked) {
        const value = radio.value as Settings["hotkey"];
        void apply((s) => (s.hotkey = value));
      }
    });
  }

  // Persisting the choice is not the same as arming it: the tap can refuse to
  // install (Accessibility revoked, tap creation denied). The controller
  // reports what actually happened so a hopeful "Saved" gets corrected.
  void listen<{ requested: string; armed: string | null }>(
    "hotkey-armed",
    (event) => {
      const { requested, armed } = event.payload;
      // Custom identifiers and snapshots belong to the custom shortcut module.
      // Ignore late preset acknowledgements after another selection.
      if (requested !== pending.hotkey || requested.startsWith("Custom:") || armed === requested) return;
      flash(
        armed === null
          ? `Could not arm ${requested} — grant Keebye Accessibility access, then pick it again.`
          : `Could not switch to ${requested}; still using ${armed}.`,
        true,
      );
    },
  );
}

// --- Dictionary -----------------------------------------------------------

// Older dictionaries can contain identical entries. If one disappears, a
// different matching row can move into the original index during an edit.
function copiesOf(dictionary: Settings["dictionary"], from: string, to: string): number {
  return dictionary.filter(([f, t]) => f === from && t === to).length;
}
let editing: { index: number; from: string; to: string; copies: number } | null = null;
let submitting = false;
const dictFrom = document.getElementById("dict-from") as HTMLInputElement;
const dictTo = document.getElementById("dict-to") as HTMLInputElement;
const dictSearch = document.getElementById("dict-search") as HTMLInputElement;
const dictAdd = document.getElementById("dict-add") as HTMLButtonElement;
const dictCancel = document.getElementById("dict-cancel") as HTMLButtonElement;

function resetDictionaryDraft(): void {
  editing = null;
  dictFrom.value = dictTo.value = "";
  dictAdd.textContent = "Add";
  dictCancel.hidden = true;
  dictFrom.focus();
}

function renderDictionary(): void {
  const body = document.getElementById("dict-body") as HTMLElement;
  const head = document.getElementById("dict-head") as HTMLElement;
  const empty = document.getElementById("dict-empty") as HTMLElement;
  body.replaceChildren();
  const q = dictSearch.value.trim().toLowerCase();
  dictSearch.hidden = !pending.dictionary.length && !dictSearch.value;
  const dictionary = pending.dictionary;
  const rows = dictionary.map(([from, to]) => ({
    from, to, removed: false,
  }));
  rows.forEach((row, index) => {
    const { from, to } = row;
    if (q && !from.toLowerCase().includes(q) && !to.toLowerCase().includes(q)) return;
    const tr = document.createElement("tr");
    const fromTd = document.createElement("td");
    fromTd.textContent = from;
    const toTd = document.createElement("td");
    toTd.textContent = to;
    const rmTd = document.createElement("td");
    const edit = document.createElement("button");
    edit.type = "button";
    edit.dataset.edit = "";
    edit.textContent = "Edit";
    edit.setAttribute("aria-label", `Edit "${from}" → "${to}"`);
    edit.addEventListener("click", () => {
      if (submitting) return;
      if (dictFrom.value || dictTo.value) {
        dictCancel.hidden = false;
        flash("Finish or cancel the current replacement first.", true);
        dictFrom.focus();
        return;
      }
      editing = { index, from, to, copies: copiesOf(dictionary, from, to) };
      dictFrom.value = from;
      dictTo.value = to;
      dictAdd.textContent = "Save";
      dictCancel.hidden = false;
      dictTo.focus();
      dictTo.select();
    });
    const rm = document.createElement("button");
    rm.dataset.remove = "";
    rm.type = "button";
    rm.textContent = "Remove";
    rm.setAttribute("aria-label", `Remove "${from}" → "${to}"`);
    rm.addEventListener("click", () => {
      if (rm.disabled) return;
      rm.disabled = true;
      void apply((s) => {
        const same = rows.filter(
          (r) => !r.removed && r.from === from && r.to === to,
        );
        const matches = s.dictionary.flatMap(
          ([f, t], i) => f === from && t === to ? [i] : [],
        );
        // Tuple occurrences have no persistent IDs. If their count changed
        // externally, the clicked occurrence is ambiguous: refresh, don't guess.
        if (matches.length !== same.length) return;
        const occurrence = rows.slice(0, index).filter(
          (r) => !r.removed && r.from === from && r.to === to,
        ).length;
        s.dictionary.splice(matches[occurrence], 1);
      }).then((saved) => {
        row.removed = saved;
        rm.disabled = saved;
      });
    });
    rmTd.append(edit, rm);
    tr.append(fromTd, toTd, rmTd);
    body.append(tr);
  });
  head.hidden = !body.childElementCount;
  empty.hidden = !head.hidden;
  empty.textContent = q ? "No matching replacements." : "Try “kube control” → “kubectl”, or correct a recent dictation from Home.";
}

// A correction can be saved on Home or in the separate History window.
// Serialize reads with writes and leave an in-progress edit alone.
function refreshDictionary(): void {
  chain = chain.then(async () => {
    if (loadFailed) return;
    try {
      const latest = await invoke<Settings>("get_settings");
      if (JSON.stringify(pending.dictionary) !== JSON.stringify(latest.dictionary)) {
        pending.dictionary = latest.dictionary;
        renderDictionary();
      }
    } catch { flash("Could not refresh Dictionary. Reopen this tab to retry.", true); }
  });
}

function wireDictionary(): void {
  const panel = document.getElementById("panel-dictionary")!;
  window.addEventListener("focus", () => { if (!panel.hidden) refreshDictionary(); });
  dictSearch.addEventListener("input", renderDictionary);
  dictCancel.addEventListener("click", () => { resetDictionaryDraft(); flash(""); });
  const submit = (): void => {
    if (submitting) return;
    const rawFrom = dictFrom.value;
    const rawTo = dictTo.value;
    const from = rawFrom.trim();
    const to = rawTo.trim();
    if (!from || !to) {
      flash("Enter both spellings to save a replacement.", true);
      (!from ? dictFrom : dictTo).focus();
      return;
    }
    const edit = editing;
    if (edit?.from === from && edit.to === to) {
      resetDictionaryDraft();
      return;
    }
    submitting = dictAdd.disabled = dictCancel.disabled = true;
    void apply((s) => {
      if (!edit) {
        s.dictionary.push([from, to]);
        return;
      }
      const row = s.dictionary[edit.index];
      if (!row || row[0] !== edit.from || row[1] !== edit.to
          || copiesOf(s.dictionary, edit.from, edit.to) !== edit.copies) {
        throw new Error("This replacement changed. Cancel and select it again.");
      }
      s.dictionary[edit.index] = [from, to];
    }).then((saved) => {
      submitting = dictAdd.disabled = dictCancel.disabled = false;
      if (!saved) return;
      dictSearch.value = "";
      renderDictionary();
      if (dictFrom.value === rawFrom && dictTo.value === rawTo) resetDictionaryDraft();
      else if (edit) editing = { index: edit.index, from, to, copies: copiesOf(pending.dictionary, from, to) };
    });
  };
  dictAdd.addEventListener("click", submit);
  for (const field of [dictFrom, dictTo]) {
    field.addEventListener("keydown", (e) => {
      if (e.isComposing) return;
      if (e.key === "Enter") submit();
      if (e.key === "Escape" && editing && !submitting) resetDictionaryDraft();
    });
  }
}

// --- Per-app enhancement --------------------------------------------------

function renderPerApp(): void {
  (document.getElementById("enh-default") as HTMLInputElement).checked =
    pending.enhancement_default;
  const list = document.getElementById("perapp-list") as HTMLElement;
  const empty = document.getElementById("perapp-empty") as HTMLElement;
  list.replaceChildren();
  const entries = Object.entries(pending.per_app_enhancement);
  empty.hidden = entries.length > 0;
  for (const [bundle, enabled] of entries) {
    const li = document.createElement("li");
    const label = document.createElement("label");
    label.className = "toggle";
    const cb = document.createElement("input");
    cb.type = "checkbox";
    cb.checked = enabled;
    cb.addEventListener("change", () => {
      const value = cb.checked;
      void apply((s) => (s.per_app_enhancement[bundle] = value));
    });
    label.append(cb, document.createTextNode(` ${bundle}`));
    const rm = document.createElement("button");
    rm.type = "button";
    rm.textContent = "Remove";
    rm.setAttribute("aria-label", `Remove override for ${bundle}`);
    rm.addEventListener("click", () =>
      apply((s) => delete s.per_app_enhancement[bundle]),
    );
    li.append(label, rm);
    list.append(li);
  }
}

function wirePerApp(): void {
  const enhDefault = document.getElementById("enh-default") as HTMLInputElement;
  enhDefault.addEventListener("change", () => {
    const value = enhDefault.checked;
    void apply((s) => (s.enhancement_default = value));
  });

  const addCurrent = document.getElementById(
    "add-current-app",
  ) as HTMLButtonElement;
  addCurrent.addEventListener("click", async () => {
    const bundle = await invoke<string | null>("current_frontmost_bundle");
    if (!bundle) {
      flash(
        "No other app detected yet — use the target app briefly, then try again",
        true,
      );
      return;
    }
    // Default the new override to the opposite of the global default so the
    // entry is meaningful the moment it is added.
    apply((s) => (s.per_app_enhancement[bundle] = !s.enhancement_default));
  });
}

// --- Speech engine --------------------------------------------------------

function renderSttEngine(): void {
  (document.getElementById("stt-engine") as HTMLSelectElement).value =
    pending.stt_engine;
  document.getElementById("engine-build-hint")!.textContent = pending.stt_engine === "parakeet_int8_202612"
    ? "This free on-device model installs separately. Switch back to Standard anytime."
    : pending.stt_engine === "parakeet_int8" && chosenLanguages().includes("ro")
      ? "For Romanian, try the optional December build. It made fewer errors on our Romanian speech test."
      : "";
  (document.getElementById("stt-language") as HTMLSelectElement).value =
    pending.stt_language;
  (document.getElementById("translate-english") as HTMLInputElement).checked =
    pending.translate_to_english;
  (document.getElementById("canary-options") as HTMLElement).hidden =
    pending.stt_engine !== "canary";
  void renderEngineModelState();
}

/**
 * Reflect whether the selected engine's model is on disk.
 *
 * Selecting an engine only records the choice — it never starts a download.
 * The download command targets the saved selection, so wait for both the
 * settings write and the model status before offering that action.
 */
let modelStateGeneration = 0;
// Idle status only describes the missing model. Keep the specific reason for
// the last failed download until that model is retried or becomes available.
let downloadFailure: { engine: string; message: string } | null = null;
async function renderEngineModelState(): Promise<void> {
  const generation = ++modelStateGeneration;
  const engine = pending.stt_engine;
  const select = document.getElementById("stt-engine") as HTMLSelectElement;
  if (select.value !== engine) return;
  const hint = document.getElementById("engine-hint") as HTMLElement;
  const btn = document.getElementById("engine-download") as HTMLButtonElement;
  if (engine === "native") {
    hint.textContent = "Uses Apple Speech — nothing to download.";
    btn.hidden = true;
    return;
  }
  if (engine === "cloud") {
    hint.textContent = capabilities.cloudStt ? CLOUD_HINT : "Cloud transcription needs Pro. Pick an on-device engine to dictate.";
    btn.hidden = true;
    return;
  }
  const status = await invoke<{ status: string; model?: string; pct?: number; message?: string }>("model_status").catch(
    () => null,
  );
  if (generation !== modelStateGeneration || engine !== pending.stt_engine) return;
  if (status?.model && status.model !== engine) {
    btn.hidden = true;
    hint.textContent = "The speech engine changed in another window. Reload settings to check the selected model.";
    document.getElementById("settings-retry")!.hidden = false;
    return;
  }
  const ready = status?.status === "ready";
  const downloading = status?.status === "downloading";
  if ((ready || downloading) && downloadFailure?.engine === engine) downloadFailure = null;
  const failure = downloadFailure?.engine === engine ? downloadFailure.message : undefined;
  btn.hidden = ready || (engine === "canary" && !capabilities.canary);
  btn.disabled = downloading;
  btn.textContent = `${downloading ? "Downloading" : failure || !status ? "Retry download" : "Download model"} (${ENGINE_SIZES[engine] ?? "size unknown"})`;
  hint.textContent = ready ? "Model ready." : downloading
    ? `Downloading speech model… ${status?.pct === undefined ? "" : `${status.pct}%`}`
    : failure ?? (status ? "Download once to dictate on this device." : "Could not check the model. Retry or select another engine.");
}

function wireSttEngine(): void {
  const select = document.getElementById("stt-engine") as HTMLSelectElement;
  const download = document.getElementById("engine-download") as HTMLButtonElement;
  // Native and Cloud switches can happen without any model event. Serialize
  // the read with local writes and leave unrelated controls and drafts alone.
  let speechRevision = 0;
  function refreshSpeech(): void {
    const revision = ++speechRevision;
    chain = chain.then(async () => {
      if (loadFailed || revision !== speechRevision) return;
      let fresh: Settings;
      try { fresh = await invoke<Settings>("get_settings"); }
      catch {
        if (revision === speechRevision) {
          document.getElementById("settings-retry")!.hidden = false;
          flash("Could not refresh Speech. Reload settings to try again.", true);
        }
        return;
      }
      if (revision !== speechRevision) return;
      if (fresh.stt_engine !== pending.stt_engine) {
        download.hidden = download.disabled = true;
        document.getElementById("engine-hint")!.textContent = "Checking speech model…";
      }
      const languagesChanged = JSON.stringify(fresh.languages) !== JSON.stringify(pending.languages);
      const polishChanged = fresh.polish_mode !== pending.polish_mode;
      pending.polish_mode = fresh.polish_mode;
      pending.stt_engine = fresh.stt_engine;
      pending.stt_language = fresh.stt_language;
      pending.translate_to_english = fresh.translate_to_english;
      pending.languages = fresh.languages;
      renderPremium();
      renderSttEngine();
      renderFactory();
      if (polishChanged) {
        (document.getElementById("polish-mode") as HTMLSelectElement).value = pending.polish_mode;
        void renderPolishModelState();
      }
      if (languagesChanged) renderLanguages();
    });
  }
  void listen("settings-changed", refreshSpeech).catch(() => {
    document.getElementById("settings-retry")!.hidden = false;
  });
  window.addEventListener("focus", () => {
    if (!select.isConnected) return;
    refreshSpeech();
    void loadAccount();
  });
  select.addEventListener("change", () => {
    const value = select.value;
    if (value === "canary" && !capabilities.canary) { renderAll(); return; }
    if (value === "cloud" && !capabilities.cloudStt) { renderAll(); return; }
    ++speechRevision;
    ++modelStateGeneration;
    download.hidden = download.disabled = true;
    document.getElementById("engine-build-hint")!.textContent = "";
    document.getElementById("engine-hint")!.textContent = "Checking speech model…";
    void apply((s) => (s.stt_engine = value));
  });

  download.addEventListener("click", async () => {
    const engine = pending.stt_engine;
    if (download.hidden || select.value !== engine) return;
    download.disabled = true;
    downloadFailure = null;
    try { await invoke("start_model_download", { model: engine }); }
    catch (e) { downloadFailure = { engine, message: uiError(e) }; }
    void renderEngineModelState();
  });
  // Older backends sent untagged events. Always query authoritative state
  // for those instead of guessing which download succeeded or failed.
  for (const name of ["model-download-done", "model-download-error", "model-progress", "model-status"]) {
    void listen<{ model?: string; message?: string }>(name, event => {
      const model = event?.payload?.model;
      // model-status describes the selection itself, including external changes.
      if (name === "model-status" || !model || model === pending.stt_engine) {
        if (model && name === "model-download-error") {
          downloadFailure = { engine: model, message: event.payload.message || "Download failed." };
        }
        void renderEngineModelState();
      }
      if (!model || model === "local_llm") void renderPolishModelState();
    });
  }

  const language = document.getElementById("stt-language") as HTMLSelectElement;
  language.addEventListener("change", () => {
    ++speechRevision;
    const value = language.value;
    void apply((s) => (s.stt_language = value));
  });

  const translate = document.getElementById(
    "translate-english",
  ) as HTMLInputElement;
  translate.addEventListener("change", () => {
    ++speechRevision;
    const value = translate.checked;
    void apply((s) => (s.translate_to_english = value));
  });
}

// --- History --------------------------------------------------------------

function renderHistory(): void {
  (document.getElementById("history-enabled") as HTMLInputElement).checked =
    pending.history_enabled;
  (document.getElementById("history-encrypted") as HTMLInputElement).checked =
    pending.history_encrypted;
}

function wireHistory(): void {
  const enabled = document.getElementById("history-enabled") as HTMLInputElement;
  enabled.addEventListener("change", () => {
    const value = enabled.checked;
    void apply((s) => (s.history_enabled = value));
  });

  const encrypted = document.getElementById(
    "history-encrypted",
  ) as HTMLInputElement;
  encrypted.addEventListener("change", () => {
    const value = encrypted.checked;
    void apply((s) => (s.history_encrypted = value));
  });

  const open = document.getElementById("open-history") as HTMLButtonElement;
  open.addEventListener("click", () => {
    // The global `open-history` listener (lib.rs) creates/focuses the window.
    void emit("open-history");
  });
}

// --- Behavior -------------------------------------------------------------

function renderBehavior(): void {
  (document.getElementById("insert-mode") as HTMLSelectElement).value =
    pending.insert_mode;
  (document.getElementById("restore-clipboard") as HTMLInputElement).checked =
    pending.restore_clipboard;
  (document.getElementById("terminal-mode") as HTMLInputElement).checked =
    pending.terminal_mode;
}

function wireBehavior(): void {
  const insertMode = document.getElementById("insert-mode") as HTMLSelectElement;
  insertMode.addEventListener("change", () => {
    const value = insertMode.value;
    void apply((s) => (s.insert_mode = value));
  });

  const restore = document.getElementById(
    "restore-clipboard",
  ) as HTMLInputElement;
  restore.addEventListener("change", () => {
    const value = restore.checked;
    void apply((s) => (s.restore_clipboard = value));
  });

  const terminalMode = document.getElementById(
    "terminal-mode",
  ) as HTMLInputElement;
  terminalMode.addEventListener("change", () => {
    const value = terminalMode.checked;
    void apply((s) => (s.terminal_mode = value));
  });

  // Launch-at-login is the autostart plugin, not a `Settings` field, so it does
  // not go through `apply`. It has always rolled its own control back on
  // failure — that pattern is now the rule rather than the exception.
  const autostart = document.getElementById("autostart") as HTMLInputElement;
  autostart.addEventListener("change", async () => {
    try {
      await invoke("set_autostart", { enabled: autostart.checked });
    } catch (e) {
      autostart.checked = !autostart.checked;
      flash(`Could not change launch-at-login: ${uiError(e)}`, true);
    }
  });
  invoke<boolean>("get_autostart")
    .then((on) => (autostart.checked = on))
    .catch(() => {});
}

// --- Send to AI Factory ---------------------------------------------------

function renderFactory(): void {
  (document.getElementById("factory-target") as HTMLInputElement).checked =
    pending.factory_target;
  const modifier = document.getElementById(
    "factory-modifier",
  ) as HTMLSelectElement;
  modifier.value = pending.factory_modifier;
  modifier.disabled = !pending.factory_target;
  const phoneHistory = document.getElementById(
    "factory-transcribe-history",
  ) as HTMLInputElement;
  phoneHistory.checked = pending.factory_transcribe_history;
  phoneHistory.disabled = !pending.factory_target;
  document.getElementById("factory-open-controls")!.hidden = pending.factory_target;
  (document.getElementById("factory-shortcut") as HTMLElement).textContent =
    !pending.factory_target
      ? "Off: every press of the hotkey dictates as usual. Turn it on in Integrations → AI Factory."
      : pending.hotkey === "Custom"
        ? "Send to AI Factory needs one of the preset hotkeys; a custom shortcut always dictates."
        : `Hold ${factoryShortcut(pending)} and speak a task. AI Factory sends it to your project’s coding agent.${pending.stt_engine === "cloud" ? " Cloud dictation sends audio for transcription." : ""}`;
}

/** Reflect whether AI Factory can take tasks on this Mac (no network). */
async function renderFactoryDetection(): Promise<void> {
  const el = document.getElementById("factory-detect") as HTMLElement;
  const status = await invoke<{ found: boolean; name: string | null }>(
    "factory_status",
  ).catch(() => null);
  el.textContent = status?.found
    ? `Found ${status.name ?? "AI Factory"} ✓`
    : "Not found: install Claude Code or Codex, then check again.";
}

function wireFactory(): void {
  const target = document.getElementById("factory-target") as HTMLInputElement;
  target.addEventListener("change", () => {
    const value = target.checked;
    void apply((s) => (s.factory_target = value)).then(
      () => void renderFactoryDetection(),
    );
  });
  const modifier = document.getElementById(
    "factory-modifier",
  ) as HTMLSelectElement;
  modifier.addEventListener("change", () => {
    const value = modifier.value as Settings["factory_modifier"];
    void apply((s) => (s.factory_modifier = value));
  });
  const phoneHistory = document.getElementById(
    "factory-transcribe-history",
  ) as HTMLInputElement;
  phoneHistory.addEventListener("change", () => {
    const value = phoneHistory.checked;
    void apply((s) => (s.factory_transcribe_history = value));
  });
  // `factory keebye on` may run while this window is open.
  window.addEventListener("focus", () => void renderFactoryDetection());
  void renderFactoryDetection();
}

// --- Capability switches ----------------------------------------------------
//
// Integrations (AI Factory, Terminal mode, Agent tools) and Settings hold one
// switch or select per capability. The ones that
// predate it (terminal mode, clipboard, history, Send to Factory) kept their
// ids and their own render/wire functions above; these are the rest.

const SWITCHES = [
  ["factory-tasks", "factory_tasks"],
  ["agents-can-ask", "agents_can_ask"],
  ["live-preview", "live_preview"],
  ["recognition-hints", "recognition_hints"],
] as const;

/** Switches for fields older settings files may lack, with their defaults. */
const OPTIONAL_SWITCHES = [
  ["mic-idle-release", "mic_idle_release", true],
  ["task-voice-alerts", "task_voice_alerts", true],
  ["voice-commands", "voice_commands", false],
] as const;

function renderControls(): void {
  for (const [id, field] of SWITCHES) {
    (document.getElementById(id) as HTMLInputElement).checked = pending[field];
  }
  // Voice tasks ride on the AI Factory gesture, so they cannot be on without it.
  (document.getElementById("factory-tasks") as HTMLInputElement).disabled =
    !pending.factory_target;
  document.getElementById("factory-tasks-blocked")!.hidden =
    pending.factory_target;
  (document.getElementById("task-autonomy-cap") as HTMLSelectElement).value =
    pending.task_autonomy_cap;
  (document.getElementById("dictation-mode") as HTMLSelectElement).value =
    pending.dictation_mode;
  for (const [id, field, fallback] of OPTIONAL_SWITCHES) {
    (document.getElementById(id) as HTMLInputElement).checked =
      pending[field] ?? fallback;
  }
  renderTaskAgent();
}

// --- Where tasks run ----------------------------------------------------------

interface AgentsStatus { claude: boolean; codex: boolean; chosen: string; using: string | null }
/** Null until `tasks_agents` answers, and for good on a backend without it. */
let agents: AgentsStatus | null = null;
let agentsGeneration = 0;


function renderTaskAgent(): void {
  const select = document.getElementById("task-agent") as HTMLSelectElement;
  const choice = pending.task_agent ?? "auto";
  for (const option of select.options) {
    const installed = option.value === "auto" || !agents || agents[option.value as "claude" | "codex"] !== false;
    option.disabled = !installed;
    const name = option.value === "auto" ? "Automatic" : AGENT_NAMES[option.value];
    option.textContent = installed ? name : `${name} (not installed)`;
  }
  select.value = choice;
  const hint = document.getElementById("task-agent-hint")!;
  const using = agentName(agents?.using);
  hint.textContent = agents && !agents.claude && !agents.codex
    ? "Neither Claude Code nor Codex is installed on this Mac, so tasks cannot run yet."
    : choice === "auto"
      ? using ? `Automatic: uses ${using}, or the agent you name when you speak.` : "Automatic picks the agent you name when you speak, else Claude Code, else Codex."
      : `AI Factory starts every task on ${AGENT_NAMES[choice]} unless you name the other agent.`;
}

async function refreshTaskAgents(): Promise<void> {
  const generation = ++agentsGeneration;
  try {
    const status = await invoke<AgentsStatus>("tasks_agents");
    if (generation !== agentsGeneration || !status || typeof status.claude !== "boolean") return;
    agents = status;
  } catch {
    // An older backend has no such command: every choice stays available.
    if (generation !== agentsGeneration) return;
    agents = null;
  }
  renderTaskAgent();
  integrations.setAgents(agents);
}

function wireControls(): void {
  for (const [id, field] of SWITCHES) {
    const input = document.getElementById(id) as HTMLInputElement;
    input.addEventListener("change", () => {
      const value = input.checked;
      void apply((s) => (s[field] = value));
    });
  }
  const cap = document.getElementById("task-autonomy-cap") as HTMLSelectElement;
  cap.addEventListener("change", () => {
    const value = cap.value as Settings["task_autonomy_cap"];
    void apply((s) => (s.task_autonomy_cap = value));
  });
  const mode = document.getElementById("dictation-mode") as HTMLSelectElement;
  mode.addEventListener("change", () => {
    const value = mode.value as Settings["dictation_mode"];
    void apply((s) => (s.dictation_mode = value));
  });
  for (const [id, field] of OPTIONAL_SWITCHES) {
    const input = document.getElementById(id) as HTMLInputElement;
    input.addEventListener("change", () => {
      const value = input.checked;
      void apply((s) => (s[field] = value));
    });
  }
  const agent = document.getElementById("task-agent") as HTMLSelectElement;
  agent.addEventListener("change", () => {
    const value = agent.value as NonNullable<Settings["task_agent"]>;
    void apply((s) => (s.task_agent = value)).then(() => void refreshTaskAgents());
  });
  // Installing or removing an agent happens outside Keebye.
  window.addEventListener("focus", () => void refreshTaskAgents());
  void refreshTaskAgents();
}

// --- Languages and setup ---------------------------------------------------

/** Unchosen languages shown before "More languages" opens the full list. */
const LANGUAGE_PREVIEW = 6;
let languagesExpanded = false;

const chosenLanguages = (): string[] => pending.languages?.length ? pending.languages : ["en"];

function renderLanguages(): void {
  const root = document.getElementById("language-chips");
  if (!root) return;
  const chosen = new Set(chosenLanguages());
  const known = LANGUAGES.filter(lang => chosen.has(lang.code));
  const others = LANGUAGES.filter(lang => !chosen.has(lang.code));
  const shown = [...known, ...(languagesExpanded ? others : others.slice(0, LANGUAGE_PREVIEW))];
  const chips = shown.map(lang => {
    const chip = document.createElement("button");
    chip.type = "button";
    chip.className = "lang-chip";
    chip.dataset.lang = lang.code;
    chip.setAttribute("aria-pressed", String(chosen.has(lang.code)));
    chip.textContent = lang.name;
    chip.title = lang.native;
    return chip;
  });
  if (!languagesExpanded && others.length > LANGUAGE_PREVIEW) {
    const more = document.createElement("button");
    more.type = "button";
    more.className = "lang-more";
    more.dataset.more = "true";
    more.textContent = `${others.length - LANGUAGE_PREVIEW} more`;
    chips.push(more);
  }
  root.replaceChildren(...chips);
}

function wireLanguages(): void {
  const root = document.getElementById("language-chips")!;
  root.addEventListener("click", event => {
    const button = (event.target as HTMLElement).closest<HTMLButtonElement>("button");
    if (!button) return;
    if (button.dataset.more) {
      // Keep the keyboard on the first language the list just revealed.
      const first = LANGUAGES.filter(lang => !chosenLanguages().includes(lang.code))[LANGUAGE_PREVIEW];
      languagesExpanded = true; renderLanguages();
      if (first) root.querySelector<HTMLButtonElement>(`[data-lang="${first.code}"]`)?.focus();
      return;
    }
    const code = button.dataset.lang;
    if (!code) return;
    const on = button.getAttribute("aria-pressed") !== "true";
    void apply(s => {
      const current = s.languages?.length ? [...s.languages] : ["en"];
      const next = on ? [...current.filter(c => c !== code), code] : current.filter(c => c !== code);
      // Keebye needs at least one language; the last one stays.
      if (next.length === 0) return;
      s.languages = LANGUAGES.map(lang => lang.code).filter(c => next.includes(c)).concat(next.filter(c => !LANGUAGES.some(lang => lang.code === c)));
    }).then(() => root.querySelector<HTMLButtonElement>(`[data-lang="${code}"]`)?.focus());
  });
}

interface SystemProfile { chip: string; memory_gb: number; recommended?: { label?: string } }
/** "This Mac: …" under the speech engine; hidden when the backend has no answer. */
async function renderSystemProfile(): Promise<void> {
  const node = document.getElementById("system-profile");
  if (!node) return;
  try {
    const profile = await invoke<SystemProfile>("system_profile");
    if (!profile || typeof profile.chip !== "string" || typeof profile.memory_gb !== "number") throw new Error("unreadable");
    const suggested = typeof profile.recommended?.label === "string" && profile.recommended.label ? ` Suggested: ${profile.recommended.label}.` : "";
    node.textContent = `This Mac: ${profile.chip}, ${profile.memory_gb} GB.${suggested}`;
    node.hidden = false;
  } catch { node.hidden = true; }
}

function wireSetup(): void {
  void renderSystemProfile();
  const button = document.getElementById("rerun-setup") as HTMLButtonElement;
  button.addEventListener("click", async () => {
    button.disabled = true;
    try {
      // A reset that does not save would reopen setup where it left off.
      await apply(s => { s.onboarding_step = 0; });
      // Newer backends open the window with a command; older ones listen.
      try { await invoke("open_onboarding"); }
      catch { await emit("open-onboarding").catch(e => flash(`Could not open setup: ${uiError(e)}`, true)); }
    } finally { button.disabled = false; }
  });
}

// --- Boot -----------------------------------------------------------------

async function boot(): Promise<void> {
  try {
    pending = await invoke<Settings>("get_settings");
  } catch (e) {
    // A rejected load must not leave the window blank and unwired, but it must
    // also never be written back — see `loadFailed`.
    console.error("keebye: failed to load settings", e);
    pending = { ...DEFAULT_SETTINGS };
    loadFailed = true;
    document.getElementById("settings-retry")!.hidden = false;
    flash(`Could not load settings: ${uiError(e)}`, true);
  }
  document.getElementById("settings-retry")!.addEventListener("click", async () => {
    try { pending = await invoke<Settings>("get_settings"); loadFailed = false; renderAll(); document.getElementById("settings-retry")!.hidden = true; flash("Settings loaded"); }
    catch (e) { flash(`Could not load settings: ${uiError(e)}`, true); }
  });
  // Wire each section independently: one broken section must not leave the
  // rest of the page dead, which is how a single throw used to make the whole
  // window inert with nothing on screen to say why.
  const sections: [string, () => void][] = [
    ["dashboard", () => wireDashboard(message => flash(message, true), id => {
      tasks.viewOpened(id);
      if (id === "tab-dictionary") refreshDictionary();
    })],
    ["updates", wireUpdates],
    ["voice", wireVoice],
    ["permissions", wirePermissions],
    ["account", wireAccount],
    ["hotkey", wireHotkey],
    ["custom hotkey", () => wireCustomHotkey(apply)],
    ["dictionary", wireDictionary],
    ["voice snippets", snippets.wire],
    ["per-app", wirePerApp],
    ["speech engine", wireSttEngine],
    ["history", wireHistory],
    ["behavior", wireBehavior],
    ["send to factory", wireFactory],
    ["controls", wireControls],
    ["tasks", tasks.wire],
    ["integrations", integrations.wire],
    ["languages", wireLanguages],
    ["setup", wireSetup],
    ["refer", wireRefer],
    ["search", wireSearch],
  ];
  const broken: string[] = [];
  for (const [name, wire] of sections) {
    try {
      wire();
    } catch (e) {
      console.error(`keebye: failed to wire the ${name} section`, e);
      broken.push(name);
    }
  }
  try {
    renderAll();
  } catch (e) {
    console.error("keebye: failed to render settings", e);
    broken.push("display");
  }
  if (broken.length > 0) {
    flash(`Some settings failed to load: ${broken.join(", ")}`, true);
  }
}

void boot().catch((e) => {
  console.error("keebye: settings failed to start", e);
  flash(`Settings failed to start: ${uiError(e)}`, true);
});
