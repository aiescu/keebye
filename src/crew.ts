// The crew: who can be asked for help in the Factory. One list for the shelf,
// the empty window and the New dialog. The app says who can be started
// (`crew_list`). Without that answer the five are there, and only the Lookout,
// which is Keebye itself, does something.

import type { FigureId } from "./figures";
import type { Agents } from "./terminal-calls";

export interface Member {
  id: FigureId;
  name: string;
  /** What it does, in one sentence. */
  job: string;
  /** Who can do it. Empty: nobody has to be started for it, or nobody can be yet. */
  agents: ("claude" | "codex")[];
  onlyReads: boolean;
  /** Something one could ask it for. */
  example: string;
  /** What its agent is told, in Markdown, and the person's own notes that go along. */
  method: string;
  note: string;
}

/** One member, as `crew_list` answers. */
export interface CrewAnswer extends Omit<Member, "job" | "example" | "method"> { ownName: string | null; line: string; instructions: string }

const CREW: readonly Omit<Member, "method" | "note">[] = [
  { id: "lookout", name: "Lookout", job: "Says what happened and who needs you", agents: [], onlyReads: true, example: "" },
  { id: "reader", name: "Second Reader", job: "Checks finished work", agents: [], onlyReads: true, example: "Check what changed on this branch." },
  { id: "planner", name: "Planner", job: "Turns an idea into a plan", agents: [], onlyReads: true, example: "Every Monday I want a short report about the week before." },
  { id: "designer", name: "Designer", job: "Makes a screen calmer", agents: [], onlyReads: false, example: "The settings page feels crowded." },
  { id: "writer", name: "Writer", job: "Drafts posts and pages", agents: [], onlyReads: false, example: "Write a short post about the new search." },
];

/** The five in their order, with what the app says about them. */
export function crewFrom(answer: CrewAnswer[] | null): Member[] {
  return CREW.map(known => {
    const told = Array.isArray(answer) ? answer.find(one => one?.id === known.id) : undefined;
    return told ? { ...known, name: told.ownName || told.name, job: told.line.replace(/\.$/, ""), agents: told.agents, onlyReads: told.onlyReads, method: told.instructions, note: told.note } : { ...known, method: "", note: "" };
  });
}

/** The agents on this computer that can do its job. */
export const doers = (member: Member, agents: Agents): Member["agents"] => agents.blocked ? [] : member.agents.filter(agent => agents[agent]);
