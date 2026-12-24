// Kee: the hare people see in the moon. It sits up and listens beside its lamp.
// Drawn twice, because at 28 px the outline and the light have to be enough.
// The joints lie in the same places, so one set of poses moves both.

import { eye, move, oval, type Vinyl } from "./vinyl";

const line = (d: string, color: string, width: number, opacity = 1): string =>
  `<path class="fig-thread" d="${d}" fill="none" stroke="${color}" stroke-width="${width}" stroke-linecap="round" stroke-linejoin="round" opacity="${opacity}"/>`;
/** The round base it stands on, with the shadow it throws. */
const base = (v: Vinyl): string => v.ground(72, 121, 56, 10) +
  v.side("M29 111v5c0 5 16.5 9 37 9s37-4 37-9v-5z") + v.part(oval(66, 111, 37, 8.6), "top", { deep: .4, shade: .5, light: .3, warm: 0 }) +
  line("M30 113.2C35 117.3 49 120 66 120S97 117.3 102 113.2", "#a9bdea", .7, .4);

/** 132 units wide and high. */
export const large = (v: Vinyl): string => base(v) + v.spot(55, 113, 29, 4.5) + v.spot(103, 110, 5, 2) + move("light", v.shine(103, 45, 30)) +
  move("light", v.part("M101.8 54h2.4v30h-2.4z", "shell", { deep: .1 }), v.lamp(oval(103, 45, 10)),
    `<g class="fig-soft" fill="#5a2c12" opacity=".13"><circle cx="106" cy="42" r="2.3"/><circle cx="101" cy="49.5" r="1.7"/><circle cx="107.5" cy="49" r="1.2"/></g>`, v.gloss(99, 41, 2.8, 1.9, -40, .9)) +
  v.part("M100.4 76h5.2l.6 33c0 2-6.4 2-6.4 0z", "dark", { deep: .3 }) +
  move("body", v.part(oval(27, 99, 7.5), "moon", { deep: .4 }),
    v.part("M28 107C22 87 30 68 47 63C62 59 70 67 71 81C72 92 71 100 74 106C75 110 72 112 68 112H37C31 112 29 111 28 107Z", "sand"),
    v.part(oval(44, 95, 17.5), "sand", { shade: .5, light: .45, warm: .2 }), v.part("M32 112C32 106.5 40 105 49 106C55 107 57 112 55 112Z", "sand", { deep: .4 })) +
  v.spot(61, 66, 14, 3.5, .28) +
  move("head", move("ear-far", v.part("M47 42C36 34 28 21 30 10C31 5 36 4 40 8C49 15 55 28 56 38Z", "shell", { deep: .5 })),
    move("ear", v.part("M53 40C43 29 39 14 44 5C46 1 51 0 55 4C64 12 67 26 66 37C64 43 56 44 53 40Z", "sand", { deep: .6 }), v.part("M55 34C49 26 46 15 48.5 8.5C56 13 61 25 61 34C60 37 57 37 55 34Z", "shell", { deep: .3, warm: .2 })),
    v.part("M39 51C39 38 50 31 62 32C75 33 86 42 86 51.5C86 61 75 66 62 66C48 66 39 61 39 51Z", "sand"), v.gloss(53, 39, 7, 3, -22, .55),
    eye(69, 48, 3.2), `<path class="fig-dark" d="M83.5 48.5c2.2 0 3.2 1.5 2.7 3.2c-1.7.6-3.7-.7-3.9-2.2c0-.6.5-1 1.2-1z" fill="#6d4438"/>`);

const smallBase = (v: Vinyl): string => v.side("M5 23.3v1.2c0 1.3 4 2.2 9 2.2s9-.9 9-2.2v-1.2z") + v.flat(oval(14, 23.3, 9, 1.9), "top");
/** 28 units wide and high. */
export const small = (v: Vinyl): string => smallBase(v) + move("light", v.shine(22.6, 8.8, 6.5), line("M22.6 11v6", "#b98262", .8), v.lamp(oval(22.6, 8.8, 3))) + line("M22.6 16.5v6.3", "#4a609a", 1.4) +
  move("body", v.flat(oval(4.9, 21, 1.7), "moon"), v.flat("M5.7 23.2C4.3 18.5 6 14 10 13C13.5 12.3 15.3 14.5 15.5 18C15.6 20.5 15.5 21.8 16 22.7C16.2 23.6 15.6 24 14.8 24H7.6C6.4 24 5.9 23.9 5.7 23.2z", "sand")) +
  move("head", move("ear-far", v.flat(oval(9, 5, 1.7, 4.5, -24), "shell")), move("ear", v.flat(oval(12, 4.5, 1.9, 4.7, -6), "sand")),
    v.flat("M7.8 11C7.8 8.2 10.3 6.8 13 7C16.2 7.2 18.6 9 18.6 11C18.6 13.2 16.2 14.3 13.3 14.3C10 14.3 7.8 13.2 7.8 11z", "sand"), eye(14.8, 10.3, 1));
