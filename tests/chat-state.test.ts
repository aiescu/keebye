import { expect, test } from "vitest";
import type { Answer, ChatItem, ChatRow, Note, Step, You } from "../src/chat-calls";
import { asksForReport, chatRun, merge, stands, turns, worked, worksWith } from "../src/chat-state";

const NOW = new Date(2026, 11, 22, 23, 0).getTime(), at = (seconds: number) => new Date(NOW + seconds * 1000).toISOString();
const you = (seq: number, seconds = 0): You => ({ seq, kind: "you", text: "Question " + seq, at: at(seconds) });
const says = (seq: number, text: string, seconds = 0, done = true): Answer => ({ seq, kind: "agent", text, at: at(seconds), done });
const step = (seq: number, state: Step["state"] = "done"): Step => ({ seq, kind: "step", icon: "read", text: "Read settings.css", detail: null, state });
const note = (seq: number, action: Note["action"] = null): Note => ({ seq, kind: "note", tone: "info", text: "Stopped.", action });
const row = (more: Partial<ChatRow> = {}): ChatRow => ({ id: "c-1", title: "Fix the login test", project: null, works: "claude", access: "read", state: "resting", line: "", updatedAt: at(0), keepGoing: false, retryAt: null, seen: true, change: 0, ...more });

test("an item that comes again takes the place it had, whatever it was, and a new one goes where its number says", () => {
  const before: ChatItem[] = [you(1), step(2, "running")];
  const after = merge(before, [says(2, "It"), step(4), step(3)]);
  expect(after.map(item => [item.seq, item.kind])).toEqual([[1, "you"], [2, "agent"], [3, "step"], [4, "step"]]);
  expect(before).toHaveLength(2);
});

test("each question begins a turn with everything that came of it", () => {
  const [first, second] = turns([you(1), step(2), says(3, "One"), you(4), step(5, "running")], true);
  expect([first.you!.seq, first.work.map(one => one.seq), first.answer!.text, first.now, first.over]).toEqual([1, [2], "One", [], true]);
  expect([second.you!.seq, second.work, second.answer, second.now.map(one => one.seq), second.over]).toEqual([4, [], null, [5], false]);
});

test("the last words stand out from the moment they begin, so nothing moves when the work is over", () => {
  const items = [you(1), says(2, "I will look."), step(3), says(4, "It is the timeout.", 0, false)];
  for (const working of [true, false]) {
    const [turn] = turns(items, working);
    expect([turn.work.map(one => one.seq), turn.answer!.seq, turn.now]).toEqual([[2, 3], 4, []]);
  }
});

test("what the agent does after its words stands below them while it works, and with the rest afterwards", () => {
  const items = [you(1), step(2), says(3, "Now the tests."), step(4), note(5)];
  const [busy] = turns(items, true), [over] = turns(items, false);
  expect([busy.work.map(one => one.seq), busy.now.map(one => one.seq)]).toEqual([[2], [4]]);
  expect([over.work.map(one => one.seq), over.now, over.notes.map(one => one.seq)]).toEqual([[2, 4], [], [5]]);
});

test("a note stands with the work as soon as the agent goes on after it, and one that came last stands below", () => {
  const problem = (seq: number, text: string): Note => ({ ...note(seq), tone: "problem", text }), thinks: Step = { ...step(6, "running"), icon: "think", text: "Thinking" };
  const items = [you(1), step(2), says(3, "I will look."), step(4), problem(5, "At its limit.")];
  const seqs = (all: ChatItem[]) => all.map(one => one.seq);
  const parts = (more: ChatItem[], working = false) => { const [turn] = turns([...items, ...more], working); return [seqs(turn.work), turn.answer!.seq, seqs(turn.now), seqs(turn.notes)]; };
  expect(parts([])).toEqual([[2, 4], 3, [], [5]]);
  expect(parts([thinks], true)).toEqual([[2, 4, 5], 3, [6], []]);
  expect(parts([says(6, "It is the timeout.")])).toEqual([[2, 3, 4, 5], 6, [], []]);
  expect(parts([thinks, problem(7, "It stopped.")])).toEqual([[2, 4, 5], 3, [], [7]]);
  // The same thing once more is said once.
  expect(parts([thinks, problem(7, "At its limit.")])).toEqual([[2, 4], 3, [], [7]]);
});

