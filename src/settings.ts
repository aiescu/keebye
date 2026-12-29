import { wireHover } from "./hover";
import { wireThemeChange } from "./motion";
import { deliberateReturn, preventHeldActivation, write } from "./activation";
import { released } from "./press";
import { createFactory } from "./factory";
import type { HotkeyStatus } from "./hotkey-status";
import { wireTranslatedReply } from "./translated-reply";
import { formatHotkey, isWindows, physicalKey, renderCustomHotkey, wireCustomHotkey } from "./custom-hotkey";
import { checkPermissions } from "./permissions";
import { openPage, showUpdate, wireDashboard, renderHomeSettings, renderHomeAccount } from "./dashboard";
import { isPro, mayRunTasks } from "./pro";
import { wireDictationCheck } from "./dictation-check";
import { historyProblem } from "./history-problem";
import { FormError, createSnippetEditor } from "./voice-snippets";
import { createIntegrations } from "./integrations";
import { createAccount } from "./account";
import { createInvite } from "./refer";
import { lightUp, wireSearch } from "./search";
import { LANGUAGES, speechLanguage } from "./onboarding-data";
import { isCanary, type CanaryEngine } from "./canary";
import { ENGINE_NAMES } from "./engine-names";
import { canTranslate, sameSpeechSelection, selectSpeechEngine } from "./speech-language";
import { AGENT_NAMES, agentName } from "./targets";
import { appLabel } from "./app-icons";
import { appTitle } from "./app-name";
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
  factory_destination: "tasks",
  task_autonomy_cap: "read",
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
  task_agent: "auto",
  mic_idle_release: true,
  task_review_by_default: false,
  task_keep_going: false,
  task_voice_alerts: true,
  notices: "everything",
  notice_figures: true,
  notice_question: false,
  notice_sound: false,
  voice_commands: false,
};

/** What the cloud engine does with audio, shown while it is the selected engine. */
const CLOUD_HINT =
  "Each dictation is sent to Keebye's servers and on to a speech provider to be transcribed. Keebye does not keep the audio or the text; the provider handles them under its own terms. It needs an internet connection: with no connection, or once the month's cloud minutes are used, dictation stops until you pick an on-device engine.";

/** Local file actions need a named target, including an effective Free fallback. */
const SPEECH_MODELS = new Map<string, { name: string; size: string }>([
  ["parakeet_int8", { name: ENGINE_NAMES.parakeet_int8, size: "~671 MB" }],
  ["parakeet_int8_202612", { name: ENGINE_NAMES.parakeet_int8_202612, size: "~660 MB" }],
  ["parakeet_fp32", { name: ENGINE_NAMES.parakeet_fp32, size: "~2.55 GB" }],
  ["canary", { name: ENGINE_NAMES.canary, size: "~1 GB" }],
  ["canary_202612", { name: ENGINE_NAMES.canary_202612, size: "~1.05 GB" }],
]);

function flash(text: string, error = false): void {
  // Only failures are surfaced. Every control applies on change, so a "Saved"
  // confirmation after each click was noise (founder request 2026-09-11); the
  // status bar is reserved for "your change did not stick", which stays put
  // until the next successful save clears it.
  delete statusEl.dataset.hint;
  if (!error) {
    statusEl.textContent = "";
    delete statusEl.dataset.tone;
    return;
  }
  statusEl.textContent = text;
  statusEl.dataset.tone = "error";
}

/** What to do next on this page, such as filling in a second field. It goes with the page. */
function hint(text: string): void {
  flash(text, true);
  statusEl.dataset.hint = "";
}
function dropHint(): void {
  if (statusEl.dataset.hint !== undefined) flash("");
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
      "Settings could not be loaded. Reopen the window before changing anything.",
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
      if (!(e instanceof FormError)) flash(`Could not save: ${uiError(e)}`, true);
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
const factory = createFactory(apply);
const openPricing = (): void => {
  void invoke("auth_open_site", { path: "/#pricing" }).catch(e => flash(`Could not open Pro: ${uiError(e)}`, true));
};
const integrations = createIntegrations(openPricing, () => void openPage("account", "account-retry"));

// Project names and the list of terminals need what runs in the focused
// terminal, which only the Mac app can read. Drop them from Settings search too.
if (isWindows()) {
  for (const node of document.querySelectorAll("[data-mac-only]")) node.remove();
  for (const node of document.querySelectorAll<HTMLElement>("[data-hover-windows]")) node.dataset.hover = node.dataset.hoverWindows;
}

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
  (document.getElementById("auto-gain") as HTMLInputElement).checked = pending.auto_gain;
  renderPolishSelection();
  renderLanguages();
  void renderSystemProfile();
  integrations.render();
}

// --- Account ----------------------------------------------------------------

