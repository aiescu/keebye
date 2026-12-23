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
const fill = async (selector: string, value: string) => { const field = $<HTMLInputElement>(selector); field.value = value; for (const kind of ["input", "change"]) field.dispatchEvent(new Event(kind, { bubbles: true })); await settle(); };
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
].map(one => ({ ...one, instructions: `# ${one.name}\n\nYou check work that you did not do.\n\n## Never\n\n- Never change a file.\n`, note: "" }) as CrewAnswer);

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

test("the crew stands at the foot of the list, and one that cannot start yet says so", async () => {
  app.add();
  await start();
  expect(crewOn("#shelf").map(one => one.dataset.crew)).toEqual(["lookout", "reader", "planner", "designer", "writer"]);
  expect(crewOn("#shelf").map(one => one.disabled)).toEqual([false, true, true, true, true]);
  expect(figure("reader").dataset.hover).toBe("Second Reader. Checks finished work. Cannot be started yet.");
  expect(figure("reader").querySelector(".figure")!.getAttribute("aria-hidden")).toBe("true");
  expect($("#shelf-line").textContent).toBe("Ask the Lookout what happened");
});

test("a figure shows how its own work stands, and the Lookout how all of it does", async () => {
  app.crew = CREW;
  Object.assign(app.add(), { crew: "planner", name: "Planner" });
  app.add();
  await start();
  const stands = () => crewOn("#shelf").map(one => one.querySelector<HTMLElement>(".figure")!.dataset.state);
  expect(stands()).toEqual(["resting", "resting", "resting", "resting", "resting"]);
  app.phase("t1", { state: "needsYou" });
  await settle(1000);
  expect(stands()).toEqual(["needs_you", "resting", "needs_you", "resting", "resting"]);
});

test("one of the crew stands in front of its pane, as in its row, with its name", async () => {
  Object.assign(app.add({ title: "Weekly report" }), { crew: "planner", name: "Planner" });
  await start();
  app.phase("t1", { state: "needsYou" });
  await settle(1000);
  for (const place of [row("terminal:t1")!, $(".pane .pane-head")]) {
    expect(place.querySelector<HTMLElement>(".figure")!.dataset).toMatchObject({ figure: "planner", state: "needs_you" });
    expect(place.textContent).toContain("Planner");
  }
});

test("with the keyboard at one of the crew, the line in the bar says its name, not that of its program", async () => {
  const answers: Record<string, unknown> = {
    dictation_availability: { available: true, reason: "ready" }, effective_model_status: { status: "ready" }, pipeline_snapshot: { state: "idle" },
    hotkey_status: { requested: "RightCmd", armed: "RightCmd" }, question_pending: false,
  };
  bridge.invoke = (command: string, args: unknown) => command in answers ? answers[command] : app.invoke(command, args);
  vi.spyOn(document, "hasFocus").mockReturnValue(true);
  Object.assign(app.add(), { crew: "reader", name: "Second Reader" });
  app.add({ agent: "codex" });
  await start();
  const says = () => $("#voice-line").getAttribute("aria-label");
  made[0].area.focus();
  await settle();
  expect(says()).toBe("Hold Right Command to talk to Second Reader");
  expect($(".voice-capsule").dataset.hover).toBe("Hold Right ⌘ while you speak. Your words go to Second Reader.");
  made[1].area.focus();
  await settle();
  expect(says()).toBe("Hold Right Command to talk to Codex");
});

test("the header of one of the crew says its name first, then the project, and the program when asked", async () => {
  Object.assign(app.add({ title: "Review of the import" }), { crew: "reader", name: "Second Reader" });
  await start();
  const [name, place] = [$(".pane-names strong"), $(".pane-title")];
  expect([name.textContent, place.textContent]).toEqual(["Second Reader", "keebye"]);
  expect(name.dataset.hover).toBe("Works with Claude Code in keebye");
  expect(place.dataset.hover).toBe("/Users/ada/work/keebye");
  expect(labels()).toEqual(["Second Reader in keebye, Resting"]);
});

