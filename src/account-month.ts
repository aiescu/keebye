// "The last 30 days" on the Account page. The numbers are those of Insights, so
// that both pages always agree.

import { invoke } from "@tauri-apps/api/core";
import type { HistoryState } from "./account";
import { write } from "./activation";
import { appLabel } from "./app-icons";
import { appCounted } from "./app-name";
import { formatSaved, savedMinutes, TYPING_WPM } from "./dashboard";
import { lastMonth, localDate, type InsightsStats } from "./insights";

/** What the page says of a month besides its words, which stand on the card. */
export interface MonthNumbers {
  dictations: number;
  /** Minutes, or null while no pace is known. */
  saved: number | null;
  /** Days with a dictation, and the most of them in a row. */
  used: number;
  longest: number;
  best: { date: Date; words: number } | null;
}

export function monthOf(stats: InsightsStats): MonthNumbers {
  const { days, words, dictations, used, longest } = lastMonth(stats);
  const best = days.reduce((most, day) => day.words > most.words ? day : most, { date: "", words: 0 });
  return {
    dictations, used, longest,
    saved: savedMinutes(words, stats.wpm ? Math.round(stats.wpm) : null),
    best: best.words ? { date: localDate(best.date), words: best.words } : null,
  };
}

export interface AppCount { name: string; count: number }
export interface Apps { total: number; apps: AppCount[] }

interface Row { id: number; created_at: number; text: string; target_bundle?: string | null }
/** `history_list` never gives more at once. */
const PAGE = 500;
/** More than anyone dictates between two counts. */
const NEWEST = 20;
const MOST = 3;

/**
 * Which apps the dictations of the month went into, the most used first. A very
 * full month is long to read, so the counter keeps when each one was and where
 * it went, never its words, and later reads only what is new.
 */
export function appCounter(): (stats: InsightsStats, again?: boolean) => Promise<Apps> {
  let kept = new Map<number, { at: number; command: boolean; bundle: string }>();
  const read = async (from: number, before: typeof kept): Promise<typeof kept> => {
    const found: typeof kept = new Map(), limit = before.size ? NEWEST : PAGE;
    for (let offset = 0; ; offset += limit) {
      const page = await invoke<Row[]>("history_list", { limit, offset });
      // One saved meanwhile moves the last row of a page to the top of the next.
      for (const row of page) found.set(row.id, { at: row.created_at, command: row.text.startsWith("[command] "), bundle: row.target_bundle ?? "" });
      if (page.length < limit || page.some(row => before.has(row.id) || row.created_at < from)) break;
    }
    return new Map([...found, ...before].filter(([, { at }]) => !(at < from)));
  };
  const dictations = () => [...kept.values()].filter(({ command }) => !command);
  return async (stats, again = false) => {
    const month = lastMonth(stats), from = localDate(month.days[0].date).getTime(), before = again ? new Map() : kept;
    kept = await read(from, before);
    // The numbers know how many there are. If they do not agree, one was deleted.
    if (before.size && dictations().length !== month.dictations) kept = await read(from, new Map());
    const apps = new Map<string, AppCount & { full: string }>();
    for (const { bundle } of dictations()) {
      const { key, ...called } = appCounted(bundle);
      if (!key) continue;
      const app = apps.get(key) ?? { ...called, count: 0 };
      app.count++;
      apps.set(key, app);
    }
    const most = [...apps.values()].sort((a, b) => b.count - a.count).slice(0, MOST);
    const shared = (name: string) => most.filter(app => app.name === name).length > 1;
    return { total: dictations().length, apps: most.map(({ name, full, count }) => ({ name: shared(name) ? full : name, count })) };
  };
}

export function shareText(count: number, total: number): string {
  const share = Math.round(100 * count / total);
  return share < 1 ? "<1%" : share > 99 && count < total ? ">99%" : `${share}%`;
}

const byId = (id: string) => document.getElementById(id)!;
export const plural = (count: number, one: string) => `${count.toLocaleString()} ${count === 1 ? one : one + "s"}`;

