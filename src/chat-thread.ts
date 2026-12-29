// One chat as a page to read: the words of the person at the right, the answer
// as plain text, and between them one line for the work. What stands there
// already stays while the chat grows, so nothing jumps and no selection is lost.

import { preventHeldActivation } from "./activation";
import type { Chat, ChatRow, Note, Step, Works } from "./chat-calls";
import { drawMarkdown, type Reader } from "./chat-markdown";
import { interrupted, stands, turns, worked, type Turn } from "./chat-state";
import { figure, setFigure } from "./figures";
import { hover, iconButton, make, symbol, textButton, write } from "./terminal-dom";
import { AGENTS } from "./terminal-state";

export type Action = NonNullable<Note["action"]>;

export interface ThreadOwner extends Reader {
  /** Do what the button of a note says. */
  act(action: Action): Promise<void>;
}

export interface Thread {
  /** Null: no chat, and nothing of one stays on the page. */
  draw(chat: Chat | null, name: string): void;
  /** Once a second: how long the work has taken so far. */
  tick(now: number): void;
}

/** So many of the last steps can be seen while it works. The ones before them are folded up. */
const LAST = 3;
/** Work shorter than this needs no clock. */
const LONG = 5000;

const GLYPHS: Record<Step["icon"], string> = { read: "menu-book", edit: "edit", search: "search", run: "terminal", web: "web", think: "more" };
export const other = (works: Works): Works => works === "claude" ? "codex" : "claude";

/** Child nodes with a key each. The ones that are still wanted stay the same nodes. */
export function keep<T>(box: HTMLElement, wanted: T[], key: (one: T) => string, create: (one: T) => HTMLElement, fill: (node: HTMLElement, one: T) => void): void {
  const known = new Map(([...box.children] as HTMLElement[]).map(node => [node.dataset.key!, node]));
  wanted.forEach((one, i) => {
    const id = key(one);
    let node = known.get(id);
    if (!node) { node = create(one); node.dataset.key = id; }
    known.delete(id);
    fill(node, one);
    if (box.children[i] !== node) box.insertBefore(node, box.children[i] ?? null);
  });
  for (const node of known.values()) node.remove();
}

