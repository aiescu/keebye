import { uiError } from "./ui-error";
// Sign-in window controller. The app never sees credentials: each button asks
// the Rust side (`auth_open_login`) to open the hosted login page in the
// system browser with a fresh CSRF state nonce. The browser round-trip ends in
// a keebye:// deep link handled in Rust (auth.rs), which closes this window on
// success or emits `login-error` here on failure.

import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

const choices = document.getElementById("choices") as HTMLElement;
const waiting = document.getElementById("waiting") as HTMLElement;
const statusEl = document.getElementById("status") as HTMLElement;

function showWaiting(on: boolean): void {
  choices.hidden = on;
  waiting.hidden = !on;
}

let opening = false;
let resetting = false;
let waitingTimer: number | undefined;
let generation = 0;
const buttons = ["google", "email"].map(id => document.getElementById(id) as HTMLButtonElement);

async function resetLogin(expired = false): Promise<void> {
  if (opening || resetting) return;
  resetting = true;
  const retry = document.getElementById("retry") as HTMLButtonElement;
  retry.disabled = true;
  try {
    await invoke("auth_cancel_login");
    ++generation;
    if (waitingTimer !== undefined) clearTimeout(waitingTimer);
    showWaiting(false);
    statusEl.textContent = expired ? "Sign-in timed out. Try again." : "";
  } catch (e) { statusEl.textContent = `Could not reset sign-in: ${uiError(e)}. Try Start over again.`; }
  finally { resetting = false; retry.disabled = false; }
}

async function startLogin(method: "google" | "otp"): Promise<void> {
  if (opening || resetting || !waiting.hidden) return;
  opening = true;
  buttons.forEach(button => { button.disabled = true; });
  const request = ++generation;
  statusEl.textContent = "Opening your browser…";
  try {
    await invoke("auth_open_login", { method });
    if (request !== generation) return;
    statusEl.textContent = "";
    showWaiting(true);
    waitingTimer = window.setTimeout(() => void resetLogin(true), 5 * 60 * 1000);
  } catch (e) { if (request === generation) statusEl.textContent = `Could not sign in: ${uiError(e)}. Try again.`; }
  finally { opening = false; buttons.forEach(button => { button.disabled = false; }); }

}

(document.getElementById("google") as HTMLButtonElement).addEventListener(
  "click",
  () => void startLogin("google"),
);
(document.getElementById("email") as HTMLButtonElement).addEventListener(
  "click",
  () => void startLogin("otp"),
);
(document.getElementById("retry") as HTMLButtonElement).addEventListener(
  "click",
  () => void resetLogin(),
);

for (const [id, path] of [
  ["terms", "/terms"],
  ["privacy", "/privacy"],
] as const) {
  (document.getElementById(id) as HTMLAnchorElement).addEventListener(
    "click",
    (event) => {
      event.preventDefault();
      // Via Rust so the frontend-URL dev override applies (auth.rs).
      void invoke("auth_open_site", { path }).catch(e => { statusEl.textContent = `Could not open page: ${uiError(e)}`; });
    },
  );
}

// A rejected/expired callback (or unreachable backend) puts the buttons back
// with the reason; success closes this window from the Rust side.
void listen<{ message: string }>("login-error", (event) => {
  ++generation;
  if (waitingTimer !== undefined) clearTimeout(waitingTimer);
  showWaiting(false);
  statusEl.textContent = uiError(event.payload.message);
}).catch(e => { statusEl.textContent = uiError(e); });
