// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { EasyTask, Settings } from "../src/settings-types";
import type { Draft, Job } from "../src/tasks";
import { lostClicks } from "./first-click";

const ipc = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn(), emit: vi.fn(), close: vi.fn(), minimize: vi.fn(), toggleMaximize: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: ipc.invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: ipc.listen, emit: ipc.emit }));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => ipc }));
if (typeof localStorage === "undefined") Object.defineProperty(globalThis, "localStorage", { configurable: true, value: (globalThis as any).jsdom.window.localStorage });

const html = readFileSync("settings.html", "utf8");
const settle = async () => { for (let i = 0; i < 40; i++) await Promise.resolve(); };
function deferred<T>() {
  let resolve!: (value: T) => void; let reject!: (reason: unknown) => void;
  const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}
const el = <T extends HTMLElement = HTMLInputElement>(id: string) => document.getElementById(id) as T;
const calls = (command: string) => ipc.invoke.mock.calls.filter(([name]) => name === command).map(([, args]) => args);
const row = (id: string) => document.querySelector<HTMLElement>(`#tasks-list [data-job="${id}"]`)!;
const part = (id: string, role: string) => document.querySelector<HTMLInputElement>(`#tasks-list [data-job="${id}"][data-role="${role}"]`)!;

const projects = [{ id: "p-keebye", name: "keebye" }, { id: "p-site", name: "Website" }];
const easy: EasyTask[] = [
  { label: "Review my changes", task: "Review my uncommitted changes and list real problems", project: "p-site", autonomy: "read" },
  { label: "Explain failing tests", task: "Run the tests and explain what fails and why", project: null, autonomy: "read" },
];
const draft = (over: Partial<Draft> = {}): Draft => ({
  draft_id: "d1", project: { id: "p-keebye", name: "keebye" }, task: "Fix the pill staying on Listening after release",
  label: "keebye · builder", autonomy: "edit", question: null, hint: null, ...over,
});
const job = (id: string, state: Job["state"], over: Partial<Job> = {}): Job => ({
  id, label: "keebye · builder", project: "keebye", task: `Task ${id}`, state,
  question: state === "needs_you" ? "Should it also cover custom hotkeys?" : null,
  summary: state === "done" ? "Fixed in two files." : state === "failed" ? "The tests did not pass." : null,
  updated_at: "2026-11-23T10:00:00Z", ...over,
});

let settings: Settings;
let replies: Record<string, (args: any) => unknown>;
let events: Record<string, (event: { payload: unknown }) => void>;
let tasks: { wire(): void; render(next: Settings): void; viewOpened(tab: string): void; setAccount(id: string | null, granted: boolean): void };
let saves: number;
let removeWindowListeners: () => void;

/** The settings queue of `settings.ts`, reduced to what this module relies on. */
async function apply(mutate: (next: Settings) => void): Promise<boolean> {
  const next = structuredClone(settings);
  try { mutate(next); } catch { tasks.render(settings); return false; }
  if (JSON.stringify(next) === JSON.stringify(settings)) { tasks.render(settings); return false; }
  settings = next; saves++; tasks.render(settings);
  return true;
}

async function boot(over: Partial<Settings> = {}) {
  settings = { ...settings, ...over };
  const dashboard = await import("../src/dashboard");
  const module = await import("../src/tasks");
  tasks = module.createTasks(apply);
  dashboard.wireDashboard(() => {}, tasks.viewOpened);
  tasks.wire();
  tasks.setAccount("initial", true);
  tasks.render(settings);
  await settle();
}
async function composeFromInput(text = "fix the stuck pill in keebye") {
  el("task-input").value = text; el("task-compose").click(); await settle();
}

beforeEach(() => {
  vi.resetModules(); vi.resetAllMocks(); localStorage.clear();
  vi.spyOn(console, "error").mockImplementation(() => {});
  const registrations = vi.spyOn(window, "addEventListener");
  const documentEvents = vi.spyOn(document, "addEventListener");
  const timeouts = vi.spyOn(globalThis, "setTimeout");
  // The page of an earlier test must not go on looking for news in the next one.
  removeWindowListeners = () => {
    for (const { value } of timeouts.mock.results) clearTimeout(value);
    for (const [name, handler, options] of registrations.mock.calls) window.removeEventListener(name, handler, options);
    for (const [name, handler, options] of documentEvents.mock.calls) document.removeEventListener(name, handler, options);
  };
  document.documentElement.innerHTML = html;
  events = {}; saves = 0;
  settings = {
    factory_target: true, factory_destination: "tasks", task_autonomy_cap: "edit", easy_start_tasks: structuredClone(easy),
    hotkey: "RightCmd", dictionary: [], voice_snippets: [], history_enabled: true,
  } as unknown as Settings;
  replies = {
    tasks_status: () => ({ available: true, name: "Factory" }),
    tasks_projects: () => projects,
    tasks_compose: () => draft(),
    tasks_start: () => ({ job_id: "j9", label: "keebye · builder" }),
    tasks_list: () => [],
    dictation_availability: () => ({ available: true, reason: "ready" }),
    effective_model_status: () => ({ status: "ready" }),
    history_list: () => [],
    get_settings: () => settings,
  };
  ipc.listen.mockImplementation(async (name, callback) => { events[name] = callback; return () => {}; });
  ipc.invoke.mockImplementation(async (command, args) => {
    if (!replies[command]) throw `Command ${command} not found`;
    return replies[command](args);
  });
});
afterEach(() => { vi.useRealTimers(); removeWindowListeners(); vi.restoreAllMocks(); });

// --- Factory: compose and start ----------------------------------------------------------------

test("Start shows the workspace once tasks are available, with one button per easy task", async () => {
  await boot();
  expect(el("start-workspace").hidden).toBe(false); expect(el("start-notice").hidden).toBe(true); expect(el("start-loading").hidden).toBe(true);
  expect([...document.querySelectorAll("#easy-list button strong")].map(node => node.textContent)).toEqual(["Review my changes", "Explain failing tests"]);
  expect(el("task-card").dataset.state).toBe("empty"); expect(el("task-card-body").hidden).toBe(true);
  expect(el("task-status").getAttribute("aria-live")).toBe("polite");
});

test("an easy start click fills the card and asks the Factory to compose it", async () => {
  const reply = deferred<Draft>(); replies.tasks_compose = () => reply.promise;
  await boot();
  document.querySelector<HTMLButtonElement>("#easy-list button")!.click(); await settle();
  // Filled at once from the easy task, before the Factory answers.
  expect(el("task-card-body").hidden).toBe(false);
  expect(el("task-text").value).toBe(easy[0].task);
  expect(el("task-card-label").textContent).toBe("Review my changes");
  expect(el("task-autonomy").textContent).toBe("Read only");
  expect(el("task-project").value).toBe("p-site");
  expect(el("task-start").disabled).toBe(true);
  expect(calls("tasks_compose")).toEqual([{ text: easy[0].task }]);
  reply.resolve(draft({ task: "Review uncommitted changes", autonomy: "read" })); await settle();
  expect(el("task-card").dataset.state).toBe("ready");
  expect(el("task-text").value).toBe("Review uncommitted changes");
  // The easy task's own project wins over the one the Factory picked.
  expect(el("task-project").value).toBe("p-site");
  expect(el("task-start").disabled).toBe(false);
  el("task-start").click(); await settle();
  expect(calls("tasks_start")).toEqual([{ draftId: "d1", projectId: "p-site" }]);
});

test("composing typed text shows the task, its label and what it may do in plain words", async () => {
  await boot(); await composeFromInput();
  expect(calls("tasks_compose")).toEqual([{ text: "fix the stuck pill in keebye" }]);
  expect(el("task-card").dataset.state).toBe("ready");
  expect(el("task-text").value).toBe("Fix the pill staying on Listening after release");
  expect(el("task-card-label").textContent).toBe("keebye · builder");
  expect(el("task-autonomy").textContent).toBe("Edit files");
  expect(el("task-card-agent").textContent).toBe("Claude Code or Codex");
  expect(el("task-question").hidden).toBe(true);
  expect(el("task-input").value).toBe("");
  expect(el("task-status").textContent).toContain("Ready");
  for (const [level, words] of [["read", "Read only"], ["edit_pr", "Edit files · extra review"]] as const) {
    replies.tasks_compose = () => draft({ autonomy: level, draft_id: level }); await composeFromInput("again");
    expect(el("task-autonomy").firstChild!.textContent).toBe(words);
  }
  expect(document.getElementById("panel-factory")!.textContent).not.toMatch(/draft_id|scope|edit_pr/);
});

test("empty text is not sent to the Factory", async () => {
  await boot(); await composeFromInput("   ");
  expect(calls("tasks_compose")).toHaveLength(0);
  expect(el("task-status").textContent).toContain("Say or type"); expect(document.activeElement?.id).toBe("task-input");
});

test("a rejected compose keeps the words, says why and can be tried again", async () => {
  replies.tasks_compose = () => { throw "Factory is busy. Try again in a moment."; };
  await boot(); await composeFromInput("fix the pill");
  expect(el("task-card").dataset.state).toBe("failed");
  expect(el("task-status").textContent).toBe("Could not compose the task: Factory is busy. Try again in a moment.");
  expect(el("task-status").dataset.tone).toBe("error");
  expect(el("task-input").value).toBe("fix the pill"); expect(el("task-text").value).toBe("fix the pill");
  expect(el("task-start").textContent).toBe("Try again"); expect(el("task-start").disabled).toBe(false);
  expect(calls("tasks_start")).toHaveLength(0);
  replies.tasks_compose = () => draft();
  el("task-start").click(); await settle();
  expect(calls("tasks_compose")).toHaveLength(2);
  expect(el("task-card").dataset.state).toBe("ready"); expect(el("task-start").textContent).toBe("Start task");
});

test("a question from the Factory is shown, and answering composes again with the answer added", async () => {
  replies.tasks_compose = () => draft({ question: "Which pill: the overlay or the menu bar?" });
  await boot(); await composeFromInput("fix the pill");
  expect(el("task-question").hidden).toBe(false);
  expect(el("task-question-text").textContent).toBe("Which pill: the overlay or the menu bar?");
  expect(document.querySelector('label[for="task-answer"]')).not.toBeNull();
  el("task-answer-send").click(); await settle();
  expect(calls("tasks_compose")).toHaveLength(1); // An empty answer is not sent.
  replies.tasks_compose = () => draft({ draft_id: "d2", task: "Fix the overlay pill", question: null });
  el("task-answer").value = "the overlay"; el("task-answer-send").click(); await settle();
  const text = calls("tasks_compose")[1].text as string;
  expect(text.startsWith("fix the pill")).toBe(true); expect(text.endsWith("the overlay")).toBe(true);
  expect(text).toContain("Which pill");
  expect(el("task-question").hidden).toBe(true); expect(el("task-text").value).toBe("Fix the overlay pill");
  el("task-start").click(); await settle();
  expect(calls("tasks_start")[0].draftId).toBe("d2");
});

test("the project is the Factory's pick, then Keebye's hint, then a clear request to choose", async () => {
  await boot();
  replies.tasks_compose = () => draft({ project: { id: "p-site", name: "Website" }, hint: "keebye" });
  await composeFromInput("one"); expect(el("task-project").value).toBe("p-site");
  replies.tasks_compose = () => draft({ project: null, hint: "KEEBYE" });
  await composeFromInput("two"); expect(el("task-project").value).toBe("p-keebye");
  replies.tasks_compose = () => draft({ project: null, hint: null });
  await composeFromInput("three");
  expect(el("task-project").value).toBe(""); expect(el("task-project").dataset.empty).toBe("true");
  expect(el<HTMLSelectElement>("task-project").selectedOptions[0].textContent).toBe("Choose a project…");
  expect(el("task-project-hint").hidden).toBe(false);
  el("task-start").click(); await settle();
  expect(calls("tasks_start")).toHaveLength(0);
  expect(el("task-status").textContent).toBe("Choose a project first."); expect(document.activeElement?.id).toBe("task-project");
  el("task-project").value = "p-site"; el("task-project").dispatchEvent(new Event("change", { bubbles: true }));
  expect(el("task-project-hint").hidden).toBe(true);
  el("task-start").click(); await settle();
  expect(calls("tasks_start")).toEqual([{ draftId: "d1", projectId: "p-site" }]);
});

const picked = { id: "chosen:2", name: "keebye", detail: "/Volumes/QA/feature/keebye" };

test("Browse pins a user-picked checkout to this draft and asks again before edits", async () => {
  replies.tasks_choose_project = () => picked;
  await boot({ task_autonomy_cap: "read" }); await composeFromInput();
  el("task-start").click();
  expect(el("task-start").dataset.confirm).toBe("true");
  el("task-browse").click(); await settle();
  expect(calls("tasks_choose_project")).toEqual([{ draftId: "d1" }]);
  expect(el("task-project").value).toBe(picked.id);
  expect(el("task-project-path").textContent).toBe(picked.detail);
  expect(el("task-start").dataset.confirm).toBe("false");
  expect(el<HTMLSelectElement>("easy-project").querySelector('[value="chosen:2"]')).toBeNull();
  el("task-start").click();
  expect(calls("tasks_start")).toEqual([]);
  el("task-start").click(); await settle();
  expect(calls("tasks_start")).toEqual([{ draftId: "d1", projectId: picked.id, confirmed: true }]);
});

