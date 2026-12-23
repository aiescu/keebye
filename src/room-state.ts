// What the Factory says about a run, whether it is a terminal or a task in the
// background: one state, one sentence. Pure: answers of the app and the clock
// go in, words come out.

import type { FigureId, FigureState } from "./figures";
import { AGENTS, clock, placeName, plainTitle, stopWords, type Agent, type Terminal } from "./terminal-state";
import type { Job } from "./tasks";

export type RunState = FigureState;

/** The list from top to bottom. */
const TITLES: [RunState, string][] = [
  ["needs_you", "Needs you"], ["ready", "Ready"], ["working", "Working"], ["waiting", "Waiting for a limit"], ["resting", "Resting"],
];

export interface Run {
  key: string;
  kind: "terminal" | "task";
  id: string;
  name: string;
  project: string;
  crew: FigureId | null;
  agent: Agent | null;
  state: RunState;
  /** One useful sentence, or "". */
  line: string;
  /** The keys that lead to it. */
  keys?: string;
}

/** The event `factory-state`: what the app says about a run, sent when it changes. */
export interface News {
  id: string;
  kind: Run["kind"];
  name: string;
  project: string;
  crew: FigureId | null;
  state: RunState;
  line: string | null;
  since_ms: number;
}

const flat = (text: string): string => text.replace(/[*_`#>]+/g, "").replace(/\s+/g, " ").trim();
const sentences = (text: string): string[] => flat(text).match(/[^.!?]+(?:[.!?]+(?=\s|$)|[.!?]+(?=\S)[^.!?]*)*[.!?]*/g)?.map(one => one.trim()) ?? [];
export const firstSentence = (text: string): string => sentences(text)[0] ?? "";
const first = firstSentence;
/** What is asked, without the report in front of it. */
const asked = (text: string): string => sentences(text).filter(one => one.endsWith("?")).pop() ?? first(text);

/** The app decides the state, and the page says it. While the two have not heard the same yet, the app's sentence fits its state. */
const told = (run: Run, news: News | undefined): Run =>
  !news || news.state === run.state ? run : { ...run, state: news.state, line: news.line ?? "" };

/** What a row says when there is nothing but the state itself. */
const NO_MORE = { asks: "Waits for your answer", done: "Finished. Waits for your next prompt.", ended: "Finished" };

export function terminalRun(terminal: Terminal, now: number, news?: News): Run {
  const { agent, phase, plan } = terminal, name = terminal.name || plainTitle(terminal.title) || AGENTS[agent], project = placeName(terminal);
  const state = news?.state ?? "resting";
  // The app may call the work by the title of the terminal, and the row says that already.
  const line = news?.line && ![name, project, AGENTS[agent]].includes(plainTitle(news.line)) ? news.line : "";
  const words: Record<RunState, () => string> = {
    needs_you: () => terminal.problem || line || NO_MORE.asks,
    ready: () => stopWords(phase) || line || NO_MORE.done,
    working: () => line || (plan.repeat && terminal.repeats ? `Sent the prompt again, ${terminal.repeats} of ${plan.repeat.times}` : first(terminal.prompt ?? "")),
    waiting: () => phase.state === "waiting" && phase.until !== null ? "Continues at " + clock(phase.until * 1000, now) : line || "Continues after the reset",
    resting: () => !terminal.running ? terminal.exitCode ? "Ended with an error" : "Ended" : agent === "shell" ? "Shell" : news ? "Waits for a prompt" : "",
  };
  return { key: "terminal:" + terminal.id, kind: "terminal", id: terminal.id, name, project, crew: terminal.crew, agent, state, line: words[state]() };
}

/** How many prompts Keebye sends when nobody has set a number. */
export const OWN_ROUNDS = 10;
/** "Works until 6:20 PM. When it has finished, Keebye runs npm test.", or "". */
export function limitWords({ limits, endsAt }: Pick<Terminal, "limits" | "endsAt">, now: number): string {
  if (!limits) return "";
  return [
    endsAt ? `Works until ${clock(endsAt, now)}.` : limits.hours ? `Works for ${limits.hours === 1 ? "an hour" : limits.hours + " hours"} at most.` : "",
    `Keebye sends it ${limits.rounds === 1 ? "one prompt" : (limits.rounds ?? OWN_ROUNDS) + " prompts"} at most.`,
    limits.check ? `When it has finished, Keebye runs ${limits.check}.` : "",
  ].filter(Boolean).join(" ");
}

export interface JobView {
  now: number;
  /** Its pane was closed after the result was there. */
  away?: boolean;
  /** The last thing its agent did, as far as the page has read it. */
  step?: string;
  news?: News;
}

/** What the person asked for. A task handed to the other agent ends with a note for it. */
export const askedFor = (job: Pick<Job, "task">): string => job.task.split("\n\nAnother coding agent worked on this task")[0];

const ended = ({ state, summary }: Job): string =>
  state === "done" ? first(summary ?? "") || NO_MORE.ended : ("Did not finish. " + first(summary ?? "")).trim();

export function jobRun(job: Job, { now, away = false, step = "", news }: JobView): Run {
  const say = (state: RunState, line: string): Run =>
    ({ key: "task:" + job.id, kind: "task", id: job.id, name: first(askedFor(job)) || job.label, project: job.project ?? "", crew: null, agent: job.agent ?? null, state, line });
  // Looked at and put away. A question never goes away like that.
  if (away && (job.state === "done" || job.state === "failed" && !job.limit)) return say("resting", ended(job));
  return told(own(), news);

  function own(): Run {
    const at = job.limit?.retry_at ?? job.limit?.resets_at;
    switch (job.state) {
      case "needs_you": return say("needs_you", job.question ? asked(job.question) : "Approve the plan where the agent runs");
      case "failed": return job.limit ? say("needs_you", "Stopped at the usage limit. You can continue it.") : say("ready", ended(job));
      case "done": return say("ready", ended(job));
      case "cancelled": return say("resting", "Stopped");
      default:
        if (job.limit) return say("waiting", at ? "Continues at " + clock(Date.parse(at), now) : "Continues after the reset");
        if (job.state === "queued") return say("working", "Starts in a moment");
        return say("working", job.verification === "running" ? "Reviews its work" : step || (job.round && job.rounds ? `Round ${job.round} of ${job.rounds}` : first(job.summary ?? "")));
    }
  }
}

export interface Section { state: RunState; title: string; runs: Run[] }
/** The states that have a run, in their order. Inside one, runs keep the order they came in. */
export const sections = (runs: Run[]): Section[] =>
  TITLES.map(([state, title]) => ({ state, title, runs: runs.filter(run => run.state === state) })).filter(part => part.runs.length);

export const needing = (runs: Run[]): number => runs.filter(run => run.state === "needs_you").length;
/** "1 needs you, 2 working, 1 resting". */
export const overview = (runs: Run[]): string => sections(runs)
  .map(({ state, title, runs: { length } }) => `${length} ${state === "needs_you" && length > 1 ? "need you" : title.charAt(0).toLowerCase() + title.slice(1)}`).join(", ");

const CALM = 15_000;
export type Shown = Run & { at: number };
/** While an agent works, its sentence stays long enough to be read. Any other change shows at once. */
export function calm(shown: Shown | undefined, next: Run, now: number): Shown {
  const early = shown?.line && next.line !== shown.line && next.state === "working" && shown.state === "working" && now - shown.at < CALM;
  if (early) return { ...next, line: shown.line, at: shown.at };
  return { ...next, at: shown && shown.line === next.line && shown.state === next.state ? shown.at : now };
}

const ORDER = TITLES.map(([state]) => state);
/** How the figures on the shelf stand. The Lookout looks at everything, each other one at its own runs. */
export function crewStates(runs: Run[]): Record<FigureId, RunState> {
  const of = (found: Run[]): RunState => ORDER.find(state => found.some(run => run.state === state)) ?? "resting";
  const own = (id: FigureId) => of(runs.filter(run => run.crew === id));
  return { lookout: of(runs), reader: own("reader"), planner: own("planner"), designer: own("designer"), writer: own("writer") };
}

/** `says` goes on where `who` stops. Without a run it is a sentence of its own. */
export interface Line { state: RunState; who: string; says: string; /** The run it leads to. */ key: string | null }
const LINES = 3;

/** The app works on it as far as it knows, but has heard nothing for minutes. */
const silence = ({ state, line }: Run): string => state === "working" && /^No news for (.+)/.exec(line)?.[1] || "";

/** It has ended without a result, and maybe why. */
const failure = ({ state, line }: Run) => state === "ready" ? /^(?:It did|Did) not finish\.?\s*(.*)/.exec(line) : null;

function tells(run: Run): string {
  const { state, line } = run, silent = silence(run), failed = failure(run);
  if (silent) return "has said nothing for " + silent;
  if (failed) return "did not finish" + (failed[1] && ": " + failed[1]);
  // "Continues at 3:45 PM" goes on after a name as it is.
  if (state === "waiting") return line ? line.charAt(0).toLowerCase() + line.slice(1) : "waits for its limit to reset";
  return { needs_you: "needs you", ready: "is ready", working: "is still working", resting: "rests" }[state] + (line && !Object.values(NO_MORE).includes(line) ? ": " + line : "");
}

/** The Lookout's report: what came of each run, what needs the person first. */
export function report(runs: Run[]): Line[] {
  const plain = (says: string): Line => ({ state: "resting", who: "", says, key: null });
  const all = sections(runs).filter(({ state }) => state !== "resting").flatMap(part => part.runs), rest = all.slice(LINES);
  if (!all.length) return [plain("Nothing needs you, and nothing is working.")];
  const called = ({ name, project }: Run) => name.replace(/\.$/, "") + (project && all.filter(run => run.name === name).length > 1 ? ` in ${project}` : "");
  const lines = all.slice(0, LINES).map((run): Line => ({ state: silence(run) || failure(run) ? "resting" : run.state, who: called(run), says: tells(run), key: run.key }));
  if (!rest.length) return lines;
  const count = (one: string, many: string, ...states: RunState[]) => { const n = rest.filter(run => states.includes(run.state)).length; return n ? `${n} ${n === 1 ? one : many}` : ""; };
  const more = [count("needs you", "need you", "needs_you"), count("is ready", "are ready", "ready"), count("has not finished yet", "have not finished yet", "working", "waiting")];
  return [...lines, plain(more.filter(Boolean).join(", ").replace(" ", " more ") + ".")];
}