test("in a narrow pane the name keeps its room, and the chip says only the time", async () => {
  Object.assign(app.add(), { crew: "reader", name: "Second Reader" });
  await start();
  const chip = () => $(".pane .term-chip"), wide = () => [...chip().querySelectorAll(".chip-more")].map(part => part.textContent);
  app.phase("t1", { state: "waiting", until: new Date(2026, 11, 23, 3, 45).getTime() / 1000 });
  await settle(1000);
  expect(chip().textContent).toMatch(/^Waiting until 3:45\sAM$/);
  expect(wide()).toEqual(["Waiting until "]);
  app.phase("t1", { state: "waiting", until: null });
  await settle(1000);
  expect(chip().textContent).toBe("Waiting for the reset");
  expect(wide()).toEqual([" for the reset"]);
  expect(readFileSync("src/terminals.css", "utf8")).toMatch(/@container \(max-width: 380px\) \{[^@]*\.chip-more \{ display: none; \}/);
});

test("while its program starts, the header already says who comes", async () => {
  app.crew = CREW;
  await start();
  await click(figure("reader", "#empty-crew"));
  let begin = () => {};
  const invoke = bridge.invoke;
  bridge.invoke = (command: string, args: unknown) => command === "terminals_open" ? new Promise(done => { begin = () => done(invoke(command, args)); }) : invoke(command, args);
  await click("#new-submit");
  expect(labels()).toEqual(["Second Reader in keebye, Starting"]);
  expect($(".pane-names").textContent).toBe("Second Readerkeebye");
  expect($(".pane-mark .figure").dataset.figure).toBe("reader");
  begin();
  await settle();
  expect(labels()).toEqual(["Second Reader in keebye, Resting"]);
});

test("the question before it ends and the word after it name the member of the crew", async () => {
  Object.assign(app.add(), { crew: "reader", name: "Second Reader" });
  await start();
  await click($(".pane [aria-label='Close terminal']"));
  expect($(".pane-ask p").textContent).toBe("End Second Reader in keebye?");
  await click(button($(".pane-ask"), "Keep it"));
  app.exit("t1", 1);
  await settle();
  expect($(".pane-ended p").textContent).toBe("Second Reader has ended with code 1.");
});

test("Send to several shows one of the crew by its figure and name, and says when it was skipped", async () => {
  app.add();
  Object.assign(app.add(), { crew: "reader", name: "Second Reader" });
  app.drafting.add("t2");
  await start();
  await click("#send-open");
  const rows = [...document.querySelectorAll<HTMLElement>(".send-row")];
  expect(rows.map(row => row.textContent)).toEqual(["keebye Claude CodeResting", "Second Reader keebyeResting"]);
  expect(rows.map(row => row.querySelector<HTMLElement>(".figure")?.dataset.figure)).toEqual([undefined, "reader"]);
  await type("#send-text", "Run the tests.");
  await click("#send-submit");
  expect($("#send-result").textContent).toBe("On its way to 1 agent. Second Reader in keebye was skipped: its input line is not free.");
});

test("the panels of a terminal say who works there and with which program", async () => {
  Object.assign(app.add(), { crew: "reader", name: "Second Reader", draft: { id: 3, state: "unsent", text: "Read the guide." } });
  app.add();
  await start();
  const [reader, claude] = [...document.querySelectorAll<HTMLElement>(".pane")];
  const plan = (pane: HTMLElement) => pane.querySelector<HTMLElement>('[aria-label^="Autonomous mode"]')!;
  await click(plan(reader));
  expect($(".plan-where").textContent).toBe("Second Reader in keebye, with Claude Code");
  await click(plan(claude));
  expect($(".plan-where").textContent).toBe("Claude Code in keebye");
  await press("Escape");
  await click(reader.querySelector<HTMLElement>(".pane-draft")!);
  expect($(".draft-panel .plan-where").textContent).toBe("Second Reader in keebye, with Claude Code");
});

test("in the empty room, where its job is written below it, a figure's hover text says something new", async () => {
  app.crew = CREW;
  app.agents.claude = false;
  await start();
  const hover = (id: string) => figure(id, "#empty-crew").dataset.hover;
  expect(hover("lookout")).toBe("Answers right here. No agent is started.");
  expect(hover("reader")).toBe("For example: “Check what changed on this branch.”");
  expect(hover("designer")).toBe("Needs Claude Code on this computer.");
  expect(figure("reader", "#empty-crew").getAttribute("aria-label")).toBe("Second Reader. Checks finished work.");
});

test("pressing a figure asks what it should do, and starts nothing yet", async () => {
  app.crew = CREW;
  app.agents.claude = false;
  app.add();
  await start();
  expect($("#shelf-line").textContent).toBe("Who should help you?");
  await click(figure("reader"));
  expect(open()).toBe(true);
  expect($<HTMLInputElement>("#new-form input[name=agent]:checked").value).toBe("reader");
  // What one says now is what it should do.
  expect(document.activeElement).toBe($("#new-prompt"));
  expect(calls("terminals_open")).toEqual([]);
  expect(figure("designer").disabled).toBe(true);
  expect(figure("designer").dataset.hover).toContain("Needs Claude Code on this computer.");
});

test("the Lookout answers at once, each line leads to its pane, and nothing is started for it", async () => {
  app.add({ title: "Search in the notes" });
  app.add({ title: "Empty cart total" });
  app.phase("t2", { state: "needsYou" });
  app.jobs = [app.job()];
  await start();
  const before = app.called.length;
  await click(figure("lookout"));
  const lines = () => [...document.querySelectorAll<HTMLElement>(".report .report-line")];
  expect(lines().map(line => line.textContent)).toEqual(["Empty cart total needs you", "Explain the failing test is still working"]);
  expect(lines().map(line => line.tagName)).toEqual(["BUTTON", "BUTTON"]);
  expect(document.activeElement).toBe(lines()[0]);
  expect(app.called.slice(before).filter(({ command }) => !["terminals_list", "tasks_list", "tasks_activity", "terminals_focus"].includes(command))).toEqual([]);
  await press("Escape");
  expect($(".report")).toBeNull();
  expect(document.activeElement).toBe(figure("lookout"));
  await click(figure("lookout"));
  await click(lines()[0]);
  expect($(".report")).toBeNull();
  expect(document.activeElement).toBe(made[1].area);
});

test("with nothing open that has news, the Lookout says so in one line that leads nowhere", async () => {
  app.add();
  await start();
  await click(figure("lookout"));
  const lines = [...document.querySelectorAll<HTMLElement>(".report .report-line")];
  expect(lines.map(line => [line.tagName, line.textContent])).toEqual([["P", "Nothing needs you right now."]]);
  expect(document.activeElement).toBe($(".report"));
});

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

test("below the prompt it says that one can type or speak, with the key and the way from the settings", async () => {
  app.crew = CREW;
  await start();
  await click(figure("reader", "#empty-crew"));
  expect($("#new-speak").textContent).toBe("Type it, or hold Right ⌘ and speak.");
  expect($("#new-speak kbd").textContent).toBe("Right ⌘");
  // A screen reader hears it with the field.
  expect($("#new-prompt").getAttribute("aria-describedby")).toBe("new-speak");
  Object.assign(app.settings, { hotkey: "RightOption", dictation_mode: "tap" });
  window.dispatchEvent(new Event("focus"));
  await settle();
  expect($("#new-speak").textContent).toBe("Type it, or tap Right ⌥ and speak, then tap again.");
  // With an agent the keyboard is still at "Who", so what one says would go nowhere.
  await choose("agent", "claude");
  expect(shown("new-speak")).toBe(false);
  expect($("#new-prompt").hasAttribute("aria-describedby")).toBe(false);
});

test("a click on one of the crew in the dialog leads on to the prompt, the arrows stay among the names", async () => {
  app.crew = CREW;
  await start();
  await click("#new-open");
  await choose("agent", "reader");
  expect(document.activeElement).toBe($("#new-prompt"));
  // With the arrows the keyboard stands on the name first.
  const planner = $<HTMLInputElement>('#new-form input[value="planner"]');
  planner.focus();
  planner.click();
  await settle();
  expect(document.activeElement).toBe(planner);
  // An agent may start without a word.
  await choose("agent", "claude");
  expect(document.activeElement).toBe(planner);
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

test("with nine terminals open there is still room for a task in the background, and for nobody else", async () => {
  app.crew = CREW;
  for (let i = 0; i < 9; i++) app.add();
  await start();
  expect(figure("reader").disabled).toBe(true);
  expect($<HTMLButtonElement>("#new-open").disabled).toBe(false);
  await click("#new-open");
  expect($<HTMLInputElement>("#new-form input[name=how]:checked").value).toBe("background");
  expect(shown("new-blocked")).toBe(false);
  await choose("how", "terminal");
  expect($("#new-blocked").textContent).toContain("9 terminals are open");
  expect($<HTMLButtonElement>("#new-submit").disabled).toBe(true);
});

test("an empty Factory asks who should help, and offers a terminal and a task below", async () => {
  app.crew = CREW;
  await start();
  expect($("#empty-title").textContent).toBe("Who should help you?");
  expect($("#runs").hidden).toBe(true);
  expect(crewOn("#empty-crew").map(one => one.textContent)).toEqual(CREW.map(one => one.name + one.line));
  await click(figure("planner", "#empty-crew"));
  expect(open()).toBe(true);
  await click(button($("#new-dialog"), "Cancel"));
  expect(calls("terminals_open")).toEqual([]);
  await click("#empty-task");
  expect($("#term-empty").hidden).toBe(true);
  expect(document.activeElement).toBe($("#task-input"));
  expect(calls("tasks_start")).toEqual([]);
});

test("while runs wait in the list and no pane is open, the crew stands large and only once", async () => {
  app.crew = CREW;
  app.jobs = [app.job()];
  await start();
  expect($("#runs").hidden).toBe(false);
  expect($("#shelf").hidden).toBe(true);
  expect($("#term-empty").hidden).toBe(false);
  await click(figure("lookout", "#empty-crew"));
  expect($(".report").textContent).toContain("Explain the failing test is still working");
  await press("Escape");
  await click(row("task:j1")!);
  expect($("#shelf").hidden).toBe(false);
  expect($("#term-empty").hidden).toBe(true);
});

test("a free account sees the crew and why it cannot start here, and what stays free", async () => {
  app.crew = CREW;
  app.auth = { authenticated: true, session_revision: 1, capabilities: { aiFactory: false } };
  app.agents.blocked = "Terminals need Keebye Pro.";
  await start();
  expect($("#empty-title").textContent).toBe("The Factory is part of Pro");
  expect($("#empty-text").textContent).toContain("Drafts for ChatGPT and Claude stay free.");
  expect(crewOn("#empty-crew").map(one => one.disabled)).toEqual([true, true, true, true, true]);
  expect(shown("empty-choose")).toBe(false);
  expect(button($("#term-empty"), "See plans")).toBeDefined();
});

test("one reads how a member works, and gives it a name and notes before it starts", async () => {
  app.crew = CREW;
  await start();
  await click("#new-open");
  expect(shown("new-about")).toBe(false);
  await choose("agent", "reader");
  expect(shown("new-about")).toBe(true);
  expect([...$("#new-method").children].map(part => [part.tagName, part.textContent])).toEqual([
    ["H3", "Second Reader"], ["P", "You check work that you did not do."], ["H3", "Never"], ["P", "- Never change a file."]]);
  await type("#new-prompt", "Read the login");
  await type("#new-own-note", "Answer in Romanian.");
  await fill("#new-own-name", "Ada");
  expect(calls("crew_save")).toEqual([{ id: "reader", name: "Ada", note: "Answer in Romanian." }]);
  expect($("#new-submit").textContent).toBe("Start Ada");
  expect(figure("reader", "#empty-crew").textContent).toContain("Ada");
  // What is typed last counts too, although the field was never left.
  await type("#new-own-note", "Answer in English.");
  await press("Enter", { metaKey: true });
  expect(app.called.map(({ command }) => command).filter(name => name === "crew_save" || name === "terminals_open")).toEqual(["crew_save", "crew_save", "terminals_open"]);
  expect(calls("crew_save")[1]).toEqual({ id: "reader", name: "Ada", note: "Answer in English." });
});

test("nobody starts without the notes that could not be saved", async () => {
  app.crew = CREW;
  app.refuse.crew_save = "The notes are too long.";
  await start();
  await click("#new-open");
  await choose("agent", "writer");
  await fill("#new-own-note", "Short sentences.");
  await click("#new-submit");
  expect($("#new-error").textContent).toBe("The notes are too long.");
  expect(calls("terminals_open")).toEqual([]);
  expect($<HTMLTextAreaElement>("#new-own-note").value).toBe("Short sentences.");
});

// --- The other agent goes on --------------------------------------------------

const atLimit = async (more: object) => {
  Object.assign(app.add({ project: "/Users/ada/work/website", projectName: "website", prompt: "Check the import." }), more);
  await start();
  app.phase("t1", { state: "waiting", until: null });
  await settle();
  await click($(".pane .term-chip"));
};

test("the other agent takes the work over in the same role, and only reads as before", async () => {
  app.crew = CREW;
  await atLimit({ crew: "reader", name: "Second Reader", access: "read" });
  await click(button($(".plan-panel"), "Continue with Codex"));
  expect($<HTMLInputElement>("#new-form input[name=agent]:checked").value).toBe("reader");
  expect($<HTMLSelectElement>("#new-doer").value).toBe("codex");
  expect($("#new-reads").textContent).toContain("Only reads.");
  expect($<HTMLSelectElement>("#new-project").value).toBe("p2");
  expect($<HTMLTextAreaElement>("#new-prompt").value).toMatch(/^Check the import\.\n\nAnother agent worked on this/);
  expect($("#new-submit").textContent).toBe("Start Second Reader");
  await click("#new-submit");
  expect(calls("terminals_open").map(({ request }) => request)).toMatchObject([{ agent: "codex", crew: "reader", access: "read", project: "p2" }]);
});

test("the limits go along to the other agent, and can be changed before it starts", async () => {
  app.crew = CREW;
  const limits = { hours: 4, rounds: 6, check: "npm test", tellAgent: true };
  await atLimit({ limits });
  await click(button($(".plan-panel"), "Continue with Codex"));
  const field = (name: string) => $<HTMLInputElement>("#new-plan .limit-" + name);
  expect(until("#new-plan").checked).toBe(true);
  expect(["hours", "rounds", "check"].map(name => field(name).value)).toEqual(["4", "6", "npm test"]);
  await fill("#new-plan .limit-hours", "2");
  await click("#new-submit");
  expect(calls("runs_limits")).toEqual([{ id: "t2", limits: { ...limits, hours: 2 } }]);
  // The next one starts without them.
  await click("#new-open");
  expect(until("#new-plan").checked).toBe(false);
});

test("another like one of the crew is one of the crew, also in a project that is not in the list", async () => {
  app.crew = CREW;
  Object.assign(app.add({ project: "/Users/ada/gone", projectName: "gone" }), { crew: "reader", name: "Second Reader", access: "read" });
  await start();
  await click($(".pane [aria-label='More']"));
  await click(button($(".pane-menu"), "Open another like this"));
  expect($<HTMLInputElement>("#new-form input[name=agent]:checked").value).toBe("reader");
  expect($<HTMLSelectElement>("#new-project").value).toBe("");
});

test("nobody is offered an agent that the member of the crew cannot work with", async () => {
  app.crew = CREW;
  await atLimit({ crew: "designer", name: "Designer" });
  expect($(".plan-panel").textContent).toContain("Continue now");
  expect(button($(".plan-panel"), "Continue with Codex")).toBeUndefined();
});

// --- How long it may go on --------------------------------------------------

const until = (within: string) => $<HTMLInputElement>(within + " .plan-until input[role=switch]");

test("without the app's word for it, no one is offered a limit of their own", async () => {
  await start();
  await click("#new-open");
  expect($("#new-plan .plan-until").hidden).toBe(true);
});

test("a run may go on until a time, a number of prompts or a check that passes", async () => {
  app.crew = CREW;
  await start();
  await click("#new-open");
  await type("#new-prompt", "Fix the tests");
  expect($("#new-plan .plan-limits").hidden).toBe(true);
  until("#new-plan").click();
  await settle();
  expect($("#new-plan .plan-limits").hidden).toBe(false);
  expect($("#new-plan .plan-limits").textContent).toContain("Keebye runs this in the project folder, outside the agent's own safety rules.");
  await fill("#new-plan .limit-hours", "200");
  await fill("#new-plan .limit-check", " npm test ");
  await click("#new-submit");
  expect(calls("runs_limits")).toEqual([{ id: "t1", limits: { hours: 72, rounds: null, check: "npm test", tellAgent: false } }]);
  expect($(".pane [aria-label^='Autonomous mode']").getAttribute("aria-label")).toBe("Autonomous mode, on");
});

test("a check that cannot run is said, and the terminal is open all the same", async () => {
  app.crew = CREW;
  app.refuse.runs_limits = "Keebye cannot run this check. Write one command, like npm test.";
  await start();
  await click("#new-open");
  until("#new-plan").click();
  await fill("#new-plan .limit-check", "a && b");
  await click("#new-submit");
  expect(open()).toBe(false);
  expect(labels()).toEqual(["Claude Code in keebye, Resting"]);
  expect($("#term-notice-text").textContent).toBe("Keebye cannot run this check. Write one command, like npm test.");
});

test("the limits of an open terminal change in its panel, and stay when only the plan changes", async () => {
  app.crew = CREW;
  Object.assign(app.add(), { limits: { hours: null, rounds: 5, check: null, tellAgent: true } });
  await start();
  await click($(".pane [aria-label^='Autonomous mode']"));
  expect(until(".plan-panel").checked).toBe(true);
  expect($<HTMLInputElement>(".plan-panel .limit-rounds").value).toBe("5");
  const [going] = document.querySelectorAll<HTMLInputElement>(".plan-panel input[role=switch]");
  going.click();
  await settle();
  going.click();
  await settle();
  // Without anything else switched on, the app would forget the limits with the plan.
  expect((app.get("t1") as any).limits).toEqual({ hours: null, rounds: 5, check: null, tellAgent: true });
  until(".plan-panel").click();
  await settle();
  expect((app.get("t1") as any).limits).toBeNull();
});
