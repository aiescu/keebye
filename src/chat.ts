// The talks with Kee: the first page, an open chat, and what the app says about
// both. The work itself runs in the app and goes on without this window.

import { listen } from "@tauri-apps/api/event";
import { chatCalls, type AgentSetup, type Chat, type ChatItem, type ChatNews, type ChatRow, type Note, type Works } from "./chat-calls";
import { wireField } from "./chat-field";
import { wireHead } from "./chat-head";
import { wireStart, type Hurdle } from "./chat-start";
import { asksForReport, chatRun, merge, turns, worksWith } from "./chat-state";
import { other, wireThread, type Action } from "./chat-thread";
import { confirmCopied, copyText } from "./copy";
import { prefersMotion, TRAVEL } from "./motion";
import { afterPress, released } from "./press";
import { flat, report, type Run } from "./room-state";
import { calls, type Project } from "./terminal-calls";
import { el, write } from "./terminal-dom";
import type { Offer, Wish } from "./terminal-new";
import { uiError } from "./ui-error";

export interface KeeOwner {
  offer(): Offer;
  /** Look again for agents, folders and the account. */
  load(): Promise<void>;
  /** Start a terminal and answer with a sentence when something went wrong. */
  open(wish: Wish): Promise<string>;
  /** The agent itself in a pane, to sign in there. */
  signIn(works: Works): Promise<string>;
  /** Everything that goes on, for "What needs me?". */
  runs(): Run[];
  openRun(key: string): void;
  openLink(url: string): void;
  back(): void;
  notice(text: string): void;
  /** Another chat is open, or one of them stands differently. */
  changed(): void;
  /** The keyboard came to the field or left it. */
  typing(): void;
}

export interface Kee {
  /** Listen to the app. Before the first `load`, so nothing falls between them. */
  listen(): Promise<unknown>;
  /** Who Kee is, and every chat of this account. */
  load(): Promise<void>;
  /** Another account, with chats of its own. */
  leave(): void;
  /** Whether there is something to show already. */
  ready(): boolean;
  draw(): void;
  runs(): Run[];
  /** The open chat, or null on the first page. */
  chat(): string | null;
  name(): string;
  /** Show a chat. False when this account has none with that ID. */
  open(id: string): boolean;
  /** The first page, for a new chat. */
  start(): void;
  focus(): void;
  /** Whether words that are spoken now go into the field. */
  listens(): boolean;
  /** The person looks at the open chat. */
  seen(): void;
  tick(now: number): void;
}

/** Whoever comes down so near to the end of a chat follows its last words again. */
const NEAR = 48;
/** The figure stands up for a moment when the answer is there, then it rests. */
const SEEN = 4000;
/** More of an answer is not read aloud by itself. */
const ALOUD = 400;

/** What the maker of each agent says about updating it. */
const UPDATE: Record<Works, string> = { claude: "https://code.claude.com/docs/en/setup#update-claude-code", codex: "https://learn.chatgpt.com/docs/codex/cli#getting-started" };

/** What stays of `typed` when `sent` has gone out: the words that came in meanwhile, after it or in its place. */
function rest(typed: string, sent: string): string {
  const from = typed.trimStart(), more = from.slice(sent.length);
  return from.startsWith(sent) && /^(\s|$)/.test(more) ? more.trimStart() : typed;
}

