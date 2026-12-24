// The line of the voice as a drawing: one bar per value on a slow wave, and a
// dot for a silent one. Account draws the days of a month with it, Invite
// friends the words of the message. It is a picture; what it says stands beside
// it in words.

export interface RibbonShape { width: number; height: number; weight: number }

const SVG = "http://www.w3.org/2000/svg";
const node = (name: string, attributes: Record<string, string | number>): SVGElement => {
  const element = document.createElementNS(SVG, name);
  for (const [key, value] of Object.entries(attributes)) element.setAttribute(key, String(value));
  return element;
};

/** Bar lengths between the thickness of the line and `most`, by share of the largest value. */
export function barLengths(values: number[], least: number, most: number): number[] {
  const max = Math.max(0, ...values);
  return values.map(value => value > 0 ? least + (most - least) * Math.pow(value / max, .8) : 0);
}

let drawn = 0;
/** Draw `values` from left to right, `pitch` apart. */
export function drawRibbon(host: Element, values: number[], { width, height, weight }: RibbonShape, pitch = width / Math.max(1, values.length)): void {
  const id = `ribbon-${++drawn}`;
  const svg = node("svg", { viewBox: `0 0 ${width} ${height}`, fill: "none", "aria-hidden": "true" });
  const color = node("linearGradient", { id, gradientUnits: "userSpaceOnUse", x1: 0, y1: 0, x2: width, y2: 0 });
  for (const step of [1, 2, 3, 4]) color.append(node("stop", { offset: [0, .5, .74, 1][step - 1], class: `ribbon-${step}` }));
  const defs = node("defs", {});
  defs.append(color);
  const lines = node("g", { stroke: `url(#${id})`, "stroke-linecap": "round" });
  const middle = height / 2;
  const wave = (x: number, turns: number, phase: number) => Math.sin(x / width * Math.PI * turns + phase);
  for (const [size, phase, opacity] of [[.34, .5, .34], [.24, 2.3, .2]]) {
    let d = "";
    for (let step = 0; step <= 48; step++) {
      const x = width * step / 48;
      d += `${step ? "L" : "M"}${x.toFixed(1)} ${(middle + height * size * wave(x, 2.4, phase)).toFixed(1)}`;
    }
    lines.append(node("path", { d, opacity, class: "ribbon-flow" }));
  }
  const lengths = barLengths(values, weight * 1.6, height * .74);
  lengths.forEach((length, index) => {
    const x = (index + .5) * pitch, y = middle + height * .11 * wave(x, 2.1, 2.6);
    // A line of no length with a round end is a dot.
    lines.append(node("line", {
      x1: x.toFixed(1), x2: x.toFixed(1), y1: (y - length / 2).toFixed(1), y2: (y + length / 2 + (length ? 0 : .01)).toFixed(1),
      "stroke-width": weight, class: length ? "ribbon-bar" : "ribbon-dot",
    }));
  });
  svg.append(defs, lines);
  host.replaceChildren(svg);
}
