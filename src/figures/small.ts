// The same five for a row, 28 units wide and high. Drawn anew with few shapes:
// at this size the outline and the light have to be enough. The joints lie
// where the large ones have theirs, so one set of poses moves both.

import type { FigureId } from "./index";
import { eye, move, oval, type Vinyl } from "./vinyl";

const INK = "#0a1330";
const base = (v: Vinyl): string => v.side("M5 23.3v1.2c0 1.3 4 2.2 9 2.2s9-.9 9-2.2v-1.2z") + v.flat(oval(14, 23.3, 9, 1.9), "top");
const line = (d: string, color: string, width: number): string => `<path class="fig-thread" d="${d}" fill="none" stroke="${color}" stroke-width="${width}" stroke-linecap="round" stroke-linejoin="round"/>`;
const dot = (x: number, y: number, r: number): string => `<circle class="fig-dark" cx="${x}" cy="${y}" r="${r}" fill="${INK}"/>`;

export const SMALL: Record<FigureId, (v: Vinyl) => string> = {
  lookout: v => base(v) + move("light", v.shine(22.6, 8.8, 6.5), line("M22.6 11v6", "#b98262", .8), v.lamp(oval(22.6, 8.8, 3))) + line("M22.6 16.5v6.3", "#4a609a", 1.4) +
    move("body", v.flat(oval(4.9, 21, 1.7), "moon"), v.flat("M5.7 23.2C4.3 18.5 6 14 10 13C13.5 12.3 15.3 14.5 15.5 18C15.6 20.5 15.5 21.8 16 22.7C16.2 23.6 15.6 24 14.8 24H7.6C6.4 24 5.9 23.9 5.7 23.2z", "sand")) +
    move("head", move("ear-far", v.flat(oval(9, 5, 1.7, 4.5, -24), "shell")), move("ear", v.flat(oval(12, 4.5, 1.9, 4.7, -6), "sand")),
      v.flat("M7.8 11C7.8 8.2 10.3 6.8 13 7C16.2 7.2 18.6 9 18.6 11C18.6 13.2 16.2 14.3 13.3 14.3C10 14.3 7.8 13.2 7.8 11z", "sand"), eye(14.8, 10.3, 1)),
  reader: v => base(v) + v.shine(11, 14.2, 11.5) +
    move("neck", move("stalk-far", line("M21.8 14.6L23.2 10.6", "#c99a76", 1.2), dot(23.3, 10.3, 1.1)), move("stalk", line("M20 14.6L19 10", "#eecba4", 1.2), dot(18.9, 9.7, 1.1)),
      v.flat("M14 22.5C17.5 22 17.8 18.5 18.2 16C18.7 13 22.8 12.7 23.6 15.3C24.5 18 23.2 22.5 20.8 23.7C18.5 24.5 14.3 24.3 14 22.5z", "sand")) +
    move("foot", v.flat("M3 23.9C3.4 22 6 21 9 21H18.5C21.5 21 21.3 23.9 18.3 23.9z", "sand")) +
    move("shell", v.flat(oval(11, 14.2, 8.3), "cobalt"), move("light", v.lamp(oval(11, 14.2, 5.9))), line("M11 14.2c0-1 1.5-.9 1.6.3c.1 1.6-1.9 2.2-3.2 1c-1.6-1.6-.6-4.3 1.9-4.5", "#fff", .8)),
  planner: v => base(v) + line("M5.7 23C.8 12.5 8 2.5 20 3.9", "#eecba4", .9) + move("light", v.shine(21.5, 4, 6.3), v.lamp(oval(21.5, 4, 2.7))) +
    move("stand", v.flat("M5.7 19.5C5 14.8 8 12.3 12.3 12.3C16.3 12 19.3 13.2 19.3 17V22.8C19.3 24.3 15.7 24.3 15.5 22.8L15.3 21.8H9.7L9.5 22.8C9.3 24.3 5.9 24.3 5.9 22.8z", "night")) +
    move("lie", v.flat("M5 21C5 17.5 8 15.8 12 15.8C16.2 15.7 19.4 17.3 19.5 20.6C19.6 23 18.5 23.9 16.3 23.9H7.6C5.9 23.9 5 22.8 5 21z", "night")) +
    move("head", v.flat(oval(19.2, 8.6, 1.5), "night"), v.flat(oval(13.8, 9.2, 1.8), "night"), v.flat(oval(16.7, 12.3, 4.5, 4.2), "night"), v.flat(oval(21, 13.8, 2.7, 2.2), "cobalt"), dot(22.9, 12.7, .9), eye(18, 11, .9)),
  designer: v => base(v) + move("stand", move("tail", v.shine(7, 8, 8), v.flat("M12 23.2C5 22.8 2.5 17.8 4.7 13C6 9.5 5.5 7 3.6 4.6C8.5 4.4 11.5 8.7 10.6 13.2C10 16.5 11.5 18.7 14 20.4z", "cobalt"), move("light", v.lamp("M5.4 11.2C6 8.7 5.5 7 3.6 4.6C8.3 4.4 11 7.8 10.8 11.7C9.2 12.7 7 12.4 5.4 11.2z"))),
      v.flat("M11.3 22.8C10 18.5 11.7 14.9 15.3 13.8C18.5 13.2 19.8 15.7 19.8 18.3C19.8 20.4 19.5 21.7 20.2 22.7C20.4 23.6 19.8 23.9 19 23.9H12.7C11.7 23.9 11.5 23.7 11.3 22.8z", "cobalt")) +
    move("lie", v.flat("M5.7 20.5C5.7 17 8.7 15.3 12.7 15.3C17 15.3 20.8 17.4 20.8 20.6C20.8 23 19 23.9 16.5 23.9H9.3C7 23.9 5.7 22.5 5.7 20.5z", "cobalt")) +
    move("head", v.flat("M18 7C18.2 5.3 19 4 20.2 3.3C20.7 3.1 20.9 3.4 21 3.8C21.3 5.5 21.1 7.2 20.3 8.9z", "night"), v.flat("M13.2 9C12.5 6.7 12.5 4.5 13.2 3C13.4 2.6 13.9 2.6 14.3 2.9C16 4 17.3 5.6 17.8 7.3z", "cobalt"),
      v.flat("M12.5 10C12 8 15.2 6.2 17.8 6.5C20 6.8 21 8.7 22 10C22.5 10.9 23.9 11.5 24.3 12.2C24 13.3 22.2 13.9 20.4 14.1C17 15 13 13.2 12.5 10z", "cobalt"),
      v.flat("M24.3 12.2C22.5 11.2 20.8 11.3 19.5 11.9C17.8 12.5 16 12.4 14.2 12.5C15.8 14.1 18.3 14.7 20.4 14.2C22.2 13.9 23.9 13.3 24.3 12.2z", "moon"), dot(23.9, 11.9, .8), eye(19.4, 9.8, .9)) +
    move("lie", v.flat("M4.9 21.7C5.3 19.5 7.6 19.1 10.2 20.5C12.7 21.7 16 21.6 18.6 20.1C20.7 19.1 22.5 20 22.5 21.5C22.3 23.3 19 24.5 14 24.5C8.9 24.5 4.9 23.7 4.9 21.7z", "cobalt"), v.lamp("M18.6 20.1C20.7 19.1 22.5 20 22.5 21.5C22.3 22.7 20.7 23.6 18.2 24C19 22.7 19.2 21.3 18.6 20.1z")),
  writer: v => base(v) + move("letter", v.shine(23, 12.6, 7)) + v.flat("M8 18.3C5.7 19.9 2.9 19.8 1 18.2C.8 17.7 1 17.3 1.5 17.2C4 16.9 6.1 15.7 8 14z", "mist") +
    v.flat("M5.7 17C6.5 13.7 9.3 12.3 12.7 12.1C16.5 11.9 18.7 13.6 18.7 16.6C18.7 20.6 15.9 23.7 12.3 23.7C8.7 23.7 5.9 20.8 5.7 17z", "moon") +
    move("wing", v.flat("M4.2 16.8C6.8 13.5 11.5 13.3 14 15.2C15.5 16.6 15 18.7 13 19.5C9.5 21.3 5 20.3 4.2 16.8z", "mist")) +
    move("head", v.flat("M18.9 9.3L21.4 10.6C21.6 10.8 21.5 11 21.3 11L18.9 11.6z", "sand"), v.flat(oval(16, 10.4, 3.9), "moon"), eye(17.5, 9.9, .95)) +
    move("letter", v.lamp("M20.2 9.8h6.8a.6.6 0 0 1 .6.6v4.4a.6.6 0 0 1-.6.6h-6.8a.6.6 0 0 1-.6-.6v-4.4a.6.6 0 0 1 .6-.6z"), line("M19.9 10.1L23.6 13L27.3 10.1", "#4a3a5a", .5)),
};
