// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { Settings } from "../src/settings-types";

const ipc = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: ipc.invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: ipc.listen }));

const el = (id: string) => document.getElementById(id) as HTMLElement;
const row = (step: string) => document.querySelector<HTMLElement>(`[data-first="${step}"]`)!;
const done = () => [...document.querySelectorAll<HTMLElement>("[data-first][data-done]")].map(item => item.dataset.first);
const settle = async () => { for (let i = 0; i < 20; i++) await Promise.resolve(); };
const fresh = { dictionary: [], polish_mode: "rule_based", enhancement_default: true, per_app_enhancement: {} } as unknown as Settings;
let events: Record<string, (event: { payload: unknown }) => void>;
let focused: boolean;
let steps: typeof import("../src/first-steps");

beforeEach(async () => {
  vi.resetModules(); vi.resetAllMocks();
  const store = new Map<string, string>();
  vi.stubGlobal("localStorage", {
    getItem: (key: string) => store.get(key) ?? null,
    setItem: (key: string, value: string) => { store.set(key, String(value)); },
  });
  document.documentElement.innerHTML = readFileSync("settings.html", "utf8");
  events = {};
  focused = false;
  vi.spyOn(document, "hasFocus").mockImplementation(() => focused);
  ipc.listen.mockImplementation(async (name, callback) => { events[name] = callback; return () => {}; });
  ipc.invoke.mockResolvedValue("com.apple.Notes");
  steps = await import("../src/first-steps");
});
afterEach(() => { vi.unstubAllGlobals(); vi.restoreAllMocks(); });

const dictate = async (...states: string[]) => {
  for (const state of states) events["pill-state"]({ payload: { state } });
  await settle();
};

test("someone who set Keebye up before never sees the list", () => {
  steps.wireFirstSteps();
  steps.renderFirstSteps(fresh);
  expect(el("first-steps").hidden).toBe(true);
});

test("a new user sees three open steps, each with its way", () => {
  steps.openFirstSteps(false);
  steps.wireFirstSteps();
  steps.renderFirstSteps(fresh);
  expect(el("first-steps").hidden).toBe(false);
  expect(document.querySelectorAll("[data-first]")).toHaveLength(3);
  expect(done()).toEqual([]);
  expect(row("word").querySelector("button")!.dataset.navigate).toBe("dictionary");
  expect(row("cleanup").querySelector("button")!.dataset.focus).toBe("polish-mode");
  for (const button of el("first-steps").querySelectorAll("button")) expect(button.dataset.hover).toBeTruthy();
});

test("the sentence that landed during setup is ticked from the start", () => {
  steps.openFirstSteps(true);
  steps.renderFirstSteps(fresh);
  expect(done()).toEqual(["app"]);
  expect(row("app").querySelector(".visually-hidden")!.textContent).toBe("Done.");
});

test("a tick comes from what happened and stays", async () => {
  steps.openFirstSteps(false);
  steps.wireFirstSteps();
  steps.renderFirstSteps({ ...fresh, dictionary: [["kibai", "Keebye"]] });
  expect(done()).toEqual(["word"]);
  // Taking the word out again does not take the tick away.
  steps.renderFirstSteps(fresh);
  expect(done()).toEqual(["word"]);
  // Practice in Keebye itself is not another app, and a cancelled recording is nothing.
  steps.landedBefore([{ target_bundle: "com.keebye.app" }, { target_bundle: null }]);
  focused = true;
  await dictate("recording", "injecting", "idle");
  focused = false;
  await dictate("recording", "transcribing", "idle");
  expect(done()).toEqual(["word"]);
  steps.landedBefore([{ target_bundle: "com.apple.Notes" }]);
  expect(done()).toEqual(["app", "word"]);
});

test("a dictation into another app is noticed with History off as well", async () => {
  steps.openFirstSteps(false);
  steps.wireFirstSteps();
  steps.renderFirstSteps(fresh);
  await dictate("recording", "transcribing", "injecting", "idle");
  expect(done()).toEqual(["app"]);
});

test.each([
  ["another cleanup", { polish_mode: "off" }],
  ["cleanup off by default", { enhancement_default: false }],
  ["cleanup for one app", { per_app_enhancement: { "com.apple.Notes": false } }],
])("a choice of cleanup is ticked (%s)", (_name, change) => {
  steps.openFirstSteps(false);
  steps.renderFirstSteps({ ...fresh, ...change } as unknown as Settings);
  expect(done()).toEqual(["cleanup"]);
});

test("someone who looks at the cleanup and keeps it is done too, and the finished list goes", async () => {
  steps.openFirstSteps(true);
  steps.wireFirstSteps();
  steps.renderFirstSteps({ ...fresh, dictionary: [["kibai", "Keebye"]] });
  expect(el("first-steps").hidden).toBe(false);
  row("cleanup").querySelector("button")!.click();
  expect(el("first-steps").hidden).toBe(true);
  steps.renderFirstSteps(fresh);
  expect(el("first-steps").hidden).toBe(true);
});

test("Hide takes the list away for good and leaves the keyboard on Home", () => {
  steps.openFirstSteps(false);
  steps.wireFirstSteps();
  steps.renderFirstSteps(fresh);
  el("first-steps-hide").focus();
  el("first-steps-hide").click();
  expect(el("first-steps").hidden).toBe(true);
  expect(document.activeElement).toBe(el("tab-home"));
  steps.renderFirstSteps({ ...fresh, polish_mode: "off" } as unknown as Settings);
  steps.openFirstSteps(false);
  steps.renderFirstSteps(fresh);
  expect(el("first-steps").hidden).toBe(true);
});
