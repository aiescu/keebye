// Insights: "Your usage". Four totals and a 30-day activity heatmap, all
// counted on this device by `insights_stats`. The command may be missing on an
// older backend, so any failure empties the page quietly instead of erroring.

import { invoke } from "@tauri-apps/api/core";
import { countChange } from "./motion";

export interface InsightsDay { date: string; words: number; dictations: number }
export interface InsightsStats {
  words_total: number;
  dictations_total: number;
  wpm: number | null;
  streak_current: number;
  streak_longest: number;
  /** Up to 182 days, oldest first; `lastMonth` counts the last 30, as long as history keeps. */
  days: InsightsDay[];
}

const byId = (id: string) => document.getElementById(id)!;
const isCount = (value: unknown): value is number => typeof value === "number" && Number.isFinite(value) && value >= 0;
const DATE = /^(\d{4})-(\d{2})-(\d{2})$/;

/** The reply, if it is one this page can draw; otherwise null. */
export function readStats(value: unknown): InsightsStats | null {
  const stats = value as Partial<InsightsStats> | null;
  if (!stats || typeof stats !== "object") return null;
  if (![stats.words_total, stats.dictations_total, stats.streak_current, stats.streak_longest].every(isCount)) return null;
  if (stats.wpm !== null && !isCount(stats.wpm)) return null;
  if (!Array.isArray(stats.days)) return null;
  const days = stats.days.filter((day): day is InsightsDay => !!day && DATE.test(String(day.date)) && isCount(day.words) && isCount(day.dictations));
  return { ...(stats as InsightsStats), days };
}

/** 0 for a silent day, then 1 to 4 by share of the busiest day. */
export function heatLevel(words: number, max: number): number {
  if (words <= 0 || max <= 0) return 0;
  return Math.min(4, Math.max(1, Math.ceil((4 * words) / max)));
}

export const localDate = (iso: string): Date => {
  const [, y, m, d] = DATE.exec(iso)!;
  return new Date(Number(y), Number(m) - 1, Number(d));
};
const days = (n: number) => `${n.toLocaleString()} ${n === 1 ? "day" : "days"}`;

/** History keeps 30 days, so the heatmap shows no more than that. */
export const HEAT_DAYS = 30;

export interface Month {
  days: InsightsDay[];
  words: number;
  dictations: number;
  /** Days with a dictation, and how many of them in a row. */
  used: number;
  current: number;
  longest: number;
}

/**
 * The 30 days on the page and what they add up to. History is kept for 30
 * times 24 hours, so the totals of the reply also hold the rest of a 31st day.
 */
export function lastMonth(stats: InsightsStats): Month {
  const month: Month = { days: stats.days.slice(-HEAT_DAYS), words: 0, dictations: 0, used: 0, current: 0, longest: 0 };
  let run = 0;
  month.days.forEach((day, i) => {
    month.words += day.words;
    month.dictations += day.dictations;
    if (day.dictations) month.used++;
    run = day.dictations ? run + 1 : 0;
    month.longest = Math.max(month.longest, run);
    // A silent today does not end a streak before the day is over.
    if (run || i < month.days.length - 1) month.current = run;
  });
  return month;
}

function renderHeatmap(list: InsightsDay[]): void {
  const grid = byId("insights-heatmap");
  const months = byId("insights-months");
  if (list.length === 0) { grid.replaceChildren(); months.replaceChildren(); return; }
  const max = Math.max(0, ...list.map(day => day.words));
  const now = new Date();
  const today = `${now.getFullYear()}-${String(now.getMonth() + 1).padStart(2, "0")}-${String(now.getDate()).padStart(2, "0")}`;
  // Monday-first rows: pad the first column up to the first day's weekday.
  const pad = (localDate(list[0].date).getDay() + 6) % 7;
  const cells: HTMLElement[] = [];
  for (let i = 0; i < pad; i++) {
    const blank = document.createElement("span");
    blank.className = "heat-pad";
    blank.setAttribute("aria-hidden", "true");
    cells.push(blank);
  }
  const dayFormat = new Intl.DateTimeFormat(undefined, { weekday: "short", month: "short", day: "numeric" });
  const monthFormat = new Intl.DateTimeFormat(undefined, { month: "short" });
  const labels: HTMLElement[] = [];
  let lastLabelColumn = -3;
  list.forEach((day, index) => {
    const date = localDate(day.date);
    const cell = document.createElement("span");
    cell.className = "heat-cell";
    cell.dataset.level = String(heatLevel(day.words, max));
    if (day.date === today) cell.dataset.today = "true";
    const when = dayFormat.format(date);
    cell.title = `${when}: ${day.words.toLocaleString()} ${day.words === 1 ? "word" : "words"}, ${day.dictations.toLocaleString()} ${day.dictations === 1 ? "dictation" : "dictations"}`;
    cell.setAttribute("role", "listitem");
    cell.setAttribute("aria-label", cell.title);
    cells.push(cell);
    const column = Math.floor((pad + index) / 7);
    // The first column is labelled only when its month runs long enough to read.
    if (date.getDate() === 1 && labels.length === 1 && labels[0].dataset.first && column - lastLabelColumn < 3) { labels.pop(); lastLabelColumn = -3; }
    if ((date.getDate() === 1 || index === 0) && column - lastLabelColumn >= 3) {
      const label = document.createElement("span");
      label.textContent = monthFormat.format(date);
      label.style.gridColumn = String(column + 1);
      if (index === 0) label.dataset.first = "true";
      labels.push(label);
      lastLabelColumn = column;
    }
  });
  const columns = Math.ceil((pad + list.length) / 7);
  grid.style.setProperty("--weeks", String(columns));
  months.style.setProperty("--weeks", String(columns));
  grid.replaceChildren(...cells);
  months.replaceChildren(...labels);
}

/** Draw the stats, or the quiet empty state while there is nothing to count. */
export function renderInsights(stats: InsightsStats | null): void {
  const empty = !stats?.dictations_total;
  byId("insights-body").hidden = empty;
  byId("insights-empty").hidden = !empty;
  if (!stats || empty) { renderHeatmap([]); return; }
  const month = lastMonth(stats);
  countChange(byId("insights-words"), month.words);
  countChange(byId("insights-wpm"), stats.wpm === null ? null : Math.round(stats.wpm));
  countChange(byId("insights-dictations"), month.dictations);
  countChange(byId("insights-streak"), month.current, days);
  byId("insights-streak-longest").textContent = `Longest: ${days(month.longest)}`;
  renderHeatmap(month.days);
}

/** Why there is nothing to count: History cannot be opened, is off, or has saved nothing yet. */
async function emptyNote(): Promise<string> {
  const history = await invoke<{ problem?: string | null; recording_enabled?: boolean } | null>("history_stats").catch(() => null);
  if (history?.problem) return history.problem;
  if (history?.recording_enabled === false) return "History is paused. Turn on “Save dictation history” in Settings to see your stats here.";
  return "Your stats appear here once History has saved a dictation on this device.";
}

let generation = 0;
/** Read `insights_stats`; a newer read always wins over an older one. */
export async function refreshInsights(): Promise<void> {
  const request = ++generation;
  let stats: InsightsStats | null = null;
  try { stats = readStats(await invoke<unknown>("insights_stats")); }
  catch { stats = null; }
  const note = stats?.dictations_total ? null : await emptyNote();
  if (request !== generation) return;
  if (note) byId("insights-empty").textContent = note;
  renderInsights(stats);
}