interface AuthState {
  session_revision?: number;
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
const invite = createInvite(() => pending ? formatHotkey(pending) : "your key");
const account = createAccount(message => flash(message, true), () => void loadAccount());
let accountGeneration = 0;
let shownStorageError: string | null = null;
let accountRevision = -1;
let accountSignedIn: boolean | undefined;
let accountEmail: string | undefined;
let syncReplyAccount: ReturnType<typeof wireTranslatedReply> | undefined;
function renderAccount(auth: AuthState): void {
  const revision = auth.session_revision;
  if (revision !== undefined && revision < accountRevision) return;
  const email = auth.user?.email;
  const changed = revision !== undefined && accountRevision >= 0 && revision !== accountRevision;
  if (!auth.authenticated || accountSignedIn === false || changed || (accountEmail && email && accountEmail !== email)) {
    // The Settings window can outlive a login. Keep saved preferences, never
    // an unfinished choice of model waiting for its source language.
    choosingCanarySource = undefined;
    setSpeechActions("hidden");
    speechHint.textContent = "";
    downloadFailure = null;
    ++dictionarySession;
    resetDictionaryDraft(false);
    dictSearch.value = "";
    renderDictionary();
  }
  if (revision !== undefined) accountRevision = revision;
  accountSignedIn = auth.authenticated;
  accountEmail = email;
  renderHomeAccount(auth, account.paymentDue(auth));
  const owner = !auth.authenticated ? null : auth.session_revision === undefined
    ? auth.user?.email || "active" : String(auth.session_revision);
  factory.setAccount(owner, mayRunTasks(auth));
  invite.setAccount(owner);
  premiumVerificationRequired = auth.authenticated && auth.premium_verification_required === true;
  account.render(auth, isPro(auth));
  document.getElementById("account-storage-error")!.hidden = !auth.storage_error;
  if (auth.storage_error) {
    console.error("Account storage failed", auth.storage_error);
    document.getElementById("account-storage-message")!.textContent = "Keebye could not use the protected storage of this computer. You may have to sign in again after a restart. Signing out and in again can fix it.";
    write(document.getElementById("storage-sign-out")!, "Sign out");
    if (shownStorageError !== auth.storage_error) document.querySelector<HTMLButtonElement>(".sidebar-account")?.click();
  }
  shownStorageError = auth.storage_error ?? null;

  capabilities = auth.authenticated ? (auth.capabilities ?? { canary: false, localLlm: false }) : { canary: false, localLlm: false };
  integrations.setCapabilities(auth.authenticated ? auth.capabilities : null, premiumVerificationRequired);
  renderPremium();
  void renderPolishModelState();
  void renderEngineModelState();
}
const canUseCanary = () => capabilities.canary && !premiumVerificationRequired;
const canUsePolish = () => capabilities.localLlm && !premiumVerificationRequired;
function renderPremium(): void {
  const engines = document.getElementById("stt-engine") as HTMLSelectElement;
  for (const option of engines.options) {
    if (isCanary(option.value)) option.disabled = !canUseCanary();
  }
  // The cloud engine is listed only for an account that can use it.
  if (capabilities.cloudStt || pending.stt_engine === "cloud") {
    if (!engines.contains(cloudOption)) engines.append(cloudOption);
  } else cloudOption.remove();
  cloudOption.disabled = !capabilities.cloudStt;
  (document.querySelector('#polish-mode option[value="local_llm"]') as HTMLOptionElement).disabled = !canUsePolish();
  renderCanaryControls();
  renderLivePreview();
  document.getElementById("speech-upgrade")!.hidden = accountSignedIn === false || premiumVerificationRequired || (capabilities.canary && capabilities.localLlm);
  document.getElementById("premium-hint")!.textContent = accountSignedIn === false
    ? "Sign in to dictate. Your speech preferences are saved on this device." : premiumVerificationRequired
    ? "Check Pro access online in Account. Free dictation remains available." :
    (!capabilities.canary && isCanary(pending.stt_engine)) || (!capabilities.localLlm && pending.polish_mode === "local_llm")
    ? "Your Pro preferences are kept. You can use a free engine and standard cleanup. Download Parakeet if needed."
    : capabilities.canary && capabilities.localLlm ? ""
    : "Canary multilingual speech and local AI polish require Pro.";
}
async function loadAccount(): Promise<void> {
  const generation = ++accountGeneration;
  try {
    const auth = await invoke<AuthState>("auth_get_state");
    if (generation === accountGeneration) {
      syncReplyAccount?.(auth);
      renderAccount(auth);
    }
  } catch (e) {
    if (generation !== accountGeneration) return;
    account.fail(e);
  }
}
function wireAccount(): void {
  account.wire();
  document.getElementById("speech-upgrade")!.addEventListener("click", openPricing);
  void listen<AuthState>("auth-state-changed", event => { ++accountGeneration; renderAccount(event.payload); }).then(loadAccount).catch(e => { flash(`Account updates unavailable: ${uiError(e)}`, true); void loadAccount(); });
}
interface UpdateState { status: string; version: string | null; body: string | null; error: string | null }
function wireUpdates(): void {
  const check = document.getElementById("update-check") as HTMLButtonElement;
  const install = document.getElementById("update-install") as HTMLButtonElement;
  const site = document.getElementById("update-download") as HTMLButtonElement;
  const status = document.getElementById("update-state")!;
  let generation = 0;
  const render = (value: UpdateState) => {
    if (value.status === "error") console.error("Keebye update failed", value.error);
    const windows = isWindows();
    const labels: Record<string, string> = { preview: "Preview build. Install updates manually.", idle: "Check for a new version.", checking: "Checking for updates…", available: `Version ${value.version ?? ""} is available. ${windows ? "Keebye closes to install it and then opens again. Finish dictating first." : "Install when you have finished dictating."}`, up_to_date: "You're up to date.", by_hand: "Updates for Windows are installed by hand. Download the latest version from keebye.com.", installing: windows ? "Downloading the update. Keebye closes to install it." : "Installing update…", installed: "Update installed. Restart Keebye when you're ready.", look_failed: "Keebye could not look for updates. It tries again later.", error: "Could not update Keebye. Check again to retry." };
    // An install that had to wait after the download says what for.
    const waits = value.status === "available" && value.error;
    status.textContent = waits || (labels[value.status] ?? "Update status unavailable.");
    document.getElementById("update-notes")!.textContent = value.body ?? "";
    const preview = value.status === "preview";
    check.hidden = preview;
    check.disabled = preview || value.status === "checking" || value.status === "installing";
    install.hidden = value.status !== "available"; install.disabled = preview;
    site.hidden = value.status !== "by_hand";
    showUpdate(value.status === "installed" ? "" : value.version ?? "");
  };
  const run = async (command: string) => {
    const request = ++generation; check.disabled = true; install.disabled = true;
    try { const value = await invoke<UpdateState>(command); if (request === generation) render(value); }
    // An install that Keebye refuses says itself what to do first. Looking again would not help then.
    catch (e) { if (request === generation) { status.textContent = `${command === "install_update" ? "" : "Keebye could not look for updates. "}${uiError(e)}`; check.disabled = false; install.disabled = false; } }
  };
  check.addEventListener("click", () => void run("check_for_updates"));
  install.addEventListener("click", () => void run("install_update"));
  site.addEventListener("click", () => {
    void invoke("auth_open_site", { path: "/#download" }).catch(e => flash(`Could not open the download page: ${uiError(e)}`, true));
  });
  // The entry in the Keebye menu leads here. A window that opens only for it has missed the event, so it asks.
  const arrive = async () => { if (await invoke<boolean>("update_asked").catch(() => false)) openPage("settings", install.hidden ? "update-state" : "update-install"); };
  void listen<UpdateState>("update-status", event => { ++generation; render(event.payload); }).then(() => run("update_status")).catch(e => { status.textContent = `Update status unavailable: ${uiError(e)}`; })
    .then(arrive);
  void listen("update-open", () => void arrive()).catch(() => { /* The window still opens, where it was. */ });
}

// Installed weights and a usable in-memory model are separate states.
const polishMode = document.getElementById("polish-mode") as HTMLSelectElement;
const polishButton = document.getElementById("polish-download") as HTMLButtonElement;
const polishStatus = document.getElementById("polish-status")!;
const downloadPolishLabel = polishButton.textContent;
const localPolishSelected = () => !loadFailed && canUsePolish()
  && pending.polish_mode === "local_llm" && polishMode.value === "local_llm";
type PolishAction = "download" | "load" | "check";
let polishAction: PolishAction | undefined;
let polishGeneration = 0;
let polishStarting = false;
let polishDownloading = false;
const polishDownloadText = (pct?: number) =>
  `Downloading polish model…${pct === undefined ? "" : ` ${pct}%.`} You can keep dictating with standard cleanup.`;
const POLISH_UNSUPPORTED = "This PC’s processor can’t run AI polish. Dictation uses standard cleanup.";
let renderedPolishMode: string | undefined;

function renderPolishSelection(): void {
  polishMode.value = pending.polish_mode;
  // Unrelated autosaves also redraw Settings. Only a mode change, account
  // refresh or model notification needs to check the model again.
  if (renderedPolishMode === pending.polish_mode) return;
  renderedPolishMode = pending.polish_mode;
  void renderPolishModelState();
}

function disablePolishAction(): void {
  // The button disappears as loading starts. Keep keyboard users on the row.
  if (document.activeElement === polishButton) polishMode.focus({ preventScroll: true });
  polishButton.disabled = true;
}

function showPolishStatus(message: string, action?: PolishAction, downloading = false): void {
  polishDownloading = downloading;
  polishStatus.textContent = message;
  polishAction = action;
  if (!action || downloading) disablePolishAction();
  else polishButton.disabled = false;
  polishButton.hidden = !action;
  write(polishButton, action === "load" ? "Retry loading" : action === "check" ? "Check again" : downloadPolishLabel);
}

async function renderPolishModelState(failure?: string): Promise<void> {
  const generation = ++polishGeneration;
  if (!localPolishSelected()) return showPolishStatus("Standard cleanup · Free");
  if (polishStarting) return; // A command rechecks both states when it settles.
  // A download can finish and loading begin in the same event burst. Someone may be pressing the button.
  await released();
  if (generation !== polishGeneration) return;
  disablePolishAction();
  try {
    const model = await invoke<{ status: string; pct?: number }>("llm_model_status");
    if (generation !== polishGeneration) return;
    if (model.status === "downloading") return showPolishStatus(polishDownloadText(model.pct), "download", true);
    if (model.status === "error" || model.status === "missing") {
      // Every Mac can run the model. Do not offer a PC a download it can't use.
      const engine = isWindows() ? await invoke<string>("llm_polish_status") : "";
      if (generation !== polishGeneration) return;
      if (engine === "unsupported") return showPolishStatus(POLISH_UNSUPPORTED);
      return showPolishStatus(failure ?? "Polish model unavailable. Download it to use local AI polish. Standard cleanup remains available.", "download");
    }
    if (model.status !== "ready") return showPolishStatus("Could not check AI polish.", "check");
    const engine = await invoke<string>("llm_polish_status");
    if (generation !== polishGeneration) return;
    if (engine === "ready") showPolishStatus("AI polish ready.");
    else if (engine === "loading") showPolishStatus("Loading AI polish… You can keep dictating with standard cleanup.");
    else if (engine === "failed") showPolishStatus(failure ?? "AI polish couldn’t load. Dictation uses standard cleanup.", "load");
    else if (engine === "unsupported") showPolishStatus(POLISH_UNSUPPORTED);
    else if (engine === "off") showPolishStatus("Model installed. Dictation uses standard cleanup.");
    else showPolishStatus("Could not check AI polish.", "check");
  } catch (e) {
    if (generation === polishGeneration) showPolishStatus(`Could not check AI polish. ${uiError(e)}`, "check");
  }
}

function wireVoice(): void {
  void listen("llm-polish-changed", () => void renderPolishModelState()).catch(() => {
    // Refocusing Settings also refreshes this status through renderAccount.
  });
  polishButton.addEventListener("click", async () => {
    if (!localPolishSelected() || !polishAction || polishButton.disabled || polishStarting) return;
    if (polishAction === "check") return renderPolishModelState();
    const generation = ++polishGeneration;
    const loadOnly = polishAction === "load";
    polishStarting = true;
    disablePolishAction();
    polishStatus.textContent = loadOnly ? "Retrying AI polish… Standard cleanup remains available." : "Starting download…";
    let failure: string | undefined;
    try {
      // A retry never grants download consent if the model file disappeared.
      await invoke("start_llm_download", loadOnly ? { loadOnly: true } : undefined);
    } catch (e) {
      if (generation === polishGeneration) failure = `${uiError(e)} Standard cleanup remains available.`;
    } finally { polishStarting = false; }
    void renderPolishModelState(failure);
  });
  const gain = document.getElementById("auto-gain") as HTMLInputElement;
  gain.addEventListener("change", () => { const value = gain.checked; void apply(s => { s.auto_gain = value; }); });
  polishMode.addEventListener("change", () => {
    const value = polishMode.value;
    if (value === "local_llm" && !canUsePolish()) { renderAll(); return; }
    ++polishGeneration;
    renderedPolishMode = undefined;
    showPolishStatus("Saving cleanup preference…");
    void apply(s => {
      if (value === "local_llm" && !canUsePolish()) throw new Error("Local AI polish requires Pro.");
      s.polish_mode = value;
    });
  });
}
let refreshPermissions: (() => void) | undefined;
function wirePermissions(): void {
  const status = document.getElementById("permissions-status")!;
  const retry = document.getElementById("permissions-retry")!;
  const panel = document.getElementById("panel-settings")!;
  const windows = isWindows();
  if (windows) {
    // Omit this row from Settings search too. Windows has no Accessibility grant.
    document.getElementById("permission-ax")!.closest(".permission-row")?.remove();
    const mic = document.getElementById("permission-mic")!;
    mic.textContent = "Open settings";
    mic.setAttribute("aria-label", "Open settings for microphone access");
    mic.setAttribute("aria-describedby", "permissions-status");
  }
  let generation = 0;
  const rows = ([
    ["mic", "microphone", "request_microphone"],
    ["ax", "accessibility", "request_accessibility"],
  ] as const).filter(([id]) => !windows || id === "mic");
  const check = async () => {
    const request = ++generation;
    status.textContent = "Checking permissions…";
    try {
      const p = await checkPermissions(windows);
      const { scope, appName } = p;
      if (request !== generation) return;
      for (const [id, key] of rows) {
        const state = document.getElementById(`permission-${id}-state`)!;
        const action = document.getElementById(`permission-${id}`)!;
        if (id === "ax") {
          action.toggleAttribute("data-request-typing", scope === "blocked");
          write(action, scope === "blocked" ? "Request typing access"
            : p.accessibility ? "Review access" : "Allow Accessibility");
          if (p.accessibility && (scope === "selected" || scope === "blocked")) {
            state.textContent = scope === "selected" ? "Selected apps" : "Insertion blocked";
            state.dataset.state = "needed";
            action.hidden = false;
            continue;
          }
        }
        // Windows reports explicit denials. Otherwise the OS may still ask on use.
        state.textContent = windows ? (p[key] ? "Checked on use" : "Blocked") : (p[key] ? "Granted" : "Needed");
        state.dataset.state = p[key] ? (windows ? "on-use" : "granted") : "needed";
        if (p[key] && action === document.activeElement) retry.focus();
        action.hidden = p[key];
      }
      status.textContent = !windows && !p.accessibility
        ? `Choose ${appName} in Privacy & Security → System & App Protection Override or Accessibility. If it’s missing, use + to add it.`
        : scope === "selected"
        ? `${appName} can type only in the apps you allow. Check the destination app under System & App Protection Override or Accessibility.`
        : scope === "blocked"
        ? `Request typing access to let ${appName} paste at your cursor. Review the apps it can control under System & App Protection Override or Accessibility.`
        : windows && !p.microphone
        ? "In Windows Settings, turn on microphone access and allow desktop apps to use it." : "";
    } catch (e) {
      if (request !== generation) return;
      for (const [id] of rows) {
        const state = document.getElementById(`permission-${id}-state`)!;
        state.textContent = "Unknown";
        state.dataset.state = "unknown";
        const action = document.getElementById(`permission-${id}`)!;
        action.removeAttribute("data-request-typing");
        if (id === "ax") write(action, "Review access");
        action.hidden = false;
      }
      status.textContent = `Could not check permissions: ${uiError(e)}. Check again to retry.`;
    }
  };
  refreshPermissions = () => { if (panel.isConnected && !panel.hidden) void check(); };
  window.addEventListener("focus", refreshPermissions);
  retry.addEventListener("click", () => void check());
  for (const [id, , command] of rows) {
    const action = document.getElementById(`permission-${id}`)!;
    action.addEventListener("click", async () => {
      if (action.hidden || action.hasAttribute("aria-busy")) return;
      const request = ++generation;
      action.setAttribute("aria-busy", "true");
      try {
        if (id === "ax" && action.hasAttribute("data-request-typing")) await invoke(command, { typing: true });
        else await invoke(command);
        if (request === generation) await check();
      } catch (e) {
        if (request === generation) status.textContent = windows
          ? "Search Windows Settings for microphone privacy." : `Could not request permission: ${uiError(e)}`;
      } finally { action.removeAttribute("aria-busy"); }
    });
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
    if (isWindows()) {
      // The persisted identifiers are shared. Present the physical key that
      // the Windows hook actually reserves, just as Home and setup do.
      const key = formatHotkey({ hotkey: radio.value as Settings["hotkey"] });
      radio.parentElement!.replaceChildren(radio, " " + key);
    }
    radio.addEventListener("change", () => {
      if (radio.checked) {
        const value = radio.value as Settings["hotkey"];
        void apply((s) => (s.hotkey = value));
      }
    });
  }
}

let shortcutWarning = "";
/** Refresh the shortcut cues only. Keep drafts, focus and edits intact. */
function showShortcutStatus({ requested, armed }: HotkeyStatus, fromEvent: boolean): void {
  if (loadFailed) return;
  renderHomeSettings(pending, false);
  renderFactory();
  if (requested !== pending.hotkey) return;
  if (armed === requested) {
    // The shortcut works again. Clear its own warning and no other message.
    if (shortcutWarning && statusEl.textContent === shortcutWarning) flash("");
    return;
  }
  if (!fromEvent) return;
  const key = formatHotkey(pending);
  shortcutWarning = armed ? `Couldn’t switch to ${key}. Still using ${physicalKey(armed)}.`
    : isWindows() ? `Couldn’t activate ${key}. Choose another shortcut and try again.`
    : `Couldn’t activate ${key}. Check Accessibility access, then try again.`;
  flash(shortcutWarning, true);
}

// --- Dictionary -----------------------------------------------------------

// Match the native phrase comparison for search only. Even visually identical
// legacy rows keep their original spelling and exact edit/remove identity.
function dictionarySearchKey(text: string): string {
  return text.split(/\p{White_Space}+/u).filter(Boolean)
    .map(word => word.normalize("NFC").toLowerCase().replace(/[’‘ʼ]/gu, "'").replace(/ş/gu, "ș").replace(/ţ/gu, "ț"))
    .join(" ");
}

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
const dictTry = document.getElementById("dict-try") as HTMLDetailsElement;
const dictExample = document.getElementById("dict-example") as HTMLTextAreaElement;
let previewTimer: ReturnType<typeof setTimeout>;
let previewRevision = 0;
let dictionarySession = 0;

// On short windows, reveal the result only when the focused input also
// fits. At higher zoom keep the cursor visible and let Tab reach the result.
function revealDictionaryFeedback(output: HTMLElement): void {
  const active = document.activeElement;
  if (active !== dictFrom && active !== dictTo && active !== dictExample) return;
  const panel = document.getElementById("panel-dictionary")!;
  const height = output.getBoundingClientRect().bottom - active.getBoundingClientRect().top;
  const target = height + 16 <= panel.clientHeight ? output : active;
  target.scrollIntoView?.({ block: "nearest", inline: "nearest" });
}

// Test only the draft pair against the user's example. The native matcher
// supplies untouched fragments between changes, including protected literals.
function previewDictionaryDraft(composing = false): void {
  const revision = ++previewRevision;
  clearTimeout(previewTimer);
  const result = document.getElementById("dict-preview")!;
  const status = document.getElementById("dict-preview-status")!;
  result.replaceChildren();
  result.hidden = true;
  status.textContent = "";
  delete status.dataset.tone;
  if (!dictTry.open) return;
  const heard = dictFrom.value.trim(), written = dictTo.value.trim(), text = dictExample.value;
  if (composing || !text.trim()) return;
  if (!heard || !written) {
    status.textContent = "Enter both spellings above to preview this sentence.";
    return;
  }
  const current = () => {
    if (revision !== previewRevision || !dictTry.open || !dictTry.isConnected) return false;
    if (text === dictExample.value && heard === dictFrom.value.trim() && written === dictTo.value.trim()) return true;
    // Autofill can update a value without sending an input event.
    previewDictionaryDraft();
    return false;
  };
  previewTimer = setTimeout(async () => {
    if (!current()) return;
    status.textContent = "Checking…";
    try {
      const parts = await invoke<unknown>("preview_correction", { text, heard, written });
      if (!current()) return;
      if (!Array.isArray(parts) || parts.length < 2 || !parts.every(part => typeof part === "string")) {
        throw new Error();
      }
      const content = document.createDocumentFragment();
      parts.forEach((part, index) => {
        if (index) {
          const mark = document.createElement("mark");
          mark.textContent = written;
          content.append(mark);
        }
        content.append(part);
      });
      result.replaceChildren(content);
      result.hidden = false;
      const first = result.querySelector("mark")!;
      result.scrollTop = first.offsetTop - result.clientHeight / 3;
      status.textContent = parts.length === 2 ? "1 change" : `${parts.length - 1} changes`;
      revealDictionaryFeedback(result);
    } catch (e) {
      if (!current()) return;
      status.dataset.tone = "error";
      status.textContent = typeof e === "string" ? e : "Preview unavailable. Edit the sentence to try again.";
      revealDictionaryFeedback(status);
    }
  }, 120);
}

function resetDictionaryDraft(returnFocus = true, sample = dictExample.value): void {
  editing = null;
  dropHint();
  dictFrom.value = dictTo.value = "";
  write(dictAdd, "Add");
  dictCancel.hidden = true;
  if (dictExample.value === sample) {
    dictTry.open = false;
    dictExample.value = "";
  }
  previewDictionaryDraft();
  if (returnFocus) dictFrom.focus();
}

/**
 * A removed row takes the keyboard with it. Call the result once the list is drawn again: the focus goes to
 * Remove on the next row, on the one before or to `empty`, unless the person went on meanwhile.
 */
function holdPlace(button: HTMLButtonElement, list: HTMLElement, empty: HTMLElement): () => void {
  const removes = () => [...list.querySelectorAll<HTMLElement>("[data-remove]")];
  const place = button.matches(":focus-visible") ? removes().indexOf(button) : -1;
  return () => {
    if (place < 0 || (document.activeElement !== button && document.activeElement !== document.body)) return;
    (removes()[place] ?? removes()[place - 1] ?? empty).focus();
  };
}

function renderDictionary(): void {
  const body = document.getElementById("dict-body") as HTMLElement;
  const head = document.getElementById("dict-head") as HTMLElement;
  const empty = document.getElementById("dict-empty") as HTMLElement;
  body.replaceChildren();
  const q = dictionarySearchKey(dictSearch.value);
  dictSearch.hidden = !pending.dictionary.length && !dictSearch.value;
  const dictionary = pending.dictionary;
  const rows = dictionary.map(([from, to]) => ({
    from, to, removed: false,
  }));
  rows.forEach((row, index) => {
    const { from, to } = row;
    if (q && !dictionarySearchKey(from).includes(q) && !dictionarySearchKey(to).includes(q)) return;
    const tr = document.createElement("tr");
    const fromTd = document.createElement("td");
    fromTd.textContent = from;
    const toTd = document.createElement("td");
    toTd.textContent = to;
    fromTd.dir = toTd.dir = "auto";
    const rmTd = document.createElement("td");
    const edit = document.createElement("button");
    edit.type = "button";
    edit.dataset.edit = "";
    edit.dataset.hover = "Change this replacement";
    edit.textContent = "Edit";
    edit.setAttribute("aria-label", `Edit "${from}" → "${to}"`);
    edit.addEventListener("click", () => {
      if (submitting) return;
      if (dictFrom.value || dictTo.value) {
        dictCancel.hidden = false;
        hint("Finish or cancel the current replacement first.");
        dictFrom.focus();
        return;
      }
      editing = { index, from, to, copies: copiesOf(dictionary, from, to) };
      dictFrom.value = from;
      dictTo.value = to;
      dictAdd.textContent = "Save";
      dictCancel.hidden = false;
      previewDictionaryDraft();
      dictTo.focus();
      dictTo.select();
    });
    const rm = document.createElement("button");
    rm.dataset.remove = "";
    rm.dataset.hover = "Removes it. Later dictations keep the word as heard.";
    rm.type = "button";
    rm.textContent = "Remove";
    rm.setAttribute("aria-label", `Remove "${from}" → "${to}"`);
    rm.addEventListener("keydown", preventHeldActivation);
    rm.addEventListener("click", event => {
      // A double-click must not also remove the row that moves up.
      if (event.detail > 1 || rm.disabled) return;
      const moveOn = holdPlace(rm, body, dictFrom);
      rm.disabled = true;
      let at = -1;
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
        at = matches[occurrence];
        s.dictionary.splice(at, 1);
      }).then((saved) => {
        row.removed = saved;
        rm.disabled = saved;
        moveOn();
        if (!saved || !editing) return;
        // Keep an open edit on its own row when one above it goes away. When its
        // own row goes, what was typed can still be added as a new replacement.
        if (at < editing.index) editing.index--;
        else if (at === editing.index && editing.copies === 1) {
          editing = null;
          dictAdd.textContent = "Add";
        }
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
    } catch { hint("Could not refresh Dictionary. Reopen this tab to retry."); }
  });
}

function wireDictionary(): void {
  const panel = document.getElementById("panel-dictionary")!;
  window.addEventListener("focus", () => { if (!panel.hidden) refreshDictionary(); });
  dictSearch.addEventListener("input", renderDictionary);
  dictCancel.addEventListener("click", () => { resetDictionaryDraft(); flash(""); });
  dictTry.addEventListener("toggle", () => {
    if (!dictTry.open) dictExample.value = "";
    previewDictionaryDraft();
  });
  dictTry.addEventListener("keydown", event => {
    if (event.key !== "Escape" || event.isComposing || !dictTry.open) return;
    event.preventDefault();
    dictTry.open = false;
    dictExample.value = "";
    previewDictionaryDraft();
    dictTry.querySelector("summary")!.focus();
  });
  for (const field of [dictFrom, dictTo, dictExample]) {
    field.addEventListener("input", event => previewDictionaryDraft((event as InputEvent).isComposing));
    field.addEventListener("compositionend", () => previewDictionaryDraft());
  }
  const submit = (): void => {
    if (submitting) return;
    const rawFrom = dictFrom.value;
    const rawTo = dictTo.value;
    const filter = dictSearch.value;
    const sample = dictExample.value;
    const from = rawFrom.trim();
    const to = rawTo.trim();
    if (!from || !to) {
      hint("Enter both spellings to save a replacement.");
      (!from ? dictFrom : dictTo).focus();
      return;
    }
    const edit = editing;
    if (edit?.from === from && edit.to === to) {
      resetDictionaryDraft();
      return;
    }
    submitting = dictAdd.disabled = dictCancel.disabled = true;
    const session = dictionarySession;
    void apply((s) => {
      if (session !== dictionarySession) return;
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
      if (!saved || session !== dictionarySession) return;
      // Disabling the submit button can move focus to the body. If the user
      // started a search or moved on during the write, leave them there.
      const active = document.activeElement;
      const inEditor = active === document.body || !!active?.closest(".dict-add");
      if (inEditor && filter && filter === dictSearch.value) {
        dictSearch.value = "";
        renderDictionary();
      }
      if (dictFrom.value === rawFrom && dictTo.value === rawTo) resetDictionaryDraft(inEditor, sample);
      else if (edit) editing = { index: edit.index, from, to, copies: copiesOf(pending.dictionary, from, to) };
    });
  };
  dictAdd.addEventListener("click", submit);
  for (const field of [dictFrom, dictTo]) {
    field.addEventListener("keydown", (e) => {
      if (e.isComposing) return;
      if (deliberateReturn(e)) submit();
      if (e.key === "Escape" && editing && !submitting) resetDictionaryDraft();
    });
  }
}

// --- Per-app enhancement --------------------------------------------------

/** The controls of one app in the list of cleanup choices. */
const appRow = (bundle?: string) => [...document.querySelectorAll<HTMLElement>("#perapp-list li")].find(row => row.dataset.app === bundle);

function renderPerApp(): void {
  (document.getElementById("enh-default") as HTMLInputElement).checked =
    pending.enhancement_default;
  const list = document.getElementById("perapp-list") as HTMLElement;
  const empty = document.getElementById("perapp-empty") as HTMLElement;
  // Every save draws the list anew. The keyboard goes back to the same control of the same app.
  const held = list.querySelector<HTMLElement>(":focus"), app = held?.closest("li")?.dataset.app;
  list.replaceChildren();
  const entries = Object.entries(pending.per_app_enhancement);
  empty.hidden = entries.length > 0;
  for (const [bundle, enabled] of entries) {
    const li = document.createElement("li");
    li.dataset.app = bundle;
    const label = document.createElement("label");
    label.className = "toggle";
    const cb = document.createElement("input");
    cb.type = "checkbox";
    cb.checked = enabled;
    cb.addEventListener("change", () => {
      const value = cb.checked;
      void apply((s) => (s.per_app_enhancement[bundle] = value));
    });
    const app = appLabel(appTitle(bundle));
    app.title = bundle;
    app.dataset.hover = `App ID: ${bundle}`;
    label.append(cb, app);
    const rm = document.createElement("button");
    rm.type = "button";
    rm.className = "pill-button";
    rm.textContent = "Remove";
    rm.setAttribute("aria-label", `Remove override for ${appTitle(bundle)}`);
    rm.dataset.remove = "";
    rm.addEventListener("keydown", preventHeldActivation);
    rm.dataset.hover = "This app then follows your default again";
    rm.addEventListener("click", event => {
      if (event.detail > 1) return;
      void apply((s) => delete s.per_app_enhancement[bundle]).then(holdPlace(rm, list, document.getElementById("enh-default")!));
    });
    li.append(label, rm);
    list.append(li);
  }
  if (held) appRow(app)?.querySelector<HTMLElement>(held.localName)?.focus({ preventScroll: true });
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
      hint("No other app detected yet. Use the target app briefly, then try again.");
      return;
    }
    // Default the new override to the opposite of the global default so the
    // entry is meaningful the moment it is added. An app that is listed keeps
    // its choice. The keyboard goes to it, and a light shows which one it is.
    let listed = false;
    await apply((s) => {
      listed = bundle in s.per_app_enhancement;
      if (!listed) s.per_app_enhancement[bundle] = !s.enhancement_default;
    });
    const row = listed ? appRow(bundle) : undefined;
    row?.querySelector("input")?.focus();
    if (row) lightUp(row);
  });
}

