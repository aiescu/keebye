// @vitest-environment jsdom
// What an agent writes, as nodes of the page. Nothing it writes becomes markup.
import { beforeEach, expect, test, vi } from "vitest";
import { drawMarkdown } from "../src/chat-markdown";

let box: HTMLElement;
const opened = vi.fn(), copied = vi.fn();
const draw = (text: string) => { drawMarkdown(box, text, { open: opened, copy: copied }); return box; };
/** The tags and texts, without the buttons for copying. */
const shape = (node: Element = box): unknown[] => [...node.children].filter(one => !one.classList.contains("md-bar")).map(one => one.children.length ? [one.tagName, ...shape(one)] : [one.tagName, one.textContent]);

beforeEach(() => { box = document.createElement("div"); opened.mockReset(); copied.mockReset(); });

test("paragraphs, headings and lines are told apart", () => {
  draw("# Result\n\nFirst line\nsecond line\n\n### Details ###\nText\n\n---\nEnd");
  // The name of who speaks is a heading too, so those of an answer start below it.
  expect([...box.children].map(one => one.tagName)).toEqual(["H4", "P", "H6", "P", "HR", "P"]);
  expect(box.children[1].innerHTML).toBe("First line<br>second line");
  expect(box.children[2].textContent).toBe("Details");
});

test("words are bold, slanted, struck out or code, also inside each other", () => {
  draw("**Bold _and slanted_** with `a * b * c`, ~~old~~, snake_case_name and 2 * 3 * 4");
  expect(box.innerHTML).toBe("<p dir=\"ltr\"><strong>Bold <em>and slanted</em></strong> with <code>a * b * c</code>, <s>old</s>, snake_case_name and 2 * 3 * 4</p>");
  draw("\\*not slanted\\* and ``a `tick` inside``");
  expect(box.textContent).toBe("*not slanted* and a `tick` inside");
});

test("markup in an answer is only text", () => {
  draw("<img src=x onerror=alert(1)> **<script>bad()</script>**\n\n```html\n<b>hi</b>\n```\n\n| <i>a</i> |\n| --- |\n| <u>b</u> |");
  expect(box.querySelector("img, script, b, i, u")).toBeNull();
  expect(box.querySelector("p")!.textContent).toBe("<img src=x onerror=alert(1)> <script>bad()</script>");
  expect(box.querySelector("pre")!.textContent).toBe("<b>hi</b>");
});

test("a link opens outside, and only one that leads to the web is a link", () => {
  draw("See [the guide](https://example.com/a_(b)), https://example.com/x?y=1. and <https://example.com/z>.");
  const links = [...box.querySelectorAll("a")];
  expect(links.map(link => [link.textContent, link.getAttribute("href")])).toEqual([
    ["the guide", "https://example.com/a_(b)"], ["https://example.com/x?y=1", "https://example.com/x?y=1"], ["https://example.com/z", "https://example.com/z"]]);
  const click = new MouseEvent("click", { bubbles: true, cancelable: true });
  links[0].dispatchEvent(click);
  // The page itself never goes anywhere.
  expect(click.defaultPrevented).toBe(true);
  expect(opened).toHaveBeenCalledWith("https://example.com/a_(b)");
  // Where a link leads is said before it is pressed, whatever it calls itself.
  expect(links[0].dataset.hover).toBe("Opens https://example.com/a_(b)");
  draw("[**bold** https://example.com/c](https://example.com/d)");
  expect(box.querySelectorAll("a")).toHaveLength(1);
  expect(box.querySelector("a strong")!.textContent).toBe("bold");
  draw("[run](javascript:alert(1)) [file](src/login.ts) [data](data:text/html,x)");
  expect(box.querySelector("a")).toBeNull();
  expect(box.textContent).toBe("run file data");
});

test("no picture is loaded from an answer, its words stay", () => {
  draw("![A chart](https://example.com/p.png?secret=1)");
  expect(box.querySelector("img")).toBeNull();
  expect(box.querySelector("a")!.textContent).toBe("A chart");
});

test("lists keep their kind, their first number and what is inside them", () => {
  draw("- One\n- Two\n  - Inner\n  - Other\n\n  More of two\n- [x] Done\n- [ ] Open\n\n3. Third\n4. Fourth\n   ```\n   code\n   ```");
  const [list, numbers] = box.children as unknown as HTMLElement[];
  expect([list.tagName, numbers.tagName, (numbers as HTMLOListElement).start]).toEqual(["UL", "OL", 3]);
  expect([...list.children].map(item => item.firstChild!.textContent)).toEqual(["One", "Two", "Done", "Open"]);
  expect([...list.children[1].querySelectorAll("li")].map(item => item.textContent)).toEqual(["Inner", "Other"]);
  expect(list.children[1].lastElementChild!.textContent).toBe("More of two");
  expect([...list.children].map(item => (item as HTMLElement).dataset.done)).toEqual([undefined, undefined, "yes", "no"]);
  // Said in words as well, not only by a mark.
  expect(list.children[2].getAttribute("aria-label")).toBe("Done: Done");
  expect(numbers.querySelector("pre")!.textContent).toBe("code");
});

