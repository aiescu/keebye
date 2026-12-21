import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { copyText, confirmCopied } from "./copy";
import { factoryKeys, factoryShortcut, formatHotkey, isWindows } from "./custom-hotkey";
import { conflictingKeys, desktopNote, destinations, isDestination, quickPair, type Destination } from "./factory-route";
import type { Settings } from "./settings-types";

type Apply = (mutate: (s: Settings) => void) => Promise<boolean>;
interface Draft {
  id: string;
  destination: Destination;
  text: string;
  reason: string;
}
const el = <T extends HTMLElement = HTMLElement>(id: string) => document.getElementById(id) as T;
const button = (label: string, style = "quiet") => {
  const b = document.createElement("button");
  b.type = "button";
  b.className = style;
  b.textContent = label;
  return b;
};
const input = (id: string) => el<HTMLInputElement>(id);
const switches = ["draft-enabled", "factory-target"];
const radios = () => document.querySelectorAll<HTMLInputElement>('#draft-modes input[type="radio"]');
const valid = (draft: Draft) => draft && typeof draft.id === "string" && isDestination(draft.destination)
  && typeof draft.text === "string" && typeof draft.reason === "string";

/** An explicit desktop handoff always rechecks the persisted target natively.
 * No global Enter key or transcript-bearing event is needed. */
