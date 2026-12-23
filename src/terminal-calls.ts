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
  quitQuestion: () => invoke<AtWork | null>("terminals_quit_question"),
  quit: (quit: boolean) => invoke<void>("terminals_quit", { quit }),
};
