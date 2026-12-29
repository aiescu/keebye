// @vitest-environment jsdom
// The Factory opens on Kee: the first page, an open chat, and the way between
// the chats and the terminals.
import { readFileSync } from "node:fs";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { FakeTerminals } from "./fake-terminals";
import { made } from "./fake-xterm";
import { Course, type CourseName } from "./kee-courses";

const bridge = vi.hoisted(() => ({ invoke: undefined as any, listeners: new Map<string, (e: { payload: unknown }) => void>(), window: {} as Record<string, any>, openUrl: undefined as any }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: (command: string, args: unknown) => new Promise((done, fail) => { try { done(bridge.invoke(command, args)); } catch (e) { fail(e); } }) }));
vi.mock("@tauri-apps/api/event", () => ({ listen: async (name: string, fn: (e: { payload: unknown }) => void) => { bridge.listeners.set(name, fn); return () => {}; } }));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => bridge.window }));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: (url: string) => bridge.openUrl(url) }));
vi.mock("@xterm/xterm", async () => ({ Terminal: (await import("./fake-xterm")).FakeTerm }));
vi.mock("@xterm/addon-fit", () => ({ FitAddon: class { fit() {} } }));
vi.mock("@xterm/addon-web-links", () => ({ WebLinksAddon: class {} }));

let app: FakeTerminals, store: Map<string, string>, dispose: Array<() => void> = [];
const $ = <T extends HTMLElement = HTMLElement>(selector: string) => document.querySelector<T>(selector)!;
const all = (selector: string) => [...document.querySelectorAll<HTMLElement>(selector)];
const calls = (command: string) => app.called.filter(call => call.command === command).map(call => call.args);
const settle = async (ms = 0) => { await vi.advanceTimersByTimeAsync(ms); await vi.advanceTimersByTimeAsync(0); };
const click = async (target: string | HTMLElement) => { (typeof target === "string" ? $(target) : target).click(); await settle(50); };
const named = (text: string, within: ParentNode = document) => [...within.querySelectorAll<HTMLElement>("button")].find(one => !one.closest("[hidden]") && (one.textContent === text || one.getAttribute("aria-label") === text))!;
const press = async (key: string, more: KeyboardEventInit = {}) => {
  const event = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...more });
  (document.activeElement ?? document.body).dispatchEvent(event);
  await settle(50);
  return event.defaultPrevented;
};
const field = () => $<HTMLTextAreaElement>("#kee-input");
const type = async (selector: string, value: string) => { const node = $<HTMLInputElement>(selector); node.value = value; node.dispatchEvent(new Event("input", { bubbles: true })); node.dispatchEvent(new Event("change", { bubbles: true })); await settle(); };
const say = async (text: string) => { await type("#kee-input", text); field().focus(); await press("Enter"); };
const view = () => $("#kee").hidden ? "panes" : $("#kee").dataset.view;
const options = (selector: string) => [...$<HTMLSelectElement>(selector).options].map(one => one.textContent);
const hare = () => $("#kee-hello .figure").dataset.state;

