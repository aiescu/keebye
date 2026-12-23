// The commands of src-tauri/src/factory_terminals.rs, with their types.

import { invoke } from "@tauri-apps/api/core";
import type { CrewAnswer } from "./crew";
import type { FigureId } from "./figures";
import type { Access, Agent, Plan, Terminal } from "./terminal-state";

/** A folder the person may open a terminal in. `detail` is its full path. */
export interface Project { id: string; name: string; detail: string }
/** `blocked` is the sentence why nothing can be opened: signed out, or no Pro. */
export interface Agents { claude: boolean; codex: boolean; blocked: string | null }
/** `read`: a member of the crew that changes nothing. */
export interface OpenRequest { agent: Agent; project: string; access: Access | "read"; prompt?: string; crew?: FigureId; cols: number; rows: number }
/** What quitting Keebye would end. `waiting` terminals wait for a usage limit. */
export interface AtWork { working: number; waiting: number; tasks: number }
/** A run that was open when Keebye ended, as it was last seen. */
export interface OpenRun {
  id: string;
  crew: FigureId | null;
  name: string | null;
  agent: "claude" | "codex";
  access: Access | "read";
  project: string;
  projectName: string;
  state: "working" | "waiting" | "needsYou" | "finished" | "checked" | "resting" | "stopped" | "ended";
  openedAt: number;
  lastAt: number;
  prompt: string | null;
  /** `fresh`: only a new conversation can be opened. `why` is the sentence for it, as for `blocked`. */
  next: "resume" | "fresh" | "blocked";
  why: string | null;
  /** The agent is told to go on. Otherwise its conversation is only opened. */
  goesOn: boolean;
}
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
export interface Size { cols: number; rows: number }

export const calls = {
  list: () => invoke<Terminal[]>("terminals_list"),
  open: (request: OpenRequest) => invoke<Terminal>("terminals_open", { request }),
  attach: (id: string) => invoke<{ seq: number; data: string }>("terminals_attach", { id }),
  input: (id: string, data: string) => invoke<void>("terminals_input", { id, data }),
  resize: (id: string, size: Size) => invoke<void>("terminals_resize", { id, ...size }),
  send: (ids: string[], text: string) => invoke<{ sent: string[]; skipped: string[] }>("terminals_send", { ids, text }),
  /** Sends a prompt that did not arrive, or discards it without `text`. */
  draft: (id: string, draft: number, text: string | null) => invoke<Terminal>("terminals_draft", { id, draft, text }),
  plan: (id: string, plan: Plan) => invoke<Terminal>("terminals_plan", { id, plan }),
  limits: (id: string, limits: Limits | null) => invoke<Terminal>("runs_limits", { id, limits }),
  restart: (id: string, size: Size) => invoke<Terminal>("terminals_restart", { id, ...size }),
  plans: () => invoke<void>("auth_open_site", { path: "/#pricing" }),
  close: (id: string) => invoke<void>("terminals_close", { id }),
  focus: (id: string | null) => invoke<void>("terminals_focus", { id }),
  projects: () => invoke<Project[]>("terminals_projects"),
  chooseProject: () => invoke<Project | null>("terminals_choose_project"),
  agents: () => invoke<Agents>("terminals_agents"),
  /** The terminal or task that the person opened from a notice, said once. */
  target: () => invoke<string | null>("notice_target"),
  crew: () => invoke<CrewAnswer[]>("crew_list"),
  openRuns: () => invoke<OpenRun[]>("runs_open"),
  goOn: (id: string, size: Size) => invoke<Terminal>("runs_continue", { id, ...size }),
  forget: (id: string) => invoke<void>("runs_remove", { id }),
  forgetAll: () => invoke<void>("runs_remove_all"),
  quitQuestion: () => invoke<AtWork | null>("terminals_quit_question"),
  quit: (quit: boolean) => invoke<void>("terminals_quit", { quit }),
};
