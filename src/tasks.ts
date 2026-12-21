// The AI Factory page of the dashboard: hand a task to AI Factory by voice
// or by typing, check it on a card, start it on the user's Claude Code or
// Codex, and follow it, live, in the task list below.
//
// The contract is `docs/voice-tasks.md`. The Rust commands may be missing (an
// older build) or may reject (no agent installed, tasks not offered), so every
// call here is expected to fail and says so in the page instead of leaving a
// button that does nothing.
//
// Three rules shape this file:
//
//   * Nothing runs without a click on "Start task". Composing only asks
//     AI Factory to word the task. A task that would do more than the user's
//     limit (`task_autonomy_cap`) needs a second, differently worded click.
//   * Replies are matched to the request that asked. Each kind of read has a
//     generation counter; a reply from an older generation is dropped, so a
//     slow answer can never replace a newer card or list.
//   * What the user typed is theirs. Re-rendering after a settings save or a
//     list refresh never rewrites a field with text in it.

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { Autonomy, EasyTask, Settings } from "./settings-types";
import { factoryKeys } from "./custom-hotkey";
import { uiError } from "./ui-error";
import { AGENT_NAMES as SHARED_AGENT_NAMES, FACTORY_AGENTS, supportedTargets } from "./targets";

export interface Project { id: string; name: string }

/** The compose response, plus Keebye's own project `hint`. */
export interface Draft {
  draft_id: string;
  project: Project | null;
  /** Who would do it ("Claude Code", "Codex"). Null: AI Factory could not
   * pick, and it cannot start. */
  specialist?: string | null;
  task: string;
  label: string;
  autonomy: Autonomy;
  question: string | null;
  hint?: string | null;
}

/** One step of what an agent did, from `tasks_activity`. */
export interface ActivityLine {
  seq: number;
  at: string;
  kind: "say" | "run" | "output" | "edit" | "read" | "search" | "plan" | "error" | "info";
  title: string;
  detail: string | null;
}
export interface ActivityPage { lines: ActivityLine[]; next: number; running: boolean }

export type JobState = "queued" | "running" | "needs_you" | "done" | "failed" | "cancelled";

export interface Job {
  id: string;
  label: string;
  project: string;
  task: string;
  state: JobState;
  question: string | null;
  summary: string | null;
  updated_at: string;
}

type Apply = (mutate: (settings: Settings) => void) => Promise<boolean>;

const AUTONOMY: Record<Autonomy, string> = {
  read: "Read only",
  edit: "Edit files",
  edit_pr: "Edit and commit",
};
const RANK: Record<string, number> = { read: 0, edit: 1, edit_pr: 2 };
/** A level this build does not know counts as the highest: it must be confirmed. */
const rank = (level: string): number => RANK[level] ?? 3;
export const autonomyLabel = (level: string): string =>
  AUTONOMY[level as Autonomy] ?? "More than Keebye knows how to describe";
export const aboveCap = (level: string, cap: string): boolean => rank(level) > rank(cap);

const STATE: Record<JobState, { label: string; icon: string }> = {
  queued: { label: "Queued", icon: "" },
  running: { label: "Running", icon: "" },
  needs_you: { label: "Needs you", icon: "?" },
  done: { label: "Done", icon: "✓" },
  failed: { label: "Failed", icon: "!" },
  cancelled: { label: "Cancelled", icon: "×" },
};
const ACTIVE: JobState[] = ["queued", "running", "needs_you"];
/** How often an open, active feed asks for new lines. */
export const ACTIVITY_POLL_MS = 800;
/** Most lines kept on screen per feed; older ones scroll away for good. */
const MAX_FEED_NODES = 500;
/** How close to the bottom still counts as following the feed, in pixels. */
const STICK_SLACK = 24;
const MAX_EASY = 12;
/** Shown for a draft AI Factory composed without picking who does it. */
const NO_SPECIALIST = "AI Factory could not pick Claude Code or Codex for this, so it cannot be started. Reword the task and compose it again.";
/** Shown for a task that waits with no question: a plan to approve. */
const APPROVE_IN_FACTORY = "Approve the plan where the agent runs. It cannot be answered from here.";
const AGENT_NAMES: Record<string, string> = { ...SHARED_AGENT_NAMES, auto: "Automatic" };
/** How long a "Sent to …" notice and its card highlight stay. */
export const ROUTED_NOTICE_MS = 4000;

/** What `supported_targets` answers: where voice commands and tasks work. */
export type { SupportedTargets } from "./targets";

/** Whether AI Factory said outright that nobody fits this draft. */
const noSpecialist = (draft: Draft | null | undefined): boolean => !!draft && draft.specialist === null;

/** What a Free account's refusal (`entitlements::NEEDS_PRO` wording) says here. */
export const NEEDS_PRO_TEXT = "AI Factory is part of Pro. Unlock it to run tasks on Claude Code or Codex.";
/** Whether the backend refused because the account is not Pro. Shows the page's upsell. */
function needsPro(error: unknown): boolean {
  const refused = /needs Keebye Pro/i.test(String(error instanceof Error ? error.message : error));
  if (refused) { const banner = document.getElementById("factory-locked"); if (banner) banner.hidden = false; }
  return refused;
}

/** A missing or blocked command is not something the user can act on by name. */
function taskError(error: unknown): string {
  if (needsPro(error)) return NEEDS_PRO_TEXT;
  const message = String(error instanceof Error ? error.message : error);
  if (/^(Command )?[\w|:.-]+ not (found|allowed)\b/.test(message)) {
    console.error("Keebye tasks command unavailable", error);
    return "Tasks are not available in this version of Keebye.";
  }
  return uiError(error);
}

export function relativeTime(iso: string, now = Date.now()): string {
  const then = Date.parse(iso);
  if (Number.isNaN(then)) return "";
  const minutes = Math.floor((now - then) / 60000);
  if (minutes < 1) return "Just now";
  if (minutes < 60) return `${minutes} min ago`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `${hours} h ago`;
  const days = Math.floor(hours / 24);
  if (days === 1) return "Yesterday";
  if (days < 7) return `${days} days ago`;
  return new Date(then).toLocaleDateString(undefined, { month: "short", day: "numeric" });
}

const sameEasy = (a: EasyTask, b: EasyTask): boolean =>
  a.label === b.label && a.task === b.task && (a.project ?? null) === (b.project ?? null) && a.autonomy === b.autonomy;

function make<K extends keyof HTMLElementTagNameMap>(tag: K, className = "", text = ""): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text) node.textContent = text;
  return node;
}

