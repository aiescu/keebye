import { readFileSync } from "node:fs";
import { expect, test } from "vitest";

const css = readFileSync("src/settings.css", "utf8"), theme = readFileSync("src/theme.css", "utf8");
/** The declarations of a selector, as written at the start of a line and outside of any media query. */
const block = (selector: string) => css.split(`\n${selector} {`).slice(1).map(rest => rest.slice(0, rest.indexOf("}"))).join(";");
const value = (selector: string, name: string) => new RegExp(`(?:^|[;\\s])${name}: ([^;]+)`).exec(block(selector))?.[1].trim() ?? "";
/** A length in px, or one of the four of a padding: top, right, bottom, left. */
const px = (selector: string, name: string, side = 0) => { const parts = value(selector, name).split(" "); return parseFloat(parts[side] ?? parts[1] ?? parts[0]); };
const FOLDED = 'body[data-collapsed="true"]';

test("every icon stands on the middle line of the folded sidebar, so folding moves none of them", () => {
  const edge = px(".sidebar-body", "padding", 1), middle = px(`${FOLDED} .sidebar`, "width") / 2;
  const row = edge + px(".tabs button, .refer-open", "padding", 1) + px(".tabs button .glyph, .refer-open .glyph", "width") / 2;
  const avatar = edge + px(".sidebar-account", "padding", 3) + px(".account-avatar", "width") / 2;
  const dots = px(".window-bar", "padding", 1) + (3 * px("button.window-dot", "width") + 2 * px(".window-controls", "gap")) / 2;
  expect([row, avatar, dots]).toEqual([middle, middle, middle]);
});