test("a thought that led to nothing is no step once the work is over", () => {
  const items: ChatItem[] = [you(1), step(2), says(3, "Done.", 20), { ...step(4, "running"), icon: "think", text: "Thinking" }];
  expect(turns(items, true)[0].now.map(one => one.seq)).toEqual([4]);
  expect(worked(turns(items, false)[0])).toBe("Worked for 20 seconds, 1 step");
});

test("without a question in front there is still a turn, and with nothing there is none", () => {
  expect(turns([], false)).toEqual([]);
  expect(turns([note(1)], false).map(one => [one.you, one.notes.length])).toEqual([[null, 1]]);
});

test("the work is told in one line: how long, and how many steps", () => {
  const one = (seconds: number, ...items: ChatItem[]) => worked(turns([you(1), ...items, says(9, "Done", seconds)], false)[0]);
  expect(one(40, step(2), step(3))).toBe("Worked for 40 seconds, 2 steps");
  expect(one(1, step(2))).toBe("Worked for 1 second, 1 step");
  expect(one(0, step(2))).toBe("Worked for 1 second, 1 step");
  expect(one(125, step(2))).toBe("Worked for 2 minutes, 1 step");
  expect(one(3700, step(2))).toBe("Worked for 1 hour, 1 step");
  expect(one(2 * 3600 + 25 * 60, step(2))).toBe("Worked for 2 hours 25 minutes, 1 step");
  // Words on the way are no steps.
  expect(one(12, says(2, "I will look."))).toBe("Worked for 12 seconds");
  // An answer without any work needs no such line, and without an answer nobody knows how long it took.
  expect(one(12)).toBe("");
  expect(worked(turns([you(1), step(2), step(3), note(4)], false)[0])).toBe("2 steps");
  // It stood still in between, and nothing says for how long.
  expect(one(5 * 3600, step(2), note(3), step(4))).toBe("2 steps");
  expect(one(5 * 3600, note(3))).toBe("On the way");
  expect(worked(turns([you(1), step(2), says(3, "Done", 40), note(4)], false)[0])).toBe("Worked for 40 seconds, 1 step");
  // As long as it goes on, the time is not known either.
  expect(worked(turns([you(1), step(2), says(3, "It", 40, false)], true)[0])).toBe("1 step");
  expect(worked(turns([you(1), says(2, "First."), says(3, "It", 40, false)], true)[0])).toBe("On the way");
});

test("a chat has a row in the list, with one line without marks", () => {
  expect(chatRun(row({ state: "needs", seen: false, line: "**Which** of the `two`?", project: { id: "p1", name: "keebye", path: "/x", git: true } }))).toEqual({
    key: "chat:c-1", kind: "chat", id: "c-1", name: "Fix the login test", project: "keebye", agent: "claude", state: "needs_you", line: "Which of the two?",
  });
  expect(chatRun(row({ title: " " })).name).toBe("New chat");
});

test("a chat needs the person until they have seen it, and one that goes on by itself never does", () => {
  const how = (state: ChatRow["state"], more: Partial<ChatRow> = {}) => [false, true].map(seen => stands(row({ state, seen, ...more })));
  expect(how("needs")).toEqual(["needs_you", "resting"]);
  // It stands still until somebody decides.
  expect(how("limit")).toEqual(["needs_you", "resting"]);
  expect(how("limit", { keepGoing: true, retryAt: at(60) })).toEqual(["waiting", "waiting"]);
  expect(how("ready")).toEqual(["ready", "resting"]);
  expect(how("working")).toEqual(["working", "working"]);
  expect(how("resting")).toEqual(["resting", "resting"]);
});

test("only the question itself is answered by Keebye", () => {
  for (const yes of ["What needs me?", " what needs me ", "What needs me", "what needs me??"]) expect(asksForReport(yes)).toBe(true);
  for (const no of ["", "What needs me to be fixed?", "Say what needs me?"]) expect(asksForReport(no)).toBe(false);
});

test("with one agent there is nothing to ask, with two the person says which", () => {
  const setup = { name: "Kee", note: "", blocked: null, unkept: null };
  expect(worksWith({ ...setup, works: null, found: ["codex"] })).toBe("codex");
  expect(worksWith({ ...setup, works: null, found: ["claude", "codex"] })).toBeNull();
  expect(worksWith({ ...setup, works: "codex", found: ["claude", "codex"] })).toBe("codex");
  // The chosen one is gone from this computer.
  expect(worksWith({ ...setup, works: "claude", found: ["codex"] })).toBe("codex");
  expect(worksWith({ ...setup, works: "claude", found: [] })).toBeNull();
});