// --- Speech engine --------------------------------------------------------

// Choosing a valid source is part of the same edit as choosing the build.
// A tray change must invalidate the unfinished choice, even between builds.
let choosingCanarySource: { engine: CanaryEngine; from: Settings } | undefined;
let savingSpeech = false;
function renderCanaryControls(): void {
  const language = document.getElementById("stt-language") as HTMLSelectElement;
  const translate = document.getElementById("translate-english") as HTMLInputElement;
  const panel = document.getElementById("canary-options")!;
  const source = speechLanguage(pending.stt_language);
  const allowed = canUseCanary();
  if (choosingCanarySource && (!allowed || !sameSpeechSelection(choosingCanarySource.from, pending))) {
    choosingCanarySource = undefined;
  }
  const hide = !isCanary(pending.stt_engine) && !choosingCanarySource;
  // Without Pro, a saved translation keeps dictation paused. It can still be
  // turned off, but not on.
  const paused = !hide && !allowed && pending.translate_to_english;
  const active = document.activeElement;
  if ((hide || !allowed) && panel.contains(active) && !(paused && active === translate)) {
    document.getElementById("stt-engine")!.focus();
  }
  panel.hidden = hide;
  showSpeechAdvice();
  renderBuildHint(choosingCanarySource?.engine ?? pending.stt_engine);
  document.getElementById("languages-hint")!.textContent = languageProfileHint();
  language.value = source?.code ?? "";
  language.disabled = panel.hidden || !allowed || savingSpeech || loadFailed;
  translate.disabled = paused ? savingSpeech || loadFailed : language.disabled || !canTranslate(pending);
  translate.checked = paused || allowed && canTranslate(pending) && pending.translate_to_english;
  if (panel.hidden) return;
  const output = !allowed ? "—" : translate.checked ? "English" : source?.name ?? "—";
  panel.dataset.mode = !allowed ? "paused" : !source ? "choose" : translate.checked ? "translate" : "dictate";
  document.getElementById("canary-spoken")!.textContent = source?.name ?? "Choose a language";
  document.getElementById("canary-written")!.textContent = output;
  document.getElementById("canary-mode")!.textContent = !allowed ? "Paused" : !source ? "Choose source"
    : translate.checked ? "Translation" : "Dictation";
  document.getElementById("canary-cancel")!.hidden = !choosingCanarySource;
  document.getElementById("source-hint")!.textContent = choosingCanarySource
    ? choosingCanarySource.engine === "canary_202612"
      ? `Choose a spoken language for ${ENGINE_NAMES.canary_202612}.`
      : "Choose the language you’ll speak to switch to Canary."
    : !source ? "Pick a supported language to resume dictation."
    : "Canary listens for one language at a time.";
  document.getElementById("translate-hint")!.textContent = paused
    ? "Translation requires Pro access. Turn this off to dictate without it."
    : !allowed ? "Your Canary preferences are saved. Translation requires Pro access."
    : !source || source.code === "en" ? "Choose a non-English spoken language to translate."
    : translate.checked ? `Speak in ${source.name}. Keebye types in English.`
    : `Keebye types in ${source.name}. Turn this on for English text.`;
}

