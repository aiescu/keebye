// One terminal on screen: xterm, and the rules that keep what it shows and
// what it sends in order. Only the Terminals window loads this file.

import { FitAddon } from "@xterm/addon-fit";
import { WebLinksAddon } from "@xterm/addon-web-links";
import { Terminal, type IBufferRange, type ITheme } from "@xterm/xterm";
import { SENTENCE } from "./chat-markdown";
import { isWindows } from "./platform";
import { hover } from "./terminal-dom";

/** One `terminal-output` event. `seq` counts up by one for each terminal. */
export interface Output { id: string; seq: number; data: string }

/** Characters kept while old output is still on its way. `terminals_attach` has the rest. */
const HELD = 1_000_000;
/** Characters xterm may still have to draw before a flood is skipped. */
const BEHIND = 2_000_000;
/** A window that is being resized settles first, or every program redraws at each step. */
const SETTLE = 50;

/**
 * Puts a terminal's output in order: first everything the app kept, then each
 * event once. `ask` is called when something is missing, to read it all again.
 */
export class OutputOrder {
  private last: number | null = null;
  private held: Output[] = [];
  private size = 0;

  constructor(private readonly draw: (data: string) => void, private readonly ask: () => void) {}

  take(output: Output): void {
    if (this.last === null) return this.hold(output);
    if (output.seq <= this.last) return;
    if (output.seq > this.last + 1) {
      this.pause();
      this.hold(output);
      return this.ask();
    }
    this.last = output.seq;
    this.draw(output.data);
  }

  /** The kept output up to and including `seq` is drawn. */
  attached(seq: number): void {
    this.last = seq;
    const held = this.held;
    this.held = [];
    this.size = 0;
    for (const output of held) this.take(output);
  }

  /** Hold what arrives until `attached`. */
  pause(): void { this.last = null; }

  private hold(output: Output): void {
    this.held.push(output);
    this.size += output.data.length;
    while (this.size > HELD && this.held.length > 1) this.size -= this.held.shift()!.data.length;
  }
}

/**
 * Sends one value at a time, because calls can overtake each other. What comes
 * in meanwhile is joined into the next one.
 */
export function inTurn<T>(send: (value: T) => Promise<unknown>, join: (waiting: T, next: T) => T): (value: T) => void {
  let waiting: { value: T } | null = null;
  let busy = false;
  const next = () => {
    if (busy || !waiting) return;
    const { value } = waiting;
    waiting = null;
    busy = true;
    void send(value).catch(() => {}).finally(() => { busy = false; next(); });
  };
  return value => {
    waiting = { value: waiting ? join(waiting.value, value) : value };
    next();
  };
}

/**
 * The program has asked for the cursor and drawn nothing yet. It still waits
 * for its answer, because the window was closed before it could give one.
 */
const stillAsks = (data: string): boolean => data.includes("\x1b[6n")
  && !data.replace(/\x1b(?:\[[0-?]*[ -/]*[@-~]|\][^\x07\x1b]*(?:\x07|\x1b\\))/g, "").trim();

/** What xterm says by itself when output asks the terminal something. */
const ANSWER = /^\x1b(?:\[(?:[IO]$|[?>]?[\d;]*(?:[cnRt]|\$y))|[P\]])/;

/**
 * Copied text as it may go to a program: no control characters, so it cannot
 * press keys or end its own paste. Line breaks and tabs stay. Text that Keebye
 * pastes itself goes the same way (factory_terminals/keys.rs).
 */
