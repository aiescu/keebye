// How a chat reads. Pure: items of the app go in, turns and words come out.

import type { AgentSetup, Answer, ChatItem, ChatRow, Note, Step, Works, You } from "./chat-calls";
import type { FigureState } from "./figures";
import { flat, type Run } from "./room-state";

/** `more` replaces what has the same number. The rest goes where its number says. */
export function merge(items: ChatItem[], more: ChatItem[]): ChatItem[] {
  const all = new Map([...items, ...more].map(item => [item.seq, item]));
  return [...all.values()].sort((a, b) => a.seq - b.seq);
}

/** One question and what came of it. */
export interface Turn {
  you: You | null;
  /** Steps, what the agent said on the way, and notes from before it went on. It folds up to one line. */
  work: (Step | Answer | Note)[];
  /** Its last words. They stand out as soon as they begin, so nothing moves when it is done. */
  answer: Answer | null;
  /** What it does right now, after its last words. */
  now: Step[];
  /** What Keebye says about how it stands now. */
  notes: Note[];
  over: boolean;
}

/** `working`: the agent is still at the last one. */
export function turns(items: ChatItem[], working: boolean): Turn[] {
  const all: Turn[] = [];
  for (const item of items) {
    if (item.kind === "you" || !all.length) all.push({ you: item.kind === "you" ? item : null, work: [], answer: null, now: [], notes: [], over: true });
    const turn = all[all.length - 1];
    if (item.kind === "note") {
      // What comes again word for word stands only in its last place.
      const stays = (one: ChatItem) => one.kind !== "note" || !!one.action || one.text !== item.text;
      turn.notes = [...turn.notes.filter(stays), item];
      turn.work = turn.work.filter(stays);
    } else if (item.kind !== "you") {
      // It went on after them, so what they say is past.
      if (turn.notes.length) turn.work.push(...turn.now.splice(0), ...turn.notes.splice(0));
      if (item.kind === "step") turn.now.push(item);
      else {
        turn.work.push(...(turn.answer ? [turn.answer] : []), ...turn.now);
        Object.assign(turn, { answer: item, now: [] });
      }
    }
  }
  if (working && all.length) all[all.length - 1].over = false;
  // "Thinking" makes room for what comes next. At the end nothing came.
  for (const turn of all) if (turn.over) turn.work.push(...turn.now.splice(0).filter(step => step.icon !== "think" || step.state !== "running"));
  for (const turn of all) turn.work.sort((a, b) => a.seq - b.seq);
  return all;
}

const count = (n: number, one: string): string => `${n} ${one}${n === 1 ? "" : "s"}`;

function lasted(ms: number): string {
  const seconds = Math.max(1, Math.round(ms / 1000)), minutes = Math.round(seconds / 60);
  if (seconds < 60) return count(seconds, "second");
  if (minutes < 60) return count(minutes, "minute");
  const rest = minutes % 60;
  return count(Math.floor(minutes / 60), "hour") + (rest > 4 ? " " + count(rest, "minute") : "");
}

/** It stopped and went on later. Nothing says how long it stood still, so the question does not tell when the work began. */
export const interrupted = ({ work }: Turn): boolean => work.some(one => one.kind === "note");

/** "Worked for 40 seconds, 6 steps", or "" when there is nothing to fold up. */
export function worked(turn: Turn): string {
  const { you, work, answer, over } = turn;
  if (!work.length) return "";
  const steps = work.filter(one => one.kind === "step").length, took = over && you && answer && !interrupted(turn) ? Date.parse(answer.at) - Date.parse(you.at) : NaN;
  return [took >= 0 ? "Worked for " + lasted(took) : "", steps ? count(steps, "step") : ""].filter(Boolean).join(", ") || "On the way";
}

const STANDS: Record<ChatRow["state"], FigureState> = { resting: "resting", working: "working", ready: "ready", needs: "needs_you", limit: "needs_you" };
/** A chat stays on the list for weeks, so what is asked in it needs the person only until they have seen it. */
export const stands = ({ state, seen, retryAt }: ChatRow): FigureState =>
  state === "limit" && retryAt ? "waiting" : seen && state !== "working" ? "resting" : STANDS[state];

/** A chat as the list and "What needs me?" show it. */
export const chatRun = (row: ChatRow): Run => {
  const { id, title, project, works, line } = row;
  return { key: "chat:" + id, kind: "chat", id, name: title.trim() || "New chat", project: project?.name ?? "", agent: works, state: stands(row), line: flat(line) };
};

export const REPORT = "What needs me?";
export const asksForReport = (text: string): boolean => /^what needs me\s*\?*$/i.test(text.trim());

/** Which agent does the work. Null: the person has to say so, or there is none. */
export const worksWith = ({ works, found }: AgentSetup): Works | null => works && found.includes(works) ? works : found.length === 1 ? found[0] : null;
