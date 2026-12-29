import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { preventHeldActivation, write } from "./activation";
import { copyText, confirmCopied } from "./copy";
import { factoryKeys, factoryShortcut, formatHotkey, isWindows, shortcutFailure } from "./custom-hotkey";
import { altGrHint, conflictingKeys, customHint, desktopNote, destinations, draftGesture, isDestination, quickPair, reservedForAltGr, shortcutOrder, type Destination } from "./factory-route";
import type { Settings } from "./settings-types";

type Apply = (mutate: (s: Settings) => void) => Promise<boolean>;
interface Draft {
  id: string;
  destination: Destination;
  text: string;
  reason: string;
  expires_in_ms?: number;
}
const el = <T extends HTMLElement = HTMLElement>(id: string) => document.getElementById(id) as T;
const button = (label: string, style = "quiet") => {
  const b = document.createElement("button");
  b.type = "button";
  b.className = style;
  b.textContent = label;
  return b;
};
const make = (tag: string, text: string, style = "") => {
  const node = document.createElement(tag);
  node.className = style;
  node.textContent = text;
  return node;
};
const input = (id: string) => el<HTMLInputElement>(id);
const radios = () => document.querySelectorAll<HTMLInputElement>('#draft-modes input[type="radio"]');
const valid = (draft: Draft) => draft && typeof draft.id === "string" && isDestination(draft.destination)
  && typeof draft.text === "string" && typeof draft.reason === "string";

/** An explicit desktop handoff always rechecks the persisted target natively.
 * No global Enter key or transcript-bearing event is needed. */
