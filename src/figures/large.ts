// The five figures for the shelf and the notice, 132 units wide and high.

import type { FigureId } from "./index";
import { eye, move, oval, type Vinyl } from "./vinyl";

const INK = "#0a1330";
const line = (d: string, color: string, width: number, opacity = 1, dashes = ""): string =>
  `<path class="fig-thread" d="${d}" fill="none" stroke="${color}" stroke-width="${width}" stroke-linecap="round" stroke-linejoin="round" opacity="${opacity}"${dashes && ` stroke-dasharray="${dashes}"`}/>`;
/** The round base that all of them stand on, with the shadow it throws. */
const base = (v: Vinyl): string => v.ground(72, 121, 56, 10) +
  v.side("M29 111v5c0 5 16.500 9 37 9s37-4 37-9v-5z") + v.part(oval(66, 111, 37, 8.6), "top", { deep: .4, shade: .5, light: .3, warm: 0 }) +
  line("M30 113.200C35 117.300 49 120 66 120S97 117.300 102 113.200", "#a9bdea", .7, .4);

export const LARGE: Record<FigureId, (v: Vinyl) => string> = {
  /** The hare people see in the moon. It sits up and listens beside its lamp. */
  lookout: v => base(v) + v.spot(55, 113, 29, 4.500) + v.spot(103, 110, 5, 2) + move("light", v.shine(103, 45, 30)) +
    move("light", v.part("M101.800 54h2.400v30h-2.400z", "shell", { deep: .1 }), v.lamp(oval(103, 45, 10)),
      `<g class="fig-soft" fill="#5a2c12" opacity=".13"><circle cx="106" cy="42" r="2.300"/><circle cx="101" cy="49.500" r="1.700"/><circle cx="107.500" cy="49" r="1.200"/></g>`, v.gloss(99, 41, 2.8, 1.9, -40, .9)) +
    v.part("M100.400 76h5.200l.6 33c0 2-6.400 2-6.400 0z", "dark", { deep: .3 }) +
    move("body", v.part(oval(27, 99, 7.500), "moon", { deep: .4 }),
      v.part("M28 107C22 87 30 68 47 63C62 59 70 67 71 81C72 92 71 100 74 106C75 110 72 112 68 112H37C31 112 29 111 28 107Z", "sand"),
      v.part(oval(44, 95, 17.500), "sand", { shade: .5, light: .45, warm: .2 }), v.part("M32 112C32 106.5 40 105 49 106C55 107 57 112 55 112Z", "sand", { deep: .4 })) +
    v.spot(61, 66, 14, 3.500, .28) +
    move("head", move("ear-far", v.part("M47 42C36 34 28 21 30 10C31 5 36 4 40 8C49 15 55 28 56 38Z", "shell", { deep: .5 })),
      move("ear", v.part("M53 40C43 29 39 14 44 5C46 1 51 0 55 4C64 12 67 26 66 37C64 43 56 44 53 40Z", "sand", { deep: .6 }), v.part("M55 34C49 26 46 15 48.5 8.5C56 13 61 25 61 34C60 37 57 37 55 34Z", "shell", { deep: .3, warm: .2 })),
      v.part("M39 51C39 38 50 31 62 32C75 33 86 42 86 51.5C86 61 75 66 62 66C48 66 39 61 39 51Z", "sand"), v.gloss(53, 39, 7, 3, -22, .55),
      eye(69, 48, 3.200), `<path class="fig-dark" d="M83.500 48.500c2.200 0 3.200 1.500 2.700 3.200c-1.700.6-3.700-.7-3.900-2.200c0-.6.500-1 1.200-1z" fill="#6d4438"/>`),

  /** The snail from the margins of old books. It goes along the line and looks through its shell. */
  reader: v => base(v) + v.shine(53, 67, 58) + v.spot(68, 113, 34, 4.500) +
    move("neck", move("stalk-far", v.part("M100 68C101 60 104 54 107.500 49l3 1.500C107.500 56 106.500 62 106.500 69z", "sand", { deep: .2 }), eye(109.500, 48, 3.600)),
      move("stalk", v.part("M91.500 68C91 60 89 53 86.500 47h3.400C94 53 97 60 98.500 68z", "sand", { deep: .2 }), eye(88, 45.500, 3.600)),
      v.part("M66 104C80 102 82 86 84 76C86 63 104 60 109 71C114 83 108 105 97 111C88 115 68 113 66 104z", "sand"), v.gloss(91, 72, 3, 6, 18, .45)) +
    move("foot", v.part("M19 111C21 104 32 99.500 46 99.500L86 100C101 100 100 112 86 112H25z", "sand", { deep: .5 })) +
    move("shell", v.spot(55, 102, 25, 3.500, .3), v.part(oval(53, 67, 36), "cobalt"), v.part(oval(53, 67, 29.500), "night", { deep: .4, warm: .9 }),
      move("light", v.lamp(oval(53, 67, 27.500))),
      line("M53.500 67.500c.2-3.700 5.700-3.700 6.700.8c1.200 6.500-7.200 10-13.700 5.200c-7.200-5.700-4.700-18 6-20.200c13.500-2.500 21.500 10.500 17 22.200c-2.500 6.500-7.500 10.500-13.500 12", "#fff", 2.300, .8, "6 4 3 4 9 4"),
      v.gloss(39, 49, 9.500, 4.500, -42, .85), v.gloss(70, 86, 7, 2, -42, .3)),

  /** The little bear that wears the North Star. It follows the way to it. */
  planner: v => base(v) + v.shine(100, 19, 25) + v.spot(65, 113, 34, 4.500) +
    line("M27 109C2 60 38 9 96 18", "#b98262", 2.200) + line("M27 109C2 60 38 9 96 18", "#f3d3ad", 1.100) +
    v.lamp(oval(17.200, 72, 3.400), ["ready", "working", "waiting"]) + v.lamp(oval(30.500, 39, 3.800), ["ready", "working"]) + v.lamp(oval(60, 20.500, 4.200), ["ready"]) +
    move("light", v.lamp(oval(100, 19, 8)), v.gloss(97, 16, 2.400, 1.600, -40, .9)) +
    move("stand", v.part("M66 92h13v15c0 5-13 5-13 0z", "dark", { deep: .4 }), v.part("M42 92h13v15c0 5-13 5-13 0z", "dark", { deep: .4 }),
      v.part("M27 92C23 70 38 58 58 58C77 56 91 62 91 80C91 92 89.500 98 89.500 107C89.500 113 74 113 73 107L72.500 101C64 104 54 104 45.500 101L45 107C44 113 29 113 29 107z", "night"),
      line("M39 84l10-8 11 4 9 10", "#c4e2ff", .9, .55) + [[39, 84], [49, 76], [60, 80], [69, 90]].map(([x, y]) => `<circle class="fig-dark" cx="${x}" cy="${y}" r="1.900" fill="#eef6ff"/>`).join("")) +
    move("lie", v.part("M24 98C24 82 39 75 57 75C76 74 90 82 91 97C92 108 87 112 77 112H36C28 112 24 107 24 98z", "night"), v.part("M74 112C74 105 82 103 92 104C102 105 104 112 98 112z", "night", { deep: .5 }),
      line("M37 95l10-8 11 4 9 10", "#c4e2ff", .9, .55) + [[37, 95], [47, 87], [58, 91], [67, 101]].map(([x, y]) => `<circle class="fig-dark" cx="${x}" cy="${y}" r="1.900" fill="#eef6ff"/>`).join("")) +
    move("head", v.part(oval(90, 40, 6.500), "night", { deep: .5 }), v.part(oval(65.500, 43, 8), "night", { deep: .5 }), v.part(oval(65.500, 43.500, 4.600), "cobalt", { deep: .3 }),
      v.part("M58 62C56 48 67 40 79 40C90 40 96 47 98 55C99 68 92 78 80 78C68 78 60 73 58 62z", "night"), v.part("M86 64C87 58 93 55 100 55C108 55 112 60 111 66C109 72 101 75 94 74C88 73 85 69 86 64z", "cobalt", { deep: .5 }),
      v.gloss(72, 48, 6, 2.600, -25, .4), `<ellipse class="fig-dark" cx="107.800" cy="59.500" rx="3.900" ry="3" fill="${INK}"/><ellipse cx="106.800" cy="58.500" rx="1.200" ry=".7" fill="#fff" opacity=".6"/>`, eye(85, 52, 3)),

  /** The fox whose tail paints the northern lights. */
  designer: v => base(v) + v.spot(76, 113, 27, 4.500) +
    move("stand", move("tail", v.shine(33, 38, 34), v.part("M56 109C24 107 12 84 22 60C28 45 26 34 17 22C40 21 54 41 50 62C47 78 54 88 66 96z", "cobalt"),
      move("light", v.lamp("M25.600 52.500C28.500 41 25.500 32 17 22C38.500 21.500 51 37 51 55C43 59.500 33 58.500 25.600 52.500z"), v.gloss(33, 31, 7, 2.600, 48, .5)),
      v.part("M23.500 56.800L25.800 51.700C33 57.600 43 58.500 51 54.300L50.200 60.300C41 64 31 62.500 23.500 56.800z", "sand", { deep: .3 })),
      v.part("M53 107C47 87 55 70 72 65C87 62 93 74 93 86C93 96 92 102 95 107C96 111 93 112 89 112H60C55 112 54 111 53 107z", "cobalt"),
      v.part("M80 70C92 72 95 88 91 102C82 98 75 84 80 70z", "moon", { deep: .5 }), v.part(oval(66, 98, 13, 13.500), "cobalt", { shade: .5, light: .4, warm: .2, deep: .8 })) +
    move("lie", v.part("M28 94C28 80 42 72 60 72C80 72 98 82 98 97C98 108 90 112 78 112H44C33 112 28 105 28 94z", "cobalt")) +
    v.spot(80, 68, 11, 3, .3) +
    move("head", v.part("M85 34C86 25 90 18 95 15.500C97 14.800 98 16 98.500 18C100 26 99 34 95 42z", "night", { deep: .5 }),
      v.part("M59 46C57 38 72 28 84 30C94 32 99 41 103 47C106 51 112 53.500 114 57C113 62 104 65 96 66C80 70 61 62 59 46z", "cobalt"),
      v.part("M114 57C107 52.500 99 53 93 55.500C85 58.500 74 57 66 58C74 66 86 69 96 67C104 65.500 112 62 114 57z", "moon", { deep: .5 }),
      v.part("M62 42C59 31 59 20 62.500 13.500C63.500 11.500 66 11.500 68 13C76 18 82 26 84 34C80 42 67 46 62 42z", "cobalt", { deep: .7 }), v.part("M66 36C64 29 64 23 65.500 19C71 23 76 29 77.500 34.500C74 38 69 39 66 36z", "moon", { deep: .3, warm: .2 }),
      eye(92, 46.500, 3), `<ellipse class="fig-dark" cx="112.700" cy="55.800" rx="3.200" ry="2.700" fill="${INK}"/><circle cx="111.800" cy="54.900" r=".8" fill="#fff" opacity=".6"/>`) +
    move("lie", v.part("M24 100C26 90 36 88 48 95C60 101 76 101 88 94C97 89 106 94 106 101C105 109 90 115 66 115C42 115 24 110 24 100z", "cobalt", { deep: .7 }), v.lamp("M88 94C97 89 106 94 106 101C105 106 98 110 86 112.500C89 106 90 100 88 94z")),

  /** The dove that carries a letter. */
  writer: v => base(v) + move("letter", v.shine(110, 60, 33)) + v.spot(66, 113, 23, 4.500) +
    v.part("M40 88C28 95 14 94 5 86C4 84 5 82 7 81.500C19 80 29 74 38 66z", "mist", { deep: .6 }) +
    v.part("M27 80C31 64 44 58 60 57C78 56 88 64 88 78C88 97 75 111 58 111C41 111 28 98 27 80z", "moon") + v.spot(76, 64, 12, 3, .22) +
    move("wing", v.part("M20 79C32 64 54 63 66 72C73 78 71 88 62 92C55 96 48 95 44 92C38 94 34 92 32 88C26 88 22 85 20 79z", "mist", { deep: .8 }), line("M44 92C48 91 51 89 53 86M32 88C36 87.500 39 86 41 83", "#5f7dbb", 1.100, .7)) +
    move("head", v.part("M91 45l10.500 5.500c.8.600.6 1.500-.4 1.700L91 54z", "sand", { deep: .3 }), v.part("M58 50C58 38 66 31 76 31C87 31 94 39 94 49C94 60 87 67 76 67C65 67 58 61 58 50z", "moon"), v.gloss(69, 39, 6, 2.800, -28, .9), eye(83, 47, 3)) +
    move("letter", v.lamp("M95.500 49.500h29a2 2 0 0 1 2 2v18a2 2 0 0 1-2 2h-29a2 2 0 0 1-2-2v-18a2 2 0 0 1 2-2z"), `<path class="fig-soft" d="M94 50.500l14.500 11.500q1.500 1 3 0l14.500-11.500q-.7-1-1.500-1h-29q-1 0-1.500 1z" fill="#fff" opacity=".35"/>`, line("M94.500 50.500l14 11.300q1.500 1.200 3 0l14-11.300", "#3b2a4a", 1.100, .4)),
};
