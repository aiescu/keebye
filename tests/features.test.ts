// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { Settings } from "../src/settings-types";

const ipc = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: ipc.invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: ipc.listen }));

const el = (id: string) => document.getElementById(id) as HTMLElement;
const tabs = () => [...document.querySelectorAll<HTMLElement>("#features [aria-selected]")];
const chosen = () => tabs().filter(tab => tab.getAttribute("aria-selected") === "true").map(tab => tab.id);
const shown = () => [...document.querySelectorAll<HTMLElement>(".feature:not([hidden])")].map(panel => panel.id);
const press = (key: string) => {
  const event = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true });
  document.activeElement!.dispatchEvent(event);
  return event.defaultPrevented;
};
const settle = async () => { for (let i = 0; i < 20; i++) await Promise.resolve(); };
const saved = { hotkey: "RightCmd", factory_modifier: "RightOption", factory_destination: "claude", factory_target: true, dictation_mode: "hold" } as unknown as Settings;
const free = { authenticated: true, plan_label: "Free", entitlement: { status: "free" } };
const pro = { authenticated: true, plan_label: "Pro", entitlement: { status: "pro" } };

let features: typeof import("../src/features");
let report: ReturnType<typeof vi.fn>;
let store: Map<string, string>;
let hidden: boolean;
/** Tells the page how much of the panel is in view, as the browser would. */
let seen: (part: number) => void;

const motion = (allowed: boolean) => vi.stubGlobal("matchMedia", (query: string) => ({ matches: query.includes("no-preference") === allowed, addEventListener: () => {} }));

beforeEach(async () => {
  vi.resetModules(); vi.resetAllMocks(); vi.useFakeTimers();
  store = new Map();
  vi.stubGlobal("localStorage", {
    getItem: (key: string) => store.get(key) ?? null,
    setItem: (key: string, value: string) => { store.set(key, String(value)); },
    removeItem: (key: string) => { store.delete(key); },
  });
  vi.stubGlobal("IntersectionObserver", class {
    constructor(call: (entries: { isIntersecting: boolean; intersectionRatio: number }[]) => void) { seen = part => call([{ isIntersecting: part > 0, intersectionRatio: part }]); }
    observe() {} disconnect() {}
  });
  motion(true);
  hidden = false;
  vi.spyOn(document, "hidden", "get").mockImplementation(() => hidden);
  document.documentElement.innerHTML = readFileSync("settings.html", "utf8");
  ipc.listen.mockResolvedValue(() => {});
  ipc.invoke.mockResolvedValue(undefined);
  report = vi.fn();
  features = await import("../src/features");
});
afterEach(() => { vi.useRealTimers(); vi.unstubAllGlobals(); vi.restoreAllMocks(); });

// --- The list ------------------------------------------------------------------

test("each line of the list has one sentence and one button that says where it leads", () => {
  features.wireFeatures(report);
  expect(tabs().map(tab => tab.querySelector(".feature-name")!.textContent)).toEqual(["Ask Kee", "Run several agents", "Draft by voice", "Teach it a name", "Insert a saved text"]);
  for (const tab of tabs()) {
    const panel = el(tab.getAttribute("aria-controls")!);
    expect(panel.getAttribute("aria-labelledby")).toBe(tab.id);
    expect(panel.querySelectorAll("p:not(.feature-stage *)"), tab.id).toHaveLength(1);
    expect(panel.querySelectorAll("button"), tab.id).toHaveLength(1);
    for (const control of [tab, panel.querySelector("button")!]) expect(control.dataset.hover, tab.id).toBeTruthy();
  }
});

test("a screen reader finds a list of tabs, and what is written for pages does not", () => {
  // The first word a reader knows counts. `[role="tab"]` stands for the pages in the sidebar.
  const roles = [...document.querySelectorAll("#features [role]")].map(node => node.getAttribute("role")!.split(" ")[0]);
  expect(roles).toEqual(["tablist", "tab", "tab", "tab", "tab", "tab", "tabpanel", "tabpanel", "tabpanel", "tabpanel", "tabpanel"]);
  expect(document.querySelector('#features :is([role="tablist"], [role="tab"], [role="tabpanel"])')).toBeNull();
});

test("a screen reader hears the sentence of a line with its name, because it cannot see the stage", () => {
  for (const tab of tabs()) {
    const sentence = el(tab.getAttribute("aria-describedby")!);
    expect(sentence.parentElement, tab.id).toBe(el(tab.getAttribute("aria-controls")!));
    expect(sentence.textContent, tab.id).toMatch(/\.$/);
  }
});

