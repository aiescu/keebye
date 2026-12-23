// What was open when Keebye ended. Each run goes on when someone presses
// Continue, and not before.

import { figure } from "./figures";
import { calls, type OpenRun } from "./terminal-calls";
import { describe, el, iconButton, make, showDialog, textButton, wireDialog, write } from "./terminal-dom";
import { agentIcon } from "./terminal-pane";
import { AGENTS, clock } from "./terminal-state";
import { firstSentence } from "./room-state";
import { uiError } from "./ui-error";

const WAS: Record<OpenRun["state"], string> = {
  working: "It was working.", waiting: "It waited for a limit.", needsYou: "It needed you.", finished: "It had finished.",
  checked: "Its work was checked.", resting: "It waited for a prompt.", stopped: "It had stopped.", ended: "It had ended.",
};

const title = (n: number): string => n === 1 ? "1 run was open" : `${n} runs were open`;
const nameOf = (run: OpenRun): string => run.name || firstSentence(run.prompt ?? "") || AGENTS[run.agent];

export interface OpenRunsOwner {
  /** Why no terminal more fits, or "". */
  full(): string;
  /** Open it in a pane and answer with a sentence when that did not work. */
  goOn(run: OpenRun): Promise<string>;
  /** Their number may have changed. */
  changed(): void;
  /** The dialog has closed, and what opened it may be gone. */
  closed(): void;
}

export interface OpenRuns {
  load(): Promise<void>;
  /** "3 runs were open", or "". */
  title(): string;
}

export function wireOpenRuns(owner: OpenRunsOwner): OpenRuns {
  const dialog = el<HTMLDialogElement>("open-dialog"), list = el("open-list"), clear = el<HTMLButtonElement>("open-clear");
  let runs: OpenRun[] = [], busy = false;

  function rowFor(run: OpenRun): HTMLLIElement {
    const row = make("li"), text = make("div", "open-text"), mark = make("span", "run-mark");
    const name = make("strong", "open-name", nameOf(run)), called = `${nameOf(run)} in ${run.projectName}`;
    const go = textButton("Continue", "pill-button"), away = iconButton("close", "Remove " + called, "Forgets it here. The agent keeps its conversation.");
    mark.append(run.crew ? figure(run.crew, "resting", "row") : agentIcon(run.agent));
    mark.firstElementChild!.setAttribute("aria-hidden", "true");
    name.dir = "auto";
    text.append(name, make("span", "open-where", `${run.projectName}, last seen ${clock(run.lastAt, Date.now())}`),
      make("span", "open-line", run.why ?? `${WAS[run.state]} ${run.goesOn ? "It goes on where it stopped." : "Its conversation opens again."}`));
    const full = owner.full();
    describe(go, "Continue " + called, run.why ?? (full || (run.goesOn ? "Opens it and tells the agent to go on" : "Opens it. You decide what comes next.")));
    go.disabled = busy || run.next === "blocked" || !!full;
    away.disabled = busy;
    go.onclick = () => void act(() => owner.goOn(run), run);
    away.onclick = () => void act(() => calls.forget(run.id).then(() => "", uiError), run);
    row.append(mark, text, go, away);
    return row;
  }

  function draw(): void {
    // A row that goes away hands the keyboard to the one that takes its place.
    const held = list.contains(document.activeElement) ? [...list.children].indexOf(document.activeElement!.closest("li")!) : -1;
    write(el("open-title"), title(runs.length));
    list.replaceChildren(...runs.map(rowFor));
    clear.hidden = runs.length < 2;
    clear.disabled = busy;
    if (held >= 0) focusRow(held);
    if (!runs.length && dialog.open) dialog.close();
    owner.changed();
  }

  function focusRow(at: number): void {
    const row = list.children[Math.min(at, list.children.length - 1)];
    row?.querySelector<HTMLButtonElement>("button:not(:disabled)")?.focus();
  }

  /** One thing at a time. `what` answers with a sentence when it did not work. */
  async function act(what: () => Promise<string>, run = runs[0]): Promise<void> {
    if (busy) return;
    const at = runs.indexOf(run);
    busy = true;
    write(el("open-problem"), "");
    for (const button of dialog.querySelectorAll<HTMLButtonElement>("#open-list button, #open-clear")) button.disabled = true;
    const problem = await what();
    busy = false;
    await load();
    write(el("open-problem"), problem);
    if (dialog.open) focusRow(at);
  }

  async function load(): Promise<void> {
    if (busy) return;
    // An app that keeps no runs has no answer.
    const answer = await calls.openRuns().catch(() => []);
    if (busy) return;
    runs = Array.isArray(answer) ? answer : [];
    draw();
  }

  clear.onclick = () => void act(() => calls.forgetAll().then(() => "", uiError));
  for (const id of ["open-runs", "empty-open"]) el(id).onclick = () => { write(el("open-problem"), ""); draw(); showDialog(dialog); };
  dialog.addEventListener("close", () => owner.closed());
  wireDialog(dialog);

  return { load, title: () => runs.length ? title(runs.length) : "" };
}