test("cancelled project selection leaves the draft and access untouched", async () => {
  const wait = deferred<null>();
  replies.tasks_choose_project = () => wait.promise;
  await boot(); await composeFromInput();
  el("task-read-only").click();
  el("task-browse").click(); el("task-browse").click(); await settle();
  expect(el("task-start").disabled).toBe(true);
  expect(el("task-project").disabled).toBe(true);
  expect(calls("tasks_choose_project")).toHaveLength(1);
  wait.resolve(null); await settle();
  expect(el("task-project").value).toBe("p-keebye");
  expect(el("task-read-only").checked).toBe(true);
  expect(el("task-start").disabled).toBe(false);
  expect(calls("tasks_start")).toHaveLength(0);
});

test.each(["account", "discard", "destination"])("late chosen paths do not cross a change of %s", async change => {
  const wait = deferred<typeof picked>();
  replies.tasks_choose_project = () => wait.promise;
  await boot(); await composeFromInput();
  el("task-browse").click(); await settle();
  if (change === "account") tasks.setAccount("another", true);
  if (change === "discard") el("task-discard").click();
  if (change === "destination") await apply(s => { s.factory_destination = "chatgpt"; });
  wait.resolve(picked); await settle();
  await apply(s => { s.factory_destination = "tasks"; });
  await composeFromInput();
  expect(el("task-project").value).toBe("p-keebye");
  expect(el("task-browse").disabled).toBe(false);
  expect(el("task-project-path").textContent).toBe("");
  expect(document.body.textContent).not.toContain(picked.detail);
  expect(calls("tasks_start")).toHaveLength(0);
});

test("a session-only project remains visible by its exact path across refreshes", async () => {
  replies.tasks_projects = () => [{ id: "/work/keebye", name: "keebye" }, picked];
  replies.tasks_compose = () => draft({ project: null, hint: "keebye" });
  await boot(); await composeFromInput();
  expect(el("task-project").value).toBe("");
  const names = [...el<HTMLSelectElement>("task-project").options].map(option => option.text);
  expect(names.some(name => name.includes(picked.detail))).toBe(true);
  expect(names.some(name => name.includes("/work/keebye"))).toBe(true);
  el("task-project").value = picked.id;
  el("task-project").dispatchEvent(new Event("change"));
  tasks.viewOpened("tab-factory"); await settle();
  expect(el("task-project-path").textContent).toBe(picked.detail);
});

test("a missing saved folder never silently falls back to another repository", async () => {
  replies.tasks_projects = () => [projects[0]];
  await boot(); document.querySelector<HTMLButtonElement>("#easy-list button")!.click(); await settle();
  expect(el("task-project").value).toBe("");
  el("task-start").click();
  expect(calls("tasks_start")).toHaveLength(0);
});

test("a project the Factory picked stays selectable when the project list could not be read", async () => {
  replies.tasks_projects = () => { throw "not available"; };
  await boot(); await composeFromInput();
  expect(el("task-project").value).toBe("p-keebye");
  expect([...el<HTMLSelectElement>("task-project").options].map(option => option.textContent)).toEqual(["Choose a project…", "keebye"]);
});

test("the review card identifies the selected agent and clears stale artwork", async () => {
  await boot();
  for (const [specialist, name, icon] of [
    ["claude", "Claude Code", "claude-code"], ["Codex", "Codex", "codex"], ["builder", "builder", null],
    ["constructor", "constructor", null],
  ] as const) {
    replies.tasks_compose = () => draft({ specialist });
    await composeFromInput();
    const agent = el("task-card-agent");
    expect(agent.textContent).toBe(name);
    expect(agent.querySelector("img")?.getAttribute("src")).toBe(icon ? "/icons/apps/" + icon + ".png" : undefined);
  }
});

test("a task can be downgraded to read-only and an extra review costs a separate turn", async () => {
  replies.tasks_compose = () => draft({ autonomy: "edit", specialist: "Claude Code" });
  await boot({ task_autonomy_cap: "read" }); await composeFromInput();
  expect(el("task-read-wrap").hidden).toBe(false);
  expect(el("task-verify").checked).toBe(false);
  expect(el("task-verify-detail").textContent).toMatch(/shell tests/);
  el("task-start").click();
  expect(el("task-start").dataset.confirm).toBe("true");
  el("task-verify").click();
  expect(el("task-start").dataset.confirm).toBe("false");
  el("task-start").click(); await settle();
  expect(calls("tasks_start")).toHaveLength(0);
  el("task-read-only").click();
  expect(el("task-start").dataset.confirm).toBe("false");
  expect(el("task-autonomy").textContent).toBe("Read only");
  expect(el("task-verify-title").textContent).not.toContain("fix");
  el("task-start").click(); await settle();
  expect(calls("tasks_start")).toEqual([{ draftId: "d1", projectId: "p-keebye", autonomy: "read", verify: true }]);
  await composeFromInput("second");
  expect(el("task-verify").checked).toBe(false);
  expect(el("task-read-only").checked).toBe(false);
});

test("read-only presets cannot become editable when the agent guesses edit", async () => {
  replies.tasks_compose = () => draft({ autonomy: "edit" });
  await boot(); document.querySelector<HTMLButtonElement>("#easy-list button")!.click(); await settle();
  expect(el("task-read-wrap").hidden).toBe(true);
  expect(el("task-autonomy").textContent).toBe("Read only");
  el("task-start").click(); await settle();
  expect(calls("tasks_start")).toEqual([{ draftId: "d1", projectId: "p-site", autonomy: "read" }]);
});

test("a task that only seems to ask starts read-only, and clearing the limit allows edits", async () => {
  replies.tasks_compose = () => draft({ autonomy: "read" });
  await boot({ task_autonomy_cap: "read" }); await composeFromInput();
  expect(el("task-read-wrap").hidden).toBe(false);
  expect(el("task-read-only").checked).toBe(true);
  expect(el("task-autonomy").textContent).toBe("Read only");
  el("task-read-only").click();
  expect(el("task-autonomy").firstChild!.textContent).toBe("Edit files");
  el("task-start").click(); await settle();
  expect(calls("tasks_start")).toHaveLength(0);
  expect(el("task-start").textContent).toBe("Confirm local edits");
  el("task-start").click(); await settle();
  expect(calls("tasks_start")).toEqual([{ draftId: "d1", projectId: "p-keebye", confirmed: true, autonomy: "edit" }]);
});

test("an easy task saved with editing is not limited by its wording", async () => {
  replies.tasks_compose = () => draft({ autonomy: "read" });
  await boot({ easy_start_tasks: [{ label: "Tests", task: "Repară testele care pică", project: "p-keebye", autonomy: "edit" }] });
  document.querySelector<HTMLButtonElement>("#easy-list button")!.click(); await settle();
  expect(el("task-read-only").checked).toBe(false);
  expect(el("task-autonomy").textContent).toBe("Edit files");
  el("task-start").click(); await settle();
  expect(calls("tasks_start")).toEqual([{ draftId: "d1", projectId: "p-keebye", autonomy: "edit" }]);
});

test("composing again with an answer never lifts the limit to reading", async () => {
  replies.tasks_compose = () => draft({ autonomy: "edit", question: "Which test?" });
  await boot(); await composeFromInput();
  el("task-read-only").click();
  el("task-answer").value = "The login test"; el("task-answer-send").click(); await settle();
  expect(calls("tasks_compose")).toHaveLength(2);
  expect(el("task-read-only").checked).toBe(true);
  expect(el("task-autonomy").textContent).toBe("Read only");
});

test("a legacy publishing prompt always reconfirms, even on a legacy profile", async () => {
  replies.tasks_compose = () => draft({ autonomy: "edit_pr" });
  await boot({ task_autonomy_cap: "edit_pr" }); await composeFromInput();
  el("task-start").click(); await settle();
  expect(calls("tasks_start")).toHaveLength(0);
  expect(el("task-status").textContent).toContain("locally");
  el("task-start").click(); await settle();
  expect(calls("tasks_start")[0].confirmed).toBe(true);
});

test("an empty project list cannot start an unscoped agent", async () => {
  replies.tasks_compose = () => draft({ project: null });
  replies.tasks_projects = () => [];
  await boot(); await composeFromInput();
  el("task-start").click(); await settle();
  expect(calls("tasks_start")).toHaveLength(0);
  expect(el("task-project-hint").textContent).toMatch(/Git/);
});

test("extra review is reported separately from completion or an unverified pass", async () => {
  replies.tasks_list = () => [
    job("1", "running", { verification: "pending" }), job("2", "running", { verification: "running" }),
    job("3", "done", { verification: "reported_pass" }), job("4", "done", { verification: "unverified" }),
    job("5", "cancelled", { verification: "skipped" }), job("6", "done"), job("7", "done", { verification: "checks_failed" }),
    job("8", "done", { verification: "unfinished" }),
  ];
  await boot();
  expect([...el("tasks-list").querySelectorAll(".review-state")].map(node => node.textContent)).toEqual([
    "Review queued", "Review in progress", "Agent reported passing checks", "Checks unverified", "Review skipped", "A local check still failed",
    "Review did not finish",
  ]);
});

test.each(["lost", "moved", "hidden"])("task confirmation stays visible and handles %s focus after a slow refusal", async state => {
  const request = deferred<void>();
  replies.tasks_compose = () => draft({ autonomy: "edit" });
  replies.tasks_start = () => request.promise;
  await boot({ task_autonomy_cap: "read" });
  el("tab-factory").click(); await settle();
  await composeFromInput();
  const status = el("task-status");
  const button = el("task-start");
  const reveal = status.scrollIntoView = vi.fn();
  button.focus();
  button.click(); await settle();
  expect(status.textContent).toContain("locally");
  expect(reveal).toHaveBeenCalledWith(expect.objectContaining({ block: "nearest" }));
  expect(document.activeElement).toBe(button);
  button.click(); await settle();
  expect(button.disabled).toBe(true);
  // A disabled button loses focus in a webview, but not in jsdom.
  button.blur();
  if (state === "moved") el("task-input").focus();
  if (state === "hidden") el("tab-settings").click();
  const prior = document.activeElement;
  reveal.mockClear();
  request.reject("Check access and try again."); await settle();
  expect(button.disabled).toBe(false);
  expect(button.dataset.confirm).toBe("false");
  expect(status.textContent).toContain("Could not start");
  expect(document.activeElement).toBe(state === "lost" ? button : prior);
  if (state === "lost") expect(reveal).toHaveBeenCalledWith(expect.objectContaining({ block: "nearest" }));
  else expect(reveal).not.toHaveBeenCalled();
});

test("a task beyond the limit needs a second, differently worded click", async () => {
  replies.tasks_compose = () => draft({ autonomy: "edit_pr" });
  await boot(); await composeFromInput();
  expect(el("task-autonomy").textContent).toContain("Local edits only");
  expect(el("task-start").textContent).toBe("Start task");
  el("task-start").click(); await settle();
  expect(calls("tasks_start")).toHaveLength(0);
  expect(el("task-start").textContent).toBe("Confirm local edits");
  expect(el("task-start").dataset.confirm).toBe("true");
  expect(el("task-status").textContent).toContain("locally");
  // The second half of a double-click is not a decision.
  el("task-start").dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 2 })); await settle();
  expect(calls("tasks_start")).toHaveLength(0);
  el("task-start").click(); await settle();
  expect(calls("tasks_start")).toEqual([{ draftId: "d1", confirmed: true, projectId: "p-keebye" }]);
  expect(el("task-card").dataset.state).toBe("empty");
  expect(el("task-status").textContent).toBe("Started: keebye · builder. Follow it below.");
  expect(el("task-view-tasks").hidden).toBe(false);
});

test.each([["edit", "edit"], ["read", "edit"], ["read", "read"]] as const)("a %s task under a %s limit starts on one click", async (autonomy, cap) => {
  replies.tasks_compose = () => draft({ autonomy });
  await boot({ task_autonomy_cap: cap }); await composeFromInput();
  el("task-start").click(); await settle();
  expect(calls("tasks_start")).toHaveLength(1);
});

test("accepting a composition or holding Return never submits a reply to the agent", async () => {
  await openTasks(allStates());
  const field = part("needs", "answer");
  field.value = "まだ入力中";
  for (const flags of [{ isComposing: true }, { repeat: true }, { keyCode: 229 }]) {
    field.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, ...flags }));
    await settle();
    expect(calls("tasks_respond")).toHaveLength(0);
  }
  expect(part("needs", "answer").value).toBe("まだ入力中");
});

