// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { wireTranslatedReply } from "../src/translated-reply";

const bridge = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: bridge.invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: bridge.listen }));

const original = { id: "one", text: "Allow 100 items.", translated: true, start_in_doubt: false };
type Review = typeof original | null;
const el = (name: string) => document.getElementById("translated-reply-" + name) as HTMLButtonElement;
const dialog = () => document.querySelector<HTMLDialogElement>("dialog#translated-reply");
const field = () => document.querySelector<HTMLTextAreaElement>("#translated-reply-text")!;
const report = vi.fn();
const resolutions = () => bridge.invoke.mock.calls.filter(([cmd]) => cmd === "ask_resolve_review").map(([, args]) => args);
let events: Record<string, (event: { payload?: unknown }) => void>;
let review: Review;
let load: () => Review | Promise<Review>;
let resolve: () => boolean | Promise<boolean>;
async function settle() { for (let i = 0; i < 24; ++i) await Promise.resolve(); }
async function boot() { wireTranslatedReply(report); await settle(); }
async function open() { el("open").click(); await settle(); }
function change(text: string) { field().value = text; field().dispatchEvent(new Event("input")); }
async function signal() { events["ask-review-changed"]({}); await settle(); }
function auth(authenticated: boolean, session_revision: number) {
  events["auth-state-changed"]({ payload: { authenticated, session_revision } });
}
function deferred<T>() {
  let done!: (value: T) => void;
  const promise = new Promise<T>(resolve => { done = resolve; });
  return { promise, done };
}

beforeEach(() => {
  vi.clearAllMocks();
  document.body.innerHTML = '<main class="page"><header class="context-bar"><input id="search"></header><article>Home</article></main>';
  review = { ...original };
  load = () => review && { ...review };
  resolve = () => true;
  events = {};
  bridge.listen.mockImplementation(async (name, callback) => { events[name] = callback; return () => {}; });
  bridge.invoke.mockImplementation(async name => {
    if (name === "ask_review") return load();
    if (name === "ask_resolve_review") return resolve();
    throw new Error("Unexpected bridge call");
  });
});
afterEach(() => {
  window.dispatchEvent(new Event("pagehide"));
  vi.restoreAllMocks();
});

it("announces a waiting reply without exposing the transcript or interrupting the focused field", async () => {
  const search = document.getElementById("search")!;
  search.focus();
  await boot();
  expect(bridge.listen.mock.invocationCallOrder[0]).toBeLessThan(bridge.invoke.mock.invocationCallOrder[0]);
  expect(document.activeElement).toBe(search);
  expect(dialog()).toBeNull();
  expect(document.body.innerHTML).not.toContain(original.text);
  expect(document.body.querySelector('[role="status"]')?.textContent).toMatch(/agent.*waiting/i);
  await open();
  expect(field().value).toBe(original.text);
  expect(document.activeElement).toBe(field());
  expect(dialog()?.textContent).toMatch(/until.*send reply/i);
  expect(resolutions()).toEqual([]);
});

it.each([
  { translated: true, start_in_doubt: false, label: "English translation", lang: "en",
    hint: "Check names and numbers before sending.",
    live: "Your agent is waiting. Review your English reply before sending." },
  { translated: false, start_in_doubt: true, label: "Your reply", lang: "",
    hint: "The first words may be missing. Check before sending.",
    live: "Your agent is waiting. Review your reply before sending." },
  // The start had to wait, and nothing seems to be missing.
  { translated: false, start_in_doubt: false, label: "Your reply", lang: "",
    hint: "Check that your reply is complete before sending.",
    live: "Your agent is waiting. Review your reply before sending." },
  { translated: true, start_in_doubt: true, label: "English translation", lang: "en",
    hint: "Check names and numbers, and whether the first words are missing.",
    live: "Your agent is waiting. Review your English reply before sending." },
])("says what to check (translated: $translated, start in doubt: $start_in_doubt)",
  async ({ translated, start_in_doubt, label, lang, hint, live }) => {
    review = { ...original, text: "Approve.", translated, start_in_doubt };
    await boot();
    expect(document.body.querySelector('[role="status"]')?.textContent).toBe(live);
    for (const reopened of [false, true]) {
      await open();
      expect(dialog()!.querySelector("label")!.textContent, String(reopened)).toBe(label);
      // An empty value says that the language is not known. Without it the
      // field would take over the window's English.
      expect(field().getAttribute("lang")).toBe(lang);
      expect(el("status").textContent).toBe(hint);
      expect(dialog()!.textContent!.includes("English")).toBe(translated);
      change(" ");
      expect(el("status").textContent).not.toBe(hint);
      change("Do not approve.");
      expect(el("status").textContent).toBe(hint);
      el("close").click();
    }
    expect(resolutions()).toEqual([]);
  });

