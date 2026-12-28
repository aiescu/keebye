// @vitest-environment jsdom
import { afterEach, beforeAll, beforeEach, expect, test, vi } from "vitest";
import { place, wireHover } from "../src/hover";

const box = (left: number, top: number, width: number, height: number) =>
  ({ left, top, width, height, right: left + width, bottom: top + height, x: left, y: top, toJSON: () => "" }) as DOMRect;
const el = (id: string) => document.getElementById(id)!;
const tip = () => document.getElementById("hover-text");
const text = () => tip()?.hasAttribute("data-on") ? tip()!.textContent : null;
let x = 0;
const pointer = (type: string, node: Element, more: MouseEventInit = {}) => {
  const event = new MouseEvent(type, { bubbles: true, clientX: ++x, clientY: 5, ...more });
  Object.defineProperty(event, "pointerType", { value: "mouse" });
  node.dispatchEvent(event);
};
const point = (id: string) => pointer("pointerover", el(id));
const key = (name: string) => document.dispatchEvent(new KeyboardEvent("keydown", { key: name, bubbles: true }));

beforeAll(() => {
  // jsdom lays nothing out. Everything that is connected and not hidden counts as drawn.
  Element.prototype.getClientRects = function () { return (this.closest("[hidden]") ? [] : [box(0, 0, 10, 10)]) as unknown as DOMRectList; };
  Object.defineProperty(document.documentElement, "clientWidth", { value: 1000, configurable: true });
  wireHover();
});
beforeEach(() => {
  vi.useFakeTimers();
  document.body.innerHTML = `<button id="a" data-hover="First">A</button><button id="b" title="Second">B</button><p id="plain">Text</p>
    <button id="off" data-hover="Not yet" disabled>Off</button><button id="named" aria-label="Copy" data-hover="Copy"></button>
    <button id="hinted" aria-describedby="plain" data-hover="Third">C</button><label id="card" data-hover="About the choice"><input id="choice" type="radio"></label>
    <dialog id="dialog" open><button id="inside" data-hover="In the dialog">D</button></dialog>`;
});
afterEach(() => { window.dispatchEvent(new Event("blur")); vi.useRealTimers(); });

