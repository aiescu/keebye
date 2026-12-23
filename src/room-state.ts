// What the Factory says about a run, whether it is a terminal or a task in the
// background: one state, one sentence. Pure: answers of the app and the clock
// go in, words come out.

import type { FigureId, FigureState } from "./figures";
import { AGENTS, clock, draftWords, placeName, plainTitle, stopWords, unsettled, type Agent, type Status, type Terminal } from "./terminal-state";
import type { Job } from "./tasks";
import type { Limits } from "./terminal-calls";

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

/** The app knows better than the page. Its sentence, or the page's if it says the same state. */
function told(run: Run, news: News | undefined): Run {
  if (!news) return run;
  return { ...run, state: news.state, crew: news.crew ?? run.crew, line: news.line ?? (news.state === run.state ? run.line : "") };
}

export function terminalRun(terminal: Terminal & Crewed, status: Status, now: number, news?: News): Run {
  const { agent, phase, plan, crew = null, limits } = terminal, name = terminal.name || plainTitle(terminal.title) || AGENTS[agent];
  const say = (state: RunState, line: string): Run =>
    ({ key: "terminal:" + terminal.id, kind: "terminal", id: terminal.id, name, project: placeName(terminal), crew, agent, state, line });
  // A prompt that did not arrive waits for the person, whatever else goes on there.
  if (unsettled(terminal.draft)) return say("needs_you", draftWords(terminal.draft, terminal.running).title);
  if (status === "ended") return say("resting", terminal.exitCode ? "Ended with an error" : "Ended");
  if (agent === "shell") return say("resting", "Shell");
  const until = phase.state === "waiting" ? phase.until : null;
  const guess: Record<Exclude<Status, "ended">, () => Run> = {
    needs: () => say("needs_you", "Waits for your answer"),
    stopped: () => say("needs_you", stopWords(phase)),
    finished: () => say("ready", terminal.result === "checked" ? `Checked${limits?.check ? `: ${limits.check} passed` : ""}` : "Finished. Waits for your next prompt."),
    working: () => say("working", terminal.checking ? "Keebye runs the check" : plan.repeat && terminal.repeats ? `Sent the prompt again, ${terminal.repeats} of ${plan.repeat.times}` : first(terminal.prompt ?? "")),
    waiting: () => say("waiting", until === null ? "Continues after the reset" : "Continues at " + clock(until * 1000, now)),
    ready: () => say("resting", "Waits for a prompt"),
  };
  return told(guess[status](), news);
}

/** What the app says about a terminal that a member of the crew works in, and about its result. */
export interface Crewed { crew?: FigureId | null; name?: string | null; result?: "finished" | "checked" | null; checking?: boolean; limits?: Limits | null; problem?: string | null; endsAt?: number | null }

/** How many prompts Keebye sends when nobody has set a number. */
export const OWN_ROUNDS = 10;
/** "Works until 6:20 PM. When it has finished, Keebye runs npm test.", or "". */
export function limitWords({ limits, endsAt }: Crewed, now: number): string {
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

export function jobRun(job: Job, { now, away = false, step = "", news }: JobView): Run {
  const say = (state: RunState, line: string): Run =>
    ({ key: "task:" + job.id, kind: "task", id: job.id, name: first(askedFor(job)) || job.label, project: job.project ?? "", crew: null, agent: job.agent ?? null, state, line });
  const seen = (line: string): Run => say(away ? "resting" : "ready", line);
  switch (job.state) {
    case "needs_you": return told(say("needs_you", job.question ? asked(job.question) : "Approve the plan where the agent runs"), news);
    case "done": return seen(first(job.summary ?? "") || "Finished");
    case "failed": return job.limit ? say("needs_you", "Stopped at the usage limit. You can continue it.") : seen(("Did not finish. " + first(job.summary ?? "")).trim());
    case "cancelled": return say("resting", "Stopped");
    case "queued": return say("working", "Starts in a moment");
    default: {
      const at = job.limit?.retry_at ?? job.limit?.resets_at;
      if (job.limit) return told(say("waiting", at ? "Continues at " + clock(Date.parse(at), now) : "Continues after the reset"), news);
      return told(say("working", job.verification === "running" ? "Reviews its work" : step || (job.round && job.rounds ? `Round ${job.round} of ${job.rounds}` : first(job.summary ?? ""))), news);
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

export interface Line { state: RunState; text: string; /** The run it leads to. */ key: string | null }
/** The Lookout's report: who needs you, what is ready, what still works. */
export function report(runs: Run[]): Line[] {
  const line = (state: RunState, found: Run[], none: string, one: string, many: string): Line => ({
    state, key: found[0]?.key ?? null,
    text: !found.length ? none : found.length === 1 ? `${found[0].name} ${one}` : `${found[0].name} and ${found.length - 1} more ${many}`,
  });
  const of = (...states: RunState[]) => states.flatMap(state => runs.filter(run => run.state === state));
  return [
    line("needs_you", of("needs_you"), "Nothing needs you", "needs you", "need you"),
    line("ready", of("ready"), "Nothing new to look at", "is ready for you to look at", "are ready for you to look at"),
    line("working", of("working", "waiting"), "Nothing is working", "is still working", "are still working"),
  ];
}