test("a click or an arrow chooses one line, and only its scene is there", () => {
  features.wireFeatures(report);
  expect(chosen()).toEqual(["feature-kee"]);
  el("feature-name").click();
  expect(chosen()).toEqual(["feature-name"]);
  expect(shown()).toEqual(["feature-name-panel"]);
  el("feature-name").focus();
  expect(press("ArrowDown")).toBe(true);
  expect(document.activeElement!.id).toBe("feature-text");
  press("ArrowDown");
  expect(chosen()).toEqual(["feature-kee"]);
  press("ArrowLeft");
  expect(chosen()).toEqual(["feature-text"]);
  press("Home");
  press("ArrowRight");
  expect(chosen()).toEqual(["feature-agents"]);
  press("End");
  expect(shown()).toEqual(["feature-text-panel"]);
  expect(tabs().filter(tab => tab.tabIndex === 0).map(tab => tab.id)).toEqual(["feature-text"]);
  expect(press("a")).toBe(false);
});

test("a line that is left out is passed over, and never stays chosen", () => {
  features.wireFeatures(report);
  features.offerName(false);
  expect(el("feature-name").hidden).toBe(true);
  el("feature-draft").click();
  el("feature-draft").focus();
  press("ArrowDown");
  expect(chosen()).toEqual(["feature-text"]);
  press("ArrowUp");
  expect(chosen()).toEqual(["feature-draft"]);
  features.offerName(true);
  el("feature-name").click();
  vi.advanceTimersByTime(LONGEST);
  features.offerName(false);
  expect([chosen(), shown()]).toEqual([["feature-kee"], ["feature-kee-panel"]]);
  // Nobody chose that one, so it does not begin to move.
  expect(vi.getTimerCount()).toBe(0);
});

test("the Factory opens from here as from the sidebar, and a failure is said", async () => {
  features.wireFeatures(report);
  for (const id of ["feature-kee-panel", "feature-agents-panel"]) el(id).querySelector("button")!.click();
  await settle();
  expect(ipc.invoke.mock.calls.filter(([command]) => command === "open_terminals")).toHaveLength(2);
  ipc.invoke.mockRejectedValue("no window");
  el("feature-kee-panel").querySelector("button")!.click();
  await settle();
  expect(report).toHaveBeenCalledWith("Could not open the Factory. Try again.");
});

test("a button that opens the Factory leads to what it names, whatever was in front there last", async () => {
  features.wireFeatures(report);
  const buttons = [...document.querySelectorAll<HTMLElement>("#features [data-open-factory]")];
  expect(buttons.map(button => button.textContent)).toEqual(["Open Kee", "Open the terminals"]);
  for (const [i, front, last] of [[0, "kee", "panes"], [1, "panes", "c-1"]] as const) {
    localStorage.setItem("keebye.factory.front", last);
    buttons[i].click();
    await settle();
    expect(localStorage.getItem("keebye.factory.front")).toBe(front);
  }
});

test("the buttons for names and texts lead to the field where one begins", () => {
  for (const [id, field] of [["feature-name-panel", "dict-from"], ["feature-text-panel", "snippet-trigger"]]) {
    const button = el(id).querySelector("button")!;
    expect(button.dataset.navigate).toBe("dictionary");
    expect(button.dataset.focus).toBe(field);
    expect(el(field).closest("#panel-dictionary")).not.toBeNull();
  }
});

test("the sentence about names says that the dictionary wants two things and only swaps them", () => {
  // It compares words. A name that is misheard in another way the next time stays wrong.
  expect(el("dict-from").getAttribute("aria-label")).toBe("Word as heard");
  expect(el("dict-to").getAttribute("aria-label")).toBe("Word as written");
  const said = el("feature-name-panel").querySelector("p")!.textContent!;
  expect(said).toMatch(/heard.*spelled.*swaps one for the other/);
  expect(said + el("feature-name").dataset.hover).not.toMatch(/once|right|for good/i);
});

// --- Free and Pro --------------------------------------------------------------

test("what needs Pro says so to people who do not have it, and to nobody else", () => {
  const marked = () => tabs().filter(tab => tab.querySelector(".feature-pro:not([hidden])")).map(tab => tab.id);
  expect(marked()).toEqual([]);
  features.renderFeaturePlan(free);
  expect(marked()).toEqual(["feature-kee", "feature-agents"]);
  features.renderFeaturePlan(pro);
  expect(marked()).toEqual([]);
  // A Pro that has to be checked again is still theirs.
  features.renderFeaturePlan({ ...pro, plan_label: "Pro, check needed", premium_verification_required: true });
  expect(marked()).toEqual([]);
  features.renderFeaturePlan({ authenticated: false });
  expect(marked()).toEqual(["feature-kee", "feature-agents"]);
});

