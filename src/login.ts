// The hosted page owns credentials. Native code issues the five-minute state,
// verifies the browser callback, and closes this window after a successful login.
import { wireHover } from "./hover";
import { wireThemeChange } from "./motion";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

const byId = (id: string) => document.getElementById(id)!;
const choices = byId("choices");
const waiting = byId("waiting");
const retry = byId("retry") as HTMLButtonElement;
const buttons = {
  google: byId("google") as HTMLButtonElement,
  otp: byId("email") as HTMLButtonElement,
};
type Method = keyof typeof buttons;
interface Attempt {
  method: Method;
  state: "opening" | "waiting" | "failed";
  canceling: boolean;
  expired: boolean;
  timer?: number;
}

const OPEN_FAILED = "Couldn’t open your browser. Check your default browser and try again.";
let active: Attempt | undefined;
let notice = 0;

function status(message = "", error = false): void {
  ++notice;
  byId("status").dataset.tone = error ? "error" : "neutral";
  byId("status").textContent = message;
}

function showWaiting(on: boolean): void {
  byId("welcome").hidden = byId("intro").hidden = choices.hidden = on;
  byId("sign-in").setAttribute("aria-labelledby", on ? "finish" : "welcome");
  waiting.hidden = !on;
  buttons.google.disabled = buttons.otp.disabled = on;
}

function returnToChoices(message: string, error = true): void {
  const prior = active;
  active = undefined;
  if (prior?.timer !== undefined) window.clearTimeout(prior.timer);
  showWaiting(false);
  status(message, error);
  if (prior) buttons[prior.method].focus();
}

function describe(attempt: Attempt): void {
  const google = attempt.method === "google";
  byId("provider").textContent = google ? "Google" : "email";
  const instructions = attempt.expired ? "Sign-in timed out. Start over to get a new link."
    : attempt.state === "opening" ? "Opening your browser…"
    : google ? "Choose your Google account in the browser. Open Keebye when prompted."
    : "Enter your email in the browser, then the code from your inbox. Open Keebye when prompted.";
  // Avoid re-announcing the browser instructions when only the button changes.
  const live = byId("instructions");
  if (live.textContent !== instructions) live.textContent = instructions;
  byId("deadline").hidden = attempt.expired;
  retry.setAttribute("aria-describedby", attempt.expired ? "instructions" : "instructions deadline");
  retry.disabled = attempt.canceling;
  retry.textContent = attempt.expired ? (attempt.canceling ? "Resetting…" : "Start over")
    : attempt.canceling ? "Canceling…" : "Cancel sign-in";
}

async function cancelLogin(): Promise<void> {
  const attempt = active;
  if (!attempt || attempt.canceling) return;
  attempt.canceling = true;
  status();
  describe(attempt);
  try {
    await invoke("auth_cancel_login");
    if (active !== attempt) return;
    returnToChoices(attempt.expired ? "Sign-in timed out. Try again." : "Sign-in canceled.", attempt.expired);
  } catch (e) {
    if (active !== attempt) return;
    if (attempt.state === "failed") { returnToChoices(OPEN_FAILED); return; }
    attempt.canceling = false;
    describe(attempt);
    status(String(e).toLowerCase().endsWith("offline") ? "Keebye is offline. Try again." : "Couldn’t reset sign-in. Try again.", true);
    retry.focus();
  }
}

async function startLogin(method: Method): Promise<void> {
  if (active) return;
  const attempt: Attempt = { method, state: "opening", expired: false, canceling: false };
  active = attempt;
  status();
  showWaiting(true);
  describe(attempt);
  retry.focus();
  // Count from launch, even if the native browser opener stalls. A newer
  // request must never be canceled by the old timer or an out-of-order reply.
  attempt.timer = window.setTimeout(() => {
    if (active !== attempt) return;
    attempt.expired = true;
    void cancelLogin();
  }, 5 * 60 * 1000);
  try {
    await invoke("auth_open_login", { method });
    if (active !== attempt) return;
    attempt.state = "waiting";
    if (!attempt.canceling) describe(attempt);
  } catch {
    // Opener errors may contain the complete browser URL with a login state.
    if (active !== attempt) return;
    attempt.state = "failed";
    if (!attempt.canceling) returnToChoices(OPEN_FAILED);
  }
}

buttons.google.addEventListener("click", () => void startLogin("google"));
buttons.otp.addEventListener("click", () => void startLogin("otp"));
retry.addEventListener("click", () => void cancelLogin());
byId("sign-in").addEventListener("keydown", event => {
  if (event.key !== "Escape" || event.isComposing || event.repeat || !active) return;
  event.preventDefault();
  void cancelLogin();
});

for (const [id, path] of [["terms", "/terms"], ["privacy", "/privacy"]] as const) {
  byId(id).addEventListener("click", event => {
    event.preventDefault();
    // Go through Rust so the configured frontend URL also applies in dev.
    const request = ++notice;
    void invoke("auth_open_site", { path }).catch(() => {
      if (request === notice) status("Couldn’t open this page in your browser. Try again.", true);
    });
  });
}

// Native callback errors are short user-facing sentences. Keep bridge details
// and unexpected links out of both the sign-in UI and console.
void listen<{ message: string }>("login-error", ({ payload }) => {
  const message = payload?.message;
  returnToChoices(typeof message === "string" && /^[\p{L} .,’!?-]{1,140}$/u.test(message)
    ? message : "Sign-in failed. Try again.");
}).catch(() => {
  if (!active && !notice) status("Couldn’t receive sign-in updates. Reopen this window.", true);
});
wireHover();
wireThemeChange();
