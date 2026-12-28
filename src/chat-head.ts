// What stands over an open chat: its name, which one can change in place, and
// the menu. Also the two dialogs that belong to Kee.

import type { AgentSetup, ChatRow, Works } from "./chat-calls";
import { el, hover, popMenu, showDialog, wireDialog, write } from "./terminal-dom";

export interface HeadOwner {
  rename(title: string): Promise<void>;
  keepGoing(on: boolean): void;
  remove(): void;
  /** Answers with a sentence when it could not be saved. */
  save(name: string, note: string, works: Works | null): Promise<string>;
}

export interface Head {
  draw(chat: ChatRow | null, setup: AgentSetup): void;
  /** Name, notes and agent, with the keyboard on the choice of the agent. */
  about(): void;
}

export function wireHead(owner: HeadOwner): Head {
  const title = el("chat-title"), field = el<HTMLInputElement>("chat-rename"), more = el<HTMLButtonElement>("chat-more");
  const about = el<HTMLDialogElement>("kee-dialog"), sure = el<HTMLDialogElement>("chat-delete");
  const name = el<HTMLInputElement>("kee-name"), note = el<HTMLTextAreaElement>("kee-note"), problem = el("kee-about-problem");
  const agents = () => [...about.querySelectorAll<HTMLInputElement>("input[name=kee-agent]")];
  let open: ChatRow | null = null, known: AgentSetup | null = null, closeMenu: (() => void) | null = null;

  function rename(on: boolean): void {
    field.hidden = !on;
    title.hidden = on;
    if (!on) return;
    field.value = open!.title;
    field.focus();
    field.select();
  }

  async function keep(): Promise<void> {
    if (field.hidden) return;
    const next = field.value.trim();
    rename(false);
    if (next && next !== open?.title) await owner.rename(next);
  }

  field.addEventListener("keydown", event => {
    if (event.isComposing || event.keyCode === 229 || event.key !== "Enter" && event.key !== "Escape") return;
    event.preventDefault();
    event.stopPropagation();
    if (event.key === "Enter") void keep(); else rename(false);
    more.focus();
  });
  field.addEventListener("blur", () => void keep());

  function showAbout(choice = false): void {
    if (!known) return;
    const { found, works } = known;
    name.value = known.name;
    note.value = known.note;
    write(problem, "");
    el("kee-works").hidden = found.length < 2;
    for (const one of agents()) one.checked = one.value === (works ?? found[0]);
    showDialog(about);
    (choice ? agents().find(one => one.checked) : null)?.focus();
  }

  more.onclick = () => {
    if (closeMenu) return closeMenu();
    if (!open || !known) return;
    const { keepGoing } = open;
    closeMenu = popMenu(more, "More for this chat", [
      { label: "Rename", hover: "Give this chat another name", run: () => rename(true) },
      { label: "Keep going after a limit", hover: "Goes on by itself when the usage limit of the agent has reset", checked: keepGoing, disabled: !keepGoing && !!known.blocked, run: () => owner.keepGoing(!keepGoing) },
      { label: "Name and notes", hover: `What ${known.name} is called and should always know`, run: () => showAbout() },
      { label: "Delete chat", hover: "Asks before it deletes anything", run() {
        write(el("chat-delete-text"), `“${open!.title}” goes away for good, with everything said in it. Files that were changed stay as they are.`);
        showDialog(sure);
      } },
    ], [open.project?.path ?? "Without a folder"], () => { closeMenu = null; });
  };

  wireDialog(about);
  wireDialog(sure);
  el("kee-about").addEventListener("submit", async event => {
    event.preventDefault();
    const works = agents().find(one => one.checked)?.value as Works | undefined;
    const said = await owner.save(name.value, note.value, el("kee-works").hidden ? null : works ?? null);
    write(problem, said);
    if (!said) about.close();
  });
  el("chat-delete-form").addEventListener("submit", event => { event.preventDefault(); sure.close(); owner.remove(); });

  return {
    draw(chat, setup) {
      if (chat?.id !== open?.id) { closeMenu?.(); rename(false); if (sure.open) sure.close(); }
      open = chat;
      known = setup;
      const words = chat ? chat.title.trim() || "New chat" : "";
      write(title, words);
      hover(title, words);
    },
    about: () => showAbout(true),
  };
}
