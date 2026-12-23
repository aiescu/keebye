// The sheet for new terminals: which agent, where, what it may do, and how
// many at once. It remembers the last choices.

import { deliberateReturn, preventHeldActivation } from "./activation";
import { calls, type Agents, type Project } from "./terminal-calls";
import { el, showDialog, wireDialog, write } from "./terminal-dom";
import { MOST } from "./terminal-layout";
import { PlanFields } from "./terminal-plan";
import { AGENTS, NO_PLAN, type Access, type Agent, type Plan } from "./terminal-state";
import { isWindows } from "./platform";
import { uiError } from "./ui-error";

/** What to open. `project` is the id of a listed project, or "" for the home folder of a shell. */
export interface Wish { agent: Agent; project: string; projectName: string; access: Access; prompt: string; plan: Plan }

interface Last { agent: Agent; folder: string; access: Access; keepGoing: boolean; repeats: number }
const LAST = "keebye.terminals.last";
const FIRST: Last = { agent: "claude", folder: "", access: "ask", keepGoing: false, repeats: 0 };

export function readLast(): Last {
  try {
    const saved = JSON.parse(localStorage.getItem(LAST) ?? "{}") as Partial<Last>;
    return {
      agent: saved.agent && Object.keys(AGENTS).includes(saved.agent) ? saved.agent : FIRST.agent,
      folder: typeof saved.folder === "string" ? saved.folder : "",
      access: saved.access === "auto" ? "auto" : "ask",
      keepGoing: saved.keepGoing === true,
      repeats: Number.isInteger(saved.repeats) ? Math.min(50, Math.max(0, saved.repeats!)) : 0,
    };
  } catch { return FIRST; }
}

function saveLast(last: Last): void {
  try { localStorage.setItem(LAST, JSON.stringify(last)); } catch { /* The next sheet starts plain. */ }
}

/** Remember what was picked on the start screen. What an agent may do is only chosen in the sheet. */
export const remember = (picked: Partial<Pick<Last, "agent" | "folder">>): void => saveLast({ ...readLast(), ...picked });

/** What this computer has: agents, projects, and why nothing may open. */
export interface Offer { agents: Agents; projects: Project[] }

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
export interface Preset { agent: Agent; folder: string; access: Access; prompt: string }

/** `opened` runs once the terminals from this showing of the sheet are open. */
export interface NewSheet { show(preset?: Preset, opened?: () => void): void; refresh(): void }

