// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { FakeTerminals } from "./fake-terminals";
import { made } from "./fake-xterm";
import { lostClicks } from "./first-click";
import { quitText } from "../src/terminal-quit";

const bridge = vi.hoisted(() => ({ invoke: undefined as any, listeners: new Map<string, (e: { payload: unknown }) => void>(), window: {} as Record<string, any>, openUrl: undefined as any, grid: { cols: 80, rows: 24 } }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: (command: string, args: unknown) => new Promise((done, fail) => { try { done(bridge.invoke(command, args)); } catch (e) { fail(e); } }) }));
vi.mock("@tauri-apps/api/event", () => ({
  listen: async (name: string, fn: (e: { payload: unknown }) => void) => { bridge.listeners.set(name, fn); return () => {}; },
  emit: async (name: string) => { bridge.emitted.push(name); },
}));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => bridge.window }));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: (url: string) => bridge.openUrl(url) }));
vi.mock("@xterm/xterm", async () => ({ Terminal: (await import("./fake-xterm")).FakeTerm }));
vi.mock("@xterm/addon-fit", () => ({ FitAddon: class { term?: { cols: number; rows: number }; fit() { Object.assign(this.term!, bridge.grid); } } }));
vi.mock("@xterm/addon-web-links", () => ({ WebLinksAddon: class {} }));

let app: FakeTerminals;
let store: Map<string, string>;
let dispose: Array<() => void> = [];
const $ = <T extends HTMLElement = HTMLElement>(selector: string) => document.querySelector<T>(selector)!;
const all = (selector: string) => [...document.querySelectorAll<HTMLElement>(selector)];
const panes = () => all(".pane");
const visible = () => panes().filter(pane => !pane.hidden);
const labels = () => panes().map(pane => pane.getAttribute("aria-label"));
const chip = (i = 0) => panes()[i].querySelector(".term-chip")!.textContent;
const calls = (command: string) => app.called.filter(call => call.command === command).map(call => call.args);
const settle = async (ms = 0) => { await vi.advanceTimersByTimeAsync(ms); await vi.advanceTimersByTimeAsync(0); };
const click = async (target: string | HTMLElement) => { (typeof target === "string" ? $(target) : target).click(); await settle(50); };
const button = (within: ParentNode, name: string) => [...within.querySelectorAll<HTMLElement>("button")].find(b => (b.getAttribute("aria-label") ?? b.textContent) === name || b.textContent === name)!;
const press = async (key: string, more: KeyboardEventInit = {}) => {
  const event = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...more });
  (document.activeElement ?? document.body).dispatchEvent(event);
  await settle(50);
  return event.defaultPrevented;
};
const cmd = (key: string, more: KeyboardEventInit = {}) => press(key, { metaKey: true, code: /\d/.test(key) ? "Digit" + key : "", ...more });
const type = async (selector: string, value: string) => { const field = $<HTMLInputElement>(selector); field.value = value; field.dispatchEvent(new Event("input", { bubbles: true })); field.dispatchEvent(new Event("change", { bubbles: true })); await settle(); };

async function start(size: [number, number] = [1280, 800]) {
  [window.innerWidth, window.innerHeight] = size;
  document.documentElement.innerHTML = readFileSync("terminals.html", "utf8").replace(/^[\s\S]*?<html[^>]*>/, "");
  vi.resetModules();
  // Listeners of an earlier page would answer the keys of this one.
  for (const undo of dispose) undo();
  const added: typeof dispose = [];
  for (const target of [window, document]) {
    const add = target.addEventListener.bind(target);
    vi.spyOn(target, "addEventListener").mockImplementation(((name: string, fn: EventListener, options?: boolean) => { add(name, fn, options); added.push(() => target.removeEventListener(name, fn, options)); }) as never);
  }
  dispose = added;
  await import("../src/terminals");
  await settle(50);
}

beforeEach(() => {
  vi.useFakeTimers({ now: new Date(2026, 11, 22, 23, 0) });
  made.length = 0;
  store = new Map();
  bridge.listeners.clear();
  bridge.grid = { cols: 80, rows: 24 };
  bridge.window = { close: vi.fn(async () => {}), minimize: vi.fn(async () => {}), toggleMaximize: vi.fn(async () => {}), isMaximized: vi.fn(async () => false), onResized: vi.fn(async () => () => {}) };
  bridge.openUrl = vi.fn(async () => {});
  app = new FakeTerminals((name, payload) => bridge.listeners.get(name)?.({ payload }));
  bridge.invoke = (command: string, args: unknown) => app.invoke(command, args);
  vi.stubGlobal("localStorage", { getItem: (k: string) => store.get(k) ?? null, setItem: (k: string, v: string) => store.set(k, v) });
  vi.stubGlobal("matchMedia", () => ({ matches: false, addEventListener() {} }));
  vi.stubGlobal("ResizeObserver", class { observe() {} disconnect() {} });
  HTMLDialogElement.prototype.showModal = function () { this.open = true; };
  HTMLDialogElement.prototype.close = function () { this.open = false; this.dispatchEvent(new Event("close")); };
});
afterEach(() => { for (const undo of dispose) undo(); vi.restoreAllMocks(); vi.unstubAllGlobals(); vi.useRealTimers(); });

/** The buttons of the start screen. `USUAL` is the one that stands out. */
const starter = (agent: string) => $<HTMLButtonElement>(`.empty-agent[data-agent="${agent}"]`), USUAL = ".empty-agent[data-usual]";
const startProject = () => $<HTMLSelectElement>("#empty-project");

test("with nothing open, one click opens the usual agent in the usual project", async () => {
  await start();
  expect($("#term-empty").hidden).toBe(false);
  expect(startProject().selectedOptions[0].textContent).toBe("keebye");
  expect($(USUAL)).toBe(starter("claude"));
  expect(starter("claude").getAttribute("aria-label")).toBe("Open Claude Code in keebye");
  await click(starter("claude"));
  expect(calls("terminals_open")).toEqual([{ request: { agent: "claude", project: "p1", access: "ask", cols: 80, rows: 24 } }]);
  expect(labels()).toEqual(["Claude Code in keebye, Resting"]);
  expect($("#term-empty").hidden).toBe(true);
  expect(document.activeElement).toBe(made[0].area);
});

test("the start screen has the keyboard when it opens, and no control is chosen yet", async () => {
  await start();
  expect(document.activeElement).toBe($("#term-empty"));
  expect($("#term-empty").tabIndex).toBe(-1);
});

test("another agent and another project are one click each, and are offered first the next time", async () => {
  await start();
  await type("#empty-project", "p2");
  // The list is read again whenever the window comes to the front. The choice stays.
  window.dispatchEvent(new Event("focus"));
  await settle(50);
  expect(startProject().value).toBe("p2");
  await click(starter("codex"));
  expect(calls("terminals_open").map(c => c.request)).toEqual([expect.objectContaining({ agent: "codex", project: "p2", access: "ask" })]);
  app.exit("t1", 0);
  await settle();
  await click(button(panes()[0], "Remove"));
  expect(startProject().value).toBe("p2");
  expect($(USUAL)).toBe(starter("codex"));
  expect(document.activeElement).toBe(starter("codex"));
});

test("one click on the start screen never brings back the wider access of an earlier sheet", async () => {
  store.set("keebye.terminals.last", JSON.stringify({ agent: "codex", folder: "/Users/ada/work/website", access: "auto", keepGoing: true, repeats: 3 }));
  await start();
  await click(USUAL);
  expect(calls("terminals_open")[0].request).toMatchObject({ agent: "codex", project: "p2", access: "ask" });
  expect(calls("terminals_plan")).toEqual([]);
  expect(JSON.parse(store.get("keebye.terminals.last")!)).toMatchObject({ access: "auto", keepGoing: true, repeats: 3 });
});

test("without a project the first click asks for a folder, and Cancel opens nothing", async () => {
  app.projects = [];
  await start();
  expect(startProject().hidden).toBe(true);
  expect($("#empty-browse").textContent).toBe("Choose a folder…");
  await click(starter("claude"));
  expect(calls("terminals_choose_project")).toHaveLength(1);
  expect(calls("terminals_open")).toHaveLength(0);
  app.picked = { id: "p9", name: "notes", detail: "/Users/ada/notes" };
  app.projects = [app.picked];
  await click(starter("claude"));
  expect(calls("terminals_open")[0].request.project).toBe("p9");
});

