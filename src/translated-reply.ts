import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import "./translated-reply.css";

type Action = "send" | "retry" | "dismiss";
/** A reply waits because it was translated or because its start had to wait for the microphone.
 * `start_in_doubt` says that its first words may then be missing. */
interface Review { id: string; text: string; translated: boolean; start_in_doubt: boolean }
interface Draft { id: string; edit?: string; busy?: boolean }
interface Account { authenticated: boolean; session_revision?: number; user?: { email: string } | null }

function invalid(text: string): string {
  if (!text.trim()) return "Enter a reply before sending.";
  if (text.includes("\0")) return "Remove the null character before sending.";
  if (text.length > 16_384 || new TextEncoder().encode(text).length > 16_384) return "Shorten your reply to 16,384 UTF-8 bytes or less.";
  return "";
}

function whatToCheck({ translated, start_in_doubt }: Review): string {
  if (!translated) return start_in_doubt ? "The first words may be missing. Check before sending."
    : "Check that your reply is complete before sending.";
  return start_in_doubt ? "Check names and numbers, and whether the first words are missing."
    : "Check names and numbers before sending.";
}

/** A notification never carries the question, opens a modal, or grants consent.
 * Only a deliberate action in this editor can resolve this exact native ID. */
export function wireTranslatedReply(reportError: (message: string) => void): (account: Account) => void {
  const page = document.querySelector<HTMLElement>("main.page")!;
  const banner = document.createElement("aside");
  banner.id = "translated-reply-banner";
  banner.hidden = true;
  banner.innerHTML = `
    <span class="glyph g-graphic-eq" aria-hidden="true"></span>
    <strong>Your agent is waiting</strong>
    <button type="button" id="translated-reply-open" aria-haspopup="dialog">Review reply <span aria-hidden="true">→</span></button>`;
  page.querySelector(".context-bar")!.after(banner);
  const open = banner.querySelector("button")!;
  const live = document.createElement("span");
  live.className = "visually-hidden";
  live.setAttribute("role", "status");
  document.body.append(live);

  let draft: Draft | undefined;
  let editor: { dispose: () => void } | undefined;
  let retired: string | undefined;
  let generation = 0;
  let pendingOpen: { target: Draft; focus: Element | null } | undefined;
  let checking = false;
  let signedOut = false;
  let revision: number | undefined;
  let owner: string | undefined;
  const visible = () => banner.isConnected && !document.hidden && !signedOut;

  function clear(): void {
    ++generation;
    checking = false;
    pendingOpen = undefined;
    if (draft) draft.edit = undefined;
    draft = undefined;
    editor?.dispose();
    page.classList.remove("has-translated-reply");
    banner.hidden = true;
    live.textContent = "";
  }

  async function refresh(): Promise<void> {
    if (!visible()) { clear(); return; }
    const check = ++generation;
    checking = true;
    let reply: Review | null;
    try { reply = await invoke<Review | null>("ask_review"); }
    catch {
      if (check !== generation) return;
      const hadReply = Boolean(draft);
      clear();
      if (hadReply && visible()) reportError("Couldn’t check your reply. Reopen Keebye to try again.");
      return;
    }
    if (check !== generation) return;
    checking = false;
    if (!visible() || !reply?.id || reply.id === retired || typeof reply.text !== "string") { clear(); return; }
    if (reply.id !== draft?.id) {
      // A replacement must never inherit the old editor, its text or a pending click.
      clear();
      draft = { id: reply.id };
      open.disabled = banner.hidden = false;
      page.classList.add("has-translated-reply");
      live.textContent = `Your agent is waiting. Review your ${reply.translated ? "English " : ""}reply before sending.`;
    }
    // A profile event can supersede the click's own request. Only the newest
    // valid snapshot may consume this intent, and only for the same draft.
    const request = pendingOpen;
    pendingOpen = undefined;
    if (request?.target === draft && request.focus === document.activeElement && !draft.busy && !editor) {
      show(draft, reply);
    }
  }

  function show(target: Draft, reply: Review): void {
    const dialog = document.createElement("dialog");
    dialog.id = "translated-reply";
    dialog.setAttribute("aria-labelledby", "translated-reply-title");
    dialog.setAttribute("aria-describedby", "translated-reply-description");
    dialog.innerHTML = `
      <div class="reply-heading">
        <h2 id="translated-reply-title">Review your reply</h2>
        <button id="translated-reply-close" type="button" aria-label="Close review without sending" data-hover="Closes the review. The question stays open.">×</button>
      </div>
      <p id="translated-reply-description">Your agent is waiting. Nothing is sent until you choose <strong>Send reply</strong>.</p>
      <label for="translated-reply-text">${reply.translated ? "English translation" : "Your reply"}</label>
      <textarea id="translated-reply-text" lang="${reply.translated ? "en" : ""}" dir="auto" autocomplete="off" autocorrect="off" autocapitalize="off" spellcheck="false" aria-describedby="translated-reply-status" autofocus></textarea>
      <p id="translated-reply-status" role="status" aria-atomic="true"></p>
      <p class="reply-note"><strong>Record again</strong> clears this draft and keeps the question open.</p>
      <div class="reply-actions">
        <button id="translated-reply-dismiss" type="button" data-hover="Ends the question. Your agent learns that you dismissed it.">Dismiss question</button>
        <button id="translated-reply-retry" type="button">Record again</button>
        <button id="translated-reply-send" type="button" class="primary">Send reply</button>
      </div>`;
    const field = dialog.querySelector("textarea")!;
    const status = dialog.querySelector<HTMLElement>("#translated-reply-status")!;
    const button = (name: string) => dialog.querySelector<HTMLButtonElement>("#translated-reply-" + name)!;
    const native = typeof dialog.showModal === "function";
    field.value = target.edit ?? reply.text;
    field.setSelectionRange(0, 0);

    // Older webviews with no modal dialog support may also lack inert.
    const keepInside = (event: Event) => {
      if (event.target instanceof Node && dialog.contains(event.target)) return;
      event.preventDefault();
      event.stopImmediatePropagation();
      if (event.type === "focusin") field.focus();
    };
    const dispose = () => {
      editor = undefined;
      field.value = "";
      if (native && dialog.open) dialog.close();
      if (!native) {
        document.removeEventListener("focusin", keepInside, true);
        document.removeEventListener("click", keepInside, true);
        page.inert = false;
      }
      dialog.remove();
    };
    const close = () => {
      if (!dialog.isConnected) return;
      target.edit = field.value;
      dispose();
      if (!open.disabled) open.focus({ preventScroll: true });
    };
    function validate(message = ""): void {
      const problem = invalid(field.value);
      field.setAttribute("aria-invalid", String(Boolean(problem)));
      button("send").disabled = !!target.busy || !!problem;
      status.dataset.tone = message || problem ? "error" : "neutral";
      const next = message || problem || whatToCheck(reply);
      if (status.textContent !== next) status.textContent = next;
    }
    async function resolve(action: Action): Promise<void> {
      if (draft !== target || !visible() || checking || target.busy || !dialog.isConnected || (native && !dialog.open)) return;
      if (action === "send" && invalid(field.value)) { validate(); return; }
      target.busy = open.disabled = field.readOnly = true;
      button("send").disabled = button("retry").disabled = button("dismiss").disabled = true;
      try {
        const accepted = await invoke<boolean>("ask_resolve_review", {
          id: target.id, action, text: action === "send" ? field.value : null,
        });
        if (draft !== target) return;
        retired = target.id;
        clear();
        if (!accepted) reportError("This reply is no longer waiting. Check for a newer question.");
        void refresh();
      } catch (error) {
        if (draft !== target) return;
        target.busy = open.disabled = field.readOnly = false;
        button("retry").disabled = button("dismiss").disabled = false;
        const message = typeof error === "string" ? error : "Couldn’t update your reply. Try again.";
        if (dialog.isConnected) validate(message);
        else reportError(message);
        void refresh();
      }
    }

    // Start and finish an approval on the same validated draft. A focus
    // check in the middle must invalidate even an otherwise valid press.
    let keyPress: { button: HTMLButtonElement; key: string; generation: number } | undefined;
    dialog.addEventListener("keydown", event => {
      if (event.key === "Escape") { event.preventDefault(); close(); return; }
      if ((event.key === "Enter" || event.key === " ") && event.target instanceof HTMLButtonElement) {
        event.preventDefault();
        keyPress = event.repeat || event.isComposing || checking ? undefined : { button: event.target, key: event.key, generation };
      }
      if (!native && event.key === "Tab") {
        const last = button("send").disabled ? button("retry").disabled ? field : button("retry") : button("send");
        if (event.shiftKey && event.target === button("close")) { event.preventDefault(); last.focus(); }
        else if (!event.shiftKey && event.target === last) { event.preventDefault(); button("close").focus(); }
      }
    });
    dialog.addEventListener("focusout", () => { keyPress = undefined; });
    dialog.addEventListener("keyup", event => {
      if (event.key !== keyPress?.key) return;
      const pressed = keyPress;
      keyPress = undefined;
      if (pressed.generation === generation && pressed.button === event.target && pressed.button === document.activeElement) pressed.button.click();
    });
    dialog.addEventListener("cancel", event => { event.preventDefault(); close(); });
    button("close").addEventListener("click", close);
    field.addEventListener("input", () => validate());
    for (const action of ["retry", "dismiss", "send"] as const) {
      const control = button(action);
      let pointerGeneration: number | undefined;
      control.addEventListener("pointerdown", () => { pointerGeneration = checking ? undefined : generation; });
      control.addEventListener("pointercancel", () => { pointerGeneration = undefined; });
      control.addEventListener("click", event => {
        const started = pointerGeneration;
        pointerGeneration = undefined;
        // Keyboard and assistive activation can click without a pointer.
        if (event.detail > 0 && started !== generation) return;
        void resolve(action);
      });
    }
    editor = { dispose };
    validate();
    document.body.append(dialog);
    if (native) dialog.showModal();
    else {
      page.inert = true;
      document.addEventListener("focusin", keepInside, true);
      document.addEventListener("click", keepInside, true);
      dialog.setAttribute("open", "");
      dialog.setAttribute("role", "dialog");
      dialog.setAttribute("aria-modal", "true");
      dialog.className = "reply-fallback";
    }
    field.focus();
  }

  open.addEventListener("click", () => {
    if (!draft || draft.busy || editor) return;
    pendingOpen = { target: draft, focus: document.activeElement };
    void refresh();
  });
  const watching = new Set<string>();
  async function watch<T>(name: string, handler: (data: T) => void): Promise<void> {
    if (watching.has(name)) return;
    watching.add(name);
    try { await listen<T>(name, ({ payload }) => handler(payload)); }
    catch { watching.delete(name); } // Retry registration when the dashboard returns.
  }
  function syncAccount(auth: Account): void {
    const next = auth?.session_revision;
    if (next !== undefined && revision !== undefined && next < revision) return;
    signedOut = !auth?.authenticated;
    const email = auth?.user?.email;
    // The first profile can arrive while a user is correcting a reply.
    // Preserve those edits only while rechecking the same native reply ID.
    if (signedOut || (revision !== undefined && next !== undefined && next !== revision)
      || (owner && email && email !== owner)) clear();
    if (next !== undefined) revision = next;
    owner = signedOut ? undefined : email ?? owner;
    if (!signedOut) void refresh();
  }
  async function resume(): Promise<void> {
    if (!visible()) { clear(); return; }
    // A window can regain focus from the same click that activates Send.
    // Revoke pending gestures immediately, before the first async step.
    const check = ++generation;
    checking = true;
    await Promise.all([
      watch("ask-review-changed", () => void refresh()),
      watch<Account>("auth-state-changed", syncAccount),
    ]);
    if (check === generation && visible()) await refresh();
  }
  window.addEventListener("blur", () => { ++generation; checking = true; pendingOpen = undefined; });
  window.addEventListener("focus", resume);
  document.addEventListener("visibilitychange", resume);
  window.addEventListener("pagehide", clear);
  void resume();
  return syncAccount;
}
