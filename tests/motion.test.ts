// @vitest-environment jsdom
import { afterEach, expect, test, vi } from "vitest";
import { countUp, splitWords } from "../src/motion";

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