test("a shell needs no project", async () => {
  app.projects = [];
  await start();
  await click(starter("shell"));
  expect(calls("terminals_choose_project")).toHaveLength(0);
  expect(calls("terminals_open")[0].request).toMatchObject({ agent: "shell", project: "" });
});

test("Browse on the start screen picks a folder and opens nothing yet", async () => {
  await start();
  await click("#empty-browse");
  expect(startProject().value).toBe("p1");
  app.picked = { id: "p9", name: "notes", detail: "/Users/ada/notes" };
  await click("#empty-browse");
  expect(startProject().selectedOptions[0].textContent).toBe("notes");
  expect(calls("terminals_open")).toHaveLength(0);
  app.projects.push(app.picked);
  await click(starter("codex"));
  expect(calls("terminals_open")[0].request).toMatchObject({ agent: "codex", project: "p9" });
});

test("two projects with one name are told apart on the start screen too", async () => {
  app.projects = [{ id: "a", name: "site", detail: "/Users/ada/site" }, { id: "b", name: "Site", detail: "/Users/ada/old/Site" }];
  await start();
  expect([...startProject().options].map(o => o.textContent)).toEqual(["site (/Users/ada/site)", "Site (/Users/ada/old/Site)"]);
});

test("the keyboard meets the start screen in the order one reads it", async () => {
  await start();
  const stops = () => all("#term-empty :is(select, button)").filter(node => !node.closest("[hidden]") && !(node as HTMLButtonElement).disabled).map(node => node.textContent!.trim());
  expect(stops()).toEqual(["LookoutSays what happened and who needs you", "keebyewebsite", "Browse…", "Claude Code", "Codex", "Shell", "Give a task in the background", "More options"]);
  await click("#empty-more");
  expect($<HTMLDialogElement>("#new-dialog").open).toBe(true);
});

test("a held Return that ended the last terminal does not open the next one", async () => {
  app.add();
  await start();
  app.exit("t1", 0);
  await settle();
  await click(button(panes()[0], "Remove"));
  expect(document.activeElement).toBe($(USUAL));
  expect(await press("Enter", { repeat: true })).toBe(true);
  expect(await press("Enter")).toBe(false);
});

test("the start screen says how to talk to a terminal, with the key from the settings", async () => {
  const settings = { hotkey: "RightCmd", custom_hotkey: null, dictation_mode: "hold" };
  const invoke = bridge.invoke;
  bridge.invoke = (command: string, args: unknown) => command === "get_settings" ? { ...settings } : invoke(command, args);
  await start();
  expect($("#empty-text").textContent).toBe("Open up to nine terminals, each in its own project. Click one, hold Right ⌘ and speak.");
  expect($("#empty-text .keycap").textContent).toBe("Right ⌘");
  Object.assign(settings, { hotkey: "RightOption", dictation_mode: "tap" });
  window.dispatchEvent(new Event("focus"));
  await settle(50);
  expect($("#empty-text").textContent).toBe("Open up to nine terminals, each in its own project. Click one, tap Right ⌥ and speak, then tap again.");
  // Without an answer it still says what to do.
  bridge.invoke = invoke;
  app.refuse.get_settings = "busy";
  window.dispatchEvent(new Event("focus"));
  await settle(50);
  expect($("#empty-text").textContent).toContain("hold your dictation key and speak");
});

test("without Pro, the page says what the Factory is and leads to the plans", async () => {
  const [, blocked] = readFileSync("src-tauri/src/factory_terminals.rs", "utf8").match(/NEED_PRO: &str = "(.+)"/)!;
  app.agents = { claude: true, codex: true, blocked };
  await start();
  expect($("#empty-title").textContent).toBe("The Factory is part of Pro");
  expect($("#empty-text").textContent).toContain("up to nine terminals");
  expect($("#empty-solve").textContent).toBe("See plans");
  // Nothing leads to a sheet that could not open anything.
  expect($("#new-open").hidden).toBe(true);
  expect($("#empty-choose").hidden).toBe(true);
  await cmd("t");
  expect(document.querySelector("dialog[open]")).toBeNull();
  await click("#empty-solve");
  expect(calls("auth_open_site")).toEqual([{ path: "/#pricing" }]);
  app.refuse.auth_open_site = "no browser";
  await click("#empty-solve");
  expect($("#term-notice-text").textContent).toBe("Could not open Pro: no browser");
  app.agents.blocked = null;
  await click("#empty-more");
  expect($("#empty-title").textContent).toBe("Put your agents side by side");
  expect($("#empty-solve").hidden).toBe(true);
  expect($("#new-open").hidden).toBe(false);
});

test("signed out, the page says so and leads back to Keebye", async () => {
  app.agents = { claude: true, codex: true, blocked: "Sign in to open a terminal." };
  await start();
  expect($("#empty-title").textContent).toBe("The Factory is not ready yet");
  expect($("#empty-text").textContent).toBe("Sign in to open a terminal.");
  await click("#empty-solve");
  expect(calls("terminals_leave")).toHaveLength(1);
  app.agents.blocked = null;
  await click("#empty-more");
  expect($("#empty-choose").hidden).toBe(false);
});

test("an agent that is not installed says so on the start screen, and the other one stands out", async () => {
  app.agents.claude = false;
  await start();
  expect(starter("claude").disabled).toBe(true);
  expect(starter("claude").textContent).toBe("Claude CodeNot installed");
  expect($(USUAL)).toBe(starter("codex"));
});

test("without an agent a plain shell still opens, and one can check again", async () => {
  app.agents = { claude: false, codex: false, blocked: null };
  await start();
  expect($("#empty-title").textContent).toBe("No coding agent found");
  expect($(USUAL)).toBe(starter("shell"));
  app.agents.codex = true;
  expect($("#empty-more").textContent).toBe("Check again");
  await click("#empty-more");
  expect($("#empty-title").textContent).toBe("Put your agents side by side");
  expect($(USUAL)).toBe(starter("codex"));
  app.agents.codex = false;
  window.dispatchEvent(new Event("focus"));
  await settle(50);
  await click(starter("shell"));
  expect(calls("terminals_open")[0].request).toMatchObject({ agent: "shell", project: "p1" });
  expect(labels()).toEqual(["Shell in keebye"]);
  expect(panes()[0].querySelector('[aria-haspopup="dialog"]')).toBeNull();
});

test("the sheet opens several with a prompt and autonomous mode, and remembers the choices", async () => {
  await start();
  await cmd("t");
  expect($<HTMLDialogElement>("#new-dialog").open).toBe(true);
  $<HTMLInputElement>('input[value="codex"]').click();
  $<HTMLInputElement>('input[value="auto"]').click();
  await type("#new-project", "p2");
  await type("#new-prompt", "Fix the login test.");
  $<HTMLInputElement>("#new-plan input[role=switch]").click();
  await click("#new-another");
  await click("#new-another");
  expect($("#new-submit").textContent).toBe("Open 3 terminals");
  await click("#new-submit");
  expect(calls("terminals_open").map(c => c.request)).toEqual(Array(3).fill({ agent: "codex", project: "p2", access: "auto", prompt: "Fix the login test.", cols: 80, rows: 24 }));
  expect(calls("terminals_plan").map(c => c.plan)).toEqual(Array(3).fill({ keepGoing: true, repeat: null }));
  expect(panes()).toHaveLength(3);
  expect($<HTMLDialogElement>("#new-dialog").open).toBe(false);
  await cmd("t");
  expect($<HTMLInputElement>('input[value="codex"]').checked).toBe(true);
  expect($<HTMLSelectElement>("#new-project").value).toBe("p2");
  expect($<HTMLTextAreaElement>("#new-prompt").value).toBe("");
});

test("an agent that is not installed says so and cannot be chosen", async () => {
  app.agents.claude = false;
  await start();
  await cmd("t");
  expect($<HTMLInputElement>('input[value="claude"]').disabled).toBe(true);
  expect($("#new-agents small").textContent).toBe("Not installed");
  expect($<HTMLInputElement>('input[value="codex"]').checked).toBe(true);
});

test("when only some open, the sheet stays and says how many", async () => {
  await start();
  await cmd("t");
  await click("#new-another");
  const open = app.invoke.bind(app);
  let n = 0;
  bridge.invoke = (command: string, args: unknown) => { if (command === "terminals_open" && ++n === 2) throw "The folder is gone."; return open(command, args); };
  await click("#new-submit");
  expect($("#new-error").textContent).toBe("1 of 2 opened. The folder is gone.");
  expect($<HTMLDialogElement>("#new-dialog").open).toBe(true);
  expect(panes()).toHaveLength(1);
});

