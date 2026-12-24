// @vitest-environment jsdom
// The movement between the dashboard and the terminals, seen from both pages.
// What the windows do meanwhile is tested in src-tauri/src/windows/steps.rs.
import { readFileSync } from "node:fs";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

const app = vi.hoisted(() => ({
  called: [] as string[],
  answers: {} as Record<string, unknown>,
  listeners: new Map<string, (event: { payload: unknown }) => void>(),
  burst: { ended: 0, playing: 0, started: 0, breaks: false, done: () => {} },
}));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: async (command: string) => {
    app.called.push(command);
    const answer = app.answers[command];
    if (answer instanceof Error) throw answer;
    return typeof answer === "function" ? answer() : answer;
  },
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: async (name: string, fn: never) => { app.listeners.set(name, fn); return () => {}; } }));
vi.mock("../src/supernova", () => ({
  supernova: (host: Element) => {
    expect(host).toBe(shell());
    app.called.push("supernova");
    app.burst.playing++;
    if (app.burst.breaks) throw new Error("no graphics");
    return { done: new Promise<void>(done => { app.burst.done = done; }), start: () => { app.burst.started++; }, end: () => { app.burst.ended++; app.burst.done(); } };
  },
}));

interface Moved { node: Element; frames: Keyframe[]; options: KeyframeAnimationOptions; cancelled: boolean }
let moved: Moved[];
let motion: boolean;
const FROM = { left: 140, top: 30, width: 1000, height: 740 };
const shell = () => document.querySelector<HTMLElement>(".dashboard-shell")!;
const clips = () => moved.filter(each => each.node === shell()).map(each => each.frames.map(frame => frame.clipPath));
const settle = async (ms = 0) => { await vi.advanceTimersByTimeAsync(ms); await vi.advanceTimersByTimeAsync(0); };
const tell = (name: string, payload: unknown) => app.listeners.get(name)!({ payload });
const plain = () => document.body.hasAttribute("data-away");
/** The page of the terminals draws nothing yet. */
const unseen = () => document.body.hasAttribute("data-unseen");
/** Nothing of a movement is left on the page. */
const still = () => {
  expect(shell().style.clipPath).toBe("");
  expect(document.querySelector(".stage-cover")).toBeNull();
  expect(document.body.hasAttribute("data-stage")).toBe(false);
  expect(unseen()).toBe(false);
};
const load = async () => { vi.resetModules(); return import("../src/stage"); };

beforeEach(() => {
  vi.useFakeTimers();
  [window.innerWidth, window.innerHeight] = [1280, 800];
  document.body.innerHTML = '<div class="dashboard-shell"><main>Terminals</main></div>';
  document.body.removeAttribute("data-away");
  document.body.removeAttribute("data-stage");
  // As in terminals.html.
  document.body.dataset.unseen = "";
  app.called.length = 0;
  app.answers = { terminals_entrance: { from: FROM, nova: false }, terminals_leave: { to: FROM }, dashboard_ready: false };
  app.listeners.clear();
  Object.assign(app.burst, { ended: 0, playing: 0, started: 0, breaks: false });
  moved = [];
  motion = true;
  vi.stubGlobal("matchMedia", (query: string) => ({ matches: motion && query.includes("no-preference"), addEventListener() {} }));
  Element.prototype.animate = function (frames: Keyframe[], options: KeyframeAnimationOptions) {
    const one: Moved = { node: this, frames, options, cancelled: false };
    moved.push(one);
    const finished = new Promise((done, fail) => {
      setTimeout(() => one.cancelled ? fail(new Error("cancelled")) : done(undefined), Number(options.duration) + Number(options.delay ?? 0));
    });
    finished.catch(() => {});
    return { finished, cancel: () => { one.cancelled = true; } } as never;
  } as never;
});
afterEach(() => { vi.unstubAllGlobals(); vi.useRealTimers(); });

test("the terminals open from the place of the dashboard", async () => {
  const { enter } = await load();
  // The first state is there before the window is.
  app.answers.terminals_show = () => {
    expect(shell().style.clipPath).toBe("inset(30px 140px 30px 140px round 16px)");
    expect(document.querySelector(".stage-cover")).not.toBeNull();
    expect(moved).toHaveLength(0);
  };
  const entered = enter();
  await settle(100);
  expect(app.called).toEqual(["terminals_entrance", "terminals_show"]);
  expect(clips()).toEqual([["inset(30px 140px 30px 140px round 16px)", "inset(0px 0px 0px 0px round 16px)"]]);
  expect(moved[0].options.duration).toBe(420);
  await settle(1000);
  await entered;
  expect(app.called).toEqual(["terminals_entrance", "terminals_show", "terminals_settled"]);
  still();
  expect(app.burst.playing).toBe(0);
});

