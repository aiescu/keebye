// What the app sends in the usual courses of a chat, as its own tests have
// written it down (`agent_chat/courses.rs`), and a player for it.

import { readFileSync } from "node:fs";
import type { AgentSetup, Chat, ChatNews, ChatRow } from "../src/chat-calls";

export type Heard = { event: "agent-chat"; payload: ChatNews } | { event: "agent-chats-changed"; payload: null };
export interface Asked { call: string; with: any; answer?: any; error?: string }
/** What the page hears because of one thing. `asked` is null when the page did not ask for it. */
export interface Deed { heard: Heard[]; asked: Asked | null }
export type CourseName = "answer" | "question" | "limit" | "tooOld" | "signedOutOfAgent" | "withoutPro" | "signedOut";

const COURSES: Record<CourseName, Array<Heard | Asked>> = JSON.parse(readFileSync("tests/fixtures/kee-courses.json", "utf8"));
export const NAMES = Object.keys(COURSES) as CourseName[];

export const rowOf = ({ items: _, ...row }: Chat): ChatRow => row;

/** The app tells what a command does before it answers. This puts the two together. */
export function deeds(name: CourseName): Deed[] {
  const all: Deed[] = [];
  let heard: Heard[] = [];
  for (const step of COURSES[name]) {
    if ("event" in step) { heard.push(step); continue; }
    const last = heard[heard.length - 1], news = last?.event === "agent-chat" ? last.payload : null;
    // Reading alone says nothing. Having seen it does, once.
    const own = step.error !== undefined ? 0 : ({ agent_send: 2, agent_options: 1, agent_stop: 1, agent_chat: news?.row.seen && !news.items.length ? 1 : 0 } as Record<string, number>)[step.call] ?? 0;
    const because = own ? heard.splice(-own) : [];
    all.push(...heard.map(one => ({ heard: [one], asked: null })), { heard: because, asked: step });
    heard = [];
  }
  return [...all, ...heard.map(one => ({ heard: [one], asked: null }))];
}

/** A chat after the news in `heard`. */
export function after(chat: Chat | null, heard: Heard[]): Chat | null {
  for (const one of heard) {
    if (one.event !== "agent-chat") continue;
    const { row, items } = one.payload, known = new Map((chat?.items ?? []).map(item => [item.seq, item]));
    for (const item of items) known.set(item.seq, item);
    chat = { ...row, items: [...known.values()].sort((a, b) => a.seq - b.seq) };
  }
  return chat;
}

/** The app's side of one course: it says what it said then, and takes nothing else. */
export class Course {
  setup!: AgentSetup;
  chat: Chat | null = null;
  private readonly left: Deed[];

  constructor(name: CourseName, private readonly emit: (heard: Heard) => void) {
    this.left = deeds(name);
    this.reads();
  }

  get over(): boolean { return !this.left.length; }

  /** The next thing that the agent does, or that happens to the account. */
  goesOn(): void {
    const next = this.left.shift();
    if (!next || next.asked) throw new Error("The course waits for the page: " + next?.asked?.call);
    this.chat = after(this.chat, next.heard);
    this.reads();
    next.heard.forEach(this.emit);
  }

  invoke(command: string, args: any): unknown {
    const { blocked } = this.setup, next = this.left[0];
    if (command === "agent_setup") return this.setup;
    if (blocked?.why === "signedOut") throw blocked.text;
    if (command === "agent_folders") return [{ id: "/Users/ana/site", name: "site", detail: "/Users/ana/site", git: true }];
    if (command === "agent_chats") return this.chat ? [rowOf(this.chat)] : [];
    if (command === "agent_chat" && (!args.seen || this.chat!.seen)) return this.chat;
    if (next?.asked?.call !== command || JSON.stringify(sorted(args)) !== JSON.stringify(sorted(next.asked.with))) throw new Error(`Not in the course: ${command} ${JSON.stringify(args)}`);
    this.left.shift();
    this.chat = after(this.chat, next.heard);
    this.reads();
    next.heard.forEach(this.emit);
    return next.asked.answer;
  }

  /** What was only looked at is how things stand from here on. What was refused changed nothing, and the page does not ask for it. */
  private reads(): void {
    for (let next = this.left[0]; next?.asked && !next.heard.length; next = this.left[0]) {
      const { call, answer } = this.left.shift()!.asked!;
      if (call === "agent_setup") this.setup = answer;
      if (call === "agent_chat" && answer) this.chat = answer;
    }
  }
}

const sorted = (args: object): unknown => Object.entries(args).sort(([a], [b]) => a < b ? -1 : 1);
