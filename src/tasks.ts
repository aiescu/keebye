// The Factory page of the dashboard: hand a task to Factory by voice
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
//     Factory to word the task. A task that would do more than the user's
//     limit (`task_autonomy_cap`) needs a second, differently worded click.
//   * Replies are matched to the request that asked. Each kind of read has a
//     generation counter; a reply from an older generation is dropped, so a
//     slow answer can never replace a newer card or list.
//   * What the user typed is theirs. Re-rendering after a settings save or a
//     list refresh never rewrites a field with text in it.

import { deliberateReturn, preventHeldActivation, preventHeldSubmit, write } from "./activation";
import { released } from "./press";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type { Autonomy, EasyTask, Settings } from "./settings-types";
import { factoryKeys, isWindows, shortcutFailure } from "./custom-hotkey";
import { conflictingKeys, shortcutOrder, tapStopHint } from "./factory-route";
import { uiError } from "./ui-error";
import { glide } from "./motion";
import { appLabel, targetIcon } from "./app-icons";
import { AGENT_NAMES, agentName, FACTORY_AGENTS, supportedTargets } from "./targets";

export interface Project { id: string; name: string; detail?: string }

const approvedPath = (project: Project): string =>
  project.detail || (/^(?:\/|[a-z]:[\\/]|\\\\)/i.test(project.id) ? project.id : "");
const validProject = (p: Project): boolean => !!p && typeof p.id === "string" && !!p.id &&
  typeof p.name === "string" && (p.detail === undefined || typeof p.detail === "string");

/** The compose response, plus Keebye's own project `hint`. */
export interface Draft {
  draft_id: string;
  translated?: boolean;
  project: Project | null;
  project_detail?: string;
  /** Who would do it ("Claude Code", "Codex"). Null: Factory could not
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
  autonomy?: Autonomy | null;
  verification?: "pending" | "running" | "reported_pass" | "checks_failed" | "unverified" | "unfinished" | "skipped" | null;
  /** The account's usage limit holds the task up. `retry_at`: when Keebye continues by itself.
      `other_agent`: the other agent, when it is installed. */
  limit?: { resets_at: string | null; retry_at: string | null; other_agent?: string | null } | null;
  /** Which time the prompt is sent, of `rounds`. Only when it is sent more than once. */
  round?: number | null;
  rounds?: number | null;
  question: string | null;
  summary: string | null;
  updated_at: string;
}

type Apply = (mutate: (settings: Settings) => void) => Promise<boolean>;

const AUTONOMY: Record<Autonomy, string> = {
  read: "Read only",
  edit: "Edit files",
  edit_pr: "Edit files · extra review",
};
const VERIFICATION = {
  pending: "Review queued",
  running: "Review in progress",
  reported_pass: "Agent reported passing checks",
  checks_failed: "A local check still failed",
  unverified: "Checks unverified",
  unfinished: "Review did not finish",
  skipped: "Review skipped",
} as const;
export const autonomyLabel = (level: string): string =>
  AUTONOMY[level as Autonomy] ?? "More than Keebye knows how to describe";
// Even a legacy permission cannot grant permission to publish.
export const aboveCap = (level: string, cap: string): boolean =>
  level !== "read" && (level !== "edit" || (cap !== "edit" && cap !== "edit_pr"));

const STATE: Record<JobState, { label: string; icon: string }> = {
  queued: { label: "Queued", icon: "" },
  running: { label: "Running", icon: "" },
  needs_you: { label: "Needs you", icon: "?" },
  done: { label: "Done", icon: "✓" },
  failed: { label: "Failed", icon: "!" },
  cancelled: { label: "Stopped", icon: "×" },
};
const ACTIVE: JobState[] = ["queued", "running", "needs_you"];
/** How often an open, active feed asks for new lines. */
export const ACTIVITY_POLL_MS = 800;
/** Most lines kept on screen per feed; older ones scroll away for good. */
const MAX_FEED_NODES = 500;
/** How close to the bottom still counts as following the feed, in pixels. */
const STICK_SLACK = 24;
const MAX_EASY = 12;
/** Shown for a draft Factory composed without picking who does it. */
const NO_SPECIALIST = "Factory could not pick Claude Code or Codex for this, so it cannot be started. Reword the task and compose it again.";
/** Shown for a task that waits with no question: a plan to approve. */
const APPROVE_IN_FACTORY = "Approve the plan where the agent runs. It cannot be answered from here.";
/** What `supported_targets` answers: where voice commands and tasks work. */
export type { SupportedTargets } from "./targets";

/** Whether Factory said outright that nobody fits this draft. */
const noSpecialist = (draft: Draft | null | undefined): boolean => !!draft && draft.specialist === null;

/** What a Free account's refusal (`entitlements::NEEDS_PRO` wording) says here. */
export const NEEDS_PRO_TEXT = "Coding tasks require Keebye Pro.";
/** Whether the backend refused because the account is not Pro. Shows the page's upsell. */
function needsPro(error: unknown): boolean {
  const refused = /(?:needs?|requires?) (?:a Keebye trial or )?Keebye Pro/i.test(String(error instanceof Error ? error.message : error));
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

/** When a limit resets: the time, and the day too when it is a day or more away. */
export function resetTime(iso: string, now = Date.now()): string {
  const at = Date.parse(iso);
  const day = at - now >= 86_400_000 ? { weekday: "short", month: "short", day: "numeric" } as const : {};
  return new Date(at).toLocaleString(undefined, { ...day, hour: "numeric", minute: "2-digit" });
}

/** The same inside a sentence: "at 3:45 AM", or "on" with the day. */
const atReset = (iso: string, now = Date.now()): string =>
  `${Date.parse(iso) - now >= 86_400_000 ? "on" : "at"} ${resetTime(iso, now)}`;

/** The sentence after "Codex reached its usage limit." */
const resetNote = (iso: string): string =>
  Date.parse(iso) <= Date.now() ? "The limit has reset." : `The limit resets ${atReset(iso)}.`;

/** The task waits for its account's usage limit. Nothing runs meanwhile. */
const waits = (job: Job): boolean => job.state === "running" && !!job.limit;

/** What goes on in Factory, for its place in the sidebar. */
function tasksNow(jobs: Job[]): string {
  const count = (which: (job: Job) => boolean) => jobs.filter(which).length;
  const work = count(job => (job.state === "queued" || job.state === "running") && !waits(job));
  const need = count(job => job.state === "needs_you"), wait = count(waits);
  const parts = [work && `${work} running`, need && `${need} ${need === 1 ? "needs" : "need"} you`,
    wait && `${wait} ${wait === 1 ? "waits" : "wait"} for a usage limit`].filter(Boolean);
  return parts.length ? "Coding tasks: " + parts.join(", ") + "." : "Turn speech into drafts and coding tasks";
}

function waitNote({ resets_at, retry_at }: NonNullable<Job["limit"]>): string {
  if (resets_at) return `Waiting for your limit to reset ${atReset(resets_at)}.`;
  return `Waiting for your limit to reset. The agent gave no time, so Keebye tries again${retry_at ? ` ${atReset(retry_at)}` : " later"}.`;
}

/** What a state means for the person, for the text at the pointer. */
function stateNote(job: Job): string {
  if (waits(job)) return "Nothing runs now. Keebye goes on by itself after the reset.";
  switch (job.state) {
    case "running": return "The agent is working. Open the live activity to follow it.";
    case "needs_you": return job.question ? "The agent stopped and waits for your answer" : "The agent waits for you where it runs, not here";
    case "done": return "The agent has finished";
    case "failed": return job.limit ? "Stopped at your account’s usage limit. You can continue it." : "The task ended with a problem. The reason stands below.";
    case "cancelled": return "Stopped before the end. Files it already changed stay changed.";
    default: return "Waiting to start";
  }
}

const sameEasy = (a: EasyTask, b: EasyTask): boolean =>
  a.label === b.label && a.task === b.task && (a.project ?? null) === (b.project ?? null) && a.autonomy === b.autonomy;

/** Too long to show open in a list of tasks. */
const isLong = (text: string): boolean => text.length > 600 || text.split("\n").length > 12;

function make<K extends keyof HTMLElementTagNameMap>(tag: K, className = "", text = ""): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text) node.textContent = text;
  return node;
}

