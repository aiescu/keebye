// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { supernova } from "../src/supernova";

/** A graphics card that only counts. `cost` is what one drawing takes, in ms, by the width of the canvas. */
let card: { precision: number; compiles: boolean; lost: boolean; cost: (width: number) => number; draws: number; released: number } | null;
let host: HTMLElement, frames: Map<number, FrameRequestCallback>, now: number, motion: boolean;

const canvas = () => host.querySelector("canvas");

function context(this: HTMLCanvasElement) {
  if (!card) return null;
  const own = card;
  const known: Record<string, unknown> = {
    getShaderPrecisionFormat: () => ({ precision: own.precision }),
    getProgramParameter: () => own.compiles,
    createProgram: () => own.lost ? null : {},
    linkProgram: (program: unknown) => { if (!program) throw new TypeError("not a program"); },
    drawArrays: () => { own.draws++; },
    readPixels: () => { now += own.cost(this.width); },
    getExtension: (name: string) => name === "WEBGL_lose_context" ? { loseContext: () => { own.released++; } } : null,
  };
  return new Proxy(known, { get: (target, name: string) => target[name] ?? (/^[A-Z_0-9]+$/.test(name) ? name : () => ({})) });
}

/** Let the screen draw frames, `each` ms apart, until `ms` have passed. */
function play(ms: number, each = 1000 / 60): void {
  for (let passed = 0; passed < ms; passed += each) {
    now += each;
    const due = [...frames.values()];
    frames.clear();
    for (const callback of due) callback(now);
  }
}
async function finished(done: Promise<void>): Promise<boolean> {
  let over = false;
  void done.then(() => { over = true; });
  await Promise.resolve();
  return over;
}
const press = (key: string, init: KeyboardEventInit = {}) => {
  const event = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...init });
  document.body.dispatchEvent(event);
  return event;
};

beforeEach(() => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  card = { precision: 23, compiles: true, lost: false, cost: () => 2, draws: 0, released: 0 };
  frames = new Map(); now = 1000; motion = true;
  let id = 0;
  vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => { frames.set(++id, callback); return id; });
  vi.stubGlobal("cancelAnimationFrame", (which: number) => { frames.delete(which); });
  vi.stubGlobal("matchMedia", (query: string) => ({ matches: query.includes("no-preference") === motion, media: query }));
  vi.spyOn(performance, "now").mockImplementation(() => now);
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation(context as never);
  document.body.innerHTML = `<div id="host"></div>`;
  host = document.getElementById("host")!;
  Object.defineProperties(host, { clientWidth: { value: 1280 }, clientHeight: { value: 800 } });
});
afterEach(() => {
  vi.runAllTimers();
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

test("it plays once over the page, then nothing of it is left", async () => {
  const { done } = supernova(host);
  expect(canvas()!.getAttribute("aria-hidden")).toBe("true");
  play(1000);
  expect(card!.draws).toBeGreaterThan(50);
  expect(await finished(done)).toBe(false);
  play(400);
  expect(await finished(done)).toBe(true);
  expect(canvas()).toBeNull();
  expect(card!.released).toBe(1);
  expect(frames.size).toBe(0);
  expect(vi.getTimerCount()).toBe(0);
});

test("a key ends it with a short fade and still reaches the page", async () => {
  const { done } = supernova(host);
  play(300);
  const heard = vi.fn();
  document.body.addEventListener("keydown", heard, { once: true });
  expect(press("a").defaultPrevented).toBe(false);
  expect(heard).toHaveBeenCalledOnce();
  play(60);
  expect(Number(canvas()!.style.opacity)).toBeGreaterThan(0);
  expect(Number(canvas()!.style.opacity)).toBeLessThan(1);
  play(90);
  expect(await finished(done)).toBe(true);
  expect(canvas()).toBeNull();
});

test("a click ends it too, and so does the page", async () => {
  const clicked = supernova(host);
  play(300);
  document.body.dispatchEvent(new Event("pointerdown", { bubbles: true }));
  play(150);
  expect(await finished(clicked.done)).toBe(true);
  const ended = supernova(host);
  play(300);
  ended.end();
  ended.end();
  play(150);
  expect(await finished(ended.done)).toBe(true);
  expect(canvas()).toBeNull();
});

test("the key that opened the window, still held, does not end it", async () => {
  const { done } = supernova(host);
  press("Enter", { repeat: true });
  play(300);
  expect(await finished(done)).toBe(false);
  expect(canvas()!.style.opacity).toBe("1");
});

test.each([
  ["there is no WebGL", () => { card = null; }],
  ["the card cannot count finely enough", () => { card!.precision = 0; }],
  ["the shader does not compile", () => { card!.compiles = false; }],
  ["the card is lost meanwhile", () => { card!.lost = true; }],
  ["the card is far too slow", () => { card!.cost = () => 90; }],
])("the page appears without it when %s", async (_, break_) => {
  break_();
  const { done, end } = supernova(host);
  expect(await finished(done)).toBe(true);
  expect(canvas()).toBeNull();
  expect(frames.size).toBe(0);
  if (card) expect(card.released).toBe(1);
  end();
});

test("a slow card draws a quarter of the pixels, and a fast one all of them", () => {
  const fast = supernova(host);
  expect(canvas()!.width).toBe(1280);
  fast.end();
  play(200);
  card!.cost = width => width > 640 ? 22 : 6;
  supernova(host);
  expect([canvas()!.width, canvas()!.height]).toEqual([640, 400]);
});

test("a card that is far too slow is never asked for the whole picture", () => {
  const widths: number[] = [];
  card!.cost = width => { widths.push(width); return 90; };
  supernova(host);
  expect(widths).toEqual([640, 640]);
});

test("one long frame does not skip the burst, and many end it", async () => {
  const { done } = supernova(host);
  play(200);
  play(900, 900);
  expect(await finished(done)).toBe(false);
  play(700);
  expect(await finished(done)).toBe(false);
  play(500, 50);
  expect(await finished(done)).toBe(true);
  expect(canvas()).toBeNull();
});

test("a lost graphics card ends it at once", async () => {
  const { done } = supernova(host);
  play(300);
  canvas()!.dispatchEvent(new Event("webglcontextlost"));
  expect(await finished(done)).toBe(true);
  expect(canvas()).toBeNull();
  expect(frames.size).toBe(0);
});

test("a window nobody sees draws no frames, and the show still ends", async () => {
  const { done } = supernova(host);
  vi.advanceTimersByTime(4000);
  expect(await finished(done)).toBe(true);
  expect(canvas()).toBeNull();
});

test("with reduced motion it draws nothing", async () => {
  motion = false;
  const { done } = supernova(host);
  expect(await finished(done)).toBe(true);
  expect(canvas()).toBeNull();
  expect(HTMLCanvasElement.prototype.getContext).not.toHaveBeenCalled();
});

test("asked for twice it plays once", async () => {
  const first = supernova(host), second = supernova(host);
  expect(host.querySelectorAll("canvas")).toHaveLength(1);
  expect(second.done).toBe(first.done);
  play(1500);
  expect(await finished(second.done)).toBe(true);
});

test("its colors are in one place, for day and night, and it never takes a click", () => {
  const css = readFileSync("src/supernova.css", "utf8");
  const [night, day] = css.split("@media (prefers-color-scheme: light)");
  for (const name of ["--nova-top", "--nova-bottom"]) for (const part of [night, day]) expect(part).toMatch(new RegExp(`${name}: #[0-9a-f]{6};`));
  expect(night).toMatch(/--nova-light: #[0-9a-f]{6};/);
  expect(css).toMatch(/\.supernova \{[^}]*pointer-events: none/);
});
