// What an agent writes, as nodes of the page: Markdown, as far as agents use
// it. The text is never read as HTML, no picture is loaded from it, and a link
// opens outside.

import { hover, make } from "./terminal-dom";

export interface Reader {
  /** Open a page in the browser of the person. */
  open(url: string): void;
  /** Copy what stands in a block of code. */
  copy(text: string, button: HTMLButtonElement): void;
}

/** Deeper than this nobody writes on purpose. The rest stays text. */
const DEEPEST = 8;

const FENCE = /^ {0,3}(`{3,}|~{3,})\s*([^`\s]*)[^`]*$/;
const HEADING = /^ {0,3}(#{1,6})(?:\s+(.*?))?(?:\s+#+)?\s*$/;
const RULE = /^ {0,3}(?:(?:\*\s*){3,}|(?:-\s*){3,}|(?:_\s*){3,})$/;
const ITEM = /^(\s*)([-*+]|\d{1,9}[.)])(\s+|$)/;
const QUOTE = /^ {0,3}> ?/;
const SIDES = /^\s*\|?\s*:?-+:?\s*(?:\|\s*:?-+:?\s*)*\|?\s*$/;

const blank = (line: string): boolean => !line.trim();
const indent = (line: string): number => line.length - line.trimStart().length;
const table = (lines: string[], at: number): boolean => lines[at].includes("|") && lines[at + 1]?.includes("-") && lines[at + 1].length < 5000 && SIDES.test(lines[at + 1]);
const begins = (lines: string[], at: number): boolean =>
  FENCE.test(lines[at]) || HEADING.test(lines[at]) || RULE.test(lines[at]) || ITEM.test(lines[at]) || QUOTE.test(lines[at]) || table(lines, at);

/** Where the block that starts at `from` is over. */
function end(lines: string[], from: number): number {
  const line = lines[from], fence = FENCE.exec(line)?.[1];
  let at = from + 1;
  if (fence) {
    const close = new RegExp(`^ {0,3}${fence[0]}{${fence.length},}\\s*$`);
    while (at < lines.length && !close.test(lines[at])) at++;
    return Math.min(at + 1, lines.length);
  }
  if (HEADING.test(line) || RULE.test(line)) return at;
  if (QUOTE.test(line)) { while (at < lines.length && QUOTE.test(lines[at])) at++; return at; }
  const item = ITEM.exec(line);
  if (item) {
    const numbers = /\d/.test(item[2]), inner = item[1].length + 1;
    for (; at < lines.length; at++) {
      if (blank(lines[at])) {
        const next = lines.slice(at).find(one => !blank(one));
        if (next === undefined || indent(next) < inner && !(ITEM.test(next) && !RULE.test(next) && /\d/.test(ITEM.exec(next)![2]) === numbers)) break;
      } else if (indent(lines[at]) < inner) {
        const other = ITEM.exec(lines[at]);
        // A line that hangs under an item without a blank one in between belongs to it.
        if (other ? /\d/.test(other[2]) !== numbers || RULE.test(lines[at]) : blank(lines[at - 1]) || begins(lines, at)) break;
      }
    }
    return at;
  }
  if (table(lines, from)) { while (at < lines.length && !blank(lines[at]) && (at === from + 1 || lines[at].includes("|"))) at++; return at; }
  while (at < lines.length && !blank(lines[at]) && !begins(lines, at)) at++;
  return at;
}

/** The blocks of a text, each with its lines. */
function split(lines: string[]): string[][] {
  const found: string[][] = [];
  for (let at = 0; at < lines.length;) {
    if (blank(lines[at])) { at++; continue; }
    const to = end(lines, at);
    found.push(lines.slice(at, to));
    at = to;
  }
  return found;
}

const RTL = /^[^A-Za-z\u00c0-\u058f]*[\u0590-\u08ff\ufb1d-\ufdfd\ufe70-\ufefc]/;
/** Which side a text starts at. Its first letter says so. */
const side = (text: string): "rtl" | "ltr" => RTL.test(text.slice(0, 200)) ? "rtl" : "ltr";
function sided<T extends HTMLElement>(node: T, text = node.textContent ?? ""): T { node.dir = side(text); return node; }

const ESCAPE = /^\\([\\`*_{}[\]()#+\-.!|>~<])/;
const LINK = /^!?\[((?:[^[\]\\]|\\.|\[[^[\]]{0,500}\]){0,2000})\]\(\s*<?((?:[^\s()<>]|\([^\s()]{0,500}\)){1,2000})>?(?:\s+["'(][^\n]{0,500}?["')])?\s*\)/;
const BARE = /^https?:\/\/[^\s<>"'`]{1,2000}/;
/** Where there are no spaces, these signs say that the sentence around an address goes on. */
export const SENTENCE = /[、。〈-】〔-〟！（），．：；？［］｛｝｡-､،؛؟۔।“”„«»‹›…]/;
const MARKS: [mark: string, tag: "strong" | "em" | "s"][] = [["**", "strong"], ["__", "strong"], ["~~", "s"], ["*", "em"], ["_", "em"]];
const word = (sign: string | undefined): boolean => !!sign && /[\p{L}\p{N}]/u.test(sign);
/** The farthest that the other end of a mark is looked for. */
const FAR = 4000;

/** Where the words between two marks end, or -1. */
function closing(text: string, mark: string, from: number): number {
  for (let at = text.indexOf(mark, from); at > 0 && at - from < FAR; at = text.indexOf(mark, at + 1)) {
    if (at === from || /\s/.test(text[at - 1]) || text[at - 1] === "\\") continue;
    if (mark.length === 1 && (text[at + 1] === mark || text[at - 1] === mark)) { at++; continue; }
    if (mark[0] === "_" && word(text[at + mark.length])) continue;
    return at;
  }
  return -1;
}

const web = (url: string): string | null => {
  try { const { protocol, href } = new URL(url); return protocol === "https:" || protocol === "http:" ? href : null; } catch { return null; }
};

/** The words of a line, with what is inside their marks. Without a reader there are no links, as inside of one. */
function words(text: string, reader: Reader | null, depth = 0): Node[] {
  const nodes: Node[] = [], missing = new Set<string>();
  let plain = "";
  const put = (node: Node) => { if (plain) nodes.push(document.createTextNode(plain)); plain = ""; nodes.push(node); };
  const link = (url: string, inside: Node[]) => {
    const anchor = make("a");
    // As it was written: the browser would turn an address with letters of its own into another text.
    anchor.setAttribute("href", url);
    anchor.append(...inside);
    hover(anchor, "Opens " + url);
    anchor.addEventListener("click", event => { event.preventDefault(); reader?.open(url); });
    put(anchor);
  };
  for (let at = 0; at < text.length;) {
    const sign = text[at];
    if (sign === "\n") { put(make("br")); at++; continue; }
    if (sign === "\\") {
      const escaped = ESCAPE.exec(text.slice(at, at + 2));
      if (escaped) { plain += escaped[1]; at += 2; continue; }
    } else if (sign === "`") {
      const ticks = /^`+/.exec(text.slice(at))![0];
      let to = missing.has(ticks) ? -1 : text.indexOf(ticks, at + ticks.length);
      while (to >= 0 && text[to + ticks.length] === "`") { while (text[to] === "`") to++; to = text.indexOf(ticks, to); }
      if (to > 0) { put(make("code", "", text.slice(at + ticks.length, to).replace(/^ (.*\S.*) $/s, "$1"))); at = to + ticks.length; continue; }
      missing.add(ticks);
      plain += ticks;
      at += ticks.length;
      continue;
    } else if ((sign === "[" || sign === "!" && text[at + 1] === "[") && reader) {
      const found = LINK.exec(text.slice(at, at + 5000));
      if (found) {
        const url = web(found[2]) && found[2], inside = words(found[1], null, depth + 1);
        if (url) link(url, inside); else for (const node of inside) put(node);
        at += found[0].length;
        continue;
      }
    } else if ((sign === "h" || sign === "<") && reader && !word(text[at - 1])) {
      const from = sign === "<" ? at + 1 : at, whole = BARE.exec(text.slice(from, from + 2001))?.[0], found = sign === "h" ? whole?.split(SENTENCE)[0] : whole;
      // The sign after an address closes the sentence. A bracket belongs to it only when it was opened inside.
      const url = found?.replace(/[.,;:!?*_~’]+$/, "").replace(/\)+$/, end => found.includes("(") ? end : "");
      if (url && web(url) && (sign === "h" || text[from + url.length] === ">")) { link(url, [document.createTextNode(url)]); at = from + url.length + (sign === "<" ? 1 : 0); continue; }
    } else {
      const found = depth < DEEPEST ? MARKS.find(([mark]) => text.startsWith(mark, at)) : undefined;
      const inner = at + (found?.[0].length ?? 0);
      if (found && !missing.has(found[0]) && inner < text.length && !/\s/.test(text[inner]) && !(found[0][0] === "_" && word(text[at - 1]))) {
        const to = closing(text, found[0], inner);
        if (to > 0) {
          const node = make(found[1]);
          node.append(...words(text.slice(inner, to), reader, depth + 1));
          put(node);
          at = to + found[0].length;
          continue;
        }
        // Nothing closes it, so nothing will close the next one either.
        if (text.length - inner < FAR) missing.add(found[0]);
      }
      if (found) { plain += found[0]; at += found[0].length; continue; }
    }
    plain += sign;
    at++;
  }
  if (plain) nodes.push(document.createTextNode(plain));
  return nodes;
}

/** The cells of a row. A line inside code or behind a backslash divides nothing. */
function cells(line: string): string[] {
  const found: string[] = [];
  let cell = "", code = false;
  for (let at = 0; at < line.length; at++) {
    if (line[at] === "\\" && line[at + 1] === "|") { cell += "|"; at++; continue; }
    if (line[at] === "`") code = !code;
    if (line[at] === "|" && !code) { found.push(cell.trim()); cell = ""; } else cell += line[at];
  }
  found.push(cell.trim());
  if (!found[0]) found.shift();
  if (!found[found.length - 1]) found.pop();
  return found;
}

function drawTable([head, sides, ...rows]: string[], reader: Reader): HTMLElement {
  const box = make("div", "md-table"), node = make("table"), top = make("thead"), body = make("tbody");
  const aligned = cells(sides).map(one => one.endsWith(":") ? one.startsWith(":") ? "center" : "right" : one.startsWith(":") ? "left" : ""), titles = cells(head).slice(0, 50);
  const row = (texts: string[], tag: "th" | "td") => {
    const line = make("tr");
    titles.forEach((_, i) => {
      const cell = sided(make(tag), texts[i] ?? "");
      cell.append(...words(texts[i] ?? "", reader));
      if (aligned[i]) cell.style.textAlign = aligned[i];
      if (tag === "th") (cell as HTMLTableCellElement).scope = "col";
      line.append(cell);
    });
    return line;
  };
  top.append(row(titles, "th"));
  body.append(...rows.map(line => row(cells(line), "td")));
  node.append(top, body);
  box.append(node);
  box.dir = side(head);
  box.tabIndex = 0;
  box.setAttribute("role", "region");
  box.setAttribute("aria-label", "Table");
  return box;
}

function drawCode(lines: string[], reader: Reader): HTMLElement {
  const [, fence, language] = FENCE.exec(lines[0])!, last = lines[lines.length - 1].trim();
  const closed = lines.length > 1 && last.startsWith(fence) && !last.replace(new RegExp(fence[0], "g"), ""), off = indent(lines[0]);
  const text = lines.slice(1, closed ? -1 : undefined).map(line => line.slice(Math.min(off, indent(line)))).join("\n");
  // A mail or a post that the person takes along is marked as text. Only a drawing made of signs needs its columns.
  const prose = language === "text" && !/[\u2500-\u257f]/.test(text);
  const box = make("div", prose ? "md-words" : "md-code"), bar = make("div", "md-bar"), button = make("button", "quiet", "Copy");
  button.type = "button";
  button.setAttribute("aria-label", prose ? "Copy this text" : "Copy this code");
  hover(button, "Copy this block alone");
  button.onclick = () => reader.copy(text, button);
  if (prose) {
    bar.append(button);
    box.append(sided(make("p", "", text)), bar);
    return box;
  }
  const code = make("pre", "", text);
  code.dir = "ltr";
  code.tabIndex = 0;
  bar.append(make("span", "", language), button);
  box.append(bar, code);
  return box;
}

function drawList(lines: string[], reader: Reader, depth: number): HTMLElement {
  const first = ITEM.exec(lines[0])!, start = parseInt(first[2], 10), list = make(Number.isNaN(start) ? "ul" : "ol"), items: string[][] = [];
  if (start > 1) (list as HTMLOListElement).start = start;
  for (const line of lines) {
    const item = ITEM.exec(line);
    if (item && item[1].length <= first[1].length) items.push([line.slice(item[0].length)]);
    else items[items.length - 1].push(line);
  }
  // What stands under an item is moved to the left as far as its own first line is.
  for (const item of items) {
    const rest = item.slice(1).filter(line => !blank(line)), by = rest.length ? Math.min(...rest.map(indent)) : 0;
    const node = make("li"), task = /^\[([ xX])\]\s+/.exec(item[0]);
    if (task) item[0] = item[0].slice(task[0].length);
    const text = [item[0], ...item.slice(1).map(line => line.slice(by))];
    const inside = blocks(text, reader, depth + 1);
    // An item of one paragraph has no margins of its own.
    if (inside[0] instanceof HTMLParagraphElement) inside.splice(0, 1, ...inside[0].childNodes);
    node.append(...inside);
    if (task) {
      node.dataset.done = task[1] === " " ? "no" : "yes";
      node.setAttribute("aria-label", (task[1] === " " ? "Not done: " : "Done: ") + node.textContent);
    }
    list.append(node);
  }
  return sided(list);
}

function block(lines: string[], reader: Reader, depth: number): Node {
  const [line] = lines, text = lines.join("\n");
  if (FENCE.test(line)) return drawCode(lines, reader);
  const heading = HEADING.exec(line);
  if (heading) {
    const node = make(`h${Math.min(6, heading[1].length + 3)}` as "h4");
    node.append(...words(heading[2] ?? "", reader));
    return sided(node);
  }
  if (RULE.test(line)) return make("hr");
  if (depth < DEEPEST) {
    if (QUOTE.test(line)) {
      const node = make("blockquote");
      node.append(...blocks(lines.map(one => one.replace(QUOTE, "")), reader, depth + 1));
      return sided(node);
    }
    if (ITEM.test(line)) return drawList(lines, reader, depth);
  }
  if (table(lines, 0)) return drawTable(lines, reader);
  const node = make("p");
  node.append(...words(text.trim().replace(/ *\n */g, "\n"), reader));
  return sided(node);
}

const blocks = (lines: string[], reader: Reader, depth: number): Node[] => split(lines).map(one => block(one, reader, depth));

/** What each box shows, block by block. */
const drawn = new WeakMap<HTMLElement, string[]>();

/** Show `text` in `box`. Blocks that stand there already stay, so a text that grows neither jumps nor loses a selection. */
export function drawMarkdown(box: HTMLElement, text: string, reader: Reader): void {
  const parts = split(text.replace(/\r\n?/g, "\n").replace(/\t/g, "    ").split("\n")), next = parts.map(lines => lines.join("\n")), before = drawn.get(box) ?? [];
  let same = 0;
  while (same < next.length && next[same] === before[same]) same++;
  while (box.childNodes.length > same) box.lastChild!.remove();
  box.append(...parts.slice(same).map(lines => block(lines, reader, 0)));
  drawn.set(box, next);
}
