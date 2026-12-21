import { invoke } from "@tauri-apps/api/core";

/** Preview through the same whole-word matcher that applies Dictionary rules.
 * Continue, Return and editing an input never create a global replacement. */
export function wireSpelling(panel: HTMLDetailsElement, append: (pair: [string, string]) => Promise<string | undefined>): void {
  const heard = panel.querySelector<HTMLInputElement>("#spell-heard")!;
  const written = panel.querySelector<HTMLInputElement>("#spell-written")!;
  const save = panel.querySelector<HTMLButtonElement>("#spell-save")!;
  const clear = panel.querySelector<HTMLButtonElement>("#spell-clear")!;
  const preview = panel.querySelector<HTMLElement>("#spell-preview")!;
  let timer: ReturnType<typeof setTimeout>;
  let generation = 0;
  let checked: [string, string] | undefined;
  let saving = false;

  function status(text: string, error = false): void {
    preview.textContent = text;
    preview.classList.toggle("failed", error);
  }
  function refresh(): void {
    if (saving) return;
    const pending = ++generation;
    clearTimeout(timer);
    checked = undefined;
    save.disabled = true;
    const from = heard.value.trim();
    const to = written.value.trim();
    clear.hidden = !heard.value && !written.value;
    status(clear.hidden ? "" : "Enter both spellings to see a preview.");
    if (!from || !to) return;
    status("Checking…");
    timer = setTimeout(async () => {
      try {
        const parts = await invoke<string[]>("preview_correction", { text: from, heard: from, written: to });
        if (pending !== generation) return;
        if (parts.length < 2) throw "Choose a different spelling.";
        checked = [from, to];
        status(`“${from}” → “${parts.join(to)}”`);
        save.disabled = false;
      } catch (e) {
        if (pending === generation) status(typeof e === "string" ? e : "Could not preview this spelling.", true);
      }
    }, 120);
  }
  function reset(): void {
    heard.value = written.value = "";
    refresh();
    if (panel.open) heard.focus();
  }
  panel.addEventListener("toggle", () => {
    if (panel.open) panel.scrollIntoView?.({ block: "nearest" });
  });
  heard.addEventListener("input", refresh);
  written.addEventListener("input", refresh);
  clear.addEventListener("click", reset);
  save.addEventListener("click", async () => {
    if (saving || !checked || save.disabled) return;
    if (heard.value.trim() !== checked[0] || written.value.trim() !== checked[1]) { refresh(); return; }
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
