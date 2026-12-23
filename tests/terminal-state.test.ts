import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { besides, gridFor, layoutChoices, neighbour, roomFor, visibleRange } from "../src/terminal-layout";
import { Activity, NO_PLAN, clock, draftWords, handover, logWords, plainTitle, planHint, planWords, refusal, statusLabel, STATUS_HINT, statusOf, stopWords, summary, unsettled, type Draft, type Phase, type Terminal } from "../src/terminal-state";

const now = new Date(2026, 11, 22, 23, 30).getTime();
const at = (day: number, hour: number, minute = 0) => new Date(2026, 11, day, hour, minute).getTime();
const terminal = (phase: Phase = { state: "off" }, more: Partial<Terminal> = {}): Terminal => ({
  id: "a", agent: "claude", title: "", project: "/work/app", projectName: "app", access: "ask", running: true, exitCode: null,
  plan: NO_PLAN, phase, repeats: 0, prompt: null, draft: null, log: [],
  crew: null, name: null, limits: null, endsAt: null, result: null, checking: false, problem: null, ...more,
});
const label = (t: Terminal, activity = new Activity()) => statusLabel(t, statusOf(t, activity, now), now);
/** An agent that printed every 100 ms for a while, until `quiet` ms ago. */
const worked = (quiet: number, length = 3000) => {
  const activity = new Activity();
  for (let t = now - quiet - length; t <= now - quiet; t += 100) activity.output(t);
  return activity;
};

beforeEach(() => {
  const real = Intl.DateTimeFormat;
  vi.spyOn(Intl, "DateTimeFormat").mockImplementation(((_: unknown, options: Intl.DateTimeFormatOptions) => new real("en-US", options)) as never);
});
afterEach(() => { vi.restoreAllMocks(); });
const plain = (text: string) => text.replace(/\u202f/g, " ");

test("one to nine panes get the smallest grid that holds them", () => {
  const shape = (n: number) => { const g = gridFor(n); return [g.cols, g.rows, g.places.length]; };
  expect([1, 2, 3, 4, 5, 6, 7, 9].map(shape)).toEqual([[1, 1, 1], [2, 1, 2], [2, 2, 3], [2, 2, 4], [3, 2, 6], [3, 2, 6], [3, 3, 9], [3, 3, 9]]);
  expect(gridFor(3).places[0]).toEqual({ col: 0, row: 0, cols: 1, rows: 2 });
});

test("the page on screen always holds the focused pane and is full", () => {
  expect(visibleRange(5, 9, 4)).toEqual([0, 5]);
  expect(visibleRange(5, 1, 3)).toEqual([3, 4]);
  expect(visibleRange(5, 2, 2)).toEqual([2, 4]);
  expect(visibleRange(5, 2, 4)).toEqual([3, 5]);
  for (let count = 1; count <= 9; count++) for (const shown of [1, 2, 3, 4, 6, 9]) for (let focused = 0; focused < count; focused++) {
    const [start, end] = visibleRange(count, shown, focused);
    expect(focused >= start && focused < end && end - start === Math.min(shown, count), `${count}/${shown}/${focused}`).toBe(true);
  }
});

test("a small window shows no more panes than one can read", () => {
  // A window of these sizes, with the list beside the panes.
  const fits = (width: number, height: number) => roomFor(width - besides(width), height);
  expect([fits(1280, 800), fits(1280, 520), fits(900, 600), fits(899, 600), fits(680, 800), fits(460, 420), fits(900, 370)]).toEqual([9, 6, 4, 4, 1, 1, 2]);
});

test("only layouts that hide something are offered", () => {
  expect(layoutChoices(1)).toEqual([]);
  expect(layoutChoices(3)).toEqual([1, 2]);
  expect(layoutChoices(9)).toEqual([1, 2, 3, 4, 6]);
});

test("arrows find the pane beside the current one and stop at the edge", () => {
  const three = gridFor(3).places, nine = gridFor(9).places;
  expect(neighbour(three, 0, "right")).toBe(1);
  expect(neighbour(three, 2, "left")).toBe(0);
  expect(neighbour(three, 1, "down")).toBe(2);
  expect(neighbour(three, 0, "down")).toBe(0);
  expect(neighbour(nine, 4, "up")).toBe(1);
  expect(neighbour(nine, 0, "right")).toBe(1);
  expect(neighbour(nine, 8, "right")).toBe(8);
  expect(neighbour([], 0, "left")).toBe(0);
});

