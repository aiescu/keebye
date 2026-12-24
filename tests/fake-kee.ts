// The app's side of the chats with Kee, without an agent. What the agent does
// is told with `does`. For tests and for pictures of the page.

import type { AgentSetup, Chat, ChatItem, ChatRow, Message } from "../src/chat-calls";
import type { Project } from "../src/terminal-calls";

type NewItem = ChatItem extends infer One ? One extends ChatItem ? Omit<One, "seq" | "at"> & { seq?: number; at?: string } : never : never;

export class FakeKee {
  setup: AgentSetup = { name: "Kee", note: "", works: "claude", found: ["claude", "codex"], blocked: null, unkept: null };
  /** The newest first. */
  chats: Chat[] = [];
  /** Folders that only a chat may use, for example without Git. */
  folders: Project[] = [];
  /** What the folder dialog answers. Null is Cancel. */
  picked: Project | null = null;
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

  private listed = (): Project[] => [...this.folders, ...this.projects()];

  /** The agent goes on: new items at the end, or a known `seq` again. What ends in front of the person has been seen. */
  does(id: string, items: NewItem[], row: Partial<ChatRow> = {}): void {
    const chat = this.get(id), ends = chat.state === "working" && !!row.state && row.state !== "working", seen = this.front === id;
    Object.assign(chat, ends ? { seen } : {}, row, { updatedAt: this.at() });
    if (ends && seen && chat.state === "ready") chat.state = "resting";
    this.emit("agent-chat", structuredClone({ row: this.row(chat), items: this.put(chat, items) }));
  }

  /** The agent is at its usage limit. The words are those of `standing.rs`. */
  limit(id: string): void {
    const chat = this.get(id), names = { claude: "Claude Code", codex: "Codex" }, other = chat.works === "claude" ? "codex" : "claude";
    const until = new Date(this.now() + 3 * 3600_000), text = `${names[chat.works]} reached its usage limit. `;
    const clock = (at: Date) => `${at.getHours()}:${String(at.getMinutes()).padStart(2, "0")}`, later = new Date(until.getTime() + 60_000);
    if (chat.keepGoing) return this.does(id, [...this.retired(chat), { kind: "note", tone: "info", text: `${text}${this.setup.name} goes on at ${clock(later)}.`, action: "keepGoing" }], { state: "limit", line: "Goes on at " + clock(later), retryAt: later.toISOString() });
    this.does(id, [...this.retired(chat), { kind: "note", tone: "problem", text: `${text}It resets at ${clock(until)}.`, action: "keepGoing" },
      ...(this.setup.found.includes(other) ? [{ kind: "note", tone: "info", text: `${names[other]} can go on with this chat on its own account.`, action: "otherAgent" } as const] : [])], { state: "limit", line: names[chat.works] + " is at its usage limit", retryAt: null });
  }

  /** The notes with a button lose it when the chat goes on. */
  private retired = (chat: Chat): ChatItem[] => chat.items.filter(item => item.kind === "note" && item.action).map(item => ({ ...item, action: null }) as ChatItem);

  private options({ id, access, keepGoing }: any): ChatRow {
    const chat = this.get(id), turned = chat.keepGoing !== keepGoing;
    Object.assign(chat, { access: chat.project ? access : "read", keepGoing });
    if (turned && chat.state === "limit") this.limit(id); else this.does(id, []);
    return this.row(chat);
  }

  invoke(command: string, args: any): unknown {
    const { blocked } = this.setup;
    // Without Pro everything can be read, stopped, renamed and deleted. Only new work needs it.
    if (blocked && (blocked.why === "signedOut" ? command !== "agent_setup" : ["agent_send", "agent_retry", "agent_sign_in"].includes(command) || command === "agent_options" && this.more(args))) throw blocked.text;
    switch (command) {
      case "agent_setup": return this.setup;
      case "agent_save": return this.own({ name: args.name.trim() || "Kee", note: args.note });
      case "agent_choose": return this.own({ works: args.works });
      case "agent_folders": return this.listed();
      case "agent_choose_folder":
        if (this.picked && !this.listed().some(one => one.id === this.picked!.id)) this.folders.unshift(this.picked);
        return this.picked;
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
      case "agent_options": return this.options(args);
      case "agent_rename": return this.row(Object.assign(this.get(args.id), { title: args.title }));
      case "agent_delete": this.get(args.id); this.chats = this.chats.filter(chat => chat.id !== args.id); return this.emit("agent-chats-changed");
    }
    throw new Error("Unknown command " + command);
  }

  /** Where nothing can be saved it counts until Keebye closes, and the answer is the reason. */
  private own(change: Partial<AgentSetup>): AgentSetup {
    Object.assign(this.setup, change);
    if (this.setup.unkept) throw this.setup.unkept;
    return this.setup;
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
    const folder = this.listed().find(one => one.id === project);
    if (project && !folder) throw "Choose a folder first.";
    const chat = id ? this.get(id) : this.add([], { title: text, project: folder ? { id: folder.id, name: folder.name, path: folder.detail, git: folder.git } : null, access: folder ? access : "read", keepGoing });
    this.put(chat, [{ kind: "you", text }]);
    this.begin(chat);
    this.row(chat);
    return chat;
  }

  private begin(chat: Chat): ChatRow {
    this.does(chat.id, [...this.retired(chat), { kind: "step", icon: "think", text: "Thinking", detail: null, state: "running" }], { state: "working", line: "Thinking", retryAt: null, seen: true });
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
