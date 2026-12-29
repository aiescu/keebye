import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { CustomHotkey, Settings } from "./settings-types";
import { uiError } from "./ui-error";
import { hotkeyId, type HotkeyStatus } from "./hotkey-status";
import { isWindows } from "./platform";

export { isWindows };
const macKeys: Record<string, string> = { Fn: "Fn", LeftCmd: "Left ⌘", RightCmd: "Right ⌘", LeftOption: "Left ⌥", RightOption: "Right ⌥" };
const windowsKeys: Record<string, string> = { Fn: "Right Ctrl", LeftCmd: "Left Win", RightCmd: "Right Win", LeftOption: "Left Alt", RightOption: "Right Alt" };
export function formatCustomHotkey(key: CustomHotkey): string {
  const mac = typeof navigator !== "undefined" && /Mac/.test(navigator.userAgent);
  const code = key.code.replace(/^Key|^Digit/, "");
  return [key.ctrl && (mac ? "⌃" : "Ctrl"), key.alt && (mac ? "⌥" : isWindows() ? "Left Alt" : "Alt"), key.shift && (mac ? "⇧" : "Shift"), key.meta && (mac ? "⌘" : "Win"), code].filter(Boolean).join(" + ");
}
export function formatHotkey(settings: Pick<Settings, "hotkey" | "custom_hotkey">): string {
  const presets = isWindows() ? windowsKeys : macKeys;
  return settings.hotkey === "Custom" ? (settings.custom_hotkey ? formatCustomHotkey(settings.custom_hotkey) : "Custom shortcut") : presets[settings.hotkey] ?? settings.hotkey;
}
/** For the Fn key of a Mac, which macOS may use for something of its own. */
export const globeHint = "If Globe opens the emoji picker, try Right ⌘ or change the Globe key action in Mac Keyboard settings.";
const macModifiers: Record<Settings["factory_modifier"], string> = {
  Option: "⌥ Option", Control: "⌃ Control", Shift: "⇧ Shift", RightOption: "Right ⌥", RightShift: "Right ⇧",
};
const windowsModifiers: Record<Settings["factory_modifier"], string> = {
  Option: "Left Alt", Control: "Ctrl", Shift: "Shift", RightOption: "Right Alt", RightShift: "Right Shift",
};
/** Physical keys to hold for an assistant request, modifier first. */
export function factoryKeys(settings: Pick<Settings, "hotkey" | "custom_hotkey" | "factory_modifier">): [string, string] {
  const modifiers = isWindows() ? windowsModifiers : macModifiers;
  return [modifiers[settings.factory_modifier] ?? settings.factory_modifier, formatHotkey(settings)];
}
export function factoryShortcut(settings: Pick<Settings, "hotkey" | "custom_hotkey" | "factory_modifier">): string {
  return factoryKeys(settings).join(" + ");
}
export function chordFromEvent(event: Pick<KeyboardEvent, "code" | "ctrlKey" | "altKey" | "shiftKey" | "metaKey">): CustomHotkey | null {
  if (!/^(Key[A-Z]|Digit[0-9]|F([1-9]|1[0-2])|Space)$/.test(event.code)) return null;
  if (!event.ctrlKey && !event.altKey && !event.metaKey) return null;
  return { code: event.code, ctrl: event.ctrlKey, alt: event.altKey, shift: event.shiftKey, meta: event.metaKey };
}

let installed: HotkeyStatus | undefined;
let checkListener: (() => void) | undefined;

/** Native installation can fail after a preference has been saved. A
 * rejected replacement can leave the previous key in use until repaired. */
export function shortcutFailure(settings: Pick<Settings, "hotkey" | "custom_hotkey">): HotkeyStatus | undefined {
  return installed && installed.requested === hotkeyId(settings) && installed.armed !== installed.requested
    ? installed : undefined;
}

export function physicalKey(id: string | null): string {
  return !id ? "—" : id.startsWith("Custom:") ? "Custom shortcut" : formatHotkey({ hotkey: id as Settings["hotkey"] });
}

