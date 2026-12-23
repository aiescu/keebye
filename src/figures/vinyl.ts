// What all figures are made of: smooth vinyl with soft light from the upper
// left, and the last warm light of the evening low on the right.
//
// No filter anywhere: WebKit paints a page with hundreds of blurs so slowly
// that it stays half empty for seconds. What looks soft is a stack of faint
// strokes along the edge of a part, inside its own outline.

/** Light, own colour, shadow. */
type Tone = readonly [string, string, string];
const TONES = {
  night: ["#7f9fe0", "#34519a", "#121d44"],
  cobalt: ["#97beff", "#3f74e0", "#17337f"],
  sand: ["#fff2df", "#eecba4", "#a06a54"],
  shell: ["#e3b593", "#b98262", "#6a4136"],
  moon: ["#ffffff", "#d9e4f6", "#7a92c0"],
  mist: ["#f2f7ff", "#b4cbf2", "#5f7dbb"],
  dark: ["#5b72a8", "#26365f", "#0b1330"],
  top: ["#7088b8", "#465b92", "#22326a"],
  glass: ["#8fa3cf", "#42548a", "#16214a"],
} satisfies Record<string, Tone>;
/** The colours of the small light. Without one it is dark glass. */
const LIGHTS = {
  needs_you: ["#fff6de", "#ffc266", "#dd7a1f"],
  ready: ["#f0fff8", "#86e6bd", "#2c9c7e"],
  working: ["#f0f8ff", "#86c5ff", "#2f70d8"],
  waiting: ["#efe2d0", "#b79c83", "#6b5852"],
} satisfies Record<string, Tone>;
type State = keyof typeof LIGHTS;
const WARM = "#ffb98c";

export interface Look {
  /** How thick the part is. A thin one has narrow shading. */
  deep?: number;
  shade?: number;
  light?: number;
  warm?: number;
}

export interface Vinyl {
  /** A solid part from its outline. */
  part(outline: string, tone: keyof typeof TONES, look?: Look): string;
  /** The small light of the figure, in this outline. A mark can be lit in some states only. */
  lamp(outline: string, states?: State[]): string;
  /** What the light throws around itself when the figure needs you. It lies behind everything else. */
  shine(x: number, y: number, r: number): string;
  /** The side of the round base. */
  side(outline: string): string;
  /** A part with one gradient and no edges, for the small drawings. */
  flat(outline: string, tone: keyof typeof TONES): string;
  /** The shadow of the base on the shelf. */
  ground(x: number, y: number, rx: number, ry: number): string;
  /** A soft dark spot where something stands. */
  spot(x: number, y: number, rx: number, ry: number, strength?: number): string;
  /** A bright spot on the vinyl. */
  gloss(x: number, y: number, rx: number, ry: number, turn: number, strength?: number): string;
}

/** Something that moves as one. The poses in figures.css use the name. */
export const move = (name: string, ...inside: string[]): string => `<g class="fig-${name}">${inside.join("")}</g>`;

/** The outline of an ellipse. */
export function oval(x: number, y: number, rx: number, ry = rx, turn = 0): string {
  const a = turn * Math.PI / 180, dx = +(rx * Math.cos(a)).toFixed(2), dy = +(rx * Math.sin(a)).toFixed(2);
  return `M${x - dx} ${y - dy}A${rx} ${ry} ${turn} 1 0 ${x + dx} ${y + dy}A${rx} ${ry} ${turn} 1 0 ${x - dx} ${y - dy}Z`;
}

/** An open eye and a closed one in the same place. The state says which one shows. */
export const eye = (x: number, y: number, r: number): string =>
  `<g class="fig-open"><circle cx="${x}" cy="${y}" r="${r}" fill="#0a1330"/><circle cx="${x - r * .32}" cy="${y - r * .4}" r="${r * .34}" fill="#fff"/></g>` +
  `<path class="fig-shut" d="M${x - r * 1.15} ${y - r * .1}q${r * 1.15} ${r * 1.3} ${r * 2.3} 0" fill="none" stroke="#0a1330" stroke-width="${r * .5}" stroke-linecap="round"/>`;

/**
 * An edge that fades inward: strokes from narrow to `wide`, one for about every
 * `step`, that together reach `strength`. Thin parts need only a few.
 */
function fade(outline: string, color: string, wide: number, step: number, strength: number): string {
  const count = Math.max(1, Math.round(wide / step)), each = 1 - (1 - strength) ** (1 / count);
  return Array.from({ length: count }, (_, i) => `<path d="${outline}" stroke="${color}" stroke-width="${+(wide * (i + 1) / count).toFixed(2)}" stroke-opacity="${each.toFixed(3)}"/>`).join("");
}

let drawings = 0;