/** `open` starts them and answers with a sentence when something went wrong. */
export function wireNewSheet(offer: () => Offer, room: () => number, open: (wish: Wish, count: number) => Promise<string>): NewSheet {
  const dialog = el<HTMLDialogElement>("new-dialog"), form = el<HTMLFormElement>("new-form");
  const project = el<HTMLSelectElement>("new-project"), prompt = el<HTMLTextAreaElement>("new-prompt");
  const count = el<HTMLInputElement>("new-count"), submit = el<HTMLButtonElement>("new-submit");
  const browse = el<HTMLButtonElement>("new-browse");
  const plan = new PlanFields(() => refresh(), () => prompt.value);
  el("new-plan").append(plan.root);
  const agentInputs = [...form.querySelectorAll<HTMLInputElement>('input[name="agent"]')];
  const accessInputs = [...form.querySelectorAll<HTMLInputElement>('input[name="access"]')];
  let busy = false;

  const agent = () => (agentInputs.find(input => input.checked)?.value ?? "shell") as Agent;
  const access = () => (accessInputs.find(input => input.checked)?.value ?? "ask") as Access;
  const chosen = () => offer().projects.find(p => p.id === project.value);
  const many = () => Math.min(room(), Math.max(1, Math.round(Number(count.value)) || 1));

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
    const { agents } = offer(), shell = agent() === "shell", left = room();
    for (const input of agentInputs) {
      const here = installed(offer(), input.value as Agent);
      input.disabled = busy || !here;
      write(input.parentElement!.querySelector("small")!, here ? "" : "Not installed");
    }
    for (const node of form.querySelectorAll<HTMLElement>(".agent-only")) node.hidden = shell;
    write(el("new-path"), chosen()?.detail ?? (shell ? "Your home folder" : "An agent needs a project folder."));
    plan.sync();
    count.max = String(left);
    if (document.activeElement !== count) count.value = String(many());
    el<HTMLButtonElement>("new-fewer").disabled = busy || many() <= 1;
    el<HTMLButtonElement>("new-another").disabled = busy || many() >= left;
    const n = many();
    write(submit, busy ? "Opening…" : n === 1 ? "Open terminal" : `Open ${n} terminals`);
    const blocked = agents.blocked ?? (left < 1 ? `${MOST} terminals are open, which is the most at once. Close one first.` : "");
    write(el("new-blocked"), blocked);
    el("new-blocked").hidden = !blocked;
    submit.disabled = busy || !!blocked || (!shell && (!chosen() || plan.missing));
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

  let whenOpened: (() => void) | undefined;
  async function start(): Promise<void> {
    if (busy || submit.disabled) return;
    const shell = agent() === "shell";
    const wish: Wish = {
      agent: agent(), project: project.value, projectName: chosen()?.name ?? "", access: shell ? "ask" : access(),
      prompt: shell ? "" : prompt.value.trim(), plan: shell ? NO_PLAN : plan.read(),
    };
    const n = many();
    busy = true;
    write(el("new-error"), "");
    refresh();
    const problem = await open(wish, n);
    busy = false;
    refresh();
    if (problem) return write(el("new-error"), problem);
    whenOpened?.();
    const last = readLast();
    saveLast(shell ? { ...last, agent: "shell", folder: chosen()?.detail ?? last.folder }
      : { agent: wish.agent, folder: chosen()?.detail ?? "", access: wish.access, keepGoing: wish.plan.keepGoing, repeats: plan.repeats });
    prompt.value = "";
    dialog.close();
  }

  wireDialog(dialog);
  form.addEventListener("submit", event => { event.preventDefault(); void start(); });
  submit.addEventListener("keydown", preventHeldActivation);
  form.addEventListener("change", event => {
    if (agentInputs.includes(event.target as HTMLInputElement)) fillProjects(project.value || (offer().projects.length ? "" : null));
    refresh();
  });
  prompt.addEventListener("input", refresh);
  form.addEventListener("keydown", event => {
    // Return adds a line in a text field. With Cmd or Ctrl it opens.
    if (deliberateReturn(event) && (isWindows() ? event.ctrlKey : event.metaKey)) { event.preventDefault(); void start(); }
  });
  browse.onclick = () => void choose();
  const step = (by: number) => { count.value = String(many() + by); refresh(); };
  el("new-fewer").onclick = () => step(-1);
  el("new-another").onclick = () => step(1);

  return {
    refresh: () => { if (dialog.open) { fillProjects(project.value || null); refresh(); } },
    show(preset, opened) {
      whenOpened = opened;
      const last = readLast(), first = usual(offer());
      // Only a member of the crew just reads, and this sheet starts none.
      const start = preset?.agent ?? first.agent, may = preset ? preset.access === "auto" ? "auto" : "ask" : last.access;
      for (const input of agentInputs) input.checked = input.value === start;
      for (const input of accessInputs) input.checked = input.value === may;
      if (preset) fillProjects(offer().projects.find(p => p.detail === preset.folder)?.id ?? null);
      else fillProjects(first.agent === "shell" && !last.folder ? "" : first.project?.id ?? "");
      if (preset) prompt.value = preset.prompt;
      plan.write({ ...NO_PLAN, keepGoing: last.keepGoing }, preset ? 0 : last.repeats);
      count.value = "1";
      write(el("new-error"), "");
      showDialog(dialog);
      refresh();
      agentInputs.find(input => input.checked)?.focus();
    },
  };
}
