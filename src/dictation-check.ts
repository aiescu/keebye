import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { formatHotkey, isWindows } from "./custom-hotkey";
import { openPage } from "./dashboard";
import { hotkeyActive, type HotkeyStatus } from "./hotkey-status";
import type { Settings } from "./settings-types";
import { uiError } from "./ui-error";
import { insertionScope } from "./permissions";

// The native command accepts only a choice of method and supplies this
// fixed sample itself. A successful IPC response is not proof of insertion.
const sample = "Hello from Keebye.";
const secureHint = "Secure input is on. Leave the password field or close the security prompt to resume.";
const unavailable: Record<string, string> = {
  signed_out: "Sign in before trying your shortcut.",
  disabled: "Resume dictation from Home first.",
  permissions: "Check microphone and Accessibility permissions.",
  shortcut: "The shortcut listener is off. Check permissions or retry in Settings.",
  insertion: "macOS blocked insertion. Review permissions.",
  busy: "Keebye is busy. Try again in a moment.",
  secure_input: secureHint,
};
// Windows has a microphone permission only. A shortcut needs none.
const unavailableOnWindows: Record<string, string> = {
  ...unavailable,
  permissions: "Allow desktop apps to use your microphone in Windows Settings.",
  shortcut: "The shortcut listener is off. Choose another shortcut or restart Keebye.",
};
const el = (id: string) => document.getElementById(id)!;
const phases: Record<string, string> = {
  recording: "Shortcut detected. Listening…",
  transcribing: "Turning speech into text…",
  injecting: "Inserting your words…",
};

