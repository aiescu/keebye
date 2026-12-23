// The sheet for everything new: who does it, where, on a screen or in the
// background, what, and how long it may go on. It remembers the last choices.

import { deliberateReturn, preventHeldActivation } from "./activation";
import { doers, type Member } from "./crew";
import { figure, type FigureId } from "./figures";
import { sayTalk, type Talk } from "./talk-key";
import { calls, type Agents, type Project } from "./terminal-calls";
import { describe, el, make, showDialog, wireDialog, write } from "./terminal-dom";
import { MOST } from "./terminal-layout";
import { PlanFields } from "./terminal-plan";
import { AGENTS, NO_PLAN, type Access, type Agent, type Limits, type Plan } from "./terminal-state";
import { isWindows } from "./platform";
import { uiError } from "./ui-error";

/** What to open. `project` is the id of a listed project, or "" for the home folder of a shell. */
export interface Wish { agent: Agent; crew?: FigureId; project: string; projectName: string; access: Access; prompt: string; plan: Plan; limits?: Limits | null }

interface Last { agent: Agent; folder: string; access: Access; keepGoing: boolean; repeats: number; background: boolean }
const LAST = "keebye.terminals.last";
const FIRST: Last = { agent: "claude", folder: "", access: "ask", keepGoing: false, repeats: 0, background: false };

export function readLast(): Last {
  try {
    const saved = JSON.parse(localStorage.getItem(LAST) ?? "{}") as Partial<Last>;
    return {
      agent: saved.agent && Object.keys(AGENTS).includes(saved.agent) ? saved.agent : FIRST.agent,
      folder: typeof saved.folder === "string" ? saved.folder : "",
      access: saved.access === "auto" ? "auto" : "ask",
      keepGoing: saved.keepGoing === true,
      repeats: Number.isInteger(saved.repeats) ? Math.min(50, Math.max(0, saved.repeats!)) : 0,
      background: saved.background === true,
    };
  } catch { return FIRST; }
}

function saveLast(last: Last): void {
  try { localStorage.setItem(LAST, JSON.stringify(last)); } catch { /* The next sheet starts plain. */ }
}

/** Remember what was picked on the start screen. What an agent may do is only chosen in the sheet. */
export const remember = (picked: Partial<Pick<Last, "agent" | "folder">>): void => saveLast({ ...readLast(), ...picked });

/** What this computer has: agents, projects, the crew, the key to speak with, and why nothing may open. */
export interface Offer { agents: Agents; projects: Project[]; crew: Member[]; /** Whether the app knows how to stop a run at a limit. */ limits: boolean; talk: Talk | null }

export const installed = (offer: Offer, agent: Agent): boolean => agent === "shell" || offer.agents[agent];

/** The agent and project one click opens: the last ones, or the first that exist. */
export function usual(offer: Offer): { agent: Agent; project: Project | undefined } {
  const last = readLast();
  const agent = ([last.agent, "claude", "codex", "shell"] as const).find(name => installed(offer, name))!;
  return { agent, project: offer.projects.find(p => p.detail === last.folder) ?? offer.projects[0] };
}

/** One entry for each project. Two with one name are told apart by their folder. */
export function projectOptions(projects: Project[]): HTMLOptionElement[] {
  const names = projects.map(p => p.name.toLowerCase());
  return projects.map(p => new Option(names.filter(name => name === p.name.toLowerCase()).length > 1 ? `${p.name} (${p.detail})` : p.name, p.id));
}

/** What a sheet starts with instead of the last choices. `folder` is a full path. */
export interface Preset { agent: Agent; folder: string; access: Access; prompt: string; /** How long it may go on. */ limits?: Limits | null }

export interface NewSheet {
  /** `opened` runs once the terminals from this showing of the sheet are open. `crew`: who should do it. */
  show(preset?: Preset, opened?: () => void, crew?: FigureId): void;
  refresh(): void;
}

