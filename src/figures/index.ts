// The figure of Kee. It keeps one small light, and the light and the pose say
// how the work stands. Drawn here as SVG, so there is no picture to load.
//
// A change of state only writes `data-state`. The poses are in figures.css, and
// its transitions play the way from one to the next once. No timer is needed.

import { large, small } from "./kee";
import { draw } from "./vinyl";
import "./figures.css";

export type FigureState = "needs_you" | "ready" | "working" | "waiting" | "resting";

/**
 * 132 px on the empty page, 72 px in a notice, 28 px in a row. It is a picture
 * only: how the work stands is always written beside it.
 */
export function figure(state: FigureState, size: "large" | "notice" | "row"): HTMLElement {
  const node = document.createElement("span");
  node.className = "figure";
  node.dataset.size = size;
  node.setAttribute("aria-hidden", "true");
  node.innerHTML = size === "row" ? draw(28, small) : draw(132, large);
  setFigure(node, state);
  return node;
}

/** Bring the figure into another state. On the page it moves there once. */
export function setFigure(node: HTMLElement, state: FigureState): void {
  if (node.dataset.state !== state) node.dataset.state = state;
}