async function start(size: [number, number] = [1280, 800]) {
  [window.innerWidth, window.innerHeight] = size;
  document.documentElement.innerHTML = readFileSync("terminals.html", "utf8").replace(/^[\s\S]*?<html[^>]*>/, "");
  vi.resetModules();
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
  vi.useFakeTimers({ now: new Date(2026, 11, 24, 9, 0) });
  made.length = 0;
  store = new Map();
  bridge.listeners.clear();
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

// --- The first page ----------------------------------------------------------

test("the Factory opens on one question and one field, with the keyboard in it and Kee awake", async () => {
  await start();
  expect(view()).toBe("start");
  expect($("#kee-title").textContent).toBe("What should get done?");
  expect(document.activeElement).toBe(field());
  expect(hare()).toBe("ready");
  field().blur();
  expect(hare()).toBe("resting");
  // Nothing to list yet, so there is no list.
  expect($("#runs").hidden).toBe(true);
});

test("Return sends, Shift and Return begin a new line, and an input method is left alone", async () => {
  await start();
  await type("#kee-input", "Why is the sky blue?");
  expect(await press("Enter", { shiftKey: true })).toBe(false);
  // The input method needs its own Return, so the page may not take it either.
  expect(await press("Enter", { isComposing: true })).toBe(false);
  expect(await press("Enter", { keyCode: 229 } as KeyboardEventInit)).toBe(false);
  await press("Enter", { repeat: true });
  expect(calls("agent_send")).toEqual([]);
  expect(await press("Enter")).toBe(true);
  expect(calls("agent_send")).toEqual([{ id: null, text: "Why is the sky blue?", project: null, access: "read", keepGoing: false }]);
  expect(view()).toBe("chat");
  expect(all(".said").map(one => one.textContent)).toEqual(["Why is the sky blue?"]);
  expect(field().value).toBe("");
  expect(document.activeElement).toBe(field());
  expect($(".turn .figure").dataset.state).toBe("working");
});

test("nothing is sent without words, and only once while the app has not answered", async () => {
  await start();
  expect($<HTMLButtonElement>("#kee-send").disabled).toBe(true);
  await say("   ");
  expect(calls("agent_send")).toEqual([]);
  await type("#kee-input", "Go");
  expect($<HTMLButtonElement>("#kee-send").disabled).toBe(false);
  $("#kee-send").click();
  $("#kee-send").click();
  await settle(50);
  expect(calls("agent_send")).toHaveLength(1);
});

test("when the app refuses, the words stay and the reason stands under them", async () => {
  await start();
  app.refuse.agent_send = "Three chats are at work. Wait for one of them.";
  await say("Compare the two plans");
  expect(view()).toBe("start");
  expect(field().value).toBe("Compare the two plans");
  expect($("#kee-problem").textContent).toBe("Three chats are at work. Wait for one of them.");
  await type("#kee-input", "Compare");
  expect($("#kee-problem").textContent).toBe("");
});

test("without a folder Kee only looks, and with one the person says whether it may change files", async () => {
  await start();
  expect(options("#kee-folder")).toEqual(["No folder", "keebye", "website"]);
  expect($("#kee-folder-name").textContent).toBe("No folder");
  expect($("#kee-access-pick").hidden).toBe(true);
  await type("#kee-folder", "p2");
  expect($("#kee-folder-name").textContent).toBe("website");
  expect($("#kee-access-pick").hidden).toBe(false);
  expect($("#kee-access-name").textContent).toBe("Only look");
  await type("#kee-access", "edit");
  expect($("#kee-access-name").textContent).toBe("May change files");
  await say("Fix the footer");
  expect(calls("agent_send")[0]).toMatchObject({ project: "p2", access: "edit" });
  // The folder of a chat stays. What it may do there can be changed.
  expect([$("#kee-folder-pick").hidden, $("#kee-place").hidden, $("#kee-place").textContent]).toEqual([true, false, "website"]);
  await type("#kee-access", "read");
  expect(calls("agent_options")).toEqual([{ id: "c-1", access: "read", keepGoing: false }]);
});

test("the page says of each agent only what the app makes sure of", async () => {
  const says = (selector: string) => $(selector).dataset.hover!;
  await start();
  // Without a folder one of them has no way to read a file, and the other one is only asked not to.
  expect(says("#kee-folder")).toBe("Kee sees no files. Choose a folder to let it look at your work.");
  await type("#kee-folder", "p2");
  expect(says("#kee-access")).toBe("It reads what is there and changes nothing");
  await type("#kee-access", "edit");
  expect(says("#kee-access")).toBe("It changes files there. It never sends or publishes anything.");
  app.kee.setup.works = "codex";
  window.dispatchEvent(new Event("focus"));
  await settle(50);
  expect(says("#kee-folder")).toBe("/Users/ada/work/website. Codex can also read files outside it.");
  expect(says("#kee-access")).toBe("It can change files there. Codex can also read files outside this folder.");
  await type("#kee-access", "read");
  expect(says("#kee-access")).toBe("It changes nothing. Codex can also read files outside this folder.");
  await type("#kee-folder", "");
  expect(says("#kee-folder")).toBe("Kee gets no folder. Codex can still read other files on this computer.");
  // In an open chat the agent of that chat counts.
  for (const works of ["claude", "codex"] as const) app.kee.add([{ kind: "you", text: works }], { title: works, works });
  bridge.listeners.get("agent-chats-changed")!({ payload: null });
  await settle(50);
  await click(all(".run")[0]);
  expect(says("#kee-place")).toBe("Kee gets no folder. Codex can still read other files on this computer.");
  await click(all(".run")[1]);
  expect(says("#kee-place")).toBe("Kee sees no files in this chat");
});

test("the next chat has the last folder again, but may only look until somebody says more", async () => {
  await start();
  await type("#kee-folder", "p2");
  await type("#kee-access", "edit");
  await say("Fix the footer");
  await press("n", { metaKey: true });
  expect(view()).toBe("start");
  expect([$("#kee-folder-name").textContent, $("#kee-access-name").textContent]).toEqual(["website", "Only look"]);
  await type("#kee-access", "edit");
  await type("#kee-folder", "p1");
  expect($("#kee-access-name").textContent).toBe("Only look");
  await start();
  expect($("#kee-folder-name").textContent).toBe("keebye");
});

test("Browse picks a folder and sends nothing yet", async () => {
  await start();
  await click("#kee-browse");
  expect($("#kee-folder-name").textContent).toBe("No folder");
  app.kee.picked = { id: "p9", name: "notes", detail: "/Users/ada/notes", git: false };
  await click("#kee-browse");
  expect($("#kee-folder-name").textContent).toBe("notes");
  expect(document.activeElement).toBe(field());
  expect(calls("agent_send")).toEqual([]);
});

test("the field is as low as its text again when the first message is on its way", async () => {
  // The first page leaves more room for it than a chat does.
  vi.spyOn(HTMLTextAreaElement.prototype, "scrollHeight", "get").mockImplementation(() => view() === "chat" ? 48 : 88);
  await start();
  await say("Hello");
  expect([view(), field().style.height]).toEqual(["chat", "48px"]);
});

test("where changes cannot be taken back, the page says so as soon as Kee may make some", async () => {
  const line = () => $("#kee-forever").hidden ? "" : $("#kee-forever").textContent, says = "What Kee changes in this folder cannot be taken back, so keep a copy.";
  app.kee.picked = { id: "p9", name: "recipes", detail: "/Users/ada/recipes", git: false };
  await start();
  await click("#kee-browse");
  expect([$("#kee-folder-name").textContent, line()]).toEqual(["recipes", ""]);
  await type("#kee-access", "edit");
  expect(line()).toBe(says);
  // With Git one can go back.
  await type("#kee-folder", "p2");
  await type("#kee-access", "edit");
  expect(line()).toBe("");
  await type("#kee-folder", "p9");
  await type("#kee-access", "edit");
  await say("Put the grams first");
  expect([view(), line()]).toEqual(["chat", says]);
  await type("#kee-access", "read");
  expect(line()).toBe("");
});

test("without a known folder there is only the way to choose one", async () => {
  app.projects = [];
  await start();
  expect($("#kee-folder-pick").hidden).toBe(true);
  expect($("#kee-browse").textContent).toBe("Choose a folder…");
});

test("two folders with one name are told apart", async () => {
  app.projects = [{ id: "a", name: "site", detail: "/Users/ada/site", git: true }, { id: "b", name: "Site", detail: "/Users/ada/old/Site", git: true }];
  await start();
  expect(options("#kee-folder")).toEqual(["No folder", "site (/Users/ada/site)", "Site (/Users/ada/old/Site)"]);
});

test("an example goes into the field and waits there, and with a folder the examples are about it", async () => {
  await start();
  const examples = () => all(".kee-example").map(one => one.textContent!);
  expect(examples()).toHaveLength(4);
  expect(examples()[0]).toBe("What needs me?");
  const second = examples()[1];
  await click(all(".kee-example")[1]);
  expect(field().value).toBe(second);
  expect(document.activeElement).toBe(field());
  expect(calls("agent_send")).toEqual([]);
  await type("#kee-folder", "p1");
  expect(examples()[1]).toBe("Tell me in plain words what is in this folder");
});

test("What needs me? is answered at once by the page, from what goes on, and no agent starts", async () => {
  app.kee.add([], { title: "The summer menu", state: "needs", line: "Which of the two?" });
  await start();
  const ask = named("What needs me?");
  await click(ask);
  expect(ask.getAttribute("aria-expanded")).toBe("true");
  expect(all("#kee-report .report-line").map(one => one.textContent)).toEqual(["The summer menu needs you: Which of the two?"]);
  app.tasksAre(app.job({ state: "done", summary: "All good.", task: "Check the links" }));
  await settle(1100);
  expect(all("#kee-report .report-line").map(one => one.textContent)).toEqual(["The summer menu needs you: Which of the two?", "Check the links is ready: All good."]);
  await click(ask);
  expect($("#kee-report").hidden).toBe(true);
  // Typed or spoken it is the same question.
  await say("what needs me");
  expect([$("#kee-report").hidden, field().value]).toEqual([false, ""]);
  expect(calls("agent_send")).toEqual([]);
  await click(all("#kee-report .report-line")[0]);
  expect($("#chat-title").textContent).toBe("The summer menu");
});

test("a line of What needs me? keeps the keyboard while other things go on, and gives it back when it goes", async () => {
  const one = app.kee.add([{ kind: "you", text: "One" }], { title: "One", state: "working", line: "Reading" });
  const two = app.kee.add([{ kind: "you", text: "Two" }], { title: "Two", state: "working", line: "Reading" });
  await start();
  await say("What needs me?");
  const line = all("#kee-report button").find(button => button.textContent!.startsWith("Two"))!;
  line.focus();
  app.kee.does(one.id, [], { state: "needs", line: "Which page?" });
  await settle();
  expect(all("#kee-report .report-line").map(one => one.textContent)).toEqual(["One needs you: Which page?", "Two is still working: Reading"]);
  expect(document.activeElement).toBe(line);
  app.kee.does(two.id, [], { state: "needs", line: "Which color?" });
  await settle();
  expect(document.activeElement).toBe(line);
  expect(line.textContent).toBe("Two needs you: Which color?");
  app.kee.does(two.id, [], { state: "resting", line: "" });
  await settle();
  expect(document.activeElement).toBe(named("What needs me?"));
});

test("an example about earlier changes needs a folder that keeps them", async () => {
  app.kee.folders = [{ id: "/Users/ada/recipes", name: "recipes", detail: "/Users/ada/recipes", git: false }];
  await start();
  const examples = () => all("#kee-examples .kee-example").slice(1).map(one => one.textContent), changed = "Say what changed here in the last week";
  await type("#kee-folder", "p1");
  expect(examples()).toEqual(["Tell me in plain words what is in this folder", changed, "Find one thing worth fixing and explain it"]);
  await type("#kee-folder", "/Users/ada/recipes");
  expect(examples()).toEqual(["Tell me in plain words what is in this folder", "Find one thing worth fixing and explain it"]);
});

test("a terminal is one click away, in the folder that is chosen, and asks before it changes a file", async () => {
  store.set("keebye.terminals.last", JSON.stringify({ agent: "codex", folder: "/Users/ada/work/website", access: "auto", keepGoing: true, repeats: 3 }));
  await start();
  expect($("#kee-terminals").textContent).toBe("Or open a terminal: Claude Code, Codex, Shell");
  await type("#kee-folder", "p1");
  await click(named("Open Codex in a terminal"));
  expect(calls("terminals_open").map(one => one.request)).toEqual([expect.objectContaining({ agent: "codex", project: "p1", access: "ask" })]);
  expect(calls("terminals_plan")).toEqual([]);
  expect(view()).toBe("panes");
  expect(document.activeElement).toBe(made[0].area);
});

test("without a folder an agent in a terminal asks for one, and a shell needs none", async () => {
  await start();
  await click(named("Open Claude Code in a terminal"));
  expect([calls("terminals_choose_project").length, calls("terminals_open").length]).toEqual([1, 0]);
  await click(named("Open Shell in a terminal"));
  expect(calls("terminals_open")[0].request).toMatchObject({ agent: "shell", project: "" });
});

test("a terminal does not open in a folder that only a chat may use", async () => {
  app.kee.picked = { id: "p9", name: "recipes", detail: "/Users/ada/recipes", git: false };
  await start();
  await click("#kee-browse");
  for (const agent of ["Claude Code", "Shell"]) {
    const link = named(`Open ${agent} in a terminal`);
    expect(link.dataset.hover).toBe("Needs a folder with Git, and recipes has none");
    await click(link);
    expect($("#term-notice-text").textContent).toBe("This folder has no Git, so only a chat can work in it. Choose a Git project.");
    await click("#term-notice-close");
  }
  // Nothing opens, nothing asks, and the folder is still chosen for Kee.
  expect([calls("terminals_choose_project").length, app.terminals.length, view(), $("#kee-folder-name").textContent]).toEqual([0, 0, "start", "recipes"]);
  await type("#kee-folder", "");
  expect(named("Open Shell in a terminal").dataset.hover).toBe("A plain terminal in your home folder");
});

test("a terminal opens in the folder of an earlier chat", async () => {
  app.kee.folders = [{ id: "/Users/ada/Documents/site", name: "site", detail: "/Users/ada/Documents/site", git: true }];
  await start();
  await type("#kee-folder", "/Users/ada/Documents/site");
  await click(named("Open Claude Code in a terminal"));
  expect(calls("terminals_open")[0].request).toMatchObject({ agent: "claude", project: "/Users/ada/Documents/site" });
  expect([calls("terminals_choose_project").length, view()]).toEqual([0, "panes"]);
});

test("only what this computer has can be opened", async () => {
  app.agents = { claude: false, codex: true, blocked: null };
  await start();
  expect($("#kee-terminals").textContent).toBe("Or open a terminal: Codex, Shell");
});

test("the keyboard meets the first page in the order one reads it", async () => {
  await start();
  await type("#kee-folder", "p1");
  const stops = all("#kee :is(textarea, select, button, input)").filter(one => !one.closest("[hidden]") && !(one as HTMLButtonElement).disabled).map(one => one.id || one.textContent);
  expect(stops).toEqual(["kee-input", "kee-folder", "kee-browse", "kee-access", "kee-with", "What needs me?", "Tell me in plain words what is in this folder", "Say what changed here in the last week", "Find one thing worth fixing and explain it", "Claude Code", "Codex", "Shell"]);
});

// --- Before Kee can work --------------------------------------------------------

test("with both agents and no choice yet, one question stands in the place of the field", async () => {
  Object.assign(app.kee.setup, { works: null });
  await start();
  expect(view()).toBe("choose");
  expect($("#kee-title").textContent).toBe("Which one should Kee work with?");
  expect($("#kee-form").hidden).toBe(true);
  expect(document.activeElement).toBe($('#kee-choose input[value="claude"]'));
  $('#kee-choose input[value="codex"]').click();
  await click(named("Continue"));
  expect(calls("agent_choose")).toEqual([{ works: "codex" }]);
  expect(view()).toBe("start");
  expect($("#kee-with").textContent).toBe("with Codex");
  expect(document.activeElement).toBe(field());
});

test("with one agent there is nothing to ask", async () => {
  Object.assign(app.kee.setup, { works: null, found: ["codex"] });
  await start();
  expect([view(), $("#kee-with").textContent]).toEqual(["start", "with Codex"]);
});

test("without an agent the page says how to get one, and looks again when asked", async () => {
  Object.assign(app.kee.setup, { works: null, found: [] });
  app.agents = { claude: false, codex: false, blocked: null };
  await start();
  expect(view()).toBe("none");
  expect($("#kee-title").textContent).toBe("Kee works with Claude Code or Codex");
  await click(named("Get Claude Code"));
  await click(named("Get Codex"));
  expect(bridge.openUrl.mock.calls).toEqual([["https://claude.com/product/claude-code"], ["https://openai.com/codex/"]]);
  expect($("#kee-terminals").textContent).toBe("Or open a terminal: Shell");
  app.kee.setup.found = ["codex"];
  await click(named("Check again"));
  expect(view()).toBe("start");
});

test("Check again shows that it looks, and says when nothing has changed", async () => {
  Object.assign(app.kee.setup, { works: null, found: [] });
  app.agents = { claude: false, codex: false, blocked: null };
  await start();
  let answer = () => {};
  bridge.invoke = (command: string, args: unknown) => command === "agent_setup" ? new Promise(done => { answer = () => done(app.invoke(command, args)); }) : app.invoke(command, args);
  const again = named("Check again") as HTMLButtonElement, still = $("#kee-solve [role=status]"), heard: string[] = [];
  new MutationObserver(() => heard.push(still.textContent!)).observe(still, { childList: true });
  for (let i = 0; i < 2; i++) {
    again.focus();
    await click(again);
    expect([again.disabled, still.textContent]).toEqual([true, ""]);
    answer();
    await settle(50);
    expect([again.disabled, still.textContent, document.activeElement]).toEqual([false, "Keebye still cannot find Claude Code or Codex.", again]);
  }
  expect(heard.filter(Boolean)).toHaveLength(2);
  app.kee.setup.found = ["codex"];
  await click(again);
  answer();
  await settle(50);
  expect([view(), document.activeElement]).toEqual(["start", field()]);
});

test("without Pro the page says what the Factory is and leads to the plans", async () => {
  const needs = (file: string) => readFileSync(`src-tauri/src/${file}.rs`, "utf8").match(/NEED_PRO: &str = "(.+)"/)![1];
  app.kee.setup.blocked = { why: "pro", text: needs("agent_chat") };
  app.agents.blocked = needs("factory_terminals");
  await start();
  expect($("#kee-title").textContent).toBe("The Factory is part of Pro");
  expect($("#kee-text").textContent).toContain("up to nine");
  expect([$("#kee-form").hidden, $("#kee-terminals").textContent, $("#new-open").hidden]).toEqual([true, "", true]);
  await press("t", { metaKey: true });
  expect(document.querySelector("dialog[open]")).toBeNull();
  await click(named("See plans"));
  expect(calls("auth_open_site")).toEqual([{ path: "/#pricing" }]);
  app.refuse.auth_open_site = "no browser";
  await click(named("See plans"));
  expect($("#term-notice-text").textContent).toBe("Could not open Pro: no browser");
  app.kee.setup.blocked = app.agents.blocked = null;
  await click(named("Check again"));
  expect([view(), $("#new-open").hidden]).toEqual(["start", false]);
});

test("a plan that has to be checked again is not taken for none", async () => {
  app.kee.setup.blocked = { why: "paused", text: "Keebye Pro is paused. Connect to the internet." };
  await start();
  expect([$("#kee-title").textContent, $("#kee-text").textContent]).toEqual(["The Factory is not ready yet", "Keebye Pro is paused. Connect to the internet."]);
  expect([named("See plans"), !!named("Open Keebye")]).toEqual([undefined, true]);
});

const NO_PRO = { why: "pro", text: "Kee is part of Keebye Pro." } as const;

test("when Pro ends while a chat works, it can still be read and stopped, but not written to", async () => {
  const chat = await working();
  await type("#kee-input", "And then the other page");
  app.kee.setup.blocked = NO_PRO;
  window.dispatchEvent(new Event("focus"));
  await settle(50);
  expect([view(), $("#chat-title").textContent, $(".said").textContent]).toEqual(["chat", "Why is the page slow?", "Why is the page slow?"]);
  expect([$("#kee-held").textContent, $("#kee-held").hidden, field().hidden, $("#kee-send").hidden]).toEqual(["Kee is part of Keebye Pro. You can still read this chat.", false, true, true]);
  await click("#kee-stop");
  expect(chat.state).toBe("resting");
  expect([$("#kee-stop").hidden, document.activeElement]).toEqual([true, named("See plans")]);
  await click(named("See plans"));
  expect(calls("auth_open_site")).toEqual([{ path: "/#pricing" }]);
  // What was not sent waits in the field until Pro is back.
  app.kee.setup.blocked = null;
  window.dispatchEvent(new Event("focus"));
  await settle(50);
  expect([$("#kee-held").hidden, field().hidden, field().value, $("#kee-send").hidden]).toEqual([true, false, "And then the other page", false]);
});

test("when Pro ends while the cursor is in the field, the keyboard goes to what one can do about it", async () => {
  await working();
  // In a browser a field that is hidden loses the keyboard at once.
  Object.defineProperty(field(), "hidden", { get() { return this.hasAttribute("hidden"); }, set(on) { this.toggleAttribute("hidden", on); if (on) this.blur(); } });
  field().focus();
  app.kee.setup.blocked = NO_PRO;
  window.dispatchEvent(new Event("focus"));
  await settle(50);
  expect(document.activeElement).toBe(named("See plans"));
});

test("without Pro a chat opens from the list, and can be renamed and deleted", async () => {
  app.kee.add([{ kind: "you", text: "Hello" }, { kind: "agent", text: "Good morning.", done: true }], { title: "Hello", keepGoing: true });
  Object.assign(app.kee.setup, { blocked: { why: "paused", text: "Keebye Pro is paused." } });
  await start();
  expect(view()).toBe("blocked");
  await click(".run[data-kind=chat]");
  expect([view(), $(".answer").textContent, document.activeElement]).toEqual(["chat", "Good morning.", named("Open Keebye")]);
  const keep = async () => { await click("#chat-more"); return all(".menu-item").find(one => one.textContent!.startsWith("Keep going"))! as HTMLButtonElement; };
  // Less is always possible, more is not.
  await click(await keep());
  expect(app.kee.chats[0].keepGoing).toBe(false);
  expect((await keep()).disabled).toBe(true);
  await press("Escape");
  await click("#chat-more");
  await click(all(".menu-item").find(one => one.textContent === "Rename")!);
  await type("#chat-rename", "Morning");
  $("#chat-rename").focus();
  await press("Enter");
  expect($("#chat-title").textContent).toBe("Morning");
  await click("#chat-more");
  await click(all(".menu-item").find(one => one.textContent === "Delete chat")!);
  $<HTMLFormElement>("#chat-delete-form").dispatchEvent(new Event("submit", { cancelable: true }));
  await settle(50);
  expect([view(), app.kee.chats]).toEqual(["blocked", []]);
});

test("signed out, the chats are gone from the page and it leads back to Keebye", async () => {
  app.kee.add([{ kind: "you", text: "Secret" }], { title: "Secret plans" });
  await start();
  await click(".run[data-kind=chat]");
  expect($("#chat-title").textContent).toBe("Secret plans");
  await type("#kee-input", "Not sent yet");
  app.kee.setup.blocked = { why: "signedOut", text: "Sign in to Keebye first." };
  app.agents.blocked = "Sign in to Keebye first.";
  app.auth = { authenticated: false, session_revision: 2 };
  window.dispatchEvent(new Event("focus"));
  await settle(50);
  expect(view()).toBe("blocked");
  expect($("#kee-text").textContent).toBe("Sign in to Keebye first.");
  expect($("#runs").hidden).toBe(true);
  expect($("#chat-title").textContent + $("#chat-thread").textContent + field().value).toBe("");
  await click(named("Open Keebye"));
  expect(calls("terminals_leave")).toHaveLength(1);
});

// --- An open chat ----------------------------------------------------------------

/** A chat that is at work, open in front. */
async function working() {
  await start();
  await say("Why is the page slow?");
  return app.kee.chats[0];
}

test("steps and words arrive while it works, and Stop takes the place of Send", async () => {
  const chat = await working();
  expect([$("#kee-send").hidden, $("#kee-stop").hidden]).toEqual([true, false]);
  app.kee.does(chat.id, [{ seq: 2, kind: "step", icon: "read", text: "Reading home.css", detail: null, state: "running" }]);
  await settle();
  expect(all(".now .step-text").map(one => one.textContent)).toEqual(["Reading home.css"]);
  app.kee.does(chat.id, [{ seq: 2, kind: "step", icon: "read", text: "Read home.css", detail: null, state: "done" }, { seq: 3, kind: "agent", text: "It is the ", done: false }]);
  // Only the end is read aloud, not each part of the way there.
  app.kee.does(chat.id, [{ seq: 3, kind: "agent", text: "It is the picture.", done: true }]);
  expect($("#term-announce").textContent).toBe("");
  app.kee.does(chat.id, [], { state: "ready", line: "It is the picture." });
  await settle();
  expect($(".answer").textContent).toBe("It is the picture.");
  expect($(".work-name").textContent).toMatch(/^Worked for /);
  expect([$("#kee-send").hidden, $("#kee-stop").hidden]).toEqual([false, true]);
  expect($("#term-announce").textContent).toBe("Kee: It is the picture.");
});

// In front of the person the app lets a chat rest at once.
for (const state of ["ready", "needs", "resting"] as const) test(`a screen reader hears the answer once when the turn ends as "${state}"`, async () => {
  const chat = await working(), heard: string[] = [];
  new MutationObserver(() => heard.push($("#term-announce").textContent!)).observe($("#term-announce"), { childList: true });
  app.kee.does(chat.id, [{ seq: 2, kind: "agent", text: "I look at the page first.", done: true }, { seq: 3, kind: "step", icon: "read", text: "Read home.css", detail: null, state: "done" }]);
  app.kee.does(chat.id, [{ seq: 4, kind: "agent", text: "Which **page** do you mean?", done: true }]);
  await settle(50);
  expect(heard).toEqual([]);
  app.kee.does(chat.id, [], { state, line: "Which page do you mean?" });
  await settle(50);
  app.kee.does(chat.id, [], { state: "resting" });
  await settle(10_000);
  expect(heard).toEqual(["Kee: Which page do you mean?"]);
});

test("a screen reader hears what went wrong, and hears it again when it goes wrong again", async () => {
  const chat = await working(), heard: string[] = [], said = "The agent stopped before it finished.";
  new MutationObserver(() => heard.push($("#term-announce").textContent!)).observe($("#term-announce"), { childList: true });
  app.kee.does(chat.id, [{ seq: 2, kind: "agent", text: "I look at the page first.", done: true }]);
  app.kee.does(chat.id, [{ seq: 3, kind: "note", tone: "problem", text: said, action: "retry" }], { state: "needs", line: "Did not finish" });
  await settle(50);
  expect(heard).toEqual([said]);
  await click(named("Try again"));
  app.kee.does(chat.id, [{ seq: 4, kind: "note", tone: "problem", text: said, action: "retry" }], { state: "needs", line: "Did not finish" });
  await settle(50);
  expect(heard).toEqual([said, said]);
});

test("a problem that turns up after the answer stands under it, and a screen reader hears it", async () => {
  const chat = await working(), said = "Keebye could not save this chat just now. It tries again with the next change in it.";
  app.kee.does(chat.id, [{ kind: "agent", text: "It is one large picture.", done: true }]);
  app.kee.does(chat.id, [], { state: "ready" });
  await settle(50);
  app.kee.does(chat.id, [{ kind: "note", tone: "problem", text: said, action: null }]);
  await settle(50);
  expect([$(".answer").textContent, $(".note").textContent, $(".note button")]).toEqual(["It is one large picture.", said, null]);
  expect($("#term-announce").textContent).toBe(said);
});

test("Return while it works keeps the words, and Stop ends the work", async () => {
  const chat = await working();
  await say("And the other page?");
  expect(field().value).toBe("And the other page?");
  expect($("#kee-problem").textContent).toBe("Kee is still at the last one. Stop it, or wait a moment.");
  $("#kee-stop").focus();
  await click("#kee-stop");
  expect(calls("agent_stop")).toEqual([{ id: chat.id }]);
  expect($(".note").textContent).toBe("You stopped Kee.");
  expect(field().value).toBe("And the other page?");
  expect(document.activeElement).toBe(field());
});

/** The answer to `command` is on its way while `meanwhile` happens, and comes after the news of that. */
const overtaken = (command: string, meanwhile: () => void) => {
  bridge.invoke = (name: string, args: unknown) => {
    const answer = app.invoke(name, args);
    if (name === command) meanwhile();
    return answer;
  };
};

test("an answer that comes after later news changes nothing", async () => {
  const chat = await working();
  app.kee.does(chat.id, [{ seq: 2, kind: "note", tone: "problem", text: "It did not work.", action: "retry" }], { state: "needs" });
  await settle(50);
  overtaken("agent_retry", () => app.kee.does(chat.id, [{ seq: 3, kind: "note", tone: "problem", text: "Could not start.", action: "retry" }], { state: "needs", line: "Could not start" }));
  await click(named("Try again"));
  expect([$("#kee-send").hidden, $("#kee-stop").hidden]).toEqual([false, true]);
  overtaken("agent_chats", () => app.kee.does(chat.id, [], { title: "A better name" }));
  bridge.listeners.get("agent-chats-changed")!({ payload: null });
  await settle(50);
  expect([$("#chat-title").textContent, $(".run[data-kind=chat] .run-name").textContent]).toEqual(["A better name", "A better name"]);
});

test("an answer that comes late takes no words off the page", async () => {
  const chat = await working(), old = structuredClone(chat);
  app.kee.does(chat.id, [{ seq: 2, kind: "agent", text: "It is the picture.", done: true }], { state: "ready" });
  await settle(50);
  const invoke = bridge.invoke;
  // The first answer was written down before the news. The second one is still on its way.
  let asked = 0;
  bridge.invoke = (command: string, args: unknown) => command !== "agent_chat" ? invoke(command, args) : asked++ ? new Promise(() => {}) : old;
  await click(".run[data-kind=chat]");
  expect([asked, $(".answer").textContent]).toEqual([2, "It is the picture."]);
});

test("a chat that has gone on while it was read is read once more", async () => {
  const chat = app.kee.add([{ kind: "you", text: "Hello" }], { title: "Hello", state: "working" });
  await start();
  overtaken("agent_chat", () => { if (chat.state === "working") app.kee.does(chat.id, [{ kind: "agent", text: "Good morning.", done: true }], { state: "needs" }); });
  await click(".run[data-kind=chat]");
  expect(calls("agent_chat")).toHaveLength(2);
  expect([$(".answer").textContent, $("#kee-stop").hidden]).toEqual(["Good morning.", true]);
});

test("a chat that somebody writes in, or that has just ended, stands first in the list", async () => {
  for (const title of ["The menu", "The letter", "The trip"]) app.kee.add([{ kind: "you", text: title }], { title });
  const order = () => all(".run[data-kind=chat] .run-name").map(one => one.textContent);
  await start();
  expect(order()).toEqual(["The trip", "The letter", "The menu"]);
  await click(all(".run[data-kind=chat]")[2]);
  vi.advanceTimersByTime(1000);
  await say("With less salt");
  expect(order()).toEqual(["The menu", "The trip", "The letter"]);
  // One that works behind it ends.
  await click(all(".run[data-kind=chat]")[1]);
  await say("By train");
  app.kee.does("c-1", [{ kind: "agent", text: "Done.", done: true }], { state: "ready" });
  await settle();
  expect(order()).toEqual(["The menu", "The trip", "The letter"]);
});

test("news that was missed is read again", async () => {
  const chat = await working();
  const count = calls("agent_chat").length, listener = bridge.listeners.get("agent-chat")!;
  bridge.listeners.delete("agent-chat");
  app.kee.does(chat.id, [{ seq: 2, kind: "step", icon: "read", text: "Read a", detail: null, state: "done" }, { seq: 3, kind: "agent", text: "One.", done: true }]);
  bridge.listeners.set("agent-chat", listener);
  app.kee.does(chat.id, [{ kind: "step", icon: "read", text: "Reading b", detail: null, state: "running" }]);
  await settle(50);
  expect(calls("agent_chat")).toHaveLength(count + 1);
  expect($(".answer").textContent).toBe("One.");
});

test("an old note that comes again does not hide that something was missed", async () => {
  const chat = await working();
  app.kee.does(chat.id, [{ seq: 2, kind: "note", tone: "problem", text: "It did not work.", action: "retry" }], { state: "needs" });
  await settle(50);
  const before = calls("agent_chat").length;
  // The step with the number 3 never arrived.
  app.kee.does(chat.id, [{ seq: 2, kind: "note", tone: "problem", text: "It did not work.", action: null }, { seq: 4, kind: "step", icon: "read", text: "Read a", detail: null, state: "done" }], { state: "working" });
  await settle(50);
  expect(calls("agent_chat")).toHaveLength(before + 1);
});

// The app tells the last words first, and then in a row of its own that the turn is over.
for (const state of ["ready", "needs"] as const) test(`a turn that ends as "${state}" behind another window is not taken for seen`, async () => {
  const chat = await working(), focus = vi.spyOn(document, "hasFocus").mockReturnValue(false);
  window.dispatchEvent(new Event("blur"));
  app.kee.does(chat.id, [{ seq: 2, kind: "agent", text: "It is the picture.", done: true }]);
  await settle(50);
  const before = calls("agent_chat").length;
  app.kee.does(chat.id, [], { state, line: "It is the picture." });
  await settle(10_000);
  expect(calls("agent_chat")).toHaveLength(before);
  focus.mockRestore();
});

test("a turn that ends in a chat that is not in front is not taken for seen", async () => {
  const chat = await working();
  await click("#chat-new");
  app.kee.does(chat.id, [{ seq: 2, kind: "agent", text: "It is the picture.", done: true }]);
  await settle(50);
  const before = calls("agent_chat").length;
  app.kee.does(chat.id, [], { state: "ready", line: "It is the picture." });
  await settle(10_000);
  expect(calls("agent_chat")).toHaveLength(before);
});

test("the answer has been seen after a moment, but not behind another window", async () => {
  const chat = await working();
  const count = calls("agent_chat").length, front = vi.spyOn(document, "hasFocus").mockReturnValue(false);
  window.dispatchEvent(new Event("blur"));
  await settle(50);
  app.kee.does(chat.id, [{ seq: 2, kind: "agent", text: "Done.", done: true }], { state: "ready" });
  await settle(10_000);
  expect(calls("agent_chat")).toHaveLength(count);
  expect($(".turn .figure").dataset.state).toBe("ready");
  front.mockReturnValue(true);
  window.dispatchEvent(new Event("focus"));
  await settle(5000);
  expect(calls("agent_chat").slice(count)).toEqual([{ id: chat.id, seen: true }]);
  expect($(".turn .figure").dataset.state).toBe("resting");
});

for (const [what, state] of [["a question", "needs"], ["a limit", "limit"]] as const) test(`${what} needs the person until they have come back to it`, async () => {
  const chat = await working(), front = vi.spyOn(document, "hasFocus").mockReturnValue(false);
  window.dispatchEvent(new Event("blur"));
  await settle(50);
  const count = calls("agent_chat").length;
  app.kee.does(chat.id, [{ seq: 2, kind: "agent", text: "Which one?", done: true }], { state, line: "Which one?" });
  await settle(10_000);
  expect([calls("agent_chat").length, $("#term-needs").textContent]).toEqual([count, "1 needs you"]);
  front.mockReturnValue(true);
  window.dispatchEvent(new Event("focus"));
  await settle(20_000);
  expect(calls("agent_chat").slice(count)).toEqual([{ id: chat.id, seen: true }]);
  expect($("#term-needs").hidden).toBe(true);
});

test("a chat that comes to the front because the last terminal was closed has been seen as well", async () => {
  const pane = app.add(), chat = await working();
  await click(`[data-run="terminal:${pane.id}"]`);
  expect(view()).toBe("panes");
  app.kee.does(chat.id, [{ seq: 2, kind: "agent", text: "Which page do you mean?", done: true }], { state: "needs", line: "Which page do you mean?", seen: false });
  await settle(50);
  expect($(".run[data-kind=chat]").dataset.state).toBe("needs_you");
  app.exit(pane.id, 0);
  await settle(50);
  await click(named("Remove"));
  await settle(5000);
  expect([view(), $(".run[data-kind=chat]").dataset.state]).toEqual(["chat", "resting"]);
});

test("a chat that is opened behind another window has not been seen", async () => {
  await start();
  app.kee.add([{ kind: "you", text: "Hello" }, { kind: "agent", text: "Which day?", done: true }], { state: "needs", line: "Which day?", seen: false });
  app.emit("agent-chats-changed");
  await settle(50);
  const front = vi.spyOn(document, "hasFocus").mockReturnValue(false);
  await click(".run[data-kind=chat]");
  await settle(5000);
  expect(calls("agent_chat").map(call => (call as { seen: boolean }).seen)).toEqual([false]);
  front.mockRestore();
});

test("a chat that is opened needs the person no more, and What needs me? agrees", async () => {
  for (const title of ["One", "Two"]) app.kee.add([{ kind: "you", text: "Hello" }, { kind: "agent", text: "Which one?", done: true }], { title, state: "needs", line: "Which one?" });
  await start();
  expect($("#term-needs").textContent).toBe("2 need you");
  await click(named("One. Needs you. Which one?") ?? all(".run[data-kind=chat]")[1]);
  await settle(50);
  expect(calls("agent_chat")).toEqual([{ id: "c-1", seen: true }]);
  expect($("#term-needs").textContent).toBe("1 needs you");
  await click("#chat-new");
  await click(named("What needs me?"));
  expect(all(".report-line").map(one => one.textContent)).toEqual(["Two needs you: Which one?"]);
});

test("reading a chat again behind another window does not say that somebody has seen it", async () => {
  const chat = await working();
  vi.spyOn(document, "hasFocus").mockReturnValue(false);
  window.dispatchEvent(new Event("blur"));
  await settle(50);
  // The step with the number 3 never arrived.
  app.kee.does(chat.id, [{ seq: 4, kind: "agent", text: "Which one?", done: true }], { state: "needs" });
  await settle(10_000);
  expect(calls("agent_chat").pop()).toEqual({ id: chat.id, seen: false });
  expect($("#term-needs").textContent).toBe("1 needs you");
});

test("the app knows which chat is in front, so it sends no notice about it", async () => {
  vi.spyOn(document, "hasFocus").mockReturnValue(true);
  const chat = await working(), last = () => calls("terminals_focus").pop();
  expect(last()).toEqual({ id: chat.id });
  vi.mocked(document.hasFocus).mockReturnValue(false);
  window.dispatchEvent(new Event("blur"));
  await settle();
  expect(last()).toEqual({ id: null });
  vi.mocked(document.hasFocus).mockReturnValue(true);
  window.dispatchEvent(new Event("focus"));
  await settle();
  expect(last()).toEqual({ id: chat.id });
  await press("n", { metaKey: true });
  expect(last()).toEqual({ id: null });
});

test("spoken words go to Kee while its field has the keyboard", async () => {
  const invoke = bridge.invoke;
  bridge.invoke = (command: string, args: unknown) => ({
    dictation_availability: { available: true, reason: "ready" }, effective_model_status: { status: "ready" }, pipeline_snapshot: { state: "idle" },
    hotkey_status: { requested: "RightCmd", armed: "RightCmd" }, question_pending: false,
  } as Record<string, unknown>)[command] ?? invoke(command, args);
  app.kee.setup.name = "Nova";
  vi.spyOn(document, "hasFocus").mockReturnValue(true);
  await start();
  expect($(".voice-capsule").dataset.hover).toBe("Hold Right ⌘ while you speak. Your words go to Nova.");
  field().blur();
  await settle(50);
  expect($(".voice-capsule").dataset.hover).toBe("Hold Right ⌘ while you speak. Your words go where the cursor is.");
});

test("each chat keeps the words that were not sent, and so does the first page", async () => {
  app.kee.add([], { title: "One" });
  app.kee.add([], { title: "Two" });
  await start();
  await type("#kee-input", "A new thought");
  await click(named("One. Resting"));
  expect(field().value).toBe("");
  await type("#kee-input", "More about one");
  await click(named("Two. Resting"));
  expect(field().value).toBe("");
  await click(named("One. Resting"));
  expect(field().value).toBe("More about one");
  await click("#chat-new");
  expect(field().value).toBe("A new thought");
  // Once they are sent, the next new chat begins empty.
  await press("Enter");
  expect(view()).toBe("chat");
  await click("#chat-new");
  expect(field().value).toBe("");
});

/** The app takes its time with a message. Answers with what lets it go on. */
function slowly(): () => Promise<void> {
  let go = (): void => {};
  bridge.invoke = (command: string, args: unknown) => command === "agent_send" ? new Promise((done, fail) => { go = () => { try { done(app.invoke(command, args)); } catch (e) { fail(e); } }; }) : app.invoke(command, args);
  return async () => { go(); await settle(50); };
}

test("whoever goes to another chat while a message is on its way stays there", async () => {
  app.kee.add([{ kind: "you", text: "Hello" }], { title: "One" });
  await start();
  const arrive = slowly();
  await say("Something new");
  await click(named("One. Resting"));
  await type("#kee-input", "More about one");
  await arrive();
  expect([$("#chat-title").textContent, field().value]).toEqual(["One", "More about one"]);
  expect(all(".run[data-kind=chat] .run-name").map(one => one.textContent)).toEqual(["Something new", "One"]);
});

test("words that come into the field while a message is on its way are kept for the next one", async () => {
  await start();
  const ready = async () => { app.kee.does(app.kee.chats[0].id, [], { state: "ready" }); await settle(); };
  let arrive = slowly();
  await say(" Why is the page slow?");
  // Somebody speaks on, so the words come after the ones that are being sent.
  await type("#kee-input", " Why is the page slow? And the other page? ");
  await arrive();
  expect([all(".said").map(one => one.textContent), field().value]).toEqual([["Why is the page slow?"], "And the other page? "]);
  await ready();
  arrive = slowly();
  await say("And the other page?");
  // Another word that only begins the same.
  await type("#kee-input", "And the other page?! ");
  await arrive();
  expect(field().value).toBe("And the other page?! ");
  // Also when they have gone to another chat with it.
  await ready();
  arrive = slowly();
  await say("Look at the pictures");
  await type("#kee-input", "Look at the pictures\nand the fonts");
  await click("#chat-new");
  await arrive();
  expect(field().value).toBe("");
  await click(".run[data-kind=chat]");
  expect(field().value).toBe("and the fonts");
});

test("a message that is answered after another person signed in shows nothing", async () => {
  await start();
  let arrive!: (chat: unknown) => void;
  bridge.invoke = (command: string, args: unknown) => command === "agent_send" ? new Promise(done => { arrive = done; }) : app.invoke(command, args);
  await say("Something secret");
  app.auth = { ...app.auth, user: { email: "grace@example.com" }, session_revision: 2 };
  window.dispatchEvent(new Event("focus"));
  await settle(50);
  arrive(app.kee.add([{ kind: "you", text: "Something secret" }], { title: "Something secret" }));
  await settle(50);
  expect([view(), field().value]).toEqual(["start", ""]);
  expect(all(".run")).toEqual([]);
  expect(document.body.textContent).not.toContain("Something secret");
});

test("the view stays at the end only while the person is there", async () => {
  const chat = await working(), scroll = $("#chat-scroll");
  Object.defineProperties(scroll, { scrollHeight: { configurable: true, value: 1000 }, clientHeight: { configurable: true, value: 400 } });
  const grow = (text: string) => { app.kee.does(chat.id, [{ seq: 2, kind: "agent", text, done: false }]); return settle(); };
  await grow("One");
  expect(scroll.scrollTop).toBe(1000);
  scroll.scrollTop = 100;
  scroll.dispatchEvent(new Event("scroll"));
  expect($("#chat-newest").hidden).toBe(false);
  await grow("One two");
  expect(scroll.scrollTop).toBe(100);
  await click("#chat-newest");
  expect(scroll.scrollTop).toBe(1000);
  expect($("#chat-newest").hidden).toBe(true);
  expect(document.activeElement).toBe(field());
});

/** The chat of a small window, as high as `sizes` says. */
function sized(sizes: { height: number }): HTMLElement {
  const scroll = $("#chat-scroll");
  Object.defineProperties(scroll, { scrollHeight: { configurable: true, get: () => sizes.height }, clientHeight: { configurable: true, value: 400 } });
  return scroll;
}
const scrollTo = (scroll: HTMLElement, top: number) => { scroll.scrollTop = top; scroll.dispatchEvent(new Event("scroll")); };

test("whoever goes back a line or two stays there while the answer grows, and follows it again at the end", async () => {
  const chat = await working(), sizes = { height: 1000 }, scroll = sized(sizes);
  const grow = (text: string) => { sizes.height += 20; app.kee.does(chat.id, [{ seq: 2, kind: "agent", text, done: false }]); return settle(); };
  scrollTo(scroll, 600);
  await grow("It");
  // The browser stops at the end of the page.
  scrollTo(scroll, sizes.height - 400);
  // One press of the arrow key goes back 40 pixels.
  scrollTo(scroll, 580);
  expect($("#chat-newest").hidden).toBe(false);
  await grow("It is");
  await settle(3000);
  expect(scroll.scrollTop).toBe(580);
  // New words can also come before the page hears that somebody went back.
  scroll.scrollTop = 570;
  await grow("It is the");
  expect(scroll.scrollTop).toBe(570);
  // Going down, the end does not have to be met exactly.
  scrollTo(scroll, 640);
  expect($("#chat-newest").hidden).toBe(true);
  await grow("It is the picture");
  expect(scroll.scrollTop).toBe(sizes.height);
});

test("the chat stays at its end while somebody writes a message of several lines", async () => {
  const chat = await working(), sizes = { height: 1000 }, scroll = sized(sizes), card = $(".kee-field");
  scrollTo(scroll, 600);
  // Safari moves the chat as soon as the card leaves it more room, even if that is only to measure the text.
  Object.defineProperty(card, "offsetHeight", { value: 96 });
  Object.defineProperty(field(), "scrollHeight", { get: () => { if (card.style.minHeight !== "96px") scroll.scrollTop = 576; return 72; } });
  await type("#kee-input", "And then\nlook at the tests");
  expect([field().style.height, card.style.minHeight]).toEqual(["72px", ""]);
  sizes.height += 20;
  app.kee.does(chat.id, [{ seq: 2, kind: "agent", text: "It is the picture", done: false }]);
  await settle();
  expect([scroll.scrollTop, $("#chat-newest").hidden]).toEqual([sizes.height, true]);
});

test("the steps of the last answer stay in view when somebody opens them", async () => {
  const chat = await working(), sizes = { height: 1000 }, scroll = sized(sizes);
  app.kee.does(chat.id, [{ seq: 2, kind: "step", icon: "read", text: "Read home.css", detail: null, state: "done" }, { seq: 3, kind: "agent", text: "It is the picture.", done: true }], { state: "ready" });
  await settle(3000);
  scrollTo(scroll, 600);
  // The steps come under the line that was pressed, so the page gets longer below it.
  $(".work summary").click();
  sizes.height = 1700;
  $(".work").dispatchEvent(new Event("toggle"));
  await settle(3000);
  expect($<HTMLDetailsElement>(".work").open).toBe(true);
  expect(scroll.scrollTop).toBe(600);
  expect($("#chat-newest").hidden).toBe(false);
  // Closed again, the end is where it was.
  $(".work summary").click();
  sizes.height = 1000;
  $(".work").dispatchEvent(new Event("toggle"));
  expect($("#chat-newest").hidden).toBe(true);
});

test("words that somebody marks stay in view while the answer grows", async () => {
  const chat = await working(), sizes = { height: 1000 }, scroll = sized(sizes);
  const grow = (text: string) => { sizes.height += 20; app.kee.does(chat.id, [{ seq: 2, kind: "agent", text, done: false }]); return settle(); };
  await grow("One.");
  scrollTo(scroll, 620);
  getSelection()!.selectAllChildren($(".answer p"));
  await grow("One.\n\nTwo.");
  expect([scroll.scrollTop, String(getSelection()), $("#chat-newest").hidden]).toEqual([620, "One.", false]);
  // Newest leads to the end again, also with the words still marked.
  await click("#chat-newest");
  expect(scroll.scrollTop).toBe(sizes.height);
});

test("at the limit the chat goes on after the reset only when somebody says so, or with the other agent at once", async () => {
  const chat = await working();
  app.kee.limit(chat.id);
  await settle();
  expect(chat.keepGoing).toBe(false);
  await click(named("Keep going after the reset"));
  expect(calls("agent_options")).toEqual([{ id: chat.id, access: "read", keepGoing: true }]);
  expect(all(".note").map(one => one.textContent)).toEqual(["Claude Code reached its usage limit. Kee goes on at 12:01.Do not go on", "Codex can go on with this chat on its own account.Continue with Codex"]);
  expect([$("#kee-send").hidden, $(".run[data-kind=chat]").dataset.state]).toEqual([false, "waiting"]);
  await click(named("Do not go on"));
  expect(calls("agent_options").pop()).toEqual({ id: chat.id, access: "read", keepGoing: false });
  expect([named("Do not go on"), !!named("Keep going after the reset")]).toEqual([undefined, true]);
  await click(named("Continue with Codex"));
  expect(calls("agent_retry")).toEqual([{ id: chat.id, works: "codex" }]);
  expect($("#kee-with").textContent).toBe("with Codex");
});

test("the wait for a limit is read aloud when it is turned on and off, and the keyboard stays on its button", async () => {
  const chat = await working(), heard: string[] = [];
  app.kee.limit(chat.id);
  await settle();
  new MutationObserver(() => heard.push($("#term-announce").textContent!)).observe($("#term-announce"), { childList: true });
  named("Keep going after the reset").focus();
  await click(document.activeElement as HTMLElement);
  expect(document.activeElement).toBe(named("Do not go on"));
  await click(document.activeElement as HTMLElement);
  expect(document.activeElement).toBe(named("Keep going after the reset"));
  expect(heard).toEqual(["Claude Code reached its usage limit. Kee goes on at 12:01.", "Claude Code reached its usage limit. It resets at 12:00."]);
  // A key that is held down turns it only once.
  expect(await press("Enter", { repeat: true })).toBe(true);
});

test("a problem that has been solved does not stand under the answer that came after it", async () => {
  const chat = await working();
  app.kee.does(chat.id, [{ seq: 2, kind: "note", tone: "problem", text: "Claude Code is signed out on this computer.", action: "signIn" }, { kind: "note", tone: "info", text: "When you have signed in, try again.", action: "retry" }], { state: "needs" });
  await settle();
  expect(all(".notes .note")).toHaveLength(2);
  await click(named("Try again"));
  expect(all(".notes .note")).toEqual([]);
  app.kee.does(chat.id, [{ kind: "agent", text: "It is the picture.", done: true }], { state: "ready" });
  await settle();
  expect([$(".answer").textContent, all(".notes .note").length]).toEqual(["It is the picture.", 0]);
  // Whoever wants to know what happened finds it with the work.
  expect(all(".work .aside").map(one => one.textContent)).toEqual(["Claude Code is signed out on this computer.", "When you have signed in, try again."]);
});

test("a button that has done its work gives the keyboard to the field", async () => {
  const chat = await working();
  app.kee.limit(chat.id);
  await settle();
  named("Continue with Codex").focus();
  await click(document.activeElement as HTMLElement);
  expect([named("Continue with Codex"), document.activeElement]).toEqual([undefined, field()]);
});

test("wherever Kee asks which agent to work with, each one shows its own icon", async () => {
  await start();
  const icons = (from: string) => [...document.querySelectorAll<HTMLImageElement>(`${from} label`)]
    .map(label => [label.textContent, label.querySelector("img")?.getAttribute("src"), label.querySelector("img")?.alt]);
  const both = [["Claude Code", "/icons/apps/claude-code.png", ""], ["Codex", "/icons/apps/codex.png", ""]];
  expect(icons("#kee-choose")).toEqual(both);
  expect(icons("#kee-works")).toEqual(both);
});

test("signed out of the agent, one button opens it in a terminal to sign in", async () => {
  const chat = await working();
  app.kee.does(chat.id, [{ seq: 2, kind: "note", tone: "problem", text: "Claude Code is signed out.", action: "signIn" }], { state: "needs" });
  await settle();
  await click(named("Sign in"));
  expect(calls("agent_sign_in")).toEqual([{ works: "claude", cols: 80, rows: 24 }]);
  expect(view()).toBe("panes");
  // One line over the terminal says what to do there, and leads back.
  expect($(".pane .pane-guide p").textContent).toBe("Sign in here, then go back to your chat.");
  expect($(".pane-guide").nextElementSibling).toBe($(".pane-body"));
  await click(named("Back to the chat"));
  expect([view(), $("#chat-title").textContent, document.activeElement]).toEqual(["chat", "Why is the page slow?", field()]);
  expect(all(".run").map(one => one.dataset.run)).toEqual(["chat:" + chat.id, "terminal:t1"]);
});

test("only the terminal in which one signs in has the line over it", async () => {
  app.add();
  await start();
  await press("1", { metaKey: true, code: "Digit1" });
  expect(view()).toBe("panes");
  expect(all(".pane-guide")).toHaveLength(0);
});

for (const [works, name, url] of [["claude", "Claude Code", "https://code.claude.com/docs/en/setup#update-claude-code"], ["codex", "Codex", "https://learn.chatgpt.com/docs/codex/cli#getting-started"]] as const) test(`a ${name} that is too old leads to the page of its maker about updating it`, async () => {
  app.kee.setup.works = works;
  const chat = await working();
  app.kee.does(chat.id, [{ seq: 2, kind: "note", tone: "problem", text: `This ${name} is too old for Keebye.`, action: "update" }, { kind: "note", tone: "info", text: "When you have updated it, try again.", action: "retry" }], { state: "needs", line: name + " needs an update" });
  await settle();
  await click(named("How to update"));
  expect(bridge.openUrl.mock.calls).toEqual([[url]]);
  expect(view()).toBe("chat");
  await click(named("Try again"));
  expect(calls("agent_retry")).toEqual([{ id: chat.id, works: null }]);
});

test("a chat is renamed in its place", async () => {
  const chat = await working();
  await click("#chat-more");
  await click(named("Rename"));
  const name = $<HTMLInputElement>("#chat-rename");
  expect([document.activeElement, name.value]).toEqual([name, "Why is the page slow?"]);
  name.value = "The slow page";
  await press("Enter");
  expect(calls("agent_rename")).toEqual([{ id: chat.id, title: "The slow page" }]);
  expect($("#chat-title").textContent).toBe("The slow page");
  await click("#chat-more");
  await click(named("Rename"));
  name.value = "No";
  await press("Escape");
  expect(calls("agent_rename")).toHaveLength(1);
  expect(name.hidden).toBe(true);
});

test("deleting a chat asks first, and then the first page is there", async () => {
  await working();
  const remove = async () => { await click("#chat-more"); await click(all(".menu-item").find(one => one.textContent === "Delete chat")!); };
  await remove();
  expect($("#chat-delete-text").textContent).toContain("Why is the page slow?");
  await click(named("Keep it"));
  expect(calls("agent_delete")).toEqual([]);
  await remove();
  $<HTMLFormElement>("#chat-delete-form").dispatchEvent(new Event("submit", { cancelable: true }));
  await settle(50);
  expect(calls("agent_delete")).toEqual([{ id: "c-1" }]);
  expect(view()).toBe("start");
  expect(all(".run")).toEqual([]);
});

test("without Pro the keyboard goes to See plans after a chat was deleted", async () => {
  app.kee.add([{ kind: "you", text: "Hello" }], { title: "One" });
  app.kee.setup.blocked = { why: "pro", text: "Kee is part of Keebye Pro." };
  await start();
  await click(".run[data-kind=chat]");
  await click("#chat-more");
  await click(all(".menu-item").find(one => one.textContent === "Delete chat")!);
  $<HTMLFormElement>("#chat-delete-form").dispatchEvent(new Event("submit", { cancelable: true }));
  await settle(50);
  expect(calls("agent_delete")).toHaveLength(1);
  expect([view(), document.activeElement]).toEqual(["blocked", named("See plans")]);
});

test("Kee takes another name, notes and another agent, and stays open when that fails", async () => {
  app.kee.setup.note = "Keep it short.";
  await start();
  await click("#kee-with");
  expect($<HTMLDialogElement>("#kee-dialog").open).toBe(true);
  expect([$<HTMLInputElement>("#kee-name").value, $<HTMLTextAreaElement>("#kee-note").value]).toEqual(["Kee", "Keep it short."]);
  // The words that were pressed name the agent, so the keyboard begins there.
  expect((document.activeElement as HTMLInputElement).value).toBe("claude");
  $<HTMLInputElement>("#kee-name").value = " Nova ";
  $('#kee-works input[value="codex"]').click();
  const save = async () => { $("#kee-about").dispatchEvent(new Event("submit", { cancelable: true })); await settle(50); };
  app.refuse.agent_save = "This name is too long.";
  await save();
  expect([$("#kee-about-problem").textContent, $<HTMLDialogElement>("#kee-dialog").open]).toEqual(["This name is too long.", true]);
  delete app.refuse.agent_save;
  await save();
  expect(calls("agent_save").pop()).toEqual({ name: "Nova", note: "Keep it short." });
  expect(calls("agent_choose")).toEqual([{ works: "codex" }]);
  expect($<HTMLDialogElement>("#kee-dialog").open).toBe(false);
  expect([$("#kee-with").textContent, field().getAttribute("aria-label")]).toEqual(["with Codex", "Message to Nova"]);
});

const UNKEPT = "Keebye could not open your saved history. Nothing was deleted, but new dictations and chats are not being saved.";

test("when nothing can be saved, that stands over the field, on the first page and in a chat", async () => {
  app.kee.setup.unkept = UNKEPT;
  await start();
  const shown = () => all("#kee-text, #kee-unkept").filter(one => !one.closest("[hidden]")).map(one => one.textContent);
  expect([$("#kee-title").textContent, shown()]).toEqual(["What should get done?", [UNKEPT]]);
  await say("Hello");
  expect([view(), shown()]).toEqual(["chat", [UNKEPT]]);
  app.kee.setup.unkept = null;
  window.dispatchEvent(new Event("focus"));
  await settle(50);
  expect(shown()).toEqual([]);
});

test("a choice that cannot be saved counts until Keebye closes, and the page says so", async () => {
  Object.assign(app.kee.setup, { works: null, unkept: UNKEPT });
  await start();
  expect(view()).toBe("choose");
  $<HTMLFormElement>("#kee-choose").dispatchEvent(new Event("submit", { cancelable: true }));
  await settle(50);
  expect([$("#term-notice-text").textContent, view(), document.activeElement]).toEqual([UNKEPT, "start", field()]);
  // The same for a new name and another agent together.
  await click("#kee-with");
  await type("#kee-name", "Nova");
  $('#kee-works input[value="codex"]').click();
  $<HTMLFormElement>("#kee-about").dispatchEvent(new Event("submit", { cancelable: true }));
  await settle(50);
  expect([$<HTMLDialogElement>("#kee-dialog").open, $("#kee").getAttribute("aria-label"), $("#kee-with").textContent]).toEqual([false, "Nova", "with Codex"]);
  expect($("#term-notice-text").textContent).toBe(UNKEPT + " Your change counts until Keebye closes.");
});

test("the menu of a chat hangs under its button and not over the list", async () => {
  app.kee.add([{ kind: "you", text: "Hello" }], { title: "Hello" });
  await start();
  await click(".run[data-kind=chat]");
  const box = (left: number, right: number) => () => ({ left, right, top: 50, bottom: 80 }) as DOMRect;
  $("#kee").getBoundingClientRect = box(275, 1273);
  $("#chat-more").getBoundingClientRect = box(340, 368);
  vi.spyOn(HTMLElement.prototype, "offsetWidth", "get").mockReturnValue(260);
  await click("#chat-more");
  expect($(".pane-menu").style.left).toBe("340px");
  await click("#chat-more");
  // With room at its left it ends where its button ends.
  $("#chat-more").getBoundingClientRect = box(700, 728);
  await click("#chat-more");
  expect($(".pane-menu").style.left).toBe("468px");
});

// --- Chats beside terminals ---------------------------------------------------------

test("the list leads from a chat to a terminal and back, and a new chat has a key", async () => {
  const pane = app.add();
  app.kee.add([{ kind: "you", text: "Hello" }], { title: "Hello" });
  await start();
  // Whoever has terminals open and never saw Kee finds them as they were.
  expect(view()).toBe("panes");
  expect($("#new-open").textContent!.trim()).toBe("New terminal");
  await click(".run[data-kind=chat]");
  expect([view(), $("#chat-title").textContent, $(".run[aria-current]").dataset.run]).toEqual(["chat", "Hello", "chat:c-1"]);
  expect(document.activeElement).toBe(field());
  await press("n", { metaKey: true });
  expect([view(), $("#chat-new").getAttribute("aria-current")]).toEqual(["start", "true"]);
  await press("1", { metaKey: true, code: "Digit1" });
  expect([view(), $(".run[aria-current]").dataset.run]).toEqual(["panes", "terminal:" + pane.id]);
  expect(document.activeElement).toBe(made[0].area);
});

test("where the list is only marks, a button opens all of it with the keyboard on a chat", async () => {
  app.kee.add([{ kind: "you", text: "Hello" }], { title: "From last week" });
  await start([800, 560]);
  document.head.innerHTML = '<style>.runs:not([data-open]) .run[data-state="resting"] { display: none; }</style>';
  // It stays like this until the next drawing, which finds nothing for Tab.
  await settle(1500);
  expect(all(".run").map(row => row.tabIndex)).toEqual([-1]);
  await click("#list-open");
  expect(document.activeElement).toBe($(".run"));
});

test("the list over a small page is gone as soon as somebody goes on without it", async () => {
  app.kee.add([{ kind: "you", text: "Hello" }], { title: "One" });
  app.add();
  await start([600, 560]);
  const open = () => $("#runs").hasAttribute("data-open");
  await click("#list-open");
  expect(open()).toBe(true);
  await press("n", { metaKey: true, code: "KeyN" });
  expect([view(), document.activeElement, open()]).toEqual(["start", field(), false]);
  await click("#list-open");
  await press("1", { metaKey: true, code: "Digit1" });
  expect([view(), document.activeElement, open()]).toEqual(["panes", made[0].area, false]);
  await click("#list-open");
  // Tab leads out of it, but its own button closes it only when it is pressed.
  $("#list-open").focus();
  expect(open()).toBe(true);
  $(".run").focus();
  $("#new-open").focus();
  expect(open()).toBe(false);
  // A press with the mouse on a row takes the keyboard off the list first, in Safari's engine.
  await click("#list-open");
  (document.activeElement as HTMLElement).blur();
  await click(".run[data-run^=terminal]");
  expect([view(), open()]).toEqual(["panes", false]);
  // Another window in front is not another place on the page.
  await click("#list-open");
  $(".run").dispatchEvent(new FocusEvent("focusout", { bubbles: true, relatedTarget: null }));
  expect(open()).toBe(true);
});

test("the window opens again on what was in front", async () => {
  app.add();
  app.kee.add([{ kind: "you", text: "Hello" }], { title: "Hello" });
  await start();
  await click(".run[data-kind=chat]");
  await start();
  expect([view(), $("#chat-title").textContent]).toEqual(["chat", "Hello"]);
  await click("#chat-new");
  await start();
  expect(view()).toBe("start");
  await press("1", { metaKey: true, code: "Digit1" });
  await start();
  expect(view()).toBe("panes");
});

test("when the last terminal is closed, Kee is there with the keyboard", async () => {
  app.add();
  await start();
  app.exit("t1", 0);
  await settle(50);
  await click(named("Remove"));
  expect(view()).toBe("start");
  expect(document.activeElement).toBe(field());
  // The Return that ended the terminal may still be held.
  await press("Enter", { repeat: true });
  expect(calls("agent_send")).toEqual([]);
});

test("a terminal that comes later does not take the page away from somebody who writes", async () => {
  await start();
  field().dispatchEvent(new KeyboardEvent("keydown", { key: "H", bubbles: true }));
  await type("#kee-input", "Half a sentence");
  app.add();
  app.changed();
  await settle(50);
  expect([view(), field().value]).toEqual(["start", "Half a sentence"]);
  expect(all(".run").map(one => one.dataset.run)).toEqual(["terminal:t1"]);
});

test("Open on a notice leads to the chat", async () => {
  app.add();
  app.kee.add([{ kind: "you", text: "Hello" }], { title: "Hello", state: "ready" });
  app.target = "c-1";
  await start();
  expect([view(), $("#chat-title").textContent]).toEqual(["chat", "Hello"]);
});

test("after Open on a notice the app knows the chat in front, even when a terminal had the keyboard", async () => {
  app.add();
  app.kee.add([{ kind: "you", text: "Hello" }], { title: "Hello", state: "ready" });
  await start();
  await press("1", { metaKey: true, code: "Digit1" });
  expect(document.activeElement).toBe(made[0].area);
  const focus = vi.spyOn(document, "hasFocus").mockReturnValue(false);
  window.dispatchEvent(new Event("blur"));
  await settle(50);
  focus.mockReturnValue(true);
  window.dispatchEvent(new Event("focus"));
  app.target = "c-1";
  bridge.listeners.get("notice-open")!({ payload: null });
  await settle(500);
  expect(document.activeElement).toBe(field());
  expect(calls("terminals_focus").pop()).toEqual({ id: "c-1" });
});

test("F6 goes between the field and the bar", async () => {
  await start();
  await press("F6");
  expect($("#term-bar").contains(document.activeElement)).toBe(true);
  await press("F6");
  expect(document.activeElement).toBe(field());
});

test("on Windows the key for a new chat needs Shift, since Ctrl+N belongs to the programs", async () => {
  vi.stubGlobal("navigator", { ...navigator, platform: "Win32", userAgent: "Windows NT 10.0" });
  app.add();
  await start();
  await press("n", { ctrlKey: true });
  expect(view()).toBe("panes");
  await press("N", { ctrlKey: true, shiftKey: true });
  expect(view()).toBe("start");
  expect($("#chat-new").dataset.hover).toContain("Ctrl+Shift+N");
});

// --- What the app itself has written down ------------------------------------------

/** The page with the app's own answers behind it. `more`: where the course did in one step what the page does in two. */
async function play(name: CourseName, more: Record<string, object> = {}): Promise<Course> {
  const course = new Course(name, ({ event, payload }) => bridge.listeners.get(event)?.({ payload: structuredClone(payload) })), other = bridge.invoke;
  bridge.invoke = (command: string, args: unknown) => {
    if (!command.startsWith("agent_")) return other(command, args);
    app.called.push({ command, args });
    return structuredClone(course.invoke(command, { ...args as object, ...more[command] }));
  };
  await start();
  return course;
}
const steps = () => all(".now .step-text").map(one => one.textContent);
const told = () => all(".note").map(one => [one.querySelector("p")!.textContent, one.querySelector("button")?.textContent ?? ""]);
const chatRow = () => $(".run[data-kind=chat]");
/** The person looks at something else, and comes back. */
async function away() { vi.spyOn(document, "hasFocus").mockReturnValue(false); window.dispatchEvent(new Event("blur")); await settle(50); }
async function back() { vi.spyOn(document, "hasFocus").mockReturnValue(true); window.dispatchEvent(new Event("focus")); await settle(50); }
/** One turn, up to where the agent has ended it behind another window. */
async function until(course: Course, text: string, access = "read") {
  await type("#kee-folder", "/Users/ana/site");
  await type("#kee-access", access);
  await say(text);
  await away();
}

test("course: an answer grows, waits for the person, and is seen when they come back", async () => {
  const course = await play("answer");
  await until(course, "What does the form ask for?");
  const seen = [];
  for (let i = 0; i < 6; i++) { course.goesOn(); await settle(); seen.push([steps(), $(".answer")?.textContent ?? "", chatRow().dataset.state]); }
  expect(seen).toEqual([
    [["Reading form.html"], "", "working"], [["Read form.html"], "", "working"],
    // The steps fold as soon as there are words to read.
    [[], "The form", "working"], [[], "The form asks for a name.", "working"],
    [[], "The form asks for a name.", "working"], [[], "The form asks for a name.", "ready"],
  ]);
  await back();
  await settle(5000);
  expect([chatRow().dataset.state, $(".answer").textContent, course.over]).toEqual(["resting", "The form asks for a name.", true]);
});

test("course: a question needs the person until they have seen it", async () => {
  const course = await play("question");
  await until(course, "Fix the label of the form", "edit");
  course.goesOn();
  course.goesOn();
  await settle();
  expect([chatRow().dataset.state, $(".answer").textContent]).toEqual(["needs_you", "There are two forms. Which one do you mean?"]);
  await back();
  await settle(5000);
  expect([chatRow().dataset.state, $(".answer").textContent, course.over]).toEqual(["resting", "There are two forms. Which one do you mean?", true]);
});

test("course: at the limit one lets the chat wait, and then not", async () => {
  const course = await play("limit"), text = "Claude Code reached its usage limit. It resets at 17:46.", other = ["Codex can go on with this chat on its own account.", "Continue with Codex"];
  await until(course, "Read all of it");
  course.goesOn();
  await settle();
  expect([chatRow().dataset.state, told()]).toEqual(["needs_you", [[text, "Keep going after the reset"], other]]);
  await back();
  await settle(5000);
  expect(chatRow().dataset.state).toBe("resting");
  await click(named("Keep going after the reset"));
  const waits = "Claude Code reached its usage limit. Kee goes on at 17:47.";
  expect([chatRow().dataset.state, told()]).toEqual(["waiting", [[waits, "Do not go on"], other]]);
  // Nothing says any more that it goes on.
  await click(named("Do not go on"));
  expect([chatRow().dataset.state, told()]).toEqual(["resting", [[text, "Keep going after the reset"], other]]);
  expect(course.over).toBe(true);
});

test("course: an agent that is too old, and one that is signed out, say what to do", async () => {
  for (const [name, notes] of [
    ["tooOld", [["This Claude Code is too old for Keebye.", "How to update"], ["When you have updated it, try again.", "Try again"]]],
    ["signedOutOfAgent", [["Claude Code is signed out on this computer.", "Sign in"], ["When you have signed in, try again.", "Try again"]]],
  ] as const) {
    const course = await play(name);
    await until(course, "Hello");
    course.goesOn();
    await settle();
    expect([chatRow().dataset.state, told()]).toEqual(["needs_you", notes]);
    await back();
    await settle(5000);
    expect([chatRow().dataset.state, course.over]).toEqual(["resting", true]);
  }
});

test("course: when Pro ends, the chat that works can be read, held back and stopped", async () => {
  const course = await play("withoutPro", { agent_send: { keepGoing: true }, agent_options: { access: "read" } });
  await until(course, "What does the form ask for?", "edit");
  course.goesOn();
  await back();
  expect([view(), steps(), $("#kee-held").textContent, $("#kee-stop").hidden]).toEqual(["chat", ["Reading form.html"], "Kee is part of Keebye Pro. You can still read this chat.", false]);
  await say("And the button?");
  expect(calls("agent_send")).toHaveLength(1);
  await click("#chat-more");
  await click(all(".menu-item").find(one => one.textContent!.startsWith("Keep going"))!);
  expect([calls("agent_options").length, chatRow().dataset.state]).toEqual([1, "working"]);
  await click("#kee-stop");
  expect([chatRow().dataset.state, told(), $("#kee-stop").hidden, course.over]).toEqual(["resting", [["You stopped Kee.", ""]], true, true]);
  // The same person, and now it has to be checked again.
  await back();
  expect([$("#kee-held").textContent, !!named("Open Keebye")]).toEqual(["Pro is paused until Keebye has checked your plan. Connect to the internet and open Account. You can still read this chat.", true]);
});

test("course: signed out nothing of a chat is left on the page, and signed in it is there again", async () => {
  const course = await play("signedOut");
  await until(course, "What does the form ask for?");
  course.goesOn();
  await settle();
  expect(steps()).toEqual(["Reading form.html"]);
  course.goesOn();
  await settle(50);
  expect([view(), $("#kee-text").textContent, $("#chat-title").textContent + $("#chat-thread").textContent, $("#runs").hidden]).toEqual(["blocked", "Sign in to use Kee. It is part of Keebye Pro.", "", true]);
  course.goesOn();
  await settle(50);
  await click(".run[data-kind=chat]");
  expect([view(), told(), course.over]).toEqual(["chat", [["Kee stopped because Keebye was signed out.", "Try again"]], true]);
});
