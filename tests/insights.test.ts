// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { afterEach, beforeEach, expect, test, vi } from "vitest";

const ipc = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn(), emit: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: ipc.invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: ipc.listen, emit: ipc.emit }));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => ({}) }));
if (typeof localStorage === "undefined") Object.defineProperty(globalThis, "localStorage", { configurable: true, value: (globalThis as any).jsdom.window.localStorage });

const settle = async () => { for (let i = 0; i < 40; i++) await Promise.resolve(); };
const el = (id: string) => document.getElementById(id)!;

/** 182 days ending on 2026-11-25, oldest first, every value given by `words`. */
function days(words: (index: number) => number) {
  const end = new Date(2026, 10, 25);
  return Array.from({ length: 182 }, (_, i) => {
    const date = new Date(end); date.setDate(end.getDate() - 181 + i);
    const iso = `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, "0")}-${String(date.getDate()).padStart(2, "0")}`;
    return { date: iso, words: words(i), dictations: words(i) ? 2 : 0 };
  });
}
const stats = (over: Record<string, unknown> = {}) => ({
  words_total: 12345, dictations_total: 321, wpm: 142.4, streak_current: 31, streak_longest: 31,
  days: days(i => (i === 181 ? 800 : i === 180 ? 20 : i % 9 === 0 ? 400 : 0)), ...over,
});
let reply: () => unknown;
let history: unknown;
beforeEach(() => {
  vi.resetModules(); vi.resetAllMocks(); localStorage.clear();
  document.documentElement.innerHTML = readFileSync("settings.html", "utf8");
  reply = () => stats();
  history = null;
  ipc.listen.mockResolvedValue(() => {});
  ipc.invoke.mockImplementation(async (command: string) => {
    if (command === "insights_stats") return reply();
    if (command === "history_stats" && history) return history;
    if (command === "dictation_availability") return { available: true, reason: "ready" };
    if (command === "effective_model_status") return { status: "ready" };
    if (command === "history_list") return [];
    throw `Command ${command} not found`;
  });
});
afterEach(() => vi.restoreAllMocks());

async function openInsights() {
  const dashboard = await import("../src/dashboard");
  dashboard.wireDashboard(() => {});
  el("tab-insights").click();
  await settle();
}

test("Insights shows four stat cards from insights_stats", async () => {
  await openInsights();
  expect(ipc.invoke).toHaveBeenCalledWith("insights_stats");
  expect(el("panel-insights").hidden).toBe(false);
  expect(el("panel-insights").querySelector("h1")!.textContent).toBe("Your usage");
  expect(document.querySelectorAll("#panel-insights .stat-card")).toHaveLength(4);
  // The totals of the reply also hold the rest of a 31st day, which is not on the page.
  expect(el("insights-words").textContent).toBe((2020).toLocaleString());
  expect(el("insights-wpm").textContent).toBe("142");
  expect(el("insights-dictations").textContent).toBe("10");
  expect(el("insights-streak").textContent).toBe("2 days");
  expect(el("insights-streak-longest").textContent).toBe("Longest: 2 days");
  expect([...document.querySelectorAll("#panel-insights .foot-note")].map(note => note.textContent)).toEqual(["Last 30 days are kept on this device."]);
});

test("the month counts the 30 days on the page, and a streak lives until the day is over", async () => {
  const { lastMonth } = await import("../src/insights");
  const used = (pattern: string) => lastMonth(stats({ days: [...pattern].map((on, i) => ({ date: `2026-10-${String(i % 28 + 1).padStart(2, "0")}`, words: Number(on) * 10, dictations: Number(on) })) }) as never);
  // Someone who dictates every day has used Keebye on 30 of 30 days, not on 31.
  expect(used("1".repeat(31))).toMatchObject({ words: 300, dictations: 30, used: 30, current: 30, longest: 30 });
  expect(used("0011101")).toMatchObject({ used: 4, current: 1, longest: 3 });
  // Nothing yet today: yesterday still counts, the day before does not.
  expect(used("0010110")).toMatchObject({ used: 3, current: 2, longest: 2 });
  expect(used("0110100")).toMatchObject({ used: 3, current: 0, longest: 2 });
  expect(used("")).toMatchObject({ words: 0, dictations: 0, used: 0, current: 0, longest: 0 });
});

