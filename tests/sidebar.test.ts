import { readFileSync } from "node:fs";
import { expect, test } from "vitest";

const css = readFileSync("src/settings.css", "utf8");
/** The declarations of a selector, as written at the start of a line and outside of any media query. */
const block = (selector: string) => css.split("\n").filter(line => line.startsWith(`${selector} {`)).map(line => line.slice(line.indexOf("{") + 1, line.lastIndexOf("}"))).join(";");
const value = (selector: string, name: string) => new RegExp(`(?:^|[;\\s])${name}: ([^;]+)`).exec(block(selector))?.[1].trim() ?? "";
/** A length in px, or one of the four of a padding: top, right, bottom, left. */
const px = (selector: string, name: string, side = 0) => { const parts = value(selector, name).split(" "); return parseFloat(parts[side] ?? parts[1] ?? parts[0]); };
const FOLDED = 'body[data-collapsed="true"]';

test("every icon stands on the middle line of the folded sidebar, so folding moves none of them", () => {
  const edge = px(".sidebar-body", "padding", 1), middle = parseFloat(/data-collapsed="true"\] \.\w+ \{[^}]*?(72)px/.exec(css)![1]) / 2;
  const row = edge + px(".tabs button, .refer-open", "padding", 1) + px(".tabs button .glyph, .refer-open .glyph", "width") / 2;
  const avatar = edge + px(".sidebar-account", "padding", 3) + px(".account-avatar", "width") / 2;
  const dots = px(".window-bar", "padding", 1) + (3 * px("button.window-dot", "width") + 2 * px(".window-controls", "gap")) / 2;
  expect([row, avatar, dots]).toEqual([middle, middle, middle]);
});

test("folded, a row keeps its height, its paddings and its gaps", () => {
  const rows = css.split("\n").filter(line => line.includes(FOLDED) && /\.tabs|\.refer-open|\.sidebar-foot|\.sidebar-account|\.window-bar|\.window-controls|\.nav-label|\.account-copy/.test(line));
  for (const line of rows) expect(line).not.toMatch(/[{;\s](display|gap|height|min-height|padding|margin(-\w+)?|justify-content|align-items|flex-direction): /);
});

test("folded, the button stands past the edge and the title of the page makes room for it", () => {
  const left = px(`${FOLDED} #sidebar-toggle`, "left"), room = Number(/#context-title \{ margin-left: (\d+)px/.exec(css)![1]);
  expect(left).toBeGreaterThanOrEqual(72);
  expect(left + px(".icon-button", "width")).toBeLessThanOrEqual(72 + px(".page", "--gutter") + room);
  // Under 700px there is no button and so no room for one.
  expect(css).toContain("@media (min-width: 701px) { body[data-collapsed=\"true\"] #context-title {");
});

test("the names in the sidebar are cut by its edge and never squeezed", () => {
  for (const name of [".tabs button, .refer-open", ".sidebar-account"]) expect(block(name), name).toContain("overflow: hidden");
  expect(block(".tabs button, .refer-open")).toContain("white-space: nowrap");
  // The name of the account and its badge keep the width they have in the open sidebar.
  expect(px(".account-row", "width")).toBe(210 - 2 * px(".sidebar-body", "padding", 1) - px(".sidebar-account", "padding", 3) - px(".sidebar-account", "padding", 1));
  expect(px(".upgrade-card", "width")).toBe(210 - 2 * px(".sidebar-body", "padding", 1));
});
