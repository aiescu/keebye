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

const news = (state: Run["state"], line: string | null = null, over: Partial<News> = {}): News =>
  ({ id: "t1", kind: "terminal", name: "Claude Code", project: "field-notes", crew: null, state, line, since_ms: 0, ...over });

test("a terminal is named by what it is about and stands where the app says", () => {
  expect(terminalRun(terminal(), NOW, news("needs_you", "Rebuild the index?"))).toMatchObject({
    key: "terminal:t1", kind: "terminal", name: "Search in the notes", project: "field-notes", agent: "claude", crew: null,
    state: "needs_you", line: "Rebuild the index?",
  });
  // Before the program has a title of its own, its name has to do.
  expect(terminalRun(terminal({ title: "" }), NOW, news("resting"))).toMatchObject({ name: "Claude Code", state: "resting", line: "Waits for a prompt" });
  // Before the app has said anything, the page claims nothing.
  expect(terminalRun(terminal(), NOW)).toMatchObject({ state: "resting", line: "" });
});

test("each state of a terminal has a sentence, also when the app has none", () => {
  const says = (state: Run["state"], over: Partial<Terminal> = {}, line: string | null = null) => {
    const row = terminalRun(terminal(over), NOW, news(state, line));
    expect(row.state).toBe(state);
    return row.line;
  };
  expect(says("needs_you")).toBe("Waits for your answer");
  expect(says("needs_you", { agent: "shell" }, "A prompt may not have arrived")).toBe("A prompt may not have arrived");
  expect(says("working")).toBe("");
  expect(says("working", { prompt: "Fix the login test.\nThen run all." })).toBe("Fix the login test.");
  expect(says("working", { plan: { keepGoing: false, repeat: { prompt: "Go on", times: 5 } }, repeats: 2, prompt: "Go on" })).toBe("Sent the prompt again, 2 of 5");
  expect(says("working", { prompt: "Fix the login test." }, "No news for 4 minutes")).toBe("No news for 4 minutes");
  const until = new Date(2026, 11, 23, 15, 45).getTime() / 1000;
  // In the way this computer writes a time.
  expect(says("waiting", { phase: { state: "waiting", until } }, "Continues at 15:45")).toMatch(/^Continues at 3:45\sPM$/);
  expect(says("waiting", { phase: { state: "waiting", until: null } })).toBe("Continues after the reset");
  // The agent waits by itself, without autonomous mode.
  expect(says("waiting", {}, "Continues at 15:45")).toBe("Continues at 15:45");
  expect(says("ready")).toBe("Finished. Waits for your next prompt.");
  expect(says("ready", {}, "Your check passed")).toBe("Your check passed");
  expect(says("ready", { phase: { state: "stopped", reason: "timeUp" } })).toMatch(/^The hours you set are over/);
  expect(says("resting", { running: false, exitCode: 0 })).toBe("Ended");
  expect(says("resting", { running: false, exitCode: 2 })).toBe("Ended with an error");
  expect(says("resting", { agent: "shell", title: "npm run dev" })).toBe("Shell");
});

