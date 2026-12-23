// @vitest-environment jsdom
// What was open when Keebye ended: it goes on when someone says so, and not before.
import { readFileSync } from "node:fs";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { OpenRun } from "../src/terminal-calls";
import { clock } from "../src/terminal-state";
import { FakeTerminals } from "./fake-terminals";
import { made } from "./fake-xterm";

const bridge = vi.hoisted(() => ({ invoke: undefined as any, listeners: [] as Array<[name: string, hear: (e: { payload: unknown }) => void]> }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: (command: string, args: unknown) => new Promise((done, fail) => { try { done(bridge.invoke(command, args)); } catch (e) { fail(e); } }) }));
vi.mock("@tauri-apps/api/event", () => ({ listen: async (name: string, fn: (e: { payload: unknown }) => void) => { bridge.listeners.push([name, fn]); return () => {}; }, emit: async () => {} }));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => ({ close: async () => {}, isMaximized: async () => false, onResized: async () => () => {} }) }));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: async () => {} }));
vi.mock("@xterm/xterm", async () => ({ Terminal: (await import("./fake-xterm")).FakeTerm }));
vi.mock("@xterm/addon-fit", () => ({ FitAddon: class { term?: object; fit() { Object.assign(this.term!, { cols: 80, rows: 24 }); } } }));
vi.mock("@xterm/addon-web-links", () => ({ WebLinksAddon: class {} }));

let app: FakeTerminals, store: Map<string, string>, dispose: Array<() => void> = [];
const $ = <T extends HTMLElement = HTMLElement>(selector: string) => document.querySelector<T>(selector)!;
const labels = () => [...document.querySelectorAll(".pane")].map(one => one.getAttribute("aria-label"));
const calls = (command: string) => app.called.filter(call => call.command === command).map(call => call.args);
const settle = async (ms = 50) => { await vi.advanceTimersByTimeAsync(ms); await vi.advanceTimersByTimeAsync(0); };
const click = async (target: string | HTMLElement) => { (typeof target === "string" ? $(target) : target).click(); await settle(); };
const button = (within: ParentNode, name: string) => [...within.querySelectorAll<HTMLElement>("button")].find(b => (b.getAttribute("aria-label") ?? b.textContent) === name || b.textContent === name)!;
const open = () => $<HTMLDialogElement>("#open-dialog").open;
const rows = () => [...document.querySelectorAll<HTMLElement>("#open-list > li")];
const words = (at: number) => [".open-name", ".open-where", ".open-line"].map(part => rows()[at].querySelector(part)!.textContent);
const SITE: OpenRun = {
  id: "r1", crew: "reader", name: "Second Reader", agent: "claude", access: "read", project: "/Users/ada/work/website", projectName: "website", state: "working",
  openedAt: 1, lastAt: new Date(2026, 11, 22, 21, 40).getTime(), prompt: "Read what changed in the login", next: "resume", why: null, goesOn: true,
};
const SHOP: OpenRun = { ...SITE, id: "r2", crew: null, name: null, agent: "codex", projectName: "shop", state: "waiting", prompt: "Fix the tests. All of them.", next: "fresh", why: "Keebye does not know this Codex conversation. It opens a new one in the same folder.", goesOn: false };
const GONE: OpenRun = { ...SITE, id: "r3", crew: null, name: null, projectName: "old", state: "finished", prompt: null, next: "blocked", why: "The folder is not there any more.", goesOn: false };

/** An event of the app, for everyone on the page who listens. */
const tell = (name: string, payload: unknown = null) => { for (const [listens, hear] of bridge.listeners) if (listens === name) hear({ payload }); };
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
  made.length = 0; bridge.listeners.length = 0; store = new Map();
  app = new FakeTerminals(tell);
  bridge.invoke = (command: string, args: unknown) => app.invoke(command, args);
  vi.stubGlobal("localStorage", { getItem: (k: string) => store.get(k) ?? null, setItem: (k: string, v: string) => store.set(k, v) });
  vi.stubGlobal("matchMedia", () => ({ matches: false, addEventListener() {} }));
  vi.stubGlobal("ResizeObserver", class { observe() {} disconnect() {} });
  HTMLDialogElement.prototype.showModal = function () { this.open = true; };
  HTMLDialogElement.prototype.close = function () { this.open = false; this.dispatchEvent(new Event("close")); };
});
afterEach(() => { for (const undo of dispose) undo(); vi.restoreAllMocks(); vi.unstubAllGlobals(); vi.useRealTimers(); });

