// The crew: five small figures of one family, animals that people saw in the
// night sky. Each keeps one small light, and the light and the pose say how
// the work stands. Drawn here as SVG, so there is no picture to load.
//
// A change of state only writes `data-state`. The poses are in figures.css, and
// its transitions play the way from one to the next once. No timer is needed.

import { LARGE } from "./large";
import { SMALL } from "./small";
import { draw } from "./vinyl";
import "./figures.css";

export type FigureId = "lookout" | "reader" | "planner" | "designer" | "writer";
export type FigureState = "needs_you" | "ready" | "working" | "waiting" | "resting";

const NAMES: Record<FigureId, string> = {
  lookout: "Lookout", reader: "Second Reader", planner: "Planner", designer: "Designer", writer: "Writer",
};
const WORDS: Record<FigureState, string> = {
  needs_you: "needs you", ready: "ready", working: "working", waiting: "waiting for a limit", resting: "resting",
};

/**
 * One figure: 132 px on the shelf, 72 px in a notice, 28 px in a row. A screen
 * reader hears its name and state. Where both already stand beside it as text,
 * set `aria-hidden` on it.
 */
export function figure(id: FigureId, state: FigureState, size: "shelf" | "row" | "notice"): HTMLElement {
  const node = document.createElement("span");
  node.className = "figure";
  node.dataset.figure = id;
  node.dataset.size = size;
  node.setAttribute("role", "img");
  node.innerHTML = size === "row" ? draw(28, SMALL[id]) : draw(132, LARGE[id]);
  setFigure(node, state);
  return node;
}

/** Bring a figure into another state. On the page it moves there once. */
export function setFigure(el: HTMLElement, state: FigureState): void {
  if (el.dataset.state === state) return;
  el.dataset.state = state;
  el.setAttribute("aria-label", `${NAMES[el.dataset.figure as FigureId]}, ${WORDS[state]}`);
}
