// One pane of the Terminals window: the slim header, the terminal, and what
// the pane asks or says about it.

import { appIcon, terminalIcon } from "./app-icons";
import { calls, type Size } from "./terminal-calls";
import { describe, hover, iconButton, keys, make, textButton, write } from "./terminal-dom";
import { Activity, AGENTS, placeName, plainTitle, planHint, planned, STATUS_HINT, statusLabel, statusOf, type Agent, type Status, type Terminal } from "./terminal-state";
import { inTurn, OutputOrder, TerminalView } from "./terminal-view";
import type { Place } from "./terminal-layout";

export interface PaneOwner {
  /** Something in the pane has the focus. */
  entered(pane: Pane): void;
  /** The terminal itself has the keyboard, or lost it. */
  keyboard(pane: Pane, on: boolean): void;
  enlarge(pane: Pane): void;
  openPlan(pane: Pane, anchor: HTMLElement): void;
  openMenu(pane: Pane, anchor: HTMLElement): void;
  close(pane: Pane): void;
  restart(pane: Pane): void;
  openLink(url: string): void;
  /** A link was clicked without the key that opens it. */
  hintLink(): void;
  failed(error: unknown): void;
}

export interface Look { fontSize: number; screenReader: boolean }

export const agentIcon = (agent: Agent): HTMLImageElement =>
  agent === "claude" ? appIcon("claude-code") : agent === "codex" ? appIcon("codex") : terminalIcon();

export class Pane {
  /** Null until the program has started. */
  terminal: Terminal | null = null;
  status: Status | "starting" = "starting";
  readonly root = make("section", "pane");
  readonly body = make("div", "pane-body");
  readonly view: TerminalView;
  readonly order: OutputOrder;
  readonly planButton = iconButton("loop", "Autonomous mode");
  readonly enlargeButton = iconButton("open-in-full", "Enlarge");
  readonly moreButton = iconButton("more", "More", "Open another like this, or have the output read to a screen reader");
  private activity = new Activity();
  private readonly name = make("strong");
  private readonly title = make("span", "pane-title");
  private readonly chip = make("span", "term-chip");
  private readonly closeButton = iconButton("close", "Close terminal", "Ends this terminal. Keebye asks once more while it runs.");
  /** What the program says it works on, if it says so. */
  work = "";
  /** From here on nothing that fails for this terminal is worth a sentence. */
  closing = false;
  private asking: HTMLElement | null = null;
  private ended: HTMLElement | null = null;
  private readonly input = inTurn<string>(data => this.call(id => calls.input(id, data)).catch(error => { if (this.terminal?.running) this.failed(error); }), (a, b) => a + b);
  private readonly resize = inTurn<Size>(size => this.call(id => calls.resize(id, size)), (_, last) => last);

  constructor(readonly agent: Agent, name: string, look: Look, private readonly owner: PaneOwner) {
    write(this.name, name);
    write(this.title, AGENTS[agent]);
    this.root.setAttribute("role", "group");
    this.root.append(this.header(), this.body);
    for (const button of [this.planButton, this.moreButton]) button.setAttribute("aria-expanded", "false");
    this.planButton.setAttribute("aria-haspopup", "dialog");
    this.moreButton.setAttribute("aria-haspopup", "menu");
    this.view = new TerminalView(this.body, {
      ...look,
      onInput: data => { this.activity.typed(Date.now()); this.input(data); },
      onResize: size => this.resize(size),
      onLink: url => owner.openLink(url),
      onLinkPress: () => owner.hintLink(),
      onSkipped: () => void this.attach(false),
    });
    this.order = new OutputOrder(data => { this.activity.output(Date.now()); this.view.write(data); }, () => void this.attach(false));
    this.root.addEventListener("focusin", () => owner.entered(this));
    this.view.host.addEventListener("focusin", () => owner.keyboard(this, true));
    this.view.host.addEventListener("focusout", () => owner.keyboard(this, false));
    this.refresh();
  }

  private header(): HTMLElement {
    const head = make("header", "pane-head");
    const names = make("div", "pane-names");
    names.append(this.name, this.title);
    const buttons = make("div", "pane-buttons");
    if (this.agent !== "shell") buttons.append(this.planButton);
    buttons.append(this.enlargeButton, this.moreButton, this.closeButton);
    head.append(agentIcon(this.agent), names, this.chip, buttons);
    this.planButton.onclick = () => this.owner.openPlan(this, this.planButton);
    this.enlargeButton.onclick = () => this.owner.enlarge(this);
    this.moreButton.onclick = () => this.owner.openMenu(this, this.moreButton);
    this.closeButton.onclick = () => this.askToClose();
    // A press on the bar goes to the terminal, as in every terminal app. The chip leads to what it talks about.
    head.addEventListener("mousedown", event => { if (!(event.target as Element).closest("button")) event.preventDefault(); });
    head.addEventListener("click", event => {
      const target = event.target as Element;
      if (target.closest("button")) return;
      if (target.closest(".term-chip") && ["waiting", "stopped"].includes(this.status)) this.planButton.click();
      else this.focus();
    });
    return head;
  }

  /** Every call names the terminal by its id. Before it has one there is nobody to call. */
  private failed(error: unknown): void {
    if (!this.closing) this.owner.failed(error);
  }

  private call(run: (id: string) => Promise<unknown>): Promise<unknown> {
    return this.terminal ? run(this.terminal.id) : Promise.resolve();
  }

