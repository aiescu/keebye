// @vitest-environment jsdom
import { afterEach, expect, test, vi } from "vitest";
import { countChange, countUp, glide, splitWords, wireThemeChange } from "../src/motion";

afterEach(() => { vi.unstubAllGlobals(); document.body.innerHTML = ""; });

const motionAllowed = (allowed: boolean) =>
  vi.stubGlobal("matchMedia", (query: string) => ({ matches: query.includes("no-preference") ? allowed : !allowed, media: query }));

test("splitWords wraps every word for the rise-in, keeps the text and the italic accent", () => {
  document.body.innerHTML = `<h1>Which languages do <em>you speak?</em></h1>`;
  const h1 = document.querySelector("h1")!;
  splitWords(h1);
  expect(h1.textContent).toBe("Which languages do you speak?");
  const words = [...h1.querySelectorAll<HTMLElement>(".w")];
  expect(words.map(word => word.textContent)).toEqual(["Which", "languages", "do", "you", "speak?"]);
  expect(words.map(word => word.style.getPropertyValue("--i"))).toEqual(["0", "1", "2", "3", "4"]);
  expect(h1.querySelector("em")!.textContent).toBe("you speak?");
  expect(h1.querySelectorAll("em .w")).toHaveLength(2);
  splitWords(h1);
  expect(h1.querySelectorAll(".w")).toHaveLength(5);
});

test("countUp writes the final value at once when motion is reduced or unknown", () => {
  document.body.innerHTML = `<dd id="n"></dd>`;
  const node = document.getElementById("n")!;
  countUp(node, 12345, n => n.toLocaleString());
  expect(node.textContent).toBe((12345).toLocaleString());
  motionAllowed(false);
  countUp(node, 7, String);
  expect(node.textContent).toBe("7");
});

test("countUp climbs to the value over frames, and a newer count wins", () => {
  motionAllowed(true);
  const frames: FrameRequestCallback[] = [];
  vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => frames.push(callback));
  vi.stubGlobal("cancelAnimationFrame", () => {});
  document.body.innerHTML = `<dd id="n"></dd>`;
  const node = document.getElementById("n")!;
  countUp(node, 1000, String, 600);
  frames.shift()!(0);
  frames.shift()!(300);
  const middle = Number(node.textContent);
  expect(middle).toBeGreaterThan(0);
  expect(middle).toBeLessThan(1000);
  countUp(node, 50, String, 600);
  // The older animation's pending frame must not overwrite the newer count.
  frames.shift()!(400);
  frames.shift()!(400);
  frames.shift()!(1200);
  while (frames.length) frames.shift()!(5000);
  expect(node.textContent).toBe("50");
});

test("a number stands still when it is shown again, and counts only what was added", () => {
  motionAllowed(true);
  const frames: FrameRequestCallback[] = [];
  vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => frames.push(callback));
  document.body.innerHTML = `<dd id="n">—</dd>`;
  const node = document.getElementById("n")!;
  countChange(node, 9000);
  expect(node.textContent).toBe((9000).toLocaleString());
  countChange(node, 9000);
  expect(frames).toHaveLength(0);
  countChange(node, 9040);
  expect(node.textContent).toBe((9000).toLocaleString());
  frames.shift()!(0); frames.shift()!(110);
  expect(Number(node.textContent!.replace(/\D/g, ""))).toBeGreaterThan(9000);
  frames.shift()!(220);
  expect(node.textContent).toBe((9040).toLocaleString());
  expect(frames).toHaveLength(0);
  countChange(node, null);
  expect(node.textContent).toBe("—");
});

test("rows glide to their new place and a new one fades in, but only where someone can see it", () => {
  motionAllowed(true);
  document.body.innerHTML = `<ul id="list"></ul>`;
  const list = document.getElementById("list")!, moves: string[] = [];
  const row = (id: string) => {
    const li = document.createElement("li"); li.dataset.id = id;
    li.getBoundingClientRect = () => ({ top: [...list.children].indexOf(li) * 100 }) as DOMRect;
    li.animate = ((frames: Keyframe[]) => { moves.push(`${id} ${frames[0].transform ?? "opacity " + frames[0].opacity}`); }) as unknown as Element["animate"];
    return li;
  };
  const show = (...ids: string[]) => { const settle = glide(() => list.children); list.replaceChildren(...ids.map(row)); settle(); return moves.splice(0); };
  // They come with their page, which has its own movement.
  expect(show("b", "c")).toEqual([]);
  expect(show("a", "b", "c")).toEqual(["a opacity 0", "b translateY(-100px)", "c translateY(-100px)"]);
  expect(show("a", "c")).toEqual(["c translateY(100px)"]);
  expect(show("a", "c")).toEqual([]);
  // The window is 768 px high here.
  const long = Array.from({ length: 12 }, (_, i) => `r${i}`);
  show(...long);
  expect(show("new", ...long)).toEqual(["new opacity 0", ...long.slice(0, 8).map(id => `${id} translateY(-100px)`)]);
  motionAllowed(false);
  expect(show("a")).toEqual([]);
  expect(show("b", "a")).toEqual([]);
});

test("day and night change all colors in one step", () => {
  const frames: FrameRequestCallback[] = [];
  let change = () => {};
  vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => frames.push(callback));
  vi.stubGlobal("matchMedia", (query: string) => ({ matches: false, addEventListener: (_: string, run: () => void) => { if (query.includes("color-scheme")) change = run; } }));
  wireThemeChange();
  const root = document.documentElement;
  expect(root.hasAttribute("data-theme-moving")).toBe(false);
  change();
  expect(root.hasAttribute("data-theme-moving")).toBe(true);
  frames.shift()!(0);
  expect(root.hasAttribute("data-theme-moving")).toBe(true);
  frames.shift()!(16);
  expect(root.hasAttribute("data-theme-moving")).toBe(false);
});