function languageProfileHint(): string {
  const engine = pending.stt_engine;
  if (choosingCanarySource || (isCanary(engine) && (canUseCanary() || pending.translate_to_english))) {
    return "Your list is saved for other engines. Canary uses the spoken language above.";
  }
  if (engine === "native" && !isWindows()) return "Apple Speech uses the system language. This list is saved for other engines.";
  if (engine === "cloud") return "Select one language as a hint for cloud dictation, or several for automatic detection.";
  return "Parakeet detects the language as you speak. Your choices help it use the right writing system and tell a filler from a word.";
}

function renderBuildHint(engine: string): void {
  document.getElementById("engine-build-hint")!.textContent = engine === "canary_202612"
    ? "This model downloads separately, only on request. Switching back keeps both models."
    : engine === "parakeet_int8_202612"
      ? `This free on-device model installs separately. Switch back to ${ENGINE_NAMES.parakeet_int8} anytime.`
      : engine === "parakeet_int8" && chosenLanguages().includes("ro")
        ? `For Romanian, try ${ENGINE_NAMES.parakeet_int8_202612}. It made fewer errors on our Romanian speech test.`
        : "";
}

function renderSttEngine(): void {
  const selected = document.getElementById("stt-engine") as HTMLSelectElement;
  selected.value = isWindows() && pending.stt_engine === "native" ? "" : pending.stt_engine;
  selected.disabled = savingSpeech || loadFailed;
  void renderEngineModelState();
}

