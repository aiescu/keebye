import { preventHeldSubmit } from "./activation";
import type { Settings } from "./settings-types";

type Snippet = [string, string];
// Rust char::is_whitespace uses Unicode White_Space, unlike JS trim/\s.
const trimWhitespace = (text: string): string => text.replace(/^\p{White_Space}+|\p{White_Space}+$/gu, "");
export const normalizeSnippetTrigger = (text: string): string =>
  trimWhitespace(text).replace(/[.?!…]+$/u, "")
    .split(/\p{White_Space}+/u).filter(Boolean).map(word => word.toLowerCase()).join(" ");

export function validateSnippet(entries: Snippet[], draft: Snippet, replacing = -1): string | null {
  const [trigger, expansion] = draft;
  const normalized = normalizeSnippetTrigger(trigger);
  if (!normalized) return "Enter a spoken phrase with more than ending punctuation.";
  if (Array.from(trigger).length > 120) return "Keep the spoken phrase to 120 characters or fewer.";
  if (!trimWhitespace(expansion)) return "Enter the text to insert.";
  if (Array.from(expansion).length > 10000) return "Keep the text to 10,000 characters or fewer.";
  if (entries.some(([phrase], i) => i !== replacing && normalizeSnippetTrigger(phrase) === normalized))
    return "That spoken phrase already exists. Choose a different phrase.";
  if (replacing < 0 && entries.length >= 100) return "You can save up to 100 snippets. Edit or delete one first.";
  return null;
}

/** Already explained beside the form, so the page adds no message of its own. */
export class FormError extends Error {}

/** Draft fields live outside the saved list so unrelated saves and CAS failures
 * cannot discard them. Every mutation validates against the queue's fresh read. */
export function createSnippetEditor(apply: (mutate: (settings: Settings) => void) => Promise<boolean>) {
  const el = (id: string) => document.getElementById(id)!;
  const trigger = () => el("snippet-trigger") as HTMLInputElement;
  const expansion = () => el("snippet-expansion") as HTMLTextAreaElement;
  let editing: Snippet | null = null;
  let busy = false;
  const status = (message: string, error = false) => {
    el("snippet-status").textContent = message;
    el("snippet-status").dataset.tone = error ? "error" : "ok";
    if (error) el("snippet-status").scrollIntoView?.({ block: "nearest" });
  };
  const controls = () => {
    (el("snippet-save") as HTMLButtonElement).disabled = busy;
    (el("snippet-cancel") as HTMLButtonElement).disabled = busy;
    el("snippet-cancel").hidden = !editing;
    el("snippet-save").textContent = editing ? "Save snippet" : "Add snippet";
    el("snippet-heading").textContent = editing ? "Edit snippet" : "Add a snippet";
    el("snippet-form").setAttribute("aria-busy", String(busy));
    for (const button of el("snippet-list").querySelectorAll<HTMLButtonElement>("button")) button.disabled = busy;
  };
  const locate = (entries: Snippet[], original: Snippet): number => {
    const matches = entries.flatMap(([a, b], i) => a === original[0] && b === original[1] ? [i] : []);
    if (matches.length !== 1) throw new Error("This snippet changed elsewhere. Your draft is kept; select the updated snippet to edit it.");
    return matches[0];
  };
  const save = async (mutate: (settings: Settings) => void): Promise<boolean> => {
    busy = true; controls(); status("Saving…");
    let detail = "Could not save. Your draft is kept. Retry, or check the settings error below.";
    let unchanged = false;
    try {
      const saved = await apply(settings => {
        try {
          const before = JSON.stringify(settings);
          mutate(settings);
          unchanged = JSON.stringify(settings) === before;
        } catch (error) { detail = String(error instanceof Error ? error.message : error); throw new FormError(detail); }
      });
      status(saved || unchanged ? "Saved" : detail, !(saved || unchanged));
      return saved || unchanged;
    } finally { busy = false; controls(); }
  };
  const render = (entries: Snippet[]) => {
    el("snippet-list").replaceChildren();
    el("snippet-empty").hidden = entries.length > 0;
    entries.forEach(([phrase, text]) => {
      const row = document.createElement("li");
      const heading = document.createElement("strong"); heading.dir = "auto"; heading.textContent = phrase;
      const preview = document.createElement("p"); preview.dir = "auto"; preview.textContent = text;
      const actions = document.createElement("div"); actions.className = "row";
      const edit = document.createElement("button"); edit.type = "button"; edit.textContent = "Edit";
      edit.setAttribute("aria-label", `Edit snippet ${phrase}`);
      edit.dataset.hover = "Change this phrase or the text it inserts";
      edit.addEventListener("click", () => {
        if (busy) return;
        editing = [phrase, text]; trigger().value = phrase; expansion().value = text;
        controls(); status("Editing — changes are not saved yet."); trigger().focus();
      });
      const remove = document.createElement("button"); remove.type = "button"; remove.textContent = "Delete";
      remove.setAttribute("aria-label", `Delete snippet ${phrase}`);
      remove.dataset.hover = "Removes it. The phrase is then written as you say it.";
      remove.addEventListener("click", event => {
        // A double-click must not also delete the snippet that moves up.
        if (busy || event.detail > 1) return;
        void save(settings => {
          const entries = settings.voice_snippets ?? [];
          entries.splice(locate(entries, [phrase, text]), 1);
          settings.voice_snippets = entries;
        }).then(saved => {
          if (!saved) return;
          // Its draft stays as a new snippet: there is nothing left to save it over.
          if (editing && editing[0] === phrase && editing[1] === text) { editing = null; controls(); }
          status("Snippet deleted"); trigger().focus();
        });
      });
      actions.append(edit, remove); row.append(heading, preview, actions); el("snippet-list").append(row);
    });
    controls();
  };
  const wire = () => {
    preventHeldSubmit(trigger());
    el("snippet-form").addEventListener("submit", event => {
      event.preventDefault(); if (busy) return;
      const draft: Snippet = [trigger().value, expansion().value];
      const original = editing ? [...editing] as Snippet : null;
      void save(settings => {
        const entries = settings.voice_snippets ?? [];
        const index = original ? locate(entries, original) : -1;
        const error = validateSnippet(entries, draft, index);
        if (error) throw new Error(error);
        if (index < 0) entries.push(draft); else entries[index] = draft;
        settings.voice_snippets = entries;
      }).then(saved => {
        if (saved && trigger().value === draft[0] && expansion().value === draft[1]) {
          editing = null; trigger().value = ""; expansion().value = ""; controls(); trigger().focus();
        } else if (saved) {
          // Continue editing the newly saved tuple if typing continued during IPC.
          if (original || normalizeSnippetTrigger(trigger().value) === normalizeSnippetTrigger(draft[0])) editing = draft;
          controls();
          status("Saved previous changes. Current draft is not saved yet.");
        }
      });
    });
    el("snippet-cancel").addEventListener("click", () => {
      if (busy) return;
      editing = null; trigger().value = ""; expansion().value = ""; controls(); status(""); trigger().focus();
    });
    for (const input of [trigger(), expansion()]) input.addEventListener("input", () => {
      if (!busy) status("Unsaved draft");
    });
  };
  return { render, wire };
}
