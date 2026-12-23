// The panel that hangs from "Review draft": a prompt that did not arrive, or
// that may have, and what the person makes of it. Keebye never sends it by
// itself.

import { deliberateReturn, preventHeldActivation } from "./activation";
import { calls } from "./terminal-calls";
import { hover, make, popover, textButton, write } from "./terminal-dom";
import { isWindows } from "./platform";
import type { Pane } from "./terminal-pane";
import { AGENTS, draftWords, placeName, unsettled, type Draft, type Terminal } from "./terminal-state";
import { uiError } from "./ui-error";

export interface DraftPanel { root: HTMLElement; draft: number; update(): void; close(): void }

export interface DraftOwner {
  /** What the person made of the words so far, kept while the panel is closed. */
  edited: string;
  edit(text: string): void;
  /** Sent or discarded. `pressed` with the pointer, so the keyboard may go to the terminal. */
  settled(terminal: Terminal, pressed: boolean): void;
  closed(): void;
}

export function openDraftPanel(pane: Pane, draft: Draft, owner: DraftOwner): DraftPanel {
  const panel = make("div", "term-popover plan-panel draft-panel");
  panel.setAttribute("role", "dialog");
  const title = make("h2"), where = make("p", "plan-where", `${AGENTS[pane.agent]} in ${placeName(pane.terminal!)}`);
  const words = make("p", "draft-words"), text = make("textarea"), status = make("p", "plan-status");
  title.id = "draft-title";
  words.id = "draft-words";
  panel.setAttribute("aria-labelledby", title.id);
  panel.setAttribute("aria-describedby", words.id);
  text.rows = 5;
  text.dir = "auto";
  text.value = owner.edited;
  text.setAttribute("aria-label", "Prompt");
  status.setAttribute("role", "status");
  panel.append(title, where, words, text, status);
  const mine = unsettled(draft), send = textButton("Send", "primary"), discard = textButton("Discard", "pill-button");
  text.readOnly = !mine;
  let busy = false;

  async function settle(wanted: string | null, pressed: boolean): Promise<void> {
    if (busy) return;
    busy = true;
    write(status, "");
    try { owner.settled(await calls.draft(pane.terminal!.id, draft.id, wanted), pressed); }
    catch (error) { write(status, uiError(error)); }
    busy = false;
  }

  if (mine) {
    const row = make("div", "draft-buttons");
    hover(send, `Send it to this terminal once (${isWindows() ? "Ctrl+Enter" : "⌘↩"})`);
    hover(discard, "Delete this prompt. It cannot be brought back.");
    send.onclick = event => void settle(text.value.trim(), event.detail > 0);
    discard.onclick = event => void settle(null, event.detail > 0);
    for (const button of [send, discard]) button.addEventListener("keydown", preventHeldActivation);
    row.append(discard, send);
    panel.append(row);
  }
  text.addEventListener("input", () => { owner.edit(text.value); write(status, ""); update(); });
  text.addEventListener("keydown", event => {
    if (!deliberateReturn(event) || !(isWindows() ? event.ctrlKey : event.metaKey)) return;
    event.preventDefault();
    if (mine && !send.disabled) void settle(text.value.trim(), false);
  });

  function update(): void {
    const now = draftWords(draft, pane.terminal!.running);
    write(title, now.title);
    write(words, now.text);
    send.disabled = !pane.terminal!.running || !text.value.trim();
  }

  update();
  const close = popover(pane.draftButton, panel, owner.closed);
  text.focus();
  return { root: panel, draft: draft.id, update, close };
}
