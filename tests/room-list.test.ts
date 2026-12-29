// @vitest-environment jsdom
import { beforeEach, expect, test, vi } from "vitest";
vi.mock("@xterm/xterm", async () => ({ Terminal: (await import("./fake-xterm")).FakeTerm }));
vi.mock("@xterm/addon-fit", () => ({ FitAddon: class {} }));
vi.mock("@xterm/addon-web-links", () => ({ WebLinksAddon: class {} }));
import { wireList, type RunList } from "../src/room-list";
import type { Run } from "../src/room-state";

const run = (key: string, state: Run["state"], over: Partial<Run> = {}): Run => ({
  key, kind: "terminal", id: key, name: key, project: "app", agent: "claude", state, line: "", ...over,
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

test("where the list is only marks, the keyboard passes by the rows that are not there", () => {
  const talk = (key: string, state: Run["state"]) => run("chat:" + key, state, { kind: "chat", agent: null });
  const all = (b: Run["state"]) => [talk("a", "working"), talk("b", b), talk("c", "resting"), run("d", "working")];
  const at = () => (document.activeElement as HTMLElement).dataset.run;
  list.draw(all("working"), "d");
  rows()[2].focus();
  // The window gets narrower: a chat at rest shows only in the whole list.
  document.head.innerHTML = '<style>.run[data-state="resting"] { display: none; }</style>';
  list.draw(all("working"), "d");
  expect(rows().map(row => row.tabIndex)).toEqual([-1, -1, -1, 0]);
  expect(at()).toBe("d");
  key("Home");
  expect(at()).toBe("chat:a");
  key("ArrowDown");
  expect(at()).toBe("chat:b");
  // It comes to rest under the keyboard.
  list.draw(all("resting"), "d");
  expect(at()).toBe("d");
  key("ArrowUp");
  expect(at()).toBe("chat:a");
  document.head.replaceChildren();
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

const chat = (n: number, state: Run["state"] = "resting") => run("chat:" + n, state, { kind: "chat", name: "Chat " + n, project: "" });

test("the chats stand above everything else, the newest first as they come", () => {
  list.draw([chat(2, "working"), chat(1), run("a", "needs_you")], "chat:1");
  expect([...box.querySelectorAll("h2")].map(head => head.textContent)).toEqual(["Chats", "Needs you"]);
  expect(names()).toEqual(["chat:2", "chat:1", "a"]);
  expect(rows()[0].getAttribute("aria-label")).toBe("Chat 2. Working");
  expect(rows()[0].dataset.state).toBe("working");
  expect(rows()[0].querySelector<HTMLElement>(".figure")!.dataset.state).toBe("working");
  expect(rows()[1].getAttribute("aria-current")).toBe("true");
  list.draw([chat(1), chat(2)], null);
  expect(names()).toEqual(["chat:1", "chat:2"]);
});

test("of many chats the newest stand there, and every one that is at work or open", () => {
  const many = Array.from({ length: 12 }, (_, i) => chat(12 - i, i === 9 ? "needs_you" : "resting"));
  list.draw(many, "chat:1");
  expect(names()).toEqual(["chat:12", "chat:11", "chat:10", "chat:9", "chat:8", "chat:7", "chat:6", "chat:5", "chat:3", "chat:1"]);
  const more = box.querySelector<HTMLButtonElement>(".run-more")!;
  expect(more.textContent).toBe("Show 2 more");
  more.focus();
  more.click();
  expect(names()).toHaveLength(12);
  expect([more.textContent, document.activeElement]).toEqual(["Show fewer", more]);
  list.draw(many, "chat:1");
  expect(document.activeElement).toBe(more);
  expect(key("ArrowUp")).toBe(true);
  expect((document.activeElement as HTMLElement).dataset.run).toBe("chat:1");
  list.draw(many.slice(0, 5), null);
  expect(box.querySelector(".run-more")).toBeNull();
});