test("the page draws nothing until its window is on the screen, and only then it opens and the star begins", async () => {
  app.answers.terminals_entrance = { from: FROM, nova: true };
  const frames: FrameRequestCallback[] = [];
  vi.stubGlobal("requestAnimationFrame", (fn: FrameRequestCallback) => frames.push(fn));
  const draw = async () => { for (const frame of frames.splice(0)) frame(0); await settle(); };
  let shown = () => {};
  app.answers.terminals_show = () => new Promise<void>(done => { shown = done; });
  const { enter } = await load();
  void enter();
  // A window that takes long to come. The star is made before, because that takes a moment.
  await settle(900);
  expect(app.called).toEqual(["terminals_entrance", "supernova", "terminals_show"]);
  expect(unseen()).toBe(true);
  shown();
  await settle(10);
  // WebKit shows the last picture of the hidden page until it draws again.
  expect(unseen()).toBe(true);
  await draw();
  // The first picture is the place of the dashboard. Nothing moves before it is on the screen.
  expect(unseen()).toBe(false);
  expect(shell().style.clipPath).toBe("inset(30px 140px 30px 140px round 16px)");
  expect(moved).toHaveLength(0);
  expect(app.burst.started).toBe(0);
  await draw();
  expect(app.burst.started).toBe(1);
  const time = (node: string) => moved.filter(each => each.node.matches(node)).map(({ options }) => [options.delay, Number(options.delay) + Number(options.duration)])[0];
  expect(time(".dashboard-shell")).toEqual([60, 480]);
  // All of the content is there when the star has burst.
  expect(time(".stage-cover")).toEqual([220, 420]);
  await settle(700);
  // The window does not wait for the end of the star.
  expect(app.called.at(-1)).toBe("terminals_settled");
  expect(app.burst.ended).toBe(0);
  still();
});

test("the window comes only when the styles are there, but does not wait long for them", async () => {
  app.answers.terminals_entrance = { from: FROM, nova: true };
  let there = () => {};
  const { enter } = await load();
  void enter(new Promise<void>(done => { there = done; }));
  await settle(200);
  expect(app.called).toEqual(["terminals_entrance"]);
  there();
  await settle(1000);
  expect(app.called).toEqual(["terminals_entrance", "supernova", "terminals_show", "terminals_settled"]);
  still();
  app.called.length = 0;
  void enter(new Promise(() => {}));
  await settle(2000);
  expect(app.called.at(-1)).toBe("terminals_settled");
  still();
});

test("whatever fails or never answers, the page can be seen in the end", async () => {
  // The app cannot show the window. Its timer does.
  app.answers.terminals_show = new Error("no window");
  const { enter } = await load();
  void enter();
  await settle(1500);
  expect(app.called.at(-1)).toBe("terminals_settled");
  still();
  // Nobody sees the window, so it draws no frames.
  document.body.dataset.unseen = "";
  app.answers.terminals_show = undefined;
  vi.stubGlobal("requestAnimationFrame", () => 0);
  void enter();
  await settle(2000);
  still();
});

test("the first picture is empty before any script runs, and without one it does not stay so", () => {
  expect(readFileSync("terminals.html", "utf8")).toContain("<body data-unseen>");
  const css = readFileSync("src/stage.css", "utf8");
  // Not hidden: the terminals need their size and the keyboard.
  expect(css).toContain("body[data-unseen] .dashboard-shell { opacity: 0; animation: seen 0s 3s forwards; }");
  expect(css).toContain("@keyframes seen { to { opacity: 1; } }");
});

test("what cannot be seen cannot be pressed", async () => {
  const { enter, leave } = await load();
  const ground = () => document.querySelector<HTMLElement>(".stage-cover")!;
  const pressed = () => getComputedStyle(ground()).pointerEvents !== "none";
  void enter();
  await settle(150);
  expect(pressed()).toBe(true);
  // The terminal keeps the keyboard.
  const press = new MouseEvent("mousedown", { bubbles: true, cancelable: true });
  ground().dispatchEvent(press);
  expect(press.defaultPrevented).toBe(true);
  // The content fades in now, the arrow back too.
  await settle(150);
  expect(pressed()).toBe(false);
  await settle(1000);
  still();
  void leave();
  await settle(10);
  expect(pressed()).toBe(true);
  expect(readFileSync("src/stage.css", "utf8")).not.toMatch(/\.stage-cover \{[^}]*pointer-events/);
});

