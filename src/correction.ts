import { invoke } from "@tauri-apps/api/core";
import { copyShortcut, copyText } from "./copy";
import type { Settings } from "./settings-types";

export function correctionButton(text: string): HTMLButtonElement {
  const button = document.createElement("button");
  button.type = "button";
  button.className = "correct";
  button.textContent = "Correct";
  button.title = "Correct a word or phrase";
  button.addEventListener("click", () => openCorrection(text, button));
  return button;
}

function openCorrection(text: string, opener: HTMLButtonElement): void {
  if (document.querySelector("dialog.correction")) return;
  const dialog = document.createElement("dialog");
  dialog.className = "correction";
  dialog.setAttribute("aria-labelledby", "correction-title");
  dialog.innerHTML = `
    <form>
      <h2 id="correction-title">Correct a word or phrase</h2>
      <label for="original-words">Select what Keebye heard or type it below.</label>
      <textarea id="original-words" rows="3" readonly spellcheck="false"></textarea>
      <div class="correction-fields">
        <label>Heard<input id="heard" type="text" autocomplete="off" autocapitalize="off" spellcheck="false" required></label>
        <label>Write instead<input id="written" type="text" autocomplete="off" autocapitalize="off" spellcheck="false" required></label>
      </div>
      <p class="correction-preview" id="corrected" role="region" aria-label="Preview" tabindex="0" dir="auto"></p>
      <p id="correction-message" role="status"></p>
      <div class="correction-actions">
        <button type="button" id="cancel-correction">Cancel</button>
        <button type="button" id="copy-corrected" disabled>Copy corrected text</button>
        <button type="button" id="save-correction" class="primary" disabled>Save to Dictionary</button>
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
    if (heard.disabled) return;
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
    if (copy.disabled || !reviewedPair()) return;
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
  // Enter in a text field must not create a global rule or write the clipboard.
  dialog.querySelector("form")!.addEventListener("submit", event => event.preventDefault());
  save.addEventListener("click", async () => {
    if (save.disabled) return;
    const pair = reviewedPair();
    if (!pair) return;
    ++generation;
    heard.disabled = written.disabled = save.disabled = copy.disabled = cancel.disabled = true;
    status("Saving…");
    try {
      const expected = await invoke<Settings>("get_settings");
      await invoke("set_settings", { expected, new: { ...expected, dictionary: [...expected.dictionary, pair] } });
      status("Saved to Dictionary. History is unchanged.");
      cancel.textContent = "Done";
    } catch (e) {
      heard.disabled = written.disabled = save.disabled = false;
      status(String(e).startsWith("Settings conflict:") ? "Settings changed elsewhere. Review your correction and try again."
        : typeof e === "string" ? e : "Could not save your correction. Try again.", true);
    } finally {
      cancel.disabled = copy.disabled = false;
      (save.disabled ? cancel : written).focus();
    }
  });

  let backdrop: HTMLDivElement | undefined;
  function keepInside(event: Event) {
    if (event.target instanceof Node && dialog.contains(event.target)) return;
    event.preventDefault();
    event.stopImmediatePropagation();
    if (event.type === "focusin") (heard.disabled ? cancel.disabled ? dialog : cancel : heard).focus();
  }
  function dispose() {
    ++generation;
    if (backdrop) {
      document.removeEventListener("focusin", keepInside, true);
      document.removeEventListener("click", keepInside, true);
      backdrop.remove();
    }
    clearTimeout(timer);
    dialog.remove();
    // A new dictation can replace the entire list while this dialog is open.
    const target = opener.isConnected ? opener : document.querySelector<HTMLElement>("#home-history, #search");
    target?.focus();
  }
  dialog.addEventListener("close", dispose, { once: true });
  dialog.addEventListener("cancel", e => { if (cancel.disabled) e.preventDefault(); });
  const native = typeof dialog.showModal === "function";
  cancel.addEventListener("click", () => native ? dialog.close() : dispose());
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
      const last = save.disabled ? copy.disabled ? cancel : copy : save;
      if (e.shiftKey && e.target === quote) { e.preventDefault(); last.focus(); }
      else if (!e.shiftKey && e.target === last) { e.preventDefault(); quote.focus(); }
    });
  }
  heard.focus();
}