/**
 * Reflect whether the selected engine's model is on disk.
 *
 * Selecting an engine only records the choice — it never starts a download.
 * The download command targets the saved selection, so wait for both the
 * settings write and the model status before offering that action.
 */
const speechHint = document.getElementById("engine-hint")!;
const download = document.getElementById("engine-download") as HTMLButtonElement;
const verifyFiles = document.getElementById("engine-verify") as HTMLButtonElement;
let modelStateGeneration = 0;
let downloadingEngine: string | undefined;
// A native check and a download start cannot overlap. Notifications may
// arrive before either reply. Losing the selected model or account retires
// the result without letting a second command race the first.
let fileCommand: { stale: boolean } | undefined;
let fileCheck: "checking" | "verified" | "damaged" | "failed" | undefined;
let skippedProgress = false;
let modelEventsUnavailable = false;
const speechDownloadText = (pct?: number) => `Downloading speech model…${pct === undefined ? "" : ` ${pct}%`}`;

// A minimized webview can miss the completion event. Reconcile only the
// active transfers or skipped updates when the controls become visible.
function resumeModelProgress(): void {
  if (document.hidden || document.getElementById("panel-settings")!.hidden) return;
  if (skippedProgress || modelEventsUnavailable || downloadingEngine) void renderEngineModelState();
  if (skippedProgress || modelEventsUnavailable || polishDownloading) void renderPolishModelState();
  skippedProgress = false;
}

// Idle status only describes the missing model. Keep the specific reason for
// the last failed download until that model is retried or becomes available.
let downloadFailure: { engine: string; message: string } | null = null;
// Free dictation may use Standard without overwriting the user's saved
// Canary preference. A translation request is never eligible for fallback.
function speechDownloadTarget(): string {
  return accountSignedIn && isCanary(pending.stt_engine) && !canUseCanary() && !pending.translate_to_english
    ? "parakeet_int8" : pending.stt_engine;
}

const fallbackHint = "Canary is paused. Dictation uses Parakeet Standard while Pro access is unavailable.";

function checkableSpeechModel(model: string) {
  if (loadFailed || !accountSignedIn || choosingCanarySource) return;
  if (isCanary(model) && (!canUseCanary() || !speechLanguage(pending.stt_language))) return;
  if (pending.translate_to_english && !canTranslate(pending)) return;
  return SPEECH_MODELS.get(model);
}

function setSpeechActions(state: "hidden" | "busy" | "available" | "check"): void {
  const focused = document.activeElement;
  if (state === "hidden" && fileCommand) fileCommand.stale = true;
  if (state !== "check") fileCheck = undefined;
  download.hidden = state === "hidden" || state === "check";
  download.disabled = state !== "available" || !!fileCommand;
  // Keep the initiating button focused through verification. Native disabled
  // would remove it from the keyboard order while the result is announced.
  verifyFiles.hidden = state !== "check" || (!!fileCommand && fileCheck !== "checking");
  verifyFiles.setAttribute("aria-busy", String(fileCheck === "checking"));
  verifyFiles.setAttribute("aria-disabled", String(!!fileCommand));
  if ((focused === download && download.disabled) || (focused === verifyFiles && verifyFiles.hidden)) {
    (download.disabled ? document.getElementById("stt-engine")! : download).focus({ preventScroll: true });
  }
}

function showFileCheck(model: string, name: string): void {
  if (verifyFiles.dataset.model !== model) {
    verifyFiles.dataset.model = model;
    verifyFiles.setAttribute("aria-label", `Check files for ${name}`);
  }
  const message = fileCheck === "checking" ? `Checking ${name} files on this device…`
    : fileCheck === "verified" ? `File check passed for ${name}.`
    : fileCheck === "failed" ? `Could not check ${name} files. Try again after dictation and downloads finish.`
    : model !== pending.stt_engine ? fallbackHint : "Model ready.";
  if (speechHint.textContent !== message) speechHint.textContent = message;
  setSpeechActions("check");
}