test("the text is there at once and moves to a neighbour without going away", () => {
  point("a");
  expect(text()).toBe("First");
  pointer("pointerover", document.body);
  vi.advanceTimersByTime(60);
  expect(text()).toBe("First");
  point("b");
  expect(text()).toBe("Second");
  vi.advanceTimersByTime(500);
  expect(text()).toBe("Second");
  point("plain");
  vi.advanceTimersByTime(100);
  expect(text()).toBeNull();
});
test("a title becomes the text, so the system shows no second one", () => {
  point("b");
  expect(el("b").hasAttribute("title")).toBe(false);
  expect(el("b").dataset.hover).toBe("Second");
});
test("a text of its own beats the title, and a new title still replaces an old one", () => {
  el("a").title = "A"; point("a");
  expect(text()).toBe("First");
  expect(el("a").hasAttribute("title")).toBe(false);
  point("b"); el("b").title = "Third"; point("a"); point("b");
  expect(text()).toBe("Third");
});
test("a switch says its state and what a click does", () => {
  document.body.insertAdjacentHTML("beforeend", `<input type="checkbox" role="switch" class="switch" id="switch" checked>`);
  const input = el("switch") as HTMLInputElement;
  point("switch");
  expect(text()).toBe("On. Click to turn it off.");
  // Screen readers have said the state already.
  expect(input.hasAttribute("aria-describedby")).toBe(false);
  input.checked = false; point("a"); point("switch");
  expect(text()).toBe("Off. Click to turn it on.");
  input.disabled = true; point("a"); point("switch");
  expect(text()).toBe("Off.");
});
test("Escape, a scroll, a press and a window in the back take it away", () => {
  for (const leave of [() => key("Escape"), () => document.dispatchEvent(new Event("scroll")), () => pointer("pointerdown", el("a")), () => window.dispatchEvent(new Event("blur"))]) {
    point("b"); point("a");
    expect(text()).toBe("First");
    leave();
    expect(text()).toBeNull();
  }
});
test("a click silences its element until the pointer has left it", () => {
  point("a"); pointer("pointerdown", el("a")); pointer("pointermove", el("a"));
  expect(text()).toBeNull();
  point("b"); point("a");
  expect(text()).toBe("First");
});
test("a click that changes the text shows the answer", async () => {
  point("b"); pointer("pointerdown", el("b"));
  el("b").title = "Copied";
  await Promise.resolve();
  expect(text()).toBe("Copied");
  point("a"); pointer("pointerdown", el("a"));
  el("a").dataset.hover = "Copied too";
  await Promise.resolve();
  expect(text()).toBe("Copied too");
});
test("the keyboard shows it, a click with its focus does not", () => {
  el("a").focus();
  expect(text()).toBeNull();
  el("a").blur(); key("Tab"); el("a").focus();
  expect(text()).toBe("First");
  key("Tab"); el("choice").focus();
  expect(text()).toBe("About the choice");
  expect(el("choice").getAttribute("aria-describedby")).toBe("hover-text");
});
test("the keyboard leaves the list on Home without it, because it would cover the scene that begins", () => {
  document.body.insertAdjacentHTML("beforeend", `<div class="feature-list"><button id="line" data-hover="Plays a scene">Line</button></div>`);
  key("Tab"); el("a").focus();
  key("ArrowDown"); el("line").focus();
  expect(text()).toBeNull();
  point("line");
  expect(text()).toBe("Plays a scene");
});
test("screen readers get it as a description, next to what was there and not twice", () => {
  point("hinted");
  expect(tip()!.getAttribute("role")).toBe("tooltip");
  expect(el("hinted").getAttribute("aria-describedby")).toBe("plain hover-text");
  point("named");
  expect(el("hinted").getAttribute("aria-describedby")).toBe("plain");
  expect(el("named").hasAttribute("aria-describedby")).toBe(false);
});
test("it works for a disabled button that only its parent reports", () => {
  el("off").getBoundingClientRect = () => box(100, 0, 40, 20);
  pointer("pointerover", document.body, { clientX: 110, clientY: 10 });
  expect(text()).toBe("Not yet");
});
test("it follows an element that is added, changed, hidden or removed", async () => {
  const late = Object.assign(document.createElement("button"), { id: "late" });
  late.dataset.hover = "New";
  document.body.append(late);
  point("late");
  expect(text()).toBe("New");
  late.dataset.hover = "Newer"; await Promise.resolve();
  expect(text()).toBe("Newer");
  late.hidden = true; await Promise.resolve();
  expect(text()).toBeNull();
  late.hidden = false; point("a"); point("late"); late.remove(); await Promise.resolve();
  expect(text()).toBeNull();
});
test("in a dialog it stands inside, because the dialog covers everything else", () => {
  point("inside");
  expect(tip()!.parentElement).toBe(el("dialog"));
  point("a");
  expect(tip()!.parentElement).toBe(document.body);
});
test("it stays in the smallest window and never covers its element", () => {
  const view = { width: 460, height: 420 }, tipSize = { width: 300, height: 50 };
  for (let left = 0; left <= 440; left += 20) for (let top = 0; top <= 400; top += 20) {
    const target = box(left, top, 20, 20), at = place(target, tipSize, view, left);
    expect(at.x).toBeGreaterThanOrEqual(8); expect(at.x + 300).toBeLessThanOrEqual(452);
    expect(at.y).toBeGreaterThanOrEqual(8); expect(at.y + 50).toBeLessThanOrEqual(412);
    expect(at.y >= top + 20 || at.y + 50 <= top, `${left},${top}`).toBe(true);
  }
  expect(place(box(10, 60, 50, 40), tipSize, view, 20, 72)).toEqual({ x: 79, y: 55 });
});
test("it leaves the next control free when another side has room", () => {
  const view = { width: 1000, height: 740 }, tipSize = { width: 200, height: 30 }, target = box(400, 300, 100, 30);
  const next = (...boxes: DOMRect[]) => (at: { left: number; top: number; right: number; bottom: number }) =>
    boxes.filter(b => at.left < b.right && at.right > b.left && at.top < b.bottom && at.bottom > b.top).length;
  expect(place(target, tipSize, view, 0, undefined, next())).toEqual({ x: 350, y: 337 });
  // Shifted to one end of the element before it leaves its row.
  expect(place(target, tipSize, view, 0, undefined, next(box(300, 340, 90, 30), box(300, 260, 90, 30)))).toEqual({ x: 400, y: 337 });
  const below = box(400, 340, 100, 30), above = box(400, 260, 100, 30), right = box(510, 300, 100, 30);
  expect(place(target, tipSize, view, 0, undefined, next(below))).toEqual({ x: 350, y: 263 });
  expect(place(target, tipSize, view, 0, undefined, next(below, above))).toEqual({ x: 507, y: 300 });
  expect(place(target, tipSize, view, 0, undefined, next(below, above, right))).toEqual({ x: 193, y: 300 });
  // Nothing is free: the side that covers least, and never the element itself.
  const left = box(290, 300, 100, 30);
  expect(place(target, tipSize, view, 0, undefined, next(below, below, above, right, right, left, left))).toEqual({ x: 350, y: 263 });
  // In a full bar with tabs below it, the text rather covers a tab than the next buttons of the bar.
  expect(place(target, tipSize, view, 0, undefined, next(below, below, above, above, right, left))).toEqual({ x: 350, y: 337 });
});
test("it goes above when a button waits below, but not for one that is not drawn yet", () => {
  // The text has no size of its own here, so it gets one.
  point("plain"); point("a");
  tip()!.getBoundingClientRect = () => box(0, 0, 200, 30);
  document.body.getBoundingClientRect = () => box(0, 0, 1000, 740);
  el("a").getBoundingClientRect = () => box(400, 300, 100, 30);
  el("b").getBoundingClientRect = () => box(300, 340, 300, 30);
  point("off"); point("a");
  expect(tip()!.style.transform).toBe("translate(350px, 263px)");
  el("b").style.opacity = "0";
  point("off"); point("a");
  expect(tip()!.style.transform).toBe("translate(350px, 337px)");
});
test("on something that is still moving it stands right once the movement ends", async () => {
  // A dialog that opens carries what is fixed inside it: until the end, 0,0 is its corner and not the window's.
  let corner = 200, end = () => {};
  const finished = new Promise<void>(resolve => { end = resolve; });
  Object.defineProperty(document, "getAnimations", { value: () => [{ effect: { target: el("dialog") }, finished }], configurable: true });
  try {
    point("plain"); point("inside");
    tip()!.getBoundingClientRect = () => box(corner, corner, 200, 30);
    el("inside").getBoundingClientRect = () => box(400, 300, 100, 30);
    point("plain"); vi.advanceTimersByTime(100); point("inside");
    expect(tip()!.style.transform).toBe("translate(150px, 137px)");
    corner = 0; end(); await finished; await Promise.resolve(); await Promise.resolve();
    expect(text()).toBe("In the dialog");
    expect(tip()!.style.transform).toBe("translate(350px, 337px)");
  } finally { delete (document as unknown as Record<string, unknown>).getAnimations; }
});
test("beside the sidebar no text lies on a control that stands past its edge", () => {
  const tip = { width: 150, height: 30 }, view = { width: 1000, height: 740 };
  expect(place(box(10, 60, 52, 38), tip, view, -1, 72).x).toBe(79);
  expect(place(box(90, 14, 28, 28), tip, view, -1, 72).x).toBe(125);
});
