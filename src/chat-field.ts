// The one field for everything one says to Kee, and the line under it: which
// folder it works in, what it may do there, and which agent does the work.

import { deliberateReturn } from "./activation";
import { chatCalls, type Blocked, type ChatRow, type Works } from "./chat-calls";
import type { Project } from "./terminal-calls";
import { describe, el, hover, write } from "./terminal-dom";
import { projectOptions } from "./terminal-new";
import { AGENTS } from "./terminal-state";
import { uiError } from "./ui-error";

export interface FieldOwner {
  folders(): Project[];
  send(): void;
  stop(): void;
  /** The access of the open chat was changed. */
  allow(access: ChatRow["access"]): void;
  /** Lead to where one can write again: the plans, or the main window. */
  unblock(): void;
  /** Name, notes and agent. */
  about(): void;
  /** Another folder was chosen for the next chat. */
  picked(): void;
  /** The keyboard came to the field or left it. */
  typing(on: boolean): void;
  notice(text: string): void;
}

export interface Field {
  /** `chat` null: the next message begins one. `blocked`: the open chat can only be read. */
  draw(chat: ChatRow | null, name: string, works: Works | null, blocked: Blocked | null): void;
  /** What stands there now, and as it was `typed`, with the spaces around it. `project` is the id of a listed folder. */
  read(): { text: string; typed: string; project: string | null; access: ChatRow["access"] };
  set(text: string): void;
  /** Until the app has answered, nothing can be sent twice. */
  wait(on: boolean): void;
  /** A sentence under the field, "" for none. */
  problem(text: string): void;
  focus(): void;
  hasKeyboard(): boolean;
}

/** The folder of the last chat. What Kee may do there is asked anew each time. */
const FOLDER = "keebye.kee.folder";
const recall = (): string => { try { return localStorage.getItem(FOLDER) ?? ""; } catch { return ""; } };
const remember = (path: string): void => { try { localStorage.setItem(FOLDER, path); } catch { /* The next one starts without. */ } };