test("only new drafts inherit the saved extra review and each task can opt out", async () => {
  await boot();
  await composeFromInput();
  await apply(next => { next.task_review_by_default = true; });
  expect(el("task-verify").checked).toBe(false);
  el("task-discard").click();
  await composeFromInput();
  expect(el("task-verify").checked).toBe(true);
  el("task-verify").click();
  tasks.render(settings);
  expect(el("task-verify").checked).toBe(false);
  el("task-start").click(); await settle();
  expect(calls("tasks_start")).toEqual([{ draftId: "d1", projectId: "p-keebye" }]);
  await composeFromInput();
  expect(el("task-verify").checked).toBe(true);
  el("task-start").click(); await settle();
  expect(calls("tasks_start")[1]).toEqual({ draftId: "d1", projectId: "p-keebye", verify: true });
});

test("a repeated key press never confirms project edits", async () => {
  replies.tasks_compose = () => draft({ autonomy: "edit" });
  await boot({ task_autonomy_cap: "read" });
  await composeFromInput();
  const start = el("task-start");
  start.click();
  expect(start.dataset.confirm).toBe("true");
  for (const key of ["Enter", " "]) {
    const held = new KeyboardEvent("keydown", { key, repeat: true, cancelable: true });
    start.dispatchEvent(held);
    expect(held.defaultPrevented).toBe(true);
    const tap = new KeyboardEvent("keydown", { key, cancelable: true });
    start.dispatchEvent(tap);
    expect(tap.defaultPrevented).toBe(false);
  }
  expect(calls("tasks_start")).toEqual([]);
});

test("drafting moves the keyboard to the review field without stealing focus on a late reply", async () => {
  await boot();
  el("tab-factory").click();
  el("task-input").focus();
  await composeFromInput();
  expect(document.activeElement).toBe(el("task-text"));
  el("task-discard").click();
  expect(document.activeElement).toBe(el("task-input"));
  const slow = deferred<Draft>();
  replies.tasks_compose = () => slow.promise;
  await composeFromInput();
  el("draft-enabled").focus();
  slow.resolve(draft());
  await settle();
  expect(document.activeElement).toBe(el("draft-enabled"));
});

test("changing the task or raising the limit withdraws a pending confirmation", async () => {
  replies.tasks_compose = () => draft({ autonomy: "edit" });
  await boot({ task_autonomy_cap: "read" }); await composeFromInput();
  el("task-start").click(); await settle();
  expect(el("task-start").dataset.confirm).toBe("true");
  el("task-text").value = "Fix the pill and add a test"; el("task-text").dispatchEvent(new Event("input", { bubbles: true }));
  expect(el("task-start").textContent).toBe("Start task");
  el("task-start").click(); await settle();
  await apply(next => { next.task_autonomy_cap = "edit"; });
  expect(el("task-start").textContent).toBe("Start task"); expect(calls("tasks_start")).toHaveLength(0);
  el("task-start").click(); await settle();
  // Editing changes the reviewed scope even after the permission was raised.
  expect(calls("tasks_start")).toHaveLength(0);
  el("task-start").click(); await settle();
  expect(calls("tasks_start")).toEqual([{ draftId: "d1", confirmed: true, projectId: "p-keebye", task: "Fix the pill and add a test" }]);
});

test("a rejected start keeps the card and asks again for confirmation", async () => {
  replies.tasks_compose = () => draft({ autonomy: "edit_pr" });
  replies.tasks_start = () => { throw "This task took too long to confirm. Compose it again."; };
  await boot(); await composeFromInput();
  el("task-start").click(); el("task-start").click(); await settle();
  expect(el("task-card").dataset.state).toBe("ready");
  expect(el("task-status").textContent).toContain("took too long to confirm");
  expect(el("task-start").textContent).toBe("Start task"); expect(el("task-start").disabled).toBe(false);
});

test("Discard clears the card and a late compose reply cannot bring it back", async () => {
  const slow = deferred<Draft>(); replies.tasks_compose = () => slow.promise;
  await boot(); await composeFromInput("first");
  el("task-discard").click();
  expect(el("task-card").dataset.state).toBe("empty"); expect(el("task-text").value).toBe("");
  slow.resolve(draft()); await settle();
  expect(el("task-card").dataset.state).toBe("empty"); expect(el("task-status").textContent).toBe("");
});

test("only the newest compose reply reaches the card", async () => {
  const first = deferred<Draft>(); const second = deferred<Draft>(); let asked = 0;
  replies.tasks_compose = () => (++asked === 1 ? first : second).promise;
  await boot(); await composeFromInput("first");
  document.querySelectorAll<HTMLButtonElement>("#easy-list button")[1].click(); await settle();
  second.resolve(draft({ draft_id: "new", task: "Newer task" })); await settle();
  first.resolve(draft({ draft_id: "old", task: "Older task" })); await settle();
  expect(el("task-text").value).toBe("Newer task");
  el("task-start").click(); await settle();
  expect(calls("tasks_start")[0].draftId).toBe("new");
});

test("queued spoken tasks never overwrite an edited review or start on their own", async () => {
  await boot(); await composeFromInput();
  el("task-text").value = "A carefully revised request";
  el("task-text").dispatchEvent(new Event("input"));
  const queue = [draft({ draft_id: "b", task: "Second", translated: true }), draft({ draft_id: "c", task: "Third" })];
  replies.tasks_pending_draft = () => queue.shift() ?? null;
  events["task-draft-ready"]({ payload: null });
  events["task-draft-ready"]({ payload: null });
  await settle();
  expect(el("task-text").value).toBe("A carefully revised request");
  expect(el("task-queued").hidden).toBe(false);
  expect(el("task-next").disabled).toBe(true);
  el("task-discard").click();
  el("task-next").click(); await settle();
  expect(el("task-text").value).toBe("Second");
  expect(el("task-text").labels?.[0].textContent).toBe("English translation · Check names and numbers");
  expect(el("task-queued").hidden).toBe(false);
  el("task-discard").click();
  el("task-next").click(); await settle();
  expect(el("task-text").value).toBe("Third");
  expect(el("task-text").labels?.[0].textContent).toBe("Task");
  expect(el("task-queued").hidden).toBe(true);
  expect(calls("tasks_start")).toEqual([]);
});

test("a new login cannot see stale jobs, draft events, typed tasks or late replies", async () => {
  replies.tasks_list = () => [job("old", "done")];
  const pending = deferred<Draft>();
  await boot(); await composeFromInput();
  el("task-input").value = "private prompt";
  replies.tasks_pending_draft = () => pending.promise;
  events["task-draft-ready"]({ payload: null }); await settle();
  replies.tasks_list = () => [];
  replies.tasks_pending_draft = () => null;
  tasks.setAccount(null, false);
  expect(el("task-input").value).toBe("");
  expect(el("task-text").value).toBe("");
  expect(el("tasks-list").textContent).not.toContain("Task old");
  tasks.setAccount("replacement", true);
  pending.resolve(draft({ draft_id: "private", task: "unrelated" })); await settle();
  expect(el("task-queued").hidden).toBe(true);
  expect(el("task-text").value).toBe("");
  expect(el("task-card").dataset.state).toBe("empty");
  expect(el("tasks-list").textContent).not.toContain("Task old");
});

test("disabling Factory cancels an outstanding compose and clears the project list", async () => {
  const pending = deferred<Draft>();
  replies.tasks_compose = () => pending.promise;
  await boot(); await composeFromInput();
  await apply(next => { next.factory_target = false; });
  pending.resolve(draft()); await settle();
  expect(el("task-project").children).toHaveLength(1);
  expect(el("task-text").value).toBe("");
  expect(el("task-input").value).toBe("");
  expect(el("task-card").dataset.state).toBe("empty");
  expect(el("start-workspace").hidden).toBe(true);
  await apply(next => { next.factory_target = true; });
  expect(el("task-card").dataset.state).toBe("empty");
});

test("a task-draft event fills the card and opens Factory", async () => {
  await boot();
  el("tab-settings").click();
  expect(el("panel-factory").hidden).toBe(true);
  replies.tasks_pending_draft = () => draft({ draft_id: "spoken", task: "Add a test for the pill", autonomy: "read", hint: "keebye" });
  events["task-draft-ready"]({ payload: null }); await settle();
  expect(calls("tasks_start")).toHaveLength(0);
  expect(document.activeElement).toBe(el("task-text"));
  expect(el("panel-factory").hidden).toBe(false); expect(el("tab-factory").getAttribute("aria-selected")).toBe("true");
  expect(el("task-card").dataset.state).toBe("ready");
  expect(el("task-text").value).toBe("Add a test for the pill");
  expect(el("task-project").value).toBe("p-keebye"); expect(el("task-autonomy").textContent).toBe("Read only");
  expect(calls("tasks_compose")).toHaveLength(0);
  el("task-start").click(); await settle();
  expect(calls("tasks_start")).toEqual([{ draftId: "spoken", projectId: "p-keebye" }]);
  replies.tasks_pending_draft = () => null;
  events["task-draft-ready"]({ payload: { task: "no id" } }); await settle();
  expect(el("task-card").dataset.state).toBe("empty");
});

test("Factory offers one activation switch for coding tasks", async () => {
  const over = {factory_target: false};
  const sentence = "Turn on Factory to create a coding task";
  const button = "Turn on Factory";
  await boot(over);
  expect(calls("tasks_status")).toHaveLength(0);
  expect(el("start-workspace").hidden).toBe(true); expect(el("start-notice").hidden).toBe(false);
  expect(el("start-notice-text").textContent).toContain(sentence);
  expect(el("start-notice-action").textContent).toBe(button);
  el("start-notice-action").click(); await settle();
  expect(settings.factory_target).toBe(true);
  expect(el("start-workspace").hidden).toBe(false); expect(el("start-notice").hidden).toBe(true);
});

const everyState = () => [job("a", "needs_you"), job("b", "running"), job("c", "done"), job("d", "failed", { limit }), job("e", "cancelled"), job("f", "queued"), job("g", "running", { limit })];
const limit = { resets_at: "2026-11-23T14:00:00Z", retry_at: null, other_agent: "Codex" };
const easyEdit = async () => { el("easy-edit").click(); await settle(); };
test.each<[string, () => Promise<unknown>]>([
  ["a drafted task and the easy tasks", async () => { await composeFromInput(); await easyEdit(); expect(el("task-start").textContent).toBe("Start task"); expect(document.querySelectorAll(".easy-button")).toHaveLength(easy.length); }],
  ["a draft that asks something", async () => { replies.tasks_compose = () => draft({ question: "Which page?" }); await composeFromInput(); expect(el("task-question").hidden).toBe(false); }],
  ["a draft that wants a second click", async () => { await composeFromInput(); el("task-keep-going").click(); el("task-start").click(); await settle(); expect(el("task-start").textContent).toBe("Confirm local edits"); }],
  ["a draft without a project", async () => { replies.tasks_compose = () => draft({ project: null }); await composeFromInput(); expect(el("task-project-hint").hidden).toBe(false); }],
  ["a draft that failed", async () => { replies.tasks_compose = () => { throw "No answer."; }; await composeFromInput(); expect(el("task-start").textContent).toBe("Try again"); }],
  ["a task that is starting", async () => { replies.tasks_start = () => new Promise(() => {}); await composeFromInput(); el("task-start").click(); await settle(); expect(el("task-start").textContent).toBe("Starting…"); }],
  ["what a task did", async () => { part("c", "activity-toggle").click(); await settle(); expect(row("c").querySelector(".activity")).not.toBeNull(); }],
  ["the question whether to stop", async () => { part("b", "cancel").click(); await settle(); expect(part("b", "cancel-confirm")).not.toBeNull(); }],
])("the click that brings the window to the front counts with %s", async (_, prepare) => {
  replies.tasks_list = everyState;
  replies.tasks_activity = () => ({ lines: [{ seq: 1, at: 1, kind: "run", title: "npm test", detail: null }], next: 2, running: false });
  await boot(); el("tab-factory").click(); await settle(); await prepare();
  expect(await lostClicks(async () => { window.dispatchEvent(new Event("focus")); await settle(); })).toEqual([]);
  expect(await lostClicks(async () => { events["tasks-changed"]({ payload: null }); await settle(); })).toEqual([]);
});

test("a task that goes on takes no click away, not from the others and not from itself", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  replies.tasks_list = everyState;
  await boot(); el("tab-factory").click(); await settle();
  const goesOn = (summary: string) => async () => { replies.tasks_list = () => everyState().map(each => each.id === "b" ? { ...each, summary } : each); events["tasks-changed"]({ payload: null }); await settle(); };
  const lost = await lostClicks(goesOn("Reading files"));
  expect(row("b").textContent).toContain("Reading files");
  expect(lost).toEqual(expect.arrayContaining(["cancel"])); expect(lost).not.toEqual(expect.arrayContaining(["again"]));
  // Under a press even its own row waits, and then catches up.
  expect(await lostClicks(goesOn("Running the tests"), part("b", "cancel"))).toEqual([]);
  expect(row("b").textContent).toContain("Reading files");
  await vi.advanceTimersByTimeAsync(60); await settle();
  expect(row("b").textContent).toContain("Running the tests");
  // A press that never ends, as after a drag, does not hold the news for good.
  expect(await lostClicks(async () => { await goesOn("Done soon")(); await vi.advanceTimersByTimeAsync(2100); await settle(); }, part("b", "cancel"))).not.toEqual([]);
});

