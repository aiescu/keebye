// The first page of the Factory: Kee, one question and one field. Around it
// what helps to begin, and what to do as long as Kee cannot work yet.

import { preventHeldActivation } from "./activation";
import { chatCalls, type AgentSetup, type Works } from "./chat-calls";
import { REPORT } from "./chat-state";
import { keep } from "./chat-thread";
import { figure, setFigure } from "./figures";
import type { Line } from "./room-state";
import { calls, type Project } from "./terminal-calls";
import { describe, el, hover, make, textButton, write } from "./terminal-dom";
import { installed, remember, type Offer, type Wish } from "./terminal-new";
import { AGENTS, NO_PLAN, type Agent } from "./terminal-state";
import { uiError } from "./ui-error";

export interface StartOwner {
  offer(): Offer;
  /** Look again for agents, folders and the account. */
  load(): Promise<void>;
  /** The folder that is chosen in the field, or none. */
  folder(): Project | undefined;
  /** Put an example into the field. */
  fill(text: string): void;
  /** Start a terminal and answer with a sentence when something went wrong. */
  open(wish: Wish): Promise<string>;
  openRun(key: string): void;
  openLink(url: string): void;
  /** What "What needs me?" is answered with. */
  report(): Line[];
  /** Which agent Kee works with was chosen. */
  chosen(setup: AgentSetup): void;
  /** Put the keyboard on what comes first now. */
  focus(): void;
  /** The main window, where Keebye is set up. */
  back(): void;
  notice(text: string): void;
}

/** What stands in the way of a chat, or "start" when nothing does. */
export type Hurdle = "blocked" | "none" | "choose" | "start";

export interface Start {
  draw(setup: AgentSetup, hurdle: Hurdle, awake: boolean): void;
  /** Answer "What needs me?" under the examples. */
  report(): void;
  /** Bring the answer up to date, if it is there. */
  refresh(): void;
  close(): void;
  /** Put the keyboard on what comes first while there is no field. */
  focus(): void;
}

const GET: [name: string, url: string][] = [["Get Claude Code", "https://claude.com/product/claude-code"], ["Get Codex", "https://openai.com/codex/"]];

/** Sentences that show what one can ask. Without a folder nothing is about files. */
const EXAMPLES = ["Write a kind reply to a customer whose order is late", "Compare three tools for booking meetings, for a team of five", "Plan a quiet weekend in Lisbon with two children"];
const IN_FOLDER = ["Tell me in plain words what is in this folder", "Find one thing worth fixing and explain it"];
/** Only Git keeps what changed when. */
const WITH_GIT = [IN_FOLDER[0], "Say what changed here in the last week", IN_FOLDER[1]];