let saved: Settings | null = null;
let savedIdentity = "";
let candidate: CustomHotkey | null = null;
let capturing = false;
let starting = false;
let rightAlt = false;
let saving = false;
let releases = 0;
let busy = false;
let generation = 0;
let timer: ReturnType<typeof setTimeout> | undefined;
const get = (id: string) => document.getElementById(id);
const status = (text: string) => { const element = get("custom-hotkey-status"); if (element) element.textContent = text; };
function controls(): void {
  const record = get("custom-hotkey-record") as HTMLButtonElement | null;
  if (!record) return;
  record.textContent = capturing ? "Press your shortcut…" : "Record shortcut";
  record.disabled = busy || releases > 0;
  (get("custom-hotkey-save") as HTMLButtonElement).disabled = busy || capturing || !candidate;
  get("custom-hotkey-cancel")!.hidden = !capturing && !starting && !candidate;
  (get("custom-hotkey-cancel") as HTMLButtonElement).disabled = saving;
  get("custom-hotkey-value")!.textContent = candidate ? formatCustomHotkey(candidate) : saved?.custom_hotkey ? formatCustomHotkey(saved.custom_hotkey) : "No custom shortcut";
}
export function renderCustomHotkey(settings: Settings): void {
  const identity = JSON.stringify([settings.hotkey, settings.custom_hotkey]);
  if (identity !== savedIdentity && !capturing && !candidate && !busy) status("");
  const changed = savedIdentity && savedIdentity !== identity;
  savedIdentity = identity;
  saved = settings;
  if (changed && !saving) checkListener?.();
  controls();
}