test("opening the window again shows running terminals as they were, and says once that they went on", async () => {
  app.add({ projectName: "keebye" }, "old output\x1b[6n");
  app.add({ agent: "codex", projectName: "website" });
  await start();
  expect(made.map(term => term.written)).toEqual(["old output\x1b[6n", ""]);
  expect($("#term-notice-text").textContent).toContain("kept running");
  app.output("t1", "new");
  expect(made[0].written).toMatch(/new$/);
  expect(store.get("keebye.terminals.told")).toBe("yes");
});

test("old output is drawn at the size of its pane, and the program hears of no other size", async () => {
  bridge.grid = { cols: 120, rows: 30 };
  vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockReturnValue(900);
  vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(500);
  app.add({}, "a frame of 120 columns");
  let drawnAt = 0;
  const invoke = bridge.invoke;
  bridge.invoke = (command: string, args: unknown) => { if (command === "terminals_attach") drawnAt = made[0].cols; return invoke(command, args); };
  await start();
  expect(drawnAt).toBe(120);
  expect(calls("terminals_resize").every(size => size.cols === 120 && size.rows === 30)).toBe(true);
});
test("the header never says the project twice", async () => {
  app.add({ projectName: "keebye", title: "✳ Fix the login test" });
  app.add({ agent: "codex", projectName: "website", title: "website" });
  app.add({ projectName: "docs" });
  await start();
  expect(all(".pane-title").map(title => title.textContent)).toEqual(["Fix the login test", "Codex", "Claude Code"]);
});

test("no terminal is drawn before the styles with its colors are there", async () => {
  app.add();
  vi.spyOn(document, "readyState", "get").mockReturnValue("interactive");
  await start();
  expect(panes()).toHaveLength(0);
  window.dispatchEvent(new Event("load"));
  await settle();
  expect(panes()).toHaveLength(1);
});

test("keys go to the terminal they were typed in", async () => {
  app.add();
  app.add();
  await start();
  made[1].type!("ls\r");
  await settle();
  expect(calls("terminals_input")).toEqual([{ id: "t2", data: "ls\r" }]);
});

test("the header says who needs a person, and the bar leads there", async () => {
  for (let i = 0; i < 3; i++) app.add({ projectName: "project " + i });
  await start();
  app.phase("t3", { state: "needsYou" });
  await settle();
  expect(chip(2)).toBe("Needs you");
  expect($("#term-needs").textContent).toBe("1 needs you");
  expect($("#term-announce").textContent).toBe("Claude Code in project 2, Needs you");
  await click("#term-needs");
  expect(document.activeElement).toBe(made[2].area);
  app.phase("t3", { state: "off" });
  await settle();
  expect($("#term-needs").hidden).toBe(true);
});

const DRAFT = { id: 7, state: "unsent", text: "Fix the secret plan" } as const;
const review = (i = 0) => button(panes()[i], "Review draft");

test("a prompt that was not sent is announced without its words, and the keyboard reaches it", async () => {
  // A shell has no chip that could say so.
  app.add({ agent: "shell", projectName: "website" });
  await start();
  expect(review()).toBeUndefined();
  app.get("t1").draft = { ...DRAFT };
  app.changed();
  await settle();
  expect(chip()).toBe("");
  expect($("#term-announce").textContent).toBe("Shell in website, Prompt not sent");
  expect($("#term-needs").textContent).toBe("1 needs you");
  expect(document.body.textContent).not.toContain("secret");
  await press("F6");
  expect(document.activeElement).toBe(review());
  await click(review());
  const panel = $(".draft-panel"), text = panel.querySelector("textarea")!;
  expect(panel.getAttribute("role")).toBe("dialog");
  expect(document.activeElement).toBe(text);
  expect(text.value).toBe(DRAFT.text);
  // Escape leads back to the button, and nothing was sent.
  await press("Escape");
  expect($(".draft-panel")).toBeNull();
  expect(document.activeElement).toBe(review());
  expect(calls("terminals_draft")).toEqual([]);
});

test("a draft is sent once, with the words the person changed", async () => {
  app.add({ draft: { ...DRAFT } });
  await start();
  await click(review());
  await type(".draft-panel textarea", "Fix it all");
  // Looking at the terminal in between does not lose them.
  await press("Escape");
  await click(review());
  expect($<HTMLTextAreaElement>(".draft-panel textarea").value).toBe("Fix it all");
  const send = button($(".draft-panel"), "Send"), pressed = () => send.dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 1 }));
  pressed();
  pressed();
  await settle(50);
  expect(calls("terminals_draft")).toEqual([{ id: "t1", draft: 7, text: "Fix it all" }]);
  expect($(".draft-panel")).toBeNull();
  expect(review()).toBeUndefined();
  expect(document.activeElement).toBe(made[0].area);
  expect($("#term-needs").hidden).toBe(true);
});

test("a held Return neither sends a draft twice nor reaches the terminal", async () => {
  app.add({ draft: { ...DRAFT } });
  await start();
  await click(review());
  const send = button($(".draft-panel"), "Send");
  send.focus();
  expect(await press("Enter", { repeat: true })).toBe(true);
  expect(calls("terminals_draft")).toEqual([]);
});

test("a prompt that may have arrived asks to look first, and can be discarded", async () => {
  app.add({ draft: { ...DRAFT, state: "uncertain" } });
  await start();
  app.output("t1", "x");
  await click(review());
  expect($(".draft-panel h2").textContent).toBe("Not sure the prompt arrived");
  expect($(".draft-panel").textContent).toContain("Look at the terminal first");
  await click(button($(".draft-panel"), "Discard"));
  expect(calls("terminals_draft")).toEqual([{ id: "t1", draft: 7, text: null }]);
  expect(review()).toBeUndefined();
});

test("a draft the terminal cannot take stays, with the reason", async () => {
  app.add({ draft: { ...DRAFT } });
  app.refuse = { terminals_draft: "The terminal cannot take a prompt right now." };
  await start();
  await click(review());
  await click(button($(".draft-panel"), "Send"));
  expect($(".draft-panel [role=status]").textContent).toBe("The terminal cannot take a prompt right now.");
  expect($<HTMLTextAreaElement>(".draft-panel textarea").value).toBe(DRAFT.text);
  expect(review()).toBeDefined();
});

test("an ended terminal keeps its draft through a restart, and only the person sends it", async () => {
  app.add({ running: false, exitCode: 1, draft: { ...DRAFT } });
  await start();
  await press("F6");
  expect(document.activeElement).toBe(review());
  await click(review());
  expect(button($(".draft-panel"), "Send")).toHaveProperty("disabled", true);
  expect($(".draft-panel").textContent).toContain("Start the terminal again");
  await press("Escape");
  await click(button($(".pane-ended"), "Start again"));
  await settle(5000);
  expect(calls("terminals_restart")).toHaveLength(1);
  expect(calls("terminals_draft")).toEqual([]);
  expect(calls("terminals_send")).toEqual([]);
  expect(calls("terminals_input")).toEqual([]);
  expect(review()).toBeDefined();
  await click(review());
  await click(button($(".draft-panel"), "Send"));
  expect(calls("terminals_draft")).toEqual([{ id: "t1", draft: 7, text: DRAFT.text }]);
});

test("removing an ended terminal with a draft asks first", async () => {
  app.add({ running: false, exitCode: 0, draft: { ...DRAFT } });
  await start();
  await click(button($(".pane-ended"), "Remove"));
  expect(calls("terminals_close")).toEqual([]);
  expect($(".pane-ask").textContent).toContain("prompt that was not sent");
  await click(button($(".pane-ask"), "Keep it"));
  expect($(".pane-ask")).toBeNull();
  await click(button($(".pane-ended"), "Remove"));
  await click(button($(".pane-ask"), "Remove both"));
  expect(calls("terminals_close")).toEqual([{ id: "t1" }]);
});

