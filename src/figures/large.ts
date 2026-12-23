// The five figures for the shelf and the notice, 132 units wide and high.

import type { FigureId } from "./index";
import { eye, move, oval, type Vinyl } from "./vinyl";

/** The round base that all of them stand on, with the shadow it throws. */
const base = (v: Vinyl): string =>
  `<ellipse class="fig-ground" cx="71" cy="121" rx="50" ry="8"/>` +
  v.part("M29 111v5c0 5 16.5 9 37 9s37-4 37-9v-5z", "dark", { deep: .5 }) + v.part(oval(66, 111, 37, 8.6), "top", { deep: .4, shade: .5, light: .3, warm: .2 });
const thread = (d: string, color: string, width: number, opacity = 1): string =>
  `<path class="fig-thread" d="${d}" fill="none" stroke="${color}" stroke-width="${width}" stroke-linecap="round" stroke-linejoin="round" opacity="${opacity}"/>`;

export const LARGE: Record<FigureId, (v: Vinyl) => string> = {
  /** The hare people see in the moon. It sits up and listens beside its lamp. */
  lookout: v => base(v) + v.spot(52, 112, 24, 4) +
    v.part("M99 111l1.4-58h3.2l1.4 58z", "dark", { deep: .2 }) + move("light", v.lamp(oval(102, 46, 9), [102, 46, 25]), v.gloss(98.5, 42.5, 2.6, 1.8, -40, .9)) +
    v.part(oval(33, 100, 7), "moon", { deep: .4 }) +
    v.part("M34 108C28 88 36 68 52 62C66 58 74 66 75 80C76 92 75 100 78 106C79 110 76 112 72 112L42 112C37 112 35 111 34 108z", "sand") +
    v.part(oval(49, 95, 17), "sand", { shade: .6, light: .5, warm: .3 }) + v.part("M36 112C36 107 44 105 54 106C60 107 62 112 60 112z", "sand", { deep: .4 }) +
    move("head", move("ear-far", v.part("M52 36C40 28 34 14 38 4C48 8 58 22 60 36z", "shell", { deep: .4 })), move("ear", v.part("M58 38C50 26 48 10 54 1C62 7 68 22 68 36z", "sand", { deep: .5 })),
      v.part("M46 50C46 38 56 32 67 34C78 36 87 44 87 51C87 59 78 63 67 63C54 63 46 59 46 50z", "sand"), eye(71, 47, 2.8), `<ellipse cx="86" cy="50" rx="2.2" ry="1.8" fill="#6d4438"/>`),
  /** The snail from the margins of old books. It goes along the line and looks through its shell. */
  reader: v => base(v) + v.spot(66, 112, 36, 4) +
    move("neck", move("stalk", v.part("M93 66C92 58 90 52 88 47h3C94 52 97 58 98 65z", "sand", { deep: .2 }), eye(89, 46, 3.2)), move("stalk-far", v.part("M101 65C102 58 104 53 107 49l2.6 1.4C107 55 106 60 106 66z", "sand", { deep: .2 }), eye(109, 49, 3.2)),
      v.part("M70 100C82 102 84 84 86 74C88 62 104 60 108 70C112 82 106 104 96 110C88 114 72 112 70 100z", "sand")) +
    v.part("M22 111C24 104 34 100 46 100L84 100C98 100 96 112 84 112L26 112z", "sand", { deep: .5 }) +
    move("shell", v.part(oval(56, 68, 36), "cobalt"), move("light", v.lamp(oval(56, 68, 27), [56, 68, 44])), thread("M56 68c0-4 6-4 7 1c1 7-8 10-14 5c-7-6-3-18 7-19c13-1 20 12 14 23", "#fff", 2.2, .55), v.gloss(44, 52, 9, 4.5, -38, .85)),
  /** The little bear that wears the North Star. It follows the way to it. */
  planner: v => base(v) + v.spot(58, 112, 32, 4) +
    thread("M26 108C6 60 40 10 96 18", "#ecc79f", 1.8) + v.part(oval(20.5, 72, 2.8), "sand", { deep: .2 }) + v.part(oval(33, 40, 3.2), "sand", { deep: .2 }) + v.part(oval(62, 21, 3.6), "sand", { deep: .2 }) +
    move("light", v.lamp(oval(99, 18.5, 6.5), [99, 18.5, 19]), v.gloss(96.5, 16, 2, 1.4, -40, .9)) +
    v.part("M72 88h14v18c0 5-14 5-14 0z", "dark", { deep: .4 }) + v.part("M36 88h15v18c0 5-15 5-15 0z", "dark", { deep: .4 }) +
    move("body", v.part("M28 92C24 70 38 58 58 58C76 56 90 62 90 80C90 92 88 98 88 107C88 113 74 113 73 107L72 98H46L45 107C44 113 30 113 30 107z", "night"),
      thread("M40 82l10-7 10 4 9 9", "#c4e2ff", .8, .6) + [[40, 82], [50, 75], [60, 79], [69, 88]].map(([x, y]) => `<circle cx="${x}" cy="${y}" r="1.7" fill="#eef6ff"/>`).join(""),
      move("head", v.part(oval(68, 46, 6.5), "night", { deep: .4 }), v.part(oval(88, 43, 5.5), "night", { deep: .4 }),
        v.part("M62 62C60 50 70 43 80 43C90 43 95 50 97 55C104 55 108 59 107 64C106 69 100 72 95 73C88 80 66 80 62 62z", "night"), `<ellipse cx="105.4" cy="58.6" rx="3" ry="2.3" fill="#0a1330"/>`, eye(92, 57, 2.3))),
  /** The fox whose tail paints the northern lights. */
  designer: v => base(v) + v.spot(68, 112, 26, 4) +
    move("tail", v.part("M52 108C24 104 14 82 24 60C30 46 28 36 20 24C40 24 52 42 48 62C46 78 52 88 64 96z", "cobalt"), move("light", v.lamp("M27.5 53C30 42 27 33 20 24C38 24 48 38 48.6 54C42 58 33 58 27.5 53z", [35, 40, 30]))) +
    v.part("M54 108C48 88 56 70 72 64C86 62 92 74 92 86C92 96 91 102 94 107C95 111 92 112 88 112L60 112C56 112 55 111 54 108z", "cobalt") + v.part("M80 74C90 76 92 86 90 100C84 96 78 86 80 74z", "moon", { deep: .4 }) +
    move("head", v.part("M66 44L62 22L78 34z", "cobalt", { deep: .4 }), v.part("M84 34L94 22L94 42z", "night", { deep: .4 }), v.part("M62 48C62 36 74 30 84 32C94 34 98 42 102 48C106 52 112 55 113 58C112 62 104 64 96 65C82 70 62 64 62 48z", "cobalt"),
      v.part("M84 60C92 54 104 54 113 58C112 62 104 64 96 65C90 66 86 64 84 60z", "moon", { deep: .3 }), eye(91, 47, 2.5), `<circle cx="112.4" cy="57.6" r="2.4" fill="#0a1330"/>`),
  /** The dove that carries a letter. */
  writer: v => base(v) + v.spot(58, 112, 16, 4) +
    v.part("M34 82C24 84 14 80 8 72C18 72 28 70 38 68z", "moon", { deep: .4 }) +
    move("head", move("letter", v.lamp("M90 52h28v20h-28z", [104, 62, 28]), thread("M91 53l13 10 13-10", "#5a3b34", 1.3, .55)), v.part("M87 45l9 4.5-9 4z", "sand", { deep: .2 }),
      v.part("M52 72C52 58 58 52 60 46C64 34 82 32 88 44C91 52 86 58 86 70z", "moon"), eye(78, 45, 2.5)) +
    v.part("M26 76C36 62 50 60 62 60C76 58 86 60 86 72C87 94 74 110 57 110C42 110 32 98 26 76z", "moon") + v.part("M22 74C38 62 60 68 68 80C58 98 34 94 22 74z", "moon", { deep: .6 }),
};
