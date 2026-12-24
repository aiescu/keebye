// The person's own dictation key in a sentence of the Factory: "hold Right ⌘
// and speak".

import { invoke } from "@tauri-apps/api/core";
import { formatHotkey } from "./custom-hotkey";
import type { Settings } from "./settings-types";
import { make } from "./terminal-dom";

export interface Talk { key: string; tap: boolean }

/** Null while the settings do not answer. */
export const readTalk = (): Promise<Talk | null> =>
  invoke<Settings>("get_settings").then(settings => ({ key: formatHotkey(settings), tap: settings.dictation_mode === "tap" })).catch(() => null);

/** Fill `box` with `before` and how one speaks. The key looks like a key. */
export function sayTalk(box: HTMLElement, before: string, talk: Talk | null): void {
  const name = talk?.key ?? "your dictation key", key = make("span", talk ? "keycap" : "", name);
  const words = [`${before} ${talk?.tap ? "tap" : "hold"} `, key, talk?.tap ? " and speak, then tap again." : " and speak."];
  if (box.textContent !== words.map(part => typeof part === "string" ? part : name).join("")) box.replaceChildren(...words);
}