test("a prompt that waits for its terminal shows up only when that takes long", async () => {
  app.add({ draft: { id: 0, state: "waiting", text: "update" } });
  await start();
  await settle(5000);
  expect(review()).toBeUndefined();
  await settle(10_000);
  expect(review()).toBeDefined();
  expect($("#term-needs").hidden).toBe(true);
  await click(review());
  // Keebye still sends it, so there is nothing to press.
  expect($(".draft-panel").querySelectorAll("button")).toHaveLength(0);
  expect($<HTMLTextAreaElement>(".draft-panel textarea").readOnly).toBe(true);
  app.get("t1").draft = null;
  app.changed();
  await settle(50);
  expect($(".draft-panel")).toBeNull();
});

test("a draft that belongs to another account leaves the page with everything written there", async () => {
  app.add({ draft: { ...DRAFT } });
  await start();
  await click(review());
  await type(".draft-panel textarea", "Fix the secret plan now");
  app.get("t1").draft = null;
  app.changed();
  await settle(50);
  expect(document.body.innerHTML).not.toContain("secret");
  expect($(".draft-panel")).toBeNull();
});

test("the keyboard stays in the bar when the last one that needed a person goes on", async () => {
  app.add();
  app.add();
  await start();
  app.phase("t2", { state: "needsYou" });
  await settle();
  $("#term-needs").focus();
  app.phase("t2", { state: "off" });
  await settle();
  expect(document.activeElement).toBe($("#new-open"));
  // Someone who is elsewhere stays there.
  app.phase("t2", { state: "needsYou" });
  await settle();
  made[0].area.focus();
  app.phase("t2", { state: "off" });
  await settle();
  expect(document.activeElement).toBe(made[0].area);
});

test("the chip and the list follow what the app says, whatever the terminal prints", async () => {
  app.add();
  await start();
  for (let i = 0; i < 4; i++) { app.output("t1", "."); await settle(700); }
  expect($("#list-open").dataset.hover).toBe("1 resting");
  app.says("t1", "working"); await settle();
  expect(chip()).toBe("Working");
  expect($("#list-open").dataset.hover).toBe("1 working");
  app.says("t1", "ready"); await settle(1000);
  expect(chip()).toBe("Finished");
  expect($("#term-announce").textContent).toBe("Claude Code in keebye, Finished");
});

test("the bar counts shells among the open terminals", async () => {
  app.add();
  app.add({ agent: "shell" });
  app.add({ agent: "shell" });
  await start();
  expect($("#list-open").dataset.hover).toBe("3 resting");
});

test("the app hears which terminal has the keyboard", async () => {
  app.add();
  app.add();
  await start();
  await cmd("2");
  expect(calls("terminals_focus").at(-1)).toEqual({ id: "t2" });
  $("#new-open").focus();
  await settle();
  expect(calls("terminals_focus").at(-1)).toEqual({ id: null });
});

test("the app hears of a pane that got the keyboard while its program was still starting", async () => {
  await start();
  const invoke = bridge.invoke;
  let ready!: () => void;
  const started = new Promise<void>(done => { ready = done; });
  bridge.invoke = (command: string, args: unknown) => command === "terminals_open" ? started.then(() => invoke(command, args)) : invoke(command, args);
  await click(USUAL);
  panes()[0].querySelector<HTMLElement>(".pane-head")!.click();
  await settle(50);
  expect(document.activeElement).toBe(made[0].area);
  ready();
  await settle(50);
  expect(calls("terminals_focus").at(-1)).toEqual({ id: "t1" });
});

test("a terminal closed while it was still starting does not come back", async () => {
  await start();
  const invoke = bridge.invoke;
  let ready!: () => void;
  const started = new Promise<void>(done => { ready = done; });
  bridge.invoke = (command: string, args: unknown) => command === "terminals_open" ? started.then(() => invoke(command, args)) : invoke(command, args);
  await click(USUAL);
  panes()[0].querySelector<HTMLElement>('.pane-buttons button[aria-label="Close terminal"]')!.click();
  await settle(50);
  expect(panes()).toHaveLength(0);
  ready();
  await settle(50);
  expect(panes()).toHaveLength(0);
  expect(calls("terminals_close")).toEqual([{ id: "t1" }]);
});

test("a terminal that closes says nothing about words it could no longer take", async () => {
  await start();
  await click(USUAL);
  const invoke = bridge.invoke;
  // An agent asks to hear when it loses the keyboard, and it loses it as its pane goes.
  bridge.invoke = (command: string, args: unknown) => { const answer = invoke(command, args); if (command === "terminals_close") made[0].type!("\x1b[O"); return answer; };
  await click(button(panes()[0], "Close terminal"));
  await click(button(panes()[0], "End terminal"));
  expect(panes()).toHaveLength(0);
  expect(calls("terminals_input")).toHaveLength(1);
  expect($("#term-notice").hidden).toBe(true);
});

test("a paste the app does not take is reported instead of lost", async () => {
  app.add();
  await start();
  app.refuse.terminals_input = "This text is too long for a terminal.";
  made[0].type!("x");
  await settle(50);
  expect($("#term-notice").hidden).toBe(false);
  expect($("#term-notice-text").textContent).toBe("This text is too long for a terminal.");
});

test("Cmd and Shift with an arrow moves between panes, and F6 leads out of a terminal", async () => {
  for (let i = 0; i < 4; i++) app.add();
  await start();
  await cmd("1");
  await cmd("ArrowRight", { shiftKey: true });
  expect(document.activeElement).toBe(made[1].area);
  await cmd("ArrowDown", { shiftKey: true });
  expect(document.activeElement).toBe(made[3].area);
  expect(made[3].area.getAttribute("aria-label")).toBe("Terminal. F6 leads out of it.");
  await press("F6");
  expect(panes()[3].querySelector(".pane-head")!.contains(document.activeElement)).toBe(true);
  await press("F6");
  expect(document.activeElement).toBe($("#new-open"));
  await press("F6");
  expect(document.activeElement).toBe(made[3].area);
  expect(await press("ArrowRight")).toBe(false);
});

test("F6 reaches the bar while nine terminals are open too", async () => {
  for (let i = 0; i < 9; i++) app.add();
  await start();
  await cmd("1");
  await press("F6");
  await press("F6");
  // No terminal more fits, but a task in the background still does.
  expect(document.activeElement).toBe($("#new-open"));
  await press("F6");
  expect(document.activeElement).toBe(made[0].area);
});

/** The row in the list of the terminal that was opened as number `i`. */
const rowOf = (i: number) => $(`button.run[data-run="terminal:t${i + 1}"]`);

test("the list has every terminal by what it needs, and a row leads to its pane", async () => {
  app.add({ projectName: "app" });
  app.add({ projectName: "web", phase: { state: "needsYou" } });
  await start();
  expect($("#runs").hidden).toBe(false);
  expect(all("#runs-list h2").map(title => title.textContent)).toEqual(["Needs you", "Resting"]);
  expect(rowOf(1).textContent).toContain("Waits for your answer");
  await click(rowOf(1));
  expect(document.activeElement).toBe(made[1].area);
  expect(rowOf(1).getAttribute("aria-current")).toBe("true");
  // Nothing open, nothing to list.
  await start();
  for (const id of ["t1", "t2"]) app.exit(id, 0);
  await settle();
  for (const pane of panes()) await click(button(pane, "Remove"));
  expect($("#runs").hidden).toBe(true);
});

test("in a small window the list opens over the panes, and gives the keyboard back", async () => {
  app.add();
  app.add();
  await start([460, 420]);
  const open = $("#list-open");
  await click(open);
  expect($("#runs").hasAttribute("data-open")).toBe(true);
  expect(open.getAttribute("aria-expanded")).toBe("true");
  expect($("#runs").contains(document.activeElement)).toBe(true);
  await press("Escape");
  expect($("#runs").hasAttribute("data-open")).toBe(false);
  expect(document.activeElement).toBe(open);
  await click(open);
  await click(rowOf(1));
  expect($("#runs").hasAttribute("data-open")).toBe(false);
  expect(visible()).toEqual([panes()[1]]);
  expect(document.activeElement).toBe(made[1].area);
});

test("enlarge shows one pane, the list leads to the others, and it goes back", async () => {
  for (let i = 0; i < 5; i++) app.add({ projectName: "p" + i, title: i === 4 ? "✳ Fix the login" : "" });
  await start();
  expect(visible()).toHaveLength(5);
  expect($(".pane-spare")).not.toBeNull();
  await cmd("2");
  await cmd("Enter", { shiftKey: true });
  expect(visible()).toEqual([panes()[1]]);
  expect(all("button.run")).toHaveLength(5);
  expect(rowOf(4).dataset.hover).toMatch(/^Fix the login in p4\. .+ \(.+5\)$/);
  expect(rowOf(0).dataset.hover).toMatch(/^Claude Code in p0\. .+ \(.+1\)$/);
  await click(rowOf(4));
  expect(visible()).toEqual([panes()[4]]);
  await cmd("Enter", { shiftKey: true });
  expect(visible()).toHaveLength(5);
});

