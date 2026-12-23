// The same five for a row, 28 units wide and high. Drawn anew with few shapes:
// at this size the outline and the light have to be enough.

import type { FigureId } from "./index";
import { move, oval, type Vinyl } from "./vinyl";

const base = (v: Vinyl): string => v.flat("M4 24.5h20v1c0 1-1 1.5-2 1.5h-16c-1 0-2-.5-2-1.5z", "dark");
const dot = (x: number, y: number): string => `<circle cx="${x}" cy="${y}" r=".9" fill="#0a1330"/>`;

export const SMALL: Record<FigureId, (v: Vinyl) => string> = {
  lookout: v => base(v) + v.flat("M21.4 12h1.2l.4 12.5h-2z", "dark") + move("light", v.lamp(oval(22, 10, 3), [22, 10, 5.5])) +
    v.flat("M5 24.5C3.6 19 6 14.500 10 13.500C14.500 13 16 16 16 19L16.600 24.500z", "sand") +
    move("head", move("ear", v.flat("M9.500 9C6.500 6 6 3 7 .8C9.500 2 11 5 11.500 8z M12 8.500C10.500 5.500 10.800 2.500 12.200 .4C14.200 2.200 15 5.500 14.500 8.500z", "sand")), v.flat("M8.500 11C8.500 8 11 7 13.500 7.300C16.500 7.700 18.500 9.500 18.500 11.300C18.500 13.300 16 14.200 13.500 14.200C10.500 14.200 8.500 13 8.500 11z", "sand"), dot(15, 10.500)),
  reader: v => base(v) + move("neck", v.flat("M17 22C20 21 19 17 19.500 14.500L18.300 10.500h1.200L21 13.500C21.700 13.300 22.300 13.300 22.800 13.500L24.300 10.800h1.200L24.400 14.500C25.500 18 24 24.500 19 24.500z", "sand")) + v.flat("M2.500 24.500C3 22.500 5 21.800 8 21.800h12v2.700z", "sand") +
    v.flat(oval(11.500, 14, 9), "cobalt") + move("light", v.lamp(oval(11.500, 14, 6), [11.500, 14, 10])),
  planner: v => base(v) + `<path class="fig-thread" d="M4 23C.5 12 8 2 20 3.500" fill="none" stroke="#ecc79f" stroke-width="1"/>` + move("light", v.lamp(oval(21.500, 3.900, 2.800), [21.500, 3.900, 5.500])) +
    move("body", v.flat("M6 19C5 13.500 8 11.500 13 11.500C18 11.500 20 13 20 17V24.500h-4V21.500h-6V24.500h-4z", "night"), move("head", v.flat("M14 11C13 8.500 14.500 7.500 16 8.200C17.500 7.600 19 7.600 20 8C21.500 7.500 22.500 9 22 10.200L23 11.500C25 11.700 25.500 13.800 24.200 15C22 17 18 17.500 16 16.500C14 15.500 13.500 13 14 11z", "night"), `<circle cx="24.300" cy="12.700" r=".9" fill="#0a1330"/>`, `<circle cx="20.600" cy="12" r=".7" fill="#eef6ff"/>`)),
  designer: v => base(v) + move("tail", v.flat("M11 24.500C4 23.500 2 18 4 12.500C5 9 4.500 6.500 3 4C8 4 11 8 10.300 13C10 17 11.500 19 14 21z", "cobalt"), move("light", v.lamp("M4.600 10.700C5 8.500 4.500 6.500 3 4C7.500 4 10.300 7.200 10.400 11C8.500 11.900 6.300 11.800 4.600 10.700z", [6.500, 8, 7]))) +
    v.flat("M11.500 24.500C10.500 19 12 15 16 13.500C19.500 13 20.500 16 20.500 19L21 24.500z", "cobalt") + move("head", v.flat("M13.500 10L12.800 4.500L16.300 7.200L18.500 7L20.500 4.500L21 8.500L24.500 12.200C24.500 13.300 22.500 14 20.500 14.200C16.500 15 13 13.500 13.500 10z", "cobalt"), dot(19.300, 10.200)),
  writer: v => base(v) + v.flat("M8 17.500C5 17.500 2.500 16.500 1 14.500L8.500 13.500z", "moon") + move("head", move("letter", v.lamp("M19 10.500h8v6h-8z", [23, 13.500, 7])), v.flat("M11 15C11 12 12.500 11 13 9.500C14 6.500 18 6.500 19 9L20.800 10.300L19 11.200C18.700 12.500 18.500 14 18.500 16z", "moon"), dot(16.700, 9.300)) +
    v.flat("M5.500 15.500C8 12.500 11 12.500 13.500 12.500C16.500 12.500 18.500 13 18.500 15.500C18.500 20.500 16 24.500 12 24.500C8.500 24.500 6.500 21 5.500 15.500z", "moon"),
};