test("the ground keeps its line around it in forced colors, which have no gradients", () => {
  expect(readFileSync("src/stage.css", "utf8")).toContain("@media (forced-colors: active) { .stage-cover { background: CanvasText; } }");
});

test("a star that is over leaves nothing behind, and covers the line around the window until then", async () => {
  app.answers.terminals_entrance = { from: FROM, nova: true };
  const { enter, leave } = await load();
  void enter();
  await settle(1500);
  app.burst.done();
  await settle(10);
  void leave();
  await settle(100);
  expect(app.called.at(-1)).toBe("terminals_leave");
  // Its canvas is out of the page's hands, so there is nothing to end.
  expect(app.burst.ended).toBe(0);
  const css = readFileSync("src/supernova.css", "utf8");
  expect(css).toContain(".dashboard-shell:has(> .supernova) { overflow: visible; }");
  expect(css).toMatch(/\.supernova \{ position: absolute; inset: -1px;/);
});

test("without its star the page opens all the same", async () => {
  app.answers.terminals_entrance = { from: FROM, nova: true };
  app.burst.breaks = true;
  const { enter } = await load();
  void enter();
  await settle(1000);
  expect(app.called.at(-1)).toBe("terminals_settled");
  still();
});

test("a window that was opened in another way is simply there", async () => {
  app.answers.terminals_entrance = null;
  const { enter } = await load();
  await enter();
  expect(app.called).toEqual(["terminals_entrance"]);
  still();
  app.answers.terminals_entrance = new Error("no window");
  await enter();
  still();
});

test("with reduced motion the windows only change places", async () => {
  motion = false;
  app.answers.terminals_entrance = { from: FROM, nova: true };
  app.answers.terminals_show = () => still();
  const { enter, leave } = await load();
  void enter();
  await settle(300);
  expect(app.called).toEqual(["terminals_entrance", "terminals_show", "terminals_settled"]);
  void leave();
  await settle(300);
  expect(app.called.slice(3)).toEqual(["terminals_leave", "terminals_left"]);
  expect(moved).toHaveLength(0);
  expect(app.burst.playing).toBe(0);
  still();
});

test("the arrow closes the page down to the dashboard, and only then the windows change", async () => {
  const { leave } = await load();
  const left = leave();
  await settle(50);
  expect(clips()).toEqual([["inset(0px 0px 0px 0px round 16px)", "inset(30px 140px 30px 140px round 16px)"]]);
  expect(app.called).toEqual(["terminals_leave"]);
  await settle(500);
  expect(app.called).toEqual(["terminals_leave", "terminals_left"]);
  // It stays closed behind the dashboard until its window goes.
  expect(shell().style.clipPath).toBe("inset(30px 140px 30px 140px round 16px)");
  await settle(5000);
  await left;
  // The window did not go. Its page must not stay empty.
  still();
});

test("a second press while it closes does nothing", async () => {
  const { leave } = await load();
  void leave();
  app.answers.terminals_leave = null;
  void leave();
  await settle(600);
  expect(app.called.filter(command => command === "terminals_left")).toHaveLength(1);
  expect(clips()).toHaveLength(1);
});

test("back during the entrance turns around from where it is", async () => {
  app.answers.terminals_entrance = { from: FROM, nova: true };
  const { enter, leave } = await load();
  void enter();
  await settle(200);
  const read = window.getComputedStyle.bind(window);
  vi.stubGlobal("getComputedStyle", (node: Element) => node === shell() ? { clipPath: "inset(10px 50px 10px 50px round 16px)", opacity: "1" } : read(node));
  void leave();
  await settle(600);
  expect(app.burst.ended).toBe(1);
  expect(clips().at(-1)).toEqual(["inset(10px 50px 10px 50px round 16px)", "inset(30px 140px 30px 140px round 16px)"]);
  // The entrance that was interrupted says nothing more.
  expect(app.called).toEqual(["terminals_entrance", "supernova", "terminals_show", "terminals_leave", "terminals_left"]);
});

test("a refused way back leaves the entrance alone", async () => {
  app.answers.terminals_leave = null;
  const { enter, leave } = await load();
  void enter();
  await settle(100);
  await leave();
  await settle(1000);
  expect(app.called.at(-1)).toBe("terminals_settled");
  still();
});

test("a way back that fails says so and keeps the page", async () => {
  app.answers.terminals_leave = new Error("no window");
  document.body.removeAttribute("data-unseen");
  const { leave } = await load();
  await expect(leave()).rejects.toThrow("no window");
  still();
});

test("the question whether to quit ends every movement at once", async () => {
  app.answers.terminals_entrance = { from: FROM, nova: true };
  const { enter, leave, stay } = await load();
  void enter();
  await settle(100);
  stay();
  still();
  expect(app.burst.ended).toBe(1);
  await settle(1000);
  expect(app.called).toEqual(["terminals_entrance", "supernova", "terminals_show"]);
  void leave();
  await settle(100);
  stay();
  still();
  await settle(5000);
  expect(app.called).toEqual(["terminals_entrance", "supernova", "terminals_show", "terminals_leave"]);
  // Asked before the answer to the arrow has arrived.
  void leave();
  stay();
  await settle(1000);
  expect(app.called.at(-1)).toBe("terminals_leave");
  still();
});

test("the dashboard goes to its plain ground and opens the terminals", async () => {
  const { giveWay } = await load();
  const opened = giveWay();
  expect(plain()).toBe(true);
  await opened;
  expect(app.called).toEqual(["open_terminals"]);
  expect(plain()).toBe(true);
});

test("the dashboard can say what is in front in the Factory, before its window is built", async () => {
  const { giveWay, FRONT } = await load(), kept: string[][] = [];
  vi.stubGlobal("localStorage", { setItem: (key: string, value: string) => { kept.push([key, value, ...app.called]); } });
  // Without a word it comes up as it was left.
  await giveWay();
  expect(kept).toEqual([]);
  app.called.length = 0;
  await giveWay("kee");
  expect(kept).toEqual([[FRONT, "kee"]]);
  // Where nothing can be kept it opens all the same.
  vi.stubGlobal("localStorage", { setItem: () => { throw new Error("full"); } });
  await giveWay("kee");
  expect(app.called).toEqual(["open_terminals", "open_terminals"]);
});

test("a dashboard whose terminals do not open has its content back", async () => {
  app.answers.open_terminals = new Error("no window");
  const { giveWay } = await load();
  await expect(giveWay()).rejects.toThrow("no window");
  expect(plain()).toBe(false);
  // The app was silent: nobody keeps looking at an empty window.
  app.answers.open_terminals = undefined;
  await giveWay();
  await settle(10_000);
  expect(plain()).toBe(false);
});

test("the dashboard says when it has drawn itself, and brings its content in", async () => {
  const { wireDashboardStage } = await load();
  wireDashboardStage();
  await settle(300);
  expect(app.called).toEqual(["dashboard_ready"]);
  expect(plain()).toBe(false);
  tell("dashboard-content", false);
  expect(plain()).toBe(true);
  tell("dashboard-content", true);
  expect(plain()).toBe(true);
  await settle(300);
  expect(app.called).toEqual(["dashboard_ready", "dashboard_ready"]);
  expect(plain()).toBe(false);
  expect(moved.map(each => each.frames)).toEqual([[{ opacity: 0 }, { opacity: 1 }]]);
});

test("a dashboard made for the way back starts plain", async () => {
  app.answers.dashboard_ready = true;
  const { wireDashboardStage } = await load();
  wireDashboardStage();
  await settle(20);
  expect(plain()).toBe(true);
  tell("dashboard-content", true);
  await settle(300);
  expect(plain()).toBe(false);
});

test("a dashboard shown before its first answer keeps its content", async () => {
  let answer = (_: boolean) => {};
  app.answers.dashboard_ready = () => new Promise<boolean>(done => { answer = done; });
  const { wireDashboardStage } = await load();
  wireDashboardStage();
  await settle();
  tell("dashboard-content", true);
  answer(true);
  await settle(300);
  expect(plain()).toBe(false);
});

test("with reduced motion the dashboard never hides its content", async () => {
  motion = false;
  app.answers.dashboard_ready = true;
  const { giveWay, wireDashboardStage } = await load();
  wireDashboardStage();
  await settle(20);
  expect(plain()).toBe(false);
  await giveWay();
  tell("dashboard-content", false);
  expect(plain()).toBe(false);
  tell("dashboard-content", true);
  await settle(300);
  expect(app.called.at(-1)).toBe("dashboard_ready");
  expect(moved).toHaveLength(0);
});
