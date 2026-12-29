// @vitest-environment jsdom
// Tasks in the background as panes of the Factory, beside the terminals.
import { readFileSync } from "node:fs";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { FakeTerminals } from "./fake-terminals";
import { made } from "./fake-xterm";

const bridge = vi.hoisted(() => ({ invoke: undefined as any, openUrl: async (_url: string) => {}, listeners: [] as Array<[name: string, hear: (e: { payload: unknown }) => void]> }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: (command: string, args: unknown) => new Promise((done, fail) => { try { done(bridge.invoke(command, args)); } catch (e) { fail(e); } }) }));
vi.mock("@tauri-apps/api/event", () => ({ listen: async (name: string, fn: (e: { payload: unknown }) => void) => { bridge.listeners.push([name, fn]); return () => {}; }, emit: async () => {} }));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => ({ close: async () => {}, isMaximized: async () => false, onResized: async () => () => {} }) }));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: (url: string) => bridge.openUrl(url) }));
vi.mock("@xterm/xterm", async () => ({ Terminal: (await import("./fake-xterm")).FakeTerm }));
vi.mock("@xterm/addon-fit", () => ({ FitAddon: class { term?: object; fit() { Object.assign(this.term!, { cols: 80, rows: 24 }); } } }));
vi.mock("@xterm/addon-web-links", () => ({ WebLinksAddon: class {} }));

let app: FakeTerminals, store: Map<string, string>, dispose: Array<() => void> = [];
const $ = <T extends HTMLElement = HTMLElement>(selector: string) => document.querySelector<T>(selector)!;
const pane = (key: string) => document.querySelector<HTMLElement>(`.pane[data-task="task:${key}"]`);
const row = (key: string) => document.querySelector<HTMLButtonElement>(`button.run[data-run="${key}"]`);
const labels = () => [...document.querySelectorAll(".pane")].map(one => one.getAttribute("aria-label"));
const calls = (command: string) => app.called.filter(call => call.command === command).map(call => call.args);
const settle = async (ms = 50) => { await vi.advanceTimersByTimeAsync(ms); await vi.advanceTimersByTimeAsync(0); };
const click = async (target: string | HTMLElement) => { (typeof target === "string" ? $(target) : target).click(); await settle(); };
const button = (within: ParentNode, name: string) => [...within.querySelectorAll<HTMLElement>("button")].find(b => (b.getAttribute("aria-label") ?? b.textContent) === name || b.textContent === name)!;
const type = async (selector: string, words: string) => { const field = $<HTMLTextAreaElement>(selector); field.focus(); field.value = words; field.dispatchEvent(new Event("input", { bubbles: true })); await settle(400); };
const digit = async (n: number) => { (document.activeElement ?? document.body).dispatchEvent(new KeyboardEvent("keydown", { key: String(n), code: "Digit" + n, metaKey: true, bubbles: true, cancelable: true })); await settle(); };
const choose = async (name: string, value: string) => { $<HTMLInputElement>(`#new-form input[name="${name}"][value="${value}"]`).click(); await settle(); };
const open = () => $<HTMLDialogElement>("#new-dialog").open;
const shown = (id: string) => !document.getElementById(id)!.closest("[hidden]");

/** An event of the app, for everyone on the page who listens. */
const tell = (name: string, payload: unknown = null) => { for (const [listens, hear] of bridge.listeners) if (listens === name) hear({ payload }); };
const speak = async (task: string, id = "d1") => { app.spoken.push({ ...app.taskDraft(task), draft_id: id }); tell("task-draft-ready"); await settle(); };

/** Loads the page as the app does when the window opens. The app itself goes on. */
async function start() {
  [window.innerWidth, window.innerHeight] = [1280, 800];
  document.documentElement.innerHTML = readFileSync("terminals.html", "utf8").replace(/^[\s\S]*?<html[^>]*>/, "");
  vi.resetModules();
  for (const undo of dispose) undo();
  const added: typeof dispose = [];
  for (const target of [window, document]) {
    const add = target.addEventListener.bind(target);
    vi.spyOn(target, "addEventListener").mockImplementation(((name: string, fn: EventListener, options?: boolean) => { add(name, fn, options); added.push(() => target.removeEventListener(name, fn, options)); }) as never);
  }
  dispose = added;
  bridge.listeners.length = 0;
  await import("../src/terminals");
  await settle();
}