async function renderEngineModelState(): Promise<void> {
  const generation = ++modelStateGeneration;
  downloadingEngine = undefined;
  const engine = pending.stt_engine;
  const select = document.getElementById("stt-engine") as HTMLSelectElement;
  if (choosingCanarySource) {
    setSpeechActions("hidden");
    speechHint.textContent = "";
    return;
  }
  if (engine === "native" && isWindows()) {
    speechHint.textContent = "Apple Speech requires macOS. Choose Parakeet to dictate on this PC.";
    setSpeechActions("hidden");
    return;
  }
  if (select.value !== engine) { setSpeechActions("hidden"); return; }
  const model = speechDownloadTarget();
  const fallback = model !== engine;
  if (download.dataset.model !== model || download.dataset.engine !== engine) {
    setSpeechActions("hidden");
    if (fallback) speechHint.textContent = fallbackHint;
  }
  if (isCanary(engine) && !canUseCanary() && !fallback) {
    speechHint.textContent = accountSignedIn === false
      ? "Sign in with Pro to use Canary. Your language preferences are saved."
      : pending.translate_to_english
      ? "Translation is paused. Turn off Translate into English or choose Parakeet to dictate, or check Pro access in Account."
      : fallbackHint;
    setSpeechActions("hidden");
    return;
  }
  if (engine === "native") {
    speechHint.textContent = "Uses Apple Speech. Nothing to download.";
    setSpeechActions("hidden");
    return;
  }
  if (engine === "cloud") {
    speechHint.textContent = capabilities.cloudStt ? CLOUD_HINT : "Cloud transcription needs Pro. Pick an on-device engine to dictate.";
    setSpeechActions("hidden");
    return;
  }
  const status = await invoke<{ status: string; model?: string; pct?: number; reason?: string }>(
    fallback ? "effective_model_status" : "model_status",
  ).catch(() => null);
  if (generation !== modelStateGeneration || engine !== pending.stt_engine || model !== speechDownloadTarget()) return;
  if (!status && fileCheck) {
    if (fileCheck === "checking") return;
    setSpeechActions("hidden");
    speechHint.textContent = "Could not read the file status. Reload settings to try again.";
    document.getElementById("settings-retry")!.hidden = false;
    return;
  }
  const ready = status?.status === "ready";
  const downloading = status?.status === "downloading";
  const damaged = (status?.status === "error" && status.reason === "damaged")
    || (ready && fileCheck === "damaged");
  if (fallback) {
    // Explicit, current native evidence is required for a different model.
    if (status?.model !== model || (!ready && !downloading && !damaged &&
        !(status.status === "error" && status.reason === "missing"))) {
      setSpeechActions("hidden");
      speechHint.textContent = fallbackHint;
      return;
    }
  } else if (status?.model && status.model !== model) {
    setSpeechActions("hidden");
    speechHint.textContent = "The speech engine changed in another window. Reload settings to check the selected model.";
    document.getElementById("settings-retry")!.hidden = false;
    return;
  }
  if (downloading) downloadingEngine = model;
  if ((ready || downloading) && downloadFailure?.engine === model) downloadFailure = null;
  const failure = downloadFailure?.engine === model ? downloadFailure.message : undefined;
  download.dataset.model = model;
  download.dataset.engine = engine;
  const files = status?.model === model ? checkableSpeechModel(model) : undefined;
  if (damaged) {
    if (!files) {
      setSpeechActions("hidden");
      speechHint.textContent = accountSignedIn ? "Check your speech settings before repairing the model."
        : "Sign in to repair model files.";
      return;
    }
    // The damage notification may precede the reply. Keep the keyboard on
    // Check files until the user can actually activate Repair.
    if (fileCheck === "checking") return;
    const reason = failure ?? `${files.name} files are damaged.`;
    speechHint.textContent = `${reason} Repair may download ${files.size}.`
      + (fallback ? " Your Canary preferences will stay saved." : "");
    download.dataset.repair = "true";
    write(download, `Repair ${files.name}`);
    download.dataset.hover = "Downloads the damaged files again. Your settings stay as they are.";
    setSpeechActions("available");
    return;
  }
  delete download.dataset.repair;
  if (ready) {
    if (files) showFileCheck(model, files.name);
    else {
      setSpeechActions("hidden");
      speechHint.textContent = fallback ? fallbackHint : "Model ready.";
    }
    return;
  }
  const size = SPEECH_MODELS.get(model)?.size ?? "size unknown";
  download.dataset.hover = downloading ? "" : "Downloads the model once. Your speech then stays on this device.";
  const action = downloading ? "Downloading" : "Download";
  write(download, !downloading && (failure || !status) ? `Try again (${size})`
    : fallback ? `${action} Parakeet Standard`
    : `${downloading ? action : "Download model"} (${size})`);
  if (downloading) speechHint.textContent = speechDownloadText(status?.pct);
  else if (failure) speechHint.textContent = failure;
  else if (fallback) speechHint.textContent = `Download Parakeet Standard (${size}) to dictate on Free. Your Canary preferences will stay saved.`;
  else speechHint.textContent = status ? "Download once to dictate on this device." : "Could not check the model. Try again or select another engine.";
  setSpeechActions(downloading ? "busy" : "available");
}

