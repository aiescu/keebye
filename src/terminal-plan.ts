// Autonomous mode: the two switches, shared by a new terminal and a running
// one, and the panel that shows what the mode does and did.

import { limitWords, OWN_ROUNDS, type Crewed } from "./room-state";
import { calls, type Limits } from "./terminal-calls";
import { hover, make, popover, textButton, write } from "./terminal-dom";
import type { Pane } from "./terminal-pane";
import { AGENTS, clock, logWords, placeName, planned, planWords, stopWords, type Agent, type Plan, type Terminal } from "./terminal-state";
import { uiError } from "./ui-error";

/** What the app tells an agent after its limit has reset (autonomy.rs). "Continue now" sends the same, and the app knows it by these words. */
export const CONTINUE = "Continue exactly where you left off. Do not redo finished steps.";
export const MOST_REPEATS = 50;
const REPEATS = 3;
const HOURS = 8;

let serial = 0;

function numberField(name: string, most: number, value: string, placeholder = ""): HTMLInputElement {
  const field = make("input", name);
  Object.assign(field, { type: "number", min: "1", max: String(most), value, placeholder, inputMode: "numeric" });
  return field;
}

function labelled(text: string, field: HTMLInputElement, id: string): HTMLLabelElement {
  const label = make("label", "", text);
  field.id = label.htmlFor = id;
  return label;
}

function timesRow(text: string, field: HTMLInputElement, id: string): HTMLElement {
  const row = make("div", "plan-times");
  row.append(labelled(text, field, id), field);
  return row;
}

function switchRow(label: string, hint: string): { row: HTMLElement; input: HTMLInputElement; hint: HTMLElement } {
  const id = "plan-" + ++serial;
  const row = make("div", "plan-row"), copy = make("div"), name = make("label", "", label), note = make("p", "hint", hint);
  const input = make("input", "switch");
  input.type = "checkbox";
  input.id = name.htmlFor = id;
  input.setAttribute("role", "switch");
  note.id = id + "-hint";
  input.setAttribute("aria-describedby", note.id);
  copy.append(name, note);
  row.append(copy, input);
  return { row, input, hint: note };
}

export class PlanFields {
  readonly root = make("div", "plan-fields");
  private readonly going = switchRow("Keep going at the usage limit", "Waits for the reset, then tells the agent to continue.");
  private readonly again = switchRow("Send the prompt again", "Each time the agent has finished.");
  private readonly more = make("div", "plan-more");
  private readonly times = make("input");
  private readonly prompt = make("textarea");
  /** Something was typed that is not saved yet. */
  edited = false;
  private readonly until = switchRow("Work until", "A time, a number of prompts, or a check that passes.");
  private readonly limits = make("div", "plan-more plan-limits");
  private readonly hours = numberField("limit-hours", 72, String(HOURS));
  private readonly rounds = numberField("limit-rounds", MOST_REPEATS, "", String(OWN_ROUNDS));
  private readonly check = make("input", "limit-check");
  private readonly tell = make("input");

  /** With `firstPrompt` the prompt to repeat is the terminal's first one, and there is no second field. */
  constructor(private readonly changed: () => void, private readonly firstPrompt?: () => string) {
    const id = "plan-" + ++serial;
    this.times.type = "number";
    this.times.min = "1";
    this.times.max = String(MOST_REPEATS);
    this.times.value = String(REPEATS);
    this.times.id = id + "-times";
    const often = make("label", "", "How many more times");
    often.htmlFor = this.times.id;
    const line = make("div", "plan-times");
    line.append(often, this.times);
    this.more.append(line);
    if (!firstPrompt) {
      this.prompt.id = id + "-prompt";
      this.prompt.rows = 2;
      this.prompt.dir = "auto";
      this.prompt.maxLength = 16000;
      this.prompt.placeholder = "Run the tests and fix what fails.";
      const which = make("label", "", "Prompt");
      which.htmlFor = this.prompt.id;
      this.more.append(which, this.prompt);
    }
    this.check.type = "text";
    this.check.maxLength = 500;
    this.check.placeholder = "npm test";
    this.check.spellcheck = false;
    this.tell.type = "checkbox";
    const told = make("label", "plan-tell"), check = labelled("Check that has to pass", this.check, id + "-check");
    told.append(this.tell, "Give the agent the last lines of a failed check");
    this.limits.append(timesRow("Hours", this.hours, id + "-hours"), timesRow("Prompts from Keebye", this.rounds, id + "-rounds"), check, this.check,
      make("p", "hint", "Keebye runs this in the project folder, outside the agent's own safety rules."), told);
    this.until.row.classList.add("plan-until");
    this.until.row.hidden = true;
    this.root.append(this.going.row, this.again.row, this.more, this.until.row, this.limits);
    // A repeat can start the moment it is saved, so half a prompt is not.
    this.root.addEventListener("input", () => { this.edited = true; this.sync(); });
    this.root.addEventListener("change", () => this.commit());
    this.sync();
  }