// --- Hide and back again --------------------------------------------------------

test("Hide puts the panel away for good, and Settings brings it back", () => {
  features.wireFeatures(report);
  const wanted = el("features-shown") as HTMLInputElement;
  expect([el("features").hidden, wanted.checked]).toEqual([false, true]);
  el("features-hide").focus();
  el("features-hide").click();
  expect([el("features").hidden, wanted.checked]).toEqual([true, false]);
  expect(document.activeElement).toBe(el("tab-home"));
  expect([...store.values()]).toHaveLength(1);
  wanted.click();
  expect(el("features").hidden).toBe(false);
  expect([...store.values()]).toHaveLength(0);
});

test("a panel that was put away stays away the next time", () => {
  store.set("keebye.features", "hidden");
  features.wireFeatures(report);
  expect(el("features").hidden).toBe(true);
  expect((el("features-shown") as HTMLInputElement).checked).toBe(false);
});

test("the first steps of a new user come before the panel, and today's dictations after it", () => {
  const order = [...document.querySelectorAll("#panel-home > *")].map(part => part.id || part.className);
  expect(order).toEqual(["home-head", "first-steps", "features", "today"]);
});

// --- The stage -----------------------------------------------------------------

const stage = () => document.querySelector<HTMLElement>(".feature:not([hidden]) .feature-stage")!;
/** What moves on the stage now, and what stands there at the end. */
const picture = () => [...stage().querySelectorAll<HTMLElement>("[data-from], [data-to]")].map(part => part.hasAttribute("data-on"));
const LONGEST = 7000;

test("a scene plays once when it comes into view and then stands still at its result", () => {
  features.renderFeatures(saved);
  features.wireFeatures(report);
  seen(1);
  const start = picture();
  expect(start.length).toBeGreaterThan(2);
  vi.advanceTimersByTime(LONGEST);
  const end = picture();
  expect(end).not.toEqual(start);
  expect(vi.getTimerCount()).toBe(0);
  // Coming back to the page is no reason to play it again.
  seen(0); seen(1);
  expect(picture()).toEqual(end);
  expect(vi.getTimerCount()).toBe(0);
  el("feature-kee").click();
  expect(picture()).toEqual(start);
  vi.advanceTimersByTime(LONGEST);
  expect(picture()).toEqual(end);
});

test("the first scene plays by itself once and never again, not even after a new start", async () => {
  const start = async () => {
    vi.resetModules();
    document.documentElement.innerHTML = readFileSync("settings.html", "utf8");
    features = await import("../src/features");
    features.renderFeatures(saved);
    features.wireFeatures(report);
    seen(1);
  };
  await start();
  expect(vi.getTimerCount()).toBeGreaterThan(0);
  vi.advanceTimersByTime(LONGEST);
  const end = picture();
  await start();
  expect(vi.getTimerCount()).toBe(0);
  expect(picture()).toEqual(end);
  el("feature-kee").click();
  expect(vi.getTimerCount()).toBeGreaterThan(0);
});

test("a first scene that nobody could see move is still to come", () => {
  motion(false);
  features.wireFeatures(report);
  seen(1);
  expect([...store.keys()]).toEqual([]);
});

test("every scene has somebody who speaks and ends within seven seconds", () => {
  features.renderFeatures(saved);
  features.wireFeatures(report);
  for (const tab of tabs()) {
    tab.click();
    expect(stage().childElementCount, tab.id).toBeGreaterThan(0);
    let spoke = false;
    for (let at = 0; at < LONGEST; at += 100) {
      spoke ||= !!stage().querySelector(".fs-pill[data-on]");
      vi.advanceTimersByTime(100);
    }
    expect(spoke, tab.id).toBe(true);
    expect(vi.getTimerCount(), tab.id).toBe(0);
  }
});

test("the scene of the agents stands still where one of them needs you and you answer", () => {
  const there = () => [...stage().querySelectorAll<HTMLElement>(".fs-pane")].map(pane => ({
    front: pane.hasAttribute("data-on"), says: [...pane.querySelectorAll(".fs-chip:is([data-on], :not([data-from], [data-to]))")].map(chip => chip.textContent),
  }));
  features.wireFeatures(report);
  el("feature-agents").click();
  expect(there()).toEqual([{ front: false, says: ["Working"] }, { front: false, says: ["Working"] }, { front: false, says: ["Finished"] }]);
  vi.advanceTimersByTime(LONGEST);
  expect(there()).toEqual([{ front: false, says: ["Working"] }, { front: true, says: ["Needs you"] }, { front: false, says: ["Finished"] }]);
  expect(stage().querySelector(".fs-pill[data-on] .fs-heard")!.textContent).toBeTruthy();
});

