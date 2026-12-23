// The shelf with the crew: small at the foot of the list, large while nothing
// is open. A figure shows how its work stands. Pressing it asks for its help,
// and the Lookout answers at once.

import type { Member } from "./crew";
import { figure, setFigure, type FigureId, type FigureState } from "./figures";
import { preventHeldActivation } from "./activation";
import type { Line } from "./room-state";
import { describe, make, popover, write } from "./terminal-dom";

export interface ShelfOwner {
  /** Why this one cannot help now, or "". */
  refuses(member: Member): string;
  press(member: Member, button: HTMLElement): void;
}

export interface Shelf { draw(crew: Member[], states: Record<FigureId, FigureState>): void }

export function wireShelf(box: HTMLElement, owner: ShelfOwner): Shelf {
  const places = new Map<FigureId, { button: HTMLButtonElement; picture: HTMLElement; name: HTMLElement; job: HTMLElement; member: Member }>();
  function placeFor(member: Member) {
    let place = places.get(member.id);
    if (place) { place.member = member; return place; }
    const button = make("button", "crew"), picture = figure(member.id, "resting", "shelf"), name = make("strong"), job = make("span", "crew-job");
    button.type = "button";
    button.dataset.crew = member.id;
    // The button says it in words.
    picture.setAttribute("aria-hidden", "true");
    button.append(picture, name, job);
    const made = { button, picture, name, job, member };
    button.onclick = () => owner.press(made.member, button);
    button.addEventListener("keydown", preventHeldActivation);
    box.append(button);
    places.set(member.id, made);
    return made;
  }
  return {
    draw(crew, states) {
      for (const member of crew) {
        const { button, picture, name, job } = placeFor(member), why = owner.refuses(member);
        setFigure(picture, states[member.id]);
        write(name, member.name);
        write(job, member.job);
        button.disabled = !!why;
        const says = `${member.name}. ${member.job}${/[.!?]$/.test(member.job) ? "" : "."}`;
        // In the empty window the job is written below the figure.
        const more = !box.classList.contains("big-shelf") ? "" : why || (member.example ? `For example: “${member.example}”` : "Answers right here. No agent is started.");
        describe(button, says, more || (why ? `${says} ${why}` : says));
      }
    },
  };
}

/** What the Lookout has to say. A line about a run leads to it. */
export function openReport(anchor: HTMLElement, name: string, lines: Line[], open: (key: string) => void, closed: () => void): () => void {
  const panel = make("div", "term-popover report");
  panel.setAttribute("role", "dialog");
  panel.setAttribute("aria-label", name);
  panel.append(make("h2", "", name), ...lines.map(({ state, who, says, key }) => {
    const line = make(key ? "button" : "p", "report-line"), words = make("span");
    // A name or an answer may be in any language.
    words.dir = "auto";
    if (who) words.append(make("strong", "", who), " ");
    words.append(says);
    line.append(words);
    line.dataset.state = state;
    if (key) {
      (line as HTMLButtonElement).type = "button";
      line.dataset.hover = "Shows it in the panes";
      line.onclick = () => { close(); open(key); };
    }
    return line;
  }));
  const close = popover(anchor, panel, closed, true);
  panel.tabIndex = -1;
  (panel.querySelector("button") ?? panel).focus();
  return close;
}
