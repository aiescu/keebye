import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { appName } from "./app-name";
import { isWindows } from "./custom-hotkey";

/** The app's own words for a dictation that did not arrive. */
export const TROUBLE = ["session-error", "inject-refused", "inject-fallback"] as const;
export type Trouble = { message?: string; reason?: string; rest?: boolean } | null;

/** One next step for words that did not arrive. `where` names the place to paste them. */
export function troubleText(name: string, payload: Trouble, where: string): string {
  if (name !== "inject-fallback") return payload?.message || payload?.reason || "Your words did not arrive. Try once more.";
  const [words, them] = payload?.rest ? ["The rest of your words is", "it"] : ["Your words are", "them"];
  return `${words} on the clipboard. Press ${isWindows() ? "Ctrl+V" : "⌘V"} ${where.replace("%", them)}.`;
}

/** Watch for a dictation that ends in another app. The app reports each step
 * of it to every window, with History on or off. */
export function watchLanding(wanted: () => boolean, landed: (app: string) => void, failed: (name: string, payload: Trouble) => void = () => {}): void {
  let watching = false, inserting = false, trouble = false, app: Promise<string | null> = Promise.resolve(null);
  void listen<{ state: string; destination?: string }>("pill-state", ({ payload }) => {
    const state = payload?.state;
    if (state === "recording") {
      watching = wanted() && !document.hasFocus() && (!payload.destination || payload.destination === "english");
      inserting = trouble = false;
      if (watching) app = invoke<string | null>("current_frontmost_bundle").catch(() => null);
    } else if (!watching) return;
    else if (state === "injecting") inserting = true;
    else if (state === "idle") {
      watching = false;
      if (inserting && !trouble) void app.then(bundle => landed((bundle && appName(bundle)) || ""));
    }
  }).catch(() => { /* History still knows about it. */ });
  for (const name of TROUBLE) {
    void listen<Trouble>(name, ({ payload }) => {
      if (!watching) return;
      trouble = true;
      failed(name, payload);
    }).catch(() => { /* The pill shows the message too. */ });
  }
}
