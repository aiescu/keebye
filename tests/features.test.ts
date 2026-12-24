// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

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
const free = { authenticated: true, plan_label: "Free", entitlement: { status: "free" } };
const pro = { authenticated: true, plan_label: "Pro", entitlement: { status: "pro" } };

let features: typeof import("../src/features");
let report: ReturnType<typeof vi.fn>;
let store: Map<string, string>;

beforeEach(async () => {
  vi.resetModules(); vi.resetAllMocks();
  store = new Map();
  vi.stubGlobal("localStorage", {
    getItem: (key: string) => store.get(key) ?? null,
    setItem: (key: string, value: string) => { store.set(key, String(value)); },
    removeItem: (key: string) => { store.delete(key); },
  });
  document.documentElement.innerHTML = readFileSync("settings.html", "utf8");
  ipc.listen.mockResolvedValue(() => {});
  ipc.invoke.mockResolvedValue(undefined);
  report = vi.fn();
  features = await import("../src/features");
});
afterEach(() => { vi.unstubAllGlobals(); vi.restoreAllMocks(); });

// --- The list ------------------------------------------------------------------

test("each line of the list has one sentence and one button that says where it leads", () => {
  features.wireFeatures(report);
  expect(tabs().map(tab => tab.querySelector(".feature-name")!.textContent)).toEqual(["Ask Kee", "Run several agents", "Draft by voice", "Teach it a name", "Insert a saved text"]);
  for (const tab of tabs()) {
    const panel = el(tab.getAttribute("aria-controls")!);
    expect(panel.getAttribute("aria-labelledby")).toBe(tab.id);
    expect(panel.querySelectorAll("p"), tab.id).toHaveLength(1);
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

test("the buttons for names and texts lead to the field where one begins", () => {
  for (const [id, field] of [["feature-name-panel", "dict-from"], ["feature-text-panel", "snippet-trigger"]]) {
    const button = el(id).querySelector("button")!;
    expect(button.dataset.navigate).toBe("dictionary");
    expect(button.dataset.focus).toBe(field);
    expect(el(field).closest("#panel-dictionary")).not.toBeNull();
  }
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