function appRow({ name, count }: AppCount, total: number): HTMLLIElement {
  const row = document.createElement("li");
  row.dataset.hover = `${count.toLocaleString()} of ${plural(total, "dictation")} went into ${name}`;
  const icon = appLabel(name);
  icon.className = "recent-app";
  icon.lastChild!.remove();
  if (!icon.firstChild) icon.dataset.initial = Array.from(name)[0].toLocaleUpperCase();
  const label = document.createElement("span");
  label.className = "month-app";
  label.textContent = name;
  const line = document.createElement("span");
  line.className = "month-line";
  line.style.setProperty("--share", String(count / total));
  const share = document.createElement("strong");
  share.textContent = shareText(count, total);
  row.append(icon, label, share, line);
  return row;
}

/** Fewer say nothing about anyone. */
const ENOUGH = 10;
export const enough = (stats: InsightsStats | null) => !!stats && lastMonth(stats).dictations >= ENOUGH;

const show = (id: string, visible: boolean) => { byId(id).hidden = !visible; };
const only = (numbers: boolean) => {
  show("month-start", !numbers);
  for (const id of ["month-stats", "month-insights", "month-apps", "month-note"]) show(id, numbers);
};

/** Without a history nothing is counted, and only its settings can change that. */
export const uncounted = (history: HistoryState | null) => !!history?.problem || history?.recording_enabled === false;

/** What the page says while there is little or nothing to count. */
export function renderStart(dictations: number, history: HistoryState | null): void {
  only(false);
  const [title, text] = history?.problem ? ["Keebye could not open your saved history", "Nothing was deleted, but new dictations are not saved. The settings say what to do."]
    : uncounted(history) ? ["Time saved, days in use and your apps", "You see them here once dictation history is on."]
    : [dictations ? `${plural(dictations, "dictation")} so far` : "No dictations yet",
      `${dictations ? "With a few more" : "Once there are some"}, you see here how much time you save and which apps you talk into.`];
  write(byId("month-start-count"), title);
  write(byId("month-start-text"), text);
  show("month-test", !uncounted(history));
  show("month-history", uncounted(history));
}

/** The list of the apps, or its place while nobody has counted them yet. */
function renderApps(apps: Apps | null | undefined): void {
  const list = byId("month-apps"), drawn = apps === undefined ? "counting" : JSON.stringify(apps);
  list.hidden = apps === null || apps?.apps.length === 0;
  if (list.dataset.drawn === drawn) return;
  list.dataset.drawn = drawn;
  list.removeAttribute("aria-busy");
  if (apps === undefined) {
    const place = document.createElement("li");
    place.className = "month-wait";
    place.textContent = "Counting your apps…";
    list.setAttribute("aria-busy", "true");
    list.replaceChildren(place);
  } else list.replaceChildren(...(apps?.apps ?? []).map(app => appRow(app, apps!.total)));
}

/** What the page says about a month with enough dictations in it. Its apps take longer than its numbers and are undefined until they are counted. */
export function renderMonth(stats: InsightsStats, apps: Apps | null | undefined): void {
  only(true);
  const { dictations, saved, used, longest, best } = monthOf(stats);
  write(byId("month-dictations"), dictations.toLocaleString());
  write(byId("month-saved"), saved === null ? "" : formatSaved(saved));
  write(byId("month-days"), used.toLocaleString());
  const savedStat = byId("month-saved").parentElement!;
  savedStat.hidden = saved === null;
  const than = `compared with typing ${TYPING_WPM} words per minute`;
  savedStat.dataset.hover = than[0].toUpperCase() + than.slice(1);
  write(byId("month-saved-than"), ` ${than}`);
  renderApps(apps);
  const day = best && new Intl.DateTimeFormat(undefined, { weekday: "long", month: "long", day: "numeric" }).format(best.date);
  write(byId("month-note"), [!byId("month-apps").hidden && "Share of your dictations by app.", day && `Best day: ${day}, with ${plural(best.words, "word")}.`, longest > 1 && `Longest streak: ${plural(longest, "day")}.`].filter(Boolean).join(" "));
}
