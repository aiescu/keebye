// @vitest-environment jsdom
import { expect, test } from "vitest";
import { barLengths, drawRibbon } from "../src/ribbon";

test("bars grow with their value, the largest fills the height and silence has no length", () => {
  const lengths = barLengths([0, 1, 50, 100], 6, 60);
  expect(lengths[0]).toBe(0);
  expect(lengths[1]).toBeGreaterThan(6); expect(lengths[1]).toBeLessThan(lengths[2]);
  expect(lengths[3]).toBe(60);
  expect(barLengths([0, 0], 6, 60)).toEqual([0, 0]);
  expect(barLengths([], 6, 60)).toEqual([]);
});

test("the drawing keeps to its frame, is silent for a screen reader and can be drawn twice on one page", () => {
  const hosts = [document.createElement("div"), document.createElement("div")];
  for (const host of hosts) drawRibbon(host, [0, 3, 9], { width: 300, height: 60, weight: 4 });
  const svg = hosts[0].querySelector("svg")!;
  expect(svg.getAttribute("aria-hidden")).toBe("true");
  expect([...svg.querySelectorAll("line")].map(line => line.getAttribute("class"))).toEqual(["ribbon-dot", "ribbon-bar", "ribbon-bar"]);
  for (const line of svg.querySelectorAll("line")) {
    for (const side of ["y1", "y2"]) { const y = Number(line.getAttribute(side)); expect(y).toBeGreaterThanOrEqual(0); expect(y).toBeLessThanOrEqual(60); }
  }
  const ids = hosts.map(host => host.querySelector("linearGradient")!.id);
  expect(ids[0]).not.toBe(ids[1]);
  expect(hosts[1].querySelector("g")!.getAttribute("stroke")).toBe(`url(#${ids[1]})`);
  drawRibbon(hosts[0], [1], { width: 300, height: 60, weight: 4 });
  expect(hosts[0].children).toHaveLength(1);
});
