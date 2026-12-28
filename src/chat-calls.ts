// The commands of the agent one talks to, with their types.

import { invoke } from "@tauri-apps/api/core";
import type { Project, Size } from "./terminal-calls";
import type { Terminal } from "./terminal-state";

/** The program on this computer that does the thinking, with the person's own sign-in. */
export type Works = "claude" | "codex";
/** Why nobody can write to it now. The page goes by `why` and shows `text`. `paused`: there is Pro, but that has to be checked again. */
export interface Blocked { why: "signedOut" | "pro" | "paused" | "other"; text: string }
export interface AgentSetup { name: string; note: string; works: Works | null; found: Works[]; blocked: Blocked | null; /** The sentence why nothing about Kee is saved now. */ unkept: string | null }

export interface ChatRow {
  id: string;
  title: string;
  project: { id: string; name: string; path: string; git: boolean } | null;
  works: Works;
  access: "read" | "edit";
  state: "resting" | "working" | "ready" | "needs" | "limit";
  line: string;
  updatedAt: string;
  /** Go on by itself once the limit has reset, and when that is. */
  keepGoing: boolean;
  retryAt: string | null;
  /** False from the end of a turn until the person has had the chat in front of them. */
  seen: boolean;
  /** Grows with every change. Answers and events can overtake each other, and the row with the larger number is the later one. */
  change: number;
}

export type You = { seq: number; kind: "you"; text: string; at: string };
/** Markdown. The same `seq` comes again while it grows. */
export type Answer = { seq: number; kind: "agent"; text: string; at: string; done: boolean };
export type Step = { seq: number; kind: "step"; icon: "read" | "edit" | "search" | "run" | "web" | "think"; text: string; detail: string | null; state: "running" | "done" | "failed" };
export type Note = { seq: number; kind: "note"; tone: "info" | "problem"; text: string; action: "signIn" | "update" | "retry" | "keepGoing" | "otherAgent" | "pro" | null };
export type ChatItem = You | Answer | Step | Note;

export interface Chat extends ChatRow { items: ChatItem[] }
/** The event `agent-chat`: the row, and the items that are new or have grown. */
export interface ChatNews { row: ChatRow; items: ChatItem[] }
/** `id` null begins a chat. `project` is the id of a listed folder. */
export interface Message { id: string | null; text: string; project: string | null; access: ChatRow["access"]; keepGoing: boolean }

export const chatCalls = {
  setup: () => invoke<AgentSetup>("agent_setup"),
  save: (name: string, note: string) => invoke<AgentSetup>("agent_save", { name, note }),
  choose: (works: Works) => invoke<AgentSetup>("agent_choose", { works }),
  /** Folders for chats need no Git. Those for terminals do. */
  folders: () => invoke<Project[]>("agent_folders"),
  chooseFolder: () => invoke<Project | null>("agent_choose_folder"),
  chats: () => invoke<ChatRow[]>("agent_chats"),
  /** `seen`: the person has it in front of them. Then nothing in it is new any more. */
  chat: (id: string, seen: boolean) => invoke<Chat>("agent_chat", { id, seen }),
  send: (message: Message) => invoke<Chat>("agent_send", { ...message }),
  stop: (id: string) => invoke<ChatRow>("agent_stop", { id }),
  /** The last message again, with the other agent when `works` names it. */
  retry: (id: string, works: Works | null) => invoke<ChatRow>("agent_retry", { id, works }),
  options: (id: string, access: ChatRow["access"], keepGoing: boolean) => invoke<ChatRow>("agent_options", { id, access, keepGoing }),
  rename: (id: string, title: string) => invoke<ChatRow>("agent_rename", { id, title }),
  remove: (id: string) => invoke<void>("agent_delete", { id }),
  /** The agent itself, in a terminal, where one signs in. */
  signIn: (works: Works, size: Size) => invoke<Terminal>("agent_sign_in", { works, ...size }),
};
