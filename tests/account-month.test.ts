// @vitest-environment jsdom
import { afterEach, expect, test, vi } from "vitest";
import { appCounter, monthOf, shareText } from "../src/account-month";
import { savedMinutes, todayStats } from "../src/dashboard";
import type { InsightsStats } from "../src/insights";

const ipc = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: ipc.invoke }));

const NOW = new Date(2026, 11, 23, 12);
afterEach(() => vi.resetAllMocks());
const stats = (more: Partial<InsightsStats> = {}): InsightsStats =>
  ({ words_total: 0, dictations_total: 0, wpm: 150, streak_current: 0, streak_longest: 0, days: [], ...more });

test("a day and a month measure the time saved the same way", () => {
  expect(savedMinutes(6000, 150)).toBe(110);
  expect(savedMinutes(6000, null)).toBeNull();
  // Whoever speaks slower than one types has saved nothing, not less than nothing.
  expect(savedMinutes(6000, 30)).toBe(0);
  const day = stats({ days: [{ date: "2026-12-23", words: 6000, dictations: 40 }] });
  expect(todayStats(day, [], NOW).savedMinutes).toBe(savedMinutes(6000, 150));
});

const counted = (words: number[]) => words.map((count, i) => ({ date: `2026-${i < 8 ? "11" : "12"}-${String(i < 8 ? i + 23 : i - 7).padStart(2, "0")}`, words: count, dictations: count ? 2 : 0 }));

test("the month says what Insights says: its days, dictations and streak, and its pace for the time saved", () => {
  // The totals of the reply also hold the rest of a 31st day. The page does not.
  const month = monthOf(stats({ words_total: 6000, dictations_total: 212, wpm: 149.6, streak_current: 9, streak_longest: 16, days: counted([0, 40, 0, 643, 12]) }));
  expect(month).toEqual({ dictations: 6, saved: savedMinutes(695, 150), used: 3, longest: 2, best: { date: new Date(2026, 10, 26), words: 643 } });
});

test("only the last 30 days count, and a month of silence has no best day", () => {
  const long = monthOf(stats({ days: [{ date: "2026-01-02", words: 9999, dictations: 90 }, ...counted(Array(30).fill(5))] }));
  expect([long.used, long.longest, long.dictations]).toEqual([30, 30, 60]);
  expect(long.best!.words).toBe(5);
  expect(monthOf(stats({ wpm: null, days: counted(Array(30).fill(0)) }))).toEqual({ dictations: 0, saved: null, used: 0, longest: 0, best: null });
});

/** Saved dictations, the newest first, one a minute. */
const said = (...bundles: Array<string | null>) => bundles.map((target_bundle, i) => ({ id: 1000 - i, created_at: NOW.getTime() - i * 60_000, text: "Good morning", target_bundle }));
const countApps = (month: InsightsStats) => appCounter()(month);
const THIRTY = stats({ days: counted(Array(30).fill(5)) });

test("the apps are counted by the name people know, over every page of history", async () => {
  const rows = [
    ...said(...Array(300).fill("com.tinyspeck.slackmacgap"), ...Array(200).fill("com.apple.mail"), ...Array(99).fill("com.openai.chat"), "com.openai.codex", null, "com.apple.Safari"),
    { id: 1, created_at: NOW.getTime() - 36e5 * 11, text: "[command] send", target_bundle: "com.apple.Safari" },
  ];
  ipc.invoke.mockImplementation(async (_: string, { limit, offset }: { limit: number; offset: number }) => rows.slice(offset, offset + limit));
  // A spoken command is no dictation, here as in Insights. An unknown app still counts in the whole.
  expect(await countApps(THIRTY)).toEqual({ total: 602, apps: [{ name: "Slack", count: 300 }, { name: "Mail", count: 200 }, { name: "ChatGPT", count: 100 }] });
  expect(ipc.invoke.mock.calls).toEqual([["history_list", { limit: 500, offset: 0 }], ["history_list", { limit: 500, offset: 500 }]]);
});

test("only dictations of the 30 days on the page are counted, and none after them is read", async () => {
  // Counted days begin at midnight. The reply of the list goes back to this hour, 30 days ago.
  const rows = [...said(...Array(499).fill("com.apple.mail")), ...Array.from({ length: 600 }, (_, i) => ({ id: 400 - i, created_at: new Date(2026, 10, 24).getTime() - i, text: "Good morning", target_bundle: "com.apple.notes" }))];
  rows[499].created_at = new Date(2026, 10, 24).getTime();
  ipc.invoke.mockImplementation(async (_: string, { limit, offset }: { limit: number; offset: number }) => rows.slice(offset, offset + limit));
  const month = stats({ days: counted(Array(31).fill(5)) });
  expect(await countApps(month)).toEqual({ total: 500, apps: [{ name: "Mail", count: 499 }, { name: "Notes", count: 1 }] });
  expect(ipc.invoke).toHaveBeenCalledTimes(2);
});