test("folded, a row keeps its height, its paddings and its gaps", () => {
  const rows = css.split("\n").filter(line => line.includes(FOLDED) && /\.tabs|\.refer-open|\.sidebar-foot|\.sidebar-account|\.window-bar|\.window-controls|\.nav-label|\.account-copy/.test(line));
  for (const line of rows) expect(line).not.toMatch(/[{;\s](display|gap|height|min-height|padding|margin(-\w+)?|justify-content|align-items|flex-direction): /);
});

test("the button that folds the sidebar stands still, so a second press finds it again", () => {
  // Beside it lie only parts that drag the window. A second press there would enlarge the window instead.
  expect(css.split("\n").filter(line => line.includes("#sidebar-toggle") && /[{;\s](left|right|top|margin(-\w+)?|translate|transition): /.test(line)))
    .toEqual([expect.stringMatching(/^#sidebar-toggle \{ position: absolute; left: \d+px; \}$/)]);
  const left = px("#sidebar-toggle", "left"), end = left + px(".icon-button", "width"), folded = px(`${FOLDED} .sidebar`, "width");
  // Open, it stands beside the window dots. Folded, there is no room for it there: it is past the edge, and the title makes room.
  expect(end).toBeLessThan(px(".sidebar", "width"));
  expect(left).toBeGreaterThanOrEqual(folded);
  const room = Number(/#context-title \{ margin-left: (\d+)px/.exec(css)![1]);
  expect(end).toBeLessThanOrEqual(folded + px(".page", "--gutter") + room);
  // Out there it can be seen and pressed: the sidebar does not cut it off, and the page does not lie over it.
  for (const line of css.split("\n").filter(line => /^(body\S*)? ?\.sidebar \{/.test(line))) expect(line).not.toMatch(/overflow|contain: |clip/);
  expect(Number(value(".sidebar", "z-index"))).toBeGreaterThan(0);
  // Under 700px there is no button and so no room for one.
  expect(css).toContain("@media (min-width: 701px) { body[data-collapsed=\"true\"] #context-title {");
});

test("the names in the sidebar are cut by its edge and never squeezed", () => {
  for (const name of [".tabs button, .refer-open", ".sidebar-account"]) expect(block(name), name).toContain("overflow: hidden");
  expect(block(".tabs button, .refer-open")).toContain("white-space: nowrap");
  // Nothing lets a name become narrower than its words, or ends it with dots.
  for (const line of css.split("\n").filter(line => line.includes(".nav-label"))) expect(line).not.toMatch(/[{;\s](min-width|max-width|width|flex(-\w+)?|overflow|text-overflow): /);
  // The name of the account and its badge keep the width they have in the open sidebar.
  const wide = px(".sidebar", "width");
  expect(px(".account-row", "width")).toBe(wide - 2 * px(".sidebar-body", "padding", 1) - px(".sidebar-account", "padding", 3) - px(".sidebar-account", "padding", 1));
  expect(px(".upgrade-card", "width")).toBe(wide - 2 * px(".sidebar-body", "padding", 1));
});

test("folded, the number stands in the corner of the Factory's field and leaves its icon free", () => {
  const folded = `${FOLDED} .nav-badge`, icon = px(".tabs button .glyph, .refer-open .glyph", "width");
  const row = px(`${FOLDED} .sidebar`, "width") - 2 * px(".sidebar-body", "padding", 1), end = px(".tabs button, .refer-open", "padding", 1) + icon;
  const [top, right, wide, tall, size, side] = ["top", "right", "min-width", "height", "font-size", "padding"].map(name => px(folded, name, name === "padding" ? 1 : 0));
  // One figure stands beside the icon. The field cuts what lies outside of it, so the number stays inside.
  expect(row - right - wide).toBeGreaterThanOrEqual(end);
  expect(Math.min(top, right)).toBeGreaterThanOrEqual(1);
  expect(wide).toBe(tall);
  // Two of them, each .65 of their size wide, come over a corner of it: no more than a tenth.
  const over = (end - (row - right - 2 * .65 * size - 2 * side)) * (top + tall - (px(".tabs button, .refer-open", "height") - icon) / 2);
  expect(over / icon ** 2).toBeLessThan(.1);
  expect(size).toBeGreaterThanOrEqual(10);
});

test("the mark for an update is a dot at the end of the row of Settings, and beside its icon once folded", () => {
  const tall = px(".tabs button, .refer-open", "height"), icon = px(".tabs button .glyph, .refer-open .glyph", "width");
  for (const rule of [".nav-mark", `${FOLDED} .nav-mark`]) {
    expect([px(rule, "min-width"), px(rule, "height"), value(rule, "padding")], rule).toEqual([7, 7, "0"]);
  }
  // Its middle is on the line where the middle of a number would be.
  const middle = (rule: string, side: string) => px(rule, side) + px(rule, "height") / 2;
  expect(middle(".nav-mark", "top")).toBe(tall / 2);
  expect(middle(".nav-mark", "right")).toBe(middle(".nav-badge", "right"));
  const row = px(`${FOLDED} .sidebar`, "width") - 2 * px(".sidebar-body", "padding", 1);
  const end = px(".tabs button, .refer-open", "padding", 1) + icon;
  expect(row - px(`${FOLDED} .nav-mark`, "right") - 7).toBeGreaterThanOrEqual(end);
  // Amber is for what needs the person.
  expect(value(".nav-mark", "background")).toBe("var(--accent)");
});

test("the edge of the sidebar, the page and all that goes with them move on one clock", () => {
  // The page takes what the sidebar leaves, so its text runs along with the edge.
  expect(value(".page", "grid-template-columns")).toBe("auto minmax(0, 1fr)");
  const moving = { ".sidebar": ["width"], "#context-title": ["margin-left"], ".nav-badge": ["top", "right", "min-width", "height", "padding", "font-size"] };
  for (const [name, properties] of Object.entries(moving))
    for (const property of properties) expect(value(`body[data-animate-sidebar] ${name}`, "transition").split(", "), name).toContain(`${property} var(--t-4) var(--ease-fold)`);
  const [, time] = /--t-4: (\d+)ms/.exec(theme)!, [, start, end] = /--ease-fold: cubic-bezier\([\d.]+, ([\d.]+), [\d.]+, ([\d.]+)\)/.exec(theme)!;
  expect(Number(time)).toBeGreaterThanOrEqual(260);
  expect(Number(time)).toBeLessThanOrEqual(320);
  // It starts and ends softly.
  expect([Number(start), Number(end)]).toEqual([0, 1]);
});

test("the names fade while the sidebar folds and are out of reach once it is folded", () => {
  const names = ":is(.nav-label, .account-copy, .upgrade-card, .sidebar-account .pro-badge)";
  expect(block(`${FOLDED} ${names}`)).toMatch(/opacity: 0; visibility: hidden/);
  const back = value(`body[data-animate-sidebar] ${names}`, "transition"), away = value(`body[data-animate-sidebar][data-collapsed="true"] ${names}`, "transition");
  expect(back).toMatch(/opacity \d+ms linear \d+ms, visibility 0s$/);
  // Not before they are gone.
  const [, fade, wait] = /opacity (\d+)ms linear, visibility 0s (\d+)ms$/.exec(away)!;
  expect(wait).toBe(fade);
  // And they last until the edge has come over them, about two thirds of its way.
  expect(Number(fade)).toBeGreaterThanOrEqual(Number(/--t-4: (\d+)ms/.exec(theme)![1]) * .6);
});

test("a name with a number beside it is gone before the number comes over it", () => {
  const away = value(`body[data-animate-sidebar]${FOLDED.slice(4)} .nav-label:has(+ .nav-badge:not([hidden]))`, "transition");
  const [, fade, wait] = /^opacity (\d+)ms linear, visibility 0s (\d+)ms$/.exec(away)!;
  expect(wait).toBe(fade);
  // 120 of the 300 ms have passed when the number reaches the last letter of the Factory.
  expect(Number(fade)).toBeLessThanOrEqual(120);
  // The rule finds the number right after the name.
  expect(readFileSync("settings.html", "utf8")).toMatch(/<span class="nav-label">Factory<\/span><span id="factory-badge" class="nav-badge" hidden>/);
});

test("nothing moves in the sidebar unless someone folds it", () => {
  for (const line of css.split("\n").filter(line => /transition:[^}]*(width|left|right|margin)/.test(line) && !/\bright \.|scrollbar/.test(line))) expect(line).toMatch(/^body\[data-animate-sidebar\]/);
});

/** The rules that keep the lines of a page's texts, and the elements that follow them. */
const lines = () => { const from = css.indexOf("/* Beside the folded sidebar a page is 138px wider."); return from < 0 ? "" : css.slice(from, css.indexOf("\n}\n", from)); };
const keeps = () => /\n  \[role="tabpanel"\] :is\(([^{]+)\)[^{(]*\{ margin-inline-end: var\(--spare\); \}/.exec(lines())?.[1].split(/,\s*/) ?? [];
test("the texts of Home keep their lines while the sidebar folds, so nothing under them goes up or down", () => {
  // Only above 700px does the sidebar have two widths.
  expect(lines()).toContain("@media (min-width: 701px) {");
  expect(lines()).toContain('[role="tabpanel"] { container-type: inline-size;');
  // The page beside the open sidebar: without its two gutters, the edge of the window and room for a scroll bar.
  const less = px(".sidebar", "width") + 2 * px(".page", "--gutter") + 2 + 16;
  expect(lines()).toContain(`#panel-home { --spare: max(0px, 100cqw - 100vw + ${less}px); }`);
  // A dictation, the line under the coding task, the first steps and the figures of today.
  for (const text of [".recent-text", ".first-steps li > div", ".today-stats", ".today-note", ".feature > p"]) expect(keeps()).toContain(text);
  // The blue banner is none of them. It looks as it always did.
  expect(lines()).not.toMatch(/home-head|ready-|home-greeting|home-speech/);
});
test("the scenes on Home and the pass in Account keep their arrangement while the sidebar folds", () => {
  const features = readFileSync("src/features.css", "utf8"), account = readFileSync("src/account.css", "utf8");
  // The stage grows on both sides of a scene, which keeps its width and so its lines.
  expect(/\n\.feature-stage \{([^}]*)/.exec(features)![1]).toContain("padding: 0 calc(16px + var(--spare, 0px) / 2)");
  // The list stands beside or above the stage by the window, which stays the same, and above it no name goes to another row.
  expect(features).not.toContain("@container features");
  expect(/@media \(max-width: 880px\) \{\n([^]*?)\n\}/.exec(features)![1]).toContain("padding: 8px calc(8px + var(--spare, 0px)) 0 8px");
  expect(account).not.toContain("data-collapsed");
});
test("the other pages keep their lines too, and the chips of the languages stay on theirs", () => {
  // These columns end at 880px. A page that has more room than that has nothing to spare.
  const most = px('[role="tabpanel"] > *', "max-width"), less = /100vw \+ (\d+)px/.exec(lines())![1];
  expect(lines()).toContain(`[role="tabpanel"] { container-type: inline-size; --spare: max(0px, min(${most}px, 100cqw) - min(${most}px, 100vw - ${less}px)); }`);
  for (const text of [".set-copy", ".chip-picker", ".int-copy", ".sub-hint", ".command code", ".group-list > .hint", ".snippet-list p", ".empty-note", "#account-words", "#dict-preview", ".page-head .lede", "#custom-hotkey-controls p",
    "#desktop-note", ".draft-desktop .row"]) expect(keeps()).toContain(text);
});
test("the words of the dictionary keep their columns, and only the one with the buttons takes the room the sidebar leaves", () => {
  const [, most, less, rest] = /#dict-table th:not\(:last-child\) \{ width: calc\(\(min\((\d+)px, 100vw - (\d+)px\) - (\d+)px\) \/ 2\); \}/.exec(lines())!.map(Number);
  // As wide as beside the open sidebar, less the buttons and the edge of the list.
  expect([most, less]).toEqual([px('[role="tabpanel"] > *', "max-width"), Number(/100vw \+ (\d+)px/.exec(lines())![1])]);
  expect(rest).toBe(px("th:last-child, td:last-child", "width") + 2);
  expect(lines()).toContain("#dict-table :is(th, td):last-child { width: auto; }");
});
test("Drafts keeps the arrangement it has beside the open sidebar, so nothing on it changes its place while the edge moves", () => {
  const page = readFileSync("src/factory.css", "utf8"), beside = px(".sidebar", "width") + 2 * px(".page", "--gutter") + 2;
  // A width of the page itself passes these marks while the edge moves, the width of the window does not.
  expect(page).toContain(`@media (max-width:${625 + beside}px) {`);
  expect(page).toMatch(new RegExp(`@media \\(max-width:\\d+px\\), \\(min-width:701px\\) and \\(max-width:${510 + beside}px\\) \\{`));
  // The others come only in a window that has no wide sidebar.
  for (const [, mark] of page.matchAll(/@container factory \(max-width:(\d+)px\)/g)) expect(Number(mark)).toBeLessThan(701 - beside);
  // The heading keeps its size and its lines. Of --spare 16px are there beside the open sidebar too, for the scroll bar.
  expect(page.match(/h1\.display \{[^}]*font-size:clamp\([^;]*/g)!.every(size => size.includes("(100cqi - max(0px, var(--spare, 0px) - 16px))"))).toBe(true);
  expect(keeps()).toContain(".factory-intro");
});
test("on the invitation only the paper takes the room the sidebar leaves, and its words stay on their lines", () => {
  const [, sky, paper] = /\.invite \{ display: grid; grid-template-columns: minmax\(0, (\d+)fr\) minmax\(0, (\d+)fr\);/.exec(readFileSync("src/refer.css", "utf8"))!.map(Number);
  // The sky keeps the share it has beside the open sidebar, and so its line of bars does not grow.
  expect(lines()).toContain(`[role="tabpanel"] .invite { grid-template-columns: calc((100% - var(--spare)) * ${sky} / ${sky + paper}) minmax(0, 1fr); }`);
  expect(lines()).toContain(".invite-paper { padding-inline-end: calc(14px + var(--spare)); }");
});
test("in a narrow window the banner changes its arrangement on the way and not at the click", () => {
  // It asks for the room it has. The state of the sidebar is known before anything has moved.
  expect(css.split("\n").filter(line => line.includes("data-collapsed") && /home-|ready-|keycap/.test(line))).toEqual([]);
  const from = css.indexOf("@media (min-width: 701px) and (max-width: 830px) {"), narrow = css.slice(from, css.indexOf("\n}\n", from));
  const turn = Number(/@container \(max-width: calc\(100vw - (\d+)px\)\) \{/.exec(narrow)![1]);
  const [, reach, middle] = /--near: max\(0px, (\d+)px - max\(100cqw - 100vw \+ (\d+)px, 100vw - 100cqw - \2px\)\);/.exec(narrow)!.map(Number);
  expect(middle).toBe(turn);
  // At rest it is far enough from there that nothing fades or leans, with a scroll bar that takes room and without one.
  for (const bar of [0, 17]) for (const [side, sign] of [[px(".sidebar", "width"), 1], [px(`${FOLDED} .sidebar`, "width"), -1]])
    expect(sign * (side + 2 * px(".page", "--gutter") + 2 + bar - turn), `${side} ${bar}`).toBeGreaterThanOrEqual(reach);
  // The buttons are out of sight where they change their place.
  expect(narrow).toContain(`.ready-actions { opacity: calc(1 - tan(atan2(var(--near), ${reach}px))); }`);
});

// --- Colors --------------------------------------------------------------------------------------
type Rgb = number[];
const [night, day] = theme.split("@media (prefers-color-scheme: light)");
const token = (half: string, name: string) => new RegExp(`--${name}: (#[0-9a-f]+);`).exec(half)![1];
const rgb = (hex: string): Rgb => hex.slice(1, 7).match(/../g)!.map(part => parseInt(part, 16));
/** A color on another one. Two more digits at its end say how much of it. */
const on = (hex: string, ground: Rgb): Rgb => { const much = hex.length === 9 ? parseInt(hex.slice(7), 16) / 255 : 1; return rgb(hex).map((part, i) => part * much + ground[i] * (1 - much)); };
const light = (color: Rgb) => color.map(part => part / 255).map(part => part <= .04045 ? part / 12.92 : ((part + .055) / 1.055) ** 2.4)
  .reduce((sum, part, i) => sum + part * [.2126, .7152, .0722][i], 0);
const contrast = (a: Rgb, b: Rgb) => { const [low, high] = [light(a), light(b)].sort((x, y) => x - y); return (high + .05) / (low + .05); };

test.each([["night", night], ["day", day]])("Home has a blue of its own, clearly deeper when it is the open page: %s", (_, half) => {
  const color = (name: string) => token(half, name), window = rgb(color("window"));
  expect(value("#tab-home", "background")).toBe("var(--nav-home)");
  expect(value('#tab-home:is(:hover, [aria-selected="true"]):not(:disabled)', "background")).toBe("var(--nav-home-open)");
  // The marker of the open page lies under its field.
  const rest = on(color("nav-home"), window), open = on(color("nav-home-open"), on(color("accent-soft"), window));
  for (const ground of [rest, on(color("nav-home-open"), window), open]) {
    expect(ground[2]).toBeGreaterThan(ground[0] + 25);
    expect(contrast(rgb(color("ink")), ground)).toBeGreaterThanOrEqual(4.5);
    expect(contrast(rgb(color("accent")), ground)).toBeGreaterThanOrEqual(3);
  }
  expect(contrast(rest, window)).toBeGreaterThan(1.12);
  expect(contrast(open, rest)).toBeGreaterThan(1.2);
  // Its icon is blue on every page.
  expect(value("#tab-home .glyph", "color")).toBe("var(--accent)");
});

/** What a theme writes for a name, with the names in it written out. */
const sky = (half: string, name: string): string => new RegExp(`--${name}: ([^;]+);`).exec(half)![1].replace(/var\(--([\w-]+)\)/g, (_, other) => sky(half, other));
/** The colors of the Factory's field without its first layer, the peach in the corner, away from the words. */
const underWords = (half: string) => sky(half, "nav-sky").split("-gradient(").slice(2).flatMap(layer => layer.match(/#[0-9a-f]{6}\b/g) ?? []);
/** How far two colors are apart for the eye (OKLab). At .02 to .03 two fields under each other look the same. */
const apart = (a: Rgb, b: Rgb) => {
  const lab = (color: Rgb) => {
    const [r, g, b] = color.map(part => part / 255).map(part => part <= .04045 ? part / 12.92 : ((part + .055) / 1.055) ** 2.4);
    const [l, m, s] = [.4122 * r + .5363 * g + .0515 * b, .2119 * r + .6807 * g + .1074 * b, .0883 * r + .2817 * g + .63 * b].map(Math.cbrt);
    return [.2105 * l + .7936 * m - .0041 * s, 1.978 * l - 2.4286 * m + .4506 * s, .0259 * l + .7828 * m - .8087 * s];
  };
  const [x, y] = [lab(a), lab(b)];
  return Math.hypot(...x.map((part, i) => part - y[i]));
};
test.each([["night", night], ["day", day]])("the Factory does not look like the open Home above it: %s", (_, half) => {
  const color = (name: string) => token(half, name), home = on(color("nav-home-open"), on(color("accent-soft"), rgb(color("window"))));
  // The evening inside the Factory has the blue of Home, so its button has colors of its own by night.
  for (const other of underWords(half)) expect(apart(home, rgb(other)), other).toBeGreaterThan(.08);
});

test("the Factory shows a piece of its own sky, and its name and number can be read on it", () => {
  const factory = "#open-factory", image = value(factory, "background-image");
  expect(image).toBe("var(--nav-sky)");
  // It grows and shrinks with the field, so the last light stays in its right corner.
  // One pixel more on both sides: WebKit rounds the picture, and its other end would show as a line along the edge.
  expect(value(factory, "background-size")).toMatch(/^calc\(100% \+ 1px\) /);
  expect(value(factory, "background-position")).toBe("0 calc(100% + 1px)");
  expect(value(factory, "color")).toBe("#fff");
  expect(value("#open-factory .glyph", "color")).toBe("#fff");
  expect(value("#open-factory:hover:not(:disabled)", "background-image")).toContain(image);
  for (const half of [night, day]) {
    expect(underWords(half).length).toBeGreaterThan(3);
    for (const color of underWords(half)) expect(contrast(rgb("#ffffff"), rgb(color)), color).toBeGreaterThanOrEqual(4.5);
  }
  const amber = value(factory, "--amber"), ink = value(factory, "--amber-ink");
  // The sky is dark by day too, so the number keeps the light amber of the night.
  expect([amber, ink]).toEqual([token(night, "amber"), token(night, "amber-ink")]);
  expect(contrast(rgb(amber), rgb(ink))).toBeGreaterThanOrEqual(4.5);
});
test("a Windows contrast theme draws both fields and the number with a frame, and the keyboard and the open page keep theirs", () => {
  const forced = css.split("@media (forced-colors: active) {").slice(1).join("");
  expect(forced).toContain('#tab-home:not([aria-selected="true"], :focus-visible), #open-factory:not(:focus-visible) { outline: 1px solid; outline-offset: -1px; }');
  expect(forced).toContain(".nav-badge { border: 1px solid; }");
});