test("a version of the app that keeps no runs says nothing about them", async () => {
  await start();
  expect($("#empty-open").hidden).toBe(true);
  expect($("#open-runs").hidden).toBe(true);
});

test("an empty Factory says what was open, and nothing goes on without a press", async () => {
  app.left = [SITE, SHOP, GONE];
  await start();
  expect($("#empty-open").hidden).toBe(false);
  expect($("#empty-open").textContent).toBe("3 runs were open");
  await click("#empty-open");
  expect(open()).toBe(true);
  expect($("#open-title").textContent).toBe("3 runs were open");
  expect(words(0)).toEqual(["Second Reader", "website, last seen " + clock(SITE.lastAt, Date.now()), "It was working. It goes on where it stopped."]);
  expect(words(1)).toEqual(["Fix the tests.", "shop, last seen " + clock(SITE.lastAt, Date.now()), "Keebye does not know this Codex conversation. It opens a new one in the same folder."]);
  expect(words(2)).toEqual(["Claude Code", "old, last seen " + clock(SITE.lastAt, Date.now()), "The folder is not there any more."]);
  expect(calls("runs_continue")).toEqual([]);
  expect(button(rows()[2], "Continue Claude Code in old").hasAttribute("disabled")).toBe(true);
});

test("Continue opens the run in a pane, and the others stay to be decided", async () => {
  app.left = [SITE, SHOP];
  await start();
  await click("#empty-open");
  await click(button(rows()[0], "Continue Second Reader in website"));
  expect(calls("runs_continue")).toEqual([{ id: "r1", cols: 80, rows: 24 }]);
  expect(calls("terminals_open")).toEqual([]);
  expect(labels()).toEqual(["Claude Code in website, Resting"]);
  expect(open()).toBe(true);
  expect($("#open-title").textContent).toBe("1 run was open");
  expect(document.activeElement).toBe(button(rows()[0], "Continue Fix the tests. in shop"));
  await click(document.activeElement as HTMLElement);
  expect(open()).toBe(false);
  expect($("#open-runs").hidden).toBe(true);
  expect(document.activeElement).toBe(made[1].area);
});

test("while panes are open, the first row of the list leads to the runs", async () => {
  app.left = [SITE];
  app.add();
  await start();
  expect($("#open-runs").hidden).toBe(false);
  expect($("#open-runs").textContent).toContain("1 run was open");
  await click("#open-runs");
  expect(open()).toBe(true);
});

test("a run can be forgotten, one or all, and the keyboard is not lost", async () => {
  app.left = [SITE, SHOP, GONE];
  await start();
  await click("#empty-open");
  await click(button(rows()[1], "Remove Fix the tests. in shop"));
  expect(calls("runs_remove")).toEqual([{ id: "r2" }]);
  expect(rows().length).toBe(2);
  expect(document.activeElement!.closest("li")).toBe(rows()[1]);
  await click("#open-clear");
  expect(calls("runs_remove_all").length).toBe(1);
  expect(open()).toBe(false);
  expect($("#empty-open").hidden).toBe(true);
  expect(document.activeElement).toBe($("#term-empty"));
});

test("a run that cannot go on says why and stays", async () => {
  app.left = [SITE];
  app.refuse.runs_continue = "Claude Code is not installed any more.";
  await start();
  await click("#empty-open");
  await click(button(rows()[0], "Continue Second Reader in website"));
  expect($("#open-problem").textContent).toBe("Claude Code is not installed any more.");
  expect(rows().length).toBe(1);
  expect(labels()).toEqual([]);
  expect(button(rows()[0], "Continue Second Reader in website").hasAttribute("disabled")).toBe(false);
});

test("after signing out nothing of the runs is left on the page", async () => {
  app.left = [SITE, SHOP];
  await start();
  await click("#empty-open");
  app.changed();
  await settle();
  // The app looks at every folder for the answer.
  expect(calls("runs_open").length).toBe(1);
  app.left = [];
  app.auth = { authenticated: false, session_revision: 2 };
  tell("auth-state-changed", app.auth);
  await settle();
  expect(open()).toBe(false);
  expect(rows()).toEqual([]);
  expect($("#empty-open").hidden).toBe(true);
});
