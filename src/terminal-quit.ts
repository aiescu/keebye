// "Quit Keebye" while a terminal works: the question before that ends it.

import { calls, type AtWork } from "./terminal-calls";
import { el, showDialog, wireDialog, write } from "./terminal-dom";

export function quitText({ working, waiting }: AtWork): string {
  const parts: string[] = [];
  const count = (n: number) => n + (parts.length ? "" : n === 1 ? " terminal" : " terminals");
  if (working) parts.push(count(working) + (working === 1 ? " is" : " are") + " still working");
  if (waiting) parts.push(count(waiting) + (waiting === 1 ? " waits for its" : " wait for their") + " usage limit");
  return parts.join(" and ") + ". Quitting ends " + (working + waiting === 1 ? "it." : "them.");
}

/** Returns what shows the question, if one is open. */
export function wireQuitDialog(failed: () => void): () => Promise<void> {
  const dialog = el<HTMLDialogElement>("quit-dialog");
  const answer = (quit: boolean) => calls.quit(quit).catch(() => { if (quit) failed(); });
  let quitting = false;
  wireDialog(dialog);
  dialog.addEventListener("close", () => { if (!quitting) void answer(false); });
  el("quit-form").addEventListener("submit", event => {
    event.preventDefault();
    quitting = true;
    void answer(true);
    dialog.close();
  });
  return async () => {
    const atWork = await calls.quitQuestion().catch(() => null);
    if (!atWork) return;
    quitting = false;
    write(el("quit-text"), quitText(atWork));
    showDialog(dialog);
    el("quit-cancel").focus();
  };
}