  /** The app's newest word about this terminal. */
  update(terminal: Terminal): void {
    const first = !this.terminal;
    if (first) this.activity = new Activity(terminal.log[terminal.log.length - 1]?.what === "finished");
    this.terminal = terminal;
    // Someone clicked into the pane while its program was still starting.
    if (first && this.view.focused) this.owner.keyboard(this, true);
    this.refresh();
  }

  /** Read everything the app kept, then follow. */
  async attach(fresh: boolean): Promise<void> {
    if (!this.terminal) return;
    this.order.pause();
    try {
      const { seq, data } = await calls.attach(this.terminal.id);
      this.view.replay(data, fresh);
      this.order.attached(seq);
    } catch (error) { this.failed(error); }
  }

  /** Put the pane into the grid, or out of sight when it is on another page. */
  place(place: Place | null): void {
    this.root.hidden = !place;
    if (!place) return;
    this.root.style.gridArea = `${place.row + 1} / ${place.col + 1} / span ${place.rows} / span ${place.cols}`;
  }

  setCurrent(on: boolean): void { this.root.toggleAttribute("data-current", on); }

  setEnlarged(on: boolean): void {
    this.enlargeButton.querySelector(".glyph")!.className = "glyph " + (on ? "g-close-in-full" : "g-open-in-full");
    describe(this.enlargeButton, on ? "Show all terminals" : "Enlarge", `${on ? "Show all terminals again" : "Show only this terminal"} (${keys("Enter", true)})`);
  }

  /** Update the words in the header. Runs every second, so it writes only what changed. */
  refresh(now = Date.now()): void {
    const { terminal } = this;
    this.status = terminal ? statusOf(terminal, this.activity, now) : "starting";
    this.root.dataset.status = this.status;
    this.chip.dataset.status = this.status;
    const label = terminal ? statusLabel(terminal, this.status as Status, now) : "Starting";
    write(this.chip, label);
    this.chip.hidden = !label;
    hover(this.chip, STATUS_HINT[this.status]);
    if (terminal) {
      const place = placeName(terminal), title = plainTitle(terminal.title);
      write(this.name, place);
      // Codex calls its terminal like the folder. The name of the agent says more than the same word twice.
      this.work = title === place || title === AGENTS[terminal.agent] ? "" : title;
      write(this.title, this.work || AGENTS[terminal.agent]);
      hover(this.name, terminal.project || "Your home folder");
      hover(this.title, this.title.textContent!);
      const on = planned(terminal.plan);
      this.planButton.toggleAttribute("data-on", on);
      describe(this.planButton, "Autonomous mode, " + (on ? "on" : "off"), planHint(terminal.plan, terminal.repeats));
    }
    const label2 = [AGENTS[this.agent] + " in " + this.name.textContent, label].filter(Boolean).join(", ");
    if (this.root.getAttribute("aria-label") !== label2) this.root.setAttribute("aria-label", label2);
    this.showEnded(this.status === "ended");
  }

  focus(): void {
    if (this.asking) this.asking.querySelector("button")!.focus();
    else this.view.focus();
  }

  /** The first control of the header, where F6 goes. */
  focusHeader(): void { this.root.querySelector<HTMLElement>(".pane-buttons button")!.focus(); }

  /** A running program is ended only after a second, differently worded click. */
  askToClose(): void {
    if (!this.terminal?.running) return this.owner.close(this);
    if (this.asking) return this.asking.querySelector("button")!.focus();
    const box = this.asking = make("div", "pane-ask");
    box.setAttribute("role", "alertdialog");
    const text = make("p", "", this.agent === "shell" ? "End this shell and everything that runs in it?"
      : `End ${AGENTS[this.agent]} in ${placeName(this.terminal)}?` + (this.status === "working" ? " It is still working." : ""));
    text.id = "ask-" + this.terminal.id;
    box.setAttribute("aria-labelledby", text.id);
    const keep = textButton("Keep it", "pill-button"), end = textButton("End terminal", "pill-button danger");
    const settle = () => { box.remove(); this.asking = null; };
    keep.onclick = () => { settle(); this.focus(); };
    // The keyboard waits in the terminal, so the next one gets it once this one is gone.
    end.onclick = () => { settle(); this.view.focus(); this.owner.close(this); };
    box.onkeydown = event => { if (event.key === "Escape") { event.preventDefault(); keep.click(); } };
    box.append(text, keep, end);
    this.body.append(box);
    keep.focus();
  }

  private showEnded(on: boolean): void {
    if (on === !!this.ended) return;
    if (!on) { this.ended!.remove(); this.ended = null; return; }
    if (this.asking?.contains(document.activeElement)) this.view.focus();
    this.asking?.remove();
    this.asking = null;
    const bar = this.ended = make("div", "pane-ended");
    const code = this.terminal!.exitCode;
    const again = textButton("Start again", "pill-button"), remove = textButton("Remove");
    hover(again, "Start the same program in the same folder");
    again.onclick = () => this.owner.restart(this);
    remove.onclick = () => this.owner.close(this);
    bar.append(make("p", "", AGENTS[this.agent] + " has ended" + (code ? ` with code ${code}.` : ".")), again, remove);
    this.root.append(bar);
  }

  dispose(): void {
    this.closing = true;
    this.view.dispose();
    this.root.remove();
  }
}
