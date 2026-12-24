// @vitest-environment jsdom
import { readdirSync, readFileSync } from "node:fs";
import { afterEach, expect, test, vi } from "vitest";
import { figure, setFigure, type FigureState } from "../src/figures";

const STATES: FigureState[] = ["needs_you", "ready", "working", "waiting", "resting"];
const SIZES = ["large", "row", "notice"] as const;
const css = readFileSync("src/figures/figures.css", "utf8");

afterEach(() => { vi.useRealTimers(); document.head.innerHTML = document.body.innerHTML = ""; });

test("Kee draws in every state and size", () => {
  for (const state of STATES) for (const size of SIZES) {
    const node = figure(state, size), name = `${state} ${size}`;
    expect(node.children, name).toHaveLength(1);
    expect(node.firstElementChild!.tagName, name).toBe("svg");
    expect(node.getElementsByTagName("path").length, name).toBeGreaterThan(9);
    expect([node.dataset.state, node.dataset.size], name).toEqual([state, size]);
    expect(node.innerHTML, name).not.toMatch(/undefined|NaN|\[object/);
  }
});

test("a screen reader hears nothing of the drawing, since the state is written beside it", () => {
  const node = figure("needs_you", "notice");
  expect(node.getAttribute("aria-hidden")).toBe("true");
  expect(node.querySelector("title, desc, text")).toBeNull();
  expect(node.textContent!.trim()).toBe("");
});

test("ids never collide when several figures stand on one page", () => {
  for (const size of SIZES) for (let i = 0; i < 5; i++) document.body.append(figure("ready", size));
  const ids: string[] = [];
  for (const svg of document.getElementsByTagName("svg")) {
    const own = [...svg.innerHTML.matchAll(/ id="([^"]+)"/g)].map(([, id]) => id);
    const used = [...svg.innerHTML.matchAll(/(?:url\(|href=")#([^")]+)/g)].map(([, id]) => id);
    // A drawing uses only what it brings along, and brings nothing it does not use.
    expect(new Set(used)).toEqual(new Set(own));
    ids.push(...own);
  }
  expect(ids.length).toBeGreaterThan(50);
  expect(new Set(ids).size).toBe(ids.length);
});

test("a change keeps the drawing, so that it can move, and lands in the new state", () => {
  const node = figure("resting", "large"), svg = node.querySelector("svg"), drawing = node.innerHTML;
  for (const state of STATES) {
    setFigure(node, state);
    expect(node.dataset.state).toBe(state);
  }
  expect(node.querySelector("svg")).toBe(svg);
  expect(node.innerHTML).toBe(drawing);
});

test("the same state again touches nothing", async () => {
  const node = figure("working", "row"), seen = vi.fn();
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
  for (const size of SIZES) {
    const node = figure("working", size);
    document.body.append(node);
    for (const state of STATES) setFigure(node, state);
  }
  expect(vi.getTimerCount()).toBe(0);
});

test("every state has a pose of its own, not only a light", () => {
  const poses = STATES.map(state => {
    const [, pose] = new RegExp(`\\.figure\\[data-state="${state}"\\] \\{([^}]+)\\}`).exec(css) ?? [];
    expect(pose, state).toMatch(/--[a-z-]+: /);
    return pose.trim();
  });
  expect(new Set(poses).size).toBe(STATES.length);
});

test("one light burns, and only the one of the state", () => {
  const style = document.createElement("style");
  style.textContent = css;
  document.head.append(style);
  for (const size of ["large", "row"] as const) {
    const node = figure("ready", size);
    document.body.append(node);
    for (const state of STATES) {
      setFigure(node, state);
      const burning = [...node.querySelectorAll<HTMLElement>(".fig-on")].filter(light => getComputedStyle(light).opacity === "1").map(light => light.dataset.on);
      expect([...new Set(burning)], `${size} ${state}`).toEqual(state === "resting" ? [] : [state]);
    }
  }
});

test("a change moves once, for two seconds at most, and only with transform and opacity", () => {
  expect(css).not.toMatch(/animation|@keyframes|infinite/);
  const moves = [...css.matchAll(/transition: ([^;}]+)/g)].flatMap(([, value]) => value.replace(/\([^)]*\)/g, "").split(","));
  expect(moves.length).toBeGreaterThan(0);
  for (const move of moves) expect(move.trim(), move).toMatch(/^(transform|opacity) /);
  // Times are written in milliseconds, as `--time`, `--wait` or in the transition itself.
  expect(css).not.toMatch(/\d(?<!m)s[;, ]/);
  const longest = (name: string) => Math.max(...[...css.matchAll(new RegExp(`${name}: (\\d+)ms`, "g"))].map(([, ms]) => Number(ms)));
  expect(longest("--time") + longest("--wait")).toBeLessThanOrEqual(2000);
});

test("the drawing uses no filter, which WebKit would take seconds to paint", () => {
  for (const size of SIZES) expect(figure("ready", size).innerHTML).not.toMatch(/filter|blur|mask/i);
  expect(css).not.toMatch(/filter|blur|mask/);
});

test("in high contrast every part has an outline and the light has a colour of the system", () => {
  const [, contrast] = css.split("@media (forced-colors: active)");
  expect(contrast).toMatch(/\.fig-line \{[^}]*stroke: CanvasText/);
  expect(contrast).toMatch(/\.fig-on path \{[^}]*fill: Highlight/);
});

test("nothing moves for a reader who asked for less motion", () => {
  const parts = css.split("@media (prefers-reduced-motion: no-preference)");
  expect(parts).toHaveLength(2);
  expect(parts[0]).not.toContain("transition");
});

test("the figure stays small", () => {
  const bytes = readdirSync("src/figures").reduce((sum, file) => sum + readFileSync(`src/figures/${file}`).length, 0);
  expect(bytes).toBeLessThan(20 * 1024);
});
