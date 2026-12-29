// @vitest-environment jsdom
// One chat on the page: who said what, what was done for it, and what is left to press.
import { beforeEach, expect, test, vi } from "vitest";
import { wireThread, type Thread } from "../src/chat-thread";
import type { Chat, ChatItem, ChatRow } from "../src/chat-calls";

const START = Date.UTC(2026, 11, 24, 9, 0, 0), at = (seconds: number) => new Date(START + seconds * 1000).toISOString();
const you = (seq: number, text = "Why is the page slow?"): ChatItem => ({ seq, kind: "you", text, at: at(0) });
const says = (seq: number, text: string, done = true, seconds = 40): ChatItem => ({ seq, kind: "agent", text, at: at(seconds), done });
const step = (seq: number, text: string, state: "running" | "done" | "failed" = "done", detail: string | null = null): ChatItem => ({ seq, kind: "step", icon: "read", text, detail, state });
const note = (seq: number, text: string, action: Extract<ChatItem, { kind: "note" }>["action"]): ChatItem => ({ seq, kind: "note", tone: "problem", text, action });
const chat = (items: ChatItem[], row: Partial<ChatRow> = {}): Chat =>
  ({ id: "c-1", title: "The slow page", project: null, works: "claude", access: "read", state: "resting", line: "", updatedAt: at(0), keepGoing: false, retryAt: null, seen: true, change: 0, items, ...row });

let box: HTMLElement, thread: Thread;
const act = vi.fn(async () => {}), open = vi.fn(), copy = vi.fn();
const $ = <T extends HTMLElement = HTMLElement>(selector: string) => box.querySelector<T>(selector)!;
const all = (selector: string) => [...box.querySelectorAll<HTMLElement>(selector)];
const steps = () => all(".now .step").map(one => one.querySelector(".step-text")!.textContent);

beforeEach(() => {
  document.body.replaceChildren(box = document.createElement("div"));
  for (const one of [act, open, copy]) one.mockClear();
  thread = wireThread(box, { act, open, copy });
});

test("the words of the person and the answer stand in turns, each with a name for a screen reader", () => {
  thread.draw(chat([you(1, "One\n<b>two</b>"), says(2, "The **first**"), you(3, "And?"), says(4, "The second")]), "Kee");
  expect(all(".turn")).toHaveLength(2);
  expect(all(".said").map(one => one.textContent)).toEqual(["One\n<b>two</b>", "And?"]);
  expect(all(".answer").map(one => one.innerHTML)).toEqual(['<p dir="ltr">The <strong>first</strong></p>', '<p dir="ltr">The second</p>']);
  expect(all("h3").map(one => one.textContent)).toEqual(["You", "Kee", "You", "Kee"]);
});

test("the figure of the last turn does what the chat does, and the ones before it rest", () => {
  const items = [you(1), says(2, "One"), you(3), step(4, "Thinking", "running")];
  thread.draw(chat(items, { state: "working" }), "Kee");
  const figures = all(".figure");
  expect(figures.map(one => one.dataset.state)).toEqual(["resting", "working"]);
  thread.draw(chat(items, { state: "needs", seen: false }), "Kee");
  expect(all(".figure")).toEqual(figures);
  expect(figures[1].dataset.state).toBe("needs_you");
});

test("while it works the last three steps stand there, and the rest is one line", () => {
  thread.draw(chat([you(1), step(2, "Read a"), step(3, "Read b"), step(4, "Read c", "failed", "No such file"), step(5, "Reading d", "running")], { state: "working" }), "Kee");
  expect(steps()).toEqual(["Read b", "Read c", "Reading d"]);
  expect($("summary").textContent).toBe("1 step");
  expect($<HTMLDetailsElement>("details").open).toBe(false);
  expect(all(".now .step").map(one => one.dataset.state)).toEqual(["done", "failed", "running"]);
  // The color of its mark is not the only thing that says so.
  expect(all(".now .step")[1].textContent).toBe("Read cNo such fileDid not work");
});

