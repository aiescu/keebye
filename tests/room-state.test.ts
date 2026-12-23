import { expect, test } from "vitest";
import { calm, crewStates, jobRun, limitWords, needing, report, sections, terminalRun, type News, type Run } from "../src/room-state";
import type { Job } from "../src/tasks";
import { clock, type Terminal } from "../src/terminal-state";

const NOW = new Date(2026, 11, 23, 15, 0).getTime();
const terminal = (over: Partial<Terminal> = {}): Terminal => ({
  id: "t1", agent: "claude", title: "✳ Search in the notes", project: "/work/field-notes", projectName: "field-notes", access: "ask",
  running: true, exitCode: null, plan: { keepGoing: false, repeat: null }, phase: { state: "off" }, repeats: 0, prompt: null, draft: null, log: [],
  crew: null, name: null, limits: null, endsAt: null, result: null, checking: false, problem: null, ...over,
});
const job = (state: Job["state"], over: Partial<Job> = {}): Job => ({
  id: "j1", label: "Check the sign-in…", project: "harbor-web", task: "Check the new sign-in flow. Is anything missing?", state,
  question: null, summary: null, updated_at: "2026-12-23T14:55:00Z", ...over,
});
const run = (key: string, state: Run["state"], over: Partial<Run> = {}): Run => ({
  key, kind: "terminal", id: key, name: key, project: "app", crew: null, agent: "claude", state, line: "", ...over,
});

test("a terminal is named by what it is about and stands under what it needs", () => {
  expect(terminalRun(terminal(), "needs", NOW)).toMatchObject({
    key: "terminal:t1", kind: "terminal", name: "Search in the notes", project: "field-notes", agent: "claude", crew: null,
    state: "needs_you", line: "Waits for your answer",
  });
  // Before the program has a title of its own, its name has to do.
  expect(terminalRun(terminal({ title: "" }), "ready", NOW)).toMatchObject({ name: "Claude Code", state: "resting", line: "Waits for a prompt" });
  expect(terminalRun(terminal({ title: "Claude Code" }), "finished", NOW)).toMatchObject({ name: "Claude Code", state: "ready", line: "Finished. Waits for your next prompt." });
});

test("a prompt that did not arrive needs the person, in a shell and in an ended terminal too", () => {
  const draft = { id: 1, state: "unsent", text: "Fix the login test" } as const;
  expect(terminalRun(terminal({ draft }), "working", NOW)).toMatchObject({ state: "needs_you", line: "Prompt not sent" });
  expect(terminalRun(terminal({ agent: "shell", draft }), "ready", NOW).state).toBe("needs_you");
  expect(terminalRun(terminal({ running: false, draft: { ...draft, state: "uncertain" } }), "ended", NOW)).toMatchObject({ state: "needs_you", line: "Not sure the prompt arrived" });
  // Keebye still sends this one by itself.
  expect(terminalRun(terminal({ draft: { ...draft, state: "waiting" } }), "ready", NOW).state).toBe("resting");
});

test("each status of a terminal has one place in the list", () => {
  const says = (over: Partial<Terminal>, status: Parameters<typeof terminalRun>[1]) => {
    const { state, line } = terminalRun(terminal(over), status, NOW);
    return [state, line];
  };
  expect(says({}, "working")).toEqual(["working", ""]);
  expect(says({ prompt: "Fix the login test.\nThen run all." }, "working")).toEqual(["working", "Fix the login test."]);
  expect(says({ plan: { keepGoing: false, repeat: { prompt: "Go on", times: 5 } }, repeats: 2, prompt: "Go on" }, "working")).toEqual(["working", "Sent the prompt again, 2 of 5"]);
  expect(says({ phase: { state: "waiting", until: new Date(2026, 11, 23, 15, 45).getTime() / 1000 } }, "waiting")[0]).toBe("waiting");
  expect(says({ phase: { state: "waiting", until: new Date(2026, 11, 23, 15, 45).getTime() / 1000 } }, "waiting")[1]).toMatch(/^Continues at 3:45\sPM$/);
  expect(says({ phase: { state: "waiting", until: null } }, "waiting")).toEqual(["waiting", "Continues after the reset"]);
  // Autonomous mode gave up. Nothing goes on until someone looks.
  expect(says({ phase: { state: "stopped", reason: "accountProblem" } }, "stopped")[0]).toBe("needs_you");
  expect(says({ phase: { state: "stopped", reason: "accountProblem" } }, "stopped")[1]).toMatch(/spending limit/);
  expect(says({ running: false, exitCode: 0 }, "ended")).toEqual(["resting", "Ended"]);
  expect(says({ running: false, exitCode: 2 }, "ended")).toEqual(["resting", "Ended with an error"]);
  expect(says({ agent: "shell", title: "npm run dev" }, "working")).toEqual(["resting", "Shell"]);
});