export function createFactory(apply: Apply) {
  let current: Settings | undefined;
  let offNote: HTMLElement | null = null;
  let owner: string | null = null;
  /** Whether this account can start tasks. Then the shortcut can give them to the Factory instead. */
  let coding = false;
  let generation = 0;
  let deadline: ReturnType<typeof setTimeout> | null = null;
  let lifetime = 0;
  let sending = false;
  let saving = false;
  let drafts: Array<Draft & { expiresAt: number }> = [];
  const prompt = () => el<HTMLTextAreaElement>("desktop-prompt");
  const mode = () => current?.factory_destination;
  /** The shortcut makes drafts. It can also be on for tasks, which the Factory takes. */
  const drafting = (s = current): boolean => !!s?.factory_target && s.factory_destination !== "tasks";

  function setAccount(account: string | null, canCode: boolean): void {
    if (coding !== canCode) {
      coding = canCode;
      if (current) render(current);
    }
    if (owner === account) return;
    owner = account;
    clearDrafts();
    if (owner && current?.factory_target) void recover(true);
  }

  function clearDrafts(): void {
    dismissOffNote();
    generation++;
    lifetime++;
    sending = false;
    typed.clear();
    drafts = [];
    prompt().value = "";
    el("desktop-status").textContent = "";
    renderDrafts();
  }

  // The backend owns the lifetime. Expire the visible copy too, without
  // polling or repeatedly transferring transcripts over IPC.
  function scheduleExpiry(): void {
    if (deadline !== null) clearTimeout(deadline);
    deadline = null;
    if (!drafts.length) return;
    const next = Math.min(...drafts.map(d => d.expiresAt));
    deadline = setTimeout(() => {
      const giveBack = holdFocus(true);
      drafts = drafts.filter(d => d.expiresAt > Date.now());
      renderDrafts();
      giveBack();
    }, Math.max(0, next - Date.now()));
  }

  function refreshControls(): void {
    const hasText = !!prompt().value.trim();
    const destination = mode();
    el<HTMLButtonElement>("desktop-paste").disabled =
      !owner || !hasText || !current?.factory_target || sending || saving
      || !isDestination(destination) || destination === "tasks";
    el<HTMLButtonElement>("desktop-copy").disabled = !hasText;
    el("draft-desktop").dataset.sending = String(sending);
    prompt().readOnly = sending;
    for (const field of document.querySelectorAll<HTMLTextAreaElement>("#unsent-list textarea")) {
      field.readOnly = sending;
    }
    for (const dismiss of document.querySelectorAll<HTMLButtonElement>("#unsent-list [data-dismiss]")) dismiss.disabled = sending;
    for (const radio of radios()) radio.disabled = sending || saving || !isDestination(destination);
    input("draft-enabled").disabled = saving || (!current?.factory_target && !isDestination(destination));
    el<HTMLButtonElement>("draft-quick").disabled = saving || sending;
    for (const b of document.querySelectorAll<HTMLButtonElement>("[data-retry-draft]")) {
      const elsewhere = b.dataset.retryDraft !== destination;
      b.disabled = sending || saving || !owner || !current?.factory_target || elsewhere;
      b.parentElement!.querySelector<HTMLElement>("[data-choose]")!.hidden = !elsewhere;
    }
  }

  // Saving and sending switch controls off, and a finished draft goes away. Each of these drops the keyboard focus.
  // Call the result when the work is done: it goes back to the same control, to the same one of a neighbouring
  // draft or to the destination, unless the person went on meanwhile. A draft that expires leaves by itself, so
  // Enter meant for it must not act on another draft: then only the destination takes the focus.
  function holdFocus(expiring = false): () => void {
    const held = document.activeElement as HTMLElement;
    if (!held.matches(":focus-visible")) return () => {};
    const draft = expiring ? null : held.closest("#unsent-list article");
    const beside = draft?.nextElementSibling ?? draft?.previousElementSibling;
    const same = held.hasAttribute("data-dismiss") ? "[data-dismiss]" : "[data-retry-draft]";
    return () => {
      if (document.activeElement !== held && document.activeElement !== document.body) return;
      const choice = drafting() ? document.querySelector<HTMLElement>("#draft-modes input:checked") : el("draft-enabled");
      [held, beside?.querySelector<HTMLElement>(same), choice].some(next => {
        if (!next || next.closest("[hidden]")) return false;
        next.focus({ preventScroll: next === held });
        return document.activeElement === next;
      });
    };
  }

  async function paste(text: string, draft?: Draft): Promise<void> {
    const destination = mode();
    if (sending || saving || !owner || !text.trim() || !current?.factory_target ||
        !isDestination(destination) || destination === "tasks" ||
        (draft && draft.destination !== destination)) return;
    const epoch = lifetime;
    const giveBack = holdFocus();
    sending = true;
    const show = (message: string) => {
      if (!draft) el("desktop-status").textContent = message;
      else {
        const status = el("draft-msg-" + draft.id);
        if (status) status.textContent = message;
      }
    };
    refreshControls();
    show("Opening " + destinations[destination] + "…");
    try {
      const result = await invoke<string>("factory_paste", { destination, text, draftId: draft?.id ?? null });
      if (epoch !== lifetime) return;
      if (draft) {
        generation++;
        drafts = drafts.filter(d => d.id !== draft.id);
        renderDrafts();
      }
      if (mode() === destination) el("desktop-status").textContent = result;
    } catch (error) {
      if (epoch === lifetime && mode() === destination) show(typeof error === "string" ? error : "Select the message box, then try again or copy the draft.");
    } finally {
      if (epoch === lifetime) { sending = false; refreshControls(); giveBack(); }
    }
  }

  async function discard(id: string): Promise<void> {
    const epoch = lifetime;
    const giveBack = holdFocus();
    try {
      await invoke("factory_discard", { id });
      if (epoch !== lifetime) return;
      generation++;
      drafts = drafts.filter(d => d.id !== id);
      renderDrafts();
      giveBack();
    } catch {
      const status = el("draft-msg-" + id);
      if (status) status.textContent = "Could not dismiss this draft. Try again.";
    }
  }

  function renderDrafts(): void {
    scheduleExpiry();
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
      text.dir = "auto";
      // Existing elements keep their own edits and caret across refreshes.
      text.value = draft.text;
      const row = document.createElement("div");
      row.className = "row";
      const choose = document.createElement("p");
      choose.className = "hint";
      choose.dataset.choose = "";
      choose.hidden = true;
      if (draft.destination !== "tasks") {
        const retry = button("Retry " + destinations[draft.destination], "primary");
        retry.dataset.retryDraft = draft.destination;
        retry.dataset.hover = `Tries to paste this draft into ${destinations[draft.destination]} again`;
        retry.onclick = () => void paste(text.value, draft);
        retry.onkeydown = preventHeldActivation;
        choose.textContent = `Choose ${destinations[draft.destination]} above to retry.`;
        row.append(retry);
      }
      const copy = button("Copy");
      copy.onclick = async () => confirmCopied(copy, await copyText(text.value));
      const dismiss = button("Dismiss");
      dismiss.dataset.dismiss = "";
      dismiss.dataset.hover = "Deletes this draft now instead of after 15 minutes";
      // A double-click must not also dismiss the draft that moves up.
      dismiss.onclick = event => { if (event.detail < 2) void discard(draft.id); };
      dismiss.onkeydown = preventHeldActivation;
      const message = document.createElement("p");
      message.className = "hint";
      message.id = "draft-msg-" + draft.id;
      message.setAttribute("role", "status");
      row.append(copy, dismiss, choose, message);
      item.append(title, reason, text, row);
      list.append(item);
    }
    for (const node of existing.values()) node.remove();
    refreshControls();
  }

  async function recover(open: boolean): Promise<void> {
    if (!owner || !current?.factory_target) return;
    const request = ++generation;
    const requestedAt = Date.now();
    try {
      const pending = await invoke<Draft[]>("factory_drafts");
      if (request !== generation || !Array.isArray(pending)) return;
      const max = 15 * 60_000;
      drafts = pending.filter(valid).map(draft => ({
        ...draft, expiresAt: requestedAt + Math.min(max, draft.expires_in_ms ?? max),
      })).filter(d => d.expiresAt > Date.now());
      renderDrafts();
      if (!drafts.length) return;
      if (open) {
        el("tab-factory").click();
        el("draft-recovery").scrollIntoView?.({ block: "nearest" });
      }
    } catch {
      // No transcript goes to the console if the account was revoked.
      if (request === generation && open) el("desktop-status").textContent = "Could not load unsent drafts. Reopen Drafts to retry.";
    }
  }

  async function change(mutate: (s: Settings) => void, changingKeys = false): Promise<void> {
    if (saving) return;
    const before = current;
    const giveBack = holdFocus();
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
      giveBack();
    }
  }

  function dismissOffNote(): void {
    offNote?.remove();
    offNote = null;
  }

  // What `typed` has for the chosen app is older than the field.
  const unsent = (): boolean => !!drafts.length || sending || !!prompt().value.trim()
    || [...typed].some(([to, text]) => to !== mode() && text.trim());

  // Turning off the shortcut drops the drafts it made. Tasks and terminals go on.
  function confirmOff(toggle: HTMLInputElement): void {
    toggle.checked = true;
    dismissOffNote();
    const note = document.createElement("section");
    offNote = note;
    note.id = "factory-off-note";
    note.setAttribute("role", "group");
    note.setAttribute("aria-labelledby", "factory-off-explain");
    const explain = document.createElement("p");
    explain.id = "factory-off-explain";
    explain.textContent = "Turning off this shortcut clears your unsent drafts.";
    const keep = button("Keep on");
    keep.id = "factory-off-keep";
    const stop = button("Turn it off");
    stop.id = "factory-off-confirm";
    const close = () => {
      if (offNote !== note) return false;
      dismissOffNote();
      toggle.focus({ preventScroll: true });
      return true;
    };
    keep.onclick = close;
    note.onkeydown = event => {
      if (event.key === "Escape") { event.preventDefault(); close(); }
    };
    stop.onclick = () => { if (close()) void change(s => { s.factory_target = false; }); };
    note.append(explain, keep, stop);
    toggle.closest(".factory-head")!.after(note);
    keep.focus();
  }

  function wire(): void {
    const toggle = input("draft-enabled");
    toggle.addEventListener("change", () => {
      const on = toggle.checked;
      if (toggle.disabled || (on && !isDestination(mode()))) return;
      if (!on && unsent()) {
        confirmOff(toggle);
        return;
      }
      dismissOffNote();
      void change(s => {
        s.factory_target = on;
        // Tasks stand in every new settings file. A draft needs an app.
        if (on && s.factory_destination === "tasks") s.factory_destination = "chatgpt";
      });
    });
    const speak = input("task-speak");
    speak.addEventListener("change", () => {
      const on = speak.checked;
      void change(s => {
        s.factory_target = on;
        if (on) s.factory_destination = "tasks";
      });
    });
    for (const radio of radios()) radio.addEventListener("change", () => {
      const dest = radio.value;
      if (radio.checked && !radio.disabled && isDestination(dest)) void change(s => { s.factory_destination = dest; });
    });
    el("draft-quick").onclick = () => void change(s => { Object.assign(s, quickPair); }, true);
    prompt().oninput = () => { el("desktop-status").textContent = ""; refreshControls(); };
    el("desktop-paste").onclick = () => void paste(prompt().value);
    el("desktop-paste").onkeydown = preventHeldActivation;
    const copy = el<HTMLButtonElement>("desktop-copy");
    copy.onclick = async () => confirmCopied(copy, await copyText(prompt().value));
    const modifier = el<HTMLSelectElement>("factory-modifier");
    modifier.onchange = () => {
      const selected = modifier.selectedOptions[0];
      if (!selected || selected.disabled || modifier.disabled) return;
      const value = selected.value as Settings["factory_modifier"];
      void change(s => { s.factory_modifier = value; }, true);
    };
    for (const option of Array.from(modifier.options)) {
      option.textContent = factoryKeys({ hotkey: "RightCmd", factory_modifier: option.value as Settings["factory_modifier"] })[0];
    }
    // The terminals take the place of this window. When theirs is closed, the app brings this one back if it holds work.
    // A task that runs does so without it.
    void listen<boolean>("dashboard-content", ({ payload }) => {
      if (!payload) void invoke("dashboard_unsent", { unsent: unsent() }).catch(() => {});
    }).catch(() => {});
    void listen("factory-draft-ready", () => void recover(true)).then(() => {
      if (owner) void recover(true);
    }).catch(() => {});
  }

  function render(next: Settings): void {
    const enabled = next.factory_target && !current?.factory_target;
    if (current?.factory_target && !next.factory_target) clearDrafts();
    if (mode() !== next.factory_destination) {
      dismissOffNote();
      // Never carry an edited draft to a different recipient.
      if (isDestination(mode())) typed.set(mode()!, prompt().value);
      prompt().value = typed.get(next.factory_destination ?? "tasks") ?? "";
      el("desktop-status").textContent = "";
    }
    current = next;
    if (enabled && owner) void recover(true);
    const dest = next.factory_destination;
    const known = isDestination(dest);
    const desktop = known && dest !== "tasks";
    const name = desktop ? destinations[dest] : "Choose a destination";
    const on = drafting(next);
    /** The pair does one thing at a time. */
    const taken = next.factory_target && dest === "tasks" && coding;
    const refused = shortcutFailure(next);
    const usable = !refused && next.hotkey !== "Custom" && !conflictingKeys(next);
    input("draft-enabled").checked = on;
    input("draft-enabled").dataset.hover = on ? "On. Turning it off clears unsent drafts." : "Off. Turn it on to use the second shortcut.";
    write(el("draft-enabled-label"), on ? "On" : "Off");
    for (const r of radios()) r.checked = dest === r.value;
    el("draft-desktop").hidden = !desktop;
    el("factory-lede").textContent = !known ? "Update Keebye to select a trusted destination."
      : desktop ? "Paste into " + name + ". You press Send."
      : taken ? "Your second shortcut gives tasks to the Factory now. Choose an app to draft there instead."
      : "Choose ChatGPT or Claude for your second shortcut.";
    write(el("desktop-paste"), "Paste in " + name);
    el("desktop-paste").dataset.hover = isWindows() ? `Pastes this text into the open ${name} window. It does not press Send.`
      : `Brings ${name} forward and pastes this text. It does not press Send.`;
    el("desktop-note").textContent = desktop ? desktopNote(dest) : "";
    el("draft-output").textContent = !usable ? "Preview" : on ? name : taken ? "Factory" : "Preview";
    el("draft-output").dataset.hover = (on || taken) && usable ? "Where your words go with this shortcut" : "Nothing goes anywhere yet. This shortcut is not active.";
    const tap = next.dictation_mode === "tap";
    el("start-shortcut-label").textContent = refused ? "Check shortcut" : next.hotkey === "Custom" ? "Pick a single key" : !usable ? "Choose two keys" : tap ? "Hold, then tap" : "Hold in order";
    const keys = el("start-shortcut");
    keys.hidden = !usable;
    const [first, second] = factoryKeys(next);
    keys.replaceChildren(...usable ? [make("kbd", first), make("span", "+", "plus"), make("kbd", second)] : []);
    keys.setAttribute("aria-label", usable ? shortcutOrder(next) : "");
    keys.dataset.hover = usable ? `${factoryKeys(next)[0]} first. The other way round starts a normal dictation.` : "";
    keys.parentElement!.dataset.active = String((on || taken) && usable);
    const note = !known ? "Update Keebye before using this shortcut."
      : refused ? "Choose a working dictation shortcut in Settings before drafting by voice."
      : next.hotkey === "Custom" ? customHint("draft")
      : reservedForAltGr(next) ? altGrHint
      : !usable ? "Choose two different keys for this shortcut."
      : taken ? draftGesture(next) + (tap ? " Review the task in the Factory before it starts." : " Release to review the task in the Factory.")
      : !on ? `Turn this on and hold ${shortcutOrder(next)}. Your regular dictation key stays the same.`
      : (isWindows() && next.hotkey === "RightOption") ? "Right Alt can conflict with AltGr. Right Ctrl works on more keyboards."
      : draftGesture(next) + (tap ? " Review the draft before sending." : " Release to paste your draft.");
    const warning = next.stt_engine === "cloud" ? " Cloud dictation sends audio online." : "";
    el("start-shortcut-note").textContent = note + warning;
    const quick = el<HTMLButtonElement>("draft-quick");
    quick.hidden = next.hotkey === quickPair.hotkey && next.factory_modifier === quickPair.factory_modifier;
    quick.title = `Set ${formatHotkey(quickPair)} for dictation. To draft, hold ${shortcutOrder({ ...quickPair, dictation_mode: next.dictation_mode })}.`;
    quick.setAttribute("aria-label", quick.title);
    write(quick, next.hotkey === quickPair.hotkey ? "Use " + factoryShortcut(quickPair)
      : "Set " + formatHotkey(quickPair) + " for speech and " + factoryShortcut(quickPair) + " for drafts");
    const modifier = el<HTMLSelectElement>("factory-modifier");
    for (const option of Array.from(modifier.options)) {
      option.disabled = reservedForAltGr({ hotkey: next.hotkey, factory_modifier: option.value as Settings["factory_modifier"] });
    }
    modifier.value = next.factory_modifier;
    modifier.disabled = !next.factory_target;
    el("factory-shortcut").textContent = (usable && desktop ? factoryShortcut(next) + " · " + name + ". " : "") + note + warning;
    const speak = input("task-speak");
    speak.checked = taken;
    speak.disabled = saving || (!coding && !taken);
    el("task-speak-hint").textContent = !coding ? "Part of Keebye Pro."
      : refused ? "Choose a working dictation shortcut before speaking a task."
      : next.hotkey === "Custom" ? customHint("speak a task")
      : reservedForAltGr(next) ? altGrHint
      : !usable ? "Choose two different keys for this shortcut."
      : `Hold ${shortcutOrder(next)} and say what should get done. You check it in the Factory before anything runs.${desktop && next.factory_target ? ` Now these keys draft in ${name}.` : ""}`;
    refreshControls();
  }

  const typed = new Map<Destination, string>();
  return { wire, render, setAccount, viewOpened: () => void recover(false) };
}
