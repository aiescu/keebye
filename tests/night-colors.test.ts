import { readFileSync } from "node:fs";
import { expect, test } from "vitest";

const theme = readFileSync("src/theme.css", "utf8").split("@media (prefers-color-scheme: light)")[0];
const color = (name: string) => new RegExp(`--${name}: #([0-9a-f]{6});`).exec(theme)![1];
const light = (hex: string) => hex.match(/../g)!.map(part => parseInt(part, 16) / 255)
  .map(part => part <= .04045 ? part / 12.92 : ((part + .055) / 1.055) ** 2.4)
  .reduce((sum, part, i) => sum + part * [.2126, .7152, .0722][i], 0);
const contrast = (a: string, b: string) => {
  const [low, high] = [light(color(a)), light(color(b))].sort((x, y) => x - y);
  return (high + .05) / (low + .05);
};

test.each(["ink", "muted", "faint", "accent", "teal", "amber", "error", "success"])("%s text can be read on every night surface", text => {
  for (const surface of ["window", "bg", "card", "raised"]) expect(contrast(text, surface), surface).toBeGreaterThanOrEqual(4.5);
});
test("text on a filled button or badge can be read at night", () => {
  expect(contrast("accent-ink", "accent")).toBeGreaterThanOrEqual(4.5);
  expect(contrast("accent-ink", "accent-strong")).toBeGreaterThanOrEqual(4.5);
  expect(contrast("amber-ink", "amber")).toBeGreaterThanOrEqual(4.5);
});
test("the edge of a field and a switch that is off can be seen at night", () => {
  for (const surface of ["bg", "card", "field"]) expect(contrast("field-line", surface), surface).toBeGreaterThanOrEqual(3);
  for (const surface of ["bg", "card"]) expect(contrast("track", surface), surface).toBeGreaterThanOrEqual(3);
});
test("quiet text can be read on the sky of the first page of the Factory, at night and by day", () => {
  const [night, day] = readFileSync("src/theme.css", "utf8").split("@media (prefers-color-scheme: light)");
  for (const half of [night, day]) {
    const value = (name: string) => new RegExp(`--${name}: ([^;]+);`).exec(half)![1];
    const text = light(value("sky-text").slice(1)), stops = value("sky-wide").split("linear-gradient(")[1].match(/[0-9a-f]{6}/g)!;
    expect(stops.length).toBeGreaterThan(2);
    for (const stop of stops) expect((text + .05) / (light(stop) + .05), stop).toBeGreaterThanOrEqual(4.5);
  }
});