test("a background task shows the question itself, its result or when it goes on", () => {
  const says = (state: Job["state"], over: Partial<Job> = {}, away = false, step = "") => {
    const row = jobRun(job(state, over), { away, step, now: NOW });
    return [row.state, row.line];
  };
  expect(jobRun(job("running"), { now: NOW })).toMatchObject({ key: "task:j1", kind: "task", name: "Check the new sign-in flow.", project: "harbor-web" });
  expect(says("needs_you", { question: "I found 214 notes.\n\nRebuild the index for all of them?" })).toEqual(["needs_you", "Rebuild the index for all of them?"]);
  expect(says("needs_you", { question: "Tell me the name of the branch." })).toEqual(["needs_you", "Tell me the name of the branch."]);
  expect(says("needs_you")).toEqual(["needs_you", "Approve the plan where the agent runs"]);
  expect(says("queued")).toEqual(["working", "Starts in a moment"]);
  expect(says("running", {}, false, "Run npm test")).toEqual(["working", "Run npm test"]);
  expect(says("running", { round: 2, rounds: 5 })).toEqual(["working", "Round 2 of 5"]);
  expect(says("running", { verification: "running" })).toEqual(["working", "Reviews its work"]);
  expect(says("running", { limit: { resets_at: null, retry_at: new Date(2026, 11, 23, 15, 45).toISOString() } })[0]).toBe("waiting");
  expect(says("running", { limit: { resets_at: null, retry_at: new Date(2026, 11, 23, 15, 45).toISOString() } })[1]).toMatch(/^Continues at 3:45\sPM$/);
  expect(says("done", { summary: "**Two problems.** The new flow never locks an account." })).toEqual(["ready", "Two problems."]);
  expect(says("failed", { summary: "The tests did not pass." })).toEqual(["ready", "Did not finish. The tests did not pass."]);
  expect(says("failed", { limit: { resets_at: null, retry_at: null } })).toEqual(["needs_you", "Stopped at the usage limit. You can continue it."]);
  expect(says("cancelled")).toEqual(["resting", "Stopped"]);
  // Looked at and put away. A question never goes away like that.
  expect(says("done", { summary: "Two problems." }, true)[0]).toBe("resting");
  expect(says("needs_you", { question: "Which one?" }, true)[0]).toBe("needs_you");
});

test("what the app says about a run stands above the guess of the page", () => {
  const news: News = { id: "t1", kind: "terminal", name: "Search", project: "field-notes", crew: "reader", state: "needs_you", line: "Rebuild the index?", since_ms: 0 };
  expect(terminalRun(terminal(), "working", NOW, news)).toMatchObject({ state: "needs_you", line: "Rebuild the index?", crew: "reader" });
  // Without a sentence of its own, the page's stays when it fits the state.
  expect(terminalRun(terminal(), "needs", NOW, { ...news, line: null }).line).toBe("Waits for your answer");
  expect(terminalRun(terminal(), "working", NOW, { ...news, line: null }).line).toBe("");
  // A program that has ended is over, whatever was said before.
  expect(terminalRun(terminal({ running: false }), "ended", NOW, news).state).toBe("resting");
  expect(jobRun(job("running"), { now: NOW, news: { ...news, id: "j1", kind: "task", state: "working", line: "Reading 4 files" } })).toMatchObject({ state: "working", line: "Reading 4 files" });
});

test("the list has the states in one order and keeps each run where it came in", () => {
  const list = [run("a", "working"), run("b", "resting"), run("c", "needs_you"), run("d", "working")];
  expect(sections(list).map(part => [part.title, part.runs.map(one => one.key)])).toEqual([
    ["Needs you", ["c"]], ["Working", ["a", "d"]], ["Resting", ["b"]],
  ]);
  expect(needing(list)).toBe(1);
});

