import { readFileSync } from "node:fs";
import { expect, test } from "vitest";

const read = (file: string) => readFileSync(`src/${file}`, "utf8");
const rule = (css: string, selector: string) => css.split("\n").find(line => line.includes(selector) && line.includes("{")) ?? "";

test("a focused field has one frame", () => {
  const offset = Number(/outline-offset:\s*(-?[\d.]+)px/.exec(rule(read("theme.css"), "textarea:focus-visible"))![1]);
  expect(offset).toBeLessThanOrEqual(0);
});
test("every scrim covers the window's own border and has its corners", () => {
  const css = read("settings.css");
  expect(rule(css, ".modal-backdrop { position")).toContain("position: fixed");
  expect(rule(css, 'body:not([data-maximized="true"]) :is(.correction-backdrop')).toContain(".modal-backdrop");
});
test("a long address wraps on Account at every width", () => {
  const css = read("settings.css");
  const at = css.indexOf("#panel-account .set-copy { overflow-wrap: anywhere; }");
  const before = css.slice(0, at);
  expect(at).toBeGreaterThan(0);
  expect(before.split("{").length).toBe(before.split("}").length);
});
test("keycaps sit in the middle of their sentence", () => {
  const css = read("settings.css");
  for (const name of [".key-combo.compact {", "#home-factory-keys { vertical"]) expect(rule(css, name)).toContain("vertical-align: middle");
});