export function wireKee(owner: KeeOwner): Kee {
  const root = el("kee"), scroll = el("chat-scroll"), form = el("kee-form"), newest = el("chat-newest");
  let setup: AgentSetup | null = null, folders: Project[] = [], rows: ChatRow[] = [], current: string | null = null;
  /** Counts the accounts. An answer for an earlier one is not shown. */
  let account = 0, seeing: ReturnType<typeof setTimeout> | undefined, sending = false;
  /** The chat stays at its end while it grows. `stood` is where it was scrolled to when anybody last looked. */
  let follows = true, stood = 0;
  const loaded = new Map<string, Chat>(), drafts = new Map<string | null, string>();
  const row = (): ChatRow | null => rows.find(one => one.id === current) ?? null;
  const called = () => setup?.name.trim() || "Kee";

  const hurdle = (): Hurdle => !setup || setup.blocked ? "blocked" : !setup.found.length ? "none" : !worksWith(setup) ? "choose" : "start";

  // --- The page ----------------------------------------------------------------

  function draw(): void {
    if (!setup) return;
    const chat = row(), stands = hurdle(), talks = !!chat;
    root.dataset.view = talks ? "chat" : stands;
    root.setAttribute("aria-label", called());
    el("chat-head").hidden = scroll.hidden = !talks;
    el("kee-hello").hidden = el("kee-below").hidden = talks;
    form.hidden = !talks && stands !== "start";
    // The first page has a place of its own for it.
    el("kee-unkept").hidden = !talks || !setup.unkept;
    write(el("kee-unkept"), setup.unkept);
    head.draw(chat, setup);
    field.draw(chat, called(), worksWith(setup), talks ? setup.blocked : null);
    start.draw(setup, talks ? "start" : stands, field.hasKeyboard() && document.hasFocus());
    if (talks) drawThread(); else thread.draw(null, called());
  }

  function drawThread(): void {
    const chat = loaded.get(current!), marks = getSelection(), marked = !!marks && !marks.isCollapsed && marks.getRangeAt(0).intersectsNode(el("chat-thread"));
    thread.draw(chat ? { ...chat, ...row()! } : null, called());
    // What somebody marks to copy must not go away under the pointer.
    if (marked && scroll.scrollHeight - scroll.clientHeight - scroll.scrollTop > 1) follows = false;
    follow();
  }

  /**
   * Where the person stands. Whoever goes up, however little and by whatever
   * means, reads from there on. Only down at the end the chat follows again.
   */
  function look(): void {
    const at = scroll.scrollTop, below = scroll.scrollHeight - scroll.clientHeight - at;
    // Behind the terminals it has no height, and nobody moves it.
    if (scroll.clientHeight) {
      if (below <= 1 || at > stood && below < NEAR) follows = true; else if (at < stood) follows = false;
      stood = at;
    }
    newest.hidden = follows;
  }
  /** Stay at the end, unless the person has gone back to read. */
  function follow(): void {
    look();
    if (!follows) return;
    scroll.scrollTop = scroll.scrollHeight;
    stood = scroll.scrollTop;
  }
  scroll.addEventListener("scroll", look, { passive: true });
  // Steps open below the line that was pressed, and there they are read.
  scroll.addEventListener("click", event => { if ((event.target as Element).closest("summary")) follows = false; });
  scroll.addEventListener("toggle", look, true);
  new ResizeObserver(follow).observe(scroll);
  newest.onclick = () => {
    follows = true;
    if (prefersMotion() && scroll.scrollTo) scroll.scrollTo({ top: scroll.scrollHeight, behavior: "smooth" }); else follow();
    newest.hidden = true;
    field.focus();
  };

  // --- What the app says -------------------------------------------------------

  /** The chat that was touched last stands first, as in the app. False: a later row is there already, and it stays. */
  function place(next: ChatRow): boolean {
    const at = rows.findIndex(one => one.id === next.id), known: ChatRow | undefined = rows[at];
    if (known && known.change > next.change) return false;
    if (known?.updatedAt === next.updatedAt) rows[at] = next; else rows = [next, ...rows.filter(one => one !== known)];
    return true;
  }

  function take({ items, ...next }: Chat): void {
    const latest = place(next);
    // An answer that comes late takes no words off the page.
    if (latest || !loaded.has(next.id)) loaded.set(next.id, { ...next, items });
    // It has gone on since this answer was given.
    if (!latest) void read(next.id);
  }

  function hear({ row: next, items }: ChatNews): void {
    const chat = loaded.get(next.id);
    place(next);
    if (chat) {
      const last = chat.items[chat.items.length - 1]?.seq ?? 0, newer = items.map(one => one.seq).filter(seq => seq > last);
      if (next.id === current) announce(chat, next, items);
      loaded.set(next.id, { ...next, items: merge(chat.items, items) });
      // Something in between never arrived.
      if (newer.length && Math.min(...newer) > last + 1) void read(next.id);
    }
    if (next.id === current) { draw(); seen(); }
    owner.changed();
  }

  /** A screen reader hears once what came of a turn: what Keebye says about it, or else the answer. Later it hears of a new problem. */
  function announce(before: Chat, { state }: ChatRow, items: ChatItem[]): void {
    if (state === "working") return;
    const known = before.items.filter(one => one.kind === "note");
    const note = items.find(item => item.kind === "note" && !known.some(one => one.seq === item.seq && one.text === item.text)) as Note | undefined;
    // Words that take the place of others, as when the person lets the chat wait for its limit, are news as well.
    if (before.state !== "working" && note?.tone !== "problem" && !known.some(one => one.seq === note?.seq)) return;
    const text = flat(note?.text ?? turns(merge(before.items, items), false).pop()?.answer?.text ?? "");
    if (!text) return;
    // Always new text, or the same words would be silent the second time.
    el("term-announce").textContent = (note ? "" : called() + ": ") + (text.length > ALOUD ? text.slice(0, ALOUD) + "…" : text);
  }

  async function read(id: string, seen = id === current && !root.hidden && document.hasFocus()): Promise<void> {
    const who = account;
    try {
      const chat = await chatCalls.chat(id, seen);
      if (who !== account) return;
      take(chat);
      if (id === current) draw();
      owner.changed();
    } catch (error) {
      if (who !== account || id !== current) return;
      owner.notice(uiError(error));
      begin();
    }
  }

  async function readRows(): Promise<void> {
    const who = account, all = setup?.blocked?.why === "signedOut" ? [] : await chatCalls.chats().catch(() => null);
    await released();
    if (!all || who !== account) return;
    rows = all.map(one => { const known = rows.find(({ id }) => id === one.id); return known && known.change > one.change ? known : one; });
    if (current && !row()) begin();
    draw();
    owner.changed();
  }

  /** Who Kee is now, and its chats. The app looks at every folder to list them, so that is asked only by `load`. */
  async function renew(listing: Project[] | Promise<Project[]> = folders): Promise<void> {
    const who = account, [answer, listed] = await Promise.all([
      chatCalls.setup().catch((error): AgentSetup => setup ?? { name: "Kee", note: "", works: null, found: [], blocked: { why: "other", text: uiError(error) }, unkept: null }),
      listing,
    ]);
    if (who !== account) return;
    [setup, folders] = [answer, listed];
    await readRows();
    draw();
  }
  const load = () => renew(chatCalls.folders().catch(() => folders));

  /** The person has the chat in front of them, with whatever is new in it. */
  function seen(): void {
    clearTimeout(seeing);
    const chat = row();
    if (!chat || chat.seen || root.hidden || !document.hasFocus()) return;
    seeing = setTimeout(() => { if (row()?.id === chat.id && !row()!.seen) void read(chat.id); }, SEEN);
  }

  // --- Moving between chats ------------------------------------------------------

  function move(id: string | null): void {
    drafts.set(current, field.read().text);
    current = id;
    follows = true;
    clearTimeout(seeing);
    start.close();
    draw();
    field.set(drafts.get(id) ?? "");
    owner.changed();
  }
  const begin = () => move(null);

  function openChat(id: string): boolean {
    if (!rows.some(one => one.id === id)) return false;
    if (id !== current) move(id);
    // The page may still be on its way to the front.
    void read(id, document.hasFocus());
    return true;
  }

  // --- What the person does -----------------------------------------------------

  async function send(): Promise<void> {
    const { text, project, access } = field.read(), chat = row(), who = account;
    if (!text || sending || setup?.blocked) return;
    if (!chat && asksForReport(text)) { field.set(""); return start.report(); }
    if (chat?.state === "working") return field.problem(`${called()} is still at the last one. Stop it, or wait a moment.`);
    sending = true;
    field.wait(true);
    try {
      const from = form.getBoundingClientRect().top;
      const answer = await chatCalls.send({ id: chat?.id ?? null, text, project: chat ? chat.project?.id ?? null : project, access, keepGoing: chat?.keepGoing ?? false });
      if (who !== account) return;
      take(answer);
      const left = rest(drafts.get(chat?.id ?? null) ?? "", text);
      drafts.delete(chat?.id ?? null);
      // Whoever has gone to another chat meanwhile stays there.
      if ((chat?.id ?? null) === current) {
        current = answer.id;
        follows = true;
        // First the place, then the height of the text in it.
        draw();
        field.set(rest(field.read().typed, text));
        if (!chat) land(from);
      } else drafts.set(answer.id, left);
      owner.changed();
    } catch (error) {
      if (who === account) (chat?.id ?? null) === current ? field.problem(uiError(error)) : owner.notice(uiError(error));
    } finally {
      sending = false;
      field.wait(false);
    }
  }

  /** The field goes from the middle of the first page to its place under the chat. */
  function land(from: number): void {
    const by = from - form.getBoundingClientRect().top;
    if (prefersMotion() && Math.abs(by) > 1) form.animate([{ transform: `translateY(${by}px)` }, { transform: "none" }], TRAVEL);
  }

  /** Do something with the open chat and show how it stands then. */
  async function change(run: (chat: ChatRow) => Promise<ChatRow>): Promise<void> {
    const chat = row(), who = account, held = document.activeElement, note = held?.closest<HTMLElement>(".note");
    if (!chat) return;
    try {
      const next = await run(chat);
      if (who !== account) return;
      place(next);
      draw();
      // The button that was pressed may be gone. Another one in its place takes the keyboard.
      if (held && !held.isConnected && document.activeElement === document.body) (note?.isConnected && note.querySelector("button") || { focus }).focus();
      owner.changed();
    } catch (error) { if (who === account) owner.notice(uiError(error)); }
  }

  /** Changes how the person wants Kee. Where nothing can be saved it counts all the same, and the answer is the reason. */
  async function own(run: () => Promise<AgentSetup>): Promise<string> {
    try { setup = await run(); return ""; } catch (error) {
      await load();
      if (!setup?.unkept || String(error) !== setup.unkept) throw error;
      return setup.unkept;
    }
  }

  async function act(action: Action): Promise<void> {
    const chat = row();
    if (!chat) return;
    switch (action) {
      case "signIn": { const problem = await owner.signIn(chat.works); if (problem) owner.notice(problem); return; }
      case "update": return owner.openLink(UPDATE[chat.works]);
      case "pro": return calls.plans().catch(error => owner.notice(`Could not open Pro: ${uiError(error)}`));
      case "retry": return change(({ id }) => chatCalls.retry(id, null));
      case "otherAgent": return change(({ id, works }) => chatCalls.retry(id, other(works)));
      case "keepGoing": return change(({ id, access, keepGoing }) => chatCalls.options(id, access, !keepGoing));
    }
  }

  const field = wireField({
    folders: () => folders,
    send: () => void send(),
    stop: () => void change(({ id }) => chatCalls.stop(id)),
    allow: access => void change(({ id, keepGoing }) => chatCalls.options(id, access, keepGoing)),
    unblock: () => setup?.blocked?.why === "pro" ? void act("pro") : owner.back(),
    about: () => head.about(),
    picked: draw,
    typing: () => { draw(); owner.typing(); },
    notice: owner.notice,
  });
  const start = wireStart({
    ...owner,
    folder: () => folders.find(one => one.id === field.read().project),
    fill(text) { field.set(text); field.focus(); },
    report: () => report(owner.runs()),
    focus,
    chosen(answer) { setup = answer; draw(); field.focus(); },
  });
  const head = wireHead({
    rename: title => change(({ id }) => chatCalls.rename(id, title)),
    keepGoing: on => void change(({ id, access }) => chatCalls.options(id, access, on)),
    remove() {
      const chat = row(), who = account;
      if (chat) void chatCalls.remove(chat.id).then(() => {
        if (who !== account) return;
        rows = rows.filter(one => one.id !== chat.id);
        loaded.delete(chat.id);
        if (current === chat.id) { begin(); field.focus(); }
        drafts.delete(chat.id);
        owner.changed();
      }, error => owner.notice(uiError(error)));
    },
    async save(name, note, works) {
      try {
        let unkept = await own(() => chatCalls.save(name.trim(), note.trim()));
        if (works && works !== setup!.works) unkept = await own(() => chatCalls.choose(works)) || unkept;
        draw();
        owner.changed();
        if (unkept) owner.notice(`${unkept} Your change counts until Keebye closes.`);
        return "";
      } catch (error) { return uiError(error); }
    },
  });
  const thread = wireThread(el("chat-thread"), { act, open: owner.openLink, copy: (text, button) => void copyText(text).then(ok => copied(button, ok)) });

  function focus(): void { if (form.hidden) start.focus(); else field.focus(); }

  /** A button with a word says it with the word, one with a picture by its picture. */
  function copied(button: HTMLButtonElement, ok: boolean): void {
    if (!button.classList.contains("icon-button")) return confirmCopied(button, ok);
    button.dataset.copied = String(ok);
    setTimeout(() => { delete button.dataset.copied; }, 1800);
  }

  return {
    listen: () => Promise.all([
      listen<ChatNews>("agent-chat", ({ payload }) => afterPress(() => hear(payload))),
      listen("agent-chats-changed", () => void renew()),
    ]),
    load,
    leave() {
      account++;
      setup = null;
      folders = [];
      rows = [];
      current = null;
      loaded.clear();
      drafts.clear();
      field.set("");
      void load();
    },
    ready: () => setup !== null,
    draw,
    runs: () => rows.map(chatRun),
    chat: () => row()?.id ?? null,
    name: called,
    open: openChat,
    start: () => { if (current) begin(); },
    focus,
    listens: () => !root.hidden && field.hasKeyboard(),
    seen,
    tick(now) { if (row()?.state === "working") thread.tick(now); start.refresh(); },
  };
}