test("the sentence of a working run changes at most every fifteen seconds, every other change at once", () => {
  const says = (line: string, state: Run["state"] = "working") => run("a", state, { line });
  let shown = calm(undefined, says("Reading"), 0);
  shown = calm(shown, says("Editing"), 5_000);
  expect(shown.line).toBe("Reading");
  shown = calm(shown, says("Running the tests"), 15_000);
  expect(shown.line).toBe("Running the tests");
  shown = calm(shown, says("Which one?", "needs_you"), 16_000);
  expect(shown).toMatchObject({ state: "needs_you", line: "Which one?" });
  // Something to say never waits for nothing.
  expect(calm(calm(undefined, says(""), 0), says("Reading"), 1_000).line).toBe("Reading");
});

test("a figure stands as its most urgent run does, and the Lookout as the most urgent of all", () => {
  const states = crewStates([run("a", "working", { crew: "planner" }), run("b", "needs_you", { crew: "planner" }), run("c", "ready", { crew: "writer" }), run("d", "waiting")]);
  expect(states).toEqual({ lookout: "needs_you", reader: "resting", planner: "needs_you", designer: "resting", writer: "ready" });
  expect(crewStates([]).lookout).toBe("resting");
});

test("a terminal a member of the crew works in carries its name, and a check that passed is told apart from the end", () => {
  const crewed = { ...terminal(), crew: "reader", name: "Second Reader" } as const;
  expect(terminalRun(crewed, "working", NOW)).toMatchObject({ crew: "reader", name: "Second Reader", state: "working" });
  expect(terminalRun({ ...crewed, result: "finished" }, "finished", NOW).line).toBe("Finished. Waits for your next prompt.");
  expect(terminalRun({ ...crewed, result: "checked", limits: { hours: null, rounds: null, check: "npm test", tellAgent: false } }, "finished", NOW)).toMatchObject({ state: "ready", line: "Checked: npm test passed" });
  expect(terminalRun({ ...crewed, checking: true }, "working", NOW).line).toBe("Keebye runs your check");
  // The check could not run: its reason says more than the end of autonomous mode.
  const stuck = { ...crewed, phase: { state: "stopped", reason: "checkFailed" }, problem: "Keebye did not find npm." } as const;
  expect(terminalRun(stuck, "stopped", NOW)).toMatchObject({ state: "needs_you", line: "Keebye did not find npm." });
  expect(terminalRun({ ...stuck, problem: null }, "stopped", NOW).line).toMatch(/^Your check failed three times/);
});

test("the Lookout says in three lines who needs you, what is ready and what still works", () => {
  expect(report([run("Search in the notes", "needs_you"), run("Import", "needs_you"), run("Writer", "ready"), run("Tests", "working")]))
    .toEqual([
      { state: "needs_you", text: "Search in the notes and 1 more need you", key: "Search in the notes" },
      { state: "ready", text: "Writer is ready for you to look at", key: "Writer" },
      { state: "working", text: "Tests is still working", key: "Tests" },
    ]);
  expect(report([])).toEqual([
    { state: "needs_you", text: "Nothing needs you", key: null },
    { state: "ready", text: "Nothing new to look at", key: null },
    { state: "working", text: "Nothing is working", key: null },
  ]);
  // A run that waits for its limit still has work to do.
  expect(report([run("Import", "waiting"), run("Tests", "working"), run("Docs", "working")])[2].text).toBe("Tests and 2 more are still working");
});

test("the limits of a run are said in plain words", () => {
  const none = { hours: null, rounds: null, check: null, tellAgent: true };
  expect(limitWords(terminal(), NOW)).toBe("");
  // Without a number of their own, the app stops at ten.
  expect(limitWords(terminal({ limits: none }), NOW)).toBe("Keebye sends it 10 prompts at most.");
  expect(limitWords(terminal({ limits: { ...none, hours: 1, rounds: 1 } }), NOW)).toBe("Works for an hour at most. Keebye sends it one prompt at most.");
  expect(limitWords({ limits: { ...none, hours: 4, check: "npm test" }, endsAt: NOW }, NOW)).toBe(`Works until ${clock(NOW, NOW)}. Keebye sends it 10 prompts at most. When it has finished, Keebye runs npm test.`);
});
