// @vitest-environment jsdom
import { beforeEach, expect, test } from "vitest";
import { wireSpotlight } from "../src/spotlight";

beforeEach(() => {
  document.body.innerHTML = `<div class="spot" id="card"><button id="inner">x</button></div><div id="outside"></div>`;
  const card = document.getElementById("card")!;
  card.getBoundingClientRect = () => ({ left: 100, top: 50, width: 200, height: 80, right: 300, bottom: 130, x: 100, y: 50, toJSON() {} });
});

const move = (target: Element, x: number, y: number) =>
  target.dispatchEvent(new MouseEvent("pointermove", { bubbles: true, clientX: x, clientY: y }));

test("a pointer over a spotlight card lights it at the pointer, relative to the card", () => {
  wireSpotlight(document);
  const card = document.getElementById("card")!;
  move(document.getElementById("inner")!, 160, 90);
  expect(card.style.getPropertyValue("--spot-x")).toBe("60px");
  expect(card.style.getPropertyValue("--spot-y")).toBe("40px");
  expect(card.dataset.spot).toBe("on");
});

test("leaving the card puts the light out", () => {
  wireSpotlight(document);
  const card = document.getElementById("card")!;
  move(card, 120, 60);
  move(document.getElementById("outside")!, 0, 0);
  expect(card.dataset.spot).toBeUndefined();
});

test("wiring twice adds one listener", () => {
  wireSpotlight(document); wireSpotlight(document);
  const card = document.getElementById("card")!;
  let writes = 0;
  const set = card.style.setProperty.bind(card.style);
  card.style.setProperty = (...args: Parameters<typeof set>) => { writes++; set(...args); };
  move(card, 120, 60);
  expect(writes).toBe(2);
});
