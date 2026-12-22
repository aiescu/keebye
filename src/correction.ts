import { invoke } from "@tauri-apps/api/core";
import { copyShortcut, copyText, firstWords } from "./copy";
import { preventHeldActivation } from "./activation";
import type { Settings } from "./settings-types";

export interface CorrectionSession { authenticated: boolean; session_revision?: number }
let revision = -1;
let dismiss: (() => void) | undefined;

/** History belongs to this device. Unfinished edits belong to one session. */
export function syncCorrectionSession({ authenticated, session_revision }: CorrectionSession): void {
  if (session_revision !== undefined && session_revision < revision) return;
  // History may open between auth events without a baseline revision.
  // An unrecognized sign-in cannot inherit a draft from that window.
  const changed = session_revision !== undefined && session_revision !== revision;
  if (!authenticated || changed) dismiss?.();
  if (session_revision !== undefined) revision = session_revision;
}

export function correctionButton(text: string, translated = false): HTMLButtonElement {
  const button = document.createElement("button");
  button.type = "button";
  button.className = "correct";
  button.textContent = "Correct";
  button.dataset.hover = translated ? "Edit a copy of this translation" : "Fix a misheard word and teach it to the Dictionary";
  button.setAttribute("aria-haspopup", "dialog");
  button.setAttribute("aria-label", `${translated ? "Correct a copy of this translation" : "Correct dictation"}: ${firstWords(text)}`);
  button.addEventListener("click", () => openCorrection(text, button, translated));
  return button;
}