/** A paragraph by an agent or the user. Hebrew or Arabic starts at the right. */
function prose(className: string, text: string): HTMLParagraphElement {
  const node = make("p", className, text);
  node.dir = "auto";
  // A browser pins the text in a list item to the side its list starts on.
  node.style.textAlign = "start";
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
  let picking: symbol | null = null;

  let account: string | null = null;
  let accountGeneration = 0;
  let granted = false;
  const turnedOn = (): boolean => !!settings?.factory_target && granted;
  const drafting = (): boolean => turnedOn() && (settings?.factory_destination ?? "tasks") === "tasks";

  async function refreshStatus(showLoading = false): Promise<void> {
    const generation = ++statusGeneration;
    if (!drafting()) { availability = { kind: "loading" }; renderStart(); return; }
    // Keep a working page on screen while re-checking; only a first look or an
    // explicit "Check again" shows the placeholder.
    if (showLoading || availability.kind === "loading") { availability = { kind: "loading" }; renderStart(); }
    try {
      const status = await invoke<{ available: boolean; name: string | null }>("tasks_status");
      if (generation !== statusGeneration) return;
      availability = status?.available
        ? { kind: "ok" }
        : { kind: "down", message: "Install Claude Code or Codex to run a coding task. Drafts for the ChatGPT and Claude desktop apps work without them." };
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
      projects = list.filter(validProject);
    } catch (e) {
      // The card still works with the project Factory picked; it reports a
      // missing project itself when the task is started.
      if (generation !== projectsGeneration) return;
      console.error("Keebye could not list Factory projects", taskError(e));
    }
    renderProjectOptions();
    renderEasy();
    renderCard();
  }

  function renderStart(): void {
    el("start-tasks").hidden = !granted;
    const hasCard = card.phase !== "empty";
    const off = !turnedOn();
    const state = hasCard ? "ready" : !settings ? "loading" : off ? "off"
      : availability.kind === "ok" ? "ready" : availability.kind;
    el("start-tasks").dataset.state = state;
    showJobs();
    el("start-loading").hidden = state !== "loading";
    el("start-workspace").hidden = state !== "ready";
    el("start-notice").hidden = state !== "off" && state !== "down";
    if (state === "off" && settings) {
      el("start-notice-text").textContent = "Turn on Factory to create a coding task and review it here.";
      write(el("start-notice-action"), "Turn on Factory");
    } else if (state === "down" && availability.kind === "down") {
      el("start-notice-text").textContent = availability.message;
      write(el("start-notice-action"), "Check again");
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
    readOnly: boolean;
    verify: boolean;
    /** Wait at the usage limit and go on after the reset. */
    keepGoing: boolean;
    /** How often the prompt is sent. Chosen anew for every draft. */
    times: number;
    /** Permission for extra repair turns is bound to this draft and project only. */
    retryProject: string | null;
  }
  const emptyCard = (): Card => ({ phase: "empty", source: "", draft: null, preset: null, armed: false, written: "", projectChosen: false, readOnly: false, retryProject: null, verify: settings?.task_review_by_default === true, keepGoing: settings?.task_keep_going === true, times: 1 });
  let card = emptyCard();
  let cardGeneration = 0;
  type Tone = "ok" | "error" | "warn" | "";
  let cardStatus: { text: string; tone: Tone; link: boolean } = { text: "", tone: "", link: false };

  const say = (text: string, error = false, link = false, tone: Tone = error ? "error" : "") => { cardStatus = { text, tone, link }; };

  function findProject(value: string | null | undefined): Project | undefined {
    if (!value) return undefined;
    const exact = projects.find(p => p.id === value);
    if (exact) return exact;
    const wanted = value.trim().toLowerCase();
    const matches = projects.filter(p => p.name.toLowerCase() === wanted);
    return matches.length === 1 ? matches[0] : undefined;
  }

  function preselectedProject(): string {
    if (card.preset?.project) return findProject(card.preset.project)?.id ?? "";
    return card.draft?.project?.id ?? findProject(card.draft?.hint)?.id ?? "";
  }

  function fillOptions(select: HTMLSelectElement, first: string, extra: Project | null, value: string): void {
    const options = [new Option(first, "")];
    // Choose a missing preset explicitly. Session-only handles are never persisted.
    const available = select.id === "easy-project" ? projects.filter(p => !p.id.startsWith("chosen:")) : projects;
    const list = extra && !available.some(p => p.id === extra.id) ? [extra, ...available] : available;
    const counts = new Map<string, number>();
    for (const project of list) {
      const key = project.name.toLowerCase();
      counts.set(key, (counts.get(key) ?? 0) + 1);
    }
    for (const project of list) {
      const path = approvedPath(project);
      const duplicate = counts.get(project.name.toLowerCase())! > 1;
      const label = duplicate && path ? project.name + " · " + path : project.name || project.id;
      options.push(new Option(label, project.id));
    }
    // The options stay while they are the same: this also runs when the window gets the focus, under a pressed list.
    if (options.length !== select.length || options.some((option, i) => !option.isEqualNode(select.options[i]))) select.replaceChildren(...options);
    select.value = list.some(p => p.id === value) ? value : "";
  }

  function renderProjectOptions(): void {
    const select = el<HTMLSelectElement>("task-project");
    const previous = select.value;
    const value = card.projectChosen ? previous : preselectedProject();
    const extra = card.draft?.project;
    fillOptions(select, "Choose a project…", extra ? { ...extra, detail: card.draft?.project_detail ?? extra.detail } : null, value);
    if (card.armed && select.value !== previous) { card.armed = false; say(""); }
    const form = el<HTMLSelectElement>("easy-project");
    const kept = form.value;
    fillOptions(form, "Suggest a project", kept && !findProject(kept) ? { id: kept, name: kept } : null, kept);
  }

  function writeTask(text: string): void {
    const field = el<HTMLTextAreaElement>("task-text");
    // Leave the field alone once the user has changed it.
    if (card.written === "" || field.value === card.written) field.value = text;
    card.written = text;
  }

  function accessLevel(): Autonomy | null {
    if (card.readOnly || card.preset?.autonomy === "read") return "read";
    const level = card.draft?.autonomy ?? card.preset?.autonomy ?? null;
    // Reading was only Keebye's guess from the words, and the limit is off.
    return level === "read" ? "edit" : level;
  }

  /** Whether `level` asks for a second click on this card. */
  const beyondCap = (level: Autonomy): boolean =>
    aboveCap(level, settings?.task_autonomy_cap ?? "read") || (level !== "read" && (card.keepGoing || card.times > 1));

  function renderCard(): void {
    const { phase, draft, preset } = card;
    const busy = phase === "composing" || phase === "starting";
    const box = el("task-card");
    box.dataset.state = phase;
    el("task-queued").hidden = !waitingDraft;
    el<HTMLButtonElement>("task-next").disabled = phase !== "empty";
    el("task-queued-note").textContent = !waitingDraft ? "" : phase === "empty"
      ? "A voice draft is ready to review." : "Another voice draft is waiting. Start or discard this one first.";
    box.setAttribute("aria-busy", String(busy));
    el("task-card-empty").hidden = phase !== "empty";
    el("task-card-body").hidden = phase === "empty";

    const label = draft?.label ?? preset?.label ?? "";
    write(el("task-text-label"), draft?.translated ? "English translation · Check names and numbers" : "Task");
    el("task-card-label").textContent = label;
    el("task-card-label").hidden = phase === "empty" || !label;

    const level = accessLevel();
    const beyond = level !== null && beyondCap(level);
    const autonomy = el("task-autonomy");
    autonomy.textContent = level === null ? "…" : autonomyLabel(level);
    autonomy.dataset.beyond = String(beyond);
    autonomy.dataset.level = level ?? "";
    autonomy.dataset.hover = level === null ? "" : level === "read" ? "The agent may read files, but not change them" : "The agent may change files in this project, but not publish";
    const agent = el("task-card-agent");
    const name = agentLabel(draft, phase);
    if (agent.textContent !== name) agent.replaceChildren(appLabel(name));
    agent.dataset.missing = String(noSpecialist(draft));
    if (beyond) autonomy.append(make("span", "beyond-note", level === "edit_pr"
      ? "Local edits only" : "Extra confirmation required"));
    el("task-read-wrap").hidden = !draft || preset?.autonomy === "read";
    const readOnly = el<HTMLInputElement>("task-read-only");
    readOnly.checked = card.readOnly;
    readOnly.disabled = phase !== "ready";
    const verify = el<HTMLInputElement>("task-verify");
    verify.checked = card.verify;
    verify.disabled = phase !== "ready";
    const keepGoing = el<HTMLInputElement>("task-keep-going");
    keepGoing.checked = card.keepGoing;
    keepGoing.disabled = phase !== "ready";
    const times = el<HTMLSelectElement>("task-times");
    times.value = String(card.times);
    times.disabled = phase !== "ready";
    el("task-repeat").dataset.on = String(card.times > 1);
    const select = el<HTMLSelectElement>("task-project");
    const retry = el<HTMLInputElement>("task-retry");
    const canRetry = card.verify && level !== null && level !== "read"
      && draft?.specialist?.toLowerCase() === "codex" && Boolean(select.value);
    if (!canRetry || select.value !== card.retryProject) card.retryProject = null;
    el("task-retry-wrap").hidden = !canRetry;
    retry.checked = card.retryProject !== null;
    retry.disabled = !canRetry || phase !== "ready" || !!picking;
    write(el("task-verify-title"), level === "read" ? "Review the findings once more"
      : retry.checked ? "Review and fix" : "Review and fix once more");
    write(el("task-verify-detail"), agent.textContent === "Claude Code"
      ? "One extra turn, up to 10 minutes. Claude Code can inspect files but can’t run shell tests."
      : retry.checked ? "Review and retries share 10 minutes total."
      : "One extra turn, up to 10 minutes. Same project, agent and permissions.");

    select.disabled = phase === "starting" || !!picking;
    const browse = el<HTMLButtonElement>("task-browse");
    browse.disabled = phase !== "ready" || !drafting() || !!picking;
    write(browse, picking ? "Choosing…" : "Browse…");
    const unchosen = phase === "ready" && select.value === "";
    select.dataset.empty = String(unchosen);
    el("task-project-hint").hidden = !unchosen;
    el("task-project-hint").textContent = select.options.length > 1
      ? "Choose the project this task is for."
      : "Choose a local Git project with Browse.";
    const path = el("task-project-path");
    const chosen = projects.find(p => p.id === select.value);
    const suggestion = draft?.project?.id === select.value ? draft.project_detail : "";
    path.textContent = (chosen && approvedPath(chosen)) || suggestion || (draft?.project && draft.project.id === select.value ? approvedPath(draft.project) : "");
    path.hidden = !path.textContent;

    const question = phase === "ready" ? draft?.question ?? null : null;
    el("task-question").hidden = !question;
    el("task-question-text").textContent = question ?? "";

    const start = el<HTMLButtonElement>("task-start");
    // A draft with nobody to do it cannot be started; Factory refuses it.
    start.disabled = busy || !!picking || (phase === "ready" && noSpecialist(draft));
    start.dataset.confirm = String(card.armed);
    write(start, phase === "composing" ? "Composing…" : phase === "starting" ? "Starting…"
      : phase === "failed" ? "Try again"
      : card.armed ? "Confirm local edits" : "Start task");
    // Armed, the warning stands right below the button. A hover text would cover it.
    start.dataset.hover = phase !== "ready" || card.armed ? "" : "Starts the agent with the project and access shown above";
    el<HTMLButtonElement>("task-discard").disabled = phase === "starting";
    el<HTMLTextAreaElement>("task-text").disabled = phase === "starting";
    el<HTMLButtonElement>("task-compose").disabled = busy;

    const status = el("task-status");
    status.textContent = cardStatus.text;
    if (cardStatus.text && cardStatus.tone) status.dataset.tone = cardStatus.tone;
    else delete status.dataset.tone;
    el("task-view-tasks").hidden = !cardStatus.link;
    renderStart();
  }

  /** Who the card's task runs on, in words. */
  function agentLabel(draft: Draft | null, phase: Card["phase"]): string {
    if (draft?.specialist) return draft.specialist.toLowerCase() === "auto" ? "Automatic" : agentName(draft.specialist)!;
    if (noSpecialist(draft)) return "No agent available";
    if (phase === "composing") return "…";
    const choice = settings?.task_agent ?? "auto";
    return choice === "auto" ? "Claude Code or Codex" : agentName(choice)!;
  }

  /** The Factory gesture as keycaps on Start, or why there is none. */
  function renderShortcut(): void {
    const keys = el("start-shortcut");
    if (!keys || !settings) return;
    const usable = !shortcutFailure(settings) && settings.hotkey !== "Custom" && !conflictingKeys(settings);
    keys.hidden = !usable;
    if (usable) {
      const [modifier, hotkey] = factoryKeys(settings);
      keys.replaceChildren(make("kbd", "", modifier), make("span", "plus", "+"), make("kbd", "", hotkey));
      keys.setAttribute("aria-label", shortcutOrder(settings));
    } else keys.replaceChildren();
    renderTalkHelp(usable && settings.factory_target);
    el("task-input-hint").textContent = (isWindows() ? "Ctrl + Enter" : "⌘ + Return") + " drafts it. Nothing runs until you press Start.";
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
      const join = settings.dictation_mode === "tap" ? "then tap" : "+";
      keys.replaceChildren(make("kbd", "", modifier), make("span", "plus", join), make("kbd", "", hotkey));
      keys.setAttribute("aria-label", shortcutOrder(settings));
      text.replaceChildren("Hold ", keys, " and say a task.", tapStopHint(settings));
    } else {
      text.replaceChildren(shortcutFailure(settings) ? "Choose a working dictation shortcut in Settings, or type the task above."
        : !settings.factory_target ? "Turn on Factory, then use your shortcut to describe the task."
        : "Type a task above. Speaking one needs a preset shortcut.");
    }
    el("talk-help-commands").hidden = !(settings.voice_commands ?? false);
  }

  // --- Works with -----------------------------------------------------------

  /** The agents Factory runs and the terminals it types into, as chips; hidden without the command. */
  async function refreshTargets(): Promise<void> {
    const panel = el("works-with");
    const targets = await supportedTargets();
    // An older backend has no such command: the panel stays hidden, quietly.
    if (!targets) { panel.hidden = true; return; }
    // The app sends the names people know, "Claude Code", not the ids.
    const offered = new Set(targets.agents.map(agentName));
    const agentsList = FACTORY_AGENTS.map(id => AGENT_NAMES[id]).filter(name => offered.has(name));
    const fill = (list: string[], id: string) => {
      el(id).replaceChildren(...list.map(name => {
        const chip = make("li", "chip target-chip", name);
        chip.prepend(targetIcon(name, id === "works-with-agents" ? "agent" : "terminal"));
        return chip;
      }));
      el(`${id}-group`).hidden = list.length === 0;
    };
    fill(agentsList, "works-with-agents");
    fill(targets.terminals, "works-with-terminals");
    panel.hidden = agentsList.length === 0 && targets.terminals.length === 0;
  }

  /** Put a draft on the card. `source` is what composing it was asked with. */
  function adopt(draft: Draft, source: string, preset: EasyTask | null): void {
    // A task that only seems to ask starts read-only. A limit already set stays.
    const readOnly = card.readOnly || (draft.autonomy === "read" && preset?.autonomy !== "edit");
    card = { ...card, phase: "ready", source, draft, preset, armed: false, readOnly };
    writeTask(draft.task);
    el<HTMLInputElement>("task-answer").value = "";
    renderProjectOptions();
    if (noSpecialist(draft)) say(NO_SPECIALIST, false, false, "warn");
    else say(draft.question ? "Factory has a question. Answer it, or start the task as it is." : "Ready for review.");
    renderCard();
  }

  function focusReview(): void {
    el("task-text").focus({ preventScroll: true });
    el("task-card").scrollIntoView?.({ block: "start" });
  }

  async function compose(text: string, preset: EasyTask | null, from: "input" | "card"): Promise<void> {
    if (!drafting() || picking || card.phase === "starting") return;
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
    // Move at the user's action, never on a late reply when focus may be elsewhere.
    if (fresh) focusReview();
    try {
      const draft = await invoke<Draft>("tasks_compose", { text: source });
      if (generation !== cardGeneration) return;
      if (!draft || typeof draft.draft_id !== "string") throw "Keebye could not read this task.";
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

  async function chooseProject(): Promise<void> {
    if (picking || !drafting() || card.phase !== "ready" || !card.draft) return;
    const request = picking = Symbol();
    card.armed = false;
    say("");
    renderCard();
    try {
      const project = await invoke<Project | null>("tasks_choose_project", { draftId: card.draft.draft_id });
      if (request !== picking || !project) return;
      if (!validProject(project) || !project.detail) throw new Error("Choose a local Git project.");
      ++projectsGeneration;
      projects = [...projects.filter(p => p.id !== project.id), project];
      card.projectChosen = true;
      renderProjectOptions();
      el<HTMLSelectElement>("task-project").value = project.id;
      say("Project selected. Check the folder before starting.");
    } catch (e) {
      if (request === picking) say(taskError(e), true);
    } finally {
      if (request === picking) {
        picking = null;
        renderCard();
        el("task-browse").focus({ preventScroll: true });
      }
    }
  }

  function discard(): void {
    picking = null;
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
    if (!drafting() || picking || card.phase !== "ready" || !draft || noSpecialist(draft)) return;
    const select = el<HTMLSelectElement>("task-project");
    if (!text) { say("Write the task first.", true); renderCard(); el("task-text").focus(); return; }
    if (!select.value) {
      say("Choose a project first.", true); renderCard(); select.focus(); return;
    }
    const level = accessLevel();
    const revised = text !== draft.task;
    if (level && (beyondCap(level) || (revised && level !== "read"))) {
      if (!card.armed) {
        card.armed = true;
        say(card.keepGoing || card.times > 1 ? "This agent can change files in the selected project, and may work for hours without you. Confirm to proceed."
          : "This agent can edit files locally in the selected project. Confirm to proceed.", false, false, "warn");
        renderCard();
        el("task-status").scrollIntoView?.({ block: "nearest" });
        return;
      }
      // The second half of a double-click is not a second decision.
      if (event.detail > 1) return;
    }
    const generation = ++cardGeneration;
    const beforeStart = document.activeElement;
    card.phase = "starting";
    say("Starting…");
    renderCard();
    const args = {
      draftId: draft.draft_id, projectId: select.value,
      ...(card.armed && { confirmed: true }),
      ...(level !== draft.autonomy && { autonomy: level }),
      ...(card.verify && { verify: true }),
      ...(card.retryProject === select.value && { retryFailedChecks: true }),
      ...(card.keepGoing && { keepGoing: true }),
      ...(card.times > 1 && { times: card.times }),
      ...(revised && { task: text }),
    };
    try {
      const started = await invoke<{ job_id: string; label: string }>("tasks_start", args);
      void refreshJobs();
      if (generation !== cardGeneration) return;
      card = emptyCard();
      el<HTMLTextAreaElement>("task-text").value = "";
      say(`Started${started?.label ? `: ${started.label}` : ""}. Follow it below.`, false, true, "ok");
      renderProjectOptions();
      renderCard();
      // Start is gone with the card, so the keyboard goes on at the link beside the message.
      const lost = document.activeElement === document.body || document.activeElement === beforeStart;
      if (lost && el("task-card-body").contains(beforeStart)) el("task-view-tasks").focus({ preventScroll: true });
    } catch (e) {
      if (generation !== cardGeneration) return;
      card.phase = "ready";
      card.armed = false;
      if (needsPro(e)) say(NEEDS_PRO_TEXT, false, false, "warn");
      else say(`Could not start the task: ${taskError(e)}`, true);
      renderCard();
      const start = el("task-start");
      if (start.closest("[hidden]") || document.hidden) return;
      // Disabling Start drops keyboard focus in a webview. Restore it only
      // if the user hasn't moved to another control while the agent replied.
      if (document.activeElement === document.body && beforeStart === start) start.focus({ preventScroll: true });
      if (document.activeElement === beforeStart || document.activeElement === document.body) {
        el("task-status").scrollIntoView?.({ block: "nearest" });
      }
    }
  }

  /** Draft a task that has ended once more, or hand one at its usage limit to the other agent. */
  async function again(job: Job, switchAgent: boolean): Promise<void> {
    if (!drafting() || working.has(job.id)) return;
    if (card.phase !== "empty") {
      // The draft on the card may hold the person's own words.
      rowErrors.set(job.id, "Start or discard the draft above first.");
      renderJobs();
      return;
    }
    const role = (document.activeElement as HTMLElement | null)?.dataset.role;
    const generation = ++cardGeneration;
    card = { ...emptyCard(), phase: "composing", source: job.task };
    el<HTMLTextAreaElement>("task-text").value = "";
    writeTask(job.task);
    rowErrors.delete(job.id);
    say("Composing your task…");
    renderProjectOptions(); renderCard(); renderJobs();
    focusReview();
    try {
      const draft = await invoke<Draft>("tasks_compose", { again: job.id, ...(switchAgent && { switchAgent }) });
      if (generation !== cardGeneration) return;
      if (!draft || typeof draft.draft_id !== "string") throw "Keebye could not read this task.";
      adopt(draft, draft.task, null);
      if (waits(job)) { say("Ready for review. Starting it stops the task that waits."); renderCard(); }
    } catch (e) {
      if (generation !== cardGeneration) return;
      discard();
      rowErrors.set(job.id, `Could not draft the task again: ${taskError(e)}`);
      renderJobs();
      const focused = document.activeElement;
      if (role && (focused === document.body || el("task-card-body").contains(focused))) focusControl(job.id, role);
    }
  }

  function answer(): void {
    const field = el<HTMLInputElement>("task-answer");
    const reply = field.value.trim();
    const question = card.draft?.question;
    if (card.phase !== "ready" || !question) return;
    if (!reply) { field.focus(); return; }
    // The answer changes what the task is, so Factory's new wording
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
    write(toggle, editorOpen ? "Done" : easyTasks().length === 0 ? "Add" : "Edit");
    toggle.setAttribute("aria-expanded", String(editorOpen));
    el("easy-editor").hidden = !editorOpen;
    el("easy-form-heading").textContent = editing ? "Change this easy task" : "Add an easy task";
    write(el("easy-save"), editing ? "Save task" : "Add task");
    el("easy-cancel").hidden = !editing;
    el<HTMLButtonElement>("easy-save").disabled = easyBusy;
    for (const button of el("easy-manage").querySelectorAll<HTMLButtonElement>("button")) button.disabled = easyBusy;
  }

  function loadEasyForm(task: EasyTask | null): void {
    el<HTMLInputElement>("easy-label").value = task?.label ?? "";
    el<HTMLTextAreaElement>("easy-task").value = task?.task ?? "";
    el<HTMLSelectElement>("easy-autonomy").value = task?.autonomy === "edit_pr" ? "edit" : task?.autonomy ?? "read";
    const project = el<HTMLSelectElement>("easy-project");
    const value = task?.project ?? "";
    if (value && ![...project.options].some(option => option.value === value)) project.add(new Option(value, value));
    project.value = value;
  }

  let renderedEasy = "";

  function renderEasy(): void {
    const tasks = easyTasks();
    el("easy-empty").hidden = tasks.length > 0;
    const drawn = JSON.stringify([tasks, tasks.map(task => findProject(task.project)?.name)]);
    if (drawn === renderedEasy) { renderEasyControls(); return; }
    renderedEasy = drawn;
    el("easy-list").replaceChildren(...tasks.map(task => {
      const button = make("button", "easy-button");
      button.type = "button";
      const project = findProject(task.project)?.name;
      button.append(make("strong", "", task.label), make("span", "", [autonomyLabel(task.autonomy), project].filter(Boolean).join(" · ")));
      button.title = task.task;
      button.dataset.hover = task.task.length > 80 ? `${task.task.slice(0, 79).trimEnd()}…` : task.task;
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
      edit.dataset.hover = "Edit the name, request, project or access";
      edit.addEventListener("click", () => {
        editing = { index, original: { ...task } };
        loadEasyForm(task); renderEasyControls(); easyStatus("");
        el("easy-label").focus();
      });
      const remove = make("button", "quiet danger", "Delete");
      remove.type = "button";
      remove.setAttribute("aria-label", `Delete easy task ${task.label}`);
      remove.dataset.hover = "Removes this button. Tasks it started are not touched.";
      remove.addEventListener("click", event => {
        // A double-click must not also delete the task that moves up.
        if (event.detail > 1) return;
        const target = { index, original: { ...task } };
        let at = -1;
        void saveEasy(list => { at = locate(list, target); list.splice(at, 1); }).then(saved => {
          if (!saved) return;
          if (editing && at < editing.index) editing.index--;
          else if (editing?.index === at) { editing = null; loadEasyForm(null); }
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
    /** Read once more after the job settled; nothing more comes until it goes on. */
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
  /** The user's own open/closed choice per job; otherwise one that works is open. */
  const opened = new Map<string, boolean>();
  /** No `tasks_activity` in this backend: show no feeds at all. */
  let activityMissing = false;
  let pollTimer: ReturnType<typeof setTimeout> | null = null;

  const isOpen = (job: Job): boolean => opened.get(job.id) ?? (job.state === "running" && !waits(job));
  const active = (job: Job): boolean => ACTIVE.includes(job.state);
  /** New lines can come at any moment. */
  const live = (job: Job): boolean => active(job) && !waits(job);
  const feedShown = (job: Job): boolean => !activityMissing && !feeds.get(job.id)?.failed;

  function wantsActivity(job: Job): boolean {
    if (document.hidden || !turnedOn() || !feedShown(job) || !isOpen(job) || el("panel-factory")?.hidden) return false;
    const feed = feeds.get(job.id);
    return live(job) || !feed?.final;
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
    latest.dataset.hover = "Scrolls to the newest step and keeps following";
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
        box.append(prose("act-text", line.title));
        if (detail) box.append(prose("act-detail", detail));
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
    const settled = !live(job);
    try {
      const page = await invoke<ActivityPage>("tasks_activity", { jobId: job.id, since: feed.next });
      if (feeds.get(job.id) !== feed) return;
      if (!page || !Array.isArray(page.lines)) throw new Error("unreadable activity");
      const fresh = page.lines.filter(line => line && typeof line.seq === "number" && line.seq >= feed.next && typeof line.title === "string");
      feed.fetches++;
      if (typeof page.next === "number" && page.next > feed.next) feed.next = page.next;
      else if (fresh.length) feed.next = Math.max(...fresh.map(line => line.seq)) + 1;
      feed.final = settled;
      feed.node.hidden = false;
      appendLines(feed, fresh);
    } catch (error) {
      if (feeds.get(job.id) !== feed) return;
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
    for (const job of jobs ?? []) if (wantsActivity(job) && ((feeds.get(job.id)?.fetches ?? 0) === 0 || !live(job))) void fetchActivity(job);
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
  /** Adds the open activity to the row. While it is closed, its button is returned for the line with the other buttons. */
  function activityPart(job: Job, row: HTMLElement, control: <T extends HTMLElement>(node: T, role: string) => T): HTMLElement | null {
    if (!feedShown(job) || job.state === "queued" && !feeds.has(job.id)) return null;
    const open = isOpen(job);
    const now = live(job);
    const toggle = control(make("button", "activity-toggle", open ? (now ? "Hide live activity" : "Hide what it did") : now ? "Show live activity" : "Show what it did"), "activity-toggle");
    toggle.type = "button";
    toggle.dataset.hover = "Commands, files and messages of this run";
    toggle.setAttribute("aria-expanded", String(open));
    toggle.setAttribute("aria-controls", `activity-${job.id}`);
    // renderJobs keeps keyboard focus on the rebuilt toggle by its role.
    toggle.addEventListener("click", () => { opened.set(job.id, !open); renderJobs(true); });
    if (!open) return toggle;
    const feed = feedFor(job.id);
    feed.node.dataset.live = String(now);
    feed.title.textContent = now ? "Live activity" : "What it did";
    feed.empty.textContent = now ? "Waiting for the first step…" : "Nothing was recorded for this task.";
    feed.log.setAttribute("aria-label", `${now ? "Live activity" : "What it did"}: ${job.task}`);
    row.append(toggle, feed.node);
    return null;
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
      await released();
      if (generation !== jobsGeneration) return;
      if (!Array.isArray(list)) throw "Keebye could not read this task.";
      jobs = newestFirst(list.filter(job => job && typeof job.id === "string"));
      jobsError = null;
    } catch (e) {
      if (generation !== jobsGeneration) return;
      jobsError = taskError(e);
    }
    renderJobs(force);
    if (target && !jobsError) {
      go("factory");
      focusControl(target, "row");
      target = null;
    }
  }

  /** The task that "Open" on a notice leads to, until the list is read. */
  let target: string | null = null;
  async function goToTarget(): Promise<void> {
    const id = await invoke<string | null>("notice_target").catch(() => null);
    if (typeof id !== "string") return;
    target = id;
    await refreshJobs();
  }

  /** Adopt the Job a respond or cancel returned, ahead of the next full read. */
  function merge(job: Job | null | undefined): void {
    ++jobsGeneration;
    if (job && typeof job.id === "string" && jobs) jobs = jobs.map(old => old.id === job.id ? job : old);
    void refreshJobs();
  }

  async function act(id: string, command: "tasks_respond" | "tasks_cancel", failure: string, args: Record<string, string>): Promise<void> {
    if (!turnedOn() || working.has(id)) return;
    const epoch = accountGeneration;
    // The pressed control is about to go, so the keyboard waits on the task itself.
    const pressed = document.activeElement as HTMLElement | null;
    const role = pressed?.dataset.job === id ? pressed.dataset.role : undefined;
    working.add(id); rowErrors.delete(id); renderJobs();
    if (role) focusControl(id, "row", { preventScroll: true });
    try {
      const job = await invoke<Job>(command, { jobId: id, ...args });
      if (epoch !== accountGeneration) return;
      working.delete(id); confirming.delete(id);
      if (command === "tasks_respond") answers.delete(id);
      merge(job);
    } catch (e) {
      if (epoch !== accountGeneration) return;
      working.delete(id);
      rowErrors.set(id, `${failure}: ${taskError(e)}`);
      renderJobs();
      const row = document.activeElement as HTMLElement | null;
      if (role && row?.dataset.job === id && row.dataset.role === "row") focusControl(id, role, { preventScroll: true });
      return;
    }
    renderJobs();
  }

  /** Everything a row shows, except how long ago that was. */
  const rowKey = (job: Job): string => JSON.stringify([job, job.limit?.resets_at && resetNote(job.limit.resets_at), working.has(job.id), confirming.has(job.id), rowErrors.get(job.id),
    opened.get(job.id), feeds.has(job.id), feeds.get(job.id)?.failed, activityMissing, drafting()]);
  const drawn = new WeakMap<Element, string>();
  const tellTimes = (): void => { for (const time of el("tasks-list").querySelectorAll("time")) write(time, relativeTime(time.dateTime)); };

  function jobRow(job: Job): HTMLLIElement {
    const state = STATE[job.state] ? job.state : "queued";
    const busy = working.has(job.id);
    const waiting = waits(job);
    const shown = waiting ? "waiting" : state;
    const row = make("li", "task-row");
    row.dataset.state = shown;
    row.setAttribute("aria-busy", String(busy));
    const control = <T extends HTMLElement>(node: T, role: string): T => { node.dataset.role = role; node.dataset.job = job.id; return node; };
    const hover = <T extends HTMLElement>(node: T, text: string): T => { node.dataset.hover = text; return node; };
    control(row, "row").tabIndex = -1;
    // The agent's words, whole. Long ones scroll in a box the keyboard can reach.
    const message = (name: string, text: string, className = ""): HTMLElement => {
      const node = prose(className, text);
      if (isLong(text)) {
        control(node, "message").classList.add("task-row-long");
        node.tabIndex = 0;
        node.setAttribute("role", "group");
        node.setAttribute("aria-label", `${name}: ${job.task}`);
      }
      return node;
    };

    const head = make("div", "task-row-head");
    const copy = make("div", "task-row-copy");
    // A task handed over ends with a note for the agent (task_limit.rs). The person asked only for what is before it.
    copy.append(prose("task-row-title", job.task.split("\n\nAnother coding agent worked on this task")[0]));
    const meta = make("p", "task-row-meta");
    const time = make("time", "", relativeTime(job.updated_at));
    time.dateTime = job.updated_at;
    if (time.textContent) hover(time, `Last change: ${new Date(job.updated_at).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" })}`);
    if (job.project) meta.append(hover(make("span", "", job.project), "The project this task works in"));
    meta.append(time);
    copy.append(meta);
    if (job.round && job.rounds) copy.append(hover(make("p", "review-state", `Round ${job.round} of ${job.rounds}`), `Keebye sends this prompt ${job.rounds} times in the same conversation`));
    if (job.verification && Object.prototype.hasOwnProperty.call(VERIFICATION, job.verification)) {
      const review = make("p", "review-state", VERIFICATION[job.verification]);
      review.dataset.state = job.verification;
      hover(review, "The extra review turn you asked for");
      copy.append(review);
    }
    const pill = make("span", "state-pill");
    pill.dataset.state = shown;
    hover(pill, stateNote(job));
    const icon = make("span", "state-icon", STATE[state].icon);
    icon.setAttribute("aria-hidden", "true");
    pill.append(icon, waiting ? "Waiting" : STATE[state].label);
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
      if (job.question) box.append(message("Question", job.question));
      const field = control(make("input"), "answer");
      field.value = answers.get(job.id) ?? "";
      field.dir = "auto";
      field.placeholder = "Type or say your answer";
      field.setAttribute("aria-label", job.question && !isLong(job.question) ? `Answer: ${job.question}` : "Your answer");
      field.disabled = busy;
      const send = control(make("button", "primary", "Send answer"), "respond");
      send.type = "button";
      hover(send, "Sends this answer to the agent, which then goes on");
      send.disabled = busy;
      const respond = () => {
        const text = field.value.trim();
        if (!text) { field.focus(); return; }
        void act(job.id, "tasks_respond", "Could not send your answer", { text });
      };
      field.addEventListener("input", () => answers.set(job.id, field.value));
      field.addEventListener("keydown", event => { if (deliberateReturn(event)) respond(); });
      send.addEventListener("click", respond);
      // An answer runs with the access the task was started with.
      if (job.autonomy === "read") box.append(make("p", "hint", "This task can only read files. To change them, draft a new task."));
      const line = make("div", "row");
      line.append(field, send);
      box.append(line);
      row.append(box);
    }
    if ((state === "done" || state === "failed" || state === "running") && job.summary) {
      const reset = state === "failed" && job.limit?.resets_at;
      row.append(message("Result", reset ? `${job.summary} ${resetNote(reset)}` : job.summary, "task-row-summary"));
    }
    if (waiting) row.append(make("p", "task-row-summary", waitNote(job.limit!)));
    const problem = rowErrors.get(job.id);
    if (problem) { const alert = make("p", "task-row-error", problem); alert.setAttribute("role", "alert"); row.append(alert); }
    const folded = activityPart(job, row, control);

    const actions = make("div", "row task-row-actions");
    if (waiting || (state === "failed" && job.limit)) {
      const go = control(make("button", "pill-button", busy ? "Continuing…" : "Continue now"), "continue");
      go.type = "button"; go.disabled = busy;
      go.setAttribute("aria-label", `Continue now: ${job.task}`);
      hover(go, "Goes on in the same conversation, with the same project and access");
      go.addEventListener("click", () => void act(job.id, "tasks_respond", "Could not continue the task", {}));
      actions.append(go);
      const other = job.limit!.other_agent;
      if (other && drafting()) {
        const hand = control(make("button", "pill-button", `Continue with ${other}`), "continue-other");
        hand.type = "button"; hand.disabled = busy;
        hand.setAttribute("aria-label", `Continue with ${other}: ${job.task}`);
        hover(hand, waiting ? `Drafts it for ${other}. Once you start that draft, this task stops.` : `Drafts it for ${other} on the card above. Nothing starts yet.`);
        hand.addEventListener("click", () => void again(job, true));
        actions.append(hand);
      }
    }
    if (["done", "failed", "cancelled"].includes(state) && drafting()) {
      const repeat = control(make("button", "quiet", "Run again"), "again");
      repeat.type = "button"; repeat.disabled = busy;
      repeat.setAttribute("aria-label", `Run again: ${job.task}`);
      hover(repeat, "Puts the same task on the card above. Nothing starts yet.");
      repeat.addEventListener("click", () => void again(job, false));
      actions.append(repeat);
    }

    if (ACTIVE.includes(state)) {
      if (confirming.has(job.id)) {
        actions.replaceChildren(make("span", "", "Stop this task?"));
        const yes = control(make("button", "pill-button danger", busy ? "Stopping…" : "Stop task"), "cancel-confirm");
        yes.type = "button"; yes.disabled = busy;
        hover(yes, "Stops it now. Files it already changed stay changed.");
        yes.addEventListener("click", () => void act(job.id, "tasks_cancel", "Could not stop the task", {}));
        const no = control(make("button", "quiet", waiting ? "Keep waiting" : "Keep going"), "cancel-keep");
        no.type = "button"; no.disabled = busy;
        no.addEventListener("click", () => { confirming.delete(job.id); renderJobs(); focusControl(job.id, "cancel"); });
        actions.append(yes, no);
      } else {
        const cancel = control(make("button", "quiet", "Stop"), "cancel");
        cancel.type = "button";
        cancel.setAttribute("aria-label", `Stop task: ${job.task}`);
        hover(cancel, "Stops this task. Keebye asks once more first.");
        cancel.addEventListener("click", () => { confirming.add(job.id); renderJobs(); focusControl(job.id, "cancel-keep"); });
        (waiting ? actions : side).append(cancel);
      }
    }
    if (folded) actions.prepend(folded);
    if (actions.childElementCount) row.append(actions);
    drawn.set(row, rowKey(job));
    return row;
  }

  const focusControl = (job: string, role: string, options?: FocusOptions) => {
    for (const node of el("tasks-list").querySelectorAll<HTMLElement>("[data-role]")) {
      if (node.dataset.job === job && node.dataset.role === role) { node.focus(options); return node; }
    }
    return null;
  };

  /** The box with the tasks stays away while it could only repeat what stands above it. */
  function showJobs(): void {
    const state = el("start-tasks").dataset.state;
    el("factory-jobs").hidden = !granted || state === "off" ||
      (jobs?.length === 0 && state === "down") || (settings?.factory_destination !== "tasks" && !jobs?.length);
  }

  function renderJobs(force = false): void {
    const list = el("tasks-list");
    const message = el("tasks-message");
    const action = el<HTMLButtonElement>("tasks-message-action");
    showJobs();
    const waiting = turnedOn() && jobs === null && jobsError === null;
    const needs = (jobs ?? []).filter(job => job.state === "needs_you").length;
    const badge = el("tasks-badge");
    badge.hidden = needs === 0 || !turnedOn();
    write(badge, String(needs));
    badge.title = needs === 1 ? "1 task needs you" : `${needs} tasks need you`;
    badge.setAttribute("aria-label", badge.title);
    el("tab-factory").dataset.hover = tasksNow(turnedOn() && jobs || []);
    if (waiting) return; // The placeholder rows from the page stay until the first answer.

    const key = JSON.stringify([turnedOn(), jobs, jobsError, [...confirming], [...working], [...rowErrors], [...opened], activityMissing,
      jobs?.map(job => job.limit?.resets_at && resetNote(job.limit.resets_at))]);
    if (!force && key === renderedJobs) { tellTimes(); kickActivity(); return; }
    renderedJobs = key;
    list.setAttribute("aria-busy", "false");

    const show = (text: string, button: string, target: "retry" | "compose") => {
      list.replaceChildren(); list.hidden = true; message.hidden = false;
      el("tasks-message-text").textContent = text;
      write(action, button); action.dataset.target = target;
    };
    if (!turnedOn()) { stopPolling(); return; }
    if (jobsError !== null) { show(`Could not load your tasks: ${jobsError}`, "Try again", "retry"); return; }
    if (!jobs || jobs.length === 0) { show("No tasks yet. Draft one above and it will show up here.", "Draft a task", "compose"); return; }

    // Rebuilding the rows must not take the keyboard away from an answer.
    const active = document.activeElement as HTMLElement | null;
    const held = active && list.contains(active) && active.dataset.role
      ? { job: active.dataset.job!, role: active.dataset.role, at: (active as HTMLInputElement).selectionStart } : null;
    const live = new Set(jobs.map(job => job.id));
    for (const store of [answers, rowErrors]) for (const id of store.keys()) if (!live.has(id)) store.delete(id);
    for (const id of confirming) if (!live.has(id)) confirming.delete(id);
    for (const store of [feeds, opened]) for (const id of store.keys()) if (!live.has(id)) store.delete(id);
    message.hidden = true; list.hidden = false;
    const long = () => list.querySelectorAll<HTMLElement>(".task-row-long");
    const places = new Map([...long()].map(node => [node.dataset.job, node.scrollTop]));
    const settle = glide(() => list.children, row => row.dataset.job ?? row);
    // A row that says the same stays where it is, with the button someone may be pressing.
    const before = new Map([...list.children].map(row => [drawn.get(row), row]));
    const rows = jobs.map(job => before.get(rowKey(job)) ?? jobRow(job));
    for (const row of [...list.children]) if (!rows.includes(row)) row.remove();
    rows.forEach((row, i) => { if (list.children[i] !== row) list.insertBefore(row, list.children[i] ?? null); });
    tellTimes();
    for (const node of long()) node.scrollTop = places.get(node.dataset.job) ?? 0;
    // A moved feed forgets where it was scrolled to.
    for (const feed of feeds.values()) if (list.contains(feed.node)) feed.log.scrollTop = feed.stuck ? feed.log.scrollHeight : feed.top;
    settle();
    kickActivity();
    if (held && !active!.isConnected) {
      // Where the page is scrolled to is the reader's choice too.
      const node = focusControl(held.job, held.role, { preventScroll: true });
      if (node instanceof HTMLInputElement && held.at !== null) node.setSelectionRange(held.at, held.at);
    }
  }

  // --- Wiring -----------------------------------------------------------------

  // Keep just one look-ahead draft. The native FIFO holds the rest. A
  // second dictation must never replace a review the user is still editing.
  let waitingDraft: Draft | null = null;
  let reading = false;
  let requested = false;
  function showDraft(draft: Draft): void {
    cardGeneration++;
    card = emptyCard();
    el<HTMLTextAreaElement>("task-text").value = "";
    adopt(draft, draft.task, null);
    go("factory");
    focusReview();
  }

  async function takeDraft(): Promise<void> {
    if (!drafting() || waitingDraft) return;
    if (reading) { requested = true; return; }
    const epoch = accountGeneration;
    reading = true;
    try {
      do {
        requested = false;
        const draft = await invoke<Draft | null>("tasks_pending_draft");
        if (epoch !== accountGeneration || !draft || typeof draft.draft_id !== "string"
            || draft.draft_id === card.draft?.draft_id) return;
        if (card.phase !== "empty" || !drafting() || el<HTMLTextAreaElement>("task-input").value.trim()) {
          waitingDraft = draft;
          renderCard();
          return;
        }
        showDraft(draft);
        requested = true;
      } while (requested && drafting());
    } catch {
      // No details from private tasks belong in the console.
    } finally {
      if (epoch === accountGeneration) reading = false;
    }
  }

  function clearPrivateState(): void {
    accountGeneration++; jobsGeneration++; projectsGeneration++; statusGeneration++;
    stopPolling();
    waitingDraft = null;
    reading = requested = false;
    jobs = null; jobsError = null; renderedJobs = "";
    projects = [];
    availability = { kind: "loading" };
    for (const map of [feeds, opened, confirming, answers, working, rowErrors]) map.clear();
    activityMissing = false;
    el("tasks-list").replaceChildren();
    el("tasks-message").hidden = true;
    el("tasks-badge").hidden = true;
    el("tab-factory").dataset.hover = tasksNow([]);
    el<HTMLTextAreaElement>("task-input").value = "";
    editorOpen = false;
    editing = null;
    loadEasyForm(null);
    easyStatus("");
    discard();
  }

  function setAccount(owner: string | null, canRun: boolean): void {
    const allowed = !!owner && canRun;
    if (account === owner && granted === allowed) return;
    const reset = account !== null;
    account = owner;
    granted = allowed;
    if (reset) clearPrivateState();
    if (settings) {
      renderEasy();
      void refreshStatus();
      void refreshJobs(true);
      void takeDraft();
    }
  }

  function wire(): void {
    if (isWindows()) el("talk-help-commands").lastElementChild!.textContent = "Voice commands apply only during regular dictation. A Factory draft never presses Enter.";
    el("task-compose").addEventListener("click", () => void compose(el<HTMLTextAreaElement>("task-input").value, null, "input"));
    el("task-input").addEventListener("keydown", event => {
      if (deliberateReturn(event) && (event.metaKey || event.ctrlKey)) { event.preventDefault(); void compose(el<HTMLTextAreaElement>("task-input").value, null, "input"); }
    });
    el("task-start").addEventListener("keydown", preventHeldActivation);
    el("task-start").addEventListener("click", event => void start(event));
    el("task-discard").addEventListener("click", () => {
      discard();
      el("task-input").focus();
    });
    el("task-answer-send").addEventListener("click", answer);
    el("task-answer").addEventListener("keydown", event => { if (deliberateReturn(event)) answer(); });
    function updateReview(): void {
      if (card.armed || cardStatus.tone === "error") say("");
      card.armed = false;
      renderCard();
    }
    el("task-browse").addEventListener("click", () => void chooseProject());
    el("task-project").addEventListener("change", () => {
      card.projectChosen = true;
      updateReview();
    });
    el("task-read-only").addEventListener("change", () => {
      card.readOnly = el<HTMLInputElement>("task-read-only").checked;
      updateReview();
    });
    el("task-retry").addEventListener("change", () => {
      card.retryProject = el<HTMLInputElement>("task-retry").checked
        ? el<HTMLSelectElement>("task-project").value : null;
      updateReview();
    });
    el("task-verify").addEventListener("change", () => {
      card.verify = el<HTMLInputElement>("task-verify").checked;
      updateReview();
    });
    el("task-keep-going").addEventListener("change", () => {
      const on = card.keepGoing = el<HTMLInputElement>("task-keep-going").checked;
      updateReview();
      // The next draft starts with the same choice.
      void apply(next => { next.task_keep_going = on; });
    });
    el("task-times").addEventListener("change", () => {
      card.times = Number(el<HTMLSelectElement>("task-times").value);
      updateReview();
    });
    el("task-text").addEventListener("input", () => { if (card.armed) { card.armed = false; say(""); renderCard(); } });

    el("start-notice-action").addEventListener("click", () => {
      if (turnedOn()) { void refreshStatus(true); return; }
      void apply(next => { next.factory_target = true; });
    });

    el("easy-edit").addEventListener("click", () => {
      editorOpen = !editorOpen;
      if (!editorOpen) { editing = null; loadEasyForm(null); easyStatus(""); }
      renderEasyControls();
      if (editorOpen) el("easy-label").focus();
    });
    preventHeldSubmit(el<HTMLInputElement>("easy-label"));
    el("easy-form").addEventListener("submit", event => { event.preventDefault(); submitEasy(); });
    el("easy-cancel").addEventListener("click", () => { editing = null; loadEasyForm(null); easyStatus(""); renderEasyControls(); });

    el("tasks-refresh").addEventListener("click", () => void refreshJobs(true));
    el("task-view-tasks").addEventListener("click", () => {
      el("tasks-list").scrollIntoView?.({ block: "start" });
      if (jobs?.length) focusControl(jobs[0].id, "row", { preventScroll: true });
    });
    el("tasks-message-action").addEventListener("click", () => {
      const target = el("tasks-message-action").dataset.target;
      if (target === "retry") void refreshJobs(true);
      else if (target === "compose") { el("start-tasks").scrollIntoView?.({ block: "start" }); el("task-input")?.focus(); }
    });

    el("task-next").addEventListener("click", () => {
      if (!drafting() || card.phase !== "empty" || !waitingDraft) return;
      const next = waitingDraft;
      waitingDraft = null;
      showDraft(next);
      void takeDraft();
    });
    // Register before draining. Events never carry private text.
    void listen("task-draft-ready", () => void takeDraft())
      .then(takeDraft)
      .catch(() => console.error("Keebye could not listen for task drafts"));
    void listen("notice-open", () => void goToTarget()).then(goToTarget).catch(() => {});
    void listen("tasks-changed", () => void refreshJobs())
      .catch(e => console.error("Keebye could not listen for task updates", e));
    // Keep job notifications live while minimized, but pause the 800 ms
    // activity loop. Recheck open tasks before resuming their saved cursors.
    document.addEventListener("visibilitychange", () => {
      if (document.hidden) stopPolling();
      else if (jobs?.some(wantsActivity)) void refreshJobs();
    });
    void refreshTargets();
    window.addEventListener("focus", () => { if (settings) { void refreshStatus(); void refreshJobs(); } });
  }

  /** Called on every settings render; `next` is the last known-good settings. */
  function render(next: Settings): void {
    const first = settings === null;
    const was = turnedOn();
    const changed = settings?.factory_destination !== next.factory_destination;
    if (changed) picking = null;
    if (card.armed && (changed || settings?.task_agent !== next.task_agent || settings?.task_autonomy_cap !== next.task_autonomy_cap)) {
      card.armed = false;
      say("");
    }
    settings = next;
    if (was && !turnedOn()) clearPrivateState();
    renderShortcut();
    renderProjectOptions();
    renderEasy();
    renderCard();
    if (changed || first || was !== turnedOn()) { void refreshStatus(); void refreshJobs(true); void takeDraft(); }
  }

  function viewOpened(tabId: string): void {
    if (!settings) return;
    if (tabId === "tab-factory") { void refreshStatus(); void refreshJobs(true); }
    else stopPolling();
  }

  const hasDraft = (): boolean => !!waitingDraft || card.phase !== "empty"
    || !!el<HTMLTextAreaElement>("task-input").value.trim();
  const hasWork = (): boolean => hasDraft() || !!jobs?.some(active);

  return { wire, render, renderShortcut, viewOpened, setAccount, hasDraft, hasWork };
}