test("the time that has passed since the last look is told without drawing the tasks again", async () => {
  vi.useFakeTimers({ toFake: ["Date"] }); vi.setSystemTime(new Date("2026-11-23T10:02:00Z"));
  replies.tasks_list = everyState;
  await boot(); el("tab-factory").click(); await settle();
  expect(row("c").querySelector("time")!.textContent).toBe("2 min ago");
  vi.setSystemTime(new Date("2026-11-23T10:09:00Z"));
  expect(await lostClicks(async () => { window.dispatchEvent(new Event("focus")); await settle(); })).toEqual([]);
  expect(row("c").querySelector("time")!.textContent).toBe("9 min ago");
});

test("Factory with no agent is explained, and Check again recovers", async () => {
  replies.tasks_status = () => ({ available: false, name: null });
  await boot();
  expect(el("start-workspace").hidden).toBe(true);
  expect(el("start-notice-text").textContent).toContain("Install Claude Code or Codex");
  expect(el("start-notice-action").textContent).toBe("Check again");
  replies.tasks_status = () => ({ available: false, name: "Factory" });
  el("start-notice-action").click(); await settle();
  expect(el("start-notice-text").textContent).toContain("desktop apps work without them");
  replies.tasks_status = () => ({ available: true, name: "Factory" });
  el("start-notice-action").click(); await settle();
  expect(el("start-workspace").hidden).toBe(false);
  expect(saves).toBe(0);
});

test("commands that reject with 'not available', or do not exist, never break the page", async () => {
  for (const command of ["tasks_status", "tasks_projects", "tasks_list"]) replies[command] = () => { throw "Tasks are not available"; };
  await boot();
  expect(el("start-notice-text").textContent).toBe("Tasks are not ready: Tasks are not available");
  expect(el("start-workspace").hidden).toBe(true);
  el("tab-factory").click(); await settle();
  expect(el("tasks-message-text").textContent).toBe("Could not load your tasks: Tasks are not available");
  expect(el("tasks-message-action").textContent).toBe("Try again");
  for (const command of ["tasks_status", "tasks_projects", "tasks_list"]) delete replies[command];
  el("tasks-message-action").click(); el("tab-factory").click(); await settle();
  expect(el("start-notice-text").textContent).toBe("Tasks are not ready: Tasks are not available in this version of Keebye.");
  expect(el("tasks-message-text").textContent).toContain("not available in this version");
  expect(document.body.textContent).not.toMatch(/Command tasks_|TypeError/);
});

test("a late status reply cannot hide the notice after tasks were turned off", async () => {
  const slow = deferred<{ available: boolean; name: string | null }>(); replies.tasks_status = () => slow.promise;
  await boot();
  expect(el("start-loading").hidden).toBe(false);
  await apply(next => { next.factory_target = false; });
  slow.resolve({ available: true, name: "Factory" }); await settle();
  expect(el("start-notice").hidden).toBe(false); expect(el("start-workspace").hidden).toBe(true);
});

// --- Easy start editing -----------------------------------------------------

function fillEasy(label: string, task: string, project = "", autonomy = "read") {
  el("easy-label").value = label; el("easy-task").value = task; el("easy-project").value = project; el("easy-autonomy").value = autonomy;
  el("easy-form").dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
}
test("easy tasks can be added, changed and deleted, and are saved through settings", async () => {
  await boot();
  expect(el("easy-editor").hidden).toBe(true);
  el("easy-edit").click();
  expect(el("easy-editor").hidden).toBe(false); expect(el("easy-edit").getAttribute("aria-expanded")).toBe("true");
  fillEasy("", "missing a name"); await settle();
  expect(saves).toBe(0); expect(el("easy-status").textContent).toContain("name");
  fillEasy("Add tests", "Write tests for this branch", "p-keebye", "edit"); await settle();
  expect(settings.easy_start_tasks[2]).toEqual({ label: "Add tests", task: "Write tests for this branch", project: "p-keebye", autonomy: "edit" });
  expect(el("easy-label").value).toBe(""); expect(el("easy-status").textContent).toBe("Saved");
  expect(document.querySelectorAll("#easy-list button")).toHaveLength(3);
  expect(document.querySelectorAll("#easy-list button")[2].textContent).toContain("Edit files · keebye");

  document.querySelector<HTMLButtonElement>('#easy-manage button[aria-label="Change easy task Review my changes"]')!.click();
  expect(el("easy-task").value).toBe(easy[0].task); expect(el("easy-project").value).toBe("p-site"); expect(el("easy-save").textContent).toBe("Save task");
  fillEasy("Review", easy[0].task, "", "edit"); await settle();
  expect(settings.easy_start_tasks[0]).toEqual({ label: "Review", task: easy[0].task, project: null, autonomy: "edit" });
  expect(settings.easy_start_tasks).toHaveLength(3); expect(el("easy-save").textContent).toBe("Add task");

  document.querySelector<HTMLButtonElement>('#easy-manage button[aria-label="Delete easy task Explain failing tests"]')!.click(); await settle();
  expect(settings.easy_start_tasks.map(task => task.label)).toEqual(["Review", "Add tests"]);
  expect(saves).toBe(3);
});

test("Return held after adding an easy task does not submit the empty form", async () => {
  await boot(); el("easy-edit").click();
  const enter = (repeat: boolean) => {
    const event = new KeyboardEvent("keydown", { key: "Enter", repeat, bubbles: true, cancelable: true });
    el("easy-label").dispatchEvent(event);
    return event.defaultPrevented;
  };
  expect(enter(false)).toBe(false);
  expect(enter(true)).toBe(true);
});

test("a double-click on Delete removes only the easy task that was clicked", async () => {
  await boot({ easy_start_tasks: [...structuredClone(easy), { label: "Tidy", task: "Tidy up", project: null, autonomy: "read" }] });
  el("easy-edit").click();
  const click = async (detail: number) => {
    document.querySelector("#easy-manage .danger")!.dispatchEvent(new MouseEvent("click", { bubbles: true, detail }));
    await settle();
  };
  await click(1); await click(2);
  expect(settings.easy_start_tasks.map(task => task.label)).toEqual(["Explain failing tests", "Tidy"]);
});

test("deleting another easy task keeps the one being changed", async () => {
  await boot({ easy_start_tasks: [...structuredClone(easy), { label: "Add tests", task: "Write tests", project: null, autonomy: "edit" }] });
  el("easy-edit").click();
  const press = async (label: string) => { document.querySelector<HTMLButtonElement>(`#easy-manage button[aria-label="${label}"]`)!.click(); await settle(); };
  await press("Change easy task Add tests");
  el("easy-task").value = "Write tests for the parser";
  await press("Delete easy task Review my changes");
  expect(el("easy-task").value).toBe("Write tests for the parser"); expect(el("easy-save").textContent).toBe("Save task");
  el("easy-form").dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); await settle();
  expect(settings.easy_start_tasks.map(task => task.task)).toEqual([easy[1].task, "Write tests for the parser"]);
  await press("Change easy task Add tests"); await press("Delete easy task Add tests");
  expect(el("easy-task").value).toBe(""); expect(el("easy-save").textContent).toBe("Add task");
});

test("with no easy tasks Start says so and offers to add one", async () => {
  await boot({ easy_start_tasks: [] });
  expect(el("easy-empty").hidden).toBe(false); expect(document.querySelectorAll("#easy-list button")).toHaveLength(0);
  expect(el("easy-edit").textContent).toBe("Add");
});

test("an easy task changed in another window is not overwritten by a stale edit", async () => {
  await boot(); el("easy-edit").click();
  document.querySelector<HTMLButtonElement>('#easy-manage button[aria-label="Change easy task Review my changes"]')!.click();
  settings.easy_start_tasks = [{ ...easy[0], task: "Changed elsewhere" }, easy[1]];
  fillEasy("Mine", "My edit"); await settle();
  expect(settings.easy_start_tasks[0].task).toBe("Changed elsewhere"); expect(saves).toBe(0);
  expect(el("easy-status").textContent).toContain("changed elsewhere"); expect(el("easy-task").value).toBe("My edit");
});

// --- Tasks ------------------------------------------------------------------

const allStates = () => [
  job("queued", "queued", { updated_at: "2026-11-23T10:05:00Z" }), job("running", "running", { updated_at: "2026-11-23T10:04:00Z" }),
  job("needs", "needs_you", { updated_at: "2026-11-23T10:03:00Z" }), job("done", "done", { updated_at: "2026-11-23T10:02:00Z" }),
  job("failed", "failed", { updated_at: "2026-11-23T10:01:00Z" }), job("cancelled", "cancelled", { updated_at: "2026-11-23T10:00:00Z" }),
];
async function openTasks(list: Job[]) { replies.tasks_list = () => list; await boot(); el("tab-factory").click(); await settle(); }

test("the list shows all six states in words, with what each one needs", async () => {
  vi.useFakeTimers({ toFake: ["Date"] }); vi.setSystemTime(new Date("2026-11-23T10:07:00Z"));
  await openTasks(allStates());
  const pills = [...document.querySelectorAll<HTMLElement>("#tasks-list .state-pill")];
  expect(pills.map(pill => pill.textContent)).toEqual(["Queued", "Running", "?Needs you", "✓Done", "!Failed", "×Stopped"]);
  expect(pills.map(pill => pill.dataset.state)).toEqual(["queued", "running", "needs_you", "done", "failed", "cancelled"]);
  for (const pill of pills) expect(pill.querySelector('[aria-hidden="true"]')).not.toBeNull();
  expect(row("queued").textContent).toContain("Task queued"); expect(row("queued").textContent).toContain("keebye");
  expect(row("queued").querySelector("time")!.textContent).toBe("2 min ago");
  expect(row("queued").querySelector("time")!.getAttribute("datetime")).toBe("2026-11-23T10:05:00Z");
  expect(row("needs").textContent).toContain("Should it also cover custom hotkeys?");
  expect(part("needs", "answer")).not.toBeNull(); expect(part("needs", "answer").getAttribute("aria-label")).toContain("custom hotkeys");
  expect(row("done").textContent).toContain("Fixed in two files."); expect(row("failed").textContent).toContain("The tests did not pass.");
  for (const id of ["queued", "running", "needs"]) expect(part(id, "cancel")).not.toBeNull();
  for (const id of ["done", "failed", "cancelled"]) expect(part(id, "cancel")).toBeNull();
  for (const id of ["queued", "running", "done", "failed", "cancelled"]) expect(part(id, "answer")).toBeNull();
  expect(el("tasks-message").hidden).toBe(true); expect(el("tasks-list").getAttribute("aria-busy")).toBe("false");
  expect(el("tasks-badge").hidden).toBe(false); expect(el("tasks-badge").textContent).toBe("1"); expect(el("tasks-badge").title).toBe("1 task needs you");
  expect(el("tab-factory").dataset.hover).toBe("Coding tasks: 2 running, 1 needs you.");
  vi.useRealTimers();
});

test("tasks are listed newest first whatever order they arrive in", async () => {
  await openTasks([...allStates()].reverse());
  expect([...document.querySelectorAll<HTMLElement>("#tasks-list > li")].map(item => item.dataset.job)).toEqual(["queued", "running", "needs", "done", "failed", "cancelled"]);
});

test("task text is shown as text, never as markup", async () => {
  await openTasks([job("x", "done", { task: "<img src=x onerror=bad()>", summary: "<b>bold</b>" })]);
  expect(el("tasks-list").querySelector("img, b")).toBeNull(); expect(row("x").textContent).toContain("<img");
});

test("a task, the agent's words and your answer take their direction from their own text", async () => {
  replies.tasks_activity = () => ({ lines: [line(0, "say", "בודק את הטבלה"), line(1, "plan", "תוכנית", "למחוק את users")], next: 2, running: true });
  await openTasks([
    job("asks", "needs_you", { task: "נקה את הטבלאות", question: "האם למחוק את הטבלה users?" }),
    job("done", "done", { summary: "הטבלה users נמחקה." }), job("run", "running"),
  ]);
  // The direction alone would turn the lines, but leave them at the left of the row.
  const starts = (id: string, selector: string) => [...row(id).querySelectorAll<HTMLElement>(selector)].map(node => `${node.dir}, ${node.style.textAlign}`);
  expect(starts("asks", ".task-row-title, .task-row-question > p")).toEqual(["auto, start", "auto, start"]);
  expect(starts("done", ".task-row-summary")).toEqual(["auto, start"]);
  expect(starts("run", ".act-text, .act-detail")).toEqual(["auto, start", "auto, start", "auto, start"]);
  expect(part("asks", "answer").dir).toBe("auto");
});