test("a row does not say its name twice", () => {
  const line = (over: Partial<Terminal>, said: string) => terminalRun(terminal(over), NOW, news("working", said)).line;
  expect(line({}, "Search in the notes")).toBe("");
  expect(line({ title: "field-notes", agent: "codex" }, "field-notes")).toBe("");
  // Behind the name of one of the crew it says what the work is.
  expect(line({ name: "Planner", crew: "planner" }, "Search in the notes")).toBe("Search in the notes");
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

test("a background task stands where the app says too", () => {
  const says = (state: Job["state"], told: News, away = false) => { const row = jobRun(job(state, { summary: "Two problems." }), { now: NOW, away, news: told }); return [row.state, row.line]; };
  // The page has read more of it than its name.
  expect(says("running", news("working", "Check the sign-in…"))).toEqual(["working", "Two problems."]);
  // One of the two has not heard of the change yet.
  expect(says("running", news("needs_you", "Which one?"))).toEqual(["needs_you", "Which one?"]);
  expect(says("done", news("working"))).toEqual(["working", ""]);
  expect(says("done", news("ready"), true)).toEqual(["resting", "Two problems."]);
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

test("a terminal a member of the crew works in carries its name, and why a check could not run", () => {
  const crewed = { ...terminal(), crew: "reader", name: "Second Reader" } as const;
  expect(terminalRun(crewed, NOW, news("working", "Your check runs"))).toMatchObject({ crew: "reader", name: "Second Reader", state: "working", line: "Your check runs" });
  const stuck = { ...crewed, phase: { state: "stopped", reason: "checkFailed" }, problem: "Keebye did not find npm." } as const;
  expect(terminalRun(stuck, NOW, news("needs_you", "Stopped at your check"))).toMatchObject({ state: "needs_you", line: "Keebye did not find npm." });
  expect(terminalRun({ ...stuck, problem: null }, NOW, news("needs_you", "Stopped at your check")).line).toBe("Stopped at your check");
});

const lookout = (...runs: Run[]) => report(runs).map(line => `${line.who} ${line.says}`.trim());

test("the Lookout says of each run what came of it, what needs you first", () => {
  const runs = [
    run("Tests", "working", { line: "Run npm test" }), run("Writer", "ready", { line: "Three drafts of the post." }),
    run("Docs", "resting", { line: "Ended" }), run("Search in the notes", "needs_you", { line: "Rebuild the index?" }),
  ];
  expect(report(runs)).toEqual([
    { state: "needs_you", who: "Search in the notes", says: "needs you: Rebuild the index?", key: "Search in the notes" },
    { state: "ready", who: "Writer", says: "is ready: Three drafts of the post.", key: "Writer" },
    { state: "working", who: "Tests", says: "is still working: Run npm test", key: "Tests" },
  ]);
  // Without a sentence of its own, the state is all there is to say.
  expect(lookout(run("Import", "needs_you", { line: "Waits for your answer" }), run("Writer", "ready", { line: "Finished. Waits for your next prompt." }), run("Tests", "working")))
    .toEqual(["Import needs you", "Writer is ready", "Tests is still working"]);
  expect(lookout(run("Explain the test.", "ready", { line: "Finished" }))).toEqual(["Explain the test is ready"]);
});

test("the Lookout calls it neither work nor ready when that is not so", () => {
  // It has heard nothing, so it does not claim that something goes on.
  expect(report([run("Import", "working", { line: "No news for 4 minutes" })]))
    .toEqual([{ state: "resting", who: "Import", says: "has said nothing for 4 minutes", key: "Import" }]);
  expect(lookout(run("Import", "ready", { line: "Did not finish. The tests did not pass." }), run("Docs", "ready", { line: "Did not finish." }), run("Notes", "ready", { line: "It did not finish" })))
    .toEqual(["Import did not finish: The tests did not pass.", "Docs did not finish", "Notes did not finish"]);
  // Not in the green of a result.
  expect(report([run("Docs", "ready", { line: "Did not finish." })])[0].state).toBe("resting");
  expect(lookout(run("Import", "waiting", { line: "Continues at 3:45 PM" }), run("Docs", "waiting", { line: "Waits for its limit to reset" }))).toEqual(["Import continues at 3:45 PM", "Docs waits for its limit to reset"]);
});

test("two of the same name are told apart by their project", () => {
  const reader = (key: string, project: string) => run(key, "ready", { name: "Second Reader", project });
  expect(lookout(reader("a", "harbor-api"), reader("b", "field-notes"), run("Import", "working")))
    .toEqual(["Second Reader in harbor-api is ready", "Second Reader in field-notes is ready", "Import is still working"]);
  // One that rests is not named here.
  expect(lookout(reader("a", "harbor-api"), { ...reader("b", "field-notes"), state: "resting" })).toEqual(["Second Reader is ready"]);
});

test("the Lookout has three lines and says how many more there are", () => {
  const [ask, done, busy] = (["needs_you", "ready", "working"] as const).map(state => (name: string) => run(name, state));
  expect(lookout(busy("a"), ask("b"), done("c"), ask("d"), busy("e"), done("f"), run("g", "waiting"), run("h", "resting")))
    .toEqual(["b needs you", "d needs you", "c is ready", "1 more is ready, 3 have not finished yet."]);
  expect(lookout(ask("a"), ask("b"), ask("c"), ask("d"), ask("e"), done("f"), done("g"), busy("h")).pop()).toBe("2 more need you, 2 are ready, 1 has not finished yet.");
  expect(lookout(done("a"), done("b"), done("c"))).toHaveLength(3);
  expect(report([ask("a"), ask("b"), ask("c"), ask("d")]).pop()).toEqual({ state: "resting", who: "", says: "1 more needs you.", key: null });
});

test("with nothing to tell, the Lookout says that in one line", () => {
  const nothing = [{ state: "resting", who: "", says: "Nothing needs you, and nothing is working.", key: null }];
  expect(report([])).toEqual(nothing);
  expect(report([run("Docs", "resting", { line: "Waits for a prompt" })])).toEqual(nothing);
});

test("the limits of a run are said in plain words", () => {
  const none = { hours: null, rounds: null, check: null, tellAgent: true };
  expect(limitWords(terminal(), NOW)).toBe("");
  // Without a number of their own, the app stops at ten.
  expect(limitWords(terminal({ limits: none }), NOW)).toBe("Keebye sends it 10 prompts at most.");
  expect(limitWords(terminal({ limits: { ...none, hours: 1, rounds: 1 } }), NOW)).toBe("Works for an hour at most. Keebye sends it one prompt at most.");
  expect(limitWords({ limits: { ...none, hours: 4, check: "npm test" }, endsAt: NOW }, NOW)).toBe(`Works until ${clock(NOW, NOW)}. Keebye sends it 10 prompts at most. When it has finished, Keebye runs npm test.`);
});