it("keeps local edits and the selection through focus and repeated snapshots, and safely reopens after Escape", async () => {
  await boot(); await open();
  change("Allow 1,000 items.");
  field().setSelectionRange(6, 11);
  window.dispatchEvent(new Event("focus")); await settle();
  await signal();
  expect([field().selectionStart, field().selectionEnd]).toEqual([6, 11]);
  dialog()!.dispatchEvent(new Event("cancel", { cancelable: true }));
  expect(dialog()).toBeNull();
  expect(resolutions()).toEqual([]);
  await open();
  expect(field().value).toBe("Allow 1,000 items.");
  el("close").click();
  expect(dialog()).toBeNull();
  expect(resolutions()).toEqual([]);
});

it("sends only an edited English reply from one explicit action, never Enter in text or a held key", async () => {
  const wait = deferred<boolean>();
  resolve = () => wait.promise;
  await boot(); await open();
  const text = "Allow 1,000 items.\nCheck the total.";
  change(text);
  field().dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
  const send = el("send");
  send.focus();
  for (const repeat of [false, true]) {
    expect(send.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", repeat, bubbles: true, cancelable: true }))).toBe(false);
  }
  send.dispatchEvent(new KeyboardEvent("keyup", { key: "Enter", bubbles: true }));
  expect(resolutions()).toEqual([]);
  send.click(); send.click(); el("retry").click(); el("dismiss").click();
  expect(resolutions()).toEqual([{ action: "send", text, id: "one" }]);
  expect(field().readOnly).toBe(true);
  wait.done(true); await settle();
  expect(dialog()).toBeNull();
  expect(report).not.toHaveBeenCalled();
});

it.each(["retry", "dismiss"])("chooses %s without sending the draft", async action => {
  await boot(); await open(); change("Changed, still private");
  el(action).click(); await settle();
  expect(resolutions()).toEqual([{ id: original.id, action, text: null }]);
  expect(dialog()).toBeNull();
});

it("validates the actual UTF-8 bytes, whitespace and NUL before sending", async () => {
  await boot(); await open();
  for (const text of [" \n\t", "test\0text", "é".repeat(8193), "💡".repeat(4097)]) {
    change(text);
    expect(el("send").disabled).toBe(true);
    expect(field().getAttribute("aria-invalid")).toBe("true");
    expect(el("status").textContent).not.toBe("");
    expect(el("retry").disabled).toBe(false);
    el("send").click();
  }
  expect(resolutions()).toEqual([]);
  change("💡".repeat(4096));
  expect(el("send").disabled).toBe(false);
  expect(el("status").dataset.tone).toBe("neutral");
  field().value = " "; // no input event
  el("send").click();
  expect(resolutions()).toEqual([]);
});

it("keeps edits after a busy refusal and removes a stale draft when the question has expired", async () => {
  resolve = () => { throw "Finish dictating and try again."; };
  await boot(); await open();
  change("Edited here");
  el("send").click(); await settle();
  expect(field().value).toBe("Edited here");
  expect(el("status").textContent).toMatch(/finish dictating/i);
  expect(el("send").disabled).toBe(false);
  resolve = () => false;
  el("send").click(); await settle();
  expect(dialog()).toBeNull();
  await signal(); // A retired id must not reappear from a late snapshot.
  expect(el("banner").hidden).toBe(true);
});

it("ignores superseded reads and stale action results without carrying consent to a new draft", async () => {
  const slow = deferred<Review>();
  const pending = deferred<boolean>();
  resolve = () => pending.promise;
  await boot(); await open();
  const old = el("send");
  old.click();
  load = () => slow.promise;
  events["ask-review-changed"]({});
  load = () => ({ ...original, id: "two", text: "Replacement" });
  await signal();
  expect(dialog()).toBeNull();
  await open();
  old.click();
  slow.done(null); pending.done(false); await settle();
  expect(field().value).toBe("Replacement");
  expect(resolutions()).toHaveLength(1);
});

it("rechecks before opening and revokes an open draft immediately on a replacement signal", async () => {
  await boot();
  review = { ...original, id: "two", text: "Next" };
  await open();
  expect(dialog()).toBeNull();
  await open();
  const late = deferred<Review>();
  load = () => late.promise;
  events["ask-review-changed"]({});
  el("send").click();
  expect(resolutions()).toEqual([]);
  late.done(null); await settle();
  expect(dialog()).toBeNull();
});

it("keeps corrections through the first signed-in refresh only for the same waiting reply", async () => {
  await boot(); await open();
  change("Allow 1,000 items.");
  field().setSelectionRange(6, 11);
  const old = field();
  const slow = deferred<Review>();
  load = () => slow.promise;
  auth(true, 13);
  el("send").click();
  expect(resolutions()).toEqual([]);
  slow.done(original); await settle();
  expect(field()).toBe(old);
  expect([field().value, field().selectionStart, field().selectionEnd]).toEqual(["Allow 1,000 items.", 6, 11]);
  auth(true, 13); await settle();
  expect(field()).toBe(old);
  auth(true, 14);
  expect(old.value).toBe("");
  expect(dialog()).toBeNull();
});

it("honors the initial account snapshot before any events and ignores obsolete revisions", async () => {
  const syncAccount = wireTranslatedReply(report);
  await settle();
  syncAccount({ authenticated: true, session_revision: 10 });
  await settle(); await open();
  change("Private edit");
  const old = field();
  auth(false, 9); await settle();
  expect(field()).toBe(old);
  auth(true, 11);
  expect(old.value).toBe("");
  expect(dialog()).toBeNull();
});

it("clears a private edit on a known owner change from an older client without session revisions", async () => {
  const syncAccount = wireTranslatedReply(report);
  await settle();
  syncAccount({ authenticated: true, user: { email: "one@example.test" } });
  await settle(); await open();
  change("Private edit");
  const old = field();
  syncAccount({ authenticated: true, user: { email: "two@example.test" } });
  expect(old.value).toBe("");
  expect(dialog()).toBeNull();
});

it("removes the old editor when initial account synchronization finds a different waiting reply", async () => {
  await boot(); await open();
  change("Private edit");
  const old = field();
  review = { ...original, id: "two", text: "New question" };
  auth(true, 13); await settle();
  expect(old.value).toBe("");
  expect(dialog()).toBeNull();
  await open();
  expect(field().value).toBe("New question");
});

it("removes text on hide, ignores earlier reads and rejects obsolete login events after sign-out", async () => {
  let hidden = false;
  vi.spyOn(document, "hidden", "get").mockImplementation(() => hidden);
  await boot(); await open();
  const prior = field();
  const slow = deferred<Review>();
  load = () => slow.promise;
  events["ask-review-changed"]({});
  hidden = true; document.dispatchEvent(new Event("visibilitychange"));
  expect(prior.value).toBe("");
  expect(dialog()).toBeNull();
  auth(false, 4);
  hidden = false; document.dispatchEvent(new Event("visibilitychange"));
  auth(true, 3);
  slow.done(original); await settle();
  expect(dialog()).toBeNull();
  expect(el("banner").hidden).toBe(true);
  load = () => ({ ...original, id: "new", text: "New session" });
  auth(true, 5); await settle(); await open();
  expect(field().value).toBe("New session");
  auth(false, 6);
  expect(dialog()).toBeNull();
});

it("retries a lost subscription on focus and refreshes missed timeouts", async () => {
  bridge.listen.mockImplementationOnce(async () => { throw "unavailable"; });
  await boot();
  window.dispatchEvent(new Event("focus")); await settle();
  expect(events["ask-review-changed"]).toBeTypeOf("function");
  await open();
  review = null;
  window.dispatchEvent(new Event("focus")); await settle();
  expect(dialog()).toBeNull();
});

it("blocks a pending click during foreground revalidation and ignores a released Enter from before blur", async () => {
  await boot(); await open();
  const slow = deferred<Review>();
  const send = el("send");
  send.focus();
  send.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
  window.dispatchEvent(new Event("blur"));
  load = () => slow.promise;
  window.dispatchEvent(new Event("focus"));
  send.click();
  expect(resolutions()).toEqual([]);
  await settle();
  slow.done(original); await settle();
  send.dispatchEvent(new KeyboardEvent("keyup", { key: "Enter", bubbles: true }));
  expect(resolutions()).toEqual([]);
  send.click();
  expect(resolutions()).toEqual([{ action: "send", text: original.text, id: original.id }]);
});

it.each(["before", "during"])("rejects pointer and Space presses begun %s a focus check", async phase => {
  await boot(); await open();
  const slow = deferred<Review>();
  const send = el("send");
  send.focus();
  const press = () => {
    send.dispatchEvent(new Event("pointerdown", { bubbles: true }));
    const key = new KeyboardEvent("keydown", { key: " ", bubbles: true, cancelable: true });
    send.dispatchEvent(key);
    return key.defaultPrevented;
  };
  const click = () => send.dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 1 }));
  const release = () => send.dispatchEvent(new KeyboardEvent("keyup", { key: " ", bubbles: true }));
  let blocked = phase === "before" && press();
  window.dispatchEvent(new Event("blur"));
  load = () => slow.promise;
  window.dispatchEvent(new Event("focus"));
  if (phase === "during") blocked = press();
  await settle();
  slow.done(original); await settle();
  release(); click();
  expect(resolutions()).toEqual([]);
  expect(blocked).toBe(true);
  // A fresh pointer click after revalidation still works.
  send.dispatchEvent(new Event("pointerdown", { bubbles: true }));
  click();
  expect(resolutions()).toEqual([{ action: "send", text: original.text, id: original.id }]);
});