const clean = (text: string): string => text.replace(/\x1b\[20[01]~/g, "").replace(/\r\n?/g, "\n").replace(/[^\P{Cc}\t\n]/gu, "");

/** An address as the add-on looks for it, but it ends where a sentence without spaces goes on. */
const ADDRESS = new RegExp(String.raw`(?:https?|HTTPS?)://(?:(?!${SENTENCE.source})[^\s"'!*(){}|\\^<>\x60])*(?!${SENTENCE.source})[^\s"':,.!?{}|\\^~[\]\x60()<>]`);

const COLORS = ["black", "red", "green", "yellow", "blue", "magenta", "cyan", "white"] as const;

/** The colours of terminals.css as plain values, since xterm cannot read variables. */
export function terminalTheme(): ITheme {
  const probe = document.createElement("i");
  document.body.append(probe);
  const read = (name: string) => {
    probe.style.color = `var(--term-${name})`;
    return getComputedStyle(probe).color;
  };
  const theme: Record<string, string> = {
    background: read("bg"), foreground: read("ink"), cursor: read("cursor"), cursorAccent: read("bg"),
    selectionBackground: read("selection"), selectionInactiveBackground: read("selection"),
    scrollbarSliderBackground: read("slider"), scrollbarSliderHoverBackground: read("slider-hover"), scrollbarSliderActiveBackground: read("slider-hover"),
  };
  for (const color of COLORS) {
    theme[color] = read(color);
    theme["bright" + color[0].toUpperCase() + color.slice(1)] = read("bright-" + color);
  }
  probe.remove();
  return theme;
}

export interface ViewOptions {
  fontSize: number;
  screenReader: boolean;
  /** Keys and pasted text for the program. */
  onInput: (data: string) => void;
  onResize: (size: { cols: number; rows: number }) => void;
  /** A link was opened on purpose, with Cmd or Ctrl held. */
  onLink: (url: string) => void;
  /** A link was clicked without that key. */
  onLinkPress: () => void;
  /** So much output came at once that some was skipped. Attach again to catch up. */
  onSkipped: () => void;
}

export class TerminalView {
  readonly host = document.createElement("div");
  /** Lies over the link under the pointer and says where it leads. A click on it goes on to xterm. */
  private readonly link = document.createElement("div");
  private readonly term: Terminal;
  private readonly fitter = new FitAddon();
  private readonly watcher: ResizeObserver;
  private replaying = 0;
  private pending = 0;
  private skipping = false;
  private settle: ReturnType<typeof setTimeout> | undefined;
  private sent = { cols: 0, rows: 0 };

  constructor(parent: HTMLElement, private readonly options: ViewOptions) {
    this.host.className = "term-host";
    this.link.className = "term-link";
    parent.append(this.host);
    const open = (event: MouseEvent, url: string) => {
      if (!/^https?:\/\//i.test(url)) return;
      if (isWindows() ? event.ctrlKey : event.metaKey) options.onLink(url); else options.onLinkPress();
    };
    const hovers = { hover: (_: MouseEvent, url: string, at: IBufferRange) => this.pointAt(url, at), leave: () => this.link.remove() };
    this.term = new Terminal({
      fontFamily: getComputedStyle(document.documentElement).getPropertyValue("--font-mono").trim() || "monospace",
      fontSize: options.fontSize,
      fontWeightBold: 600,
      lineHeight: 1.2,
      cursorBlink: false,
      cursorInactiveStyle: "outline",
      scrollback: 4000,
      // Agents choose their own colours for a dark background. This keeps them readable on a light one.
      minimumContrastRatio: 4.5,
      screenReaderMode: options.screenReader,
      theme: terminalTheme(),
      linkHandler: { activate: open, ...hovers },
      ...(isWindows() ? { windowsPty: { backend: "conpty" as const } } : {}),
    });
    this.term.loadAddon(this.fitter);
    this.term.loadAddon(new WebLinksAddon(open, { ...hovers, urlRegex: ADDRESS }));
    this.term.attachCustomKeyEventHandler(event => this.passKey(event));
    this.term.onData(data => { if (!this.replaying || !ANSWER.test(data)) options.onInput(data); });
    this.term.open(this.host);
    // xterm would hand on what was copied as it is, with whatever a web page has hidden in it.
    this.host.addEventListener("paste", event => this.paste(event, event.clipboardData), true);
    this.host.addEventListener("drop", event => this.paste(event, event.dataTransfer), true);
    // Tab belongs to the program, so the way out has to be said.
    this.host.querySelector("textarea")?.setAttribute("aria-label", "Terminal. F6 leads out of it.");
    this.watcher = new ResizeObserver(() => {
      clearTimeout(this.settle);
      this.settle = setTimeout(() => requestAnimationFrame(() => this.fit()), SETTLE);
    });
    this.watcher.observe(this.host);
  }

  get size(): { cols: number; rows: number } { return { cols: this.term.cols, rows: this.term.rows }; }

  /** On Windows Ctrl+C belongs to the program, so copy and paste need Shift. A Mac has Cmd+C and Cmd+V. */
  private passKey(event: KeyboardEvent): boolean {
    if (!isWindows() || !event.ctrlKey || !event.shiftKey || event.altKey) return true;
    const key = event.key.toLowerCase();
    if (key !== "c" && key !== "v") return true;
    if (key === "c") {
      event.preventDefault();
      const text = this.term.getSelection();
      if (event.type === "keydown" && text) void navigator.clipboard?.writeText(text).catch(() => {});
    }
    // For Ctrl+Shift+V the browser pastes by itself, and `paste` takes it from there.
    return false;
  }

  /** A program can put any words over an address, also those of another one. */
  private pointAt(url: string, { start, end }: IBufferRange): void {
    const { cols, rows, buffer } = this.term, line = start.y === end.y, part = (cells: number, of: number) => cells / of * 100 + "%";
    hover(this.link, "Opens " + url);
    Object.assign(this.link.style, {
      top: part(start.y - 1 - buffer.active.viewportY, rows), height: part(end.y - start.y + 1, rows),
      left: line ? part(start.x - 1, cols) : "0", width: line ? part(end.x - start.x + 1, cols) : "100%",
    });
    this.host.querySelector(".xterm-screen")!.append(this.link);
  }

  /** An empty paste is sent as well: an agent then looks for a picture that was copied. */
  private paste(event: Event, copied: DataTransfer | null): void {
    event.preventDefault();
    event.stopPropagation();
    if (copied) this.term.paste(clean(copied.getData("text/plain")));
  }

  /** Fill the pane. The program hears of it only when the number of rows or columns changed. */
  fit(): void {
    if (!this.host.isConnected || this.host.clientWidth < 20 || this.host.clientHeight < 20) return;
    this.fitter.fit();
    this.tellSize();
  }

  private tellSize(): void {
    const { cols, rows } = this.size;
    if (cols === this.sent.cols && rows === this.sent.rows) return;
    this.sent = { cols, rows };
    this.options.onResize(this.sent);
  }

  /** The program was started with this size, so there is nothing to tell it. */
  started(size: { cols: number; rows: number }): void { this.sent = size; }

  write(data: string): void {
    if (this.skipping) return;
    this.pending += data.length;
    this.skipping = this.pending > BEHIND;
    this.term.write(data, () => {
      this.pending -= data.length;
      if (!this.skipping || this.pending) return;
      this.skipping = false;
      this.options.onSkipped();
    });
  }

  /**
   * Draw kept output from the start. Programs ask the terminal questions, and
   * xterm would answer the old ones again as if someone had typed. A program
   * that has just started (`fresh`) is still waiting for its answers.
   */
  replay(data: string, fresh: boolean): void {
    if (fresh) return this.write(data);
    this.term.reset();
    if (stillAsks(data)) return this.write(data);
    this.replaying++;
    this.term.write(data, () => { this.replaying--; });
  }

  /** Empty, for a program that starts again. */
  clear(): void { this.term.reset(); }

  focus(): void { this.term.focus(); }
  get focused(): boolean { return this.host.contains(document.activeElement); }

  restyle(): void { this.term.options.theme = terminalTheme(); }

  setFontSize(size: number): void {
    if (this.term.options.fontSize === size) return;
    this.term.options.fontSize = size;
    this.fit();
  }

  setScreenReader(on: boolean): void { this.term.options.screenReaderMode = on; }

  dispose(): void {
    clearTimeout(this.settle);
    this.watcher.disconnect();
    this.term.dispose();
    this.host.remove();
  }
}