test("the next page has the same terminal in use and the same layout as the one before", async () => {
  for (const projectName of ["one", "two", "three", "four"]) app.add({ projectName });
  await start();
  await click(button($("#term-layout"), "Show 2 at once"));
  await cmd("3");
  await cmd("Enter", { shiftKey: true });
  expect(visible()).toEqual([panes()[2]]);
  await start();
  expect(visible()).toEqual([panes()[2]]);
  expect(calls("terminals_focus").at(-1)).toEqual({ id: "t3" });
  // Also what "enlarge" goes back to.
  await cmd("Enter", { shiftKey: true });
  expect(visible()).toEqual([panes()[2], panes()[3]]);
});

test("a terminal in use that is gone, as after a new start of Keebye, changes nothing", async () => {
  for (let i = 0; i < 6; i++) app.add();
  const next = app.terminals.splice(3);
  await start();
  await cmd("3");
  await cmd("Enter", { shiftKey: true });
  expect(visible()).toHaveLength(1);
  app.terminals = next;
  await start();
  expect(visible()).toHaveLength(3);
  expect(calls("terminals_focus").at(-1)).toEqual({ id: "t4" });
});

test("a terminal that was enlarged and is the only one now makes room for the next", async () => {
  for (let i = 0; i < 2; i++) app.add();
  await start();
  await cmd("2");
  await cmd("Enter", { shiftKey: true });
  app.terminals.shift();
  await start();
  await click("#new-open");
  $<HTMLFormElement>("#new-form").requestSubmit();
  await settle(50);
  expect(visible()).toHaveLength(2);
});

test("a layout can be chosen, and a small window shows one at a time whatever was chosen", async () => {
  for (let i = 0; i < 5; i++) app.add();
  await start();
  await click(button($("#term-layout"), "Show 2 at once"));
  expect(visible()).toHaveLength(2);
  window.innerWidth = 460;
  window.dispatchEvent(new Event("resize"));
  await settle(50);
  expect(visible()).toHaveLength(1);
  expect($("#term-layout").hidden).toBe(true);
});

test("a running terminal is closed only after a second click, an ended one at once", async () => {
  app.add();
  app.add();
  await start();
  await click(button(panes()[0], "Close terminal"));
  expect(calls("terminals_close")).toHaveLength(0);
  expect(document.activeElement!.textContent).toBe("Keep it");
  await click(button(panes()[0], "Keep it"));
  expect(panes()).toHaveLength(2);
  await click(button(panes()[0], "Close terminal"));
  await click(button(panes()[0], "End terminal"));
  expect(calls("terminals_close")).toEqual([{ id: "t1" }]);
  app.exit("t2", 1);
  await settle();
  expect(panes()[0].querySelector(".pane-ended")!.textContent).toContain("has ended with code 1");
  await click(button(panes()[0], "Remove"));
  expect(panes()).toHaveLength(0);
  expect($("#term-empty").hidden).toBe(false);
});

test("the keyboard stays in the window when a terminal ends", async () => {
  for (let i = 0; i < 3; i++) app.add();
  await start();
  await click(button(panes()[0], "Close terminal"));
  await click(button(panes()[0], "End terminal"));
  expect(document.activeElement).toBe(made[1].area);
  // The program can also end while the question is still open.
  await click(button(panes()[0], "Close terminal"));
  app.exit("t2", 0);
  await settle();
  expect(document.activeElement).toBe(made[1].area);
});

test("an ended terminal starts again on an empty screen", async () => {
  app.add({}, "old");
  await start();
  app.exit("t1", 0);
  await settle();
  await click(button(panes()[0], "Start again"));
  expect(calls("terminals_restart")).toEqual([{ id: "t1", cols: 80, rows: 24 }]);
  expect(panes()[0].querySelector(".pane-ended")).toBeNull();
});

test("autonomous mode is switched on in the pane and repeats the last prompt", async () => {
  app.add({ prompt: "Run the tests." });
  await start();
  await click(panes()[0].querySelector<HTMLElement>('[aria-haspopup="dialog"]')!);
  const [going, again] = all(".plan-panel input[role=switch]");
  await click(going);
  await click(again);
  expect(calls("terminals_plan").at(-1)).toEqual({ id: "t1", plan: { keepGoing: true, repeat: { prompt: "Run the tests.", times: 3 } } });
  expect(panes()[0].querySelector("[data-on]")).not.toBeNull();
  await press("Escape");
  expect($(".plan-panel")).toBeNull();
});

test("a prompt still being written is kept when the panel closes, and never sent half", async () => {
  app.add({ plan: { keepGoing: true, repeat: null } });
  await start();
  // What a key press does. The field says "change" only when it is left, and
  // a field that is taken off the page never says it.
  const write = async (text: string) => {
    const field = $<HTMLTextAreaElement>(".plan-panel textarea");
    field.focus();
    field.value = text;
    field.dispatchEvent(new Event("input", { bubbles: true }));
    await settle();
  };
  const open = () => click(panes()[0].querySelector<HTMLElement>('[aria-haspopup="dialog"]')!);
  const hint = () => all(".plan-panel .plan-row .hint")[1].textContent;
  const repeat = (prompt: string) => ({ id: "t1", plan: { keepGoing: true, repeat: { prompt, times: 3 } } });
  await open();
  await click(all(".plan-panel input[role=switch]")[1]);
  expect(hint()).toBe("Write the prompt to send.");
  await write("Look on");
  expect(hint()).toBe("Starts when you close this panel.");
  expect(calls("terminals_plan")).toEqual([]);
  await write("Look once more.");
  $(".pane-body, .xterm").dispatchEvent(new Event("pointerdown", { bubbles: true }));
  await settle();
  expect($(".plan-panel")).toBeNull();
  expect(calls("terminals_plan")).toEqual([repeat("Look once more.")]);

  await open();
  expect(hint()).toBe("Each time the agent has finished.");
  await write("Look twice.");
  await press("Escape");
  expect(calls("terminals_plan")).toEqual([repeat("Look once more."), repeat("Look twice.")]);
  // Only what was changed is saved again: that would start the count anew.
  await open();
  await press("Escape");
  expect(calls("terminals_plan")).toHaveLength(2);
});

test("the last repeat does not close the prompt that is being written", async () => {
  const terminal = app.add({ plan: { keepGoing: true, repeat: { prompt: "Run the tests.", times: 3 } }, repeats: 2 });
  await start();
  await click(panes()[0].querySelector<HTMLElement>('[aria-haspopup="dialog"]')!);
  const field = $<HTMLTextAreaElement>(".plan-panel textarea");
  field.value = "Now the docs.";
  field.dispatchEvent(new Event("input", { bubbles: true }));
  Object.assign(terminal, { plan: { keepGoing: true, repeat: null }, repeats: 3 });
  app.phase("t1", { state: "watching" });
  await settle();
  expect(all<HTMLInputElement>(".plan-panel input[role=switch]")[1].checked).toBe(true);
  await press("Escape");
  expect(calls("terminals_plan")).toEqual([{ id: "t1", plan: { keepGoing: true, repeat: { prompt: "Now the docs.", times: 3 } } }]);
});

test("the panel counts the repeats, and the switch goes off after the last one", async () => {
  const terminal = app.add({ plan: { keepGoing: true, repeat: { prompt: "Run the tests.", times: 3 } }, repeats: 2 });
  await start();
  const open = panes()[0].querySelector<HTMLElement>('[aria-haspopup="dialog"]')!;
  expect(open.dataset.hover).toContain("(2 of 3)");
  await click(open);
  const [going, again] = all<HTMLInputElement>(".plan-panel input[role=switch]");
  expect($(".plan-words").textContent).toContain("Sent 2 of 3 so far.");
  Object.assign(terminal, { plan: { keepGoing: true, repeat: null }, repeats: 3 });
  app.phase("t1", { state: "watching" });
  await settle();
  expect([going.checked, again.checked]).toEqual([true, false]);
  expect($(".plan-words").textContent).not.toContain("again");
  expect(calls("terminals_plan")).toEqual([]);
  // At a spending limit nothing goes on, so the panel does not say so either.
  app.phase("t1", { state: "stopped", reason: "accountProblem" });
  await settle();
  expect($(".plan-now").textContent).toContain("Waiting does not help");
  expect($<HTMLElement>(".plan-words").hidden).toBe(true);
});