it("accepts a deliberate Space release and ignores a repeated keydown", async () => {
  await boot(); await open();
  const retry = el("retry");
  retry.focus();
  const key = (type: string, repeat = false) => retry.dispatchEvent(new KeyboardEvent(type, { key: " ", repeat, cancelable: true, bubbles: true }));
  expect(key("keydown")).toBe(false);
  key("keydown", true); key("keyup");
  expect(resolutions()).toEqual([]);
  key("keydown"); key("keyup");
  expect(resolutions()).toEqual([{ id: original.id, action: "retry", text: null }]);
});

it("keeps a focused review click across a newer same-account check of the same reply", async () => {
  await boot();
  auth(true, 13);
  await settle();
  const late = deferred<Review>();
  load = () => late.promise;
  el("open").focus();
  el("open").click();
  load = async () => original;
  auth(true, 13);
  await settle();
  expect(dialog()).not.toBeNull();
  late.done(original);
  await settle();
  expect(document.querySelectorAll("dialog")).toHaveLength(1);
  expect(resolutions()).toEqual([]);
});

it("drops a pending open on window blur even if a fresh profile check sees the same reply", async () => {
  await boot();
  const late = deferred<Review>();
  load = () => late.promise;
  el("open").focus();
  el("open").click();
  window.dispatchEvent(new Event("blur"));
  load = async () => original;
  auth(true, 13);
  late.done(original);
  await settle();
  expect(dialog()).toBeNull();
});

it("doesn’t open an old editor after another field or window took focus", async () => {
  await boot();
  const late = deferred<Review>();
  load = () => late.promise;
  el("open").click();
  document.getElementById("search")!.focus();
  late.done(original); await settle();
  expect(dialog()).toBeNull();
  const later = deferred<Review>();
  load = () => later.promise;
  el("open").click();
  window.dispatchEvent(new Event("blur"));
  later.done(original); await settle();
  expect(dialog()).toBeNull();
});

it("guards the background in older webviews and ignores detached dialog controls", async () => {
  await boot(); await open();
  const search = document.getElementById("search")!;
  const outside = vi.fn();
  search.addEventListener("click", outside);
  search.focus(); search.click();
  expect(document.activeElement).toBe(field());
  expect(outside).not.toHaveBeenCalled();
  const dismiss = el("dismiss");
  el("close").click();
  dismiss.click();
  expect(resolutions()).toEqual([]);
  search.focus(); search.click();
  expect(document.activeElement).toBe(search);
  expect(outside).toHaveBeenCalledOnce();
});

it("opens a long draft at its beginning", async () => {
  review = { ...original, text: "First sentence. ".repeat(60) };
  await boot(); await open();
  expect(field().selectionStart).toBe(0);
});