test("steady output is work, and silence after it is a finished task", () => {
  expect(worked(100).at(now)).toBe("working");
  expect(worked(5000).at(now)).toBe("finished");
  expect(new Activity().at(now)).toBe("ready");
});

test("a single redraw and the echo of typing are not work", () => {
  expect(worked(100, 300).at(now)).toBe("ready");
  const typing = new Activity();
  for (let t = now - 6000; t < now; t += 200) { typing.typed(t); typing.output(t + 20); }
  expect(typing.at(now)).toBe("ready");
});

test("typing into a finished terminal takes the word away", () => {
  const activity = worked(5000);
  activity.typed(now);
  expect(activity.at(now + 10)).toBe("ready");
});

test("the chip follows the app first and the output second", () => {
  expect(label(terminal(), worked(100))).toBe("Working");
  expect(label(terminal(), worked(9000))).toBe("Finished");
  expect(label(terminal({ state: "needsYou" }), worked(100))).toBe("Needs you");
  expect(label(terminal({ state: "stopped", reason: "tooManyLimits" }), worked(9000))).toBe("Stopped");
  expect(label(terminal({ state: "stopped", reason: "tooManyLimits" }), worked(100))).toBe("Working");
  expect(label(terminal({ state: "stopped", reason: "repeatsDone" }), worked(9000))).toBe("Finished");
  expect(label(terminal({ state: "needsYou" }, { running: false, exitCode: 1 }))).toBe("Ended");
});

test("a waiting chip names the time, and the day once it is not tonight", () => {
  expect(plain(label(terminal({ state: "waiting", until: at(23, 3, 45) / 1000 })))).toBe("Waiting until 3:45 AM");
  expect(plain(label(terminal({ state: "waiting", until: at(24, 9) / 1000 })))).toBe("Waiting until Thu 9:00 AM");
  expect(label(terminal({ state: "waiting", until: null }))).toBe("Waiting for the reset");
  expect(plain(clock(at(21, 9), now))).toBe("Mon 9:00 AM");
});

test("a shell has a chip only once it has ended", () => {
  expect(label(terminal({ state: "off" }, { agent: "shell" }), worked(100))).toBe("");
  expect(label(terminal({ state: "off" }, { agent: "shell", running: false }))).toBe("Ended");
});

test("the summary counts what is going on", () => {
  expect(summary(["working", "working", "working", "needs"])).toBe("3 working");
  expect(summary(["working", "waiting", "finished", "ready"])).toBe("1 working, 1 waiting, 1 finished");
  expect(summary(["ready"])).toBe("1 terminal");
  expect(summary(["ready", "ended"])).toBe("2 terminals");
  expect(summary(["needs"])).toBe("");
  expect(summary([])).toBe("");
});

test("autonomous mode is described by what it will do", () => {
  expect(planWords(NO_PLAN)).toMatch(/^Off\./);
  expect(planWords({ ...NO_PLAN, keepGoing: true })).toBe("At its usage limit, Keebye waits for the reset and tells the agent to continue. A question always waits for you.");
  expect(planWords({ ...NO_PLAN, repeat: { prompt: "x", times: 5 } })).toContain("5 times at most");
  expect(planWords({ ...NO_PLAN, repeat: { prompt: "x", times: 1 } })).toContain("once more");
  const repeat = { prompt: "x", times: 3 };
  expect(planWords({ keepGoing: false, repeat })).not.toContain("so far");
  expect(planWords({ keepGoing: false, repeat }, 2)).toContain("3 times at most. Sent 2 of 3 so far.");
  expect(planHint({ keepGoing: true, repeat }, 2)).toBe("Autonomous mode is on: continues after a usage limit, sends the prompt again (2 of 3).");
});

