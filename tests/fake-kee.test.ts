// The fake app behind the page tests may not be kinder than the app. It goes
// through the courses that the app has written down, and has to say the same.
import { expect, test } from "vitest";
import type { ChatNews } from "../src/chat-calls";
import { FakeKee } from "./fake-kee";
import { deeds, NAMES, type Heard } from "./kee-courses";

/** The time and the running numbers belong to the computer on which it was written down. */
const same = (value: unknown): unknown => JSON.parse(JSON.stringify(value ?? null, (key, one) =>
  key === "at" || key === "updatedAt" || key === "retryAt" && one ? "then" : typeof one === "string" ? one.replace(/^c-[\w-]+$/, "c").replace(/\d{1,2}:\d\d/g, "0:00") : one));

for (const name of NAMES) test(`the fake app says in the course "${name}" what the app says`, () => {
  let heard: Heard[] = [], id = "";
  const kee = new FakeKee((event, payload) => heard.push(structuredClone({ event, payload: payload ?? null }) as Heard), () => Date.UTC(2030, 2, 17, 16, 46, 40), () => [{ id: "/Users/ana/site", name: "site", detail: "/Users/ana/site", git: true }]);
  for (const [at, { heard: then, asked }] of deeds(name).entries()) {
    heard = [];
    let answer: unknown;
    if (!asked) {
      // What the agent does stands in the course. What Keebye makes of it is up to the fake.
      const { payload } = then[0] as { payload: ChatNews | null };
      if (payload?.row.state === "limit") kee.limit(id);
      else if (payload) kee.does(id, payload.items, { state: payload.row.state, line: payload.row.line });
      else if (kee.setup.blocked) kee.signsIn(); else kee.signsOut();
    } else if (asked.call === "agent_setup") {
      if (asked.answer.blocked?.why !== "signedOut") kee.setup.blocked = asked.answer.blocked;
      answer = kee.invoke("agent_setup", {});
    } else {
      try { answer = structuredClone(kee.invoke(asked.call, asked.with.id ? { ...asked.with, id } : asked.with)); } catch (error) { answer = error; }
      if (asked.call === "agent_send" && !id) id = (answer as { id: string }).id;
    }
    expect(same(heard), `step ${at}: what the page hears`).toEqual(same(then));
    if (asked) expect(same(answer), `step ${at}: the answer to ${asked.call}`).toEqual(same(asked.answer ?? asked.error));
  }
});
