// The Factory while nothing is open: the crew on a large shelf, and below it,
// plainly, a terminal or a task in the background. One click starts either.

import { invoke } from "@tauri-apps/api/core";
import { preventHeldActivation } from "./activation";
import { formatHotkey } from "./custom-hotkey";
import type { Settings } from "./settings-types";
import { doers } from "./crew";
import { calls, type Project } from "./terminal-calls";
import { describe, el, hover, make, write } from "./terminal-dom";
import { installed, projectOptions, remember, usual, type Offer, type Wish } from "./terminal-new";
import { agentIcon } from "./terminal-pane";
import { AGENTS, NO_PLAN, type Agent } from "./terminal-state";
import { uiError } from "./ui-error";

/** What `factory_terminals.rs` answers a free account. */
const NEEDS_PRO = "Terminals need Keebye Pro.";
const ABOUT = "Open up to nine terminals, each in its own project.";

export interface EmptyOwner {
  offer(): Offer;
  /** Read agents, projects and the dictation key again. */
  load(): Promise<void>;
  /** Start one and answer with a sentence when something went wrong. */
  open(wish: Wish): Promise<string>;
  /** The sheet, with every choice there is. */
  more(): void;
  /** The draft of a task that runs in the background. */
  task(): void;
  /** Whether one may be given. */
  tasks(): boolean;
  /** The main window, where Keebye is set up. */
  back(): void;
  notice(text: string): void;
}

export interface Empty {
  /** Show what the offer says now. */
  draw(): void;
  /** Put the keyboard on the button that stands out. */
  focus(): void;
  loadKey(): Promise<void>;
}

export function wireEmpty(owner: EmptyOwner): Empty {
  const project = el<HTMLSelectElement>("empty-project"), browse = el<HTMLButtonElement>("empty-browse");
  const solve = el<HTMLButtonElement>("empty-solve"), more = el<HTMLButtonElement>("empty-more");
  const text = el("empty-text"), how = make("span", "empty-how"), key = make("span", "", "your dictation key");
  let listed = "", tap = false;

  const starters = (Object.keys(AGENTS) as Agent[]).map(agent => {
    const button = make("button", "empty-agent"), words = make("span"), why = make("small");
    button.type = "button";
    button.dataset.agent = agent;
    words.append(make("strong", "", AGENTS[agent]), why);
    button.append(agentIcon(agent), words);
    button.onclick = () => void start(agent);
    // The Return that ended the last terminal may still be held.
    button.addEventListener("keydown", preventHeldActivation);
    return { agent, button, why };
  });
  el("empty-agents").append(...starters.map(({ button }) => button));

  const chosen = (): Project | undefined => owner.offer().projects.find(p => p.id === project.value);

  function drawProjects(): void {
    const { projects } = owner.offer(), id = usual(owner.offer()).project?.id ?? "", now = JSON.stringify([id, projects]);
    if (now === listed) return;
    listed = now;
    project.replaceChildren(...projectOptions(projects));
    project.value = id;
    project.hidden = !projects.length;
    write(browse, projects.length ? "Browse…" : "Choose a folder…");
  }

  function drawStarters(): void {
    const first = usual(owner.offer()).agent, where = chosen();
    if (where) hover(project, where.detail);
    for (const { agent, button, why } of starters) {
      const here = installed(owner.offer(), agent);
      button.disabled = !here;
      button.toggleAttribute("data-usual", agent === first);
      write(why, here ? "" : "Not installed");
      if (!here) { button.removeAttribute("aria-label"); continue; }
      const name = where?.name ?? (agent === "shell" ? "your home folder" : "");
      describe(button, `Open ${AGENTS[agent]}` + (name && ` in ${name}`), agent === "shell" ? `Opens a plain terminal in ${name}`
        : where ? `Opens in ${name}. It asks before it changes a file.` : "Asks which folder to work in first");
    }
  }

  /** "Click one, hold Right ⌘ and speak." The key looks like the one on Home. */
  function drawAbout(): void {
    const [before, after] = tap ? ["Click one, tap ", " and speak, then tap again."] : ["Click one, hold ", " and speak."];
    if (text.textContent === `${ABOUT} ${before}${key.textContent}${after}`) return;
    how.replaceChildren(before, key, after);
    text.replaceChildren(ABOUT + " ", how);
  }

  async function choose(): Promise<Project | null> {
    const picked = await calls.chooseProject().catch(error => { owner.notice(uiError(error)); return null; });
    if (!picked) return null;
    const { projects } = owner.offer();
    if (!projects.some(p => p.id === picked.id)) projects.unshift(picked);
    remember({ folder: picked.detail });
    drawProjects();
    drawStarters();
    return picked;
  }

  async function start(agent: Agent): Promise<void> {
    const where = chosen() ?? (agent === "shell" ? null : await choose());
    if (agent !== "shell" && !where) return;
    // One click never gives more access than the agent's own default.
    const problem = await owner.open({ agent, project: where?.id ?? "", projectName: where?.name ?? "", access: "ask", prompt: "", plan: NO_PLAN });
    if (problem) owner.notice(problem);
    else remember({ agent });
  }

  project.onchange = () => {
    remember({ folder: chosen()!.detail });
    drawStarters();
  };
  browse.onclick = () => void choose();
  solve.onclick = () => void (owner.offer().agents.blocked === NEEDS_PRO
    ? calls.plans().catch(error => owner.notice(`Could not open Pro: ${uiError(error)}`))
    : owner.back());
  el("empty-task").onclick = () => owner.task();
  el("empty-task").addEventListener("keydown", preventHeldActivation);
  more.onclick = () => {
    const { blocked, claude, codex } = owner.offer().agents;
    if (blocked || (!claude && !codex)) void owner.load();
    else owner.more();
  };

  return {
    draw() {
      const { agents, crew } = owner.offer(), { blocked, claude, codex } = agents, none = !claude && !codex, pro = blocked === NEEDS_PRO;
      const helps = crew.some(member => doers(member, agents).length);
      el("term-empty").dataset.state = blocked ? "blocked" : none ? "none" : "ready";
      write(el("empty-title"), pro ? "The Factory is part of Pro" : blocked ? "The Factory is not ready yet" : none ? "No coding agent found"
        : helps ? "Who should help you?" : "Put your agents side by side");
      if (pro) write(text, `Coding agents work for you here, in up to nine terminals and in the background. They keep running when you close this window. Drafts for ChatGPT and Claude stay free.`);
      else if (blocked) write(text, blocked);
      else if (none) write(text, "Keebye found neither Claude Code nor Codex on this computer. Install one and check again, or open a plain shell.");
      else drawAbout();
      el("empty-choose").hidden = !!blocked;
      el("empty-task").hidden = none || !owner.tasks();
      solve.hidden = !blocked;
      write(solve, pro ? "See plans" : "Open Keebye");
      write(more, blocked || none ? "Check again" : "More options");
      hover(more, blocked || none ? "Looks again whether terminals can open" : "Access, a first prompt, autonomous mode and how many");
      drawProjects();
      drawStarters();
    },
    focus() { (solve.hidden ? starters.find(({ button }) => button.hasAttribute("data-usual"))!.button : solve).focus(); },
    async loadKey() {
      const settings = await invoke<Settings>("get_settings").catch(() => null);
      write(key, settings ? formatHotkey(settings) : "your dictation key");
      key.className = settings ? "keycap" : "";
      tap = settings?.dictation_mode === "tap";
    },
  };
}
