// @vitest-environment jsdom
import { readdirSync, readFileSync } from "node:fs";
import { afterEach, expect, test, vi } from "vitest";
import { figure, setFigure, type FigureId, type FigureState } from "../src/figures";

const IDS: FigureId[] = ["lookout", "reader", "planner", "designer", "writer"];
const STATES: FigureState[] = ["needs_you", "ready", "working", "waiting", "resting"];
const SIZES = ["shelf", "row", "notice"] as const;
const css = readFileSync("src/figures/figures.css", "utf8");

afterEach(() => { vi.useRealTimers(); document.head.innerHTML = document.body.innerHTML = ""; });

test("every figure draws in every state and size", () => {
  for (const id of IDS) for (const state of STATES) for (const size of SIZES) {
    const node = figure(id, state, size), name = `${id} ${state} ${size}`;
    expect(node.querySelectorAll("svg"), name).toHaveLength(1);
    expect(node.querySelectorAll("svg path, svg circle, svg ellipse").length, name).toBeGreaterThan(4);
    expect(node.dataset, name).toMatchObject({ figure: id, state, size });
    expect(node.innerHTML, name).not.toMatch(/undefined|NaN|\[object/);
  }
});

test("a screen reader hears the name and the state once, and nothing of the drawing", () => {
  const node = figure("reader", "needs_you", "notice");
  expect(node.getAttribute("role")).toBe("img");
  expect(node.getAttribute("aria-label")).toBe("Second Reader, needs you");
  expect(node.querySelector("svg")!.getAttribute("aria-hidden")).toBe("true");
  expect(node.querySelector("title, desc, text")).toBeNull();
  expect(node.textContent!.trim()).toBe("");
});

test("ids never collide when several figures stand on one page", () => {
  for (const size of SIZES) for (const id of [...IDS, ...IDS]) document.body.append(figure(id, "ready", size));
  const ids = [...document.querySelectorAll("[id]")].map(node => node.id);
  expect(new Set(ids).size).toBe(ids.length);
  for (const svg of document.querySelectorAll("svg")) {
    // A drawing uses only what it brings along.
    for (const [, id] of svg.innerHTML.matchAll(/(?:url\(|href=")#([^")]+)/g)) expect(svg.querySelector(`[id="${id}"]`), id).not.toBeNull();
  }
});

test("a change keeps the drawing, so that it can move, and lands in the new state", () => {
  const node = figure("lookout", "resting", "shelf"), svg = node.querySelector("svg"), drawing = node.innerHTML;
  for (const state of STATES) {
    setFigure(node, state);
    expect(node.dataset.state).toBe(state);
  }
  setFigure(node, "waiting");
  expect(node.getAttribute("aria-label")).toBe("Lookout, waiting for a limit");
  expect(node.querySelector("svg")).toBe(svg);
  expect(node.innerHTML).toBe(drawing);
});

test("the same state again touches nothing", async () => {
  const node = figure("writer", "working", "row"), seen = vi.fn();
  const observer = new MutationObserver(seen);
  observer.observe(node, { attributes: true, childList: true, subtree: true });
  setFigure(node, "working");
  await Promise.resolve();
  expect(seen).not.toHaveBeenCalled();
  setFigure(node, "ready");
  await Promise.resolve();
  expect(seen).toHaveBeenCalledTimes(1);
  observer.disconnect();
});

test("no timer and no frame stays behind", () => {
  vi.useFakeTimers();
  for (const id of IDS) for (const size of SIZES) {
    const node = figure(id, "working", size);
    document.body.append(node);
    for (const state of STATES) setFigure(node, state);
  }
  expect(vi.getTimerCount()).toBe(0);
});

test("every state looks different from the others, large and small", () => {
  const style = document.createElement("style");
  style.textContent = css;
  document.head.append(style);
  for (const id of IDS) for (const size of SIZES) {
    const node = figure(id, "ready", size), looks = new Map<string, FigureState>();
    document.body.append(node);
    for (const state of STATES) {
      setFigure(node, state);
      const look = [...node.querySelectorAll("svg [class]")].map(part => { const { transform, opacity } = getComputedStyle(part); return transform + opacity; }).join();
      expect(looks.get(look), `${id} ${size} ${state}`).toBeUndefined();
      looks.set(look, state);
    }
  }
});

test("a change moves once, for two seconds at most, and only with transform and opacity", () => {
  expect(css).not.toMatch(/animation|@keyframes|infinite/);
  const moves = [...css.matchAll(/transition:([^;}]+)/g)].flatMap(([, value]) => value.replace(/\([^)]*\)/g, "").split(","));
  expect(moves.length).toBeGreaterThan(0);
  for (const move of moves) expect(move.trim(), move).toMatch(/^(transform|opacity) /);
  const longest = (text: RegExp) => Math.max(0, ...[...css.matchAll(text)].map(([, ms]) => Number(ms)));
  expect(css).not.toMatch(/\d(?<!m)s\b(?<!ms)/);
  expect(longest(/transition:[^;}]*?(\d+)ms/g) + longest(/(?:delay|--wait):\s*(\d+)ms/g)).toBeLessThanOrEqual(2000);
});

test("nothing moves for a reader who asked for less motion", () => {
  const before = css.split("@media (prefers-reduced-motion: no-preference)");
  expect(before).toHaveLength(2);
  expect(before[0]).not.toContain("transition");
});

test("the figures stay small", () => {
  const bytes = readdirSync("src/figures").reduce((sum, file) => sum + readFileSync(`src/figures/${file}`).length, 0);
  expect(bytes).toBeLessThan(60 * 1024);
});