test("when the answer is there, the work is one line above it", () => {
  const items = [you(1), step(2, "Read a"), step(3, "Read b"), says(4, "It is the picture.")];
  thread.draw(chat(items, { state: "ready" }), "Kee");
  expect($("summary").textContent).toBe("Worked for 40 seconds, 2 steps");
  expect(steps()).toEqual([]);
  expect(all("details .step-text").map(one => one.textContent)).toEqual(["Read a", "Read b"]);
  expect($("details").compareDocumentPosition($(".answer")) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
});

test("what somebody has opened stays open while the chat grows, and nothing is drawn anew", () => {
  const first = [you(1), step(2, "Read a"), says(3, "It is", false)];
  thread.draw(chat(first, { state: "working" }), "Kee");
  const fold = $<HTMLDetailsElement>("details"), row = $("details .step"), answer = $(".answer");
  fold.open = true;
  thread.draw(chat([you(1), step(2, "Read a"), says(3, "It is the picture.")]), "Kee");
  expect([$("details"), $("details .step"), $(".answer")]).toEqual([fold, row, answer]);
  expect(fold.open).toBe(true);
  expect(answer.textContent).toBe("It is the picture.");
});

test("a step can become another one, also an answer", () => {
  thread.draw(chat([you(1), step(2, "Thinking", "running")], { state: "working" }), "Kee");
  thread.draw(chat([you(1), { ...step(2, "Read 4 files"), icon: "search" } as ChatItem, step(3, "Thinking", "running")], { state: "working" }), "Kee");
  expect(steps()).toEqual(["Read 4 files", "Thinking"]);
  expect($(".now .step .glyph").className).toBe("glyph g-search");
  thread.draw(chat([you(1), step(2, "Read 4 files"), says(3, "Four files.", false)], { state: "working" }), "Kee");
  expect(steps()).toEqual([]);
  expect($(".answer").textContent).toBe("Four files.");
});

test("a finished answer can be copied as it was written, and one that still grows cannot", () => {
  const items = [you(1), says(2, "It is **slow**", false)];
  thread.draw(chat(items, { state: "working" }), "Kee");
  expect($(".answer-copy").hidden).toBe(true);
  thread.draw(chat([you(1), says(2, "It is **slow**.")]), "Kee");
  expect($(".answer-copy").hidden).toBe(false);
  expect($(".answer-copy").getAttribute("aria-label")).toBe("Copy answer");
  $(".answer-copy").click();
  expect(copy).toHaveBeenCalledWith("It is **slow**.", $(".answer-copy"));
});

test("a note has the one button that helps, and it waits for what it started", async () => {
  thread.draw(chat([you(1), note(2, "Claude Code is signed out.", "signIn"), note(3, "Then try again.", "retry"), note(4, "Codex has room.", "otherAgent"), note(5, "Kee needs Keebye Pro.", "pro"), note(6, "Stopped.", null)]), "Kee");
  expect(all(".note").map(one => [one.querySelector("p")!.textContent, one.querySelector("button")?.textContent])).toEqual([
    ["Claude Code is signed out.", "Sign in"], ["Then try again.", "Try again"], ["Codex has room.", "Continue with Codex"], ["Kee needs Keebye Pro.", "See plans"], ["Stopped.", undefined]]);
  let done = () => {};
  act.mockImplementationOnce(() => new Promise<void>(resolve => { done = resolve; }));
  const button = $<HTMLButtonElement>(".note button");
  button.click();
  button.click();
  expect(act.mock.calls).toEqual([["signIn"]]);
  expect(button.disabled).toBe(true);
  done();
  await Promise.resolve(); await Promise.resolve();
  expect(button.disabled).toBe(false);
});

test("at the limit one says once that it may go on, sees when, and can take it back", () => {
  const items = [you(1), note(2, "Claude Code is at its limit until 3:00 PM.", "keepGoing")];
  thread.draw(chat(items, { state: "limit" }), "Kee");
  expect($(".note button").textContent).toBe("Keep going after the reset");
  $(".note button").click();
  expect(act.mock.calls).toEqual([["keepGoing"]]);
  const waits = [you(1), note(2, "Claude Code is at its limit. Kee goes on at 3:01 PM.", "keepGoing")];
  thread.draw(chat(waits, { state: "limit", keepGoing: true, retryAt: new Date(START + 3_600_000).toISOString() }), "Kee");
  expect(all(".note").map(one => one.textContent)).toEqual(["Claude Code is at its limit. Kee goes on at 3:01 PM.Do not go on"]);
  // It stands where the other button stood, so the second click of a double click is not meant for it.
  $(".note button").dispatchEvent(new MouseEvent("click", { detail: 2 }));
  expect(act).toHaveBeenCalledTimes(1);
  $(".note button").dispatchEvent(new MouseEvent("click", { detail: 1 }));
  expect(act).toHaveBeenCalledTimes(2);
});

test("the time of the work counts while it lasts", () => {
  thread.draw(chat([you(1), step(2, "Thinking", "running")], { state: "working" }), "Kee");
  thread.tick(START + 2000);
  expect($(".took").textContent).toBe("");
  thread.tick(START + 65_000);
  expect($(".took").textContent).toBe("1:05");
  thread.draw(chat([you(1), says(2, "Done")]), "Kee");
  expect($(".took")).toBeNull();
});

test("after a pause the clock begins anew when the work does, and where nobody saw that it does not run", () => {
  vi.useFakeTimers({ now: START + 5 * 3_600_000 });
  const stopped = [you(1), note(2, "Claude Code is signed out.", "retry")], goesOn = [you(1), note(2, "Claude Code is signed out.", null), step(3, "Read a", "running")];
  thread.draw(chat(stopped, { state: "needs" }), "Kee");
  thread.draw(chat(goesOn, { state: "working" }), "Kee");
  vi.advanceTimersByTime(65_000);
  thread.draw(chat(goesOn, { state: "working" }), "Kee");
  thread.tick(Date.now());
  expect($(".took").textContent).toBe("1:05");
  // The page was opened in the middle of it.
  thread.draw(null, "Kee");
  thread.draw(chat(goesOn, { state: "working" }), "Kee");
  thread.tick(Date.now() + 65_000);
  expect($(".took").textContent).toBe("");
  // The next question has a time of its own.
  thread.draw(chat([...goesOn, says(4, "It is the picture."), { ...you(5), at: new Date(Date.now()).toISOString() } as ChatItem, step(6, "Thinking", "running")], { state: "working" }), "Kee");
  thread.tick(Date.now() + 65_000);
  expect($(".now .took").textContent).toBe("1:05");
  vi.useRealTimers();
});

test("another chat takes the place of this one", () => {
  thread.draw(chat([you(1), says(2, "One")]), "Kee");
  thread.draw(chat([you(1, "Other"), says(2, "Two")], { id: "c-2" }), "Nova");
  expect(all(".turn")).toHaveLength(1);
  expect(box.textContent).toContain("Other");
  expect(all("h3")[1].textContent).toBe("Nova");
});
