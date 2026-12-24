// The account and the settings, for the window of the Factory. The main window
// has its own copy with every control. Here only the tasks use them.

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { mayRunTasks, type Plan } from "./pro";
import type { Settings } from "./settings-types";
import { uiError } from "./ui-error";

interface Auth extends Plan {
  session_revision?: number;
  user?: { email?: string } | null;
}

export interface AccountOwner {
  render(settings: Settings): void;
  /** Who is signed in, and whether tasks may run for them. */
  setAccount(owner: string | null, tasks: boolean): void;
  notice(text: string): void;
}

/** The answer changes the settings the way the main window does: on the newest copy, and only if nobody else changed it meanwhile. */
export function wireAccount(owner: AccountOwner): (mutate: (settings: Settings) => void) => Promise<boolean> {
  let chain: Promise<unknown> = Promise.resolve(), accounts = 0, reads = 0, newest = -1;

  const show = (auth: Auth): void => {
    const revision = auth.session_revision;
    // An answer about a session that is over says nothing.
    if (revision !== undefined && revision < newest) return;
    if (revision !== undefined) newest = revision;
    owner.setAccount(!auth.authenticated ? null : revision === undefined ? auth.user?.email || "active" : String(revision), mayRunTasks(auth));
  };
  const readAccount = async (): Promise<void> => {
    const at = ++accounts;
    const auth = await invoke<Auth>("auth_get_state").catch(() => null);
    if (auth && at === accounts) show(auth);
  };
  const readSettings = async (): Promise<void> => {
    const at = ++reads;
    const settings = await invoke<Settings>("get_settings").catch(() => null);
    if (settings && at === reads) owner.render(settings);
  };
  // Listen first, so no change falls between the first answer and the next.
  void listen<Auth>("auth-state-changed", ({ payload }) => { ++accounts; show(payload); }).catch(() => {}).then(readAccount);
  void listen("settings-changed", () => void readSettings()).catch(() => {}).then(readSettings);
  window.addEventListener("focus", () => { void readAccount(); void readSettings(); });

  return mutate => {
    const saved = chain.then(async () => {
      try {
        const expected = await invoke<Settings>("get_settings"), next = structuredClone(expected);
        // Whoever refuses a change says why.
        try { mutate(next); } catch { owner.render(expected); return false; }
        if (JSON.stringify(next) === JSON.stringify(expected)) { owner.render(expected); return false; }
        await invoke("set_settings", { new: next, expected });
        ++reads;
        owner.render(next);
        return true;
      } catch (error) {
        owner.notice(`Could not save: ${uiError(error)}`);
        await readSettings();
        return false;
      }
    });
    chain = saved;
    return saved;
  };
}