export function wireCustomHotkey(
  apply: (mutate: (settings: Settings) => void) => Promise<boolean>,
  onStatus?: (state: HotkeyStatus, fromEvent: boolean) => void,
): void {
  const root = get("custom-hotkey-controls");
  if (!root) return;
  root.innerHTML = `<div class="custom-shortcut"><h3>Custom shortcut</h3><p id="custom-hotkey-value"></p><div class="row"><button type="button" id="custom-hotkey-record" data-hover="Then press the key or keys you want to dictate with">Record shortcut</button><button type="button" id="custom-hotkey-save" disabled data-hover="Dictates with the keys you recorded">Use shortcut</button><button type="button" id="custom-hotkey-cancel" hidden>Cancel</button></div><p class="hint">Combine ${isWindows() ? "Control or left Alt" : "Control, Option/Alt or Command"} with a letter, number, function key or Space.</p><p id="custom-hotkey-status" class="hint" role="status"></p></div>`;
  let lease: number | undefined;
  const release = async () => {
    if (lease === undefined) return;
    const id = lease;
    lease = undefined;
    const request = generation;
    ++releases;
    capturing = false; rightAlt = false;
    clearTimeout(timer);
    controls();
    try { await invoke("set_hotkey_capture", { active: false, lease: id }); }
    catch { if (request === generation) status("Shortcut recording ended. Dictation will resume shortly."); }
    finally { --releases; controls(); }
  };
  const cancel = () => {
    if (saving) return;
    ++generation; candidate = null; rightAlt = false;
    clearTimeout(timer);
    if (capturing) void release();
    status(""); controls();
  };
  const record = get("custom-hotkey-record") as HTMLButtonElement;
  record.addEventListener("click", async () => {
    if (busy || capturing || releases > 0) return;
    const request = ++generation;
    candidate = null; rightAlt = false; busy = true; starting = true; controls();
    // Include a delayed native reply in the local deadline. The native lease
    // lasts 30 seconds from acquisition and will be released on focus loss.
    timer = setTimeout(() => { cancel(); status("Recording timed out. Try again."); }, 25000);
    try {
      const id = await invoke<number>("set_hotkey_capture", { active: true });
      if (!Number.isSafeInteger(id) || id <= 0) throw new Error("Could not pause dictation. Try again.");
      lease = id;
      if (request !== generation || root.closest("[hidden]")) { await release(); return; }
      capturing = true; status("Press a combination. Escape cancels.");
    } catch (error) { clearTimeout(timer); if (request === generation) status(uiError(error)); }
    finally { starting = false; busy = false; controls(); if (capturing) record.focus(); }
  });
  record.addEventListener("keydown", async event => {
    if (!capturing) return;
    event.preventDefault(); event.stopPropagation();
    if (event.code === "Escape" || event.code === "Tab") { cancel(); return; }
    if (isWindows() && (event.code === "AltRight" || rightAlt || event.getModifierState("AltGraph"))) {
      if (event.code === "AltRight") rightAlt = true;
      status("Use left Alt; right Alt is reserved for typing.");
      return;
    }
    if (event.repeat || busy) return;
    const key = chordFromEvent(event);
    if (!key) { status("Add a modifier and a letter, number, function key or Space."); return; }
    const request = generation;
    busy = true;
    try {
      await invoke("validate_custom_hotkey", { hotkey: key });
      if (request !== generation) return;
      candidate = key;
      await release();
      if (request === generation) status("Ready to save. This replaces your active shortcut.");
    } catch (error) { if (request === generation) status(uiError(error)); }
    finally { busy = false; controls(); }
  });
  record.addEventListener("keyup", event => { if (event.code === "AltRight") rightAlt = false; });
  record.addEventListener("blur", () => { if (capturing) cancel(); });
  get("custom-hotkey-cancel")!.addEventListener("click", cancel);
  get("custom-hotkey-save")!.addEventListener("click", async () => {
    if (!candidate || capturing || busy) return;
    const key = { ...candidate };
    busy = true; saving = true; controls();
    try {
      let unchanged = false;
      const ok = await apply(settings => {
        const before = JSON.stringify(settings);
        settings.hotkey = "Custom"; settings.custom_hotkey = key;
        unchanged = JSON.stringify(settings) === before;
      });
      if (ok || unchanged) { candidate = null; status("Shortcut saved."); }
      else status("Could not save. Your shortcut is kept; try again.");
    } catch (error) { status(`Could not save: ${uiError(error)}. Your shortcut is kept; try again.`); }
    finally { saving = false; busy = false; controls(); void refreshArmed(); }
  });
  window.addEventListener("blur", () => { if (capturing || starting) cancel(); });
  window.addEventListener("pagehide", () => { if (capturing || starting) cancel(); });
  const panel = root.closest('[role="tabpanel"]');
  if (panel) new MutationObserver(() => {
    if (panel.hasAttribute("hidden") && (capturing || starting)) cancel();
  }).observe(panel, { attributes: true, attributeFilter: ["hidden"] });
  let armedGeneration = 0;
  const showArmed = (state: HotkeyStatus, fromEvent: boolean) => {
    if (!saved || !state?.requested || state.requested !== hotkeyId(saved)) return;
    const wasInactive = shortcutFailure(saved) !== undefined;
    installed = state;
    if (wasInactive || state.requested !== state.armed) onStatus?.(state, fromEvent);
    if (capturing || starting || busy || candidate || saved.hotkey !== "Custom" || !saved.custom_hotkey) return;
    status(state.requested === state.armed ? "Shortcut active." : isWindows()
      ? "Saved shortcut is not active. Choose another shortcut or restart Keebye."
      : "Saved shortcut is not active. Check Accessibility access and try again.");
  };
  const refreshArmed = async () => {
    const request = ++armedGeneration;
    try {
      const state = await invoke<HotkeyStatus>("hotkey_status");
      if (request === armedGeneration) showArmed(state, false);
    } catch { /* A save or capture error remains visible; events can recover status. */ }
  };
  checkListener = () => { void refreshArmed(); };
  window.addEventListener("focus", checkListener);
  void listen<HotkeyStatus>("hotkey-armed", event => {
    if (!saved || event.payload?.requested !== hotkeyId(saved)) return;
    ++armedGeneration; showArmed(event.payload, true);
  }).catch(() => {}).then(() => void refreshArmed());
  controls();
}