export function wireThread(box: HTMLElement, owner: ThreadOwner): Thread {
  let shown: string | null = null;
  /** When the work began, and when this page saw it begin again. NaN: nobody knows. */
  let since = NaN, again = NaN, rests = false;
  /** What each turn was drawn from. An item that has not changed is the same object. */
  const drawn = new WeakMap<HTMLElement, unknown[]>();

  function drawStep(node: HTMLElement, { icon, text, detail, state }: Step): void {
    const says = JSON.stringify([icon, text, detail, state]);
    if (node.dataset.says === says) return;
    node.dataset.says = says;
    node.dataset.state = state;
    const words = make("span", "step-text", text);
    words.dir = "auto";
    node.replaceChildren(symbol(GLYPHS[icon] ?? "more"), words);
    if (detail) {
      const more = make("span", "step-detail", detail);
      more.dir = "auto";
      hover(more, detail);
      node.append(more);
    }
    if (state === "failed") node.append(make("span", "visually-hidden", "Did not work"));
    if (state === "running") node.append(make("span", "took"));
  }

  const drawSteps = (list: HTMLElement, steps: Turn["work"]) => keep(list, steps, one => one.kind + one.seq,
    one => make("div", one.kind === "step" ? "step" : "aside"),
    (node, one) => {
      if (one.kind === "step") drawStep(node, one);
      else if (one.kind === "agent") drawMarkdown(node, one.text, owner);
      else { node.dir = "auto"; write(node, one.text); }
    });

  /** What the button of a note says, and what it does. While the chat waits for its limit, that can be taken back. */
  function noteButton(action: Action, { works, keepGoing, retryAt }: ChatRow): [label: string, hover: string] {
    switch (action) {
      case "signIn": return ["Sign in", "Opens the agent in a terminal, where you sign in"];
      case "update": return ["How to update", "Opens the page of its maker in your browser"];
      case "retry": return ["Try again", "Sends your last message once more"];
      case "pro": return ["See plans", "Opens the plans in your browser"];
      case "otherAgent": return ["Continue with " + AGENTS[other(works)], "Hands over what was said in this chat. If it is very long, only the newest part."];
      case "keepGoing": return keepGoing && retryAt ? ["Do not go on", "Nothing starts by itself then"] : ["Keep going after the reset", "This computer has to stay on until then"];
    }
  }

  function drawNote(node: HTMLElement, note: Note, row: ChatRow): void {
    const { text, tone, action } = note, [label, hint] = action ? noteButton(action, row) : ["", ""], says = JSON.stringify([text, label, tone]);
    if (node.dataset.says === says) return;
    node.dataset.says = says;
    node.dataset.tone = tone;
    const words = make("p", "", text);
    words.dir = "auto";
    node.replaceChildren(words);
    if (!action) return;
    const button = textButton(label, "");
    hover(button, hint);
    button.onclick = async event => {
      // "Do not go on" comes where "Keep going" was. The rest of a double click is not meant for it.
      if (event.detail > 1) return;
      button.disabled = true;
      await owner.act(action);
      button.disabled = false;
    };
    button.addEventListener("keydown", preventHeldActivation);
    node.append(button);
  }

  function makeTurn(): HTMLElement {
    const root = make("section", "turn"), said = make("div", "said"), reply = make("div", "reply");
    const work = make("details", "work"), summary = make("summary"), copy = iconButton("content-copy", "Copy answer", "Copy the whole answer");
    said.dir = "auto";
    hover(summary, "Shows what was done, step by step");
    summary.append(make("span", "work-name"), symbol("keyboard-arrow-right"));
    work.append(summary, make("div", "steps"));
    copy.classList.add("answer-copy");
    reply.append(figure("resting", "row"), make("h3", "visually-hidden"), work, make("div", "answer"), make("div", "steps now"), make("div", "notes"), copy);
    root.append(make("h3", "visually-hidden", "You"), said, reply);
    return root;
  }

  function fillTurn(root: HTMLElement, turn: Turn, chat: Chat, name: string, last: boolean): void {
    const from = [name, turn.over, turn.you, turn.answer, ...turn.work, ...turn.now, ...turn.notes, ...(last ? [last, chat.state, chat.seen, chat.works, chat.keepGoing, chat.retryAt] : [])], old = drawn.get(root);
    if (old && old.length === from.length && from.every((one, i) => one === old[i])) return;
    drawn.set(root, from);
    const part = <T extends HTMLElement = HTMLElement>(selector: string) => root.querySelector<T>(selector)!;
    const now = turn.now.slice(-LAST), work = [...turn.work, ...turn.now.slice(0, -LAST)];
    root.querySelector("h3")!.hidden = part(".said").hidden = !turn.you;
    write(part(".said"), turn.you?.text ?? "");
    write(part(".reply > h3"), name);
    setFigure(part(".figure"), last ? stands(chat) : "resting");
    part(".work").hidden = !work.length;
    write(part(".work-name"), worked({ ...turn, work }));
    drawSteps(part(".work > .steps"), work);
    part(".answer").hidden = !turn.answer;
    drawMarkdown(part(".answer"), turn.answer?.text ?? "", owner);
    drawSteps(part(".now"), now);
    keep(part(".notes"), turn.notes, one => String(one.seq), () => make("div", "note"), (node, one) => drawNote(node, one, chat));
    const copy = part<HTMLButtonElement>(".answer-copy");
    copy.hidden = !turn.over || !turn.answer?.text;
    copy.onclick = () => owner.copy(turn.answer!.text, copy);
  }

  return {
    draw(chat, name) {
      if (shown !== (chat?.id ?? null)) { box.replaceChildren(); again = NaN; rests = false; }
      shown = chat?.id ?? null;
      if (!chat) return;
      const works = chat.state === "working", all = turns(chat.items, works), last = all[all.length - 1];
      if (works && rests) again = Date.now();
      rests = !works;
      since = !works || !last?.you ? NaN : interrupted(last) ? again : Date.parse(last.you.at);
      keep(box, all, turn => String((turn.you ?? turn.answer ?? turn.work[0] ?? turn.now[0] ?? turn.notes[0]).seq), makeTurn, (root, turn) => fillTurn(root, turn, chat, name, turn === last));
    },
    tick(now) {
      const node = [...box.querySelectorAll(".now .took")].pop(), long = now - since;
      if (!node || !(long >= LONG)) return;
      const seconds = Math.floor(long / 1000), two = (n: number) => String(n).padStart(2, "0"), hours = Math.floor(seconds / 3600);
      write(node, (hours ? `${hours}:${two(Math.floor(seconds / 60) % 60)}` : Math.floor(seconds / 60)) + ":" + two(seconds % 60));
    },
  };
}