export interface NewOwner {
  offer(): Offer;
  /** How many more terminals may open. */
  room(): number;
  /** Start them and answer with a sentence when something went wrong. */
  open(wish: Wish, count: number): Promise<string>;
  /** Keep a name and notes for one of the crew. Answers with a sentence when that did not work. */
  own(id: FigureId, name: string, note: string): Promise<string>;
  /** Whether tasks in the background can be given. */
  tasks(): boolean;
  /** Draft one. Nothing runs before the person has checked it. Answers with a sentence when there is no room for it. */
  draft(text: string, agent: "claude" | "codex", project: string, access: "read" | "edit"): string;
}

const TERMINAL = "A terminal can do anything you can do on this computer, including changing files outside the project.";
const EXAMPLE = "Fix the failing login test and tell me what was wrong.";
const TASK = "Nothing runs until you have checked the task and pressed Start.";

export function wireNewSheet(owner: NewOwner): NewSheet {
  const { offer, room, open } = owner;
  const dialog = el<HTMLDialogElement>("new-dialog"), form = el<HTMLFormElement>("new-form");
  const project = el<HTMLSelectElement>("new-project"), prompt = el<HTMLTextAreaElement>("new-prompt"), doer = el<HTMLSelectElement>("new-doer");
  const count = el<HTMLInputElement>("new-count"), submit = el<HTMLButtonElement>("new-submit");
  const browse = el<HTMLButtonElement>("new-browse"), crewBox = el("new-crew");
  const ownName = el<HTMLInputElement>("new-own-name"), ownNote = el<HTMLTextAreaElement>("new-own-note");
  const plan = new PlanFields(() => refresh(), () => prompt.value);
  el("new-plan").append(plan.root);
  const inputs = (name: string) => [...form.querySelectorAll<HTMLInputElement>(`input[name="${name}"]`)];
  const picked = (name: string) => inputs(name).find(input => input.checked)?.value;
  const pick = (name: string, value: string) => { for (const input of inputs(name)) input.checked = input.value === value; };
  let busy = false;

  const member = () => offer().crew.find(one => one.id === picked("agent"));
  const agent = () => (member() ? doer.value : picked("agent") ?? "shell") as Agent;
  const access = () => (member()?.onlyReads ? "read" : picked("access") ?? "ask") as Wish["access"];
  /** Set for a hand-over: the agent that waited stops once another one is at its work. */
  let whenOpened: (() => void) | undefined;
  const background = () => !whenOpened && !member() && agent() !== "shell" && owner.tasks() && picked("how") === "background";
  const chosen = () => offer().projects.find(p => p.id === project.value);
  const many = () => member() ? 1 : Math.min(room(), Math.max(1, Math.round(Number(count.value)) || 1));

  /** The members of the crew that can start, in front of the agents. */
  function fillCrew(): void {
    const ready = offer().crew.filter(one => doers(one, offer().agents).length), now = JSON.stringify(ready);
    if (crewBox.dataset.drawn === now) return;
    const before = picked("agent");
    crewBox.dataset.drawn = now;
    crewBox.hidden = !ready.length;
    crewBox.replaceChildren(...ready.map(one => {
      const label = make("label"), input = make("input"), card = make("span", "new-card"), picture = figure(one.id, "resting", "shelf");
      Object.assign(input, { type: "radio", name: "agent", value: one.id, checked: one.id === before });
      picture.setAttribute("aria-hidden", "true");
      card.append(picture, make("strong", "", one.name));
      describe(input, one.name);
      label.dataset.hover = one.job;
      label.append(input, card);
      return label;
    }));
    if (!picked("agent")) pick("agent", usual(offer()).agent);
  }

  function fillDoers(wanted: string = doer.value || readLast().agent): void {
    const one = member();
    if (!one) return;
    const able = doers(one, offer().agents), value = able.find(name => name === wanted) ?? able[0];
    doer.replaceChildren(...able.map(name => new Option(AGENTS[name], name)));
    doer.value = value ?? "";
  }

  let about = "";
  /** What its agent is told, for whoever wants to read it, and what the person adds. */
  function fillAbout(): void {
    const one = member();
    el("new-about").hidden = !one?.method;
    if (!one || about === one.id) return;
    about = one.id;
    ownName.value = one.name;
    ownNote.value = one.note;
    el("new-method").replaceChildren(...one.method.trim().split(/\n{2,}/).map(part => part.startsWith("#") ? make("h3", "", part.replace(/^#+ */, "")) : make("p", "", part)));
  }

  let own = Promise.resolve("");
  /** One after the other, so that a start waits for the words typed last. */
  function saveOwn(): Promise<string> {
    const id = member()?.id, name = ownName.value.trim(), note = ownNote.value.trim();
    return own = own.then(() => {
      const one = offer().crew.find(each => each.id === id);
      return !one || name === one.name && note === one.note.trim() ? "" : owner.own(one.id, name, note);
    });
  }

  /** With `value` null the person has to choose, because the folder in question is not in the list. */
  function fillProjects(value: string | null): void {
    const { projects } = offer(), home = agent() === "shell";
    project.replaceChildren(
      ...(home ? [new Option("Home folder", "")] : projects.length && value !== null ? [] : [new Option("Choose a folder", "")]),
      ...projectOptions(projects),
    );
    project.value = projects.some(p => p.id === value) ? value! : home || value === null ? "" : projects[0]?.id ?? "";
  }

  function refresh(): void {
    fillCrew();
    fillDoers();
    fillAbout();
    const { agents } = offer(), shell = agent() === "shell", left = room(), one = member(), task = background();
    for (const input of inputs("agent")) {
      if (crewBox.contains(input)) { input.disabled = busy; continue; }
      const here = installed(offer(), input.value as Agent);
      input.disabled = busy || !here;
      write(input.parentElement!.querySelector("small")!, here ? "" : "Not installed");
    }
    el("new-how").hidden = shell || !!one || !!whenOpened || !owner.tasks();
    write(el("new-how-hint"), task ? "You read its steps and its answer." : "You see its screen and can type.");
    el("new-with").hidden = !one;
    if (one) write(el("new-reads"), `${one.job}. ${one.onlyReads ? "Only reads" : "Edits files"}.`);
    el("new-access").hidden = shell || task || !!one?.onlyReads;
    el("new-task-access").hidden = !task;
    el("new-what").hidden = shell;
    prompt.maxLength = task ? 4000 : 16000;
    write(el("new-prompt-label"), task || one ? "What should get done?" : "First prompt");
    prompt.placeholder = one?.example ?? EXAMPLE;
    // With an agent the keyboard is still at "Who", and spoken words would go nowhere.
    const speak = el("new-speak");
    speak.hidden = !one;
    if (one) { sayTalk(speak, "Type it, or", offer().talk, "kbd"); prompt.setAttribute("aria-describedby", speak.id); } else prompt.removeAttribute("aria-describedby");
    el("new-optional").hidden = task;
    el("new-autonomous").hidden = shell || task;
    el("new-many").hidden = task || !!one;
    write(el("new-safety"), task ? TASK : TERMINAL);
    el("new-safety").hidden = !!one?.onlyReads;
    write(el("new-path"), chosen()?.detail ?? (shell ? "Your home folder" : "An agent needs a project folder."));
    plan.sync();
    count.max = String(left);
    if (document.activeElement !== count) count.value = String(many());
    el<HTMLButtonElement>("new-fewer").disabled = busy || many() <= 1;
    el<HTMLButtonElement>("new-another").disabled = busy || many() >= left;
    const n = many();
    write(submit, busy ? "Opening…" : task ? "Draft task" : one ? `Start ${one.name}` : n === 1 ? "Open terminal" : `Open ${n} terminals`);
    const blocked = agents.blocked ?? (left < 1 && !task ? `${MOST} terminals are open, which is the most at once. Close one first.` : "");
    write(el("new-blocked"), blocked);
    el("new-blocked").hidden = !blocked;
    submit.disabled = busy || !!blocked || (task ? !prompt.value.trim() : !shell && (!chosen() || plan.missing));
    browse.disabled = busy;
  }

  async function choose(): Promise<void> {
    write(el("new-error"), "");
    try {
      const picked = await calls.chooseProject();
      if (!picked) return;
      const { projects } = offer();
      if (!projects.some(p => p.id === picked.id)) projects.unshift(picked);
      fillProjects(picked.id);
      refresh();
    } catch (error) { write(el("new-error"), uiError(error)); }
  }

  async function start(): Promise<void> {
    if (busy || submit.disabled) return;
    write(el("new-error"), "");
    const last = readLast(), folder = chosen()?.detail ?? "", words = prompt.value.trim();
    if (background()) {
      const by = agent() as "claude" | "codex", problem = owner.draft(words, by, project.value, picked("task-access") === "edit" ? "edit" : "read");
      if (problem) return write(el("new-error"), problem);
      saveLast({ ...last, agent: by, folder, background: true });
    } else {
      const shell = agent() === "shell", one = member();
      const wish: Wish = {
        agent: agent(), ...(one && { crew: one.id }), project: project.value, projectName: chosen()?.name ?? "", access: shell ? "ask" : access(),
        prompt: shell ? "" : words, plan: shell ? NO_PLAN : plan.read(), limits: shell ? null : plan.readLimits(),
      };
      const n = many();
      busy = true;
      refresh();
      const problem = await saveOwn() || await open(wish, n);
      busy = false;
      refresh();
      if (problem) return write(el("new-error"), problem);
      whenOpened?.();
      // A member of the crew is asked for one job. The next sheet starts with the usual agent.
      saveLast(one ? { ...last, folder } : shell ? { ...last, agent: "shell", folder: folder || last.folder }
        : { agent: wish.agent, folder, access: wish.access as Access, keepGoing: wish.plan.keepGoing, repeats: plan.repeats, background: false });
    }
    prompt.value = "";
    dialog.close();
  }

  wireDialog(dialog);
  form.addEventListener("submit", event => { event.preventDefault(); void start(); });
  submit.addEventListener("keydown", preventHeldActivation);
  form.addEventListener("change", event => {
    const input = event.target as HTMLInputElement, who = input.name === "agent";
    if (who) { fillDoers(); fillProjects(project.value || (offer().projects.length ? "" : null)); }
    refresh();
    // After a click the next words are the job. With the arrows one still chooses.
    if (who && member() && !input.matches(":focus-visible")) prompt.focus();
  });
  prompt.addEventListener("input", refresh);
  form.addEventListener("keydown", event => {
    // Return adds a line in a text field. With Cmd or Ctrl it opens.
    if (deliberateReturn(event) && (isWindows() ? event.ctrlKey : event.metaKey)) { event.preventDefault(); void start(); }
  });
  for (const field of [ownName, ownNote]) field.addEventListener("change", () => void saveOwn().then(problem => { write(el("new-error"), problem); refresh(); }));
  browse.onclick = () => void choose();
  const step = (by: number) => { count.value = String(many() + by); refresh(); };
  el("new-fewer").onclick = () => step(-1);
  el("new-another").onclick = () => step(1);

  return {
    refresh: () => { if (dialog.open) { fillProjects(project.value || null); refresh(); } },
    show(preset, opened, crew) {
      whenOpened = opened;
      const last = readLast(), first = usual(offer());
      fillCrew();
      pick("agent", crew ?? preset?.agent ?? first.agent);
      // Only a member of the crew just reads.
      pick("access", preset ? preset.access === "auto" ? "auto" : "ask" : last.access);
      pick("how", (last.background || room() < 1) && !preset && !crew ? "background" : "terminal");
      pick("task-access", "read");
      fillDoers(preset?.agent);
      if (preset) fillProjects(offer().projects.find(p => p.detail === preset.folder)?.id ?? null);
      else fillProjects(first.agent === "shell" && !last.folder && !crew ? "" : first.project?.id ?? "");
      if (preset) prompt.value = preset.prompt;
      plan.offerLimits(offer().limits);
      plan.writeLimits(preset?.limits ?? null);
      plan.write({ ...NO_PLAN, keepGoing: last.keepGoing }, preset ? 0 : last.repeats);
      count.value = "1";
      write(el("new-error"), "");
      about = "";
      el<HTMLDetailsElement>("new-about").open = false;
      showDialog(dialog);
      refresh();
      // Who does it is settled, so the words that come next, typed or spoken, are the job.
      (crew ? prompt : inputs("agent").find(input => input.checked))?.focus();
    },
  };
}
