// The list at the left of the Factory: every run in one place, by what it
// needs. A row keeps its button while it moves, so a press or the keyboard on
// it is never lost.

import { describe, hover, make, textButton, write } from "./terminal-dom";
import { glide } from "./motion";
import { figure, setFigure } from "./figures";
import { agentIcon } from "./terminal-pane";
import { calm, sections, stateTitle, type Run, type Shown } from "./room-state";

export interface ListOwner {
  /** Show the run in the panes. */
  open(run: Run): void;
  /** The last row went away under the keyboard. */
  lost(): void;
}

export interface RunList {
  draw(runs: Run[], current: string | null): void;
  /** Put the keyboard on the row in use, or on the first. */
  focus(): boolean;
  /** Bring the row in use into view again, as after the window has changed its size. */
  follow(): void;
}

/** So many chats stand there before one asks for the rest. */
const CHATS = 8;

interface Row { button: HTMLButtonElement; mark: HTMLElement; name: HTMLElement; project: HTMLElement; line: HTMLElement; drawn: string; shown?: Shown; run: Run }

export function wireList(box: HTMLElement, owner: ListOwner): RunList {
  const rows = new Map<string, Row>(), parts = new Map<string, { root: HTMLElement; title: HTMLElement; list: HTMLElement }>();
  /** The one row that Tab reaches. The arrows go on from there. */
  let stop: HTMLButtonElement | null = null;
  /** The row that was last brought into view. */
  let followed: string | null = null;
  const buttons = () => [...box.querySelectorAll<HTMLButtonElement>("button:is(.run, .run-more)")];
  /** Where the list is only marks, the chats at rest are not among them, and the keyboard passes them by. */
  const seen = (button: HTMLButtonElement) => getComputedStyle(button).display !== "none";
  let allChats = false;
  const more = textButton("", "run-more");
  more.onclick = () => { allChats = !allChats; draw(...last); };
  let last: Parameters<typeof draw> = [[], null];

  function rowFor(run: Run): Row {
    let row = rows.get(run.key);
    if (row) { row.run = run; return row; }
    const button = make("button", "run"), text = make("span", "run-text"), top = make("span", "run-top");
    const made: Row = { button, mark: make("span", "run-mark"), name: make("span", "run-name"), project: make("span", "run-project"), line: make("span", "run-line"), drawn: "", run };
    button.type = "button";
    button.dataset.run = run.key;
    // The words of the agent or of the person. Hebrew and Arabic start at the right.
    made.name.dir = made.line.dir = "auto";
    top.append(made.name, made.project);
    text.append(top, made.line);
    button.append(made.mark, text);
    button.onclick = () => owner.open(made.run);
    rows.set(run.key, row = made);
    return row;
  }

  function fill(row: Row, title: string, current: boolean): void {
    const { run, button } = row, shown = row.shown = calm(row.shown, run, Date.now());
    const talks = run.kind === "chat", mark = talks ? "chat" : run.agent ?? "task";
    if (row.mark.dataset.of !== mark) {
      row.mark.dataset.of = button.dataset.kind = mark;
      row.mark.replaceChildren(talks ? figure(run.state, "row") : run.agent ? agentIcon(run.agent) : make("span", "glyph g-notes"));
      // The row says it all in words.
      row.mark.firstElementChild!.setAttribute("aria-hidden", "true");
    }
    if (talks) { button.dataset.state = run.state; setFigure(row.mark.firstElementChild as HTMLElement, run.state); }
    if (current) button.setAttribute("aria-current", "true"); else button.removeAttribute("aria-current");
    const says = JSON.stringify([run.name, run.project, title, shown.line, run.keys]);
    if (says === row.drawn) return;
    row.drawn = says;
    write(row.name, run.name);
    write(row.project, run.project);
    write(row.line, shown.line);
    row.line.hidden = !shown.line;
    const label = `${run.name}${run.project ? " in " + run.project : ""}. ${title}${shown.line ? ": " + shown.line : ""}`;
    describe(button, label, run.keys ? `${label} (${run.keys})` : label);
  }

  function partFor(state: string, title: string) {
    let part = parts.get(state);
    if (part) return part;
    const root = make("section"), head = make("h2", "", title), list = make("div");
    root.dataset.state = state;
    head.id = "runs-" + state;
    root.setAttribute("aria-labelledby", head.id);
    root.append(head, list);
    parts.set(state, part = { root, title: head, list });
    return part;
  }

  const put = (parent: HTMLElement, child: HTMLElement, at: number) => { if (parent.children[at] !== child) parent.insertBefore(child, parent.children[at] ?? null); };

  function draw(runs: Run[], current: string | null): void {
    last = [runs, current];
    const held = box.contains(document.activeElement) ? document.activeElement as HTMLButtonElement : null;
    const at = held ? buttons().indexOf(held) : -1;
    const order = [...rows.keys()], place = (run: Run) => { const i = order.indexOf(run.key); return i < 0 ? order.length : i; };
    // The chats stand as they come, the newest first. Everything else stays where it was.
    const chats = runs.filter(run => run.kind === "chat"), list = runs.filter(run => run.kind !== "chat").sort((a, b) => place(a) - place(b));
    const near = chats.filter((run, i) => i < CHATS || run.state !== "resting" || run.key === current), few = chats.length > near.length;
    const keys = new Set(runs.map(run => run.key));
    for (const [key, row] of rows) if (!keys.has(key)) { row.button.remove(); rows.delete(key); }
    const shown = [...(chats.length ? [{ state: "chats", title: "Chats", runs: allChats ? chats : near }] : []), ...sections(list)], settle = glide(buttons, row => row);
    for (const [state, part] of parts) if (!shown.some(one => one.state === state)) part.root.remove();
    shown.forEach((one, i) => {
      const part = partFor(one.state, one.title);
      put(box, part.root, i);
      one.runs.forEach((run, j) => {
        const row = rowFor(run);
        fill(row, run.kind === "chat" ? stateTitle(run.state) : one.title, run.key === current);
        put(part.list, row.button, j);
      });
      for (const extra of [...part.list.children].slice(one.runs.length)) if (extra !== more) extra.remove();
      if (one.state !== "chats") return;
      if (!few) return more.remove();
      write(more, allChats ? "Show fewer" : `Show ${chats.length - near.length} more`);
      hover(more, allChats ? "Only the newest chats" : "The older chats");
      if (more.parentNode !== part.list) part.list.append(more);
    });
    settle();
    const all = buttons();
    // Only when it changes: someone may have scrolled the list to press another row.
    if (followed !== current) { followed = current; rows.get(current ?? "")?.button.scrollIntoView?.({ block: "nearest" }); }
    if (!stop?.isConnected || !box.contains(stop) || !seen(stop)) stop = all.find(button => button.getAttribute("aria-current")) ?? all.find(seen) ?? null;
    for (const button of all) button.tabIndex = button === stop ? 0 : -1;
    if (!held || document.activeElement === held && seen(held)) return;
    // Moved, the row takes the keyboard along. Gone, the one that stands there now has it.
    const next = held.isConnected && seen(held) ? held : all.slice(at).find(seen) ?? all.reverse().find(seen);
    if (next) move(next); else owner.lost();
  }

  function move(button: HTMLButtonElement): void {
    if (stop) stop.tabIndex = -1;
    stop = button;
    stop.tabIndex = 0;
    stop.focus();
  }

  box.addEventListener("focusin", event => { const button = (event.target as Element).closest<HTMLButtonElement>("button:is(.run, .run-more)"); if (button && button !== stop) { if (stop) stop.tabIndex = -1; stop = button; stop.tabIndex = 0; } });
  box.addEventListener("keydown", event => {
    if (event.metaKey || event.ctrlKey || event.altKey || event.shiftKey) return;
    const all = buttons().filter(seen), at = all.indexOf(document.activeElement as HTMLButtonElement);
    const to = { ArrowDown: at + 1, ArrowUp: at - 1, Home: 0, End: all.length - 1 }[event.key];
    if (to === undefined || at < 0) return;
    event.preventDefault();
    if (all[to]) move(all[to]);
  });

  return { draw, follow() { followed = null; }, focus() { stop?.focus(); return !!stop && document.activeElement === stop; } };
}