test("code keeps every space, names its language and can be copied alone", () => {
  draw("Run this:\n```sh\n  npm test\n\n# **not bold**\n```\nThen this.");
  const block = box.querySelector<HTMLElement>(".md-code")!;
  expect(block.querySelector("pre")!.textContent).toBe("  npm test\n\n# **not bold**");
  expect(block.querySelector(".md-bar span")!.textContent).toBe("sh");
  const button = block.querySelector("button")!;
  expect(button.textContent).toBe("Copy");
  expect(button.getAttribute("aria-label")).toBe("Copy this code");
  button.click();
  expect(copied).toHaveBeenCalledWith("  npm test\n\n# **not bold**", button);
  expect([...box.children].map(one => one.className || one.tagName)).toEqual(["P", "md-code", "P"]);
});

test("a table has a head, its sides, and a row that is too short or too long fits in", () => {
  draw("| File | Lines |\n|:--|--:|\n| `a|b` | 3 |\n| c \\| d |\n| e | 5 | 6 |\n\nAfter");
  const table = box.querySelector("table")!;
  expect([...table.querySelectorAll("th")].map(cell => [cell.textContent, cell.scope, cell.style.textAlign])).toEqual([["File", "col", "left"], ["Lines", "col", "right"]]);
  expect([...table.querySelectorAll("tbody tr")].map(row => [...row.children].map(cell => cell.textContent))).toEqual([["a|b", "3"], ["c | d", ""], ["e", "5"]]);
  // It scrolls by itself, also with the keyboard, and never makes the page wider.
  expect(table.parentElement!.className).toBe("md-table");
  expect(table.parentElement!.tabIndex).toBe(0);
  expect(box.lastElementChild!.textContent).toBe("After");
});

test("a quote holds blocks of its own, however deep it goes", () => {
  draw("> Quoted **words**\n> - and a list\n\nAfter");
  expect(shape()).toEqual([["BLOCKQUOTE", ["P", ["STRONG", "words"]], ["UL", ["LI", "and a list"]]], ["P", "After"]]);
  expect(() => draw(">".repeat(4000) + " deep")).not.toThrow();
  expect(() => draw(Array.from({ length: 300 }, (_, i) => " ".repeat(i * 2) + "- x").join("\n"))).not.toThrow();
});

test("Hebrew and Arabic start at the right, and code never does", () => {
  draw("שלום world\n\n- مرحبا\n- two\n\nHello שלום\n\n```\nשלום\n```");
  expect([...box.children].map(one => (one.querySelector("pre") ?? one).getAttribute("dir"))).toEqual(["rtl", "rtl", "ltr", "ltr"]);
});

test("while the text grows, what stands already stays the same node", () => {
  draw("First **part**.\n\nSecond");
  const [first, second] = box.children;
  draw("First **part**.\n\nSecond part.\n\n- Third");
  expect(box.children[0]).toBe(first);
  expect(box.children[1]).not.toBe(second);
  expect([...box.children].map(one => one.textContent)).toEqual(["First part.", "Second part.", "Third"]);
  draw("Other");
  expect(box.textContent).toBe("Other");
});

test("a block of code that is not closed yet is code already", () => {
  draw("Look:\n\n```ts\nconst a = 1;");
  expect(box.querySelector("pre")!.textContent).toBe("const a = 1;");
});

test("a very long line without an end takes no time", () => {
  const from = performance.now();
  for (const text of ["*".repeat(20_000), "[".repeat(20_000), "`".repeat(19_999) + "a", "_a ".repeat(8_000), "| ".repeat(10_000) + "\n" + "|-".repeat(10_000), "**a".repeat(6_000)]) draw(text);
  expect(performance.now() - from).toBeLessThan(2000);
});

test("words to copy, as a mail, are read as words and not as code", () => {
  const box = draw("Here it is:\n\n```text\nHello Ada,\n\nit leaves **today**.\n```");
  const node = box.querySelector<HTMLElement>(".md-words")!;
  expect(node.querySelector("pre")).toBeNull();
  // As they were written: whoever copies them gets what stands there.
  expect(node.querySelector("p")!.textContent).toBe("Hello Ada,\n\nit leaves **today**.");
  expect(node.querySelector("button")!.getAttribute("aria-label")).toBe("Copy this text");
  node.querySelector("button")!.click();
  expect(copied.mock.calls[0][0]).toBe("Hello Ada,\n\nit leaves **today**.");
  // A drawing of folders keeps its columns.
  expect(draw("```text\nsrc\n├── main.ts\n└── page.css\n```").querySelector("pre")).not.toBeNull();
});

test("a link ends where the sentence around it goes on, in every script", () => {
  const links = (text: string) => { draw(text); return [...box.querySelectorAll("a")].map(one => one.getAttribute("href")!.replace("https://example.com/", "")); };
  expect(links("詳しくは https://example.com/a。をご覧ください。\n\n（https://example.com/b）と「https://example.com/c」、https://example.com/d？")).toEqual(["a", "b", "c", "d"]);
  expect(links("انظر https://example.com/a، ثم https://example.com/b؟")).toEqual(["a", "b"]);
  expect(links("See “https://example.com/a”, «https://example.com/b» and ‘https://example.com/c’.")).toEqual(["a", "b", "c"]);
  // Letters of a script belong to an address, and one that is marked goes to its mark.
  expect(links("https://example.com/日本語 and https://example.com/Bose–Einstein <https://example.com/娘。>")).toEqual(["日本語", "Bose–Einstein", "娘。"]);
  expect(box.textContent).toBe("https://example.com/日本語 and https://example.com/Bose–Einstein https://example.com/娘。");
});
