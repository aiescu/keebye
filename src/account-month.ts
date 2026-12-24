// "The last 30 days" on the Account page. The numbers are those of Insights, so
// that both pages always agree.

import { savedMinutes } from "./dashboard";
import { HEAT_DAYS, localDate, type InsightsStats } from "./insights";

export interface Month {
  dictations: number;
  /** Minutes, or null while no pace is known. */
  saved: number | null;
  /** Days with a dictation. */
  days: number;
  /** The most of them in a row. */
  longest: number;
  best: { date: Date; words: number } | null;
}

export function monthOf(stats: InsightsStats): Month {
  const days = stats.days.slice(-HEAT_DAYS);
  const best = days.reduce((most, day) => day.words > most.words ? day : most, { date: "", words: 0 });
  return {
    dictations: stats.dictations_total,
    saved: savedMinutes(stats.words_total, stats.wpm ? Math.round(stats.wpm) : null),
    days: days.filter(day => day.dictations > 0).length,
    longest: stats.streak_longest,
    best: best.words ? { date: localDate(best.date), words: best.words } : null,
  };
}