function wireSttEngine(): void {
  const select = document.getElementById("stt-engine") as HTMLSelectElement;
  const language = document.getElementById("stt-language") as HTMLSelectElement;
  const translate = document.getElementById("translate-english") as HTMLInputElement;
  const cancel = document.getElementById("canary-cancel") as HTMLButtonElement;
  for (const { code, name, native } of LANGUAGES) {
    language.add(new Option(name === native ? name : `${name} · ${native}`, code));
  }
  if (isWindows()) {
    document.getElementById("mic-idle-release-hint")!.textContent =
      "Keebye releases the microphone after five idle minutes. The next time, start speaking when the pill says Listening.";
    select.querySelector('option[value="native"]')?.remove();
    const placeholder = new Option("Choose a Windows engine", "");
    placeholder.hidden = placeholder.disabled = true;
    select.prepend(placeholder);
  }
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
        setSpeechActions("hidden");
        speechHint.textContent = "Checking speech model…";
      }
      const languagesChanged = JSON.stringify(fresh.languages) !== JSON.stringify(pending.languages);
      const polishChanged = fresh.polish_mode !== pending.polish_mode;
      const dictionaryChanged = JSON.stringify(fresh.dictionary) !== JSON.stringify(pending.dictionary);
      // Setup and the tray can change the active shortcut and destination.
      // Factory needs the previous object intact to park text with its owner.
      // Avoid reconstructing editable rows while the user is typing in one.
      const gesturesChanged = fresh.hotkey !== pending.hotkey
        || JSON.stringify(fresh.custom_hotkey) !== JSON.stringify(pending.custom_hotkey)
        || fresh.dictation_mode !== pending.dictation_mode
        || fresh.factory_modifier !== pending.factory_modifier
        || fresh.factory_target !== pending.factory_target
        || fresh.factory_destination !== pending.factory_destination
        || fresh.task_review_by_default !== pending.task_review_by_default
        || fresh.task_keep_going !== pending.task_keep_going
        || fresh.task_agent !== pending.task_agent
        || fresh.task_autonomy_cap !== pending.task_autonomy_cap;
      pending = fresh;
      if (gesturesChanged) {
        renderHotkey();
        renderCustomHotkey(pending);
        renderHomeSettings(pending, false);
        renderControls();
      }
      renderPremium();
      renderSttEngine();
      renderFactory();
      if (polishChanged) renderPolishSelection();
      if (languagesChanged) renderLanguages();
      if (dictionaryChanged) renderDictionary();
      void renderSystemProfile();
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
  // A queued request must still match the source, engine and access the user
  // saw. A tray change or downgrade may have landed during the fresh read.
  function saveSpeech(change: (s: Settings) => void): void {
    const view = pending;
    const focused = document.activeElement;
    ++speechRevision;
    savingSpeech = select.disabled = language.disabled = translate.disabled = cancel.disabled = true;
    void apply(s => {
      if (!sameSpeechSelection(s, view)) {
        throw new Error("Speech settings changed in another window. Review the current language and try again.");
      }
      change(s);
    }).finally(() => {
      savingSpeech = cancel.disabled = false;
      select.disabled = loadFailed;
      renderCanaryControls();
      if (focused instanceof HTMLElement && document.activeElement === document.body && !focused.matches(":disabled")) {
        focused.focus({ preventScroll: true });
      }
    });
  }
  select.addEventListener("change", () => {
    const value = select.value;
    if (savingSpeech || !value || select.selectedOptions[0]?.disabled || (value === "native" && isWindows())) {
      renderSttEngine();
      return;
    }
    choosingCanarySource = isCanary(value) && !speechLanguage(pending.stt_language)
      ? { engine: value, from: pending } : undefined;
    if (choosingCanarySource) {
      // A legacy unsupported locale is recoverable without choosing English
      // on the user's behalf. Commit the new source and engine together.
      renderCanaryControls();
      renderSttEngine();
      language.focus();
      return;
    }
    ++modelStateGeneration;
    setSpeechActions("hidden");
    document.getElementById("engine-build-hint")!.textContent = "";
    speechHint.textContent = "Checking speech model…";
    saveSpeech(s => {
      if (isCanary(value) && !canUseCanary()) throw new Error("Canary requires Pro.");
      if (value === "cloud" && !capabilities.cloudStt) throw new Error("Cloud dictation requires Pro.");
      selectSpeechEngine(s, value);
    });
  });

  // A fast disk check can replace the focused button under a held key or
  // a double-click. A repair can fetch a large model and needs its own click.
  for (const button of [verifyFiles, download]) button.addEventListener("keydown", preventHeldActivation);
  verifyFiles.addEventListener("click", async event => {
    if (event.detail > 1) return;
    const model = speechDownloadTarget();
    const files = checkableSpeechModel(model);
    if (!files || verifyFiles.hidden || verifyFiles.getAttribute("aria-disabled") === "true"
        || savingSpeech || fileCommand || select.value !== pending.stt_engine
        || verifyFiles.dataset.model !== model || download.dataset.engine !== pending.stt_engine) return;
    ++modelStateGeneration; // An older status read must not undo the user's check.
    const request = { stale: false };
    fileCommand = request;
    fileCheck = "checking";
    showFileCheck(model, files.name);
    let result: "verified" | "damaged" | undefined;
    try { result = await invoke<"verified" | "damaged">("verify_speech_model", { model }); }
    catch { /* File read errors may contain private paths. Offer a safe retry. */ }
    if (!request.stale && fileCheck === "checking") {
      fileCheck = result === "verified" || result === "damaged" ? result : "failed";
    }
    fileCommand = undefined;
    // A transfer, deletion or a different selection may have won the race.
    void renderEngineModelState();
  });

  download.addEventListener("click", async event => {
    if (event.detail > 1) return;
    const engine = pending.stt_engine;
    const model = speechDownloadTarget();
    const repair = download.dataset.repair === "true";
    if (download.hidden || download.disabled || savingSpeech || fileCommand || select.value !== engine
        || download.dataset.model !== model || download.dataset.engine !== engine
        || (isCanary(model) && !canUseCanary()) || (repair && !checkableSpeechModel(model))) return;
    ++modelStateGeneration;
    const request = { stale: false };
    fileCommand = request;
    setSpeechActions("busy");
    downloadFailure = null;
    try {
      await invoke(model === engine ? "start_model_download" : "start_effective_model_download", { model });
    } catch (e) {
      if (!request.stale) downloadFailure = { engine: model, message: repair ? "Repair failed. Try again." : uiError(e) };
    } finally { fileCommand = undefined; }
    void renderEngineModelState();
  });
  const panel = document.getElementById("panel-settings")!;
  document.addEventListener("visibilitychange", () => { if (panel.isConnected) resumeModelProgress(); });
  for (const name of ["model-download-done", "model-download-error", "model-progress", "model-status"]) {
    void listen<{ model?: string; message?: string; pct?: number }>(name, event => {
      const model = event?.payload?.model;
      // Only a native status snapshot can begin or finish a transfer.
      // Tagged intermediate progress needs no repeat filesystem checks.
      if (name === "model-progress" && model) {
        if (model !== speechDownloadTarget() && model !== "local_llm") return;
        if (document.hidden || panel.hidden) { skippedProgress = true; return; }
        const pct = event.payload.pct;
        if (pct !== undefined && Number.isInteger(pct) && pct >= 0 && pct < 100) {
          if (model === downloadingEngine && select.value === pending.stt_engine && download.dataset.model === model) {
            const text = speechDownloadText(pct);
            if (speechHint.textContent !== text) speechHint.textContent = text;
            return;
          }
          if (model === "local_llm" && polishDownloading && localPolishSelected() && !polishStarting) {
            const text = polishDownloadText(pct);
            if (polishStatus.textContent !== text) polishStatus.textContent = text;
            return;
          }
        }
      }
      // Older backends sent untagged events. Always query those.
      // model-status describes the selection itself, including external changes.
      if (name === "model-status" || !model || model === speechDownloadTarget()) {
        if (model && name === "model-download-done") fileCheck = undefined;
        if (model && name === "model-download-error") {
          downloadFailure = { engine: model, message: event.payload.message || "Download failed." };
        }
        void renderEngineModelState();
      }
      if (!model || model === "local_llm") void renderPolishModelState();
    }).catch(() => {
      modelEventsUnavailable = true;
      flash("Live model updates unavailable. Reopen Settings to check progress.", true);
    });
  }

  cancel.addEventListener("click", () => {
    choosingCanarySource = undefined;
    renderCanaryControls();
    renderSttEngine();
    select.focus();
  });
  language.addEventListener("change", () => {
    const source = speechLanguage(language.value);
    const engine = choosingCanarySource?.engine ?? pending.stt_engine;
    if (language.disabled || !source || !isCanary(engine)) {
      renderCanaryControls();
      return;
    }
    if (source.code === "en") translate.checked = false;
    saveSpeech(s => {
      if (!canUseCanary()) throw new Error("Canary requires Pro.");
      selectSpeechEngine(s, engine, source.code);
    });
  });
  translate.addEventListener("change", () => {
    const value = translate.checked;
    if (translate.disabled || (value && !canTranslate(pending))) { renderCanaryControls(); return; }
    saveSpeech(s => {
      if (canUseCanary()) selectSpeechEngine(s, s.stt_engine);
      else if (value) throw new Error("Canary requires Pro.");
      s.translate_to_english = value;
    });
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
  if (isWindows()) {
    document.getElementById("history-encrypted-hint")!.textContent =
      "Encrypts saved history with a key in Windows Credential Manager; a change applies after you restart Keebye.";
  }
  encrypted.addEventListener("change", () => {
    const value = encrypted.checked;
    void apply((s) => (s.history_encrypted = value));
  });

  const open = document.getElementById("open-history") as HTMLButtonElement;
  open.addEventListener("click", () => {
    // The global `open-history` listener (lib.rs) creates/focuses the window.
    void emit("open-history");
  });

  void historyProblem().then(problem => {
    const shown = document.getElementById("history-problem")!;
    shown.textContent = problem;
    shown.hidden = !problem;
  });
}

// --- Behavior -------------------------------------------------------------

function renderBehavior(): void {
  (document.getElementById("insert-mode") as HTMLSelectElement).value =
    pending.insert_mode;
  (document.getElementById("restore-clipboard") as HTMLInputElement).checked =
    pending.restore_clipboard;
  const terminalMode = document.getElementById("terminal-mode") as HTMLInputElement | null;
  if (terminalMode) terminalMode.checked = pending.terminal_mode;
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

  if (isWindows()) {
    // Keebye can tell what runs in a terminal there only when it opened it.
    document.getElementById("terminal-mode-hint")!.textContent =
      "In a terminal you open in Keebye, turns what you say into commands and never presses Enter.";
    document.getElementById("voice-commands-hint")!.textContent =
      "In a terminal you open in Keebye, say only “send” to press Enter, which runs the command at a shell prompt, or “approve”, “deny” or “stop” to press the matching key in Claude Code or Codex.";
  }
  const terminalMode = document.getElementById(
    "terminal-mode",
  ) as HTMLInputElement | null;
  terminalMode?.addEventListener("change", () => {
    const value = terminalMode.checked;
    void apply((s) => (s.terminal_mode = value));
  });

  // Launch-at-login is the autostart plugin, not a `Settings` field, so it does
  // not go through `apply`. It has always rolled its own control back on
  // failure — that pattern is now the rule rather than the exception.
  const autostart = document.getElementById("autostart") as HTMLInputElement;
  if (isWindows()) {
    document.getElementById("autostart-hint")!.textContent =
      "Starts Keebye in the notification area when you log in.";
  }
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

// --- Desktop drafts and coding tools ----------------------------------------

function renderFactory(): void {
  factory.render(pending);
}

const noticesHint = document.getElementById("notices-level-hint")!;
const noticesText = noticesHint.textContent;
const livePreviewHint = document.getElementById("live-preview-hint")!;
const livePreviewText = livePreviewHint.textContent;
/** Only Parakeet gives words before the end. The saved choice waits until it dictates again. */
function renderLivePreview(): void {
  const works = speechDownloadTarget().startsWith("parakeet");
  const input = document.getElementById("live-preview") as HTMLInputElement;
  input.disabled = !works;
  input.checked = works && pending.live_preview;
  write(livePreviewHint, works ? livePreviewText : "Your speech engine shows its words when you finish, so this works only with Parakeet.");
}

const SWITCHES = [
  ["agents-can-ask", "agents_can_ask"],
  ["live-preview", "live_preview"],
] as const;

/** Switches for fields older settings files may lack, with their defaults, and
    those that Windows has no row for. */
const OPTIONAL_SWITCHES = [
  ["recognition-hints", "recognition_hints", true],
  ["mic-idle-release", "mic_idle_release", true],
  ["task-review-default", "task_review_by_default", false],
  ["task-voice-alerts", "task_voice_alerts", true],
  ["notice-figures", "notice_figures", true],
  ["notice-question", "notice_question", false],
  ["notice-sound", "notice_sound", false],
  ["voice-commands", "voice_commands", false],
] as const;

function renderControls(): void {
  for (const [id, field] of SWITCHES) {
    (document.getElementById(id) as HTMLInputElement).checked = pending[field];
  }
  renderLivePreview();
  (document.getElementById("task-autonomy-cap") as HTMLSelectElement).value =
    pending.task_autonomy_cap;
  (document.getElementById("dictation-mode") as HTMLSelectElement).value =
    pending.dictation_mode;
  (document.getElementById("notices-level") as HTMLSelectElement).value =
    pending.notices ?? "everything";
  const quiet = pending.notices === "off";
  for (const [id, field, fallback] of OPTIONAL_SWITCHES) {
    const input = document.getElementById(id) as HTMLInputElement | null;
    if (!input) continue;
    // The figures, the question and the tone are parts of a card. Without cards their choice only waits.
    input.disabled = quiet && id.startsWith("notice-");
    input.checked = !input.disabled && (pending[field] ?? fallback);
  }
  write(noticesHint, noticesText + (quiet ? " The three choices below come back when you turn notices on." : ""));
  renderTaskAgent();
}

// --- Where tasks run ----------------------------------------------------------

interface AgentsStatus { claude: boolean; codex: boolean; chosen: string; using: string | null }
/** Null until `tasks_agents` answers, and for good on a backend without it. */
let agents: AgentsStatus | null = null;
let agentsGeneration = 0;


function renderTaskAgent(): void {
  const choice = pending.task_agent ?? "auto";
  const select = document.getElementById("task-agent") as HTMLSelectElement;
  for (const option of select.options) {
    const installed = option.value === "auto" || !agents || agents[option.value as "claude" | "codex"] !== false;
    option.disabled = !installed;
    const name = option.value === "auto" ? "Automatic" : AGENT_NAMES[option.value];
    option.textContent = installed ? name : name + " (not found)";
  }
  select.value = choice;
  const hint = document.getElementById("task-agent-hint")!;
  const using = agentName(agents?.using);
  document.getElementById("factory-detect")!.textContent = agents && (agents.claude || agents.codex)
    ? "Available agents · " + [agents.claude && "Claude Code", agents.codex && "Codex"].filter(Boolean).join(" and ")
    : "Desktop drafts work without a coding agent.";
  hint.textContent = agents && !agents.claude && !agents.codex
    ? "Keebye cannot find Claude Code or Codex. Install one of them to run a coding task on this computer."
    : agents && choice !== "auto" && !agents[choice]
      ? AGENT_NAMES[choice] + " is unavailable. Choose an installed agent to continue."
    : choice === "auto"
      ? using ? `Automatic uses ${using} unless you start with an agent’s name.` : "Start the prompt with an agent’s name, or let Keebye choose an installed agent."
      : `Keebye uses ${AGENT_NAMES[choice]} unless you explicitly request the other agent.`;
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
  const notices = document.getElementById("notices-level") as HTMLSelectElement;
  notices.addEventListener("change", () => {
    const value = notices.value as Settings["notices"];
    void apply((s) => (s.notices = value));
  });
  for (const [id, field] of OPTIONAL_SWITCHES) {
    const input = document.getElementById(id) as HTMLInputElement | null;
    input?.addEventListener("change", () => {
      const value = input.checked;
      void apply((s) => (s[field] = value));
    });
  }
  const agent = document.getElementById("task-agent") as HTMLSelectElement;
  agent.addEventListener("change", () => {
    const value = agent.value as NonNullable<Settings["task_agent"]>;
    if (!value || agent.selectedOptions[0]?.disabled) { renderTaskAgent(); return; }
    void apply(s => { s.task_agent = value; }).then(() => void refreshTaskAgents());
  });
  // Installing or removing an agent happens outside Keebye.
  window.addEventListener("focus", () => void refreshTaskAgents());
  void refreshTaskAgents();
}

// --- Languages and setup ---------------------------------------------------

/** Unchosen languages shown before "More languages" opens the full list. */
const LANGUAGE_PREVIEW = 6;
let languagesExpanded = false;

const chosenLanguages = (s = pending): string[] =>
  (s.languages?.length ? s.languages : ["en"]).map(code => speechLanguage(code)?.code ?? code);

function renderLanguages(): void {
  const root = document.getElementById("language-chips");
  if (!root) return;
  const chosen = new Set(chosenLanguages());
  const known = Array.from(chosen).flatMap(code => LANGUAGES.filter(lang => lang.code === code));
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
    chip.dataset.hover = `${lang.native}. ` + (!chosen.has(lang.code) ? "Click to add it." : chosen.size > 1 ? "Click to remove it." : "Keebye needs at least one language.");
    return chip;
  });
  if (!languagesExpanded && others.length > LANGUAGE_PREVIEW) {
    const more = document.createElement("button");
    more.type = "button";
    more.className = "lang-more";
    more.dataset.more = "true";
    more.dataset.hover = "Shows every language you can choose";
    more.textContent = `${others.length - LANGUAGE_PREVIEW} more`;
    chips.push(more);
  }
  // A save can finish after the user has tabbed to another language or
  // left the group. Restore only the control that this render replaces.
  const active = root.querySelector<HTMLButtonElement>("button:focus");
  root.replaceChildren(...chips);
  if (active) {
    const next = chips.find(chip => chip.dataset.lang === active.dataset.lang)
      ?? chips.find(chip => chip.dataset.more) ?? chips[0];
    next?.focus();
  }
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
      const current = chosenLanguages(s);
      const next = on ? [...current.filter(c => c !== code), code] : current.filter(c => c !== code);
      // Keebye needs at least one language; the last one stays.
      if (next.length === 0) return;
      // The first choice also selects the practice language. Keep that
      // preference when another language is added or removed.
      s.languages = [...new Set(next)];
    });
  });
}

