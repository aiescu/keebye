// Invite friends: a message in the user's own words with a plain link to
// keebye.com. Keebye sends nothing and counts nothing. The user copies the
// message, or their own mail or messages app opens with it.

import { invoke } from "@tauri-apps/api/core";
import { confirmCopied, copyShortcut, copyText } from "./copy";
import { drawRibbon } from "./ribbon";
import { uiError } from "./ui-error";

const LINK = "https://keebye.com";
export const FIRST_MESSAGE = `I write by voice now. I hold a key, say what I mean, and the text appears where my cursor is. It is called Keebye, the free plan has no monthly limit, and the audio stays on my computer.\n\n${LINK}`;

/** One bar per word, as long as the word. The link is not spoken. */
export function wordBars(text: string, most: number): number[] {
  const words = text.replace(/\S*:\/\/\S*/g, " ").split(/\s+/).filter(Boolean);
  return words.slice(-most).map(word => Math.min(12, Array.from(word).length));
}

const PICTURE = { width: 330, height: 120, weight: 3.4 };
const PITCH = 7.5;

export interface Invite {
  /** Whose message this is. It does not outlive a sign-out. */
  setAccount(owner: string | null): void;
  /** The page was opened. */
  opened(): void;
}

/** `key` names the dictation shortcut as it is set now. */
export function createInvite(key: () => string): Invite {
  const byId = <T extends HTMLElement = HTMLButtonElement>(id: string) => document.getElementById(id) as T;
  const field = byId<HTMLTextAreaElement>("invite-text");
  // Windows has no Messages, and the page there has no button for it.
  const messages = document.querySelector<HTMLButtonElement>("#invite-messages");
  const say = (text: string) => { byId("invite-status").textContent = text; };
  let owner: string | null = null;
  let shown = 0;

  const draw = () => {
    const bars = wordBars(field.value, Math.floor(PICTURE.width / PITCH)), host = byId("invite-wave");
    drawRibbon(host, bars, PICTURE, PITCH);
    // Only a word that was just added grows. The others stay as they are.
    [...host.querySelectorAll<SVGElement>(".ribbon-bar")].slice(shown).forEach((bar, index) => {
      bar.classList.add("is-new");
      bar.style.setProperty("--i", String(index));
    });
    shown = bars.length;
  };
  const changed = () => {
    say("");
    const empty = !field.value.trim();
    for (const button of [byId("invite-copy"), byId("invite-mail"), messages]) if (button) button.disabled = empty;
    byId("invite-reset").hidden = field.value === FIRST_MESSAGE;
    draw();
  };
  const restart = () => { field.value = FIRST_MESSAGE; shown = 0; changed(); };

  const copy = async (button: HTMLButtonElement, text: string) => {
    const ok = await copyText(text);
    if (!ok && text === field.value) {
      field.focus(); field.select();
      say(`The message is selected. Press ${copyShortcut()} to copy it.`);
    } else say(ok ? "" : `Copy this link: ${LINK}`);
    confirmCopied(button, ok);
  };
  const hand = async (channel: "mail" | "messages") => {
    const text = field.value;
    // Messages does not promise to show a text it is handed, so it is on the clipboard too.
    const copied = channel === "messages" && await copyText(text);
    try {
      await invoke("invite_open", { channel, text });
      say(channel === "mail" ? "Your mail app is opening. Nothing is sent until you send it."
        : copied ? "Messages is opening. The message is copied too, so you can paste it if the window is empty."
        : "Messages is opening. Nothing is sent until you send it.");
    } catch (error) { say(uiError(error)); }
  };

  field.addEventListener("input", changed);
  byId("invite-copy").addEventListener("click", () => void copy(byId("invite-copy"), field.value));
  byId("invite-link").addEventListener("click", () => void copy(byId("invite-link"), LINK));
  byId("invite-mail").addEventListener("click", () => void hand("mail"));
  messages?.addEventListener("click", () => void hand("messages"));
  byId("invite-reset").addEventListener("click", () => { restart(); field.focus(); });
  restart();

  return {
    setAccount(next) {
      if (owner && owner !== next) restart();
      owner = next;
    },
    opened() { byId("invite-hint").textContent = `Click into the text, hold ${key()} and say it in your own words.`; },
  };
}
