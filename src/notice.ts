// The small card above the place of the pill: an agent needs the person, or is ready.
//
// The app decides what stands here and when (crates/keebye-core/src/notice.rs).
// This page only draws it. The window never takes the focus, and only the card
// takes clicks, so the page tells the app where the card stands.
//
//   notice-changed : ask `notice_card` again

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { targetIcon } from "./app-icons";
import { figure, setFigure, type FigureId } from "./figures";
import { wireHover } from "./hover";

interface Run { id: string; name: string; project: string; crew: string | null }
interface Card {
  id: number;
  kind: "needs_you" | "ready" | "quiet";
  title: string;
  runs: Run[];
  more: number;
  question: string | null;
  tone: boolean;
}
interface View { card: Card | null; figures: boolean }

const CREW: readonly string[] = ["lookout", "reader", "planner", "designer", "writer"] satisfies FigureId[];

const root = document.getElementById("notice") as HTMLElement;
const status = document.getElementById("notice-status") as HTMLElement;

/** The card that is drawn. */
let shown: number | undefined;
let generation = 0;
/** The tone that sounds, and the last card that came with one. */
let sound: AudioContext | undefined;
let sounded: number | undefined;
/** Pressed, and the app has not answered yet. */
let pressed = false;

function text(tag: "p" | "span", name: string, words: string): HTMLElement {
  const node = document.createElement(tag);
  node.className = name;
  node.dir = "auto";
  node.textContent = words;
  return node;
}

function button(name: string, words: string, hover: string, command: string, args: object): HTMLButtonElement {
  const node = document.createElement("button");
  node.type = "button";
  node.className = name;
  node.textContent = words;
  node.dataset.hover = hover;
  node.addEventListener("click", () => {
    if (pressed) return;
    pressed = true;
    invoke(command, { card: shown, ...args }).catch(() => { pressed = false; });
  });
  return node;
}

const later = () => button("later", "Later", "Put this away. Keebye stays quiet for half a minute.", "notice_later", {});

/** Who it is about, as a picture. Its name always stands beside it. */
function stage(run: Run, card: Card, size: "notice" | "row"): HTMLElement {
  const node = document.createElement("span");
  node.className = "stage";
  node.setAttribute("aria-hidden", "true");
  if (!run.crew || !CREW.includes(run.crew)) {
    node.append(targetIcon(run.name, "agent"));
    return node;
  }
  const state = card.kind === "ready" ? "ready" : "needs_you";
  // The figure of a card that arrives was at rest, and looks up.
  const wakes = size === "notice" && shown !== card.id;
  const member = figure(run.crew as FigureId, wakes ? "resting" : state, size);
  if (wakes) requestAnimationFrame(() => requestAnimationFrame(() => setFigure(member, state)));
  node.append(member);
  return node;
}

function single(card: Card, figures: boolean): Node[] {
  const [run] = card.runs;
  const words = document.createElement("div");
  words.className = "words";
  words.append(text("p", "title", card.title));
  if (!run) return [words];
  words.append(text("p", "project", run.project));
  if (card.question) words.append(text("p", "question", card.question));
  const open = button("open", "Open", "Go to it in the Factory.", "notice_open", { run: run.id });
  return [...(figures ? [stage(run, card, "notice")] : []), words, later(), open];
}

function several(card: Card, figures: boolean): Node[] {
  const head = document.createElement("div");
  head.className = "head";
  head.append(text("p", "title", card.title), later());
  const list = document.createElement("ul");
  for (const run of card.runs) {
    const row = button("run", "", "Go to it in the Factory.", "notice_open", { run: run.id });
    row.setAttribute("aria-label", `Open ${run.name}, ${run.project}`);
    row.append(...(figures ? [stage(run, card, "row")] : []), text("span", "name", run.name), text("span", "project", run.project), text("span", "go", "Open"));
    const item = document.createElement("li");
    item.append(row);
    list.append(item);
  }
  return [head, list, ...(card.more > 0 ? [text("p", "more", `and ${card.more} more in the Factory`)] : [])];
}

/** One short soft tone, made here. */
function play(): void {
  try {
    const context = sound = new AudioContext();
    const { currentTime: now, destination } = context;
    const volume = context.createGain();
    volume.gain.setValueAtTime(0, now);
    volume.gain.linearRampToValueAtTime(0.06, now + 0.03);
    volume.gain.exponentialRampToValueAtTime(0.0001, now + 0.5);
    const voice = context.createOscillator();
    voice.frequency.value = 587;
    voice.connect(volume).connect(destination);
    voice.onended = () => { if (sound === context) hush(); };
    voice.start();
    voice.stop(now + 0.5);
    void context.resume().catch(() => {});
  } catch {
    // Without speakers the card is all there is.
  }
}

function hush(): void {
  void sound?.close().catch(() => {});
  sound = undefined;
}

function draw({ card, figures }: View): void {
  pressed = false;
  root.hidden = !card;
  if (!card) {
    shown = undefined;
    root.replaceChildren();
    status.textContent = "";
    hush();
    return;
  }
  const many = card.runs.length > 1;
  root.dataset.kind = card.kind;
  root.classList.toggle("several", many);
  root.replaceChildren(...(many ? several : single)(card, figures));
  if (shown !== card.id) {
    // Another card arrives. One that only changed stays where it is.
    root.classList.remove("arrives");
    void root.offsetWidth;
    root.classList.add("arrives");
  }
  shown = card.id;
  // A card that comes back after a dictation has had its tone.
  if (card.tone && sounded !== card.id) {
    sounded = card.id;
    play();
  }
  const words = [card.title, ...(card.runs.length === 1 ? [card.runs[0].project] : [])].join(", ");
  if (status.textContent !== words) status.textContent = words;
  report(card.id);
}

/** Say where the card stands, as parts of the window, once it is drawn. */
function report(card: number): void {
  requestAnimationFrame(() => requestAnimationFrame(() => {
    if (shown !== card) return;
    const { left, top, right, bottom } = root.getBoundingClientRect();
    const area = [left / innerWidth, top / innerHeight, right / innerWidth, bottom / innerHeight];
    void invoke("notice_area", { card, area }).catch(() => {});
  }));
}

async function ask(): Promise<void> {
  const mine = ++generation;
  try {
    const view = await invoke<View>("notice_card");
    if (mine === generation) draw(view);
  } catch {
    // Without an answer the card stays as it is. The next change asks again.
  }
}

wireHover();
window.addEventListener("resize", () => { if (shown !== undefined) report(shown); });
// Listen first, then ask for what is already there.
void listen("notice-changed", ask).then(ask);
