// A pane without a terminal: a task in the background, or the draft of one.
// The frame is the one around a terminal. What stands in it is drawn by
// tasks.ts, and closing it ends nothing.

import { describe, hover, iconButton, keys, make, write } from "./terminal-dom";
import type { Place } from "./terminal-layout";
import { agentIcon } from "./terminal-pane";
import type { Run, RunState } from "./room-state";

export interface TaskPaneOwner {
  /** The keyboard came into this pane. */
  entered(pane: TaskPane): void;
  enlarge(pane: TaskPane): void;
  /** Take it off the screen. Its task goes on. */
  close(pane: TaskPane): void;
}

/** The words and colors a terminal has for the same thing. */
const CHIP: Record<RunState, [status: string, label: string, hint: string]> = {
  needs_you: ["needs", "Needs you", "It goes on when you have answered"],
  ready: ["finished", "Ready", "There is a result to look at"],
  working: ["working", "Working", "The agent is working"],
  waiting: ["waiting", "Waiting", "Waits for your usage limit and then goes on by itself"],
  resting: ["ready", "Resting", "Nothing goes on here now"],
};

export class TaskPane {
  readonly root = make("section", "pane task");
  readonly body = make("div", "task-body");
  readonly enlargeButton = iconButton("open-in-full", "Enlarge");
  private readonly mark = make("span", "pane-mark");
  private readonly name = make("strong");
  private readonly title = make("span", "pane-title");
  private readonly chip = make("span", "term-chip");
  /** Whether the list has had it. One that goes after that is gone for good. */
  known = false;

  /** `key` is the one of its row in the list. */
  constructor(readonly key: string, owner: TaskPaneOwner) {
    this.root.setAttribute("role", "group");
    this.root.dataset.task = key;
    this.body.tabIndex = -1;
    const head = make("header", "pane-head"), names = make("div", "pane-names"), buttons = make("div", "pane-buttons");
    const close = iconButton("close", "Close", "Takes it off the screen. A task goes on, and the list still has it.");
    names.append(this.name, this.title);
    this.body.append(make("p", "hint", "One moment…"));
    buttons.append(this.enlargeButton, close);
    head.append(this.mark, names, this.chip, buttons);
    this.root.append(head, this.body);
    this.enlargeButton.onclick = () => owner.enlarge(this);
    close.onclick = () => owner.close(this);
    this.root.addEventListener("focusin", () => owner.entered(this));
    head.addEventListener("mousedown", event => { if (!(event.target as Element).closest("button")) event.preventDefault(); });
    head.addEventListener("click", event => { if (!(event.target as Element).closest("button")) this.focus(); });
  }

  /** What the list says about it. Null: the empty page for a new task. */
  update(run: Run | null): void {
    if (run) this.known = true;
    const [status, label, hint] = CHIP[run?.state ?? "resting"], mark = run?.agent ?? "task";
    if (this.mark.dataset.of !== mark) {
      this.mark.dataset.of = mark;
      const picture = run?.agent ? agentIcon(run.agent) : make("span", "glyph g-notes");
      picture.setAttribute("aria-hidden", "true");
      this.mark.replaceChildren(picture);
    }
    this.root.dataset.status = this.chip.dataset.status = status;
    write(this.name, run?.project || "New task");
    write(this.title, run?.project ? run.name : "");
    hover(this.title, run?.name ?? "");
    write(this.chip, label);
    hover(this.chip, hint);
    // Words that nobody has sent yet are in no state.
    this.chip.hidden = !run || run.id === "draft" && run.state === "resting";
    const says = run ? `Task in the background: ${run.name}${run.project ? " in " + run.project : ""}, ${label}` : "New task in the background";
    if (this.root.getAttribute("aria-label") !== says) this.root.setAttribute("aria-label", says);
  }

  place(place: Place | null): void {
    this.root.hidden = !place;
    if (place) this.root.style.gridArea = `${place.row + 1} / ${place.col + 1} / span ${place.rows} / span ${place.cols}`;
  }

  setCurrent(on: boolean): void { this.root.toggleAttribute("data-current", on); }

  setEnlarged(on: boolean): void {
    this.enlargeButton.querySelector(".glyph")!.className = "glyph " + (on ? "g-close-in-full" : "g-open-in-full");
    describe(this.enlargeButton, on ? "Show all" : "Enlarge", `${on ? "Show all panes again" : "Show only this pane"} (${keys("Enter", true)})`);
  }

  /** The field that waits for words, or else the text, where the arrows scroll. */
  focus(): void {
    const field = [...this.body.querySelectorAll<HTMLElement>('[data-role="answer"], textarea')].find(one => !one.closest("[hidden]"));
    (field ?? this.body).focus({ preventScroll: true });
  }

  /** The first control of the header, where F6 goes. */
  focusHeader(): void { this.root.querySelector<HTMLElement>(".pane-buttons button")!.focus(); }

  dispose(): void { this.root.remove(); }
}
