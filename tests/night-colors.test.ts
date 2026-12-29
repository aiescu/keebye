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
test("the word Pro can be read on the line that is chosen in What else you can do", () => {
  const [, tint, alpha] = /--accent-soft: #([0-9a-f]{6})([0-9a-f]{2});/.exec(theme)!, share = parseInt(alpha, 16) / 255;
  const part = (hex: string, i: number) => parseInt(hex.slice(i, i + 2), 16);
  const chosen = [0, 2, 4].map(i => Math.round(part(tint, i) * share + part(color("card"), i) * (1 - share)).toString(16).padStart(2, "0")).join("");
  const [, text] = /aria-selected="true"\] \.feature-pro \{ color: var\(--(\w+)\)/.exec(readFileSync("src/features.css", "utf8"))!;
  expect((light(color(text)) + .05) / (light(chosen) + .05)).toBeGreaterThanOrEqual(4.5);
});

const ratio = (text: string, ground: number[]) => (light(text) + .05) / (light(ground.map(part => Math.round(part * 255).toString(16).padStart(2, "0")).join("")) + .05);
/* What a browser paints: the gradients of a background at one point of a box. Points are shares of its sides. */
const split = (text: string) => text.split(/,(?![^(]*\))/).map(part => part.trim());
function paint(background: string, [w, h]: number[], [px, py]: number[]): number[] {
  const x = px * w, y = py * h;
  return split(background).reverse().reduce((under, layer) => {
    const [, kind, inner] = /^(radial|linear)-gradient\((.*)\)$/s.exec(layer)!, parts = split(inner);
    let at: number;
    if (kind === "radial") {
      const [rx, ry, cx, cy] = parts.shift()!.match(/-?[\d.]+(?=%)/g)!.map(n => Number(n) / 100);
      at = Math.hypot((x - cx * w) / (rx * w), (y - cy * h) / (ry * h));
    } else {
      const angle = (/^\d+deg$/.test(parts[0]) ? parseInt(parts.shift()!) : 180) * Math.PI / 180, dx = Math.sin(angle), dy = -Math.cos(angle);
      at = .5 + ((x - w / 2) * dx + (y - h / 2) * dy) / (Math.abs(w * dx) + Math.abs(h * dy));
    }
    const stops = parts.map((stop, i) => {
      const [name, place] = stop.split(" "), hex = name === "transparent" ? "00000000" : name.slice(1).padEnd(8, "f");
      const [r, g, b, a] = hex.match(/../g)!.map(n => parseInt(n, 16) / 255);
      return { at: place ? parseFloat(place) / 100 : i / (parts.length - 1), rgba: [r * a, g * a, b * a, a] };
    });
    const next = stops.findIndex(stop => stop.at >= at), to = stops[next < 0 ? stops.length - 1 : next], from = next > 0 ? stops[next - 1] : to;
    const share = to === from ? 0 : (at - from.at) / (to.at - from.at), over = from.rgba.map((part, i) => part + (to.rgba[i] - part) * share);
    return under.map((part, i) => over[i] + part * (1 - over[3]));
  }, [0, 0, 0]);
}
/* Where the words end that lie closest to the light, measured in the app at the width of the window named here. */
const [themeNight, themeDay] = readFileSync("src/theme.css", "utf8").split("@media (prefers-color-scheme: light)");
const [dayVeil, narrowVeil, nightVeil] = [...readFileSync("src/account.css", "utf8").matchAll(/--veil: ([^;]+);/g)].map(match => match[1]);
const [inviteVeil, ...others] = [...readFileSync("src/refer.css", "utf8").matchAll(/\.invite-sky \{[^}]*background: ([^;]+), var\(--sky\);/g)].map(match => match[1]);
test.each([
  ["Account at 460, night", themeNight, narrowVeil, [354, 304], [[.84, .59], [.57, .92]]],
  ["Account at 720, night", themeNight, nightVeil, [460, 232], [[.46, .86]]],
  ["Account at 860, night", themeNight, nightVeil, [600, 232], [[.5, .92], [.85, .47]]],
  ["Account at 1000, night", themeNight, nightVeil, [740, 232], [[.41, .92]]],
  ["Account at 460, day", themeDay, narrowVeil, [354, 304], [[.84, .59], [.57, .92]]],
  ["Account at 720, day", themeDay, dayVeil, [460, 232], [[.46, .86]]],
  ["Account at 860, day", themeDay, dayVeil, [600, 232], [[.5, .92], [.85, .47]]],
  ["Invite friends at 720, night", themeNight, inviteVeil, [185, 368], [[.82, .5]]],
  ["Invite friends at 1000, night", themeNight, inviteVeil, [301, 368], [[.78, .61]]],
  ["Invite friends at 1000, day", themeDay, inviteVeil, [301, 368], [[.78, .61]]],
])("the small words on the sky of %s can be read", (_, half, veil, size, points) => {
  const value = (name: string) => new RegExp(`--${name}: ([^;]+);`).exec(half)![1];
  for (const point of points) expect(ratio(value("sky-text").slice(1), paint(`${veil}, ${value("sky")}`, size, point)), String(point)).toBeGreaterThanOrEqual(4.5);
});
test("the address on Invite friends can be read at night, and no other sky takes the place of the darkened one", () => {
  const sky = /--sky: ([^;]+);/.exec(themeNight)![1];
  for (const [size, point] of [[[185, 368], [.7, .84]], [[301, 368], [.43, .93]]]) expect(ratio("ffffff", paint(`${inviteVeil}, ${sky}`, size, point))).toBeGreaterThanOrEqual(4.5);
  expect(others).toEqual([]);
  for (const file of ["account.css", "refer.css"]) expect(readFileSync(`src/${file}`, "utf8")).not.toContain("background: var(--sky)");
});