test("every field for your own words takes its direction from them", () => {
  // Setup asks for no words of its own any more. Only its practice box is left.
  for (const [page, least] of [["settings.html", 5], ["onboarding.html", 1]] as const) {
    const { body } = new DOMParser().parseFromString(readFileSync(page, "utf8"), "text/html");
    const fields = [...body.querySelectorAll<HTMLElement>("textarea, input:not([type], [readonly]), input[type=text]:not([readonly]), #task-question-text")];
    expect(fields.length).toBeGreaterThanOrEqual(least);
    expect(fields.filter(field => field.dir !== "auto").map(field => field.id)).toEqual([]);
  }
});

test("a long answer is shown whole in a box the keyboard can scroll, and keeps its place", async () => {
  const report = Array.from({ length: 60 }, (_, n) => `${n + 1}. Field ${n + 1} accepts an empty name.`).join("\n");
  const list = (step: string) => [job("busy", "running", { summary: step }), job("long", "done", { summary: report }), job("short", "done")];
  await openTasks(list("Reading files"));
  const box = part("long", "message");
  expect(box.textContent).toBe(report); expect(box.tabIndex).toBe(0);
  expect(box.getAttribute("role")).toBe("group"); expect(box.getAttribute("aria-label")).toBe("Result: Task long");
  // A short answer needs no box, and no extra stop on the way through the list.
  expect(part("short", "message")).toBeNull(); expect(row("short").textContent).toContain("Fixed in two files.");
  // Another task's progress redraws the list under someone who is reading.
  box.focus(); box.scrollTop = 240;
  const focus = vi.spyOn(HTMLElement.prototype, "focus");
  replies.tasks_list = () => list("Running the tests");
  events["tasks-changed"]({ payload: null }); await settle();
  expect(row("busy").textContent).toContain("Running the tests");
  expect(part("long", "message")).toBe(box); expect(box.scrollTop).toBe(240);
  expect(document.activeElement).toBe(box); expect(focus).not.toHaveBeenCalled();
  // Its own news does draw it again.
  replies.tasks_list = () => list("Running the tests").map(each => each.id === "long" ? { ...each, verification: "reported_pass" } : each);
  events["tasks-changed"]({ payload: null }); await settle();
  const redrawn = part("long", "message");
  expect(redrawn).not.toBe(box); expect(redrawn.scrollTop).toBe(240);
  expect(document.activeElement).toBe(redrawn); expect(focus).toHaveBeenLastCalledWith({ preventScroll: true });
});

test("a long message that asks something is whole too, and opens where it asks", async () => {
  const question = `${"Nothing reads this table.\n".repeat(40)}\nShould I delete it, or keep both?`;
  await openTasks([job("long", "needs_you", { question })]);
  const box = part("long", "message");
  expect(box.textContent).toBe(question); expect(box.tabIndex).toBe(0); expect(box.getAttribute("aria-label")).toBe("Question: Task long");
  expect(part("long", "answer").getAttribute("aria-label")).toBe("Your answer");
  const css = readFileSync("src/settings.css", "utf8");
  const rule = (selector: string) => css.split("\n").find(line => line.startsWith(`${selector} {`)) ?? "";
  expect(rule(".task-row-long")).toMatch(/max-height: \d+px; overflow: auto;/);
  // The browser keeps a reversed column at its end until someone scrolls up.
  expect(rule(".task-row-question .task-row-long")).toContain("flex-direction: column-reverse;");
  expect(rule(".task-row-question > p")).toContain("white-space: pre-wrap;");
});

test("answering a task that needs you sends the job id and the text", async () => {
  await openTasks(allStates());
  part("needs", "respond").click(); await settle();
  expect(calls("tasks_respond")).toHaveLength(0);
  replies.tasks_respond = () => job("needs", "running");
  replies.tasks_list = () => allStates().map(item => item.id === "needs" ? job("needs", "running") : item);
  const field = part("needs", "answer"); field.value = "  yes, custom ones too "; field.dispatchEvent(new Event("input", { bubbles: true }));
  part("needs", "respond").click(); await settle();
  expect(calls("tasks_respond")).toEqual([{ jobId: "needs", text: "yes, custom ones too" }]);
  expect(row("needs").querySelector(".state-pill")!.textContent).toBe("Running");
  expect(part("needs", "answer")).toBeNull(); expect(el("tasks-badge").hidden).toBe(true);
  expect(el("tab-factory").dataset.hover).toBe("Coding tasks: 3 running.");
});

test("a task that can only read says so where it waits for an answer", async () => {
  const question = "The mock clock is wrong. Would you like me to fix it?";
  const note = "This task can only read files. To change them, draft a new task.";
  await openTasks([
    job("reads", "needs_you", { question, autonomy: "read" }), job("edits", "needs_you", { question, autonomy: "edit" }),
    job("read", "done", { autonomy: "read" }),
  ]);
  const box = [...row("reads").querySelector(".task-row-question")!.children].map(node => node.textContent);
  expect(box).toEqual([question, note, "Send answer"]);
  expect(row("edits").textContent).not.toContain(note); expect(row("read").textContent).not.toContain(note);
});

test("a rejected answer stays in the field with the reason beside it", async () => {
  await openTasks(allStates());
  replies.tasks_respond = () => { throw "This task is no longer waiting for an answer."; };
  const field = part("needs", "answer"); field.value = "yes"; field.dispatchEvent(new Event("input", { bubbles: true }));
  field.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true })); await settle();
  expect(row("needs").querySelector('[role="alert"]')!.textContent).toBe("Could not send your answer: This task is no longer waiting for an answer.");
  expect(part("needs", "answer").value).toBe("yes"); expect(part("needs", "respond").disabled).toBe(false);
});

test("Stop asks in the page first and only then sends the job id", async () => {
  const confirm = vi.fn(); vi.stubGlobal("confirm", confirm);
  await openTasks(allStates());
  part("running", "cancel").click();
  expect(calls("tasks_cancel")).toHaveLength(0);
  expect(row("running").textContent).toContain("Stop this task?");
  expect(document.activeElement).toBe(part("running", "cancel-keep"));
  part("running", "cancel-keep").click();
  expect(part("running", "cancel-confirm")).toBeNull(); expect(document.activeElement).toBe(part("running", "cancel"));
  replies.tasks_cancel = () => job("running", "cancelled");
  replies.tasks_list = () => allStates().map(item => item.id === "running" ? job("running", "cancelled") : item);
  part("running", "cancel").click(); part("running", "cancel-confirm").click(); await settle();
  expect(calls("tasks_cancel")).toEqual([{ jobId: "running" }]);
  expect(row("running").querySelector(".state-pill")!.textContent).toBe("×Stopped");
  expect(part("running", "cancel")).toBeNull(); expect(confirm).not.toHaveBeenCalled();
  vi.unstubAllGlobals();
});

test("a task that stopped at the usage limit says when it resets and continues on a click", async () => {
  vi.useFakeTimers({ toFake: ["Date"], now: new Date(2026, 11, 22, 22, 0) });
  const at = (day: number, hour: number, minute = 0) => new Date(2026, 11, day, hour, minute).toISOString();
  const stopped = (id: string, resets_at: string | null) => job(id, "failed", { summary: "Codex reached its usage limit.", limit: { resets_at, retry_at: null } });
  await openTasks([stopped("soon", at(23, 3, 45)), stopped("far", at(26, 9)), stopped("past", at(22, 21)), stopped("unknown", null), job("other", "failed")]);
  const summary = (id: string) => row(id).querySelector(".task-row-summary")!.textContent!.replace(/\u202f/g, " ");
  expect(summary("soon")).toBe("Codex reached its usage limit. The limit resets at 3:45 AM.");
  expect(summary("far")).toBe("Codex reached its usage limit. The limit resets on Sat, Dec 26, 9:00 AM.");
  expect(summary("past")).toBe("Codex reached its usage limit. The limit has reset.");
  expect(summary("unknown")).toBe("Codex reached its usage limit.");
  expect(part("other", "continue")).toBeNull();
  // The words change with the time, although the tasks have not.
  vi.setSystemTime(new Date(2026, 11, 23, 4)); window.dispatchEvent(new Event("focus")); await settle();
  expect(summary("soon")).toBe("Codex reached its usage limit. The limit has reset.");
  replies.tasks_respond = () => job("soon", "running");
  replies.tasks_list = () => [job("soon", "running")];
  part("soon", "continue").focus(); part("soon", "continue").click(); await settle();
  expect(calls("tasks_respond")).toEqual([{ jobId: "soon" }]);
  expect(part("soon", "continue")).toBeNull(); expect(document.activeElement).toBe(row("soon"));
  vi.useRealTimers();
});

test("keep going is off, remembered, sent only when chosen and asks twice for edits", async () => {
  await boot({ task_autonomy_cap: "edit" }); await composeFromInput();
  expect(el("task-keep-going").checked).toBe(false); expect(el("task-autonomy").dataset.beyond).toBe("false");
  const hint = el("task-keep-going").closest("label")!.querySelector(".hint")!.textContent!;
  expect(hint.match(/[.!?](\s|$)/g)).toHaveLength(1);
  el("task-keep-going").click(); await settle();
  expect(settings.task_keep_going).toBe(true); expect(el("task-autonomy").dataset.beyond).toBe("true");
  replies.tasks_list = () => [job("j9", "running")];
  el("task-start").click(); await settle();
  expect(calls("tasks_start")).toHaveLength(0); expect(el("task-start").textContent).toBe("Confirm local edits");
  expect(el("task-status").textContent).toContain("may work for hours without you");
  // Another choice on the card takes the confirmation back.
  el("task-keep-going").click(); expect(el("task-start").textContent).toBe("Start task");
  el("task-keep-going").click(); await settle();
  el("task-start").click(); el("task-start").click(); await settle();
  expect(calls("tasks_start")).toEqual([expect.objectContaining({ confirmed: true, keepGoing: true })]);
  // The next draft starts with the choice. Reading needs no second click.
  await composeFromInput();
  expect(el("task-keep-going").checked).toBe(true);
  el("task-read-only").click(); el("task-start").click(); await settle();
  expect(calls("tasks_start")[1]).toMatchObject({ autonomy: "read", keepGoing: true });
  expect(calls("tasks_start")[1]).not.toHaveProperty("confirmed");
});

test("a prompt can be sent several times, asks twice for edits and starts at once again", async () => {
  await boot({ task_autonomy_cap: "edit" }); await composeFromInput();
  const times = el("task-times") as unknown as HTMLSelectElement;
  expect([...times.options].map(option => option.value)).toEqual(["1", "2", "3", "5", "10"]);
  expect(el("task-times-hint").textContent!.match(/[.!?](\s|$)/g)).toHaveLength(1);
  expect(times.value).toBe("1"); expect(el("task-repeat").dataset.on).toBe("false");
  times.value = "5"; times.dispatchEvent(new Event("change"));
  expect(el("task-repeat").dataset.on).toBe("true"); expect(el("task-autonomy").dataset.beyond).toBe("true");
  el("task-start").click(); await settle(); expect(calls("tasks_start")).toHaveLength(0);
  el("task-start").click(); await settle();
  expect(calls("tasks_start")).toEqual([expect.objectContaining({ confirmed: true, times: 5 })]);
  // Not remembered: the next draft is sent once and needs no second click.
  await composeFromInput(); expect(times.value).toBe("1");
  el("task-start").click(); await settle();
  expect(calls("tasks_start")[1]).not.toHaveProperty("times");
});

test("a repeated prompt names its round", async () => {
  await openTasks([job("again", "running", { round: 2, rounds: 5 }), job("once", "running")]);
  expect(row("again").querySelector(".review-state")!.textContent).toBe("Round 2 of 5");
  expect(row("once").textContent).not.toContain("Round");
});

test("Run again puts a task that ended on the card for review", async () => {
  await openTasks(allStates());
  for (const id of ["queued", "running", "needs"]) expect(part(id, "again")).toBeNull();
  for (const id of ["done", "failed", "cancelled"]) expect(part(id, "again").textContent).toBe("Run again");
  const reply = deferred<Draft>(); replies.tasks_compose = () => reply.promise;
  part("done", "again").focus(); part("done", "again").click(); await settle();
  expect(calls("tasks_compose")).toEqual([{ again: "done" }]);
  expect(el("task-text").value).toBe("Task done"); expect(document.activeElement).toBe(el("task-text"));
  reply.resolve(draft({ task: "Task done", autonomy: "read", specialist: "Codex" })); await settle();
  expect(el("task-card").dataset.state).toBe("ready"); expect(el("task-autonomy").textContent).toBe("Read only");
  expect(el("task-card-agent").textContent).toBe("Codex"); expect(calls("tasks_start")).toHaveLength(0);
  // A draft under review is never replaced.
  el("task-text").value = "My own words";
  part("failed", "again").focus(); part("failed", "again").click(); await settle();
  expect(calls("tasks_compose")).toHaveLength(1); expect(el("task-text").value).toBe("My own words");
  expect(row("failed").querySelector('[role="alert"]')!.textContent).toBe("Start or discard the draft above first.");
  expect(document.activeElement).toBe(part("failed", "again"));
  // A refusal is told where the button is.
  el("task-discard").click();
  replies.tasks_compose = () => { throw "That task can't be found"; };
  part("failed", "again").focus(); part("failed", "again").click(); await settle();
  expect(row("failed").querySelector('[role="alert"]')!.textContent).toContain("Could not draft the task again: That task can't be found");
  expect(el("task-card").dataset.state).toBe("empty"); expect(document.activeElement).toBe(part("failed", "again"));
});