test("at the limit the panel shows the time, continues now, or hands over to the other agent for review", async () => {
  const until = new Date(2026, 11, 23, 3, 45).getTime() / 1000;
  app.add({ prompt: "Fix the parser.", access: "auto", projectName: "website", project: "/Users/ada/work/website" });
  await start();
  app.phase("t1", { state: "waiting", until }, { at: Date.now(), what: "limit", until });
  await settle();
  expect(chip()).toMatch(/^Waiting until 3:45/);
  await click(panes()[0].querySelector<HTMLElement>(".term-chip")!);
  expect($(".plan-log").textContent).toContain("Reached the usage limit");
  await click(button($(".plan-panel"), "Continue now"));
  expect(calls("terminals_send")[0].ids).toEqual(["t1"]);
  await click(button($(".plan-panel"), "Continue with Codex"));
  expect($(".plan-panel")).toBeNull();
  expect($<HTMLDialogElement>("#new-dialog").open).toBe(true);
  expect(calls("terminals_open")).toHaveLength(0);
  expect($<HTMLInputElement>('input[value="codex"]').checked).toBe(true);
  expect($<HTMLInputElement>('input[value="auto"]').checked).toBe(true);
  expect($<HTMLSelectElement>("#new-project").value).toBe("p2");
  expect($<HTMLTextAreaElement>("#new-prompt").value).toMatch(/^Fix the parser\.\n\nAnother agent worked on this/);
});

test("the work of an agent that only reads is handed over with the access that asks first", async () => {
  const until = new Date(2026, 11, 23, 3, 45).getTime() / 1000;
  app.add({ prompt: "Read the parser.", access: "read", project: "/Users/ada/work/website" });
  await start();
  app.phase("t1", { state: "waiting", until }, { at: Date.now(), what: "limit", until });
  await settle();
  await click(panes()[0].querySelector<HTMLElement>(".term-chip")!);
  await click(button($(".plan-panel"), "Continue with Codex"));
  expect($<HTMLInputElement>('input[name="access"]:checked')?.value).toBe("ask");
});

test("once the other agent has taken over, the one that waited does not go on with the same work", async () => {
  app.add({ prompt: "Fix the parser.", projectName: "website", project: "/Users/ada/work/website", plan: { keepGoing: true, repeat: null } });
  await start();
  app.phase("t1", { state: "waiting", until: null });
  await settle();
  const handOver = async () => {
    await click(panes()[0].querySelector<HTMLElement>(".term-chip")!);
    await click(button($(".plan-panel"), "Continue with Codex"));
  };
  await handOver();
  await click(button($("#new-dialog"), "Cancel"));
  expect(calls("terminals_plan")).toHaveLength(0);
  await handOver();
  // A task in the background would leave the one that waited at its work.
  expect($("#new-how").hidden).toBe(true);
  $<HTMLInputElement>('input[name="how"][value="background"]').checked = true;
  await click($("#new-submit"));
  await settle();
  expect(calls("terminals_open")).toHaveLength(1);
  expect(calls("terminals_plan").filter(call => call.id === "t1")).toEqual([{ id: "t1", plan: { keepGoing: false, repeat: null } }]);
  // A terminal opened later has nothing to do with it.
  await click($("#new-open"));
  await click($("#new-submit"));
  await settle();
  expect(calls("terminals_open")).toHaveLength(2);
  expect(calls("terminals_plan").filter(call => call.id === "t1")).toHaveLength(1);
});

test("a hand-over is offered only when the other agent is installed, and never guesses a folder", async () => {
  app.add({ project: "/Users/ada/gone" });
  app.agents.codex = false;
  await start();
  app.phase("t1", { state: "waiting", until: null });
  await settle();
  await click(panes()[0].querySelector<HTMLElement>(".term-chip")!);
  expect(button($(".plan-panel"), "Continue with Codex")).toBeUndefined();
  await press("Escape");
  app.agents.codex = true;
  window.dispatchEvent(new Event("focus"));
  await settle(50);
  await click(panes()[0].querySelector<HTMLElement>(".term-chip")!);
  await click(button($(".plan-panel"), "Continue with Codex"));
  expect($<HTMLSelectElement>("#new-project").value).toBe("");
  expect($<HTMLButtonElement>("#new-submit").disabled).toBe(true);
});

test("send to several says who was skipped and why", async () => {
  for (const projectName of ["one", "two", "three", "four"]) app.add({ projectName });
  app.add({ agent: "shell", projectName: "" });
  app.phase("t2", { state: "needsYou" });
  app.exit("t3", 0);
  app.drafting.add("t4");
  await start();
  await click("#send-open");
  expect(all(".send-row small").map(note => note.textContent)).toEqual(["Resting", "Needs you", "Ended", "Resting"]);
  await type("#send-text", "Run the tests.");
  expect($("#send-submit").textContent).toBe("Send to 2");
  await click("#send-submit");
  expect(calls("terminals_send")).toEqual([{ ids: ["t1", "t4"], text: "Run the tests." }]);
  expect($("#send-result").textContent).toBe("On its way to 1 agent. Claude Code in four was skipped: its input line is not free.");
  app.get("t4").draft = { id: 0, state: "queued", text: "Read the guide." };
  app.changed();
  await type("#send-text", "Run the tests.");
  await click("#send-submit");
  expect($("#send-result").textContent).toBe("On its way to 1 agent. Claude Code in four was skipped: another prompt is still on its way.");
});

test("send to several says the same word about an agent as its pane", async () => {
  for (const projectName of ["one", "two", "three", "four"]) app.add({ projectName });
  app.says("t1", "working");
  app.says("t2", "needs_you", "A prompt may not have arrived");
  app.get("t3").result = "checked";
  app.says("t3", "ready");
  app.phase("t4", { state: "waiting", until: null });
  await start();
  await click("#send-open");
  const notes = () => all(".send-row small").map(note => note.textContent);
  expect(notes()).toEqual(["Working", "Needs you", "Checked", "Waiting for the reset"]);
  expect(notes()).toEqual([0, 1, 2, 3].map(chip));
  // Whoever needs the person gets no common prompt before the person has looked.
  expect(all<HTMLInputElement>(".send-row input").map(tick => tick.checked)).toEqual([true, false, true, true]);
});

test("an agent that waits for the person gets a common prompt only when it is ticked", async () => {
  for (const projectName of ["one", "two"]) app.add({ projectName });
  app.phase("t2", { state: "needsYou" });
  await start();
  await click("#send-open");
  await type("#send-text", "Go on.");
  const tick = all<HTMLInputElement>(".send-row input")[1];
  expect([tick.checked, tick.disabled]).toEqual([false, false]);
  await click(tick);
  expect($("#send-submit").textContent).toBe("Send to 2");
  await click("#send-submit");
  expect(calls("terminals_send")).toEqual([{ ids: ["t1", "t2"], text: "Go on." }]);
});

test("closing the window tells once that the terminals go on", async () => {
  app.add();
  await start();
  store.delete("keebye.terminals.told");
  await click("#window-close");
  expect($<HTMLDialogElement>("#leave-dialog").open).toBe(true);
  // The main window goes too, so this names the way in that is always there.
  expect($("#leave-text").textContent).toContain("Choose Factory in the Keebye menu");
  expect(bridge.window.close).not.toHaveBeenCalled();
  await click("#leave-submit");
  expect(bridge.window.close).toHaveBeenCalledTimes(1);
  $<HTMLDialogElement>("#leave-dialog").close();
  await click("#window-close");
  expect(bridge.window.close).toHaveBeenCalledTimes(2);
});

async function chooseQuit(working: number, waiting = 0, tasks = 0) {
  app.quitQuestion = { working, waiting, tasks };
  bridge.listeners.get("terminals-quit")!({ payload: undefined });
  await settle(50);
}

