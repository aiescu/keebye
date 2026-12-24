// The dashboard and the terminals are two windows that should feel like one
// that grows and shrinks. The terminals window has its full size from the start.
// Its page shows only the part where the dashboard stands and opens from there,
// or closes down to it. src-tauri/src/windows/stage.rs moves the windows.
//
// In between, both pages show the same plain ground in the same frame. That is
// the moment in which one window takes the place of the other. Until then the
// terminals page draws nothing (`body[data-unseen]`, from terminals.html): WebKit
// shows the last picture of a hidden page first, before it draws a new one.

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { prefersMotion } from "./motion";
import { supernova, type Supernova } from "./supernova";

interface Rect { left: number; top: number; width: number; height: number }

const EASE = "cubic-bezier(.3, 0, .1, 1)";
// The star of supernova.ts begins together with this and bursts after a third of
// a second. The frame arrives just then, and all of the content is there.
const OPEN = { duration: 420, delay: 60, easing: EASE };
const CLOSE = { duration: 340, delay: 60, easing: EASE };
/** The content over the plain ground. */
const COME = { duration: 200, delay: 220, easing: "ease-out" };
const GO = { duration: 100, easing: "ease-out" };
const DASHBOARD = { duration: 180, easing: "ease-out" };
/** The window goes well before this once its page has closed down. */
const GONE = 2000;
/** The styles are there long before this. The app shows the window by itself after three seconds. */
const STYLES = 500;
/** The app shows a window again before this, whatever happened. */
const AWAY = 8000;

const wait = (ms: number) => new Promise<void>(done => setTimeout(done, ms));
const shell = () => document.querySelector<HTMLElement>(".dashboard-shell")!;

const frame = () => new Promise<void>(done => { requestAnimationFrame(() => done()); });
/** A hidden window gets no frames, so this does not wait long for them. */
const soon = (frames: Promise<void>) => Promise.race([frames, wait(250)]);

/** `rect` as a clip, `edge` pixels further in than the frame. */
function clip(rect: Rect, edge = 0): string {
  const sides = [rect.top, window.innerWidth - rect.left - rect.width, window.innerHeight - rect.top - rect.height, rect.left];
  return `inset(${sides.map(side => `${Math.max(0, side) + edge}px`).join(" ")} round ${16 - edge}px)`;
}
const whole = (edge = 0) => clip({ left: 0, top: 0, width: window.innerWidth, height: window.innerHeight }, edge);

// --- The terminals ------------------------------------------------------------

/** Counts the movements. One that was interrupted does nothing more. */
let run = 0;
let playing: Animation[] = [];
let burst: Supernova | null = null;

/** The plain ground over the content, with the frame of the dashboard. */
function cover(): { frame: HTMLElement; ground: HTMLElement } {
  let frame = document.querySelector<HTMLElement>(".stage-cover");
  if (!frame) {
    frame = document.createElement("div");
    frame.className = "stage-cover";
    frame.append(document.createElement("div"));
    // It takes the clicks for what nobody can see, but not the keyboard.
    frame.addEventListener("mousedown", event => event.preventDefault());
    shell().append(frame);
  }
  return { frame, ground: frame.firstElementChild as HTMLElement };
}

function show(at: (edge?: number) => string, covered: boolean): void {
  const { frame, ground } = cover();
  document.body.dataset.stage = "";
  shell().style.clipPath = at();
  ground.style.clipPath = at(1);
  frame.style.opacity = covered ? "1" : "0";
}

function stop(): void {
  for (const animation of playing) animation.cancel();
  playing = [];
}

/** From where everything is now to another state. */
async function move(at: (edge?: number) => string, covered: boolean, travel: KeyframeAnimationOptions, fade: KeyframeAnimationOptions): Promise<void> {
  const { frame, ground } = cover();
  const now = [shell(), ground, frame].map(node => { const { clipPath, opacity } = getComputedStyle(node); return { node, clipPath, opacity }; });
  stop();
  show(at, covered);
  playing = now.map(({ node, clipPath, opacity }) => node === frame
    ? node.animate([{ opacity }, { opacity: node.style.opacity }], { fill: "backwards", ...fade })
    : node.animate([{ clipPath }, { clipPath: node.style.clipPath }], { fill: "backwards", ...travel }));
  const length = Math.max(...[travel, fade].map(({ duration, delay }) => Number(duration) + (delay ?? 0)));
  // An animation in a window that nobody sees may never end.
  await Promise.race([Promise.all(playing.map(each => each.finished)).catch(() => {}), wait(length + 200)]);
}