test("a task at its limit can go to the other agent when that is installed", async () => {
  const limit = { resets_at: "2030-01-01T00:00:00Z", retry_at: null };
  await openTasks([
    job("waits", "running", { limit: { ...limit, retry_at: limit.resets_at, other_agent: "Codex" } }),
    job("stopped", "failed", { limit: { ...limit, other_agent: "Claude Code" } }), job("alone", "failed", { limit }),
  ]);
  expect(part("stopped", "continue-other").textContent).toBe("Continue with Claude Code"); expect(part("alone", "continue-other")).toBeNull();
  replies.tasks_compose = () => draft({ specialist: "Codex" });
  part("waits", "continue-other").focus(); part("waits", "continue-other").click(); await settle();
  expect(calls("tasks_compose")).toEqual([{ again: "waits", switchAgent: true }]);
  expect(document.activeElement).toBe(el("task-text"));
  expect(el("task-status").textContent).toBe("Ready for review. Starting it stops the task that waits.");
});

test("a waiting task says until when, stops polling and offers Continue now and Stop", async () => {
  vi.useFakeTimers({ toFake: ["Date", "setTimeout", "clearTimeout"], now: new Date(2026, 11, 22, 22, 0) });
  const reset = new Date(2026, 11, 23, 3, 45).toISOString(), retry = new Date(2026, 11, 22, 22, 30).toISOString();
  const waiting = (id: string, resets_at: string | null) => job(id, "running", { summary: null, limit: { resets_at, retry_at: retry } });
  const page = { lines: [], next: 0, running: true }; replies.tasks_activity = () => page;
  await openTasks([waiting("known", reset), waiting("unknown", null)]);
  const note = (id: string) => row(id).querySelector(".task-row-summary")!.textContent!.replace(/\u202f/g, " ");
  expect(note("known")).toBe("Waiting for your limit to reset at 3:45 AM.");
  expect(note("unknown")).toBe("Waiting for your limit to reset. The agent gave no time, so Keebye tries again at 10:30 PM.");
  expect(row("known").querySelector(".state-pill")!.textContent).toBe("Waiting");
  // Nothing happens in it now, so what it did is folded until someone wants to see it.
  expect(row("known").querySelector(".activity")).toBeNull(); expect(part("known", "activity-toggle").textContent).toBe("Show what it did");
  part("unknown", "activity-toggle").click(); await settle();
  expect(row("unknown").querySelector(".activity")).not.toBeNull(); expect(row("unknown").textContent).not.toContain("Live activity");
  // Read once, then nothing until it goes on.
  const reads = calls("tasks_activity").length;
  await vi.advanceTimersByTimeAsync(1700); await settle();
  expect(calls("tasks_activity")).toHaveLength(reads);
  expect(part("known", "cancel").textContent).toBe("Stop");
  part("known", "cancel").click();
  expect(document.activeElement).toBe(part("known", "cancel-keep")); expect(part("known", "cancel-keep").textContent).toBe("Keep waiting");
  part("known", "cancel-keep").click(); expect(part("known", "continue")).not.toBeNull();
  replies.tasks_respond = () => job("known", "running"); replies.tasks_list = () => [job("known", "running"), waiting("unknown", null)];
  part("known", "continue").focus(); part("known", "continue").click(); await settle();
  expect(calls("tasks_respond")).toEqual([{ jobId: "known" }]); expect(document.activeElement).toBe(row("known"));
  expect(row("known").textContent).toContain("Live activity");
  await vi.advanceTimersByTimeAsync(1700); await settle();
  expect(calls("tasks_activity").length).toBeGreaterThan(reads);
  vi.useRealTimers();
});

test("the keyboard stays with a task when the pressed control goes away", async () => {
  await openTasks(allStates());
  const answered = () => allStates().map(item => item.id === "needs" ? job("needs", "running") : item);
  const reply = deferred<Job>(); replies.tasks_respond = () => reply.promise; replies.tasks_list = answered;
  const field = part("needs", "answer"); field.value = "yes"; field.dispatchEvent(new Event("input", { bubbles: true }));
  part("needs", "respond").focus(); part("needs", "respond").click(); await settle();
  expect(document.activeElement).toBe(row("needs"));
  reply.resolve(job("needs", "running")); await settle();
  expect(part("needs", "answer")).toBeNull(); expect(document.activeElement).toBe(row("needs"));
  // A later update rebuilds the rows and keeps it there.
  replies.tasks_list = () => answered().map(item => ({ ...item, updated_at: "2026-11-23T11:00:00Z" }));
  events["tasks-changed"]({ payload: null }); await settle();
  expect(document.activeElement).toBe(row("needs"));

  // A refusal gives the keyboard back to the button that was pressed.
  replies.tasks_cancel = () => { throw "not available"; };
  part("running", "cancel").click(); part("running", "cancel-confirm").focus(); part("running", "cancel-confirm").click(); await settle();
  expect(document.activeElement).toBe(part("running", "cancel-confirm"));
  replies.tasks_cancel = () => job("running", "cancelled");
  replies.tasks_list = () => answered().map(item => item.id === "running" ? job("running", "cancelled") : item);
  part("running", "cancel-confirm").click(); await settle();
  expect(part("running", "cancel-confirm")).toBeNull(); expect(document.activeElement).toBe(row("running"));

  // Someone who has moved on is not pulled back.
  const late = deferred<Job>(); replies.tasks_cancel = () => late.promise;
  part("queued", "cancel").click(); part("queued", "cancel-confirm").focus(); part("queued", "cancel-confirm").click();
  el("task-input").focus();
  late.reject("not available"); await settle();
  expect(document.activeElement).toBe(el("task-input"));
});

test("after Start the keyboard goes on at See tasks, which leads to the new task", async () => {
  await boot(); await composeFromInput();
  replies.tasks_list = () => [job("j9", "running")];
  el("task-start").focus(); el("task-start").click(); await settle();
  expect(el("task-card-body").hidden).toBe(true);
  expect(document.activeElement).toBe(el("task-view-tasks"));
  el("task-view-tasks").click();
  expect(document.activeElement).toBe(row("j9"));
});

test("a rejected cancel leaves the task as it was and can be retried", async () => {
  await openTasks(allStates());
  replies.tasks_cancel = () => { throw "not available"; };
  part("queued", "cancel").click(); part("queued", "cancel-confirm").click(); await settle();
  expect(row("queued").querySelector('[role="alert"]')!.textContent).toBe("Could not stop the task: not available");
  expect(row("queued").querySelector(".state-pill")!.textContent).toBe("Queued");
  expect(part("queued", "cancel-confirm").disabled).toBe(false);
});

test("tasks-changed re-reads the list, keeps a half-typed answer and drops older replies", async () => {
  await openTasks(allStates());
  const field = part("needs", "answer"); field.focus(); field.value = "half an ans"; field.dispatchEvent(new Event("input", { bubbles: true }));
  const slow = deferred<Job[]>(); replies.tasks_list = () => slow.promise;
  events["tasks-changed"]({ payload: null }); await settle();
  replies.tasks_list = () => [job("new", "queued", { updated_at: "2026-11-23T10:06:00Z" }), ...allStates()];
  events["tasks-changed"]({ payload: null }); await settle();
  expect(document.querySelectorAll("#tasks-list > li")).toHaveLength(7);
  expect(document.querySelector<HTMLElement>("#tasks-list > li")!.dataset.job).toBe("new");
  expect(part("needs", "answer").value).toBe("half an ans"); expect(document.activeElement).toBe(part("needs", "answer"));
  slow.resolve([]); await settle();
  expect(document.querySelectorAll("#tasks-list > li")).toHaveLength(7);
});

test("an empty list and a list that will not load each say what to do next", async () => {
  await openTasks([]);
  expect(el("tasks-list").hidden).toBe(true); expect(el("tasks-message").hidden).toBe(false);
  expect(el("tasks-message-text").textContent).toContain("No tasks yet");
  expect(el("tasks-message-action").textContent).toBe("Draft a task");
  el("tasks-message-action").click();
  expect(el("panel-factory").hidden).toBe(false); expect(document.activeElement?.id).toBe("task-input");
  replies.tasks_list = () => { throw "Factory is not running."; };
  el("tab-factory").click(); await settle();
  expect(el("tasks-message-text").textContent).toBe("Could not load your tasks: Factory is not running.");
  replies.tasks_list = () => [job("a", "running")];
  el("tasks-message-action").click(); await settle();
  expect(el("tasks-message").hidden).toBe(true); expect(row("a")).not.toBeNull();
});

test("the placeholder rows stay until the first answer, so nothing jumps", async () => {
  const slow = deferred<Job[]>(); replies.tasks_list = () => slow.promise;
  await boot();
  expect(document.querySelectorAll("#tasks-list .skeleton-row")).toHaveLength(2); expect(el("tasks-list").getAttribute("aria-busy")).toBe("true");
  slow.resolve([job("a", "done")]); await settle();
  expect(document.querySelectorAll("#tasks-list .skeleton-row")).toHaveLength(0); expect(row("a")).not.toBeNull();
});

test("with Factory off the list is not requested and its box stays away", async () => {
  await boot({ factory_target: false }); el("tab-factory").click(); await settle();
  expect(calls("tasks_list")).toHaveLength(0);
  expect(el("factory-jobs").hidden).toBe(true);
  await apply(next => { next.factory_target = true; }); await settle();
  expect(el("factory-jobs").hidden).toBe(false);
});

test("without an agent the box with the tasks does not send anyone to a field that is not there", async () => {
  replies.tasks_status = () => ({ available: false, name: null });
  await openTasks([]);
  expect(el("start-workspace").hidden).toBe(true); expect(el("factory-jobs").hidden).toBe(true);
  // Earlier tasks can still be read.
  replies.tasks_list = () => [job("a", "done")];
  events["tasks-changed"]({ payload: null }); await settle();
  expect(el("factory-jobs").hidden).toBe(false); expect(row("a")).not.toBeNull();
  replies.tasks_list = () => [];
  events["tasks-changed"]({ payload: null }); await settle();
  expect(el("factory-jobs").hidden).toBe(true);
  replies.tasks_status = () => ({ available: true, name: "Factory" });
  el("start-notice-action").click(); await settle();
  expect(el("factory-jobs").hidden).toBe(false); expect(el("tasks-message-text").textContent).toContain("Draft one above");
});

test("starting a task re-reads the list", async () => {
  await boot(); await composeFromInput();
  const before = calls("tasks_list").length;
  el("task-start").click(); await settle();
  expect(calls("tasks_list").length).toBe(before + 1);
});

test("relative times read naturally", async () => {
  const { relativeTime } = await import("../src/tasks");
  const now = Date.parse("2026-11-23T12:00:00Z");
  expect(relativeTime("2026-11-23T11:59:40Z", now)).toBe("Just now");
  expect(relativeTime("2026-11-23T11:15:00Z", now)).toBe("45 min ago");
  expect(relativeTime("2026-11-23T09:00:00Z", now)).toBe("3 h ago");
  expect(relativeTime("2026-11-22T09:00:00Z", now)).toBe("Yesterday");
  expect(relativeTime("2026-11-20T09:00:00Z", now)).toBe("3 days ago");
  expect(relativeTime("not a date", now)).toBe("");
});

// --- What the real Factory sends ---------------------------------------------

test("a draft with no specialist says so in words and cannot be started", async () => {
  replies.tasks_compose = () => draft({ specialist: null });
  await boot(); await composeFromInput("do the thing");
  expect(el("task-card").dataset.state).toBe("ready");
  expect(el("task-status").textContent).toContain("could not pick Claude Code or Codex");
  expect(el("task-card-agent").textContent).toBe("No agent available");
  expect(el("task-status").textContent).toContain("Reword the task");
  expect(el<HTMLButtonElement>("task-start").disabled).toBe(true);
  el("task-start").click(); await settle();
  expect(calls("tasks_start")).toHaveLength(0);

  // Reworded, Factory picks an agent and the card can be started.
  replies.tasks_compose = () => draft({ specialist: "Codex", draft_id: "d2" });
  await composeFromInput("fix the stuck pill in keebye");
  expect(el<HTMLButtonElement>("task-start").disabled).toBe(false);
  expect(el("task-card-agent").textContent).toBe("Codex");
  expect(el("task-status").textContent).toBe("Ready for review.");
  el("task-start").click(); await settle();
  expect(calls("tasks_start")).toHaveLength(1);
});

test("a draft that names a specialist, or says nothing about one, starts as before", async () => {
  for (const over of [{ specialist: "builder" }, {}]) {
    vi.resetModules(); document.documentElement.innerHTML = html; ipc.invoke.mockClear();
    replies.tasks_compose = () => draft(over);
    await boot(); await composeFromInput();
    expect(el<HTMLButtonElement>("task-start").disabled).toBe(false);
    removeWindowListeners();
  }
});

