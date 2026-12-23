// @vitest-environment jsdom
// The crew: the shelf, the Lookout, and asking one of them for help.
import { readFileSync } from "node:fs";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { CrewAnswer } from "../src/crew";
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
const crewOn = (shelf: string) => [...document.querySelectorAll<HTMLButtonElement>(shelf + " button.crew")];
const figure = (id: string, shelf = "#shelf") => $<HTMLButtonElement>(`${shelf} [data-crew="${id}"]`);
const row = (key: string) => document.querySelector<HTMLButtonElement>(`button.run[data-run="${key}"]`);
const labels = () => [...document.querySelectorAll(".pane")].map(one => one.getAttribute("aria-label"));
const calls = (command: string) => app.called.filter(call => call.command === command).map(call => call.args);
const settle = async (ms = 50) => { await vi.advanceTimersByTimeAsync(ms); await vi.advanceTimersByTimeAsync(0); };
const click = async (target: string | HTMLElement) => { (typeof target === "string" ? $(target) : target).click(); await settle(); };
const button = (within: ParentNode, name: string) => [...within.querySelectorAll<HTMLElement>("button")].find(b => (b.getAttribute("aria-label") ?? b.textContent) === name || b.textContent === name)!;
const type = async (selector: string, words: string) => { const field = $<HTMLTextAreaElement>(selector); field.focus(); field.value = words; field.dispatchEvent(new Event("input", { bubbles: true })); await settle(400); };
const press = async (key: string, more: KeyboardEventInit = {}) => { (document.activeElement ?? document.body).dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...more })); await settle(); };
const choose = async (name: string, value: string) => { $<HTMLInputElement>(`#new-form input[name="${name}"][value="${value}"]`).click(); await settle(); };
const open = () => $<HTMLDialogElement>("#new-dialog").open;
const shown = (id: string) => !document.getElementById(id)!.closest("[hidden]");

/** An event of the app, for everyone on the page who listens. */
const tell = (name: string, payload: unknown = null) => { for (const [listens, hear] of bridge.listeners) if (listens === name) hear({ payload }); };
const both = ["claude", "codex"] as const;
/** What `crew_list` answers. */
const CREW: CrewAnswer[] = [
  { id: "lookout", name: "Lookout", ownName: null, line: "Says what happened", agents: [], onlyReads: true },
  { id: "reader", name: "Second Reader", ownName: null, line: "Checks finished work", agents: [...both], onlyReads: true },
  { id: "planner", name: "Planner", ownName: null, line: "Turns an idea into a plan", agents: [...both], onlyReads: true },
  { id: "designer", name: "Designer", ownName: null, line: "Makes a screen calmer", agents: ["claude"], onlyReads: false },
  { id: "writer", name: "Writer", ownName: null, line: "Drafts posts and pages", agents: [...both], onlyReads: false },
];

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

test("one of the crew starts from the dialog, with no more access than it needs", async () => {
  app.crew = CREW;
  app.add();
  await start();
  await click("#new-open");
  await choose("agent", "reader");
  expect(["new-access", "new-task-access", "new-how", "new-many", "new-safety"].filter(shown)).toEqual([]);
  expect($("#new-reads").textContent).toBe("Checks finished work. Only reads.");
  expect(calls("terminals_open")).toEqual([]);
  $<HTMLSelectElement>("#new-doer").value = "codex";
  await type("#new-prompt", "Check what changed on this branch.");
  expect($("#new-submit").textContent).toBe("Start Second Reader");
  await click("#new-submit");
  expect(open()).toBe(false);
  expect(calls("terminals_open").map(call => call.request)).toEqual([
    { agent: "codex", crew: "reader", project: "p1", access: "read", prompt: "Check what changed on this branch.", cols: 80, rows: 24 },
  ]);
  expect(labels()).toHaveLength(2);
  expect(row("terminal:t2")!.textContent).toContain("Second Reader");
  // The next sheet starts with the usual agent again.
  await click("#new-open");
  expect($<HTMLInputElement>("#new-form input[name=agent]:checked").value).toBe("claude");
});

test("one that edits files asks how far it may go, and works only with an agent it was prepared for", async () => {
  app.crew = CREW;
  app.agents.claude = false;
  app.add();
  await start();
  await click("#new-open");
  await choose("agent", "writer");
  expect(shown("new-access")).toBe(true);
  expect([...$<HTMLSelectElement>("#new-doer").options].map(option => option.value)).toEqual(["codex"]);
  expect(document.querySelector('#new-form input[value="designer"]')).toBeNull();
  await click("#new-submit");
  expect(calls("terminals_open")[0].request).toMatchObject({ agent: "codex", crew: "writer", access: "ask" });
});