  /** The prompt Keebye would send again. */
  private text(): string { return (this.firstPrompt ? this.firstPrompt() : this.prompt.value).trim(); }

  private commit(): void {
    const n = Math.round(Number(this.times.value));
    this.times.value = String(Math.min(MOST_REPEATS, Math.max(1, n || 1)));
    // Empty means no such limit.
    for (const field of [this.hours, this.rounds]) field.value = field.value.trim() && String(Math.min(Number(field.max), Math.max(1, Math.round(Number(field.value)) || 1)));
    this.edited = false;
    this.sync();
    this.changed();
  }

  /** A field that is taken off the page never says "change", and what was typed in it would be lost. */
  leave(): void { if (this.edited) this.commit(); }

  /** Repeating needs a prompt to repeat, and a finished one. Say so where the switch is. */
  sync(): void {
    const { missing } = this, writing = this.again.input.checked && this.edited && !this.firstPrompt;
    this.more.hidden = !this.again.input.checked;
    this.limits.hidden = this.until.row.hidden || !this.until.input.checked;
    this.tell.closest("label")!.hidden = !this.check.value.trim();
    write(this.again.hint, missing ? (this.firstPrompt ? "Write a first prompt to repeat it." : "Write the prompt to send.")
      : writing ? "Starts when you close this panel." : "Each time the agent has finished.");
    this.again.hint.toggleAttribute("data-missing", missing || writing);
  }

  get missing(): boolean { return this.again.input.checked && !this.text(); }
  get repeats(): number { return this.again.input.checked ? Number(this.times.value) : 0; }

  read(): Plan {
    const prompt = this.text();
    return {
      keepGoing: this.going.input.checked,
      repeat: this.again.input.checked && prompt ? { prompt, times: Number(this.times.value) } : null,
    };
  }

  /** Limits are offered when the app knows them. */
  offerLimits(on: boolean): void { this.until.row.hidden = !on; this.sync(); }
  readLimits(): Limits | null {
    if (this.limits.hidden) return null;
    const number = (field: HTMLInputElement) => Number(field.value) || null;
    return { hours: number(this.hours), rounds: number(this.rounds), check: this.check.value.trim() || null, tellAgent: this.tell.checked };
  }
  writeLimits(limits: Limits | null): void {
    this.until.input.checked = !!limits;
    this.hours.value = limits ? String(limits.hours ?? "") : String(HOURS);
    this.rounds.value = String(limits?.rounds ?? "");
    this.check.value = limits?.check ?? "";
    this.tell.checked = limits?.tellAgent ?? false;
    this.sync();
  }

  write(plan: Plan, repeats = plan.repeat?.times ?? 0): void {
    this.going.input.checked = plan.keepGoing;
    this.again.input.checked = repeats > 0;
    if (repeats) this.times.value = String(repeats);
    if (plan.repeat) this.prompt.value = plan.repeat.prompt;
    this.sync();
  }

  /** The prompt a switched-on repeat starts with, as long as none is written. */
  suggest(prompt: string): void { if (!this.prompt.value) this.prompt.value = prompt; }
  focus(): void { this.going.input.focus(); }
}

const sameLimits = (a: Limits | null, b: Limits | null): boolean =>
  a === b || !!a && !!b && a.hours === b.hours && a.rounds === b.rounds && a.check === b.check && a.tellAgent === b.tellAgent;

export interface PlanPanel { update(): void; close(): void }

export interface PlanOwner {
  saved(terminal: Terminal): void;
  closed(): void;
  /** The panel is gone, and what it held could not be saved. */
  notSaved(): void;
  /** The other agent, when it is installed and could take over. */
  other: Exclude<Agent, "shell"> | null;
  handOver(pane: Pane): void;
  /** Whether the app knows limits. */
  limits: boolean;
}

