// "The last 30 days" on the Account page. The numbers are those of Insights, so
// that both pages always agree.

import { invoke } from "@tauri-apps/api/core";
import { appName } from "./app-name";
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

export interface AppCount { name: string; count: number }
export interface Apps { total: number; apps: AppCount[] }

/** `history_list` never gives more at once. */
const PAGE = 500;
const MOST = 3;

/** Which apps the saved dictations went into, the most used first. Of their words nothing is kept. */
export async function countApps(): Promise<Apps> {
  const seen = new Set<number>(), apps = new Map<string, AppCount>();
  let total = 0;
  for (let offset = 0; ; offset += PAGE) {
    const page = await invoke<Array<{ id: number; text: string; target_bundle?: string | null }>>("history_list", { limit: PAGE, offset });
    for (const { id, text, target_bundle } of page) {
      // One saved meanwhile moves the last row of a page to the top of the next.
      if (seen.has(id) || text.startsWith("[command] ")) continue;
      seen.add(id);
      total++;
      const name = target_bundle ? appName(target_bundle) : "", key = name.toLowerCase();
      if (!name) continue;
      const app = apps.get(key) ?? { name, count: 0 };
      app.count++;
      apps.set(key, app);
    }
    if (page.length < PAGE) break;
  }
  return { total, apps: [...apps.values()].sort((a, b) => b.count - a.count).slice(0, MOST) };
}

export function shareText(count: number, total: number): string {
  const share = Math.round(100 * count / total);
  return share < 1 ? "<1%" : share > 99 && count < total ? ">99%" : `${share}%`;
}