test("a new dictation is added without reading the month again, unless something is missing from it", async () => {
  let rows = said(...Array(1300).fill("com.apple.mail"));
  ipc.invoke.mockImplementation(async (_: string, { limit, offset }: { limit: number; offset: number }) => rows.slice(offset, offset + limit));
  const reads = () => ipc.invoke.mock.calls.splice(0).map(([, { limit, offset }]) => `${limit} from ${offset}`);
  /** What Insights counts: it knows how many there should be. */
  const month = () => { const days = counted(Array(30).fill(5)); days[29].dictations = rows.length - 58; return stats({ days }); };
  const count = appCounter();
  expect((await count(month())).total).toBe(1300);
  expect(reads()).toEqual(["500 from 0", "500 from 500", "500 from 1000"]);
  rows = [{ id: 2001, created_at: NOW.getTime() + 2, text: "New", target_bundle: "com.apple.notes" }, { id: 2000, created_at: NOW.getTime() + 1, text: "[command] send", target_bundle: "com.apple.notes" }, ...rows];
  const day = month(); day.days[29].dictations--;
  expect(await count(day)).toEqual({ total: 1301, apps: [{ name: "Mail", count: 1300 }, { name: "Notes", count: 1 }] });
  expect(reads()).toEqual(["20 from 0"]);
  // One was deleted, and nobody says which.
  rows = said(...Array(1299).fill("com.apple.mail"));
  expect(await count(month())).toEqual({ total: 1299, apps: [{ name: "Mail", count: 1299 }] });
  expect(reads()).toEqual(["20 from 0", "500 from 0", "500 from 500", "500 from 1000"]);
  // Whoever opens the page gets a new count in any case.
  await count(month(), true);
  expect(reads()).toEqual(["500 from 0", "500 from 500", "500 from 1000"]);
});

test("an app is never given a name that says nothing, and two apps are never counted as one", async () => {
  const list = async (...bundles: string[]) => {
    const rows = said(...bundles);
    ipc.invoke.mockImplementation(async (_: string, { limit, offset }: { limit: number; offset: number }) => rows.slice(offset, offset + limit));
    return (await countApps(THIRTY)).apps.map(({ name, count }) => `${name} ${count}`);
  };
  // The last word of an id can be "Mac" or "Client". Then the id itself is better than a wrong name.
  expect(await list("com.postmanlabs.mac", "com.postmanlabs.mac", "com.postmanlabs.mac", "ai.perplexity.mac", "ai.perplexity.mac", "com.spotify.client")).toEqual(["com.postmanlabs.mac 3", "ai.perplexity.mac 2", "com.spotify.client 1"]);
  // A page that Chrome keeps as an app is Chrome.
  expect(await list("com.google.Chrome.app.fmgjjmmmlfnkbppncabfkddbjimcfncm", "com.google.Chrome", "com.linear.Linear")).toEqual(["Chrome 2", "Linear 1"]);
  // Two different apps with the same last word stay two, and one can tell them apart.
  expect(await list("com.apple.notes", "com.apple.notes", "org.example.Notes")).toEqual(["Notes 2", "org.example.Notes 1"]);
});

test("a dictation saved between two pages is not counted twice, and Windows may write a name in two ways", async () => {
  const rows = said(...Array(501).fill("C:\\Apps\\slack.exe"), "Slack.EXE");
  let calls = 0;
  ipc.invoke.mockImplementation(async (_: string, { limit, offset }: { limit: number; offset: number }) => {
    const now = calls++ ? [{ id: 2000, created_at: NOW.getTime() + 1, text: "New", target_bundle: null }, ...rows] : rows;
    return now.slice(offset, offset + limit);
  });
  expect(await countApps(THIRTY)).toEqual({ total: 502, apps: [{ name: "slack", count: 502 }] });
});

test("a share is never rounded to nothing or to all", () => {
  expect([shareText(1, 3), shareText(3, 3), shareText(1, 900), shareText(899, 900)]).toEqual(["33%", "100%", "<1%", ">99%"]);
});