export function createFactory(apply: Apply) {
  let current: Settings | undefined;
  let owner: string | null = null;
  let generation = 0;
  let polling: ReturnType<typeof setTimeout> | null = null;
  let sending = false;
  let saving = false;
  let drafts: Draft[] = [];
  const edits = new Map<string, string>();
  const messages = new Map<string, string>();
  const prompt = () => el<HTMLTextAreaElement>("desktop-prompt");
  const mode = () => current?.factory_destination;

  function setAccount(account: string | null): void {
    if (owner === account) return;
    generation++;
    owner = account;
    typed.clear();
    edits.clear();
    messages.clear();
    drafts = [];
    if (polling !== null) clearTimeout(polling);
    polling = null;
    prompt().value = "";
    el("desktop-status").textContent = "";
    renderDrafts();
    refreshControls();
    if (owner) void recover(true);
  }

  function refreshControls(): void {
    const hasText = !!prompt().value.trim();
    const destination = mode();
    el<HTMLButtonElement>("desktop-paste").disabled =
      !owner || !hasText || !current?.factory_target || sending || saving
      || !isDestination(destination) || destination === "tasks";
    el<HTMLButtonElement>("desktop-copy").disabled = !hasText;
    el("draft-desktop").dataset.sending = String(sending);
    for (const radio of radios()) radio.disabled = sending || saving || !isDestination(destination);
    for (const id of switches) input(id).disabled = saving || (!current?.factory_target && !isDestination(destination));
    el<HTMLButtonElement>("draft-quick").disabled = saving || sending;
    for (const b of document.querySelectorAll<HTMLButtonElement>("[data-retry-draft]")) {
      b.disabled = sending || saving || !owner || !current?.factory_target || b.dataset.retryDraft !== destination;
    }
  }

  async function paste(text: string, draft?: Draft): Promise<void> {
    const destination = mode();
    if (sending || saving || !owner || !text.trim() || !current?.factory_target ||
        !isDestination(destination) || destination === "tasks" ||
        (draft && draft.destination !== destination)) return;
    const account = owner;
    sending = true;
    const show = (message: string) => {
      if (!draft) el("desktop-status").textContent = message;
      else {
        messages.set(draft.id, message);
        const status = el("draft-msg-" + draft.id);
        if (status) status.textContent = message;
      }
    };
    refreshControls();
    show("Opening " + destinations[destination] + "…");
    try {
      const result = await invoke<string>("factory_paste", { destination, text, draftId: draft?.id ?? null });
      if (account !== owner) return;
      if (draft) {
        drafts = drafts.filter(d => d.id !== draft.id);
        edits.delete(draft.id);
        messages.delete(draft.id);
        renderDrafts();
      }
      el("desktop-status").textContent = result;
    } catch (error) {
      if (account === owner) show(typeof error === "string" ? error : "Select the message box, then try again or copy the draft.");
    } finally {
      sending = false;
      refreshControls();
    }
  }

  async function discard(id: string): Promise<void> {
    const account = owner;
    try {
      await invoke("factory_discard", { id });
      if (owner !== account) return;
      generation++;
      drafts = drafts.filter(d => d.id !== id);
      edits.delete(id);
      messages.delete(id);
      renderDrafts();
    } catch {
      const status = el("draft-msg-" + id);
      if (status) status.textContent = "Could not dismiss this draft. Try again.";
    }
  }

  function renderDrafts(): void {
    const list = el("unsent-list");
    el("draft-recovery").hidden = !drafts.length;
    const existing = new Map(Array.from(list.children, n => [n.id, n]));
    for (const draft of drafts) {
      const id = "draft-" + draft.id;
      if (existing.delete(id)) continue;
      const item = document.createElement("article");
      item.id = id;
      const title = document.createElement("label");
      title.htmlFor = "draft-text-" + draft.id;
      title.textContent = destinations[draft.destination];
      const reason = document.createElement("p");
      reason.className = "hint";
      reason.textContent = draft.reason;
      const text = document.createElement("textarea");
      text.id = title.htmlFor;
      text.rows = 3;
      text.value = edits.get(draft.id) ?? draft.text;
      text.addEventListener("input", () => edits.set(draft.id, text.value));
      const row = document.createElement("div");
      row.className = "row";
      if (draft.destination !== "tasks") {
        const retry = button("Retry " + destinations[draft.destination], "primary");
        retry.dataset.retryDraft = draft.destination;
        retry.onclick = () => void paste(text.value, draft);
        row.append(retry);
      }
      const copy = button("Copy");
      copy.onclick = async () => confirmCopied(copy, await copyText(text.value));
      const dismiss = button("Dismiss");
      dismiss.onclick = () => void discard(draft.id);
      const message = document.createElement("p");
      message.className = "hint";
      message.id = "draft-msg-" + draft.id;
      message.setAttribute("role", "status");
      message.textContent = messages.get(draft.id) ?? "";
      row.append(copy, dismiss, message);
      item.append(title, reason, text, row);
      list.append(item);
    }
    for (const node of existing.values()) node.remove();
    refreshControls();
  }

  async function recover(open: boolean): Promise<void> {
    if (!owner) return;
    const request = ++generation;
    try {
      const pending = await invoke<Draft[]>("factory_drafts");
      if (request !== generation || !Array.isArray(pending)) return;
      drafts = pending.filter(valid);
      const live = new Set(drafts.map(draft => draft.id));
      for (const map of [edits, messages]) for (const key of map.keys()) if (!live.has(key)) map.delete(key);
      renderDrafts();
      if (polling !== null) clearTimeout(polling);
      polling = null;
      if (!drafts.length) return;
      // Only a live, unclaimed draft needs expiry checks.
      polling = setTimeout(() => void recover(false), 30_000);
      if (open) {
        el("tab-factory").click();
        el("draft-recovery").scrollIntoView?.({ block: "nearest" });
      }
    } catch {
      // No transcript goes to the console if the account was revoked.
      if (request === generation && open) el("desktop-status").textContent = "Could not load unsent drafts. Reopen Factory to retry.";
    }
  }

  async function change(mutate: (s: Settings) => void, changingKeys = false): Promise<void> {
    if (saving) return;
    const before = current;
    saving = true;
    refreshControls();
    try {
      await apply(s => {
        if (!before || s.factory_destination !== before.factory_destination || s.factory_target !== before.factory_target ||
            (changingKeys && (s.hotkey !== before.hotkey || s.factory_modifier !== before.factory_modifier))) throw new Error("Shortcut changed in another window. Try again.");
        mutate(s);
      });
    } finally {
      saving = false;
      if (current) render(current);
    }
  }

  function wire(): void {
    for (const id of switches) input(id).addEventListener("change", () => {
      const on = input(id).checked;
      if (input(id).disabled || (on && !isDestination(mode()))) return;
      void change(s => { s.factory_target = on; });
    });
    for (const radio of radios()) radio.addEventListener("change", () => {
      const dest = radio.value;
      if (radio.checked && !radio.disabled && isDestination(dest)) void change(s => { s.factory_destination = dest; });
    });
    el("draft-quick").onclick = () => void change(s => { Object.assign(s, quickPair); }, true);
    prompt().oninput = () => { el("desktop-status").textContent = ""; refreshControls(); };
    el("desktop-paste").onclick = () => void paste(prompt().value);
    const copy = el<HTMLButtonElement>("desktop-copy");
    copy.onclick = async () => confirmCopied(copy, await copyText(prompt().value));
    const modifier = el<HTMLSelectElement>("factory-modifier");
    modifier.onchange = () => {
      const value = modifier.value as Settings["factory_modifier"];
      if (!modifier.disabled) void change(s => { s.factory_modifier = value; }, true);
    };
    for (const option of Array.from(modifier.options)) {
      option.textContent = factoryKeys({ hotkey: "RightCmd", factory_modifier: option.value as Settings["factory_modifier"] })[0];
    }
    void listen("factory-draft-ready", () => void recover(true)).then(() => {
      if (owner) void recover(true);
    }).catch(() => {});
  }

  function render(next: Settings): void {
    if (mode() !== next.factory_destination) {
      // Never carry an edited draft to a different recipient.
      if (isDestination(mode())) typed.set(mode()!, prompt().value);
      prompt().value = typed.get(next.factory_destination ?? "tasks") ?? "";
      el("desktop-status").textContent = "";
    }
    current = next;
    const dest = next.factory_destination;
    const known = isDestination(dest);
    const desktop = known && dest !== "tasks";
    const name = known ? destinations[dest] : "Choose a destination";
    const on = next.factory_target;
    const usable = next.hotkey !== "Custom" && !conflictingKeys(next);
    for (const id of switches) input(id).checked = on;
    el("draft-enabled-label").textContent = on ? "Factory on" : "Factory off";
    for (const r of radios()) r.checked = dest === r.value;
    el("coding-setup").hidden = desktop;
    el("factory-guide").hidden = desktop;
    el("draft-desktop").hidden = !desktop;
    el("factory-lede").textContent = !known ? "Update Keebye to select a trusted destination."
      : desktop ? "Paste a draft into " + name + ". You decide when to send it."
      : "Describe a change, check the project, then start your coding agent.";
    el("int-destination").textContent = name;
    el("desktop-paste").textContent = "Paste in " + name;
    el("desktop-note").textContent = desktop ? desktopNote(dest) : "";
    el("draft-output").textContent = on && usable ? name : "Preview";
    el("start-shortcut-label").textContent = usable ? "Hold in order" : "Choose two keys";
    const keys = el("start-shortcut");
    keys.hidden = !usable;
    keys.parentElement!.dataset.active = String(on && usable);
    const note = !known ? "Update Keebye before using this shortcut."
      : next.hotkey === "Custom" ? "A custom shortcut always dictates. Pick a single key for Factory."
      : !usable ? "Choose different keys for dictation and the Factory modifier."
      : !on ? "Turn on Factory to use this shortcut. Your regular dictation key stays the same."
      : (isWindows() && next.hotkey === "RightOption") ? "Right Alt can conflict with AltGr. Right Ctrl works on more keyboards."
      : "Hold the first key, then the second. Speak and release to " + (desktop ? "paste your draft." : "review the task.");
    const warning = next.stt_engine === "cloud" ? " Cloud dictation sends audio online." : "";
    el("start-shortcut-note").textContent = note + warning;
    const quick = el<HTMLButtonElement>("draft-quick");
    quick.hidden = next.hotkey === quickPair.hotkey && next.factory_modifier === quickPair.factory_modifier;
    quick.textContent = "Use " + factoryShortcut(quickPair);
    quick.title = "Set " + formatHotkey(quickPair) + " for dictation and " + factoryShortcut(quickPair) + " for Factory";
    quick.setAttribute("aria-label", quick.title);
    if (!quick.hidden && next.hotkey !== quickPair.hotkey) quick.textContent = "Set " + formatHotkey(quickPair) + " for speech and " + factoryShortcut(quickPair) + " for drafts";
    el<HTMLSelectElement>("factory-modifier").value = next.factory_modifier;
    el<HTMLSelectElement>("factory-modifier").disabled = !on;
    el("factory-shortcut").textContent = (usable && known ? factoryShortcut(next) + " · " + name + ". " : "") + note + warning;
    refreshControls();
  }

  const typed = new Map<Destination, string>();
  return { wire, render, setAccount, viewOpened: () => void recover(false) };
}