beforeEach(() => {
  vi.useFakeTimers({ now: new Date(2026, 11, 22, 23, 0) });
  made.length = 0; store = new Map();
  app = new FakeTerminals(tell);
  bridge.invoke = (command: string, args: unknown) => app.invoke(command, args);
  vi.stubGlobal("localStorage", { getItem: (k: string) => store.get(k) ?? null, setItem: (k: string, v: string) => store.set(k, v) });
  vi.stubGlobal("matchMedia", () => ({ matches: false, addEventListener() {} }));
  vi.stubGlobal("ResizeObserver", class { observe() {} disconnect() {} });
  HTMLDialogElement.prototype.showModal = function () { this.open = true; };
  HTMLDialogElement.prototype.close = function () { this.open = false; this.dispatchEvent(new Event("close")); };
});
afterEach(() => { for (const undo of dispose) undo(); vi.restoreAllMocks(); vi.unstubAllGlobals(); vi.useRealTimers(); });

test("a task stands in the list beside the terminals, and opens as a pane beside them", async () => {
  app.add();
  app.jobs = [app.job()];
  await start();
  expect(row("terminal:t1")).not.toBeNull();
  expect(pane("j1")).toBeNull();
  await click(row("task:j1")!);
  expect(labels()).toEqual(["Claude Code in keebye, Resting", "Task in the background: Explain the failing test in keebye, Working"]);
  expect(pane("j1")!.textContent).toContain("Explain the failing test");
  expect(pane("j1")!.contains(document.activeElement)).toBe(true);
  expect(row("task:j1")!.getAttribute("aria-current")).toBe("true");
  // The digits go by the order on the screen, for both kinds.
  await digit(1);
  expect(document.activeElement).toBe(made[0].area);
  await digit(2);
  expect(pane("j1")!.contains(document.activeElement)).toBe(true);
});

test("closing the pane of a task stops nothing, and the keyboard goes to its neighbour", async () => {
  app.add();
  app.jobs = [app.job()];
  await start();
  await click(row("task:j1")!);
  button(pane("j1")!, "Close").focus();
  await click(button(pane("j1")!, "Close"));
  expect(pane("j1")).toBeNull();
  expect(calls("tasks_cancel")).toEqual([]);
  expect(row("task:j1")).not.toBeNull();
  expect(document.activeElement).toBe(made[0].area);
});

test("the answer an agent waits for is given in its pane", async () => {
  app.jobs = [app.job({ state: "needs_you", question: "Keep the old name?" })];
  await start();
  expect($("#term-needs").textContent).toBe("1 needs you");
  await click("#term-needs");
  const answer = pane("j1")!.querySelector<HTMLTextAreaElement>('[data-role="answer"]')!;
  expect(document.activeElement).toBe(answer);
  expect(pane("j1")!.textContent).toContain("Keep the old name?");
});

test("a finished task rests once its pane was closed, and is ready again when it has something new", async () => {
  app.jobs = [app.job({ state: "done", summary: "Fixed in two files." })];
  await start();
  const section = () => row("task:j1")!.closest("section")!.dataset.state;
  expect(section()).toBe("ready");
  await click(row("task:j1")!);
  expect(section()).toBe("ready");
  await click(button(pane("j1")!, "Close"));
  expect(section()).toBe("resting");
  await vi.advanceTimersByTimeAsync(60_000);
  app.tasksAre(app.job({ state: "done", summary: "Fixed in three files." })); await settle();
  expect(section()).toBe("ready");
});

test("a spoken task opens its review and starts nothing", async () => {
  app.add();
  await start();
  await speak("Add a test for the pill");
  expect(labels()).toEqual(["Claude Code in keebye, Resting", expect.stringContaining("Add a test for the pill")]);
  expect(pane("draft")!.contains($("#task-text"))).toBe(true);
  expect($<HTMLTextAreaElement>("#task-text").value).toBe("Add a test for the pill");
  expect(row("task:draft")!.closest("section")!.dataset.state).toBe("needs_you");
  expect(calls("tasks_start")).toEqual([]);
});

