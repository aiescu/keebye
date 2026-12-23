import { expect, test } from "vitest";
import { crewFrom, doers, type CrewAnswer } from "../src/crew";

const reader: CrewAnswer = { id: "reader", name: "Second Reader", ownName: null, line: "Reads what is done.", agents: ["claude", "codex"], onlyReads: true, instructions: "# Second Reader\n", note: "" };

test("without an answer of the app the five are there in their order, and nobody can be started", () => {
  const crew = crewFrom(null);
  expect(crew.map(one => one.name)).toEqual(["Lookout", "Second Reader", "Planner", "Designer", "Writer"]);
  expect(crew.flatMap(one => doers(one, { claude: true, codex: true, blocked: null }))).toEqual([]);
});

test("the app says who can be started and what a person has called it", () => {
  const crew = crewFrom([{ ...reader, ownName: "Ada" }]);
  expect(crew[1]).toMatchObject({ id: "reader", name: "Ada", job: "Reads what is done", agents: ["claude", "codex"], onlyReads: true });
  // One it does not name stays as it is.
  expect(crew[2]).toMatchObject({ name: "Planner", agents: [] });
});

test("only an agent on this computer can do its job, and only while something may open", () => {
  const [, second] = crewFrom([reader]);
  expect(doers(second, { claude: false, codex: true, blocked: null })).toEqual(["codex"]);
  expect(doers(second, { claude: true, codex: true, blocked: "Terminals need Keebye Pro." })).toEqual([]);
});