test("Quit Keebye asks first while a terminal works, and Cancel keeps everything", async () => {
  app.add();
  await start();
  const dialog = $<HTMLDialogElement>("#quit-dialog");
  expect(dialog.open).toBe(false);
  await chooseQuit(2);
  expect(dialog.open).toBe(true);
  expect(dialog.textContent).toContain("Quit Keebye?");
  expect($("#quit-text").textContent).toBe("2 terminals are still running. Quitting ends them.");
  expect(document.activeElement).toBe($("#quit-cancel"));
  await click("#quit-cancel");
  expect(dialog.open).toBe(false);
  expect(calls("terminals_quit")).toEqual([{ quit: false }]);
  // Escape closes a dialog without a click.
  await chooseQuit(1);
  dialog.close();
  await settle();
  expect(calls("terminals_quit")).toEqual([{ quit: false }, { quit: false }]);
  await chooseQuit(1);
  await click("#quit-submit");
  expect(calls("terminals_quit").slice(2)).toEqual([{ quit: true }]);
});

test("a window that opens for the question shows it, and one that opens later does not", async () => {
  app.add();
  app.quitQuestion = { working: 1, waiting: 0, tasks: 0 };
  await start();
  expect($<HTMLDialogElement>("#quit-dialog").open).toBe(true);
  expect($("#quit-text").textContent).toBe("1 terminal is still running. Quitting ends it.");
  await click("#quit-cancel");
  await start();
  expect($<HTMLDialogElement>("#quit-dialog").open).toBe(false);
});

test("the question names the terminals that wait for a usage limit and the open coding tasks", () => {
  const text = (working: number, waiting: number, tasks = 0, chats = 0) => quitText({ working, waiting, tasks, chats });
  expect(text(1, 1)).toBe("1 terminal is still running and 1 waits for its usage limit. Quitting ends them.");
  expect(text(3, 2)).toBe("3 terminals are still running and 2 wait for their usage limit. Quitting ends them.");
  expect(text(0, 1)).toBe("1 terminal waits for its usage limit. Quitting ends it.");
  expect(text(0, 0, 1)).toBe("1 coding task is not finished. Quitting ends it.");
  expect(text(2, 0, 2)).toBe("2 terminals are still running and 2 coding tasks are not finished. Quitting ends them.");
  expect(text(0, 0, 0, 1)).toBe("1 chat is not finished. Quitting ends it.");
  expect(text(0, 0, 1, 2)).toBe("1 coding task is not finished and 2 chats are not finished. Quitting ends them.");
  expect(text(1, 1, 1)).toBe("1 terminal is still running, 1 waits for its usage limit and 1 coding task is not finished. Quitting ends them.");
});

test("a failed quit is told", async () => {
  app.add();
  await start();
  app.refuse.terminals_quit = "no";
  await chooseQuit(1);
  await click("#quit-submit");
  expect($("#term-notice").hidden).toBe(false);
});

test("nine is the most, and the page says so instead of failing", async () => {
  for (let i = 0; i < 9; i++) app.add();
  await start();
  expect(visible()).toHaveLength(9);
  expect($(".pane-spare")).toBeNull();
  await cmd("t");
  $<HTMLInputElement>('input[name="how"][value="terminal"]').click();
  await settle();
  expect($("#new-blocked").textContent).toBe("9 terminals are open, which is the most at once. Close one first.");
  await click("#new-submit");
  expect(calls("terminals_open")).toEqual([]);
});

test("every control has a name and a longer text to point at", async () => {
  app.add();
  app.add();
  await start();
  for (const control of all("button").filter(b => !b.closest("[hidden]"))) {
    expect(control.getAttribute("aria-label") || control.textContent!.trim(), control.outerHTML).toBeTruthy();
    if (!control.textContent!.trim()) expect(control.dataset.hover, control.outerHTML).toBeTruthy();
    expect((control.dataset.hover ?? "").length).toBeLessThanOrEqual(90);
  }
});

// Clicking a window that is not in front focuses it between press and release, and every second something may have changed.
const waits = () => ({ plan: { keepGoing: true, repeat: null }, phase: { state: "waiting" as const, until: Date.now() / 1000 + 3600 } });
test.each<[string, number, [number, number], () => Promise<unknown>]>([
  ["nothing open", 0, [1280, 800], async () => {}],
  ["one terminal", 1, [1280, 800], async () => {}],
  ["four", 4, [1280, 800], async () => {}],
  ["nine", 9, [1280, 800], async () => {}],
  ["the list over the panes", 4, [460, 420], async () => { await click("#list-open"); expect(all("button.run")).toHaveLength(4); }],
  ["the sheet for a new one", 4, [1280, 800], () => cmd("t")],
  ["the sheet for several", 4, [1280, 800], () => click("#send-open")],
  ["the panel of one that waits", 4, [1280, 800], () => click(panes()[3].querySelector<HTMLElement>("[aria-haspopup=dialog]")!)],
  ["the menu", 4, [1280, 800], () => click(panes()[0].querySelector<HTMLElement>("[aria-haspopup=menu]")!)],
  ["the question whether to end one", 4, [1280, 800], async () => { await click(button(panes()[0], "Close terminal")); expect($(".pane-ask")).not.toBeNull(); }],
  ["one that has ended", 4, [1280, 800], async () => { app.exit("t1", 1); await settle(1100); expect($(".pane-ended")).not.toBeNull(); }],
  ["the question before quitting", 4, [1280, 800], () => chooseQuit(1)],
])("no click is lost when the window comes to the front or a second passes, with %s", async (_, count, size, prepare) => {
  for (let i = 0; i < count; i++) app.add(i === 2 ? { phase: { state: "needsYou" } } : i === 3 ? waits() : { agent: i % 2 ? "codex" : "claude" });
  await start(size);
  await prepare();
  expect(await lostClicks(async () => { window.dispatchEvent(new Event("focus")); await settle(200); })).toEqual([]);
  expect(await lostClicks(() => settle(3000))).toEqual([]);
  expect(await lostClicks(async () => { bridge.listeners.get("terminals-changed")!({ payload: null }); await settle(200); })).toEqual([]);
});

test("a pressed button keeps its words until it is let go", async () => {
  for (let i = 0; i < 3; i++) app.add(i ? {} : { phase: { state: "needsYou" } });
  await start();
  const needs = $("#term-needs"), change = async () => { app.terminals[1].phase = { state: "needsYou" }; app.changed(); await settle(1200); };
  expect(await lostClicks(change, needs)).toEqual([]);
  expect(needs.textContent).toBe("1 needs you");
  await settle(100);
  expect(needs.textContent).toBe("2 need you");
});

/** News comes while a button is held, and is only taken in once it is let go. */
async function pressDuringNews(target: HTMLElement): Promise<void> {
  const pointer = (type: string) => target.dispatchEvent(new MouseEvent(type, { bubbles: true, button: 0 }));
  pointer("pointerdown");
  bridge.listeners.get("terminals-changed")!({ payload: null });
  await settle(80);
  pointer("pointerup");
  target.click();
}

test("a terminal does not come back when it is ended while news arrives", async () => {
  store.set("keebye.terminals.told", "yes");
  app.add();
  app.add();
  await start();
  await click(button(panes()[1], "Close terminal"));
  await pressDuringNews(button(panes()[1], "End terminal"));
  const counts = new Set<number>();
  for (let ms = 0; ms < 300; ms += 10) { await settle(10); counts.add(panes().length); }
  expect([...counts]).toEqual([1]);
  expect($("#term-notice").hidden).toBe(true);
});

test("a terminal opened while news arrives stays, with the keyboard in it", async () => {
  await start();
  await pressDuringNews($(USUAL));
  await settle(10);
  const [opened] = panes();
  await settle(500);
  expect(panes()).toEqual([opened]);
  expect(document.activeElement).toBe(made[made.length - 1].area);
});

test("the row in use stays in sight when the window gets smaller", async () => {
  const seen = HTMLElement.prototype.scrollIntoView = vi.fn();
  for (let i = 0; i < 9; i++) app.add();
  await start([700, 420]);
  await cmd("9");
  seen.mockClear();
  window.innerWidth = 460;
  window.dispatchEvent(new Event("resize"));
  await settle(100);
  expect(seen.mock.contexts).toEqual([rowOf(8)]);
});

test("a list that someone has scrolled stays there while the time goes on", async () => {
  const seen = HTMLElement.prototype.scrollIntoView = vi.fn();
  for (let i = 0; i < 9; i++) app.add();
  await start([460, 420]);
  expect(seen).toHaveBeenCalled();
  seen.mockClear();
  await settle(5000);
  expect(seen).not.toHaveBeenCalled();
  await cmd("9");
  expect(seen.mock.contexts).toEqual([rowOf(8)]);
});