test("a second spoken task waits, and never replaces the one that is being checked", async () => {
  await start();
  await speak("First task");
  await type("#task-text", "First task, with a change");
  await speak("Second task", "d2");
  expect($<HTMLTextAreaElement>("#task-text").value).toBe("First task, with a change");
});

test("after Start the running task takes the place of its draft", async () => {
  await start();
  await speak("Explain the failing test");
  $("#task-start").focus();
  await click("#task-start");
  expect(calls("tasks_start")).toHaveLength(1);
  expect(pane("draft")).toBeNull();
  expect(labels()).toEqual(["Task in the background: Explain the failing test in keebye, Working"]);
  expect(pane("j1")!.contains(document.activeElement)).toBe(true);
  expect(row("task:draft")).toBeNull();
});

test("a draft outlives its pane and its window, with every change made to it", async () => {
  await start();
  await speak("Explain the failing test");
  await type("#task-text", "Explain the failing test and fix it");
  await click(button(pane("draft")!, "Close"));
  expect(pane("draft")).toBeNull();
  expect(row("task:draft")!.textContent).toContain("Explain the failing test and fix it");
  await click(row("task:draft")!);
  expect($<HTMLTextAreaElement>("#task-text").value).toBe("Explain the failing test and fix it");
  // The page goes away with its window. The app has kept the draft.
  await start();
  expect($<HTMLTextAreaElement>("#task-text").value).toBe("Explain the failing test and fix it");
  expect(pane("draft")).not.toBeNull();
  expect(calls("tasks_start")).toEqual([]);
});

test("the panes of a page are there again when the window opens the next time", async () => {
  app.add();
  app.jobs = [app.job(), app.job({ id: "j2", task: "Read the release notes" })];
  await start();
  await click(row("task:j2")!);
  await start();
  expect(pane("j2")).not.toBeNull();
  expect(pane("j1")).toBeNull();
  expect(pane("j2")!.contains(document.activeElement)).toBe(true);
});

test("signing out takes every task and draft off the screen at once", async () => {
  app.jobs = [app.job()];
  await start();
  await click(row("task:j1")!);
  await speak("Something private");
  app.auth = { authenticated: false, session_revision: 2 };
  tell("auth-state-changed", app.auth); await settle();
  expect(document.querySelectorAll(".pane")).toHaveLength(0);
  expect(row("task:j1")).toBeNull(); expect(row("task:draft")).toBeNull();
  expect(document.body.textContent).not.toContain("Something private");
  expect($<HTMLTextAreaElement>("#task-text").value).toBe("");
});

test("the list stands as the app says, from the first look on", async () => {
  app.add({ title: "Empty cart total" });
  app.jobs = [app.job()];
  await start();
  const state = (key: string) => row(key)!.closest("section")!.dataset.state;
  expect(state("terminal:t1")).toBe("resting");
  app.says("t1", "ready"); await start();
  expect(state("terminal:t1")).toBe("ready");
  const news = { id: "t1", kind: "terminal", name: "Empty cart total", project: "keebye", state: "needs_you", line: "Which currency?", since_ms: 0 };
  tell("factory-state", news); await settle();
  expect(state("terminal:t1")).toBe("needs_you");
  expect(row("terminal:t1")!.textContent).toContain("Which currency?");
  expect($("#term-needs").textContent).toBe("1 needs you");
  // It stays until there is other news, not only until the next look at the clock.
  await settle(3000);
  expect(state("terminal:t1")).toBe("needs_you");
  tell("factory-state", { ...news, id: "j1", kind: "task", line: "Which branch?" }); await settle();
  expect(state("task:j1")).toBe("needs_you");
  expect(row("task:j1")!.textContent).toContain("Which branch?");
});

