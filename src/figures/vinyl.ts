// What all figures are made of: smooth vinyl with soft light from the upper
// left, and the last warm light of the evening low on the right.

/** Light, own colour, shadow. */
type Tone = readonly [string, string, string];
const TONES = {
  night: ["#7f9fe0", "#34519a", "#121d44"],
  cobalt: ["#97beff", "#3f74e0", "#17337f"],
  sand: ["#fff2df", "#eecba4", "#a06a54"],
  shell: ["#e3b593", "#b98262", "#6a4136"],
  moon: ["#ffffff", "#d9e4f6", "#7a92c0"],
  dark: ["#5b72a8", "#26365f", "#0b1330"],
  top: ["#61789f", "#3a4e80", "#1c2a54"],
  glass: ["#8fa3cf", "#42548a", "#16214a"],
} satisfies Record<string, Tone>;
/** The colours of the small light. Without one it is dark glass. */
const LIGHTS = {
  needs_you: ["#fff6de", "#ffc266", "#dd7a1f"],
  ready: ["#f0fff8", "#86e6bd", "#2c9c7e"],
  working: ["#f0f8ff", "#86c5ff", "#2f70d8"],
  waiting: ["#efe2d0", "#b79c83", "#6b5852"],
} satisfies Record<string, Tone>;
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
  /** The small light of the figure, in this outline. With a circle for its shine. */
  lamp(outline: string, shine: [x: number, y: number, r: number]): string;
  /** The same as a flat shape, for the small drawings. */
  flat(outline: string, tone: keyof typeof TONES): string;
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

let drawings = 0;

/** The SVG of one figure. Every drawing brings its own colours, under names no other drawing has. */
export function draw(size: number, paint: (vinyl: Vinyl) => string): string {
  const own = `fig${++drawings}`, tones = new Map<string, Tone>();
  let parts = 0, soft = false;
  const tone = (name: string, value: Tone) => { tones.set(name, value); return `url(#${own}-${name})`; };
  const blur = (name: "near" | "mid" | "far") => { soft = true; return `filter="url(#${own}-${name})"`; };
  const lit = (outline: string, shine?: [number, number, number]) => Object.entries(LIGHTS).map(([state, colors]) =>
    `<g class="fig-on" data-on="${state}">${shine && state === "needs_you" ? `<circle cx="${shine[0]}" cy="${shine[1]}" r="${shine[2]}" fill="url(#${own}-halo)"/>` : ""}<path d="${outline}" fill="${tone(state, colors)}"/></g>`).join("");

  const vinyl: Vinyl = {
    part(outline, name, { deep = 1, shade = .85, light = .75, warm = .65 } = {}) {
      const [bright, , dark] = TONES[name], clip = `${own}-c${++parts}`;
      // Everything around the part, moved a little and softened, is its shading.
      const around = (color: string, opacity: number, softness: "near" | "mid" | "far", x: number, y: number) =>
        `<path d="M-99-99h330v330h-330z${outline}" fill="${color}" fill-rule="evenodd" opacity="${opacity}" ${blur(softness)} transform="translate(${x * deep} ${y * deep})"/>`;
      return `<clipPath id="${clip}"><path d="${outline}"/></clipPath><path class="fig-line" d="${outline}" fill="${tone(name, TONES[name])}"/><g class="fig-soft" clip-path="url(#${clip})">` +
        around(dark, shade, "far", -6, -7) + around(bright, light, "mid", 3.2, 3.8) + around(WARM, warm, "near", -1.5, -1) + "</g>";
    },
    lamp: (outline, shine) => `<path class="fig-line" d="${outline}" fill="${tone("glass", TONES.glass)}"/>${lit(outline, shine)}`,
    flat: (outline, name) => `<path class="fig-line" d="${outline}" fill="${tone(name, TONES[name])}"/>`,
    spot: (x, y, rx, ry, strength = .55) => `<ellipse class="fig-soft" cx="${x}" cy="${y}" rx="${rx}" ry="${ry}" fill="#050b1f" opacity="${strength}" ${blur("near")}/>`,
    gloss: (x, y, rx, ry, turn, strength = .7) => `<ellipse class="fig-soft" cx="${x}" cy="${y}" rx="${rx}" ry="${ry}" transform="rotate(${turn} ${x} ${y})" fill="#fff" opacity="${strength}" ${blur("near")}/>`,
  };

  const body = paint(vinyl);
  const colors = [...tones].map(([name, [light, own_, dark]]) => `<radialGradient id="${own}-${name}" cx=".32" cy=".2" r="1"><stop stop-color="${light}"/><stop offset=".45" stop-color="${own_}"/><stop offset="1" stop-color="${dark}"/></radialGradient>`).join("");
  const halo = `<radialGradient id="${own}-halo"><stop offset=".25" stop-color="#ffc266" stop-opacity=".5"/><stop offset="1" stop-color="#ffc266" stop-opacity="0"/></radialGradient>`;
  const blurs = soft ? [["near", 1], ["mid", 3], ["far", 6]].map(([name, by]) => `<filter id="${own}-${name}" filterUnits="userSpaceOnUse" x="-20" y="-20" width="172" height="172"><feGaussianBlur stdDeviation="${by}"/></filter>`).join("") : "";
  return `<svg viewBox="0 0 ${size} ${size}" aria-hidden="true" focusable="false"><defs>${colors}${halo}${blurs}</defs>${body}</svg>`;
}