export function wireStart(owner: StartOwner): Start {
  const hare = figure("resting", "large"), examples = el("kee-examples"), answer = el("kee-report"), solve = el("kee-solve");
  const ask = textButton(REPORT, "kee-example");
  let shown = "";
  el("kee-figure").replaceWith(hare);
  hover(ask, "Answered at once, from what goes on here");
  ask.setAttribute("aria-expanded", "false");
  ask.setAttribute("aria-controls", "kee-report");
  ask.onclick = () => { if (answer.hidden) report(); else close(); };

  function drawExamples(): void {
    const folder = owner.folder(), texts = !folder ? EXAMPLES : folder.git ? WITH_GIT : IN_FOLDER, now = texts.join();
    if (examples.dataset.drawn === now) return;
    examples.dataset.drawn = now;
    examples.replaceChildren(...[ask, ...texts.map(text => {
      const button = textButton(text, "kee-example");
      hover(button, "Puts this into the field");
      button.onclick = () => owner.fill(text);
      return button;
    })].map(button => { const line = make("li"); line.append(button, ...(button === ask ? [answer] : [])); return line; }));
  }

  function report(): void {
    answer.hidden = false;
    ask.setAttribute("aria-expanded", "true");
    shown = "";
    refresh();
  }

  function refresh(): void {
    if (answer.hidden) return;
    const lines = owner.report(), now = JSON.stringify(lines);
    if (now === shown) return;
    shown = now;
    const held = document.activeElement as HTMLElement | null, had = answer.contains(held);
    keep(answer, lines, ({ key }) => key ?? "", ({ key }) => {
      const line = key ? textButton("", "report-line") : make("p", "report-line");
      if (key) { hover(line, "Go there"); line.onclick = () => owner.openRun(key); }
      line.append(make("span"));
      return line;
    }, (line, { state, who, says }) => {
      line.dataset.state = state;
      line.firstElementChild!.replaceChildren(...(who ? [make("strong", "", who), " "] : []), says);
    });
    // The line may have gone, or moved, which takes the keyboard off it as well.
    if (had && document.activeElement !== held) (held!.isConnected ? held! : ask).focus();
  }

  function close(): void {
    answer.hidden = true;
    ask.setAttribute("aria-expanded", "false");
  }

  async function terminal(agent: Agent): Promise<void> {
    // The app says it when only a chat can work there.
    let where = owner.folder();
    if (!where && agent !== "shell") {
      where = await calls.chooseProject().catch(error => { owner.notice(uiError(error)); return null; }) ?? undefined;
      if (!where) return;
    }
    // One click never gives more access than the agent's own default.
    const problem = await owner.open({ agent, project: where?.id ?? "", projectName: where?.name ?? "", access: "ask", prompt: "", plan: NO_PLAN });
    if (problem) owner.notice(problem); else remember({ agent });
  }

  /** "Or open a terminal: Claude Code, Codex, Shell", with those that this computer has. */
  function drawTerminals(): void {
    const box = el("kee-terminals"), offer = owner.offer(), folder = owner.folder(), where = folder?.name;
    const agents = offer.agents.blocked ? [] : (Object.keys(AGENTS) as Agent[]).filter(agent => installed(offer, agent)), now = JSON.stringify([agents, where, folder?.git]);
    if (box.dataset.drawn === now) return;
    box.dataset.drawn = now;
    box.replaceChildren(...agents.flatMap((agent, i) => {
      const button = textButton(AGENTS[agent], "kee-link");
      describe(button, `Open ${AGENTS[agent]} in a terminal`, folder && !folder.git ? `Needs a folder with Git, and ${where} has none` : agent === "shell" ? `A plain terminal in ${where ?? "your home folder"}` : where ? `The program itself, in ${where}` : "The program itself. Asks which folder to work in.");
      button.onclick = () => void terminal(agent);
      // The Return that ended the last terminal may still be held.
      button.addEventListener("keydown", preventHeldActivation);
      return [i ? ", " : "Or open a terminal: ", button];
    }));
  }

  function drawSolve(pro: boolean, hurdle: Hurdle): void {
    const now = hurdle + pro;
    if (solve.dataset.drawn === now) return;
    solve.dataset.drawn = now;
    const button = (label: string, className: string, text: string, run: () => void) => {
      const one = textButton(label, className);
      hover(one, text);
      one.onclick = run;
      return one;
    };
    const again = button("Check again", "quiet", "", () => void look()), still = make("p", "kee-still");
    still.setAttribute("role", "status");
    const look = async () => {
      again.disabled = true;
      write(still, "");
      await owner.load();
      again.disabled = false;
      const free = [again, document.body].includes(document.activeElement as HTMLElement);
      // What stood in the way is gone, and this button with it.
      if (solve.hidden || !again.isConnected) return void (free && owner.focus());
      if (free) again.focus();
      write(still, hurdle === "none" ? "Keebye still cannot find Claude Code or Codex." : pro ? "This account still has no Pro." : "Nothing has changed yet.");
    };
    if (hurdle === "none") solve.replaceChildren(...GET.map(([name, url]) => button(name, "kee-key", "Opens the page of its maker in your browser", () => owner.openLink(url))), again, still);
    else if (pro) solve.replaceChildren(button("See plans", "kee-key", "Opens the plans in your browser", () => void calls.plans().catch(error => owner.notice(`Could not open Pro: ${uiError(error)}`))), again, still);
    else solve.replaceChildren(button("Open Keebye", "kee-key", "Go back to the main window", owner.back), again, still);
  }

  el("kee-choose").addEventListener("submit", event => {
    event.preventDefault();
    const picked = el("kee-choose").querySelector<HTMLInputElement>("input:checked")!.value as Works;
    void chatCalls.choose(picked).then(owner.chosen, async error => {
      owner.notice(uiError(error));
      // What cannot be saved may count all the same, until Keebye closes.
      await owner.load();
      owner.focus();
    });
  });

  return {
    draw({ name, blocked, unkept }, hurdle, awake) {
      const pro = blocked?.why === "pro";
      const [title, text] = {
        start: ["What should get done?", unkept ?? ""],
        choose: [`Which one should ${name} work with?`, "Both are on this computer, each with your own sign-in. You can change it at any time."],
        none: [`${name} works with Claude Code or Codex`, "Keebye cannot find either on this computer. Get one of them, sign in there once, and come back. If you use one already, install it again the way its maker shows."],
        blocked: pro ? ["The Factory is part of Pro", `${name} works for you here, and so do your own terminals, up to nine side by side. They keep running when you close this window. Drafts for ChatGPT and Claude stay free.`]
          : ["The Factory is not ready yet", blocked?.text ?? ""],
      }[hurdle];
      write(el("kee-title"), title);
      write(el("kee-text"), text);
      el("kee-text").hidden = !text;
      setFigure(hare, awake ? "ready" : "resting");
      el("kee-choose").hidden = hurdle !== "choose";
      solve.hidden = hurdle !== "blocked" && hurdle !== "none";
      if (!solve.hidden) drawSolve(pro, hurdle);
      examples.hidden = hurdle !== "start";
      if (hurdle !== "start") close(); else drawExamples();
      drawTerminals();
      refresh();
    },
    report, refresh, close,
    focus() { (solve.hidden ? el("kee-choose").querySelector<HTMLElement>("input:checked")! : solve.querySelector("button")!).focus(); },
  };
}