test("what was said to one person is gone before the next one looks", async () => {
  app.add();
  await start();
  app.says("t1", "needs_you", "Delete the letter to Ada?"); await settle();
  expect(document.body.textContent).toContain("Delete the letter to Ada?");
  // The app says no more about terminals of somebody else.
  app.stands = () => ({ id: "t9", kind: "terminal", name: "", project: "", state: "resting", line: null, since_ms: 0 });
  app.auth = { ...app.auth, session_revision: 2, user: { email: "ben@example.com" } };
  tell("auth-state-changed", app.auth); await settle(1000);
  expect(document.body.textContent).not.toContain("Delete the letter to Ada?");
  expect(row("terminal:t1")!.closest("section")!.dataset.state).toBe("resting");
});

test("a task for the background is drafted from the dialog and starts nothing", async () => {
  app.add();
  await start();
  await click("#new-open");
  await choose("agent", "codex");
  await choose("how", "background");
  expect(["new-access", "new-autonomous", "new-many"].filter(shown)).toEqual([]);
  expect(shown("new-task-access")).toBe(true);
  expect($<HTMLButtonElement>("#new-submit").disabled).toBe(true);
  await choose("task-access", "edit");
  await type("#new-prompt", "Explain the last commit");
  expect($("#new-submit").textContent).toBe("Draft task");
  await click("#new-submit");
  expect(open()).toBe(false);
  expect(calls("tasks_compose").map(call => call.text)).toEqual(["Explain the last commit"]);
  expect(calls("tasks_start")).toEqual([]);
  expect(calls("terminals_open")).toEqual([]);
  expect($('.pane[data-task="task:draft"]').textContent).toContain("Explain the last commit");
  // One draft at a time. The words of the second stay where they were typed.
  await click("#new-open");
  expect($<HTMLInputElement>("#new-form input[name=how]:checked").value).toBe("background");
  await type("#new-prompt", "Another one");
  await click("#new-submit");
  expect(open()).toBe(true);
  expect($("#new-error").textContent).toBe("Start or discard the draft of the new task first.");
  expect($<HTMLTextAreaElement>("#new-prompt").value).toBe("Another one");
});

test("a list that could not be loaded says so where the list is", async () => {
  app.refuse = { tasks_list: "The app is busy." };
  await start();
  expect($("#runs").hidden).toBe(false);
  expect($("#tasks-message").hidden).toBe(false);
  expect($("#tasks-message-text").textContent).toBe("Could not load your tasks: The app is busy.");
  app.refuse = {};
  app.jobs = [app.job()];
  await click("#tasks-message-action");
  expect($("#tasks-message").hidden).toBe(true);
  expect(row("task:j1")).not.toBeNull();
});

test("Open on a notice leads to its task, whether the window was open or not", async () => {
  app.add();
  app.jobs = [app.job(), app.job({ id: "j2", state: "needs_you", question: "Which one?" })];
  app.target = "j2";
  await start();
  expect(pane("j2")!.contains(document.activeElement)).toBe(true);
  expect(pane("j1")).toBeNull();
  app.target = "j1";
  tell("notice-open"); await settle();
  expect(pane("j1")!.contains(document.activeElement)).toBe(true);
  // A task that is no longer there is not waited for.
  app.target = "j9";
  tell("notice-open"); await settle();
  app.jobs.push(app.job({ id: "j9" }));
  tell("tasks-changed"); await settle();
  expect(pane("j9")).toBeNull();
});

test("the links in a result open in the browser, and its code can be copied", async () => {
  const opened = vi.spyOn(bridge, "openUrl"), writeText = vi.fn(async () => {});
  vi.stubGlobal("navigator", { clipboard: { writeText } });
  app.jobs = [app.job({ state: "done", summary: "See https://example.com/guide.\n\n```sh\nnpm test\n```" })];
  await start();
  await click(row("task:j1")!);
  await click(pane("j1")!.querySelector("a")!);
  expect(opened.mock.calls).toEqual([["https://example.com/guide"]]);
  await click(button(pane("j1")!, "Copy"));
  expect(writeText.mock.calls).toEqual([["npm test"]]);
  expect(button(pane("j1")!, "Copied")).toBeDefined();
});
