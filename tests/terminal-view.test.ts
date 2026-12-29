// @vitest-environment jsdom
import { afterEach, beforeEach, expect, test, vi } from "vitest";

const xterm = vi.hoisted(() => ({ made: [] as any[], links: undefined as undefined | ((e: unknown, url: string) => void), hovers: undefined as any }));
vi.mock("@xterm/xterm", () => ({ Terminal: class {
  cols = 80; rows = 24; buffer: string[] = []; done: Array<() => void> = []; keys?: (e: unknown) => boolean; data?: (d: string) => void;
  selection = "picked text"; reset = vi.fn(); focus = vi.fn(); dispose = vi.fn(); loadAddon = vi.fn(); open = vi.fn();
  constructor(public options: Record<string, unknown>) { xterm.made.push(this); }
  attachCustomKeyEventHandler(fn: (e: unknown) => boolean) { this.keys = fn; }
  onData(fn: (d: string) => void) { this.data = fn; }
  write(data: string, done: () => void) { this.buffer.push(data); this.done.push(done); }
  getSelection() { return this.selection; }
  drain() { for (const done of this.done.splice(0)) done(); }
} }));
vi.mock("@xterm/addon-fit", () => ({ FitAddon: class { fit() { const t = xterm.made[xterm.made.length - 1]; [t.cols, t.rows] = grid; } } }));
vi.mock("@xterm/addon-web-links", () => ({ WebLinksAddon: class { constructor(fn: (e: unknown, url: string) => void, hovers: unknown) { Object.assign(xterm, { links: fn, hovers }); } } }));
import { inTurn, OutputOrder, TerminalView, type ViewOptions } from "../src/terminal-view";

let grid: [number, number];
let observe: () => void;
const settle = async () => { for (let i = 0; i < 10; i++) await Promise.resolve(); };
const windows = () => vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Windows NT 10.0");
function view(more: Partial<ViewOptions> = {}) {
  const options = { fontSize: 13, screenReader: false, onInput: vi.fn(), onResize: vi.fn(), onLink: vi.fn(), onLinkPress: vi.fn(), onSkipped: vi.fn(), ...more };
  const made = new TerminalView(document.body, options);
  Object.defineProperties(made.host, { clientWidth: { value: 800 }, clientHeight: { value: 400 } });
  return { view: made, term: xterm.made[xterm.made.length - 1], options };
}

beforeEach(() => {
  grid = [100, 30];
  xterm.made.length = 0;
  document.body.replaceChildren();
  vi.useFakeTimers();
  vi.stubGlobal("requestAnimationFrame", (fn: () => void) => setTimeout(fn, 16));
  vi.stubGlobal("ResizeObserver", class { constructor(fn: () => void) { observe = fn; } observe() {} disconnect() {} });
});
afterEach(() => { vi.useRealTimers(); vi.restoreAllMocks(); vi.unstubAllGlobals(); });

const order = () => {
  const drawn: string[] = [], ask = vi.fn();
  return { drawn, ask, order: new OutputOrder(data => drawn.push(data), ask) };
};
const output = (seq: number, data = String(seq)) => ({ id: "a", seq, data });

test("output waits for the kept text and is never drawn twice", () => {
  const { drawn, order: o } = order();
  for (const seq of [3, 4, 5, 6]) o.take(output(seq));
  expect(drawn).toEqual([]);
  o.attached(4);
  o.take(output(6));
  o.take(output(7));
  expect(drawn).toEqual(["5", "6", "7"]);
});

test("a missing piece is asked for once and nothing is drawn out of order", () => {
  const { drawn, ask, order: o } = order();
  o.attached(0);
  o.take(output(1));
  o.take(output(3));
  o.take(output(4));
  expect(drawn).toEqual(["1"]);
  expect(ask).toHaveBeenCalledTimes(1);
  o.attached(3);
  expect(drawn).toEqual(["1", "4"]);
});

test("what is held while attaching stays small", () => {
  const { drawn, ask, order: o } = order();
  for (let seq = 1; seq <= 40; seq++) o.take(output(seq, "x".repeat(65_536)));
  o.attached(2);
  expect(drawn).toEqual([]);
  expect(ask).toHaveBeenCalledTimes(1);
});

test("keys go out one call at a time and in order", async () => {
  const calls: string[] = [], answers: Array<() => void> = [];
  const send = inTurn<string>(data => { calls.push(data); return new Promise(done => answers.push(() => done(undefined))); }, (a, b) => a + b);
  for (const key of "hello") send(key);
  expect(calls).toEqual(["h"]);
  answers.shift()!();
  await settle();
  expect(calls).toEqual(["h", "ello"]);
  answers.shift()!();
  await settle();
  expect(calls).toHaveLength(2);
});

test("a call that fails does not stop the ones after it", async () => {
  const send = vi.fn().mockRejectedValueOnce(new Error("gone")).mockResolvedValue(undefined);
  const say = inTurn<string>(send, (a, b) => a + b);
  say("a");
  say("b");
  await settle();
  expect(send.mock.calls.map(call => call[0])).toEqual(["a", "b"]);
});

test("answers to old questions never reach the program, answers to new ones do", () => {
  const { view: v, term, options } = view();
  v.replay("$ \x1b[6n", false);
  term.data("\x1b[1;1R");
  expect(options.onInput).not.toHaveBeenCalled();
  term.drain();
  term.data("a");
  expect(options.onInput).toHaveBeenCalledWith("a");
  const second = view();
  second.view.replay("\x1b[6n", true);
  second.term.data("\x1b[1;1R");
  expect(second.options.onInput).toHaveBeenCalledWith("\x1b[1;1R");
});

