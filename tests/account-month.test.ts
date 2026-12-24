// @vitest-environment jsdom
import { expect, test } from "vitest";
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