test("a plan waiting for approval points at the agent instead of asking for an answer", async () => {
  await openTasks([job("plan", "needs_you", { question: null }), job("asks", "needs_you")]);
  expect(row("plan").querySelector(".state-pill")!.textContent).toBe("?Needs you");
  expect(part("plan", "approve").textContent).toContain("Approve the plan where the agent runs");
  expect(part("plan", "answer")).toBeNull(); expect(part("plan", "respond")).toBeNull();
  expect(part("plan", "cancel")).not.toBeNull();
  // A task that does ask a question is answered here as always.
  expect(part("asks", "answer")).not.toBeNull(); expect(part("asks", "approve")).toBeNull();
  expect(calls("tasks_respond")).toHaveLength(0);
});

// --- Start: the Factory gesture ------------------------------------------

test("Start shows the Factory gesture as keys, or says why there is none", async () => {
  await boot({ factory_modifier: "Option" } as Partial<Settings>);
  expect(el("panel-factory").textContent).toContain("Choose a destination for your second shortcut.");
  expect(el("start-shortcut").hidden).toBe(false);
  expect([...el("start-shortcut").querySelectorAll("kbd")].map(key => key.textContent)).toEqual(["⌥ Option", "Right ⌘"]);
  await apply(next => { next.hotkey = "Custom"; });
  expect(el("start-shortcut").hidden).toBe(true);
  expect(el("talk-help-hold-text").textContent).toContain("preset shortcut");
  await apply(next => { next.factory_target = false; });
  expect(el("talk-help-hold-text").textContent).toContain("Turn on Factory");
});

test("the card names the agent the setting asks for until a draft names one", async () => {
  const slow = deferred<Draft>(); replies.tasks_compose = () => slow.promise;
  await boot({ task_agent: "codex" } as Partial<Settings>);
  await composeFromInput("fix it");
  expect(el("task-card-agent").textContent).toBe("…");
  slow.resolve(draft()); await settle();
  expect(el("task-card-agent").textContent).toBe("Codex");
  expect(el("task-autonomy").dataset.level).toBe("edit");
});

// --- Tasks: live activity ----------------------------------------------------

type Line = { seq: number; at: string; kind: string; title: string; detail: string | null };
const line = (seq: number, kind: string, title: string, detail: string | null = null): Line => ({ seq, at: "2026-11-23T10:00:00Z", kind, title, detail });
const feedOf = (id: string) => row(id).querySelector<HTMLElement>(".activity-log");

function visibility() {
  const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(false);
  return (value: boolean) => {
    hidden.mockReturnValue(value);
    document.dispatchEvent(new Event("visibilitychange"));
  };
}

test("a hidden window pauses an open feed and resumes at its cursor after rechecking the task", async () => {
  vi.useFakeTimers();
  const hide = visibility();
  replies.tasks_activity = ({ since }) => ({ lines: [line(since, "say", "Step " + since)], next: since + 1, running: true });
  await openTasks([job("run", "running")]);
  hide(true);
  events["tasks-changed"]({ payload: null }); await settle();
  const before = calls("tasks_list").length;
  await vi.advanceTimersByTimeAsync(60_000);
  expect(calls("tasks_activity")).toHaveLength(1);
  hide(false);
  await vi.advanceTimersByTimeAsync(800);
  expect(calls("tasks_list").length).toBeGreaterThan(before);
  expect(calls("tasks_activity")).toEqual([{ jobId: "run", since: 0 }, { jobId: "run", since: 1 }]);
  expect(feedOf("run")!.textContent).toContain("Step 1");
  vi.useRealTimers();
});

test("a newer completion wins over a late restore and settled feeds stay asleep", async () => {
  vi.useFakeTimers();
  const hide = visibility();
  replies.tasks_activity = ({ since }) => ({ lines: [], next: since, running: true });
  await openTasks([job("run", "running")]);
  const pending = deferred<Job[]>();
  replies.tasks_list = () => pending.promise;
  hide(true); hide(false);
  replies.tasks_list = () => [job("run", "done")];
  events["tasks-changed"]({ payload: null }); await settle();
  pending.resolve([job("run", "running")]);
  await settle();
  const checks = calls("tasks_list").length;
  hide(true); hide(false);
  await vi.advanceTimersByTimeAsync(2000);
  expect(calls("tasks_activity")).toHaveLength(1);
  expect(calls("tasks_list")).toHaveLength(checks);
  expect(feedOf("run")).toBeNull();
  vi.useRealTimers();
});

test("a hidden feed cannot restart on a stale account, delayed activity, or a different tab", async () => {
  vi.useFakeTimers();
  const hide = visibility();
  const pending = deferred<unknown>();
  replies.tasks_activity = () => pending.promise;
  await openTasks([job("run", "running")]);
  hide(true);
  tasks.setAccount(null, false);
  el("tab-home").click();
  tasks.setAccount("next", true);
  await settle();
  pending.resolve({ lines: [line(0, "say", "Old account")], next: 1, running: true });
  hide(false);
  await vi.advanceTimersByTimeAsync(2400);
  expect(calls("tasks_activity")).toHaveLength(1);
  expect(document.body.textContent).not.toContain("Old account");
  replies.tasks_activity = () => ({ lines: [line(0, "say", "Current account")], next: 1, running: true });
  el("tab-factory").click(); await settle();
  expect(calls("tasks_activity").at(-1)).toEqual({ jobId: "run", since: 0 });
  expect(feedOf("run")!.textContent).toContain("Current account");
  vi.useRealTimers();
});

test("a running task opens a live feed that polls with since and renders each kind of line", async () => {
  vi.useFakeTimers();
  const pages: Record<number, { lines: Line[]; next: number; running: boolean }> = {
    0: { lines: [line(0, "say", "I will look at the pill first."), line(1, "run", "npm test", "3 failed"), line(2, "output", "FAIL tests/pill.test.ts")], next: 3, running: true },
    3: { lines: [line(3, "edit", "src/pill.ts", "@@ -1 +1 @@\n-const idle = true;\n+const idle = false;"), line(4, "read", "src/pill.css"), line(5, "error", "Tests still fail", null)], next: 6, running: true },
  };
  replies.tasks_activity = ({ since }) => pages[since] ?? { lines: [], next: since, running: true };
  await openTasks([job("run", "running"), job("done", "done")]);
  expect(calls("tasks_activity")).toEqual([{ jobId: "run", since: 0 }]);
  const toggle = part("run", "activity-toggle");
  expect(toggle.getAttribute("aria-expanded")).toBe("true"); expect(toggle.textContent).toBe("Hide live activity");
  const log = feedOf("run")!;
  expect(log.getAttribute("role")).toBe("log");
  expect(log.querySelector(".act-say")!.textContent).toContain("I will look at the pill first.");
  const run = log.querySelector<HTMLDetailsElement>("details.act-run")!;
  expect(run.querySelector("summary")!.textContent).toBe("$npm test"); expect(run.open).toBe(false);
  expect(run.querySelector("pre")!.textContent).toBe("3 failed\nFAIL tests/pill.test.ts");
  // A done card keeps its feed closed and is not polled.
  expect(feedOf("done")).toBeNull(); expect(part("done", "activity-toggle").textContent).toBe("Show what it did");

  await vi.advanceTimersByTimeAsync(800);
  expect(calls("tasks_activity").at(-1)).toEqual({ jobId: "run", since: 3 });
  expect(log.querySelector(".act-edit .act-file")!.textContent).toBe("src/pill.ts");
  expect([...log.querySelectorAll(".diff-del")].map(node => node.textContent)).toEqual(["-const idle = true;"]);
  expect([...log.querySelectorAll(".diff-add")].map(node => node.textContent)).toEqual(["+const idle = false;"]);
  expect(log.querySelector(".act-read")!.textContent).toBe("Readsrc/pill.css");
  expect(log.querySelector(".act-error")!.textContent).toBe("Tests still fail");
  // New lines are marked so they slide in; the mark clears once they have.
  const fresh = log.querySelector<HTMLElement>(".act-error")!;
  expect(fresh.classList.contains("is-new")).toBe(true);
  fresh.dispatchEvent(new Event("animationend"));
  expect(fresh.classList.contains("is-new")).toBe(false);
  expect(log.querySelector("script, img")).toBeNull();

  // Closed, the button stands on one line with the task's other buttons.
  expect([...part("done", "activity-toggle").parentElement!.children].map(node => node.textContent)).toEqual(["Show what it did", "Run again"]);
  expect(toggle.nextElementSibling!.className).toBe("activity");

  // Collapsing stops the polling.
  part("run", "activity-toggle").click();
  expect(feedOf("run")).toBeNull();
  const asked = calls("tasks_activity").length;
  await vi.advanceTimersByTimeAsync(2400);
  expect(calls("tasks_activity")).toHaveLength(asked);
  vi.useRealTimers();
});

test("a feed reads once more after its task settles, then stops; a done card shows what it did on request", async () => {
  vi.useFakeTimers();
  let state: Job["state"] = "running";
  replies.tasks_list = () => [job("a", state)];
  replies.tasks_activity = ({ since }) => ({ lines: since === 0 ? [line(0, "say", "Working")] : since === 1 ? [line(1, "say", "All done")] : [], next: since === 0 ? 1 : 2, running: state === "running" });
  await boot(); el("tab-factory").click(); await settle();
  state = "done"; events["tasks-changed"]({ payload: null }); await settle();
  // Settled: the card closes, and nothing is read while it is closed.
  expect(feedOf("a")).toBeNull();
  part("a", "activity-toggle").click(); await settle();
  expect(calls("tasks_activity").at(-1)).toEqual({ jobId: "a", since: 1 });
  expect(feedOf("a")!.textContent).toContain("Working"); expect(feedOf("a")!.textContent).toContain("All done");
  expect(part("a", "activity-toggle").textContent).toBe("Hide what it did");
  const asked = calls("tasks_activity").length;
  await vi.advanceTimersByTimeAsync(3200);
  expect(calls("tasks_activity")).toHaveLength(asked);
  vi.useRealTimers();
});

test("auto-scroll pauses while the user reads older lines and resumes from Jump to latest", async () => {
  vi.useFakeTimers();
  let seq = 0;
  replies.tasks_activity = ({ since }) => ({ lines: [line(since, "say", `step ${++seq}`)], next: since + 1, running: true });
  await openTasks([job("run", "running")]);
  const log = feedOf("run")!;
  let top = 0; const height = { value: 1000 };
  Object.defineProperty(log, "scrollHeight", { configurable: true, get: () => height.value });
  Object.defineProperty(log, "clientHeight", { configurable: true, get: () => 200 });
  Object.defineProperty(log, "scrollTop", { configurable: true, get: () => top, set: value => { top = value; } });
  await vi.advanceTimersByTimeAsync(800);
  expect(top).toBe(1000); // Following: new lines scroll into view.
  top = 100; log.dispatchEvent(new Event("scroll"));
  height.value = 1200; await vi.advanceTimersByTimeAsync(800);
  expect(top).toBe(100);
  const latest = row("run").querySelector<HTMLButtonElement>(".activity-latest")!;
  expect(latest.hidden).toBe(false);
  // A list refresh moves the feed into a new row without losing the place.
  events["tasks-changed"]({ payload: null }); await settle();
  expect(top).toBe(100);
  latest.click(); expect(top).toBe(1200); expect(latest.hidden).toBe(true);
  vi.useRealTimers();
});

test("an older backend without tasks_activity shows no feed and logs nothing", async () => {
  vi.useFakeTimers();
  await openTasks([job("run", "running"), job("done", "done")]);
  expect(calls("tasks_activity")).toHaveLength(1);
  expect(part("run", "activity-toggle")).toBeNull(); expect(part("done", "activity-toggle")).toBeNull();
  expect(row("run").querySelector(".activity")).toBeNull();
  await vi.advanceTimersByTimeAsync(4000);
  expect(calls("tasks_activity")).toHaveLength(1);
  expect(console.error).not.toHaveBeenCalled();
  vi.useRealTimers();
});

test("a feed that rejects is hidden for that task only", async () => {
  vi.useFakeTimers();
  replies.tasks_activity = ({ jobId }) => { if (jobId === "bad") throw "This task is gone."; return { lines: [line(0, "say", "ok")], next: 1, running: true }; };
  await openTasks([job("bad", "running"), job("good", "running", { updated_at: "2026-11-23T09:00:00Z" })]);
  expect(row("bad").querySelector(".activity")).toBeNull(); expect(part("bad", "activity-toggle")).toBeNull();
  expect(feedOf("good")!.textContent).toContain("ok");
  expect(console.error).not.toHaveBeenCalled();
  vi.useRealTimers();
});

// --- Spoken routing, help and supported targets --------------------------------

test("legacy automatic routing events cannot take over a task or send a reply", async () => {
  await boot();
  expect(events["task-routed"]).toBeUndefined();
  expect(calls("tasks_respond")).toHaveLength(0);
  expect(calls("tasks_start")).toHaveLength(0);
});