test("a plan that cannot be saved while its panel closes is told", async () => {
  store.set("keebye.terminals.told", "yes");
  app.add({ plan: { keepGoing: true, repeat: { prompt: "Run the tests.", times: 3 } } });
  await start();
  await click(panes()[0].querySelector<HTMLElement>('[aria-haspopup="dialog"]')!);
  const field = $<HTMLTextAreaElement>(".plan-panel textarea");
  field.value = "Run the slow tests too.";
  field.dispatchEvent(new Event("input", { bubbles: true }));
  const invoke = bridge.invoke;
  bridge.invoke = (command: string, args: unknown) => { if (command === "terminals_plan") throw "Offline"; return invoke(command, args); };
  await press("Escape");
  await settle(100);
  expect(document.querySelector(".plan-panel")).toBeNull();
  expect($("#term-notice").hidden).toBe(false);
  expect($("#term-notice-text").textContent).toBe("Could not change autonomous mode. Try again.");
});

// --- The line that says whether one can talk ----------------------------------------------

test("the line in the bar names the terminal that has the keyboard, and leads to Keebye when dictation cannot start", async () => {
  let availability = { available: true, reason: "ready" };
  const answers: Record<string, () => unknown> = {
    dictation_availability: () => availability, effective_model_status: () => ({ status: "ready" }), pipeline_snapshot: () => ({ state: "idle" }),
    hotkey_status: () => ({ requested: "Fn", armed: "Fn" }), get_settings: () => ({ hotkey: "Fn", custom_hotkey: null, dictation_mode: "hold" }), question_pending: () => false,
  };
  const invoke = bridge.invoke;
  bridge.invoke = (command: string, args: unknown) => answers[command]?.() ?? invoke(command, args);
  vi.spyOn(document, "hasFocus").mockReturnValue(true);
  app.add({ agent: "claude" });
  app.add({ agent: "shell" });
  await start();
  const says = () => $("#voice-line").getAttribute("aria-label");
  await cmd("1");
  expect(says()).toBe("Hold Fn to talk to Claude Code");
  await cmd("2");
  expect(says()).toBe("Hold Fn to talk to the shell");
  // Its program has ended, so nothing would arrive there.
  app.terminals[1].running = false;
  bridge.listeners.get("terminals-changed")!({ payload: null });
  await settle(50);
  expect(says()).toBe("This terminal has ended");
  $("#new-open").focus();
  await settle(50);
  expect(says()).toBe("Hold Fn to talk");
  availability = { available: false, reason: "signed_out" };
  bridge.listeners.get("dictation-availability")!({ payload: availability });
  await settle(50);
  await click(button($("#voice-line"), "Sign in to dictate. Go to the main window"));
  expect(calls("terminals_leave")).toHaveLength(1);
});

test("the arrow leads back to the main window, and the terminals go on", async () => {
  app.add();
  await start();
  const back = $("#term-back");
  expect(back.getAttribute("aria-label")).toBe("Back to Keebye");
  expect(back.textContent).toBe("Keebye");
  expect($(".window-controls").nextElementSibling).toBe(back);
  // The page still has a name for those who do not see it.
  expect($("h1").textContent).toBe("Factory");
  await click(back);
  await settle(500);
  expect(calls("terminals_leave")).toHaveLength(1);
  expect(calls("terminals_left")).toHaveLength(1);
  expect(bridge.window.close).not.toHaveBeenCalled();
  expect(app.terminals).toHaveLength(1);
  app.refuse.terminals_leave = "no window";
  await click(back);
  expect($("#term-notice-text").textContent).toBe("Could not go back to Keebye. Try again.");
});

test("Cmd+[ goes back too, and Ctrl+Shift+B on Windows, where the usual keys belong to the programs", async () => {
  await start();
  expect($("#term-back").dataset.hover).toBe("Go back to the main window. Your terminals keep running. (⌘[)");
  expect(await cmd("[")).toBe(true);
  expect(calls("terminals_leave")).toHaveLength(1);
  // Escape, for a program.
  expect(await press("[", { ctrlKey: true })).toBe(false);
  vi.stubGlobal("navigator", { userAgent: "Mozilla/5.0 (Windows NT 10.0; Win64; x64)" });
  await start();
  expect($("#term-back").dataset.hover).toBe("Go back to the main window. Your terminals keep running. (Ctrl+Shift+B)");
  expect(await press("ArrowLeft", { altKey: true })).toBe(false);
  expect(await press("b", { ctrlKey: true, code: "KeyB" })).toBe(false);
  expect(await press("[", { ctrlKey: true })).toBe(false);
  expect(calls("terminals_leave")).toHaveLength(1);
  expect(await press("B", { ctrlKey: true, shiftKey: true, code: "KeyB" })).toBe(true);
  expect(calls("terminals_leave")).toHaveLength(2);
});

test("the key to go back is found on every keyboard", async () => {
  await start();
  // German and French: [ needs Option, so the key in its place counts.
  expect(await cmd("ü", { code: "BracketLeft" })).toBe(true);
  expect(await cmd("Dead", { code: "BracketLeft" })).toBe(true);
  // Dvorak: [ is beside the zero.
  expect(await cmd("[", { code: "Minus" })).toBe(true);
  // French Bépo: that is undo.
  expect(await cmd("z", { code: "BracketLeft" })).toBe(false);
  vi.stubGlobal("navigator", { userAgent: "Mozilla/5.0 (Windows NT 10.0; Win64; x64)" });
  const both = (key: string, code: string) => press(key, { ctrlKey: true, shiftKey: true, code });
  await start();
  // Dvorak has B on another key and X in its place. Russian has no B at all.
  expect(await both("B", "KeyN")).toBe(true);
  expect(await both("X", "KeyB")).toBe(false);
  expect(await both("И", "KeyB")).toBe(true);
});

test("a prompt being written for autonomous mode is saved when Cmd+[ goes back", async () => {
  app.add({ plan: { keepGoing: true, repeat: null } });
  await start();
  await click(panes()[0].querySelector<HTMLElement>('[aria-haspopup="dialog"]')!);
  await click(all(".plan-panel input[role=switch]")[1]);
  const prompt = $<HTMLTextAreaElement>(".plan-panel textarea");
  prompt.focus();
  prompt.value = "Look once more.";
  prompt.dispatchEvent(new Event("input", { bubbles: true }));
  expect(await cmd("[")).toBe(true);
  expect(calls("terminals_plan")).toHaveLength(1);
  expect(calls("terminals_plan")[0].plan.repeat.prompt).toBe("Look once more.");
  expect(calls("terminals_leave")).toHaveLength(1);
});

test("the window does not show the page before its styles are there", async () => {
  app.entrance = { from: { left: 140, top: 30, width: 1000, height: 740 }, nova: false };
  vi.spyOn(document, "readyState", "get").mockReturnValue("interactive");
  await start();
  expect(calls("terminals_entrance")).toHaveLength(1);
  expect(calls("terminals_show")).toHaveLength(0);
  window.dispatchEvent(new Event("load"));
  await settle(50);
  expect(calls("terminals_show")).toHaveLength(1);
});

test("the page opens from the dashboard while it reads its terminals", async () => {
  app.entrance = { from: { left: 140, top: 30, width: 1000, height: 740 }, nova: true };
  app.add();
  await start();
  await settle(300);
  expect(app.called.map(call => call.command).filter(command => /entrance|show|settled/.test(command))).toEqual(["terminals_entrance", "terminals_show", "terminals_settled"]);
  expect(panes()).toHaveLength(1);
});

test("Open on a notice leads to its terminal, whether the window was open or not", async () => {
  for (const projectName of ["one", "two", "three"]) app.add({ projectName });
  app.target = "t3";
  await start();
  expect(document.activeElement).toBe(made[2].area);
  // One terminal alone on the screen gives way to the one that was asked for.
  await click(button(panes()[2], "Enlarge"));
  expect(visible()).toEqual([panes()[2]]);
  app.target = "t1";
  bridge.listeners.get("notice-open")!({ payload: null });
  await settle(50);
  expect(visible()).toEqual([panes()[0]]);
  expect(document.activeElement).toBe(made[0].area);
  // It was closed in the meantime.
  app.target = "t9";
  bridge.listeners.get("notice-open")!({ payload: null });
  await settle(50);
  expect(document.activeElement).toBe(made[0].area);
});
