import { invoke } from "@tauri-apps/api/core";

/** Preview through the same whole-word matcher that applies Dictionary rules.
 * Continue, Return and editing an input never create a global replacement. */
export function wireSpelling(
  panel: HTMLDetailsElement,
  count: () => number,
  append: (pair: [string, string]) => Promise<string | undefined>,
): void {
  const heard = panel.querySelector<HTMLInputElement>("#spell-heard")!;
  const written = panel.querySelector<HTMLInputElement>("#spell-written")!;
  const example = panel.querySelector<HTMLInputElement>("#spell-example")!;
  const exampleRow = panel.querySelector<HTMLElement>("#spell-example-row")!;
  const summary = panel.querySelector<HTMLElement>("#spell-count")!;
  const save = panel.querySelector<HTMLButtonElement>("#spell-save")!;
  const clear = panel.querySelector<HTMLButtonElement>("#spell-clear")!;
  const preview = panel.querySelector<HTMLElement>("#spell-preview")!;
  let timer: ReturnType<typeof setTimeout>;
  let generation = 0;
  let checked: [string, string] | undefined;
  let checkedExample = "";
  let saving = false;

  function status(text: string, error = false): void {
    preview.textContent = text;
    preview.classList.toggle("failed", error);
  }
  function showResult(parts: string[], from: string, to: string, sentence: string): void {
    // Rust returns unchanged segments split on whole-word matches. Keep all
    // text literal, including markup and characters with combining accents.
    const result = document.createElement("bdi");
    parts.forEach((text, index) => {
      if (index) {
        const change = document.createElement("mark");
        change.textContent = to;
        result.append(change);
      }
      result.append(text);
    });
    status(sentence ? "Preview · " : `“${from}” → `);
    preview.append(result);
  }
  function refresh(composing = false): void {
    if (saving) return;
    const pending = ++generation;
    clearTimeout(timer);
    checked = undefined;
    checkedExample = "";
    save.disabled = true;
    const from = heard.value.trim();
    const to = written.value.trim();
    const sentence = example.value.trim();
    clear.hidden = !heard.value && !written.value && !example.value;
    summary.textContent = !clear.hidden ? "Unsaved" : count() ? `${count()} saved` : "Optional";
    exampleRow.hidden = !example.value && (!from || !to);
    status(clear.hidden ? "" : "Enter both spellings to see a preview.");
    if (!from || !to || composing) return;
    status("Checking…");
    timer = setTimeout(async () => {
      try {
        const parts = await invoke<string[]>("preview_correction", { text: sentence || from, heard: from, written: to });
        if (pending !== generation) return;
        if (parts.length < 2) throw "Choose a different spelling.";
        checked = [from, to];
        checkedExample = sentence;
        showResult(parts, from, to, sentence);
        save.disabled = false;
      } catch (e) {
        if (pending !== generation) return;
        const error = typeof e === "string" ? e : "Could not preview this spelling.";
        status(sentence ? error + " Check the phrase or clear the example." : error, true);
      }
    }, 120);
  }
  function reset(): void {
    heard.value = written.value = example.value = "";
    refresh();
    if (panel.open) heard.focus();
  }
  panel.addEventListener("toggle", () => {
    if (panel.open) panel.scrollIntoView?.({ block: "nearest" });
  });
  for (const field of [heard, written, example]) {
    field.addEventListener("input", event => refresh((event as InputEvent).isComposing));
    field.addEventListener("compositionend", () => refresh());
  }
  refresh();
  clear.addEventListener("click", reset);
  save.addEventListener("click", async () => {
    if (saving || !checked || save.disabled) return;
    if (heard.value.trim() !== checked[0] || written.value.trim() !== checked[1]
      || example.value.trim() !== checkedExample) { refresh(); return; }
    saving = save.disabled = true;
    status("Saving…");
    const error = await append(checked);
    saving = false;
    if (error !== undefined) {
      status(error, true);
      save.disabled = false;
      if (panel.open) written.focus();
      return;
    }
    reset();
    status("Saved to Dictionary. You can edit it in Settings.");
  });
}