test("a prompt that did not arrive has words for each way it can stand", () => {
  const draft = (state: Draft["state"], id = 1): Draft => ({ id, state, text: "secret plan" });
  expect(unsettled(draft("unsent"))).toBe(true);
  expect(unsettled(draft("uncertain"))).toBe(true);
  for (const other of [draft("waiting", 0), draft("queued", 0), null]) expect(unsettled(other)).toBe(false);
  const words = (["waiting", "queued", "unsent", "uncertain"] as const).map(state => draftWords(draft(state), true));
  // Nobody can see whether an agent has read it, so nothing says so, and the draft is not read aloud.
  for (const { title, text } of words) expect(title + text).not.toMatch(/secret|received|understood|!/);
  expect(words[2].title).toBe("Prompt not sent");
  expect(words[3].title).toBe("Not sure the prompt arrived");
  expect(words[3].text).toContain("Look at the terminal first");
  expect(draftWords(draft("unsent"), false).text).toContain("Start the terminal again");
  for (const { title } of words) expect(title.length).toBeLessThanOrEqual(90);
});

test("every entry of the record has a sentence", () => {
  for (const what of ["resumed", "limit", "continued", "repeated", "notSent", "uncertain", "needsYou", "finished", "checkPassed", "checkFailed", "repair", "timeUp", "stopped"] as const) {
    expect(logWords({ at: now, what, until: null }, now), what).toMatch(/^[A-Z].*\.$/);
  }
  expect(plain(logWords({ at: now, what: "limit", until: at(23, 3, 45) / 1000 }, now))).toBe("Reached the usage limit. It resets at 3:45 AM.");
});

test("a finished agent that draws its screen again is still finished", () => {
  const activity = new Activity(true);
  activity.output(now);
  activity.output(now + 300);
  expect(activity.at(now + 400)).toBe("finished");
  for (let i = 0; i < 5; i++) activity.output(now + 1000 + i * 500);
  expect(activity.at(now + 3200)).toBe("working");
});

test("every hover text is short enough to read in passing", () => {
  const repeat = { prompt: "x", times: 50 };
  for (const text of [...Object.values(STATUS_HINT), planHint(NO_PLAN), planHint({ keepGoing: true, repeat }, 49), planHint({ keepGoing: false, repeat })]) expect(text.length, text).toBeLessThanOrEqual(90);
});

test("finished is what the agent says, checked is what the person's own check says", () => {
  expect(label(terminal(), worked(5000))).toBe("Finished");
  expect(label(terminal(undefined, { result: "checked" }), worked(5000))).toBe("Checked");
  // While the check runs the agent is silent, and still nothing is done yet.
  expect(label(terminal(undefined, { result: "finished", checking: true }), worked(5000))).toBe("Checking");
});

test("a hand-over keeps the prompt and says where to look first", () => {
  expect(handover("Fix the login test. ")).toMatch(/^Fix the login test\.\n\nAnother agent worked on this .*current state first/);
  expect(handover(null)).toMatch(/^Another agent/);
});

test("a stop names its reason only when something went wrong", () => {
  expect(stopWords({ state: "stopped", reason: "accountProblem" })).toContain("spending limit");
  expect(stopWords({ state: "stopped", reason: "notSent" })).toContain("could not send");
  expect(stopWords({ state: "stopped", reason: "timeUp" })).toContain("hours");
  expect(stopWords({ state: "stopped", reason: "roundsDone" })).toContain("as many prompts as you allowed");
  expect(stopWords({ state: "stopped", reason: "checkFailed" })).toContain("three times");
  expect(stopWords({ state: "stopped", reason: "repeatsDone" })).toBe("");
  expect(stopWords({ state: "watching" })).toBe("");
});

test("a title loses the mark that turns in front of it", () => {
  for (const mark of ["✳ ", "⠐ ", "* ", ""]) expect(plainTitle(mark + "Fix the login test")).toBe("Fix the login test");
  expect(plainTitle("~/work/app")).toBe("~/work/app");
  expect(plainTitle("Änderungen prüfen")).toBe("Änderungen prüfen");
});

test("only a terminal that has ended cannot be chosen for a prompt", () => {
  expect(refusal(terminal())).toBe("");
  // The app looks at the screen itself: a stopped agent takes a prompt, one with an open question does not.
  expect(refusal(terminal({ state: "needsYou" }))).toBe("");
  expect(refusal(terminal({ state: "off" }, { running: false }))).toBe("Ended");
});