/** The panel that hangs from a pane's autonomous mode button. */
export function openPlanPanel(pane: Pane, owner: PlanOwner): PlanPanel {
  const panel = make("div", "term-popover plan-panel");
  panel.setAttribute("role", "dialog");
  const title = make("h2", "", "Autonomous mode");
  title.id = "plan-title";
  panel.setAttribute("aria-labelledby", title.id);
  const where = make("p", "plan-where", `${AGENTS[pane.agent]} in ${placeName(pane.terminal!)}`);
  const now = make("div", "plan-now"), nowText = make("p"), go = textButton("Continue now", "pill-button");
  now.append(nowText, go);
  if (owner.other) {
    const other = textButton("Continue with " + AGENTS[owner.other], "pill-button");
    hover(other, "Opens a new terminal for you to check and start. This one then stops going on by itself.");
    other.onclick = () => owner.handOver(pane);
    now.append(other);
  }
  const words = make("p", "plan-words");
  const status = make("p", "plan-status");
  status.setAttribute("role", "status");
  const heading = make("h3", "", "What it did"), log = make("ol", "plan-log");
  const fields = new PlanFields(() => void save());
  fields.write(pane.terminal!.plan);
  fields.suggest(pane.terminal!.prompt ?? "");
  fields.offerLimits(owner.limits);
  fields.writeLimits(pane.terminal!.limits ?? null);
  panel.append(title, where, now, fields.root, words, status, heading, log);

  function drawWords(): void {
    const { plan, repeats } = pane.terminal!, wanted = fields.read();
    const limits = limitWords({ limits: fields.readLimits(), endsAt: pane.terminal!.endsAt }, Date.now());
    const goes = planWords(wanted, wanted.repeat && plan.repeat && wanted.repeat.prompt === plan.repeat.prompt ? repeats : 0);
    write(words, !limits ? goes : planned(wanted) ? `${goes} ${limits}` : limits);
  }

  async function save(): Promise<void> {
    if (!pane.terminal) return;
    drawWords();
    // Nothing is saved that would silently leave the repeat out.
    if (fields.missing) return;
    try {
      const { id } = pane.terminal!, limits = fields.readLimits();
      const saved: Terminal & Crewed = await calls.plan(id, fields.read());
      owner.saved(saved);
      write(status, "");
      // The app forgets the limits with a plan that has nothing switched on.
      if (owner.limits && !sameLimits(saved.limits ?? null, limits)) {
        await calls.limits(id, limits).then(owner.saved, error => { write(status, uiError(error)); if (!panel.isConnected) owner.notSaved(); });
      }
    } catch {
      write(status, "Could not change autonomous mode. Try again.");
      if (!panel.isConnected) owner.notSaved();
    }
  }

  go.onclick = async () => {
    go.disabled = true;
    try {
      const { sent } = await calls.send([pane.terminal!.id], CONTINUE);
      write(status, sent.length ? "Told the agent to continue." : "Not sent. The agent has a question or half-typed text open.");
    } catch { write(status, "Could not reach the agent. Try again."); }
    go.disabled = false;
  };

  let repeating = false;
  function update(): void {
    const terminal = pane.terminal!, time = Date.now(), { phase } = terminal;
    const stopped = stopWords(phase);
    now.hidden = phase.state !== "waiting" && !stopped;
    now.dataset.status = phase.state;
    write(nowText, stopped ? [stopped, terminal.problem].filter(Boolean).join(" ") : (phase.state !== "waiting" ? "" : phase.until === null
      ? "At the usage limit. The reset time is not on the screen, so Keebye tries again after 30 minutes, then every hour."
      : `At the usage limit until ${clock(phase.until * 1000, time)}. Keebye continues then.`));
    // Waiting does not help there, so no word of what would happen after a wait.
    words.hidden = !!stopped;
    // The last repeat was sent, and its switch goes off.
    if (repeating && !terminal.plan.repeat && !fields.edited) fields.write(terminal.plan);
    repeating = !!terminal.plan.repeat;
    if (!fields.missing) drawWords();
    heading.hidden = log.hidden = !terminal.log.length;
    // Newest first: that is what one looks for in the morning.
    const lines = [...terminal.log].reverse().map(entry => clock(entry.at, time) + "\n" + logWords(entry, time));
    if (log.dataset.lines === lines.join("\n")) return;
    log.dataset.lines = lines.join("\n");
    log.replaceChildren(...lines.map(line => {
      const [at, what] = line.split("\n"), item = make("li");
      item.append(make("time", "", at), make("span", "", what));
      return item;
    }));
  }

  update();
  const close = popover(pane.planButton, panel, () => { fields.leave(); owner.closed(); });
  fields.focus();
  return { update, close };
}
