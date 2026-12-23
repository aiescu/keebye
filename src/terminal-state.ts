// What the Terminals window says about a terminal. Pure: the app's answer and
// the clock go in, words come out.

import type { FigureId } from "./figures";

export type Agent = "claude" | "codex" | "shell";
export type Access = "read" | "ask" | "auto";
export interface Plan { keepGoing: boolean; repeat: { prompt: string; times: number } | null }
/** Why autonomous mode ended by itself. */
export type Stop = "repeatsDone" | "tooManyLimits" | "agentClosed" | "accountProblem" | "notSent" | "timeUp" | "roundsDone" | "checkFailed";
/** `until` is in Unix seconds, every other time in milliseconds. */
export type Phase = { state: "off" | "watching" | "needsYou" } | { state: "waiting"; until: number | null } | { state: "stopped"; reason: Stop };
export interface LogEntry { at: number; what: "resumed" | "limit" | "continued" | "repeated" | "notSent" | "uncertain" | "needsYou" | "finished" | "checkPassed" | "checkFailed" | "repair" | "timeUp" | "stopped"; until: number | null }

/** A prompt that is not settled. `id` is 0 while it is still on its way. */
export interface Draft { id: number; state: "waiting" | "queued" | "uncertain" | "unsent"; text: string }

/** One terminal, as `terminals_list` answers (src-tauri/src/factory_terminals.rs). */
/** How long a run may go on by itself. Null: no such limit, or the app's own. */
export interface Limits {
  hours: number | null;
  /** Prompts by Keebye altogether. */
  rounds: number | null;
  /** One command that Keebye runs when the agent has finished. */
  check: string | null;
  /** Give the agent the last lines of a failed check. */
  tellAgent: boolean;
}

export interface Terminal {
  id: string;
  agent: Agent;
  title: string;
  project: string;
  projectName: string;
  access: Access;
  running: boolean;
  exitCode: number | null;
  plan: Plan;
  phase: Phase;
  /** How often the prompt of the plan was sent. */
  repeats: number;
  /** The last prompt Keebye was given for this terminal, or sent to it. */
  prompt: string | null;
  draft: Draft | null;
  log: LogEntry[];
  /** Who of the crew works here, and what the person calls them. */
  crew: FigureId | null;
  name: string | null;
  limits: Limits | null;
  /** When the hours are over, in Unix milliseconds. */
  endsAt: number | null;
  /** The agent says so, or the person's own check passed after it. */
  result: "finished" | "checked" | null;
  /** Keebye runs the check right now. */
  checking: boolean;
  /** Why the check could not run at all. */
  problem: string | null;
}

export const NO_PLAN: Plan = { keepGoing: false, repeat: null };
/** Autonomous mode does something for this terminal. */
export const planned = (plan: Plan): boolean => plan.keepGoing || plan.repeat !== null;

export const AGENTS: Record<Agent, string> = { claude: "Claude Code", codex: "Codex", shell: "Shell" };

/** Output this soon after a key is its echo, not work. */
const ECHO = 400;
/** Output has to go on for this long to count as work. One redraw does not. */
const WORK = 1500;
/** Both agents move something on the screen every second while they work. */
const QUIET = 4000;

/**
 * Whether an agent works, told from when it prints. Only the words on the chip
 * depend on it. What autonomous mode does is decided in the app, from the
 * screen.
 */
export class Activity {
  private typedAt = -Infinity;
  private since = 0;
  private last = -Infinity;
  private worked = false;

  constructor(finished = false) { this.worked = finished; }

  output(now: number): void {
    if (now - this.typedAt < ECHO) return;
    if (now - this.last > QUIET) this.since = now;
    this.last = now;
    if (now - this.since >= WORK) this.worked = true;
  }

  typed(now: number): void {
    this.typedAt = now;
    // The person has seen the result and goes on.
    if (this.at(now) === "finished") this.worked = false;
  }