/** The page as it is without any movement. */
function rest(): void {
  stop();
  document.querySelector(".stage-cover")?.remove();
  shell().style.clipPath = "";
  delete document.body.dataset.stage;
  delete document.body.dataset.unseen;
}

/** The terminals page comes in. Called once, when it starts. `styled` settles when its styles are there. */
export async function enter(styled?: Promise<unknown>): Promise<void> {
  const mine = ++run;
  const entrance = await invoke<{ from: Rect; nova: boolean } | null>("terminals_entrance").catch(() => null);
  if (mine !== run) return;
  // Without one the window is on the screen, or the app shows it by itself.
  if (!entrance) return rest();
  // Without its styles the first picture would be plain text, and the star would not find its size.
  await Promise.race([styled, wait(STYLES)]);
  if (mine !== run) return;
  const moves = prefersMotion();
  if (moves) show(edge => clip(entrance.from, edge), true);
  // The first star takes a moment to get ready. Meanwhile the window comes.
  if (moves && entrance.nova) {
    try {
      burst = supernova(shell());
      void burst.done.then(() => { burst = null; });
    } catch { /* The page opens without it. */ }
  }
  await invoke("terminals_show").catch(() => {});
  await soon(frame());
  if (mine !== run) return;
  // The window is on the screen, still empty. With this frame the page is there,
  // and with the next one it begins to move.
  delete document.body.dataset.unseen;
  await soon(frame());
  if (mine !== run) return;
  if (moves) {
    burst?.start();
    const over = cover().frame;
    setTimeout(() => { over.style.pointerEvents = "none"; }, COME.delay);
    await move(whole, false, OPEN, COME);
    if (mine !== run) return;
  }
  rest();
  await invoke("terminals_settled").catch(() => {});
}

/** Back to the dashboard. The terminals go on. Rejects if there is no way back. */
export async function leave(): Promise<void> {
  const before = run;
  const exit = await invoke<{ to: Rect } | null>("terminals_leave");
  // Not now, or the question whether to quit came first.
  if (!exit || before !== run) return;
  const mine = ++run;
  burst?.end();
  if (prefersMotion()) {
    if (!shell().style.clipPath) show(whole, false);
    await move(edge => clip(exit.to, edge), true, CLOSE, GO);
    if (mine !== run) return;
  }
  await invoke("terminals_left").catch(() => {});
  await wait(GONE);
  if (mine === run) rest();
}

/** The whole page, at once: there is something to answer. */
export function stay(): void {
  run++;
  burst?.end();
  rest();
}

// --- The dashboard --------------------------------------------------------------

let late: ReturnType<typeof setTimeout> | undefined;

/** Nothing but the plain ground, or the content again. */
function away(on: boolean): void {
  clearTimeout(late);
  const body = document.body;
  if (on) {
    if (!prefersMotion()) return;
    // In a hidden window a fade would only begin when it is shown.
    body.dataset.away = document.hidden ? "now" : "";
    late = setTimeout(() => away(false), AWAY);
  } else if (body.dataset.away !== undefined) {
    delete body.dataset.away;
    for (const part of shell().children) part.animate([{ opacity: 0 }, { opacity: 1 }], DASHBOARD);
  }
}

/** What is in front in the Factory when its page starts: "panes", "kee" for the first page, or the ID of a chat. */
export const FRONT = "keebye.factory.front";

/** Opens the Factory in the place of the dashboard, with `front` in front or else what was there last. Rejects if that failed. */
export async function giveWay(front?: string): Promise<void> {
  // Its page is a new one each time and reads this first.
  if (front) try { localStorage.setItem(FRONT, front); } catch { /* Then it comes up as it was left. */ }
  away(true);
  try { await invoke("open_terminals"); }
  catch (error) { away(false); throw error; }
}

/** The app says when the dashboard goes and comes, and waits until it has drawn itself. */
export function wireDashboardStage(): void {
  let told = false;
  const ready = () => invoke<boolean>("dashboard_ready");
  void listen<boolean>("dashboard-content", async ({ payload }) => {
    told = true;
    if (!payload) return away(true);
    await soon(frame().then(frame));
    void ready().catch(() => {});
    away(false);
  }).then(ready).then(plain => { if (plain && !told) away(true); }).catch(() => {});
}