test("Kee is asked for a text, and the spoken words wait in the field before they are sent", () => {
  features.wireFeatures(report);
  el("feature-kee").click();
  const on = (part: string) => !!stage().querySelector(part + "[data-on]");
  const seenAt: string[] = [];
  for (let at = 0; at < LONGEST; at += 100) {
    const now = [".fs-pill", ".fs-field p[data-from]", ".fs-said", ".fs-letter"].filter(on).join(" ");
    if (seenAt[seenAt.length - 1] !== now) seenAt.push(now);
    vi.advanceTimersByTime(100);
  }
  expect(seenAt).toEqual(["", ".fs-pill", ".fs-field p[data-from]", ".fs-said", ".fs-said .fs-letter", ".fs-pill .fs-said .fs-letter"]);
  expect(stage().querySelector(".fs-field p[data-from]")!.textContent).toBe(stage().querySelector(".fs-said")!.textContent);
  // Kee sends nothing to anybody, and an answer without steps has no line about its work.
  expect(stage().querySelector(".fs-said")!.textContent).toMatch(/^Write /);
  expect(stage().textContent).not.toContain("Worked");
  expect(el("feature-kee-panel").querySelector(":scope > p")!.textContent).toContain("Kee answers");
});

test("the picture of a draft that stays shows what was said beside where it landed", () => {
  features.wireFeatures(report);
  features.renderFeaturePlan(pro);
  for (const factory_destination of ["chatgpt", "claude", "tasks"]) {
    features.renderFeatures({ ...saved, factory_destination } as Settings);
    el("feature-draft").click();
    vi.advanceTimersByTime(LONGEST);
    const said = stage().querySelector(".fs-below q[data-on]")!.textContent!;
    expect(stage().querySelector(".fs-field p[data-on]")!.textContent, factory_destination).toBe(said + ".");
  }
});

test("the bars of the pill move only while a scene plays", () => {
  const css = readFileSync("src/features.css", "utf8");
  for (const line of css.split("\n").filter(line => /animation/.test(line))) expect(line).toContain(".feature-stage[data-playing] ");
  features.renderFeatures(saved);
  features.wireFeatures(report);
  el("feature-agents").click();
  expect(stage().hasAttribute("data-playing")).toBe(true);
  vi.advanceTimersByTime(LONGEST);
  expect(stage().hasAttribute("data-playing")).toBe(false);
  el("feature-agents").click();
  seen(0);
  expect(stage().hasAttribute("data-playing")).toBe(false);
});

test("nothing plays while the window is hidden, and the first scene waits until somebody can see it", () => {
  hidden = true;
  features.renderFeatures(saved);
  features.wireFeatures(report);
  seen(1);
  expect(vi.getTimerCount()).toBe(0);
  hidden = false;
  document.dispatchEvent(new Event("visibilitychange"));
  expect(vi.getTimerCount()).toBeGreaterThan(0);
  const start = picture();
  hidden = true;
  document.dispatchEvent(new Event("visibilitychange"));
  expect(vi.getTimerCount()).toBe(0);
  expect(picture()).not.toEqual(start);
  hidden = false;
  document.dispatchEvent(new Event("visibilitychange"));
  expect(vi.getTimerCount()).toBe(0);
});

test("the stage stays empty until somebody can see it, and waits at its beginning until most of it is in view", () => {
  features.renderFeatures(saved);
  features.wireFeatures(report);
  expect(stage().childElementCount).toBe(0);
  seen(0);
  expect(stage().childElementCount).toBe(0);
  seen(.2);
  const start = picture();
  expect(start.length).toBeGreaterThan(2);
  expect(vi.getTimerCount()).toBe(0);
  seen(1);
  expect(picture()).toEqual(start);
  expect(vi.getTimerCount()).toBeGreaterThan(0);
});

test("a scene that leaves the view, or Home, ends at once", () => {
  features.wireFeatures(report);
  seen(1);
  expect(vi.getTimerCount()).toBeGreaterThan(0);
  seen(0);
  expect(vi.getTimerCount()).toBe(0);
  el("feature-agents").click();
  el("features-hide").click();
  expect(vi.getTimerCount()).toBe(0);
});