test("the heatmap shows the 30 days history keeps, aligned to weekdays, in four green intensities", async () => {
  await openInsights();
  const cells = [...document.querySelectorAll<HTMLElement>("#insights-heatmap .heat-cell")];
  expect(cells).toHaveLength(30);
  // 2026-10-27 (the first day shown) is a Tuesday: one empty slot before it in a Monday-first week.
  expect(document.querySelectorAll("#insights-heatmap .heat-pad")).toHaveLength(1);
  expect(cells[29].dataset.level).toBe("4");
  expect(cells[28].dataset.level).toBe("1");
  expect(cells[1].dataset.level).toBe("2");
  expect(cells[0].dataset.level).toBe("0");
  expect(new Set(cells.map(cell => cell.dataset.level))).toEqual(new Set(["0", "1", "2", "4"]));
  expect(el("insights-heatmap").getAttribute("aria-label")).toBe("Words spoken each day over the last 30 days");
});

test("every day in the heatmap has its own accessible label", async () => {
  await openInsights();
  const cells = [...document.querySelectorAll<HTMLElement>("#insights-heatmap .heat-cell")];
  expect(el("insights-heatmap").getAttribute("role")).toBe("list");
  expect(cells.every(cell => cell.getAttribute("role") === "listitem")).toBe(true);
  expect(cells[29].getAttribute("aria-label")).toMatch(/800 words, 2 dictations$/);
  expect(cells[0].getAttribute("aria-label")).toMatch(/0 words, 0 dictations$/);
  expect([...document.querySelectorAll("#insights-heatmap .heat-pad")].every(pad => pad.getAttribute("aria-hidden") === "true")).toBe(true);
});

test("today's cell is marked so the grid reads from where you are", async () => {
  const now = new Date();
  const iso = (d: Date) => `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
  const yesterday = new Date(now); yesterday.setDate(now.getDate() - 1);
  reply = () => stats({ days: [{ date: iso(yesterday), words: 3, dictations: 1 }, { date: iso(now), words: 9, dictations: 2 }] });
  await openInsights();
  const cells = [...document.querySelectorAll<HTMLElement>("#insights-heatmap .heat-cell")];
  expect(cells.map(cell => cell.dataset.today ?? "")).toEqual(["", "true"]);
});

test("a day with no words, an unknown speed and a one-day streak read naturally", async () => {
  reply = () => stats({ wpm: null, days: days(() => 0).map((day, i) => i === 181 ? { ...day, dictations: 1 } : day) });
  await openInsights();
  expect(el("insights-wpm").textContent).toBe("—");
  expect(el("insights-streak").textContent).toBe("1 day");
  expect([...document.querySelectorAll<HTMLElement>(".heat-cell")].every(cell => cell.dataset.level === "0")).toBe(true);
});

test("a day with a single word says so", async () => {
  reply = () => stats({ days: days(() => 1) });
  await openInsights();
  expect(document.querySelector(".heat-cell")!.getAttribute("aria-label")).toMatch(/: 1 word, /);
});

test.each([
  ["an older backend without the command", () => { throw "Command insights_stats not found"; }],
  ["an unreadable reply", () => ({ words_total: "many" })],
  ["a reply without days", () => ({ ...stats(), days: null })],
])("Insights empties quietly for %s", async (_, failing) => {
  const error = vi.spyOn(console, "error").mockImplementation(() => {});
  reply = failing;
  await openInsights();
  expect(el("insights-body").hidden).toBe(true);
  expect(el("insights-empty").hidden).toBe(false);
  expect(document.querySelectorAll(".heat-cell")).toHaveLength(0);
  expect(error).not.toHaveBeenCalled();
});

test.each([
  ["it cannot be opened", { problem: "Your saved history is locked.", recording_enabled: true }, "Your saved history is locked."],
  ["it is switched off", { problem: null, recording_enabled: false }, "History is paused."],
  ["it has saved nothing yet", { problem: null, recording_enabled: true }, "once History has saved a dictation"],
])("without numbers, Insights says what History does: %s", async (_, answer, words) => {
  reply = () => stats({ dictations_total: 0, words_total: 0 });
  history = answer;
  await openInsights();
  expect(el("insights-empty").hidden).toBe(false);
  expect(el("insights-empty").textContent).toContain(words);
});

test("a newer read wins over an older one", async () => {
  let release!: (value: unknown) => void;
  reply = () => new Promise(resolve => { release = resolve; });
  await openInsights();
  const older = release;
  reply = () => stats({ days: days(i => i === 181 ? 7 : 0) });
  el("tab-home").click(); el("tab-insights").click(); await settle();
  older(stats({ days: days(i => i === 181 ? 99 : 0) })); await settle();
  expect(el("insights-words").textContent).toBe("7");
});