export function wireDictationCheck(settings: () => Settings): void {
  const panel = el("dictation-check") as HTMLDialogElement;
  const field = el("check-field") as HTMLTextAreaElement;
  const result = el("check-result");
  const clear = el("check-clear") as HTMLButtonElement;
  const done = el("check-done") as HTMLButtonElement;
  const paste = el("check-paste") as HTMLButtonElement;
  const type = el("check-type") as HTMLButtonElement;
  const buttons = panel.querySelectorAll("button");
  const windows = isWindows();
  const reasons = windows ? unavailableOnWindows : unavailable;
  el("check-insert").hidden = windows;
  let revision = 0;
  let timer = 0;
  let testing: "paste" | "type" | null = null;
  let recording = false;
  let injecting = false;
  let inserted = false;
  let copied = false;
  let blocked: string | undefined;
  let help = "";
  let historyNote = "";

  function samplesBlocked() {
    // A listener failure should still let the user test paste separately.
    return blocked === "secure_input" || blocked === "insertion";
  }

  function show(message: string, state = "idle") {
    result.textContent = message;
    result.dataset.state = state;
  }
  function controls() {
    // Don't erase a dictated sentence to run a sample.
    const busy = testing !== null || recording;
    for (const button of buttons) button.disabled = busy;
    clear.disabled = busy || !field.value;
    paste.disabled = type.disabled = busy || samplesBlocked() || (!!field.value && field.value !== sample);
    const hint = blocked === "insertion"
      ? "Permissions → Request typing access. Until then, paste copied text with ⌘V."
      : blocked === "secure_input" ? "Dictation and sample tests pause to protect password fields." : help;
    el("check-help").textContent = hint + historyNote;
  }
  function reset() {
    ++revision;
    clearTimeout(timer);
    recording = injecting = inserted = false;
    copied = false;
    testing = null;
    field.value = "";
    controls();
    if (blocked) show(reasons[blocked], "warning");
    else show("Waiting for your shortcut");
  }
  function finish(message: string, state = "warning") {
    ++revision;
    clearTimeout(timer);
    recording = false;
    testing = null;
    show(message, state);
    controls();
  }
  function open() {
    blocked = undefined;
    const s = settings();
    el("check-key").textContent = formatHotkey(s);
    el("check-guide").textContent = s.dictation_mode === "tap"
      ? "Tap once, say a few words, then tap again."
      : "Hold the key while you speak, then release it.";
    help = !windows && s.hotkey === "Fn"
      ? "If Globe opens the emoji picker, try Right ⌘ or change the Globe key action in Mac Keyboard settings."
      : "If the key doesn’t respond, check permissions or choose another shortcut.";
    historyNote = s.history_enabled ? " Voice tests follow your history settings." : "";
    reset();
    const id = revision;
    panel.showModal();
    field.focus();
    void Promise.all([
      invoke<HotkeyStatus>("hotkey_status"),
      invoke<{ available: boolean; reason: string }>("dictation_availability"),
      windows ? undefined : insertionScope(),
    ]).then(([key, status, scope]) => {
      if (!panel.open || id !== revision) return;
      if (!status.available) {
        blocked = status.reason;
        finish(reasons[status.reason] ?? "Choose a working shortcut in Settings.");
      } else if (!hotkeyActive(s, key)) {
        show("The selected shortcut isn’t active. Choose another key.", "warning");
      } else if (scope === "blocked") {
        blocked = "insertion";
        finish(unavailable.insertion);
      } else if (scope === "selected") {
        help = "Keebye can type in selected apps. Check Accessibility for the app you want to use.";
        controls();
      }
    }).catch(() => {
      if (panel.open && revision === id) show("Couldn’t check your shortcut. Reopen this test.", "warning");
    });
  }
  for (const button of document.querySelectorAll<HTMLElement>("[data-test-dictation]")) {
    button.addEventListener("click", () => {
      // WebKit does not focus a clicked button, and the dialog gives focus
      // back to whatever had it: without this, the whole page gets the ring.
      button.focus({ preventScroll: true });
      open();
    });
  }
  clear.addEventListener("click", () => { reset(); field.focus(); });
  done.addEventListener("click", () => panel.close());
  el("check-settings").addEventListener("click", () => { panel.close(); openPage("settings", "hotkey-group"); });
  el("check-access").addEventListener("click", () => { panel.close(); openPage("settings", "permissions-retry"); });
  panel.addEventListener("close", reset);
  panel.addEventListener("cancel", event => {
    if (testing || recording) event.preventDefault();
  });

  async function check(typing: boolean) {
    if (!panel.open || windows || testing || recording || samplesBlocked() || (field.value && field.value !== sample)) return;
    const id = ++revision;
    testing = typing ? "type" : "paste";
    field.value = "";
    field.focus();
    controls();
    show(typing ? "Checking typing…" : "Checking paste…", "active");
    timer = window.setTimeout(() => {
      if (revision !== id) return;
      finish(typing ? "The sample didn’t arrive. Check Accessibility." : "Paste didn’t arrive. Try Test typing or check Accessibility.");
    }, 3500);
    try {
      await invoke("test_insertion", { typing });
    } catch (error) {
      if (revision === id) finish(uiError(error));
    }
  }
  paste.addEventListener("click", () => void check(false));
  type.addEventListener("click", () => void check(true));
  field.addEventListener("input", event => {
    if (!panel.open) return;
    if (testing && field.value === sample) {
      finish(testing === "paste" ? "Paste worked in Keebye." : "Typing worked in Keebye.", "success");
      field.select();
    } else if (recording && injecting && field.value.trim()) {
      inserted = true;
    } else if (copied && event instanceof InputEvent && event.inputType === "insertFromPaste" && field.value) {
      copied = false;
      show(`Manual paste detected. ${windows ? "Dictate again to check" : "Check permissions for"} automatic insertion.`);
    } else if (!testing && !recording && !blocked) {
      ++revision;
      show(field.value ? "Clear the field to try a sample." : "Waiting for your shortcut");
    }
    controls();
  });

  // Observe the normal pipeline. Opening this panel never starts recording
  // or redirects a user's dictation from another application.
  void listen<{ available: boolean; reason: string }>("dictation-availability", ({ payload }) => {
    if (!panel.open) return;
    // This test's own dictation makes Keebye busy. Any other reason replaces
    // the last one, and readiness clears whichever problem is on screen.
    if (payload.reason === "busy" || (payload.available && !blocked)) return;
    blocked = payload.available ? undefined : payload.reason;
    // Availability and insertion events can arrive in either order. Keep
    // observing the current dictation until its actual result arrives.
    if ((recording || copied) && blocked === "insertion") { controls(); return; }
    if (testing && !samplesBlocked()) { controls(); return; }
    copied = false;
    if (!payload.available) finish(reasons[payload.reason] ?? "Check your shortcut in Settings.");
    else finish(field.value ? "Clear the field to try a sample." : "Waiting for your shortcut", "idle");
  }).catch(() => {});
  void listen<{ state: string; destination?: string }>("pill-state", ({ payload }) => {
    if (!panel.open || testing) return;
    const phase = payload.state;
    if (phase === "recording") {
      if (document.activeElement !== field || (payload.destination && payload.destination !== "english")) return;
      ++revision;
      recording = true;
      copied = false;
      injecting = false;
      inserted = false;
      controls();
    }
    if (!recording) return;
    clearTimeout(timer);
    // An edit while speaking is not evidence that the transcript arrived.
    if (phase === "injecting") injecting = true;
    if (phases[phase]) {
      show(phases[phase], "active");
      timer = window.setTimeout(() => finish("The test timed out. Check your shortcut."), phase === "recording" ? 305000 : 30000);
    } else {
      // WebKit can deliver the final input event just after the idle update.
      timer = window.setTimeout(() => inserted
        ? finish("Your shortcut and dictation worked.", "success")
        : finish("Shortcut detected, but no text arrived. Try again or check insertion."), 450);
    }
  }).catch(() => {});
  for (const name of ["session-error", "inject-refused", "inject-fallback"]) {
    void listen<{ message?: string; reason?: string; rest?: boolean } | null>(name, ({ payload }) => {
      if (!panel.open || !recording) return;
      copied = name === "inject-fallback";
      finish(copied ? `${payload?.rest ? "The rest of your words is" : "Your words are"} on the clipboard. Press ${windows ? "Ctrl+V" : "⌘V"} to paste them.`
        : payload?.message || payload?.reason || "Keebye couldn’t insert text. Check the destination app.");
    }).catch(() => {});
  }
  window.addEventListener("blur", () => {
    if (panel.open && (testing || recording)) finish("Focus changed. Return to this field to try again.");
  });
}