export function createTasks(apply: Apply) {
  const el = <T extends HTMLElement = HTMLElement>(id: string) => document.getElementById(id) as T;
  const go = (tab: string) => { const button = el<HTMLButtonElement>(`tab-${tab}`); button?.click(); };

  let settings: Settings | null = null;

  // --- Whether tasks can be used at all ------------------------------------

  type Availability =
    | { kind: "loading" }
    | { kind: "ok" }
    | { kind: "down"; message: string };
  let availability: Availability = { kind: "loading" };
  let statusGeneration = 0;
  let projects: Project[] = [];
  let projectsGeneration = 0;

  const turnedOn = (): boolean => !!settings && settings.factory_target && settings.factory_tasks;

  async function refreshStatus(showLoading = false): Promise<void> {
    const generation = ++statusGeneration;
    if (!turnedOn()) { availability = { kind: "loading" }; renderStart(); return; }
    // Keep a working page on screen while re-checking; only a first look or an
    // explicit "Check again" shows the placeholder.
    if (showLoading || availability.kind === "loading") { availability = { kind: "loading" }; renderStart(); }
    try {
      const status = await invoke<{ available: boolean; name: string | null }>("tasks_status");
      if (generation !== statusGeneration) return;
      availability = status?.available
        ? { kind: "ok" }
        : { kind: "down", message: status?.name
          ? `${status.name} is running but does not take tasks yet. Update it, then check again.`
          : "AI Factory found neither Claude Code nor Codex on this Mac. Install one, then check again." };
    } catch (e) {
      if (generation !== statusGeneration) return;
      availability = { kind: "down", message: `Tasks are not ready: ${taskError(e)}` };
    }
    renderStart();
    if (availability.kind === "ok") void refreshProjects();
  }

  async function refreshProjects(): Promise<void> {
    const generation = ++projectsGeneration;
    try {
      const list = await invoke<Project[]>("tasks_projects");
      if (generation !== projectsGeneration || !Array.isArray(list)) return;
      projects = list.filter(p => p && typeof p.id === "string");
    } catch (e) {
      // The card still works with the project AI Factory picked; it reports a
      // missing project itself when the task is started.
      if (generation !== projectsGeneration) return;
      console.error("Keebye could not list AI Factory projects", taskError(e));
    }
    renderProjectOptions();
    renderEasy();
    renderCard();
  }

  function renderStart(): void {
    const hasCard = card.phase !== "empty";
    const off = !turnedOn();
    const state = hasCard ? "ready" : !settings ? "loading" : off ? "off"
      : availability.kind === "ok" ? "ready" : availability.kind;
    el("start-tasks").dataset.state = state;
    el("start-loading").hidden = state !== "loading";
    el("start-workspace").hidden = state !== "ready";
    el("start-notice").hidden = state !== "off" && state !== "down";
    if (state === "off" && settings) {
      el("start-notice-text").textContent = !settings.factory_target
        ? "Tasks go to AI Factory, and Send to AI Factory is turned off."
        : "Voice tasks are turned off.";
      el("start-notice-action").textContent = !settings.factory_target
        ? "Turn on Send to AI Factory and voice tasks" : "Turn on voice tasks";
    } else if (state === "down" && availability.kind === "down") {
      el("start-notice-text").textContent = availability.message;
      el("start-notice-action").textContent = "Check again";
    }
  }

  // --- The task card --------------------------------------------------------

  interface Card {
    phase: "empty" | "composing" | "ready" | "failed" | "starting";
    /** The words sent to compose; an answer to a question is added to them. */
    source: string;
    draft: Draft | null;
    preset: EasyTask | null;
    /** True after the first click on a task that goes beyond the limit. */
    armed: boolean;
    /** What this code last wrote into the task field, to tell edits apart. */
    written: string;
    projectChosen: boolean;
  }
  const emptyCard = (): Card => ({ phase: "empty", source: "", draft: null, preset: null, armed: false, written: "", projectChosen: false });
  let card = emptyCard();
  let cardGeneration = 0;
  type Tone = "ok" | "error" | "warn" | "";
  let cardStatus: { text: string; tone: Tone; link: boolean } = { text: "", tone: "", link: false };

  const say = (text: string, error = false, link = false, tone: Tone = error ? "error" : "") => { cardStatus = { text, tone, link }; };

  function findProject(value: string | null | undefined): Project | undefined {
    if (!value) return undefined;
    const wanted = value.trim().toLowerCase();
    return projects.find(p => p.id === value) ?? projects.find(p => (p.name ?? "").toLowerCase() === wanted);
  }

  /** An easy task's own project, then AI Factory's pick, then Keebye's hint. */
  function preselectedProject(): string {
    return findProject(card.preset?.project)?.id ?? card.draft?.project?.id ?? findProject(card.draft?.hint)?.id ?? "";
  }

  function fillOptions(select: HTMLSelectElement, first: string, extra: Project | null, value: string): void {
    const options = [new Option(first, "")];
    const list = extra && !projects.some(p => p.id === extra.id) ? [extra, ...projects] : projects;
    for (const project of list) options.push(new Option(project.name || project.id, project.id));
    select.replaceChildren(...options);
    select.value = list.some(p => p.id === value) ? value : "";
  }

  function renderProjectOptions(): void {
    const select = el<HTMLSelectElement>("task-project");
    const value = card.projectChosen ? select.value : preselectedProject();
    fillOptions(select, "Choose a project…", card.draft?.project ?? null, value);
    const form = el<HTMLSelectElement>("easy-project");
    const kept = form.value;
    fillOptions(form, "Let AI Factory choose", kept && !findProject(kept) ? { id: kept, name: kept } : null, kept);
  }

  function writeTask(text: string): void {
    const field = el<HTMLTextAreaElement>("task-text");
    // Leave the field alone once the user has changed it.
    if (card.written === "" || field.value === card.written) field.value = text;
    card.written = text;
  }

  function renderCard(): void {
    const { phase, draft, preset } = card;
    const busy = phase === "composing" || phase === "starting";
    const box = el("task-card");
    box.dataset.state = phase;
    box.setAttribute("aria-busy", String(busy));
    el("task-card-empty").hidden = phase !== "empty";
    el("task-card-body").hidden = phase === "empty";

    const label = draft?.label ?? preset?.label ?? "";
    el("task-card-label").textContent = label;
    el("task-card-label").hidden = phase === "empty" || !label;

    const level = draft?.autonomy ?? preset?.autonomy ?? null;
    const cap = settings?.task_autonomy_cap ?? "read";
    const beyond = level !== null && aboveCap(level, cap);
    const autonomy = el("task-autonomy");
    autonomy.textContent = level === null ? "…" : autonomyLabel(level);
    autonomy.dataset.beyond = String(beyond);
    autonomy.dataset.level = level ?? "";
    const agent = el("task-card-agent");
    agent.textContent = agentLabel(draft, phase);
    agent.dataset.missing = String(noSpecialist(draft));
    if (beyond) autonomy.append(make("span", "beyond-note", `Beyond your limit (${autonomyLabel(cap)})`));

    const select = el<HTMLSelectElement>("task-project");
    select.disabled = phase === "starting";
    const unchosen = phase === "ready" && select.value === "";
    select.dataset.empty = String(unchosen);
    el("task-project-hint").hidden = !unchosen;
    el("task-project-hint").textContent = select.options.length > 1
      ? "Choose the project this task is for."
      : "No project chosen. AI Factory will say if it needs one.";

    const question = phase === "ready" ? draft?.question ?? null : null;
    el("task-question").hidden = !question;
    el("task-question-text").textContent = question ?? "";

    const start = el<HTMLButtonElement>("task-start");
    // A draft with nobody to do it cannot be started; AI Factory refuses it.
    start.disabled = busy || (phase === "ready" && noSpecialist(draft));
    start.dataset.confirm = String(card.armed);
    start.textContent = phase === "composing" ? "Composing…" : phase === "starting" ? "Starting…"
      : phase === "failed" ? "Try again"
      : card.armed ? "Start anyway: this goes beyond your limit" : "Start task";
    el<HTMLButtonElement>("task-discard").disabled = phase === "starting";
    el<HTMLTextAreaElement>("task-text").disabled = phase === "starting";
    el<HTMLButtonElement>("task-compose").disabled = phase === "composing";

    const status = el("task-status");
    status.textContent = cardStatus.text;
    if (cardStatus.text && cardStatus.tone) status.dataset.tone = cardStatus.tone;
    else delete status.dataset.tone;
    el("task-view-tasks").hidden = !cardStatus.link;
    renderStart();
  }

  /** Who the card's task runs on, in words. */
  function agentLabel(draft: Draft | null, phase: Card["phase"]): string {
    if (draft?.specialist) return AGENT_NAMES[draft.specialist.toLowerCase()] ?? draft.specialist;
    if (noSpecialist(draft)) return "No agent available";
    if (phase === "composing") return "…";
    const choice = settings?.task_agent ?? "auto";
    return choice === "auto" ? "Claude Code or Codex" : AGENT_NAMES[choice] ?? choice;
  }

  /** The AI Factory gesture as keycaps on Start, or why there is none. */
  function renderShortcut(): void {
    const keys = el("start-shortcut");
    const note = el("start-shortcut-note");
    if (!keys || !note || !settings) return;
    const usable = settings.factory_target && settings.hotkey !== "Custom";
    keys.hidden = !usable;
    if (usable) {
      const [modifier, hotkey] = factoryKeys(settings);
      keys.replaceChildren(make("kbd", "", modifier), make("span", "plus", "+"), make("kbd", "", hotkey));
      keys.setAttribute("aria-label", `${modifier} plus ${hotkey}`);
    } else keys.replaceChildren();
    note.textContent = !settings.factory_target ? "Turn on Send to AI Factory in Integrations → AI Factory to speak tasks with your hotkey."
      : settings.hotkey === "Custom" ? "Speaking a task needs one of the preset hotkeys. You can still type it here."
      : "Hold both keys anywhere on your Mac and say the task.";
    renderTalkHelp(usable);
  }

  /** The spoken-commands card on Start: the same keycaps as the hero. */
  // Held here: the fallback wording takes the keycaps out of the page.
  let talkKeys: HTMLElement | null = null;
  function renderTalkHelp(usable: boolean): void {
    const keys = talkKeys ??= el("talk-help-keys");
    const text = el("talk-help-hold-text");
    if (!keys || !text || !settings) return;
    if (usable) {
      const [modifier, hotkey] = factoryKeys(settings);
      keys.replaceChildren(make("kbd", "", modifier), make("span", "plus", "+"), make("kbd", "", hotkey));
      keys.setAttribute("aria-label", `${modifier} plus ${hotkey}`);
      text.replaceChildren("Hold ", keys, " and say a task.");
    } else {
      text.replaceChildren(!settings.factory_target ? "Turn on Send to AI Factory in Integrations → AI Factory, then hold your keys and say a task."
        : "Type a task above. Speaking one needs a preset hotkey.");
    }
    el("talk-help-commands").hidden = !(settings.voice_commands ?? false);
  }

  // --- Works with -----------------------------------------------------------

  /** The agents AI Factory runs and the terminals it types into, as chips; hidden without the command. */
  async function refreshTargets(): Promise<void> {
    const panel = el("works-with");
    const targets = await supportedTargets();
    // An older backend has no such command: the panel stays hidden, quietly.
    if (!targets) { panel.hidden = true; return; }
    const offered = new Set(targets.agents.map(id => id.toLowerCase()));
    const agentsList = FACTORY_AGENTS.filter(id => offered.has(id)).map(id => AGENT_NAMES[id]);
    const fill = (list: string[], id: string) => {
      el(id).replaceChildren(...list.map(name => make("li", "chip target-chip", name)));
      el(`${id}-group`).hidden = list.length === 0;
    };
    fill(agentsList, "works-with-agents");
    fill(targets.terminals, "works-with-terminals");
    panel.hidden = agentsList.length === 0 && targets.terminals.length === 0;
  }

  /** Put a draft on the card. `source` is what composing it was asked with. */
  function adopt(draft: Draft, source: string, preset: EasyTask | null): void {
    card = { ...card, phase: "ready", source, draft, preset, armed: false };
    writeTask(draft.task);
    el<HTMLInputElement>("task-answer").value = "";
    renderProjectOptions();
    if (noSpecialist(draft)) say(NO_SPECIALIST, false, false, "warn");
    else say(draft.question ? "AI Factory has a question. Answer it, or start the task as it is." : "Ready. Check it, then start.");
    renderCard();
  }

  async function compose(text: string, preset: EasyTask | null, from: "input" | "card"): Promise<void> {
    const source = text.trim();
    if (!source) {
      say("Say or type what should get done first.", true);
      renderCard();
      el(from === "input" ? "task-input" : "task-text").focus();
      return;
    }
    const generation = ++cardGeneration;
    const fresh = from === "input" || preset !== card.preset || card.phase === "empty";
    card = { ...(fresh ? emptyCard() : card), phase: "composing", source, draft: null, preset, armed: false };
    if (fresh) { el<HTMLTextAreaElement>("task-text").value = ""; writeTask(preset?.task ?? source); }
    renderProjectOptions();
    say("Composing your task…");
    renderCard();
    el("task-card").scrollIntoView?.({ block: "nearest" });
    try {
      const draft = await invoke<Draft>("tasks_compose", { text: source });
      if (generation !== cardGeneration) return;
      if (!draft || typeof draft.draft_id !== "string") throw "AI Factory sent back something Keebye could not read.";
      const input = el<HTMLTextAreaElement>("task-input");
      if (from === "input" && input.value.trim() === source) input.value = "";
      adopt(draft, source, preset);
    } catch (e) {
      if (generation !== cardGeneration) return;
      card.phase = "failed";
      if (needsPro(e)) say(NEEDS_PRO_TEXT, false, false, "warn");
      else say(`Could not compose the task: ${taskError(e)}`, true);
      renderCard();
    }
  }

  function discard(): void {
    ++cardGeneration;
    card = emptyCard();
    el<HTMLTextAreaElement>("task-text").value = "";
    el<HTMLInputElement>("task-answer").value = "";
    say("");
    renderProjectOptions();
    renderCard();
  }

  async function start(event: MouseEvent): Promise<void> {
    const text = el<HTMLTextAreaElement>("task-text").value.trim();
    if (card.phase === "failed") { await compose(text, card.preset, "card"); return; }
    const draft = card.draft;
    if (card.phase !== "ready" || !draft || noSpecialist(draft)) return;
    const select = el<HTMLSelectElement>("task-project");
    if (!text) { say("Write the task first.", true); renderCard(); el("task-text").focus(); return; }
    if (!select.value && select.options.length > 1) {
      say("Choose a project first.", true); renderCard(); select.focus(); return;
    }
    const cap = settings?.task_autonomy_cap ?? "read";
    if (aboveCap(draft.autonomy, cap)) {
      if (!card.armed) {
        card.armed = true;
        say(`This task may: ${autonomyLabel(draft.autonomy).toLowerCase()}. Your limit is: ${autonomyLabel(cap).toLowerCase()}. Press again to start it anyway.`, false, false, "warn");
        renderCard();
        return;
      }
      // The second half of a double-click is not a second decision.
      if (event.detail > 1) return;
    }
    const generation = ++cardGeneration;
    card.phase = "starting";
    say("Starting…");
    renderCard();
    const args: { draftId: string; projectId?: string; task?: string; confirmed?: boolean } = { draftId: draft.draft_id };
    // Rust checks the limit too and refuses an unconfirmed start above it.
    if (card.armed) args.confirmed = true;
    if (select.value) args.projectId = select.value;
    if (text !== draft.task) args.task = text;
    try {
      const started = await invoke<{ job_id: string; label: string }>("tasks_start", args);
      void refreshJobs();
      if (generation !== cardGeneration) return;
      card = emptyCard();
      el<HTMLTextAreaElement>("task-text").value = "";
      say(`Started${started?.label ? `: ${started.label}` : ""}. Follow it below.`, false, true, "ok");
      renderProjectOptions();
    } catch (e) {
      if (generation !== cardGeneration) return;
      card.phase = "ready";
      card.armed = false;
      if (needsPro(e)) say(NEEDS_PRO_TEXT, false, false, "warn");
      else say(`Could not start the task: ${taskError(e)}`, true);
    }
    renderCard();
  }

  function answer(): void {
    const field = el<HTMLInputElement>("task-answer");
    const reply = field.value.trim();
    const question = card.draft?.question;
    if (card.phase !== "ready" || !question) return;
    if (!reply) { field.focus(); return; }
    // The answer changes what the task is, so AI Factory's new wording
    // replaces the text on the card.
    card.written = el<HTMLTextAreaElement>("task-text").value;
    void compose(`${card.source}\n\nQuestion: ${question}\nAnswer: ${reply}`, card.preset, "card");
  }

  // --- Easy start ------------------------------------------------------------

  let editorOpen = false;
  let editing: { index: number; original: EasyTask } | null = null;
  let easyBusy = false;

  const easyTasks = (): EasyTask[] => settings?.easy_start_tasks ?? [];
  const easyStatus = (text: string, error = false) => {
    el("easy-status").textContent = text;
    el("easy-status").dataset.tone = error ? "error" : "ok";
  };

  function locate(list: EasyTask[], target: { index: number; original: EasyTask }): number {
    if (list[target.index] && sameEasy(list[target.index], target.original)) return target.index;
    const matches = list.flatMap((task, i) => sameEasy(task, target.original) ? [i] : []);
    if (matches.length !== 1) throw new Error("This easy task changed elsewhere. Pick it again to edit it.");
    return matches[0];
  }

  async function saveEasy(mutate: (list: EasyTask[]) => void): Promise<boolean> {
    easyBusy = true; renderEasyControls(); easyStatus("Saving…");
    let detail = "Could not save. Your changes are kept here; try again.";
    let unchanged = false;
    try {
      const saved = await apply(next => {
        const before = next.easy_start_tasks ?? [];
        const list = [...before];
        try { mutate(list); } catch (error) { detail = String(error instanceof Error ? error.message : error); throw error; }
        unchanged = list.length === before.length && list.every((task, i) => sameEasy(task, before[i]));
        next.easy_start_tasks = list;
      }) || unchanged;
      easyStatus(saved ? "Saved" : detail, !saved);
      return saved;
    } finally { easyBusy = false; renderEasyControls(); }
  }

  function renderEasyControls(): void {
    const toggle = el<HTMLButtonElement>("easy-edit");
    toggle.textContent = editorOpen ? "Done" : easyTasks().length === 0 ? "Add" : "Edit";
    toggle.setAttribute("aria-expanded", String(editorOpen));
    el("easy-editor").hidden = !editorOpen;
    el("easy-form-heading").textContent = editing ? "Change this easy task" : "Add an easy task";
    el("easy-save").textContent = editing ? "Save task" : "Add task";
    el("easy-cancel").hidden = !editing;
    el<HTMLButtonElement>("easy-save").disabled = easyBusy;
    for (const button of el("easy-manage").querySelectorAll<HTMLButtonElement>("button")) button.disabled = easyBusy;
  }

  function loadEasyForm(task: EasyTask | null): void {
    el<HTMLInputElement>("easy-label").value = task?.label ?? "";
    el<HTMLTextAreaElement>("easy-task").value = task?.task ?? "";
    el<HTMLSelectElement>("easy-autonomy").value = task?.autonomy ?? "read";
    const project = el<HTMLSelectElement>("easy-project");
    const value = task?.project ?? "";
    if (value && ![...project.options].some(option => option.value === value)) project.add(new Option(value, value));
    project.value = value;
  }

  function renderEasy(): void {
    const tasks = easyTasks();
    el("easy-empty").hidden = tasks.length > 0;
    el("easy-list").replaceChildren(...tasks.map(task => {
      const button = make("button", "easy-button");
      button.type = "button";
      const project = findProject(task.project)?.name;
      button.append(make("strong", "", task.label), make("span", "", [autonomyLabel(task.autonomy), project].filter(Boolean).join(" · ")));
      button.title = task.task;
      button.addEventListener("click", () => void compose(task.task, task, "card"));
      return button;
    }));
    el("easy-manage").replaceChildren(...tasks.map((task, index) => {
      const row = make("li");
      const copy = make("div", "easy-manage-copy");
      copy.append(make("strong", "", task.label), make("p", "", task.task));
      const actions = make("div", "row");
      const edit = make("button", "quiet", "Change");
      edit.type = "button";
      edit.setAttribute("aria-label", `Change easy task ${task.label}`);
      edit.addEventListener("click", () => {
        editing = { index, original: { ...task } };
        loadEasyForm(task); renderEasyControls(); easyStatus("");
        el("easy-label").focus();
      });
      const remove = make("button", "quiet danger", "Delete");
      remove.type = "button";
      remove.setAttribute("aria-label", `Delete easy task ${task.label}`);
      remove.addEventListener("click", () => {
        const target = { index, original: { ...task } };
        void saveEasy(list => { list.splice(locate(list, target), 1); }).then(saved => {
          if (!saved) return;
          if (editing) { editing = null; loadEasyForm(null); }
          easyStatus("Deleted"); renderEasyControls();
        });
      });
      actions.append(edit, remove);
      row.append(copy, actions);
      return row;
    }));
    renderEasyControls();
  }

  function submitEasy(): void {
    if (easyBusy) return;
    const draft: EasyTask = {
      label: el<HTMLInputElement>("easy-label").value.trim(),
      task: el<HTMLTextAreaElement>("easy-task").value.trim(),
      project: el<HTMLSelectElement>("easy-project").value || null,
      autonomy: el<HTMLSelectElement>("easy-autonomy").value as Autonomy,
    };
    if (!draft.label) { easyStatus("Give the button a name.", true); el("easy-label").focus(); return; }
    if (!draft.task) { easyStatus("Write what the task asks for.", true); el("easy-task").focus(); return; }
    const target = editing;
    void saveEasy(list => {
      if (target) { list[locate(list, target)] = draft; return; }
      if (list.length >= MAX_EASY) throw new Error(`You can keep up to ${MAX_EASY} easy tasks. Delete one first.`);
      list.push(draft);
    }).then(saved => {
      if (!saved) return;
      editing = null; loadEasyForm(null); renderEasyControls();
      el("easy-label").focus();
    });
  }

  // --- The Tasks list ---------------------------------------------------------

  let jobs: Job[] | null = null;
  let jobsError: string | null = null;
  let jobsGeneration = 0;
  let renderedJobs = "";
  const answers = new Map<string, string>();
  const confirming = new Set<string>();
  const working = new Set<string>();
  const rowErrors = new Map<string, string>();

  // --- Live activity ----------------------------------------------------------
  //
  // An expanded card shows what its agent is doing. The feed's DOM outlives
  // the row rebuilds below (it is moved into each new row), so scroll position,
  // open command outputs and lines already read survive a list refresh.

  interface Feed {
    node: HTMLElement;
    log: HTMLElement;
    title: HTMLElement;
    latest: HTMLButtonElement;
    empty: HTMLElement;
    /** The `since` of the next request. */
    next: number;
    fetches: number;
    inFlight: boolean;
    /** Read once more after the job settled; nothing more will come. */
    final: boolean;
    /** The command rejected for this job: the feed is hidden. */
    failed: boolean;
    /** The user is at the bottom, so new lines scroll into view. */
    stuck: boolean;
    top: number;
    /** The output box of the last command, for the output lines after it. */
    lastRun: HTMLDetailsElement | null;
  }
  const feeds = new Map<string, Feed>();
  /** The user's own open/closed choice per job; otherwise running is open. */
  const opened = new Map<string, boolean>();
  /** No `tasks_activity` in this backend: show no feeds at all. */
  let activityMissing = false;
  let pollTimer: ReturnType<typeof setTimeout> | null = null;

  /** The job a spoken sentence was just sent to, highlighted for a moment. */
  let routed: string | null = null;
  let routedTimer: ReturnType<typeof setTimeout> | null = null;
  let toastTimer: ReturnType<typeof setTimeout> | null = null;
  /** Bring the routed card into view once, on the first render that has it. */
  let scrollToRouted = false;
  const jobNode = (id: string): HTMLElement | undefined =>
    [...el("tasks-list").children].find((node): node is HTMLElement => node instanceof HTMLElement && node.dataset.job === id);

  const isOpen = (job: Job): boolean => opened.get(job.id) ?? job.state === "running";
  const active = (job: Job): boolean => ACTIVE.includes(job.state);
  const feedShown = (job: Job): boolean => !activityMissing && !feeds.get(job.id)?.failed;

  function wantsActivity(job: Job): boolean {
    if (!turnedOn() || !feedShown(job) || !isOpen(job) || el("panel-factory")?.hidden) return false;
    const feed = feeds.get(job.id);
    return active(job) || !feed?.final;
  }

  function feedFor(id: string): Feed {
    let feed = feeds.get(id);
    if (feed) return feed;
    const node = make("section", "activity");
    node.id = `activity-${id}`;
    const bar = make("div", "activity-bar");
    const title = make("span", "activity-title");
    const latest = make("button", "activity-latest", "Jump to latest");
    latest.type = "button"; latest.hidden = true;
    bar.append(title, latest);
    const log = make("div", "activity-log");
    log.setAttribute("role", "log");
    log.tabIndex = 0;
    const empty = make("p", "activity-empty", "Waiting for the first step…");
    log.append(empty);
    node.append(bar, log);
    node.hidden = true; // Until the first reply: an older backend shows nothing.
    feed = { node, log, title, latest, empty, next: 0, fetches: 0, inFlight: false, final: false, failed: false, stuck: true, top: 0, lastRun: null };
    const current = feed;
    log.addEventListener("scroll", () => {
      current.stuck = log.scrollTop + log.clientHeight >= log.scrollHeight - STICK_SLACK;
      current.top = log.scrollTop;
      if (current.stuck) latest.hidden = true;
    });
    latest.addEventListener("click", () => { current.stuck = true; latest.hidden = true; log.scrollTop = log.scrollHeight; });
    feeds.set(id, feed);
    return feed;
  }

  /** The diff of an edit: `-` lines red, `+` lines green. */
  function diffBlock(text: string): HTMLElement {
    const pre = make("pre", "act-diff");
    for (const line of text.split("\n")) {
      const tone = line.startsWith("+") ? "add" : line.startsWith("-") ? "del" : line.startsWith("@@") ? "hunk" : "ctx";
      pre.append(make("span", `diff-${tone}`, line || " "));
    }
    return pre;
  }

  function lineNode(feed: Feed, line: ActivityLine): HTMLElement | null {
    const detail = line.detail ?? "";
    switch (line.kind) {
      case "run": {
        const box = make("details", "act act-run");
        const summary = make("summary");
        summary.append(make("span", "act-prompt", "$"), make("code", "", line.title));
        const out = make("pre", "act-output", detail);
        box.append(summary, out);
        box.dataset.empty = String(!detail);
        feed.lastRun = box;
        return box;
      }
      case "output": {
        const text = [line.title, detail].filter(Boolean).join("\n");
        if (feed.lastRun) {
          const out = feed.lastRun.querySelector("pre")!;
          out.textContent = out.textContent ? `${out.textContent}\n${text}` : text;
          feed.lastRun.dataset.empty = String(!out.textContent);
          return null;
        }
        return make("pre", "act act-output loose", text);
      }
      case "edit": {
        const box = make("div", "act act-edit");
        box.append(make("p", "act-file", line.title));
        if (detail) box.append(diffBlock(detail));
        feed.lastRun = null;
        return box;
      }
      case "say": case "plan": case "error": {
        const box = make("div", `act act-${line.kind}`);
        box.append(make("p", "act-text", line.title));
        if (detail) box.append(make("p", "act-detail", detail));
        feed.lastRun = null;
        return box;
      }
      default: {
        const verb = line.kind === "read" ? "Read" : line.kind === "search" ? "Search" : "";
        const box = make("div", `act act-step act-${line.kind === "read" || line.kind === "search" ? line.kind : "info"}`);
        if (verb) box.append(make("span", "act-verb", verb));
        box.append(make("span", "act-text", line.title));
        if (detail) box.title = detail;
        return box;
      }
    }
  }

  function appendLines(feed: Feed, lines: ActivityLine[]): void {
    const { log } = feed;
    const nodes = lines.map(line => lineNode(feed, line)).filter((node): node is HTMLElement => node !== null);
    if (lines.length) feed.empty.hidden = true;
    for (const node of nodes) {
      // Slides in once (CSS); cleared so re-attaching the feed never replays it.
      node.classList.add("is-new");
      node.addEventListener("animationend", () => node.classList.remove("is-new"), { once: true });
    }
    if (nodes.length) log.append(...nodes);
    while (log.childElementCount > MAX_FEED_NODES + 1) log.children[1].remove();
    if (!lines.length) return;
    if (feed.stuck) log.scrollTop = log.scrollHeight;
    else feed.latest.hidden = false;
  }

  /** A command this backend does not have, as opposed to one that failed. */
  const missingCommand = (error: unknown): boolean =>
    /not (found|allowed)|unknown command|does not exist/i.test(String(error instanceof Error ? error.message : error));

  async function fetchActivity(job: Job): Promise<void> {
    const feed = feedFor(job.id);
    if (feed.inFlight) return;
    feed.inFlight = true;
    const settled = !active(job);
    try {
      const page = await invoke<ActivityPage>("tasks_activity", { jobId: job.id, since: feed.next });
      if (!page || !Array.isArray(page.lines)) throw new Error("unreadable activity");
      const fresh = page.lines.filter(line => line && typeof line.seq === "number" && line.seq >= feed.next && typeof line.title === "string");
      feed.fetches++;
      if (typeof page.next === "number" && page.next > feed.next) feed.next = page.next;
      else if (fresh.length) feed.next = Math.max(...fresh.map(line => line.seq)) + 1;
      if (settled) feed.final = true;
      feed.node.hidden = false;
      appendLines(feed, fresh);
    } catch (error) {
      // Quietly: an older backend, or a job it no longer remembers.
      if (missingCommand(error)) activityMissing = true; else feed.failed = true;
      stopPolling();
      renderJobs(true);
    } finally {
      feed.inFlight = false;
    }
  }

  function stopPolling(): void {
    if (pollTimer !== null) clearTimeout(pollTimer);
    pollTimer = null;
  }

  /** Read every open feed that has not been read yet, then keep polling. */
  function kickActivity(): void {
    // A feed nobody has read yet, or one whose task just settled, is read now.
    for (const job of jobs ?? []) if (wantsActivity(job) && ((feeds.get(job.id)?.fetches ?? 0) === 0 || !active(job))) void fetchActivity(job);
    schedulePoll();
  }

  function schedulePoll(): void {
    if (pollTimer !== null || !(jobs ?? []).some(wantsActivity)) return;
    pollTimer = setTimeout(() => {
      pollTimer = null;
      void Promise.all((jobs ?? []).filter(wantsActivity).map(fetchActivity)).then(schedulePoll);
    }, ACTIVITY_POLL_MS);
  }

  /** The toggle and, when open, the feed of one card. */
  function activityPart(job: Job, row: HTMLElement, control: <T extends HTMLElement>(node: T, role: string) => T): void {
    if (!feedShown(job) || job.state === "queued" && !feeds.has(job.id)) return;
    const open = isOpen(job);
    const live = active(job);
    const toggle = control(make("button", "activity-toggle", open ? (live ? "Hide live activity" : "Hide what it did") : live ? "Show live activity" : "Show what it did"), "activity-toggle");
    toggle.type = "button";
    toggle.setAttribute("aria-expanded", String(open));
    toggle.setAttribute("aria-controls", `activity-${job.id}`);
    // renderJobs keeps keyboard focus on the rebuilt toggle by its role.
    toggle.addEventListener("click", () => { opened.set(job.id, !open); renderJobs(true); });
    row.append(toggle);
    if (!open) return;
    const feed = feedFor(job.id);
    feed.node.dataset.live = String(live);
    feed.title.textContent = live ? "Live activity" : "What it did";
    feed.empty.textContent = live ? "Waiting for the first step…" : "Nothing was recorded for this task.";
    feed.log.setAttribute("aria-label", `${live ? "Live activity" : "What it did"}: ${job.task}`);
    row.append(feed.node);
  }

  const newestFirst = (list: Job[]): Job[] => list
    .map((job, index) => ({ job, index, at: Date.parse(job.updated_at) }))
    .sort((a, b) => (Number.isNaN(a.at) || Number.isNaN(b.at) ? 0 : b.at - a.at) || a.index - b.index)
    .map(entry => entry.job);

  async function refreshJobs(force = false): Promise<void> {
    const generation = ++jobsGeneration;
    if (!turnedOn()) { renderJobs(force); return; }
    try {
      const list = await invoke<Job[]>("tasks_list");
      if (generation !== jobsGeneration) return;
      if (!Array.isArray(list)) throw "AI Factory sent back something Keebye could not read.";
      jobs = newestFirst(list.filter(job => job && typeof job.id === "string"));
      jobsError = null;
    } catch (e) {
      if (generation !== jobsGeneration) return;
      jobsError = taskError(e);
    }
    renderJobs(force);
  }

  /** Adopt the Job a respond or cancel returned, ahead of the next full read. */
  function merge(job: Job | null | undefined): void {
    ++jobsGeneration;
    if (job && typeof job.id === "string" && jobs) jobs = jobs.map(old => old.id === job.id ? job : old);
    void refreshJobs();
  }

  async function act(id: string, command: "tasks_respond" | "tasks_cancel", failure: string, args: Record<string, string>): Promise<void> {
    if (working.has(id)) return;
    working.add(id); rowErrors.delete(id); renderJobs();
    try {
      const job = await invoke<Job>(command, { jobId: id, ...args });
      working.delete(id); confirming.delete(id);
      if (command === "tasks_respond") answers.delete(id);
      merge(job);
    } catch (e) {
      working.delete(id);
      rowErrors.set(id, `${failure}: ${taskError(e)}`);
    }
    renderJobs();
  }

  function jobRow(job: Job): HTMLLIElement {
    const state = STATE[job.state] ? job.state : "queued";
    const busy = working.has(job.id);
    const row = make("li", "task-row");
    row.dataset.state = state;
    row.dataset.job = job.id;
    if (routed === job.id) row.dataset.routed = "true";
    row.setAttribute("aria-busy", String(busy));
    const control = <T extends HTMLElement>(node: T, role: string): T => { node.dataset.role = role; node.dataset.job = job.id; return node; };

    const head = make("div", "task-row-head");
    const copy = make("div", "task-row-copy");
    copy.append(make("p", "task-row-title", job.task));
    const meta = make("p", "task-row-meta");
    const time = make("time", "", relativeTime(job.updated_at));
    time.dateTime = job.updated_at;
    if (job.project) meta.append(make("span", "", job.project));
    meta.append(time);
    copy.append(meta);
    const pill = make("span", "state-pill");
    pill.dataset.state = state;
    const icon = make("span", "state-icon", STATE[state].icon);
    icon.setAttribute("aria-hidden", "true");
    pill.append(icon, STATE[state].label);
    const side = make("div", "task-row-side");
    side.append(pill);
    head.append(copy, side);
    row.append(head);

    if (state === "needs_you" && !job.question) {
      // Waiting with no question is a plan waiting for approval. Plans are
      // approved where the agent runs: an answer from here is refused.
      const box = make("div", "task-row-question");
      box.append(control(make("p", "", APPROVE_IN_FACTORY), "approve"));
      row.append(box);
    } else if (state === "needs_you") {
      const box = make("div", "task-row-question");
      if (job.question) box.append(make("p", "", job.question));
      const field = control(make("input"), "answer");
      field.value = answers.get(job.id) ?? "";
      field.placeholder = "Type or say your answer";
      field.setAttribute("aria-label", job.question ? `Answer: ${job.question}` : "Your answer");
      field.disabled = busy;
      const send = control(make("button", "primary", "Send answer"), "respond");
      send.type = "button";
      send.disabled = busy;
      const respond = () => {
        const text = field.value.trim();
        if (!text) { field.focus(); return; }
        void act(job.id, "tasks_respond", "Could not send your answer", { text });
      };
      field.addEventListener("input", () => answers.set(job.id, field.value));
      field.addEventListener("keydown", event => { if (event.key === "Enter") respond(); });
      send.addEventListener("click", respond);
      const line = make("div", "row");
      line.append(field, send);
      box.append(line);
      row.append(box);
    }
    if ((state === "done" || state === "failed" || state === "running") && job.summary) row.append(make("p", "task-row-summary", job.summary));
    const problem = rowErrors.get(job.id);
    if (problem) { const alert = make("p", "task-row-error", problem); alert.setAttribute("role", "alert"); row.append(alert); }
    activityPart(job, row, control);

    if (ACTIVE.includes(state)) {
      const actions = make("div", "row task-row-actions");
      if (confirming.has(job.id)) {
        actions.append(make("span", "", "Stop this task?"));
        const yes = control(make("button", "danger", busy ? "Stopping…" : "Stop task"), "cancel-confirm");
        yes.type = "button"; yes.disabled = busy;
        yes.addEventListener("click", () => void act(job.id, "tasks_cancel", "Could not stop the task", {}));
        const no = control(make("button", "quiet", "Keep going"), "cancel-keep");
        no.type = "button"; no.disabled = busy;
        no.addEventListener("click", () => { confirming.delete(job.id); renderJobs(); focusControl(job.id, "cancel"); });
        actions.append(yes, no);
        row.append(actions);
      } else {
        const cancel = control(make("button", "quiet", "Cancel"), "cancel");
        cancel.type = "button";
        cancel.setAttribute("aria-label", `Cancel task: ${job.task}`);
        cancel.addEventListener("click", () => { confirming.add(job.id); renderJobs(); focusControl(job.id, "cancel-keep"); });
        side.append(cancel);
      }
    }
    return row;
  }

  const focusControl = (job: string, role: string) => {
    for (const node of el("tasks-list").querySelectorAll<HTMLElement>("[data-role]")) {
      if (node.dataset.job === job && node.dataset.role === role) { node.focus(); return node; }
    }
    return null;
  };

  function renderJobs(force = false): void {
    const list = el("tasks-list");
    const message = el("tasks-message");
    const action = el<HTMLButtonElement>("tasks-message-action");
    const waiting = turnedOn() && jobs === null && jobsError === null;
    const needs = (jobs ?? []).filter(job => job.state === "needs_you").length;
    const badge = el("tasks-badge");
    badge.hidden = needs === 0 || !turnedOn();
    badge.textContent = String(needs);
    badge.title = needs === 1 ? "1 task needs you" : `${needs} tasks need you`;
    badge.setAttribute("aria-label", badge.title);
    if (waiting) return; // The placeholder rows from the page stay until the first answer.

    const key = JSON.stringify([turnedOn(), jobs, jobsError, [...confirming], [...working], [...rowErrors], [...opened], activityMissing]);
    if (!force && key === renderedJobs) { kickActivity(); return; }
    renderedJobs = key;
    list.setAttribute("aria-busy", "false");

    const show = (text: string, button: string, target: "retry" | "compose" | "integrations") => {
      list.replaceChildren(); list.hidden = true; message.hidden = false;
      el("tasks-message-text").textContent = text;
      action.textContent = button; action.dataset.target = target;
    };
    if (!turnedOn()) { stopPolling(); show("Voice tasks are turned off.", "Open Integrations", "integrations"); return; }
    if (jobsError !== null) { show(`Could not load your tasks: ${jobsError}`, "Try again", "retry"); return; }
    if (!jobs || jobs.length === 0) { show("No tasks yet. Draft one above and it will show up here.", "Draft a task", "compose"); return; }

    // Rebuilding the rows must not take the keyboard away from an answer.
    const active = document.activeElement as HTMLElement | null;
    const held = active && list.contains(active) && active.dataset.role
      ? { job: active.dataset.job!, role: active.dataset.role, at: (active as HTMLInputElement).selectionStart } : null;
    const live = new Set(jobs.map(job => job.id));
    for (const store of [answers, rowErrors]) for (const id of store.keys()) if (!live.has(id)) store.delete(id);
    for (const id of confirming) if (!live.has(id)) confirming.delete(id);
    // A routed job may not be in this list yet; keep its card open for when it is.
    for (const store of [feeds, opened]) for (const id of store.keys()) if (!live.has(id) && id !== routed) store.delete(id);
    message.hidden = true; list.hidden = false;
    list.replaceChildren(...jobs.map(jobRow));
    // A moved feed forgets where it was scrolled to.
    for (const feed of feeds.values()) if (list.contains(feed.node)) feed.log.scrollTop = feed.stuck ? feed.log.scrollHeight : feed.top;
    kickActivity();
    if (routed && scrollToRouted && live.has(routed)) { scrollToRouted = false; jobNode(routed)?.scrollIntoView?.({ block: "nearest" }); }
    if (held) {
      const node = focusControl(held.job, held.role);
      if (node instanceof HTMLInputElement && held.at !== null) node.setSelectionRange(held.at, held.at);
    }
  }

  /** A spoken sentence went to a running task: say so and show it working. */
  function showRouted(payload: { job_id?: unknown; label?: unknown } | null | undefined): void {
    if (!payload || typeof payload.job_id !== "string" || !payload.job_id) return;
    const id = payload.job_id;
    const label = typeof payload.label === "string" && payload.label.trim() ? payload.label.trim() : "your running task";
    const toast = el("tasks-routed");
    toast.textContent = `Sent to ${label}`;
    toast.hidden = false;
    if (toastTimer !== null) clearTimeout(toastTimer);
    toastTimer = setTimeout(() => { toastTimer = null; toast.hidden = true; toast.textContent = ""; }, ROUTED_NOTICE_MS);
    if (routedTimer !== null) clearTimeout(routedTimer);
    routed = id;
    scrollToRouted = true;
    routedTimer = setTimeout(() => {
      routedTimer = null;
      if (routed !== id) return;
      routed = null;
      jobNode(id)?.removeAttribute("data-routed");
    }, ROUTED_NOTICE_MS);
    // Expanded, so its live feed shows the agent carrying on.
    opened.set(id, true);
    go("factory");
    void refreshJobs(true);
  }

  // --- Wiring -----------------------------------------------------------------

  function wire(): void {
    el("task-compose").addEventListener("click", () => void compose(el<HTMLTextAreaElement>("task-input").value, null, "input"));
    el("task-input").addEventListener("keydown", event => {
      if (event.key === "Enter" && (event.metaKey || event.ctrlKey)) { event.preventDefault(); void compose(el<HTMLTextAreaElement>("task-input").value, null, "input"); }
    });
    el("task-start").addEventListener("click", event => void start(event));
    el("task-discard").addEventListener("click", discard);
    el("task-answer-send").addEventListener("click", answer);
    el("task-answer").addEventListener("keydown", event => { if (event.key === "Enter") answer(); });
    el("task-project").addEventListener("change", () => {
      card.projectChosen = true; card.armed = false;
      if (cardStatus.tone === "error") say("");
      renderCard();
    });
    el("task-text").addEventListener("input", () => { if (card.armed) { card.armed = false; say(""); renderCard(); } });

    el("start-notice-action").addEventListener("click", () => {
      if (turnedOn()) { void refreshStatus(true); return; }
      void apply(next => { next.factory_target = true; next.factory_tasks = true; });
    });

    el("easy-edit").addEventListener("click", () => {
      editorOpen = !editorOpen;
      if (!editorOpen) { editing = null; loadEasyForm(null); easyStatus(""); }
      renderEasyControls();
      if (editorOpen) el("easy-label").focus();
    });
    el("easy-form").addEventListener("submit", event => { event.preventDefault(); submitEasy(); });
    el("easy-cancel").addEventListener("click", () => { editing = null; loadEasyForm(null); easyStatus(""); renderEasyControls(); });

    el("tasks-refresh").addEventListener("click", () => void refreshJobs(true));
    el("task-view-tasks").addEventListener("click", () => { el("tasks-list").scrollIntoView?.({ block: "start" }); });
    el("tasks-message-action").addEventListener("click", () => {
      const target = el("tasks-message-action").dataset.target;
      if (target === "retry") void refreshJobs(true);
      else if (target === "compose") { el("start-tasks").scrollIntoView?.({ block: "start" }); el("task-input")?.focus(); }
      else if (target) go(target);
    });

    const showDraft = (draft: Draft | null | undefined) => {
      if (!draft || typeof draft.draft_id !== "string") return;
      ++cardGeneration;
      card = emptyCard();
      el<HTMLTextAreaElement>("task-text").value = "";
      adopt(draft, draft.task, null);
      go("factory");
      el("task-card").scrollIntoView?.({ block: "nearest" });
      el("task-text").focus();
    };
    // Register before draining the slot. Neither events nor logs carry private text.
    const takeDraft = () => invoke<Draft | null>("tasks_pending_draft").then(showDraft).catch(() => {});
    void listen("task-draft-ready", () => void takeDraft())
      .then(takeDraft)
      .catch(() => console.error("Keebye could not listen for task drafts"));
    void listen("tasks-changed", () => void refreshJobs())
      .catch(e => console.error("Keebye could not listen for task updates", e));
    void listen<{ job_id: string; label: string }>("task-routed", event => showRouted(event.payload))
      .catch(e => console.error("Keebye could not listen for routed tasks", e));
    void refreshTargets();
    window.addEventListener("focus", () => { if (settings) { void refreshStatus(); void refreshJobs(); } });
  }

  /** Called on every settings render; `next` is the last known-good settings. */
  function render(next: Settings): void {
    const first = settings === null;
    const was = turnedOn();
    settings = next;
    renderShortcut();
    renderProjectOptions();
    renderEasy();
    if (card.armed && card.draft && !aboveCap(card.draft.autonomy, next.task_autonomy_cap)) { card.armed = false; say(""); }
    renderCard();
    if (first || was !== turnedOn()) { void refreshStatus(); void refreshJobs(true); }
  }

  function viewOpened(tabId: string): void {
    if (!settings) return;
    if (tabId === "tab-factory") { void refreshStatus(); void refreshJobs(true); }
    else stopPolling();
  }

  return { wire, render, viewOpened };
}