interface SystemProfile { chip: string; memory_gb: number; recommended?: { label?: string } }
let suggestionKey: string | undefined;
let suggestionRequest = 0;
let speechAdvice = { device: "", label: "" };
function showSpeechAdvice(): void {
  const node = document.getElementById("system-profile");
  if (!node) return;
  // These recommendations compare dictation models. Switching to one during
  // a translation would turn off the user's English output.
  const suggest = pending.stt_engine?.startsWith("parakeet_") && !choosingCanarySource;
  const { device, label } = speechAdvice;
  const text = [device, suggest && label && `Suggested model: ${label}`].filter(Boolean).join(". ");
  if (node.textContent !== text) node.textContent = text;
  node.hidden = !text;
}
/** Speech suggestions depend on preferences. Avoid a new hardware read for unrelated settings. */
async function renderSystemProfile(): Promise<void> {
  const node = document.getElementById("system-profile");
  if (!node || loadFailed) return;
  const key = JSON.stringify([pending.languages, pending.use_cases]);
  if (key === suggestionKey) return;
  suggestionKey = key;
  speechAdvice.label = "";
  showSpeechAdvice();
  const request = ++suggestionRequest;
  try {
    const profile = await invoke<SystemProfile>("system_profile");
    if (request !== suggestionRequest) return;
    if (!profile || typeof profile.chip !== "string" || typeof profile.memory_gb !== "number") throw new Error("unreadable");
    const { chip, memory_gb, recommended } = profile;
    const label = typeof recommended?.label === "string" ? recommended.label : "";
    const hardware = [chip !== "Unknown" && chip, memory_gb > 0 && `${memory_gb} GB`].filter(Boolean).join(", ");
    const device = isWindows() ? "PC" : "Mac";
    speechAdvice = { device: hardware && `This ${device}: ${hardware}`, label };
    showSpeechAdvice();
  } catch {
    if (request === suggestionRequest) {
      speechAdvice = { device: "", label: "" };
      showSpeechAdvice();
      suggestionKey = undefined;
    }
  }
}

function wireSetup(): void {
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
      dropHint();
      if (id === "tab-factory") factory.viewOpened();
      if (id === "tab-dictionary") refreshDictionary();
      if (id === "tab-settings") { refreshPermissions?.(); resumeModelProgress(); }
      if (id === "tab-account") account.opened();
      if (id === "tab-invite") invite.opened();
    })],
    ["updates", wireUpdates],
    ["voice", wireVoice],
    ["permissions", wirePermissions],
    ["dictation check", () => wireDictationCheck(() => pending)],
    ["voice answer review", () => { syncReplyAccount = wireTranslatedReply(message => flash(message, true)); }],
    ["account", wireAccount],
    ["hotkey", wireHotkey],
    ["custom hotkey", () => wireCustomHotkey(apply, showShortcutStatus)],
    ["dictionary", wireDictionary],
    ["voice snippets", snippets.wire],
    ["per-app", wirePerApp],
    ["speech engine", wireSttEngine],
    ["history", wireHistory],
    ["behavior", wireBehavior],
    ["Factory", factory.wire],
    ["controls", wireControls],
    ["integrations", integrations.wire],
    ["languages", wireLanguages],
    ["setup", wireSetup],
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
wireHover();
wireThemeChange();