test("a key pressed while kept output is drawn reaches the program", () => {
  const { view: v, term, options } = view();
  v.replay("y\r\n".repeat(80_000), false);
  for (const answer of ["\x1b[?1;2c", "\x1b[>0;276;0c", "\x1b[0n", "\x1b[?2026;2$y", "\x1b[I", "\x1b]11;rgb:0000/0000/0000\x1b\\", "\x1bP1$r0m\x1b\\"]) term.data(answer);
  expect(options.onInput).not.toHaveBeenCalled();
  const keys = ["\x03", "y", "\x1b", "\x1b[A", "\x1bOA", "\x1b[1;5C", "\x1b[3~", "\x1b\x7f", "\x1b[200~pasted\x1b[201~", "\x1b[<0;3;4M"];
  for (const key of keys) term.data(key);
  expect(options.onInput.mock.calls.flat()).toEqual(keys);
});

test("a program that never got its first answer gets it when the window opens again", () => {
  const { view: v, term, options } = view();
  v.replay("\x1b[?2004h\x1b]0;codex\x07\x1b[6n\x1b[c", false);
  term.data("\x1b[1;1R");
  expect(options.onInput).toHaveBeenCalledWith("\x1b[1;1R");
});

test("the program hears of a new size once the window has settled, and only if it changed", () => {
  const { view: v, options } = view();
  v.started({ cols: 100, rows: 30 });
  observe();
  vi.advanceTimersByTime(100);
  expect(options.onResize).not.toHaveBeenCalled();
  for (let i = 0; i < 5; i++) { grid = [60 + i, 20]; observe(); vi.advanceTimersByTime(20); }
  vi.advanceTimersByTime(100);
  expect(options.onResize.mock.calls).toEqual([[{ cols: 64, rows: 20 }]]);
});

test("a flood is skipped, and read again once xterm has caught up", () => {
  const { view: v, term, options } = view();
  for (let i = 0; i < 100; i++) v.write("x".repeat(65_536));
  expect(term.buffer.length).toBeLessThan(35);
  expect(options.onSkipped).not.toHaveBeenCalled();
  term.drain();
  expect(options.onSkipped).toHaveBeenCalledTimes(1);
  v.write("after");
  expect(term.buffer[term.buffer.length - 1]).toBe("after");
});

test("a link opens only with Cmd held, and only on the web", () => {
  const { options } = view();
  xterm.links!({ metaKey: false }, "https://keebye.com");
  xterm.links!({ metaKey: true }, "file:///etc/passwd");
  xterm.links!({ metaKey: true }, "javascript:alert(1)");
  expect(options.onLink).not.toHaveBeenCalled();
  expect(options.onLinkPress).toHaveBeenCalledTimes(1);
  xterm.links!({ metaKey: true }, "https://keebye.com");
  expect(options.onLink).toHaveBeenCalledWith("https://keebye.com");
});

test("a link says where it leads, whatever words a program has put over it", () => {
  const { view: v, term } = view(), screen = document.createElement("div"), tip = () => v.host.querySelector<HTMLElement>("[data-hover]");
  screen.className = "xterm-screen";
  v.host.append(screen);
  // Ten lines have gone out at the top.
  term.buffer = { active: { viewportY: 10 } };
  for (const link of [term.options.linkHandler, xterm.hovers]) {
    link.hover({}, "https://other.example/sign-in", { start: { x: 9, y: 13 }, end: { x: 16, y: 13 } });
    expect(tip()!.dataset.hover).toBe("Opens https://other.example/sign-in");
    expect([tip()!.style.left, tip()!.style.width, tip()!.style.top]).toEqual(["10%", "10%", `${2 / 24 * 100}%`]);
    link.leave();
    expect(tip()).toBeNull();
  }
});

test("an address ends where the sentence around it goes on, in every script", () => {
  view();
  const found = (text: string) => [...text.matchAll(new RegExp(xterm.hovers.urlRegex, "g"))].map(([url]) => url.replace("https://example.com/", ""));
  expect(found("詳しくは https://example.com/a。をご覧ください。（https://example.com/b）と「https://example.com/c」 انظر https://example.com/d، ثم")).toEqual(["a", "b", "c", "d"]);
  expect(found("See https://example.com/x?y=1&z=[2], (https://example.com/a-b_c~d#e) and https://example.com/日本語.")).toEqual(["x?y=1&z=[2", "a-b_c~d#e", "日本語"]);
});

test("on Windows Ctrl opens links, and Ctrl+Shift+C and V copy and paste", () => {
  windows();
  const writeText = vi.fn().mockResolvedValue(undefined);
  Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
  const { term, options } = view();
  const press = (key: string, more = {}) => {
    const event = { type: "keydown", key, ctrlKey: true, shiftKey: true, altKey: false, preventDefault: vi.fn(), ...more };
    return { passed: term.keys(event), prevented: event.preventDefault.mock.calls.length > 0 };
  };
  xterm.links!({ ctrlKey: true }, "https://keebye.com");
  expect(options.onLink).toHaveBeenCalled();
  expect(press("C")).toEqual({ passed: false, prevented: true });
  expect(writeText).toHaveBeenCalledWith("picked text");
  expect(press("V")).toEqual({ passed: false, prevented: false });
  expect(press("c", { shiftKey: false }).passed).toBe(true);
});
