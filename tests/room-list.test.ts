// @vitest-environment jsdom
import { beforeEach, expect, test, vi } from "vitest";
vi.mock("@xterm/xterm", async () => ({ Terminal: (await import("./fake-xterm")).FakeTerm }));
vi.mock("@xterm/addon-fit", () => ({ FitAddon: class {} }));
vi.mock("@xterm/addon-web-links", () => ({ WebLinksAddon: class {} }));
import { wireList, type RunList } from "../src/room-list";
import type { Run } from "../src/room-state";

const run = (key: string, state: Run["state"], over: Partial<Run> = {}): Run => ({
  key, kind: "terminal", id: key, name: key, project: "app", crew: null, agent: "claude", state, line: "", ...over,
});
let box: HTMLElement, list: RunList, opened: string[], lost: number;
const rows = () => [...box.querySelectorAll<HTMLButtonElement>("button.run")];
const names = () => rows().map(row => row.dataset.run);
const key = (name: string) => { const event = new KeyboardEvent("keydown", { key: name, bubbles: true, cancelable: true }); document.activeElement!.dispatchEvent(event); return event.defaultPrevented; };
beforeEach(() => {
  vi.useFakeTimers({ now: 0 });
  document.body.innerHTML = '<nav id="runs"></nav>';
  box = document.getElementById("runs")!; opened = []; lost = 0;
  list = wireList(box, { open: one => opened.push(one.key), lost: () => { lost++; } });
});

test("runs stand under what they need, and a row says it all to a screen reader", () => {
  list.draw([run("a", "working", { line: "Writing the test" }), run("b", "needs_you", { line: "Which one?" })], "a");
  expect([...box.querySelectorAll("section")].map(part => part.dataset.state)).toEqual(["needs_you", "working"]);
  expect(rows()[0].getAttribute("aria-label")).toBe("b in app. Needs you: Which one?");
  expect(rows()[1].getAttribute("aria-current")).toBe("true");
  expect(rows().every(row => row.dataset.hover)).toBe(true);
  rows()[0].click();
  expect(opened).toEqual(["b"]);
});

test("a row that changes its place is the same button, with the keyboard still on it", () => {
  list.draw([run("a", "working"), run("b", "working")], null);
  const b = rows()[1]; b.focus();
  list.draw([run("a", "working"), run("b", "ready")], null);
  expect(names()).toEqual(["b", "a"]);
  expect(rows()[0]).toBe(b);
  expect(document.activeElement).toBe(b);
  // The order of the answer does not move rows about.
  list.draw([run("b", "working"), run("a", "working")], null);
  expect(names()).toEqual(["a", "b"]);
});

test("when a row goes away under the keyboard, the next one has it, and after the last the owner decides", () => {
  list.draw([run("a", "working"), run("b", "working"), run("c", "working")], null);
  rows()[1].focus();
  list.draw([run("a", "working"), run("c", "working")], null);
  expect((document.activeElement as HTMLElement).dataset.run).toBe("c");
  list.draw([run("a", "working")], null);
  expect((document.activeElement as HTMLElement).dataset.run).toBe("a");
  list.draw([], null);
  expect(lost).toBe(1);
  expect(box.children).toHaveLength(0);
});

test("Tab reaches the row in use, and the arrows go through all states", () => {
  list.draw([run("a", "needs_you"), run("b", "working"), run("c", "resting")], "b");
  expect(rows().map(row => row.tabIndex)).toEqual([-1, 0, -1]);
  expect(list.focus()).toBe(true);
  expect(key("ArrowDown")).toBe(true);
  expect((document.activeElement as HTMLElement).dataset.run).toBe("c");
  key("ArrowDown"); key("Home");
  expect((document.activeElement as HTMLElement).dataset.run).toBe("a");
  expect(rows().map(row => row.tabIndex)).toEqual([0, -1, -1]);
  key("End");
  expect((document.activeElement as HTMLElement).dataset.run).toBe("c");
});

test("the sentence of a working run stays long enough to be read", () => {
  const says = () => box.querySelector(".run-line")!.textContent;
  list.draw([run("a", "working", { line: "Reading" })], null);
  vi.setSystemTime(5_000);
  list.draw([run("a", "working", { line: "Editing" })], null);
  expect(says()).toBe("Reading");
  vi.setSystemTime(16_000);
  list.draw([run("a", "working", { line: "Editing" })], null);
  expect(says()).toBe("Editing");
});

test("a member of the crew stands in its row as its figure", () => {
  list.draw([run("a", "working", { crew: "reader" })], null);
  const figure = box.querySelector<HTMLElement>(".figure")!;
  expect([figure.dataset.figure, figure.dataset.size, figure.dataset.state]).toEqual(["reader", "row", "working"]);
  list.draw([run("a", "ready", { crew: "reader" })], null);
  expect(box.querySelector(".figure")).toBe(figure);
  expect(figure.dataset.state).toBe("ready");
});

test.each([true, false])("rows make room when one is added, with motion allowed: %s", allowed => {
  vi.stubGlobal("matchMedia", (query: string) => ({ matches: query.includes("no-preference") === allowed, addEventListener: () => {} }));
  const moves: string[] = [];
  const measure = vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) { return { top: rows().indexOf(this as HTMLButtonElement) * 100 } as DOMRect; });
  Element.prototype.animate = function (this: HTMLElement, frames: Keyframe[]) { moves.push(`${this.dataset.run} ${frames[0].transform ?? "opacity"}`); } as unknown as Element["animate"];
  try {
    list.draw([run("a", "ready"), run("b", "ready")], null);
    moves.length = 0;
    list.draw([run("a", "ready"), run("b", "ready"), run("new", "needs_you")], null);
    expect(names()).toEqual(["new", "a", "b"]);
    expect(moves).toEqual(allowed ? ["new opacity", "a translateY(-100px)", "b translateY(-100px)"] : []);
  } finally { measure.mockRestore(); delete (Element.prototype as { animate?: unknown }).animate; vi.unstubAllGlobals(); }
});
