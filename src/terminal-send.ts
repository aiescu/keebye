// "Send to several": one prompt for every agent that is ticked.

import { deliberateReturn, preventHeldActivation } from "./activation";
import { calls } from "./terminal-calls";
import { el, keys, make, showDialog, wireDialog, write } from "./terminal-dom";
import { agentIcon, type Pane } from "./terminal-pane";
import { AGENTS, placeName, refusal } from "./terminal-state";
import { isWindows } from "./platform";
import { uiError } from "./ui-error";

export interface SendSheet { show(): void; refresh(): void }

/** The list has it under "Needs you". */
const needsPerson = (pane: Pane): boolean => pane.status === "needs" || pane.status === "stopped";

export function wireSendSheet(panes: () => Pane[], done: (message: string) => void): SendSheet {
  const dialog = el<HTMLDialogElement>("send-dialog"), text = el<HTMLTextAreaElement>("send-text");
  const list = el("send-to"), submit = el<HTMLButtonElement>("send-submit"), result = el("send-result");
  /** Ticks the person set or took away. An agent that waits for them starts without one. */
  const chosen = new Map<string, boolean>();
  let busy = false;

  const agents = () => panes().filter(pane => pane.agent !== "shell" && pane.terminal);
  const ticked = (pane: Pane) => !refusal(pane.terminal!) && (chosen.get(pane.terminal!.id) ?? !needsPerson(pane));
  const meant = () => agents().filter(ticked).map(pane => pane.terminal!.id);

  /** The other agents of one kind in the same folder. */
  const alike = (pane: Pane) => agents().filter(one => one !== pane && one.agent === pane.agent && placeName(one.terminal!) === placeName(pane.terminal!));
  /** The title that its pane has as well. Where that does not tell it from the others, also the key that leads to it, in front of what a long title cuts off. */
  const which = (pane: Pane): string =>
    [alike(pane).some(one => !pane.work || one.work === pane.work) ? keys(String(panes().indexOf(pane) + 1)) : "", pane.work].filter(Boolean).join(", ");

  /** Rows stay in place while the agents work, so a tick never moves under the pointer. */
  function refresh(): void {
    if (!dialog.open) return;
    const rows = new Map([...list.children].map(row => [(row as HTMLElement).dataset.id!, row as HTMLElement]));
    for (const pane of agents()) {
      const terminal = pane.terminal!;
      const row = rows.get(terminal.id) ?? add(pane);
      rows.delete(terminal.id);
      const tick = row.querySelector("input")!;
      tick.disabled = busy || !!refusal(terminal);
      tick.checked = ticked(pane);
      write(row.querySelector("small")!, pane.word);
      write(row.querySelector("strong")!, placeName(terminal));
      write(row.querySelector("strong + span")!, [AGENTS[terminal.agent], which(pane)].filter(Boolean).join(", "));
    }
    for (const row of rows.values()) row.remove();
    const n = meant().length;
    write(submit, busy ? "Sending…" : n > 1 ? `Send to ${n}` : "Send");
    submit.disabled = busy || !n || !text.value.trim();
  }

  function add(pane: Pane): HTMLElement {
    const { id } = pane.terminal!;
    const row = make("label", "send-row"), tick = make("input"), names = make("span", "send-name"), mark = agentIcon(pane.agent);
    row.dataset.id = id;
    tick.type = "checkbox";
    tick.onchange = () => { chosen.set(id, tick.checked); refresh(); };
    names.append(make("strong"), " ", make("span"));
    mark.setAttribute("aria-hidden", "true");
    row.append(tick, mark, names, make("small"));
    list.append(row);
    return row;
  }

  /** Who did not get it, and why. The app also spares someone in the middle of typing. */
  function skippedWords(ids: string[]): string {
    return ids.map(id => {
      const pane = panes().find(one => one.terminal?.id === id), terminal = pane?.terminal;
      if (!terminal) return "One terminal was closed.";
      const why = refusal(terminal) ? "it has ended" : needsPerson(pane) ? "it needs you first"
        : terminal.draft ? "another prompt is still on its way" : pane.status === "waiting" ? "it waits for a limit"
        : "its input line is not free";
      const one = alike(pane).length ? ` (${which(pane)})` : "";
      return `${AGENTS[terminal.agent]} in ${placeName(terminal)}${one} was skipped: ${why}.`;
    }).join(" ");
  }

  async function send(): Promise<void> {
    if (submit.disabled) return;
    busy = true;
    write(result, "");
    refresh();
    try {
      const { sent, skipped } = await calls.send(meant(), text.value.trim());
      // The terminals have taken it for sending. One that cannot deliver it shows "Review draft".
      const words = sent.length === 1 ? "On its way to 1 agent." : `On its way to ${sent.length} agents.`;
      if (sent.length) text.value = "";
      if (skipped.length) write(result, (sent.length ? words + " " : "") + skippedWords(skipped));
      else { dialog.close(); done(words); }
    } catch (error) { write(result, uiError(error)); }
    busy = false;
    refresh();
  }

  wireDialog(dialog);
  el("send-form").addEventListener("submit", event => { event.preventDefault(); void send(); });
  submit.addEventListener("keydown", preventHeldActivation);
  text.addEventListener("input", () => { write(result, ""); refresh(); });
  text.addEventListener("keydown", event => {
    if (deliberateReturn(event) && (isWindows() ? event.ctrlKey : event.metaKey)) { event.preventDefault(); void send(); }
  });

  return { refresh, show() { chosen.clear(); write(result, ""); showDialog(dialog); refresh(); text.focus(); } };
}