function openCorrection(text: string, opener: HTMLButtonElement, translated: boolean): void {
  if (!opener.isConnected || document.querySelector("dialog.correction")) return;
  const dialog = document.createElement("dialog");
  dialog.className = "correction";
  dialog.setAttribute("aria-labelledby", "correction-title");
  if (translated) return editTranslation(dialog, opener, text);
  dialog.innerHTML = `
    <form>
      <h2 id="correction-title">Correct a word or phrase</h2>
      <label for="original-words">Select what Keebye heard or type it below.</label>
      <textarea id="original-words" dir="auto" rows="3" readonly spellcheck="false"></textarea>
      <div class="correction-fields">
        <label>Heard<input id="heard" dir="auto" type="text" autocomplete="off" autocapitalize="off" spellcheck="false" required></label>
        <label>Write instead<input id="written" dir="auto" type="text" autocomplete="off" autocapitalize="off" spellcheck="false" required></label>
      </div>
      <p class="correction-preview" id="corrected" role="region" aria-label="Preview" tabindex="0" dir="auto"></p>
      <p id="correction-message" role="status"></p>
      <div class="correction-actions">
        <button type="button" id="cancel-correction">Cancel</button>
        <button type="button" id="copy-corrected" data-hover="Copies the new text. History keeps the original." disabled>Copy corrected text</button>
        <button type="button" id="save-correction" class="primary" data-hover="Keebye writes it this way from now on" disabled>Save to Dictionary</button>
      </div>
    </form>`;
  const quote = dialog.querySelector<HTMLTextAreaElement>("#original-words")!;
  const heard = dialog.querySelector<HTMLInputElement>("#heard")!;
  const written = dialog.querySelector<HTMLInputElement>("#written")!;
  const preview = dialog.querySelector<HTMLElement>("#corrected")!;
  const message = dialog.querySelector<HTMLElement>("#correction-message")!;
  const copy = dialog.querySelector<HTMLButtonElement>("#copy-corrected")!;
  const cancel = dialog.querySelector<HTMLButtonElement>("#cancel-correction")!;
  const save = dialog.querySelector<HTMLButtonElement>("#save-correction")!;
  quote.value = text;
  quote.setSelectionRange(0, 0);
  const hint = "Rules match recognized speech, ignoring case. Edit previous replacements in Dictionary. History stays unchanged.";
  function status(label: string, error = false) {
    message.textContent = label;
    message.classList.toggle("failed", error);
  }
  status(hint);
  let generation = 0;
  let timer: ReturnType<typeof setTimeout>;
  let reviewed: [string, string] | undefined;
  function refresh(composing = false) {
    if (heard.disabled || !dialog.isConnected) return;
    const current = ++generation;
    clearTimeout(timer);
    reviewed = undefined;
    preview.textContent = "";
    copy.disabled = save.disabled = true;
    status(hint);
    const args = { text, heard: heard.value.trim(), written: written.value.trim() };
    if (composing || !args.heard || !args.written) return;
    timer = setTimeout(async () => {
      try {
        // The native matcher returns the pieces between actual changes.
        // Leave unchanged spellings unmarked and never interpret text as HTML.
        const pieces = await invoke<string[]>("preview_correction", args);
        if (current !== generation) return;
        if (heard.value.trim() !== args.heard || written.value.trim() !== args.written) return refresh();
        const changes = pieces.length - 1;
        const content = document.createDocumentFragment();
        pieces.forEach((piece, i) => {
          if (i) {
            const mark = document.createElement("mark");
            mark.textContent = args.written;
            content.append(mark);
          }
          content.append(piece);
        });
        preview.replaceChildren(content);
        const first = preview.querySelector("mark");
        if (first) preview.scrollTop = first.offsetTop - preview.clientHeight / 3;
        status(`${changes} ${changes === 1 ? "change" : "changes"}. ${hint}`);
        reviewed = [args.heard, args.written];
        copy.disabled = save.disabled = false;
      } catch (e) {
        if (current === generation) status(typeof e === "string" ? e : "Could not preview this correction.", true);
      }
    }, 120);
  }
  quote.addEventListener("select", () => {
    const selected = quote.value.slice(quote.selectionStart, quote.selectionEnd).trim();
    if (!selected || heard.disabled) return;
    // A single-line input strips newlines, joining words across lines.
    heard.value = selected.replace(/[\r\n]+/g, " ");
    refresh();
  });
  for (const field of [heard, written]) {
    field.addEventListener("input", event => refresh((event as InputEvent).isComposing));
    field.addEventListener("compositionend", () => refresh());
  }
  // Autofill can change a field without firing input. Ask for another
  // explicit click after a fresh preview, even for an equivalent spelling.
  function reviewedPair() {
    if (reviewed && heard.value.trim() === reviewed[0] && written.value.trim() === reviewed[1]) return reviewed;
    refresh();
  }
  copy.addEventListener("click", async () => {
    if (!dialog.isConnected || copy.disabled || !reviewedPair()) return;
    const current = generation;
    const ok = await copyText(preview.textContent!);
    if (current !== generation) return;
    if (ok) { status("Corrected text copied."); return; }
    preview.focus();
    const selection = window.getSelection();
    selection?.selectAllChildren(preview);
    status(selection && !selection.isCollapsed
      ? `Press ${copyShortcut()} to copy the selected text.`
      : "Select the preview and copy it manually.", true);
  });
  save.addEventListener("click", async () => {
    if (!dialog.isConnected || save.disabled) return;
    const pair = reviewedPair();
    if (!pair) return;
    const current = ++generation;
    heard.disabled = written.disabled = save.disabled = copy.disabled = cancel.disabled = true;
    status("Saving…");
    try {
      const expected = await invoke<Settings>("get_settings");
      if (current !== generation) return;
      await invoke("set_settings", { expected, new: { ...expected, dictionary: [...expected.dictionary, pair] } });
      if (current !== generation) return;
      status("Saved to Dictionary. History is unchanged.");
      cancel.textContent = "Done";
    } catch (e) {
      if (current !== generation) return;
      heard.disabled = written.disabled = save.disabled = false;
      status(String(e).startsWith("Settings conflict:") ? "Settings changed elsewhere. Review your correction and try again."
        : typeof e === "string" ? e : "Could not save your correction. Try again.", true);
    } finally {
      if (current === generation) {
        cancel.disabled = copy.disabled = false;
        (save.disabled ? cancel : written).focus();
      }
    }
  });

  showCorrection(dialog, opener, heard, () => {
    ++generation;
    clearTimeout(timer);
    reviewed = undefined;
    heard.value = written.value = preview.textContent = "";
  });
}