  at(now: number): "ready" | "working" | "finished" {
    // A program that only draws its screen again, after a click or a new size, has not gone back to work.
    if (now - this.last < QUIET && this.last - this.since >= WORK) return "working";
    return this.worked ? "finished" : "ready";
  }
}

export type Status = "ready" | "working" | "finished" | "needs" | "waiting" | "stopped" | "ended";

export function statusOf(terminal: Terminal, activity: Activity, now: number): Status {
  if (!terminal.running) return "ended";
  if (terminal.phase.state === "needsYou") return "needs";
  if (terminal.phase.state === "waiting") return "waiting";
  // Keebye is at work there, not the agent.
  if (terminal.checking) return "working";
  const doing = activity.at(now);
  return doing !== "working" && stopWords(terminal.phase) ? "stopped" : doing;
}

/** Why autonomous mode gave up, or "" when it did not: a prompt sent as often as asked is no problem. */
export function stopWords(phase: Phase): string {
  if (phase.state !== "stopped") return "";
  if (phase.reason === "tooManyLimits") return "The agent reached its limit several times without finishing anything, so Keebye stopped continuing.";
  if (phase.reason === "accountProblem") return "The account has reached a spending limit. Waiting does not help. Check the account, then continue.";
  if (phase.reason === "notSent") return "Keebye could not send the next prompt, or cannot tell whether it arrived. Look at the terminal first, then continue.";
  if (phase.reason === "timeUp") return "The hours you set are over, so Keebye sends nothing more.";
  if (phase.reason === "roundsDone") return "Keebye has sent as many prompts as you allowed.";
  if (phase.reason === "checkFailed") return "Your check failed three times in a row, or it could not run. Look at the terminal first, then continue.";
  return "";
}

const sameDay = (a: Date, b: Date) => a.toDateString() === b.toDateString();

/** "3:45 AM", with the day in front when it is neither today nor within the next 18 hours. */
export function clock(at: number, now: number): string {
  const date = new Date(at);
  const far = !sameDay(date, new Date(now)) && (at < now || at - now > 18 * 3600_000);
  return new Intl.DateTimeFormat(undefined, { hour: "numeric", minute: "2-digit", ...(far ? { weekday: "short" } : {}) }).format(date);
}

/** The words on a pane's chip. A shell only says when it has ended. */
export function statusLabel(terminal: Terminal, status: Status, now: number): string {
  if (terminal.agent === "shell" && status !== "ended") return "";
  if (status === "waiting") {
    const until = terminal.phase.state === "waiting" ? terminal.phase.until : null;
    return until === null ? "Waiting for the reset" : "Waiting until " + clock(until * 1000, now);
  }
  return { ready: "Ready", working: terminal.checking ? "Checking" : "Working", finished: terminal.result === "checked" ? "Checked" : "Finished", needs: "Needs you", stopped: "Stopped", ended: "Ended" }[status];
}

/** "1 needs you, 3 working": what is worth knowing before looking at the panes. */
export function summary(statuses: Status[], open = statuses.length): string {
  const count = (status: Status) => statuses.filter(s => s === status).length;
  const parts: string[] = [];
  const add = (n: number, words: string) => { if (n) parts.push(n + " " + words); };
  add(count("working"), "working");
  add(count("waiting"), "waiting");
  add(count("finished"), "finished");
  if (!parts.length && !count("needs") && open) return open === 1 ? "1 terminal" : open + " terminals";
  return parts.join(", ");
}

/** What autonomous mode is going to do, in plain words. */
export function planWords(plan: Plan, repeats = 0): string {
  const parts: string[] = [];
  if (plan.keepGoing) parts.push("At its usage limit, Keebye waits for the reset and tells the agent to continue.");
  if (plan.repeat) parts.push(plan.repeat.times === 1 ? "When the agent has finished, Keebye sends the prompt once more."
    : `Each time the agent has finished, Keebye sends the prompt again, ${plan.repeat.times} times at most.`);
  if (plan.repeat && repeats) parts.push(`Sent ${repeats} of ${plan.repeat.times} so far.`);
  return parts.length ? parts.join(" ") + " A question always waits for you." : "Off. The agent stops when it has finished or reached its limit.";
}