test("How to talk to Factory shows the gesture keys, and the voice-command words only when they are on", async () => {
  await boot({ factory_modifier: "Option" } as Partial<Settings>);
  const help = el("talk-help");
  expect(help.closest('[role="tabpanel"]')?.id).toBe("panel-factory");
  expect([...el("talk-help-keys").querySelectorAll("kbd")].map(key => key.textContent)).toEqual(["⌥ Option", "Right ⌘"]);
  expect(el("talk-help-hold-text").textContent).toBe("Hold ⌥ Option+Right ⌘ and say a task.");
  expect(help.textContent).toContain("Check the wording, agent and project");
  expect(help.textContent).toContain("Press Start task");
  expect(help.textContent).not.toContain("just answer");
  expect(el("talk-help-commands").hidden).toBe(true);
  await apply(next => { next.voice_commands = true; });
  expect(el("talk-help-commands").hidden).toBe(false);
  expect(el("talk-help-commands").textContent).toContain("never presses Return");
  await apply(next => { next.factory_target = false; });
  expect(el("talk-help-hold-text").textContent).toContain("Turn on Factory");
  await apply(next => { next.factory_target = true; next.hotkey = "Custom"; });
  expect(el("talk-help-hold-text").textContent).toContain("needs a preset shortcut");
  await apply(next => { next.hotkey = "RightCmd"; });
  expect(el("talk-help-keys").querySelectorAll("kbd")).toHaveLength(2);
});

test("How to talk to Factory names voice commands on Windows once they are on, with its own key", async () => {
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Windows NT 10.0; Win64; x64");
  await boot({ voice_commands: true } as Partial<Settings>);
  expect(el("talk-help-commands").hidden).toBe(false);
  expect(el("talk-help-commands").textContent).toContain("A Factory draft never presses Enter.");
  await apply(next => { next.voice_commands = false; });
  expect(el("talk-help-commands").hidden).toBe(true);
});

test("Works with lists supported agents and terminals as chips", async () => {
  replies.supported_targets = () => ({ terminals: ["Terminal", "iTerm2", "<b>x</b>"], agents: ["claude", "codex"] });
  await boot();
  expect(calls("supported_targets")).toHaveLength(1);
  expect(el("works-with").hidden).toBe(false);
  expect(el("works-with").closest('[role="tabpanel"]')?.id).toBe("panel-factory");
  expect([...el("works-with-agents").querySelectorAll("li")].map(chip => chip.textContent)).toEqual(["Claude Code", "Codex"]);
  expect([...el("works-with-terminals").querySelectorAll("li")].map(chip => chip.textContent)).toEqual(["Terminal", "iTerm2", "<b>x</b>"]);
  expect(el("works-with").querySelector("b")).toBeNull();
  expect([...el("works-with").querySelectorAll('img')].map(img => img.getAttribute("src")?.split("/").pop())).toEqual(["claude-code.png", "codex.png", "terminal.png", "iterm.png"]);
  expect(el("works-with-terminals").lastElementChild?.querySelector(".glyph")).not.toBeNull();
});

test("a task handed to the other agent is named by the request, without the note for the agent", async () => {
  const note = "Another coding agent worked on this task in the same folder until it reached its usage limit, so look at the current state first and do not redo finished steps.";
  await openTasks([job("a", "done", { task: `Sort the list.\n\nThen say why.\n\n${note}` })]);
  expect(row("a").querySelector(".task-row-title")!.textContent).toBe("Sort the list.\n\nThen say why.");
});

test("Works with lists only the agents Factory runs, not every terminal-mode agent", async () => {
  replies.supported_targets = () => ({ terminals: ["Terminal"], agents: ["Claude Code", "Codex", "Gemini CLI", "opencode", "Aider"] }); // the names the app really sends
  await boot();
  expect([...el("works-with-agents").querySelectorAll("li")].map(chip => chip.textContent)).toEqual(["Claude Code", "Codex"]);
});

test("Works with hides a group that is empty, and the whole panel when both are", async () => {
  replies.supported_targets = () => ({ terminals: ["Terminal"], agents: [] });
  await boot();
  expect(el("works-with").hidden).toBe(false);
  expect(el("works-with-agents-group").hidden).toBe(true); expect(el("works-with-terminals-group").hidden).toBe(false);
  vi.resetModules(); removeWindowListeners();
  document.documentElement.innerHTML = html;
  replies.supported_targets = () => ({ terminals: [], agents: [] });
  await boot();
  expect(el("works-with").hidden).toBe(true);
});

test.each([
  ["an older backend without the command", undefined],
  ["a rejecting call", () => { throw "boom"; }],
  ["an unreadable reply", () => null],
])("Works with stays hidden, without console noise, for %s", async (_, reply) => {
  if (reply) replies.supported_targets = reply; else delete replies.supported_targets;
  await boot();
  expect(el("works-with").hidden).toBe(true);
  expect(console.error).not.toHaveBeenCalled();
  expect(document.body.textContent).not.toContain("supported_targets");
});

test("a Free account's refusal reads as the Pro upsell, not an error", async () => {
  replies.tasks_compose = () => { throw "Factory needs Keebye Pro."; };
  await boot();
  expect(el("factory-locked").hidden).toBe(true);
  await composeFromInput();
  expect(el("task-status").textContent).toBe("Coding tasks require Keebye Pro.");
  expect(el("task-status").dataset.tone).toBe("warn");
  expect(el("factory-locked").hidden).toBe(false);
});

test("retries require one more explicit choice for this edit and re-arm Start", async () => {
  replies.tasks_compose = () => draft({ autonomy: "edit", specialist: "Codex" });
  await boot({ task_autonomy_cap: "read", task_review_by_default: true });
  await composeFromInput();
  expect(el("task-retry-wrap").hidden).toBe(false);
  expect(el("task-retry-wrap").textContent).toMatch(/if checks fail.*two more fixes.*retest/i);
  expect(el("task-retry").checked).toBe(false);
  el("task-start").click();
  expect(el("task-start").dataset.confirm).toBe("true");
  el("task-retry").click();
  expect(el("task-start").dataset.confirm).toBe("false");
  expect(el("task-verify-detail").textContent).toMatch(/review and retries share 10 minutes total/i);
  el("task-start").click(); await settle();
  expect(calls("tasks_start")).toHaveLength(0);
  el("task-start").click(); await settle();
  expect(calls("tasks_start")).toEqual([{ draftId: "d1", projectId: "p-keebye", confirmed: true, verify: true, retryFailedChecks: true }]);
  await composeFromInput("second");
  expect(el("task-retry").checked).toBe(false);
});

test("changes to access, project or review clear permission for another repair", async () => {
  replies.tasks_compose = () => draft({ autonomy: "edit", specialist: "codex" });
  await boot({ task_autonomy_cap: "edit" }); await composeFromInput();
  expect(el("task-retry-wrap").hidden).toBe(true);
  el("task-verify").click();
  expect(el("task-retry-wrap").hidden).toBe(false);
  for (const id of ["task-read-only", "task-verify"]) {
    el("task-retry").click();
    expect(el("task-retry").checked).toBe(true);
    el(id).click();
    expect(el("task-retry-wrap").hidden).toBe(true);
    el(id).click();
    expect(el("task-retry").checked).toBe(false);
  }
  el("task-retry").click();
  el("task-project").value = "p-site";
  el("task-project").dispatchEvent(new Event("change"));
  expect(el("task-retry").checked).toBe(false);
  el("task-start").click(); await settle();
  expect(calls("tasks_start")).toEqual([{ draftId: "d1", projectId: "p-site", verify: true }]);
});

test.each(["Claude Code", "unrecognized"])("no retry permission appears for %s", async specialist => {
  replies.tasks_compose = () => draft({ autonomy: "edit", specialist });
  await boot({ task_review_by_default: true }); await composeFromInput();
  expect(el("task-retry-wrap").hidden).toBe(true);
  expect(el("task-retry").disabled).toBe(true);
});

// --- The text at the pointer and rows that make room ------------------------------------------

test("pointing at a task says what its state means and what each button does", async () => {
  const limit = { resets_at: "2030-01-01T00:00:00Z", retry_at: null };
  await openTasks([
    job("runs", "running", { round: 2, rounds: 3 }), job("asks", "needs_you"), job("plan", "needs_you", { question: null }),
    job("waits", "running", { limit: { ...limit, retry_at: limit.resets_at, other_agent: "Codex" } }),
    job("stopped", "failed", { limit: { ...limit, other_agent: "Claude Code" } }), job("failed", "failed"),
  ]);
  const state = (id: string) => row(id).querySelector<HTMLElement>(".state-pill")!.dataset.hover;
  expect(state("runs")).toBe("The agent is working. Open the live activity to follow it.");
  expect(state("asks")).toBe("The agent stopped and waits for your answer");
  expect(state("plan")).toBe("The agent waits for you where it runs, not here");
  expect(state("waits")).toBe("Nothing runs now. Keebye goes on by itself after the reset.");
  expect(state("stopped")).toBe("Stopped at your account’s usage limit. You can continue it.");
  expect(state("failed")).toBe("The task ended with a problem. The reason stands below.");
  expect(row("runs").querySelector<HTMLElement>(".review-state")!.dataset.hover).toBe("Keebye sends this prompt 3 times in the same conversation");
  const says = (id: string, role: string) => part(id, role).dataset.hover;
  expect(says("waits", "continue")).toBe("Goes on in the same conversation, with the same project and access");
  // Only a task that still waits is stopped by the one that takes over.
  expect(says("waits", "continue-other")).toBe("Drafts it for Codex. Once you start that draft, this task stops.");
  expect(says("stopped", "continue-other")).toBe("Drafts it for Claude Code on the card above. Nothing starts yet.");
  expect(says("failed", "again")).toBe("Puts the same task on the card above. Nothing starts yet.");
  expect(says("runs", "cancel")).toBe("Stops this task. Keebye asks once more first.");
  for (const node of document.querySelectorAll<HTMLElement>("#factory-jobs [data-hover]")) {
    expect(node.dataset.hover!.length, node.dataset.hover).toBeLessThanOrEqual(90);
    expect(node.dataset.hover).not.toBe(node.textContent);
  }
});

test("the card says what its access allows and what Start will do", async () => {
  await boot({ task_autonomy_cap: "read" });
  await composeFromInput();
  expect(el("task-autonomy").dataset.hover).toBe("The agent may change files in this project, but not publish");
  expect(el("task-start").dataset.hover).toBe("Starts the agent with the project and access shown above");
  el("task-start").click(); await settle();
  expect(el("task-start").textContent).toBe("Confirm local edits");
  // The warning is right below the button, where the hover text would be.
  expect(el("task-start").dataset.hover).toBe("");
  el("task-read-only").click(); await settle();
  expect(el("task-autonomy").dataset.hover).toBe("The agent may read files, but not change them");
});

test.each([true, false])("tasks glide when one is added, with motion allowed: %s", async allowed => {
  vi.stubGlobal("matchMedia", (query: string) => ({ matches: query.includes("no-preference") === allowed, addEventListener: () => {} }));
  const moves: string[] = [], list = () => [...document.querySelectorAll<HTMLElement>("#tasks-list > .task-row")];
  const measure = vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) { return { top: list().indexOf(this as HTMLElement) * 100 } as DOMRect; });
  Element.prototype.animate = function (this: HTMLElement, frames: Keyframe[]) { moves.push(`${this.dataset.job} ${frames[0].transform ?? "opacity"}`); } as unknown as Element["animate"];
  try {
    await openTasks([job("a", "done"), job("b", "done")]);
    moves.length = 0;
    replies.tasks_list = () => [job("new", "queued"), job("a", "done"), job("b", "done")];
    el("tasks-refresh").click(); await settle();
    expect(list().map(node => node.dataset.job)).toEqual(["new", "a", "b"]);
    expect(moves).toEqual(allowed ? ["new opacity", "a translateY(-100px)", "b translateY(-100px)"] : []);
  } finally { measure.mockRestore(); delete (Element.prototype as { animate?: unknown }).animate; vi.unstubAllGlobals(); }
});

test("Open on a notice leads to its task, before and after the list is there", async () => {
  let target: string | null = "b";
  replies.notice_target = () => { const id = target; target = null; return id; };
  replies.tasks_list = () => [job("a", "running"), job("b", "needs_you")];
  await boot();
  expect(el("panel-factory").hidden).toBe(false);
  expect(document.activeElement).toBe(row("b"));
  el("tab-home").click(); await settle();
  target = "a";
  events["notice-open"]({ payload: null }); await settle();
  expect(el("panel-factory").hidden).toBe(false);
  expect(document.activeElement).toBe(row("a"));
  // A task that is no longer there is not waited for.
  target = "gone";
  events["notice-open"]({ payload: null }); await settle();
  replies.tasks_list = () => [job("gone", "done"), job("a", "running")];
  events["tasks-changed"]({ payload: null }); await settle();
  expect(document.activeElement).toBe(row("a"));
});