// The translated wording can differ from the words the user spoke.
// Keep edits literal and local to this copy.
function editTranslation(dialog: HTMLDialogElement, opener: HTMLButtonElement, text: string): void {
  dialog.innerHTML = `
    <form>
      <h2 id="correction-title">Correct this translation</h2>
      <label for="translation-copy">Edit the English text to copy</label>
      <textarea id="translation-copy" rows="5" lang="en" dir="auto" required aria-describedby="correction-note"
        spellcheck="false" autocorrect="off" autocomplete="off" autocapitalize="off"></textarea>
      <p class="hint" id="correction-note">Translations skip Dictionary rules. Your original stays in History.</p>
      <p id="correction-message" role="status" aria-atomic="true"></p>
      <div class="correction-actions">
        <button type="button" id="cancel-correction">Cancel</button>
        <button type="button" id="copy-corrected" class="primary" data-hover="Copies the new text. History keeps the original." disabled>Copy corrected text</button>
      </div>
    </form>`;
  const field = dialog.querySelector("textarea")!;
  const message = dialog.querySelector<HTMLElement>("#correction-message")!;
  const copy = dialog.querySelector<HTMLButtonElement>("#copy-corrected")!;
  const cancel = dialog.querySelector<HTMLButtonElement>("#cancel-correction")!;
  field.value = text;
  field.setSelectionRange(0, 0);
  const original = field.value; // Text areas normalize line endings.
  let pending = false;
  let composing = false;
  let generation = 0;
  const canCopy = () => !composing && field.value !== original && !!field.value.trim();
  function edit(inProgress = false) {
    ++generation;
    composing = inProgress;
    copy.disabled = pending || !canCopy();
    cancel.textContent = "Cancel";
    const empty = !composing && !field.value.trim();
    field.setAttribute("aria-invalid", String(empty));
    message.textContent = empty ? "Enter the text you want to copy." : "";
    message.classList.toggle("failed", empty);
  }
  cancel.addEventListener("keydown", preventHeldActivation);
  field.addEventListener("compositionstart", () => edit(true));
  field.addEventListener("input", event => edit((event as InputEvent).isComposing ?? composing));
  field.addEventListener("compositionend", () => edit());
  copy.addEventListener("click", async () => {
    if (!dialog.isConnected || pending || !canCopy()) return;
    const current = generation;
    const draft = field.value;
    const hadFocus = document.activeElement === copy;
    pending = copy.disabled = true;
    const ok = await copyText(draft);
    if (!dialog.isConnected) return;
    pending = false;
    copy.disabled = !canCopy();
    if (current !== generation || field.value !== draft) return;
    message.classList.toggle("failed", !ok);
    if (ok) {
      message.textContent = "Corrected text copied.";
      cancel.textContent = "Done";
      if (hadFocus && (document.activeElement === document.body || document.activeElement === copy)) {
        cancel.focus();
      }
    } else {
      field.focus();
      field.select();
      message.textContent = `Press ${copyShortcut()} to copy the selected text.`;
    }
  });
  showCorrection(dialog, opener, field, () => { ++generation; });
}

function showCorrection(
  dialog: HTMLDialogElement, opener: HTMLButtonElement,
  initial: HTMLInputElement | HTMLTextAreaElement, invalidate: () => void,
): void {
  const quote = dialog.querySelector<HTMLTextAreaElement>("textarea")!;
  const cancel = dialog.querySelector<HTMLButtonElement>("#cancel-correction")!;
  const native = typeof dialog.showModal === "function";
  let backdrop: HTMLDivElement | undefined;
  function keepInside(event: Event) {
    if (event.target instanceof Node && dialog.contains(event.target)) return;
    event.preventDefault();
    event.stopImmediatePropagation();
    if (event.type === "focusin") (initial.disabled ? cancel.disabled ? dialog : cancel : initial).focus();
  }
  function dispose() {
    if (dismiss !== dispose) return;
    dismiss = undefined;
    invalidate();
    quote.value = "";
    if (native && dialog.open) dialog.close();
    if (backdrop) {
      document.removeEventListener("focusin", keepInside, true);
      document.removeEventListener("click", keepInside, true);
      backdrop.remove();
    }
    dialog.remove();
    // A new dictation can replace the entire list while this dialog is open.
    const target = opener.isConnected ? opener : document.querySelector<HTMLElement>("#home-history, #search");
    target?.focus();
  }
  dismiss = dispose;
  // Only an explicit button press can save a rule or write the clipboard.
  dialog.querySelector("form")!.addEventListener("submit", event => event.preventDefault());
  dialog.addEventListener("close", dispose, { once: true });
  dialog.addEventListener("cancel", event => {
    event.preventDefault();
    if (!cancel.disabled) dispose();
  });
  cancel.addEventListener("click", dispose);
  document.body.append(dialog);
  if (native) dialog.showModal();
  else {
    // Older WKWebViews lack showModal and inert. Block the background
    // visually and for keyboard and pointer users until the dialog closes.
    backdrop = document.createElement("div");
    backdrop.className = "correction-backdrop";
    dialog.before(backdrop);
    document.addEventListener("focusin", keepInside, true);
    document.addEventListener("click", keepInside, true);
    dialog.tabIndex = -1;
    dialog.setAttribute("open", "");
    dialog.setAttribute("role", "dialog");
    dialog.setAttribute("aria-modal", "true");
    dialog.addEventListener("keydown", e => {
      if (e.key === "Escape") cancel.click();
      if (e.key !== "Tab") return;
      const controls = dialog.querySelectorAll<HTMLElement>("textarea, input:enabled, .correction-preview:not(:empty), button:enabled");
      const last = controls[controls.length - 1];
      if (e.shiftKey && e.target === quote) { e.preventDefault(); last.focus(); }
      else if (!e.shiftKey && e.target === last) { e.preventDefault(); quote.focus(); }
    });
  }
  initial.focus();
}
