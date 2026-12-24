// The app's side of the chats with Kee, without an agent. What the agent does
// is told with `does`. For tests and for pictures of the page.

import type { AgentSetup, Chat, ChatItem, ChatRow, Message } from "../src/chat-calls";
import type { Project } from "../src/terminal-calls";

type NewItem = ChatItem extends infer One ? One extends ChatItem ? Omit<One, "seq" | "at"> & { seq?: number; at?: string } : never : never;

export class FakeKee {
  setup: AgentSetup = { name: "Kee", note: "", works: "claude", found: ["claude", "codex"], blocked: null };
  /** The newest first. */
  chats: Chat[] = [];
  /** What the page says that the person has in front of them. */
  front: string | null = null;
  private next = 1;
  private changes = 0;
  /** Each row as it was given away last. */
  private readonly given = new Map<string, string>();

  constructor(private readonly emit: (event: string, payload?: unknown) => void, private readonly now: () => number, private readonly projects: () => Project[]) {}

  /** A chat from before. */
  add(items: NewItem[] = [], more: Partial<ChatRow> = {}): Chat {
    const chat: Chat = {
      id: "c-" + this.next++, title: "A chat", project: null, works: this.setup.works ?? "claude", access: "read", state: "resting", line: "",
      updatedAt: this.at(), keepGoing: false, retryAt: null, seen: !["ready", "needs", "limit"].includes(more.state ?? ""), change: 0, items: [], ...more,
    };
    this.put(chat, items);
    this.chats.unshift(chat);
    return chat;
  }

  /** The agent goes on: new items at the end, or a known `seq` again. What ends in front of the person has been seen. */
  does(id: string, items: NewItem[], row: Partial<ChatRow> = {}): void {
    const chat = this.get(id), ends = chat.state === "working" && !!row.state && row.state !== "working", seen = this.front === id;
    Object.assign(chat, ends ? { seen } : {}, row, { updatedAt: this.at() });
    if (ends && seen && chat.state === "ready") chat.state = "resting";
    this.emit("agent-chat", structuredClone({ row: this.row(chat), items: this.put(chat, items) }));
  }

  invoke(command: string, args: any): unknown {
    const { blocked } = this.setup;
    // Without Pro everything can be read, stopped, renamed and deleted. Only new work needs it.
    if (blocked && (blocked.why === "signedOut" ? command !== "agent_setup" : ["agent_send", "agent_retry", "agent_sign_in"].includes(command) || command === "agent_options" && this.more(args))) throw blocked.text;
    switch (command) {
      case "agent_setup": return this.setup;
      case "agent_save": return Object.assign(this.setup, { name: args.name.trim() || "Kee", note: args.note });
      case "agent_choose": return Object.assign(this.setup, { works: args.works });
      case "agent_chats": return this.chats.map(chat => this.row(chat));
      case "agent_chat": {
        const chat = this.get(args.id);
        if (!args.seen || chat.seen) this.row(chat);
        else this.does(chat.id, [], { seen: true, state: chat.state === "ready" ? "resting" : chat.state });
        return chat;
      }
      case "agent_send": return this.send(args);
      case "agent_stop": {
        const chat = this.get(args.id), last = chat.items[chat.items.length - 1];
        chat.items = chat.items.filter(item => item !== last || item.kind !== "step" || item.icon !== "think");
        this.does(chat.id, [{ kind: "note", tone: "info", text: "Stopped.", action: null }], { state: "resting", line: "Stopped" });
        return this.row(chat);
      }
      case "agent_retry": return this.begin(Object.assign(this.get(args.id), { works: args.works ?? this.get(args.id).works }));
      case "agent_options": return this.row(Object.assign(this.get(args.id), { access: args.access, keepGoing: args.keepGoing, retryAt: args.keepGoing && this.get(args.id).state === "limit" ? new Date(this.now() + 3 * 3600_000).toISOString() : null }));
      case "agent_rename": return this.row(Object.assign(this.get(args.id), { title: args.title }));
      case "agent_delete": this.get(args.id); this.chats = this.chats.filter(chat => chat.id !== args.id); return this.emit("agent-chats-changed");
    }
    throw new Error("Unknown command " + command);
  }

  /** Lets the chat do more than it may now. */
  private more({ id, access, keepGoing }: any): boolean {
    const chat = this.get(id);
    return keepGoing && !chat.keepGoing || access === "edit" && chat.access === "read";
  }

  get(id: string): Chat {
    const chat = this.chats.find(one => one.id === id);
    if (!chat) throw "This chat is not there any more.";
    return chat;
  }

  private send({ id, text, project, access, keepGoing }: Message): Chat {
    if (id && this.get(id).state === "working") throw `${this.setup.name} is still working in this chat.`;
    const folder = this.projects().find(one => one.id === project);
    const chat = id ? this.get(id) : this.add([], { title: text, project: folder ? { id: folder.id, name: folder.name, path: folder.detail } : null, access: folder ? access : "read", keepGoing });
    this.put(chat, [{ kind: "you", text }]);
    this.begin(chat);
    this.row(chat);
    return chat;
  }

  private begin(chat: Chat): ChatRow {
    const retired = chat.items.filter(item => item.kind === "note" && item.action).map(item => ({ ...item, action: null }) as ChatItem);
    this.does(chat.id, [...retired, { kind: "step", icon: "think", text: "Thinking", detail: null, state: "running" }], { state: "working", line: "Thinking", seen: true });
    this.emit("agent-chats-changed");
    return this.row(chat);
  }

  private at = (): string => new Date(this.now()).toISOString();
  /** The row for whoever asks. It has a new number when it is not the one that was given away last. */
  private row(chat: Chat): ChatRow {
    const now = (): ChatRow => { const { items: _, ...row } = chat; return row; };
    if (this.given.get(chat.id) !== JSON.stringify(now())) chat.change = ++this.changes;
    this.given.set(chat.id, JSON.stringify(now()));
    return now();
  }
  private put(chat: Chat, items: NewItem[]): ChatItem[] {
    return items.map(item => {
      const last = chat.items[chat.items.length - 1]?.seq ?? 0, seq = item.seq ?? last + 1;
      const full = { ...(item.kind === "you" || item.kind === "agent" ? { at: this.at() } : {}), ...item, seq } as ChatItem;
      chat.items = [...chat.items.filter(one => one.seq !== seq), full].sort((a, b) => a.seq - b.seq);
      return full;
    });
  }
}
