import { readFileSync } from "node:fs";
import { expect, test } from "vitest";

const read = (file: string) => readFileSync(`src/${file}`, "utf8");
const rule = (css: string, selector: string) => css.split("\n").find(line => line.includes(selector) && line.includes("{")) ?? "";

test("a focused field has one frame", () => {
  const offset = Number(/outline-offset:\s*(-?[\d.]+)px/.exec(rule(read("theme.css"), "textarea:focus-visible"))![1]);
  expect(offset).toBeLessThanOrEqual(0);
});
test("a task's field and its card do not both get a frame", () => {
  expect(read("tasks.css")).not.toContain(".composer:focus-within");
});
test("the text fields of all three Factory cards look the same", () => {
  expect(rule(read("tasks.css"), ".composer textarea, .task-card textarea {")).not.toContain("background");
  expect(rule(read("factory.css"), ".draft-desktop textarea, .draft-recovery textarea {")).not.toMatch(/background|border-radius/);
});
test("setup has the same switches as the app", () => {
  const app = read("settings.css"), setup = read("onboarding.css");
  const same = (theirs: string, ours: string, names: string[]) => {
    for (const name of names) {
      const value = (line: string) => new RegExp(`[{;] ${name}: ([^;}]+)`).exec(line)?.[1];
      expect(value(rule(setup, ours)), `${ours} ${name}`).toBe(value(rule(app, theirs)));
      expect(value(rule(app, theirs)), `${theirs} ${name}`).toBeDefined();
    }
  };
  same("input.switch {", ".ob-switch {", ["width", "height"]);
  same("input.switch {", ".ob-switch span {", ["background"]);
  same("input.switch::after {", ".ob-switch span::after {", ["top", "left", "width", "height", "background"]);
  same("input.switch:checked {", ".ob-switch input:checked + span {", ["background"]);
  same("input.switch:checked::after {", ".ob-switch input:checked + span::after {", ["transform", "background"]);
});
test("every scrim covers the window's own border and has its corners", () => {
  const css = read("settings.css");
  expect(rule(css, 'body:not([data-maximized="true"]) .correction-backdrop {')).toContain("border-radius: 16px");
});
test("a dictated app's hidden name leaves no speck beside its icon", () => {
  expect(rule(read("settings.css"), ".recent-app {")).toMatch(/gap: [1-9]/);
  expect(rule(read("history.css"), ".app { grid-column")).toMatch(/gap: [1-9]/);
});
test("a copied row keeps its colour for as long as its buttons stay", () => {
  const css = read("settings.css");
  for (const name of [".recent-card:is(:hover", ".recent-card:is(:hover, :has(:focus-visible, [data-copied])) .recent-actions"]) expect(rule(css, name)).toContain("[data-copied]");
});
test("the copy button shows how it went while the pointer is still on it", () => {
  // The hover rule has two names before ":hover". One name alone would lose against it.
  const css = read("settings.css");
  expect(rule(css, ".recent-actions button:hover")).toContain("color: var(--ink)");
  expect(rule(css, '.recent-actions .recent-copy[data-copied="true"]')).toContain("color: var(--accent)");
  expect(rule(css, '.recent-actions .recent-copy[data-copied="false"]')).toContain("color: var(--amber)");
});
test("the text beside a wide control keeps room for a few words in a narrow window", () => {
  const css = read("settings.css");
  expect(rule(css, ".set-row:has(#factory-modifier) {")).toContain("flex-wrap: wrap");
  expect(rule(css, ".set-row:has(#factory-modifier) .set-copy {")).toMatch(/flex-basis: [12]\d\dpx/);
  // At 760px a row is 466px wide inside, and the control and the gap need 268px of it.
  for (const row of [".set-row:has(#factory-modifier) .set-copy {", ".engine-row .set-copy, .polish-row .set-copy {"])
    expect(Number(rule(css, row).match(/flex-basis: (\d+)px/)![1]), row).toBeLessThanOrEqual(198);
});
test("a long address wraps on Account at every width", () => {
  const css = read("account.css");
  const at = css.indexOf(".pass-who span { overflow-wrap: anywhere; }");
  const before = css.slice(0, at);
  expect(at).toBeGreaterThan(0);
  expect(before.split("{").length).toBe(before.split("}").length);
});
test("keycaps sit in the middle of their sentence", () => {
  const css = read("settings.css");
  expect(rule(css, ".key-combo.compact {")).toContain("vertical-align: middle");
});
test("choosing a line on Home moves no other line, not even where the list wraps", () => {
  expect(rule(read("features.css"), '.feature-list button[aria-selected="true"] {')).not.toMatch(/font|padding|border/);
});
test("the scenes on Home get their look: a part is unseen until its beat, and nothing moves with reduced motion", () => {
  expect(read("settings.css")).toContain("@import './features.css';");
  const css = read("features.css"), moving = /@media \(prefers-reduced-motion: no-preference\) \{\n[^]*?\n\}/g;
  expect(rule(css, ".feature-stage :is([data-from], [data-to]):not([data-on], ")).toContain("opacity: 0");
  expect(css.match(moving)!.join("")).toMatch(/animation: fs-voice/);
  expect(css.replace(moving, "")).not.toMatch(/animation|transition/);
});
test("the stage on Home gets higher where its two halves stand one below the other", () => {
  const css = read("features.css"), narrow = /@media \(max-width: 546px\) \{\n([^]*?)\n\}/.exec(css)?.[1] ?? "";
  const height = (part: string) => Number(/grid-template(?:-rows)?: (\d+)px/.exec(rule(part, ".feature {"))?.[1]);
  expect(rule(narrow, ".fs-beside {")).toMatch(/grid-template: auto [\w ]+ \/ minmax\(0, \d+px\)/);
  expect(height(narrow)).toBeGreaterThan(height(css) + 40);
});
test("the pass in Account keeps its answer readable: paper for a plan that waits, the sky for one that runs", () => {
  const css = read("account.css");
  expect(rule(css, '.pass:not([data-tone="sky"]) {')).toMatch(/color: var\(--ink\); background: var\(--card\)/);
  expect(rule(css.split("@media (forced-colors: active)")[1], ".pass {")).toContain("mask: none");
});
test("the reason a snippet was refused stops above the save message", () => {
  const css = read("settings.css");
  const px = (line: string, name: string) => Number(new RegExp(`${name}: (\\d+)px`).exec(line)?.[1]);
  const bar = rule(css, ".statusbar { position");
  expect(px(bar, "bottom")).toBeGreaterThan(0);
  expect(px(rule(css, "#snippet-status {"), "scroll-margin-bottom")).toBeGreaterThan(px(bar, "bottom") + 40);
});
test("a Windows contrast theme shows a finished copy, keeps words out from under buttons and the ribbon readable", () => {
  const contrast = (file: string) => read(file).split("@media (forced-colors: active) {").slice(1).join("");
  expect(rule(contrast("icons.css"), '[data-copied="true"]')).toContain("/icons/ui/check.png");
  expect(rule(contrast("icons.css"), '[data-copied="false"]')).toContain("/icons/ui/close.png");
  expect(rule(contrast("settings.css"), ".recent-actions {")).toContain("background: Canvas !important");
  expect(rule(contrast("onboarding.css"), ".ob-voice {")).toContain("fill: CanvasText");
  expect(rule(contrast("login.css"), ".spoken {")).toContain("fill: CanvasText");
});
test("a Windows contrast theme keeps the icons, the switches and what is chosen", () => {
  const contrast = (file: string) => read(file).split("@media (forced-colors: active) {")[1] ?? "";
  expect(rule(contrast("icons.css"), ".glyph {")).toContain("background-color: CanvasText");
  expect(rule(contrast("settings.css"), "input.switch::after {")).toContain("background: CanvasText");
  expect(rule(contrast("onboarding.css"), ".ob-switch span::after {")).toContain("background: CanvasText");
  // The K of the mark is white, and so can the page be.
  expect(rule(contrast("theme.css"), ".brand::before {")).toContain("background: CanvasText");
  expect(contrast("pill.css")).toMatch(/\.mic[^{]*\{\s*forced-color-adjust: none;\s*background: CanvasText/);
  const chosen = {
    "settings.css": ['[aria-selected="true"]', '[aria-current="true"]', '[aria-pressed="true"]', "#hotkey-group label:has(:checked)"],
    "factory.css": [".draft-modes input:checked + span"],
    "onboarding.css": ['.ob-chip[aria-pressed="true"]', ".ob-mode input:checked + span"],
  };
  for (const [file, names] of Object.entries(chosen)) {
    for (const name of names) expect(rule(contrast(file), name), name).toContain("solid Highlight");
    // The keyboard is often on the chosen item. Its frame has to look different there.
    expect(rule(contrast(file), ":focus-visible"), file).toContain("double Highlight");
  }
});
test("dictated Arabic and Hebrew start at the right on a Mac too", () => {
  // WebKit pins the text in a list item to the side its list starts on.
  for (const [file, name] of [["settings.css", ".recent-text { grid-column"], ["history.css", ".text { grid-area: 1"]]) expect(rule(read(file), name)).toContain("text-align: start");
  // On Home the buttons lie over the end of the first line, never over its beginning.
  expect(rule(read("settings.css"), ".recent-text:dir(rtl)")).toContain("right: auto");
});
test("the keyboard reaches the header of History without moving the list", () => {
  const css = read("history.css");
  // A row that gets the focus needs the header's height above it. In the header itself that room moved the list,
  // and there it waits below instead, because Page Down leaves it out too.
  expect(rule(css, "html {")).toContain("scroll-padding-top: var(--bar)");
  expect(rule(css, "html:has(.bar :focus)")).toContain("scroll-padding: 0 0 var(--bar)");
  // With the wide scroll bar of Windows the header takes its second line from 660 px on.
  expect(css).toMatch(/@media \(max-width: 660px\) \{\s*html \{ --bar: 132px; \}/);
});
test("Clear all stays under the pointer while it waits for the second click", () => {
  const css = read("history.css");
  // Its longer label may narrow the search field. Only the width of the window decides whether the header has two lines.
  expect(rule(css, ".bar {")).not.toContain("flex-wrap");
  expect(rule(css, ".bar-actions {")).not.toContain("flex-wrap");
  expect(rule(css, ".bar-actions {")).toContain("min-width: 0");
  for (const name of [".bar h1 {", "#clear {"]) expect(rule(css, name)).toContain("flex: none");
  const narrow = css.slice(css.indexOf("--bar: 132px"));
  expect(rule(narrow, ".bar {")).toContain("flex-wrap: wrap");
  expect(rule(narrow, ".bar h1 {")).toContain("width: 100%");
});
test("App updates has the same room above its text as below, with and without notes", () => {
  const css = read("settings.css");
  expect(rule(css, "#update-state {")).toContain("margin: 0");
  expect(rule(css, "#update-notes:empty {")).toContain("display: none");
});
test("the notes of an update keep their lines", () => {
  expect(rule(read("settings.css"), "#update-notes {")).toContain("white-space: pre-line");
});
test("a line of the answer to What needs me? breaks instead of being cut off", () => {
  // The words of every other button stay on one line.
  const line = rule(read("terminals.css"), ".report-line {");
  expect(line).toContain("white-space: normal");
  expect(line).toContain("overflow-wrap: anywhere");
});
test("the line about changes that stay can be read on the sky, by day too", () => {
  expect(rule(read("chat.css"), '.kee:not([data-view="chat"]) .kee-forever {')).toContain("color: var(--sky-text)");
});

test("the dots of the answer to What needs me? are as light by day as by night, since its sky is dark both times", () => {
  const night = read("theme.css").split("@media (prefers-color-scheme: light)")[0], answer = rule(read("chat.css"), ".kee-report {");
  for (const name of ["amber", "success", "teal"]) expect(answer, name).toContain(`--${name}: ${new RegExp(`--${name}: (#\\w+);`).exec(night)![1]};`);
});
test("a text to copy ends right over its button", () => {
  // The space under every paragraph of an answer has two names. One name alone would lose against it.
  expect(rule(read("chat.css"), ":is(.answer, .aside) .md-words > p {")).toContain("margin: 0;");
});
test("a word of the window stands over the page and not over the list beside it", () => {
  const html = readFileSync("terminals.html", "utf8");
  expect(html.slice(html.indexOf('class="room-main"'), html.indexOf("</main>"))).toContain('id="term-notice"');
  expect(rule(read("terminals.css"), ".room-main {")).toContain("position: relative");
});

test("every dialog of the dashboard has the same corners, shadow and backdrop", () => {
  const css = read("settings.css"), correction = read("correction.css");
  const scrim = /background: #\w+;/.exec(rule(correction, ".correction::backdrop"))![0];
  expect(rule(css, "#dictation-check::backdrop {")).toContain(scrim);
  expect(rule(css, "#dictation-check::backdrop {")).toContain("backdrop-filter: none");
  for (const look of ["border-radius: var(--radius-lg)", "box-shadow: var(--shadow-pop)"]) {
    expect(correction).toContain(look);
    expect(rule(css, "#dictation-check {")).toContain(look);
  }
});
test("small texts on a coloured ground stay readable", () => {
  const css = read("settings.css");
  expect(rule(css, ".search-where {")).toContain("color: var(--muted)");
  expect(Number(/var\(--success\) (\d+)%/.exec(rule(read("tasks.css"), ".diff-add {"))![1])).toBeLessThanOrEqual(6);
});
test("the buttons in a card have one height and round ends", () => {
  const css = read("settings.css");
  expect(rule(css, "button.pill-button, .set-row button.primary {")).toContain("min-height: 30px");
  for (const name of ["button.pill-button,", "#easy-save", "#easy-cancel"]) expect(rule(css, name)).toContain("border-radius: 999px");
});
test("Keebye draws every checkbox itself, and a switch says that it is one", () => {
  const files = ["theme.css", "settings.css", "factory.css", "onboarding.css", "terminals.css", "tasks.css", "history.css"];
  for (const file of files) expect(read(file), file).not.toContain("accent-color");
  expect(rule(read("theme.css"), 'input[type="checkbox"]:not([role="switch"]) {')).toContain("appearance: none");
  const boxes = ["settings", "onboarding", "terminals"].flatMap(page => readFileSync(`${page}.html`, "utf8").match(/(<span class="ob-switch">|<label class="ob-switch">)?<input[^>]*type="checkbox"[^>]*>/g) ?? []);
  expect(boxes.length).toBeGreaterThan(10);
  for (const box of boxes) if (/switch"/.test(box)) expect(box).toContain('role="switch"');
});
test("the frame round a focused line of the dictionary has round corners", () => {
  expect(/#dict-try summary \{([^}]*)\}/.exec(read("settings.css"))![1]).toContain("border-radius: var(--radius-sm)");
});
test("in Integrations a switch and the word for its state change the line together", () => {
  const css = read("settings.css");
  // The word keeps the room of the switch and the gap before it, and the switch takes no other.
  const room = Number(/gap: (\d+)px/.exec(rule(css, ".int-row"))![1]) + Number(/ width: (\d+)px/.exec(rule(css, "input.switch"))![1]);
  expect(rule(css, ".int-status:has(+ .switch)")).toContain(`margin-right: ${room}px`);
  expect(rule(css, ".int-status:not([hidden]) + .switch")).toContain(`margin-left: -${room}px`);
});
test("Replacements stands over its card like every other heading", () => {
  const css = read("settings.css");
  const [, below, left] = /margin: 0 0 (\d+px) (\d+px)/.exec(rule(css, ".group-title"))!;
  // Further down .section-head sets its own margin, so this one needs more weight than a single class.
  expect(rule(css, ".section-head.dict-heading {")).toContain(`margin-bottom: ${below}`);
  expect(rule(css, ".dict-heading .group-title")).toContain(`margin: 0 0 0 ${left}`);
});
test("the buttons at the top of Home have the round ends of every other button", () => {
  expect(/\.ready-actions \.pill-button \{[^}]*\}/.exec(read("settings.css"))![0]).not.toContain("border-radius");
});
test("in a narrow window no wave lies behind the controls at the top of Home", () => {
  const css = read("settings.css");
  expect(rule(css.slice(css.indexOf("@media (max-width: 700px)")), ".home-head::before")).toContain("display: none");
});
test("what stands under the text of a hurdle keeps its own margins, and the last line begins where the text does", () => {
  const css = read("chat.css");
  // The rule for the text would push the answer of "Check again" into the buttons.
  expect(css).toContain(".kee-hello > p {");
  expect(css).not.toContain(".kee-hello p {");
  expect(rule(css, '.kee:is([data-view="none"], [data-view="blocked"]) .kee-foot {')).toContain("calc(var(--hare) + var(--beside))");
});
test("a long folder name gives way to the button that sends", () => {
  const css = read("chat.css"), line = readFileSync("terminals.html", "utf8").split('class="kee-go"')[1].split("</div>")[0];
  for (const id of ["kee-with", "kee-held-go", "kee-send", "kee-stop"]) expect(line).toContain(`id="${id}"`);
  expect(rule(css, ".kee-go {")).toMatch(/flex: none;.*margin-left: auto/);
  expect(rule(css, ".kee-where {")).toContain("min-width: 0");
});
test("the pill rises from below, sinks again and is not there in between", () => {
  const css = read("pill.css");
  const block = (text: string, selector: string) => text.split(`${selector} {`)[1]?.split("}")[0] ?? "";
  const away = block(css, "\n.pill");
  expect(away).toContain("visibility: hidden");
  expect(away).toContain("opacity: 0");
  expect(away).toMatch(/translate\(-50%, calc\(-50% \+ \d+px\)\)/);
  const there = block(css, "\n.pill.visible");
  expect(there).toContain("translate(-50%, -50%)");
  expect(there).toMatch(/transition:[^;]*transform 260ms cubic-bezier\(/);
  // The microphone is the sign that it listens, and only that.
  expect(block(css, "\n.mic")).toContain("display: none");
  expect(block(css, '\n.pill[data-state="recording"] .mic')).toContain("display: block");
  // Nothing keeps turning on a pill that is away.
  expect(block(css, "\n.pill:not(.visible) .dot")).toContain("animation-play-state: paused");
  // Whoever asked for less motion sees it fade in its place.
  const calm = css.split("@media (prefers-reduced-motion: reduce) {")[1];
  expect(block(calm, ".pill, .pill.visible")).toMatch(/transform: translate\(-50%, -50%\);\s*transition: opacity \d+ms[^;]*, visibility \d+ms !important/);
});

test("where the list of the Factory shrinks to marks or goes away, a button opens the whole of it over the page", () => {
  const block = (text: string, selector: string) => text.split(`${selector} {`)[1]?.split("}")[0] ?? "";
  const rules = [...(read("terminals.css") + read("chat.css")).matchAll(/@media \(max-width: (?:639|899)px\)[^{]*\{\n([^]*?)\n\}/g)].map(([, inside]) => inside).join("\n");
  expect(block(rules, ".term-bar .list-open:not([hidden])")).toContain("display: flex");
  expect(block(rules, ".runs[data-open]")).toContain("position: absolute");
  // Everything that hides a part of the list leaves the open one alone.
  for (const line of rules.split("\n").filter(line => /\.runs?\b|\.chat-new/.test(line))) expect(line).toMatch(/^  \.runs(\[data-open\]|:not\(\[data-open\]\))/);
});

test("the drawing at the top of setup keeps clear of the words above it, however narrow the window is", () => {
  const css = read("onboarding.css"), svg = readFileSync("onboarding.html", "utf8").split('id="ob-sky"')[1].split("</svg>")[0];
  // Its line is the only path straight in the group, and the ribbon goes with the group.
  expect(svg.split('class="ob-script">')[1].split("</g>")[0].match(/<path /g)).toHaveLength(1);
  expect(css).toMatch(/@media \(max-width: 899px\) \{ \.ob-script > path \{ display: none; \} \}/);
  expect(css).toMatch(/@media \(max-width: 710px\) \{ \.ob-script \{ display: none; \} \}/);
});
