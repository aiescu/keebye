// @vitest-environment jsdom
import { expect, test } from "vitest";
import { monthOf } from "../src/account-month";
import { savedMinutes, todayStats } from "../src/dashboard";
import type { InsightsStats } from "../src/insights";

const NOW = new Date(2026, 11, 23, 12);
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

test("the month says what Insights says: its dictations and streak, its pace for the time saved, its days", () => {
  const month = monthOf(stats({ words_total: 6000, dictations_total: 212, wpm: 149.6, streak_current: 2, streak_longest: 16, days: counted([0, 40, 0, 643, 12]) }));
  expect(month).toEqual({ dictations: 212, saved: savedMinutes(6000, 150), days: 3, longest: 16, best: { date: new Date(2026, 10, 26), words: 643 } });
});

test("only the last 30 days count, and a month of silence has no best day", () => {
  const long = monthOf(stats({ days: [{ date: "2026-01-02", words: 9999, dictations: 90 }, ...counted(Array(30).fill(5))] }));
  expect(long.days).toBe(30);
  expect(long.best!.words).toBe(5);
  expect(monthOf(stats({ wpm: null, days: counted(Array(30).fill(0)) }))).toEqual({ dictations: 0, saved: null, days: 0, longest: 0, best: null });
});