/** What the other agent is asked when it takes over from one at its limit. The person reads it before it is sent. */
export const handover = (prompt: string | null): string =>
  (prompt ? prompt.trim() + "\n\n" : "") + "Another agent worked on this in the same folder until it reached its usage limit. Look at the current state first, then go on from there.";

/** The same in a few words, for the button that opens autonomous mode. */
export function planHint(plan: Plan, repeats = 0): string {
  if (!planned(plan)) return "Autonomous mode is off. Click to let the agent keep going by itself.";
  const parts = [plan.keepGoing ? "continues after a usage limit" : "", plan.repeat ? "sends the prompt again" + (repeats ? ` (${repeats} of ${plan.repeat.times})` : "") : ""];
  return "Autonomous mode is on: " + parts.filter(Boolean).join(", ") + ".";
}

/** Keebye has given up on this prompt, and the person decides about it. */
export const unsettled = (draft: Draft | null): draft is Draft => draft?.state === "unsent" || draft?.state === "uncertain";

/** How a prompt stands. Nobody can see whether an agent has read it, so this never says so. */
export function draftWords(draft: Draft, running: boolean): { title: string; text: string } {
  switch (draft.state) {
    case "waiting": return { title: "Prompt not sent yet", text: "Keebye sends it once, as soon as the terminal can take it." };
    case "queued": return { title: "Prompt on its way", text: "The terminal has not taken it yet. It goes in once, as soon as the program reads again." };
    case "unsent": return { title: "Prompt not sent", text: "It did not reach the terminal, and Keebye does not send it again by itself." + (running ? "" : " Start the terminal again to send it.") };
    case "uncertain": return { title: "Not sure the prompt arrived", text: "The terminal may have taken it, or a part of it. Look at the terminal first, so that nothing is sent twice." + (running ? "" : " Start the terminal again to send it.") };
  }
}

/** What a pane's chip means. */
export const STATUS_HINT: Record<Status | "starting", string> = {
  starting: "The program is starting.",
  ready: "The agent waits for a prompt.",
  working: "The agent is working.",
  finished: "The agent has finished and waits for your next prompt.",
  needs: "It waits for you. Answer its question, or send or delete what is in its input line.",
  waiting: "At the usage limit. Click to continue now or with the other agent.",
  stopped: "Autonomous mode has stopped. Click to see why.",
  ended: "The program has ended.",
};

/** One line of the record of what autonomous mode did. */
export function logWords(entry: LogEntry, now: number): string {
  switch (entry.what) {
    case "limit": return entry.until === null ? "Reached the usage limit. The reset time is not known." : `Reached the usage limit. It resets at ${clock(entry.until * 1000, now)}.`;
    case "continued": return "Told the agent to continue.";
    case "repeated": return "Sent the prompt again.";
    case "notSent": return "Could not send the next prompt.";
    case "uncertain": return "Not sure the next prompt arrived. It was not sent a second time.";
    case "needsYou": return "Waited for you: a question, or a text that was not sent.";
    case "finished": return "The agent finished.";
    case "checkPassed": return "Your check passed.";
    case "checkFailed": return "Your check failed.";
    case "repair": return "Told the agent that the check failed.";
    case "timeUp": return "The hours you set are over.";
    case "resumed": return "Opened again after Keebye was closed.";
    case "stopped": return "Autonomous mode stopped.";
  }
}

/** Why a prompt cannot go to this terminal, or "". */
export const refusal = (terminal: Terminal): string => terminal.running ? "" : "Ended";

/** The pane's name: its project, or the home folder of a shell. */
export const placeName = (terminal: Pick<Terminal, "projectName">): string => terminal.projectName || "Home folder";

/** The program's title without the marks some agents turn in front of it while they work. */
export const plainTitle = (title: string): string => title.replace(/^[^\p{L}\p{N}~/\\.]+/u, "").trim();