test("with reduced motion every scene is a still picture of its result", () => {
  features.renderFeatures(saved);
  features.wireFeatures(report);
  seen(1);
  vi.advanceTimersByTime(LONGEST);
  const ends = tabs().map(tab => { tab.click(); vi.advanceTimersByTime(LONGEST); return picture(); });
  motion(false);
  tabs().forEach((tab, i) => {
    tab.click();
    expect(vi.getTimerCount()).toBe(0);
    expect(picture(), tab.id).toEqual(ends[i]);
  });
});

test("the stage is a picture: no control, no name for a reader and no id that could stand twice", () => {
  features.renderFeatures(saved);
  features.wireFeatures(report);
  for (const tab of tabs()) {
    tab.click();
    expect(stage().getAttribute("aria-hidden")).toBe("true");
    expect(stage().querySelector("button, input, textarea, a, [tabindex], [data-hover]"), tab.id).toBeNull();
    expect([...stage().querySelectorAll("[id]")].filter(node => !node.closest("svg")), tab.id).toEqual([]);
  }
});

test("the pill is put together like the real one: microphone, bars, what it is for, the last words", () => {
  const real = new DOMParser().parseFromString(readFileSync("pill.html", "utf8"), "text/html");
  expect([...real.querySelectorAll("#pill > :is(.mic, .bars, .label, .preview)")].map(part => part.className)).toEqual(["mic", "bars", "label", "preview"]);
  features.renderFeatures(saved);
  features.wireFeatures(report);
  const pill = (id: string) => { el(id).click(); return [...stage().querySelector(".fs-pill")!.children].map(part => part.className); };
  expect(pill("feature-agents")).toEqual(["fs-mic", "fs-bars", "fs-label", "fs-heard"]);
  expect(stage().querySelector(".fs-label")!.textContent).toBe("Listening");
  expect(pill("feature-draft")).toEqual(["fs-mic", "fs-bars", "fs-label"]);
  expect(stage().querySelector(".fs-label")!.textContent).toBe("Claude draft");
  expect(stage().querySelector(".fs-label")!.firstElementChild!.className).toBe("app-icon");
});

test("every picture of an app on the stage is one that ships with Keebye", () => {
  for (const change of [{}, { factory_destination: "chatgpt" }, { factory_destination: "tasks", task_agent: "codex" }]) {
    features.renderFeatures({ ...saved, ...change } as Settings);
    features.wireFeatures(report);
    for (const tab of tabs()) {
      tab.click();
      for (const img of stage().querySelectorAll("img")) expect(readFileSync("public" + img.getAttribute("src")).length, img.src).toBeGreaterThan(100);
    }
  }
});

// --- The keys that are set -------------------------------------------------------

const keys = () => [...stage().querySelectorAll(".fs-hands:not([hidden]) kbd")].map(key => key.textContent);

test("the stage shows the keys that are set now", () => {
  features.wireFeatures(report);
  el("feature-text").click();
  expect(keys()).toEqual([]);
  features.renderFeatures(saved);
  expect(keys()).toEqual(["Right ⌘"]);
  features.renderFeatures({ ...saved, hotkey: "Fn" });
  expect(keys()).toEqual(["Fn"]);
  el("feature-draft").click();
  expect(keys()).toEqual(["Right ⌥", "Fn"]);
});

test("Windows sees its own keys and no app that only a Mac has", () => {
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Windows NT 10.0; Win64; x64");
  features.renderFeatures(saved);
  features.wireFeatures(report);
  el("feature-text").click();
  expect(keys()).toEqual(["Right Win"]);
  expect(stage().querySelector('img[src$="/mail.png"]')).toBeNull();
  el("feature-draft").click();
  // Right Alt is AltGr there, so the pair that is set begins no draft.
  expect(keys()).toEqual([]);
  expect(el("home-talk-text").textContent).toContain("Right Shift");
});

test("a key with signs in its name stays text", () => {
  features.wireFeatures(report);
  el("feature-text").click();
  features.renderFeatures({ ...saved, hotkey: "<img src=x>" } as unknown as Settings);
  expect(keys()).toEqual(["<img src=x>"]);
  expect(stage().querySelector('img[src="x"]')).toBeNull();
});

test("a change of the keys does not begin a scene again", () => {
  features.renderFeatures(saved);
  features.wireFeatures(report);
  el("feature-text").click();
  vi.advanceTimersByTime(LONGEST);
  const end = picture();
  features.renderFeatures({ ...saved, hotkey: "Fn" });
  expect(picture()).toEqual(end);
  expect(vi.getTimerCount()).toBe(0);
});