export function wireField(owner: FieldOwner): Field {
  const input = el<HTMLTextAreaElement>("kee-input"), send = el<HTMLButtonElement>("kee-send"), stop = el<HTMLButtonElement>("kee-stop");
  const folder = el<HTMLSelectElement>("kee-folder"), access = el<HTMLSelectElement>("kee-access"), browse = el<HTMLButtonElement>("kee-browse");
  const held = el("kee-held"), unblock = el<HTMLButtonElement>("kee-held-go");
  let listed = "", waits = false, open: ChatRow | null = null, called = "Kee", agent: Works | null = null;

  const chosen = (): Project | undefined => owner.folders().find(one => one.id === folder.value);

  /**
   * As high as its text, up to the most that the style sheet allows. The card
   * keeps its height meanwhile. Safari would move the chat above it otherwise,
   * and that looks as if somebody had gone back to read.
   */
  function grow(): void {
    const card = input.parentElement!;
    card.style.minHeight = card.offsetHeight + "px";
    input.style.height = "auto";
    input.style.height = input.scrollHeight ? input.scrollHeight + "px" : "";
    card.style.minHeight = "";
  }

  function edited(): void {
    grow();
    send.disabled = waits || !input.value.trim();
    write(el("kee-problem"), "");
  }

  function drawFolders(): void {
    const projects = owner.folders(), now = JSON.stringify(projects);
    if (now === listed) return;
    const first = folder.options.length < 2, before = folder.value;
    listed = now;
    folder.replaceChildren(new Option("No folder", ""), ...projectOptions(projects));
    folder.value = (first ? projects.find(one => one.detail === recall())?.id : projects.find(one => one.id === before)?.id) ?? "";
  }

  /** Says only what the app makes sure of: no agent changes more than it may, but Codex can read files anywhere. */
  function drawLine(): void {
    const where = chosen(), place = open?.project, everywhere = agent === "codex";
    const inside = (path: string) => everywhere ? `${path}. Codex can also read files outside it.` : path;
    const without = (text: string) => everywhere ? `${called} gets no folder. Codex can still read other files on this computer.` : `${called} sees no files${text}`;
    write(el("kee-place"), place?.name ?? "No folder");
    hover(el("kee-place"), place ? inside(place.path) : without(" in this chat"));
    el("kee-place").hidden = !open;
    el("kee-folder-pick").hidden = !!open || !owner.folders().length;
    browse.hidden = !!open;
    write(browse, owner.folders().length ? "Browse…" : "Choose a folder…");
    write(el("kee-folder-name"), where?.name ?? "No folder");
    hover(folder, where ? inside(where.detail) : without(". Choose a folder to let it look at your work."));
    // Without a folder there is nothing that it could change.
    el("kee-access-pick").hidden = !held.hidden || (open ? !place : !where);
    write(el("kee-access-name"), access.selectedOptions[0].textContent);
    access.setAttribute("aria-label", `What ${called} may do in ${(place ?? where)?.name ?? "the folder"}`);
    const edits = access.value === "edit";
    hover(access, everywhere ? `It ${edits ? "can change files there" : "changes nothing"}. Codex can also read files outside this folder.`
      : edits ? "It changes files there. It never sends or publishes anything." : "It reads what is there and changes nothing");
    const forever = el("kee-forever"), there = place ?? where;
    write(forever, `What ${called} changes in this folder cannot be taken back, so keep a copy.`);
    forever.hidden = el("kee-access-pick").hidden || !edits || there!.git;
  }

  function pick(project: Project | undefined): void {
    folder.value = project?.id ?? "";
    remember(project?.detail ?? "");
    access.value = "read";
    owner.picked();
  }

  input.addEventListener("input", edited);
  input.addEventListener("keydown", event => {
    if (event.key !== "Enter" || event.shiftKey || event.altKey || event.isComposing || event.keyCode === 229) return;
    event.preventDefault();
    if (deliberateReturn(event)) owner.send();
  });
  input.addEventListener("focus", () => owner.typing(true));
  input.addEventListener("blur", () => owner.typing(false));
  window.addEventListener("resize", grow);
  el("kee-form").addEventListener("submit", event => { event.preventDefault(); owner.send(); });
  stop.onclick = () => owner.stop();
  // A click into the empty part of the card means the text, as in every field.
  el("kee-form").querySelector(".kee-field")!.addEventListener("mousedown", event => {
    if ((event.target as Element).closest("textarea, button, select, .kee-place")) return;
    event.preventDefault();
    input.focus();
  });
  folder.onchange = () => pick(chosen());
  access.onchange = () => { drawLine(); if (open) owner.allow(access.value as ChatRow["access"]); };
  browse.onclick = async () => {
    const picked = await chatCalls.chooseFolder().catch(error => { owner.notice(uiError(error)); return null; });
    if (!picked) return;
    const projects = owner.folders();
    if (!projects.some(one => one.id === picked.id)) projects.unshift(picked);
    drawFolders();
    pick(picked);
    input.focus();
  };
  el("kee-with").onclick = () => owner.about();
  unblock.onclick = () => owner.unblock();
  const focus = () => (held.hidden ? input : unblock).focus();

  return {
    draw(chat, name, works, blocked) {
      // Asked before anything is hidden: a field that is hidden has already lost the keyboard.
      const at = document.activeElement;
      // The next chat may only look, whatever the last one could do.
      if (open?.id !== chat?.id) access.value = "read";
      open = chat;
      called = name;
      agent = chat?.works ?? works;
      held.hidden = unblock.hidden = !blocked;
      input.hidden = el("kee-with").hidden = !!blocked;
      write(held, blocked && `${blocked.text} You can still read this chat.`);
      write(unblock, blocked?.why === "pro" ? "See plans" : "Open Keebye");
      hover(unblock, blocked?.why === "pro" ? "Opens the plans in your browser" : "Go back to the main window");
      drawFolders();
      if (chat) access.value = chat.access;
      drawLine();
      write(el("kee-with"), agent ? "with " + AGENTS[agent] : "");
      if (agent) describe(el("kee-with"), `${name} works with ${AGENTS[agent]}. Name and notes`, `Give ${name} a name and notes, or let another agent do the work`);
      input.placeholder = chat ? `Message to ${name}` : "Ask a question or describe the work";
      input.setAttribute("aria-label", `Message to ${name}`);
      const busy = chat?.state === "working";
      send.hidden = busy || !!blocked;
      stop.hidden = !busy;
      if ([input, send, stop].some(one => one === at && one.hidden)) focus();
      send.disabled = waits || !input.value.trim();
    },
    read: () => ({ text: input.value.trim(), typed: input.value, project: folder.value || null, access: access.value as ChatRow["access"] }),
    set(text) { input.value = text; edited(); },
    wait(on) { waits = on; send.disabled = on || !input.value.trim(); },
    problem(text) { write(el("kee-problem"), text); },
    focus,
    hasKeyboard: () => document.activeElement === input,
  };
}