/** The SVG of one figure. Every drawing brings its own colours, under names no other drawing has. */
export function draw(size: number, paint: (vinyl: Vinyl) => string): string {
  const own = `fig${++drawings}`, defs = new Map<string, string>();
  let parts = 0;
  /** Use a gradient, and write it down the first time. */
  const ink = (name: string, kind: "linear" | "radial", place: string, stops: [number, string, number?][]) => {
    defs.set(name, `<${kind}Gradient id="${own}-${name}" ${place}>${stops.map(([at, color, opacity]) => `<stop offset="${at}" stop-color="${color}"${opacity === undefined ? "" : ` stop-opacity="${opacity}"`}/>`).join("")}</${kind}Gradient>`);
    return `url(#${own}-${name})`;
  };
  const tone = (name: string, [bright, color, dark]: Tone) => ink(name, "radial", `cx=".32" cy=".2" r="1"`, [[0, bright], [.4, color], [.95, dark]]);
  const across = (name: string, stops: [number, string, number][]) => ink(name, "linear", `x1=".12" y1=".04" x2=".88" y2=".96"`, stops);
  const soft = (name: string, color: string) => ink(name, "radial", "", [[0, color, 1], [.4, color, .8], [.72, color, .28], [1, color, 0]]);
  const on = (state: State, inside: string) => `<g class="fig-on" data-on="${state}">${inside}</g>`;

  const vinyl: Vinyl = {
    part(outline, name, { deep = 1, shade = 1, light = 1, warm = 1 } = {}) {
      const [bright, , dark] = TONES[name], clip = `${own}-c${++parts}`;
      return `<clipPath id="${clip}"><path d="${outline}"/></clipPath><path class="fig-line" d="${outline}" fill="${tone(name, TONES[name])}"/><g class="fig-soft" fill="none" clip-path="url(#${clip})">` +
        fade(outline, across(name + "-shade", [[.3, dark, 0], [.62, dark, .55], [1, dark, 1]]), 19 * deep, 3.2, .58 * shade) +
        fade(outline, across(name + "-light", [[0, bright, 1], [.45, bright, .3], [.6, bright, 0]]), 9 * deep, 2.4, .55 * light) +
        // White on a bright page needs an edge of its own.
        (name === "moon" ? fade(outline, dark, 2.2, 1, .5) : "") +
        fade(outline, ink("warm", "linear", `x1=".1" y1=".3" x2=".95" y2=".78"`, [[.6, WARM, 0], [1, WARM, 1]]), 5.5 * deep, 1.8, .62 * warm) + "</g>";
    },
    lamp: (outline, states = Object.keys(LIGHTS) as State[]) => `<path class="fig-line" d="${outline}" fill="${tone("glass", TONES.glass)}"/>` +
      states.map(state => on(state, `<path d="${outline}" fill="${tone(state, LIGHTS[state])}"/>`)).join(""),
    shine: (x, y, r) => on("needs_you", `<circle class="fig-soft" cx="${x}" cy="${y}" r="${r}" fill="${ink("halo", "radial", "", [[.25, "#ffc266", .5], [1, "#ffc266", 0]])}"/>`),
    side: outline => `<path class="fig-line" d="${outline}" fill="${ink("side", "linear", "", [[0, "#1b284d"], [.26, "#4a609a"], [.6, "#1a264b"], [.88, "#151f40"], [1, "#6a5566"]])}"/>`,
    flat: (outline, name) => `<path class="fig-line" d="${outline}" fill="${tone(name, TONES[name])}"/>`,
    ground: (x, y, rx, ry) => `<ellipse class="fig-soft" cx="${x}" cy="${y}" rx="${rx}" ry="${ry}" fill="${ink("ground", "radial", "", [[.3, "#050a18", .5], [.7, "#050a18", .16], [1, "#050a18", 0]])}"/>`,
    spot: (x, y, rx, ry, strength = .6) => `<ellipse class="fig-soft" cx="${x}" cy="${y}" rx="${+(rx * 1.15).toFixed(1)}" ry="${+(ry * 1.35).toFixed(1)}" fill="${soft("dusk", "#050b1f")}" opacity="${strength}"/>`,
    gloss: (x, y, rx, ry, turn, strength = .7) => `<ellipse class="fig-soft" cx="${x}" cy="${y}" rx="${+(rx * 1.3).toFixed(1)}" ry="${+(ry * 1.4).toFixed(1)}" transform="rotate(${turn} ${x} ${y})" fill="${soft("gloss", "#fff")}" opacity="${strength}"/>`,
  };

  const body = paint(vinyl);
  return `<svg viewBox="0 0 ${size} ${size}" aria-hidden="true" focusable="false"><defs>${[...defs.values()].join("")}</defs>${body}</svg>`;
}
