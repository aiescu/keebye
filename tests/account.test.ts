// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { createAccount, checkedWords, dictionaryWords, keptWords, offlineWords, passWords, planFromAuth, readPlan, wordsText, type AccountAuth, type AccountPlan } from "../src/account";
import { refreshInsights, type InsightsStats } from "../src/insights";

const ipc = vi.hoisted(() => ({ invoke: vi.fn(), emit: vi.fn(), listen: vi.fn(), openUrl: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: ipc.invoke }));
vi.mock("@tauri-apps/api/event", () => ({ emit: ipc.emit, listen: ipc.listen }));

vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: ipc.openUrl }));

const DAY = 86_400_000;
const NOW = new Date(2026, 11, 23, 12).getTime();
const day = (ms: number) => new Intl.DateTimeFormat(undefined, { day: "numeric", month: "long", year: "numeric" }).format(ms);
const plan = (more: Partial<AccountPlan> = {}): AccountPlan => ({
  plan: "yearly", status: "active", action: "manage", check: "fine", date_ms: NOW + 81 * DAY, price: { amount: 159.99, currency: "USD" },
  pro_until_ms: NOW + 7 * DAY, verified_at_ms: NOW, signed_in_until_ms: NOW + 6 * DAY, details_from_ms: NOW, answered: true, ...more,
});
const time = (ms: number) => new Intl.DateTimeFormat(undefined, { hour: "numeric", minute: "2-digit" }).format(ms);
const free = (more: Partial<AccountPlan> = {}) => plan({ plan: "free", action: "upgrade", date_ms: null, price: null, pro_until_ms: null, ...more });

test.each<[string, AccountPlan, string, string, RegExp]>([
  ["free", free(), "Free", "No end date", /without a monthly limit/],
  ["monthly", plan({ plan: "monthly", price: { amount: 19.99, currency: "USD" } }), "Pro monthly", `Renews on|${day(NOW + 81 * DAY)}`, /19\.99 a month$/],
  ["yearly", plan(), "Pro yearly", `Renews on|${day(NOW + 81 * DAY)}`, /159\.99 a year$/],
  ["a price without cents", plan({ price: { amount: 2500, currency: "JPY" } }), "Pro yearly", `Renews on|${day(NOW + 81 * DAY)}`, /2.500 a year$/],
  ["lifetime", plan({ plan: "lifetime", date_ms: null }), "Lifetime", "No end date", /159\.99, paid once$/],
  ["ends", plan({ status: "ends" }), "Pro yearly", `Ends on|${day(NOW + 81 * DAY)}`, /Then you are on Free/],
  ["ends, day unknown", plan({ status: "ends", date_ms: null }), "Pro yearly", "Ending soon", /Then you are on Free/],
  ["trial", plan({ status: "trial" }), "Pro yearly", `First payment on|${day(NOW + 81 * DAY)}`, /a year$/],
  ["payment due", free({ plan: "pro", status: "payment_due", action: "update_payment" }), "Pro", "Payment due", /Pro is paused/],
  ["payment due, still usable", plan({ status: "payment_due", action: "update_payment" }), "Pro yearly", "Payment due", /did not go through\.$/],
  ["check overdue", plan({ status: "paused", action: "check_plan", check: "needed" }), "Pro yearly", "Check needed", /Free dictation works/],
  ["nothing but Pro is known", plan({ plan: "pro", date_ms: null, price: null }), "Pro", "Active", /^$/],
  ["signed out", free({ plan: "signed_out", action: "sign_in" }), "Signed out", "Sign in to dictate", /still on this computer/],
])("the pass answers what and until when: %s", (_, state, title, until, more) => {
  const words = passWords(state);
  expect([words.title, [words.when, words.until].filter(Boolean).join("|")]).toEqual([title, until]);
  expect(words.more).toMatch(more);
  expect(Object.values(words).join(" ")).not.toMatch(/undefined|NaN|null|!|—/);
});

test("without an answer of the service the page says which details are missing or old", () => {
  expect(passWords(plan()).note).toBe("");
  expect(passWords(plan({ answered: null, details_from_ms: null })).note).toBe("");
  expect(passWords(plan({ answered: false, details_from_ms: null, date_ms: null, price: null })).note).toBe("Price and next date appear once Keebye reaches its server.");
  expect(passWords(plan({ answered: false, details_from_ms: NOW - 3 * DAY })).note).toBe(`Keebye could not reach its server. The plan above is as it was on ${day(NOW - 3 * DAY)}.`);
  // It names nothing that is not on the card: Lifetime has no date, and a plan that ends shows no price.
  for (const more of [{ plan: "lifetime", date_ms: null }, { status: "ends" }, { status: "trial" }] as const) {
    expect(passWords(plan({ answered: false, details_from_ms: NOW - 3 * DAY, ...more })).note).toMatch(/^Keebye could not reach its server\. The plan above is as it was on /);
  }
  // Pro is about to pause: the line for offline use says so, and an old price can wait.
  expect(passWords(plan({ answered: false, check: "soon" })).note).toBe("");
  // Free has neither a price nor a date to wait for.
  expect(passWords(free({ answered: false })).note).toBe("");
});

test("one line says how long it works offline, by the clock that ends first", () => {
  const on = (ms: number) => new Intl.DateTimeFormat(undefined, { day: "numeric", month: "long" }).format(ms);
  expect(offlineWords(plan({ signed_in_until_ms: NOW + 9 * DAY }), NOW)).toBe(`Pro works offline until ${on(NOW + 7 * DAY)}.`);
  expect(offlineWords(plan({ signed_in_until_ms: null }), NOW)).toBe(`Pro works offline until ${on(NOW + 7 * DAY)}.`);
  expect(offlineWords(plan({ check: "soon", signed_in_until_ms: NOW + 9 * DAY }), NOW)).toMatch(/^Connect to the internet before .* to keep Pro\.$/);
  // Without a sign-in nothing works, dictation neither.
  for (const until of [NOW + 6 * DAY, NOW + 7 * DAY]) {
    expect(offlineWords(plan({ signed_in_until_ms: until }), NOW)).toBe(`Dictation and Pro work offline until ${on(until)}.`);
  }
  expect(offlineWords(plan({ check: "soon" }), NOW)).toMatch(/^Connect to the internet before .* to stay signed in\.$/);
  // The card itself says that Pro is paused.
  for (const state of [free(), plan({ check: "needed", status: "paused", action: "check_plan" }), plan({ pro_until_ms: null })]) {
    expect(offlineWords(state, NOW)).toBe(`Dictation works offline until ${on(NOW + 6 * DAY)}.`);
  }
  expect(offlineWords(plan({ pro_until_ms: null, signed_in_until_ms: null }), NOW)).toBe("");
  expect(offlineWords(free({ plan: "signed_out", action: "sign_in" }), NOW)).toBe("");
});

test("the line for offline use names no day that has passed", () => {
  // A sign-in counts until the next start of Keebye, also when it ran out before.
  const over = { signed_in_until_ms: NOW - DAY };
  for (const state of [free(over), plan(over), plan({ ...over, check: "soon" }), plan({ ...over, check: "needed", status: "paused", action: "check_plan", pro_until_ms: NOW - 2 * DAY })]) {
    expect(offlineWords(state, NOW)).toBe("Your sign-in has run out. Dictation works until you quit Keebye, then you need the internet to sign in.");
  }
  // The window was open while the check of Pro ran out.
  expect(offlineWords(plan({ pro_until_ms: NOW - DAY }), NOW)).toMatch(/^Dictation works offline until /);
});

test("under it stands when the plan was checked, and that nobody has to do it", () => {
  const near = (ms: number) => new Intl.DateTimeFormat(undefined, { day: "numeric", month: "long" }).format(ms);
  const self = "Keebye does this by itself while you are online.";
  expect(checkedWords(plan(), NOW)).toBe(`Checked today at ${time(NOW)}. ${self}`);
  expect(checkedWords(plan({ verified_at_ms: NOW - 2 * DAY }), NOW)).toBe(`Checked on ${near(NOW - 2 * DAY)}. ${self}`);
  // What is missing on the card is more important than when that was.
  expect(checkedWords(plan({ answered: false, details_from_ms: NOW - 3 * DAY }), NOW)).toBe(passWords(plan({ answered: false, details_from_ms: NOW - 3 * DAY })).note);
  for (const state of [free(), plan({ verified_at_ms: null }), plan({ status: "paused", check: "needed", action: "check_plan" })]) {
    expect(checkedWords(state, NOW)).toBe("Your sign-in renews itself while you are online.");
  }
});

test("one line says what is kept on this computer and what is not, as far as it is true", () => {
  const online = "Your name, email and plan are kept online.";
  expect(keptWords(plan(), { recording_enabled: true, problem: null })).toBe(`Your dictations for 30 days, your dictionary and your chats with Kee. ${online}`);
  // Kee needs Pro.
  expect(keptWords(free(), { recording_enabled: true, problem: null })).toBe(`Your dictations for 30 days and your dictionary. ${online}`);
  expect(keptWords(free(), null)).toBe(`Your dictations for 30 days and your dictionary. ${online}`);
  expect(keptWords(plan(), { recording_enabled: false, problem: null })).toBe(`Your dictionary and your chats with Kee, but no new dictations. ${online}`);
  expect(keptWords(free(), { recording_enabled: false, problem: null })).toBe(`Your dictionary, but no new dictations. ${online}`);
  // Chats and runs stay when Pro ends.
  expect(keptWords(free(), { recording_enabled: true, problem: null, chats: true, runs: true })).toBe(`Your dictations for 30 days, your dictionary, your chats with Kee and your list of open runs. ${online}`);
  expect(keptWords(free(), { recording_enabled: false, problem: null, chats: true, runs: false })).toBe(`Your dictionary and your chats with Kee, but no new dictations. ${online}`);
  expect(keptWords(plan(), { recording_enabled: true, problem: null, chats: false, runs: true })).toBe(`Your dictations for 30 days, your dictionary, your chats with Kee and your list of open runs. ${online}`);
  // Switching history off deletes nothing.
  expect(keptWords(plan(), { recording_enabled: false, problem: null }, true)).toBe(`Your dictionary, your chats with Kee and your earlier dictations until they are 30 days old, but no new ones. ${online}`);
  expect(keptWords(free(), { recording_enabled: false, problem: null }, true)).toBe(`Your dictionary and your earlier dictations until they are 30 days old, but no new ones. ${online}`);
  expect(keptWords(plan(), { recording_enabled: true, problem: "The key is gone." })).toBe(`Your dictionary, and the file with your dictations and chats, which Keebye cannot open now. ${online}`);
  expect(keptWords(free(), { recording_enabled: false, problem: "The key is gone." })).toBe(`Your dictionary, and the file with your dictations, which Keebye cannot open now. ${online}`);
});

test("the dictionary is told in numbers, and an empty one says what it is for", () => {
  const pairs = (count: number) => Array.from({ length: count }, (_, i): [string, string] => [`heard ${i}`, `written ${i}`]);
  const words = (replacements: number, snippets: number) => dictionaryWords({ dictionary: pairs(replacements), voice_snippets: pairs(snippets) });
  expect(words(12, 3)).toBe("12 replacements and 3 snippets. Keebye uses them when you dictate.");
  expect(words(1, 0)).toBe("1 replacement. Keebye uses it when you dictate.");
  expect(words(0, 1)).toBe("1 snippet. Keebye uses it when you dictate.");
  expect(words(1, 1)).toBe("1 replacement and 1 snippet. Keebye uses them when you dictate.");
  const empty = "Names that Keebye mishears, and phrases that insert a longer text.";
  expect(words(0, 0)).toBe(`Still empty. ${empty}`);
  // Without an answer nobody knows how many there are.
  expect(dictionaryWords(null)).toBe(empty);
});

test("an answer of a later version is read as far as it is understood", () => {
  expect(readPlan({ ...plan(), somethingNew: 1 })).toEqual(plan());
  expect(readPlan({ ...plan(), price: { amount: "9", currency: "USD" }, date_ms: "soon", check: "later", answered: 1 }))
    .toEqual(plan({ price: null, date_ms: null, answered: null }));
  for (const other of [null, undefined, "pro", {}, { ...plan(), plan: "team" }, { ...plan(), plan: "toString" }, { ...plan(), status: "frozen" }, { ...plan(), action: "buy" }]) {
    expect(readPlan(other)).toBeNull();
  }
});

test("until the answer is there, the sign-in alone gives a true page", () => {
  const signedIn: AccountAuth = { authenticated: true, user: null };
  expect(planFromAuth(signedIn, false)).toMatchObject({ plan: "free", action: "upgrade" });
  expect(planFromAuth(signedIn, true)).toMatchObject({ plan: "pro", action: "manage" });
  expect(planFromAuth({ ...signedIn, premium_verification_required: true }, true)).toMatchObject({ plan: "pro", status: "paused", action: "check_plan" });
  expect(planFromAuth({ authenticated: false, user: null }, false)).toMatchObject({ plan: "signed_out", action: "sign_in" });
});

test("the caption counts the last 30 days only, and says why it cannot", () => {
  const stats = (words: number[]) => ({ days: words.map(count => ({ date: "2026-12-01", words: count, dictations: 1 })) }) as InsightsStats;
  const on = { recording_enabled: true, problem: null };
  expect(wordsText(stats([9999, ...Array(30).fill(2)]), on)).toBe("60 words on this computer in the last 30 days");
  expect(wordsText(stats([1]), on)).toMatch(/^1 word on/);
  expect(wordsText(stats([]), on)).toBe("Your words of the last 30 days appear here");
  expect(wordsText(null, null)).toBe("Your words of the last 30 days appear here");
  expect(wordsText(null, { ...on, recording_enabled: false })).toBe("History is off, so Keebye counts no words");
  // Nothing appears there until the history can be opened, whether or not it is on.
  for (const recording_enabled of [true, false]) expect(wordsText(stats([]), { recording_enabled, problem: "The key is gone." })).toBe("Keebye cannot count your words right now");
});

// --- The page --------------------------------------------------------------------

const el = <T extends HTMLElement = HTMLButtonElement>(id: string) => document.getElementById(id) as T;
const settle = async () => { for (let i = 0; i < 30; i++) await Promise.resolve(); };
const ada: AccountAuth = { authenticated: true, session_revision: 4, user: { email: "ada@example.com", name: "Ada Lovelace" } };
let replies: Record<string, () => unknown>;
let report: ReturnType<typeof vi.fn<(message: string) => void>>;
let heard: Record<string, () => void> = {};
let reload: ReturnType<typeof vi.fn<() => void>>;
const page = () => { const made = createAccount(report, reload); made.wire(); return made; };
const calls = (name: string) => ipc.invoke.mock.calls.filter(([command]) => command === name).map(([, args]) => args);
const buttons = () => [...document.querySelectorAll<HTMLButtonElement>(".pass-stub > button")].filter(button => !button.hidden).map(button => button.textContent);

beforeEach(() => {
  vi.resetAllMocks();
  // The page asks the clock which days of the samples have passed.
  vi.useFakeTimers({ now: NOW, toFake: ["Date"] });
  document.documentElement.innerHTML = readFileSync("settings.html", "utf8");
  report = vi.fn(); reload = vi.fn();
  ipc.emit.mockResolvedValue(undefined);
  ipc.listen.mockImplementation(async (name: string, hear: () => void) => { heard[name] = hear; return () => {}; });
  replies = { account_plan_now: () => plan({ answered: null }), account_plan_refresh: () => plan(), auth_open_site: () => undefined, auth_logout: () => undefined };
  ipc.invoke.mockImplementation(async (command: string) => { if (!replies[command]) throw `Command ${command} not found`; return replies[command](); });
});
afterEach(() => { vi.useRealTimers(); vi.restoreAllMocks(); });

test("the page loads, then shows one plan with one action", async () => {
  expect(el("account-pass").getAttribute("aria-busy")).toBe("true");
  expect(el("account-until").textContent).toBe("Checking your plan…");
  const account = page();
  account.render(ada, true); await settle();
  expect(el("account-pass").hasAttribute("aria-busy")).toBe(false);
  expect(el("account-plan").textContent).toBe("Pro yearly");
  expect(el("account-name").textContent).toBe("Ada Lovelace"); expect(el("account-email").textContent).toBe("ada@example.com");
  expect(buttons()).toEqual(["Manage plan"]);
  expect(el("upgrade-card").hidden).toBe(true);
  el("manage-plan").click(); await settle();
  expect(calls("auth_open_site")).toEqual([{ path: "/dashboard/billing" }]);
});

test.each<[string, AccountPlan, boolean, string, string | null, string]>([
  ["Free", free(), false, "Upgrade to Pro", "See plans", "/#pricing"],
  ["a payment due", free({ plan: "pro", status: "payment_due", action: "update_payment" }), false, "Update payment", "Update payment", "/dashboard/billing"],
])("with %s the pass and the sidebar offer the same way", async (_, answer, pro, button, card, path) => {
  replies.account_plan_now = () => answer;
  page().render(ada, pro); await settle();
  expect(buttons()).toEqual([button]);
  if (card === "Update payment") expect(el("sidebar-plan").textContent).toBe("Payment due");
  expect(el("upgrade-card").hidden).toBe(false); expect(el("upgrade-plans").textContent).toBe(card);
  document.querySelector<HTMLButtonElement>(".pass-stub > button:not([hidden])")!.click(); el("upgrade-plans").click(); await settle();
  expect(calls("auth_open_site")).toEqual([{ path }, { path }]);
});

test("details of one account never appear on the page of another", async () => {
  let answer!: (value: unknown) => void;
  replies.account_plan_now = () => new Promise(resolve => { answer = resolve; });
  const account = page();
  account.render(ada, true); await settle();
  const late = answer;
  account.render({ ...ada, session_revision: 5, user: { email: "grace@example.com", name: null } }, false); await settle();
  late(plan({ status: "ends" })); await settle();
  expect(el("account-plan").textContent).toBe("Free");
  expect(el("account-pass").textContent).not.toMatch(/Ada|Ends on|159/);
  expect(el("account-name").hidden).toBe(true);
  answer(free()); await settle();
  account.render({ authenticated: false, session_revision: 6, user: null }, false); await settle();
  expect(el("account-pass").textContent).not.toContain("grace");
  expect(buttons()).toEqual(["Sign in…"]);
  for (const id of ["sign-out-ask", "account-computer", "account-words", "upgrade-card"]) expect(el(id).hidden, id).toBe(true);
});

test("a paused Pro says why, checks when asked and says what came of it", async () => {
  const paused = plan({ status: "paused", action: "check_plan", check: "needed", pro_until_ms: NOW - DAY, answered: null });
  replies.account_plan_now = () => paused;
  replies.account_plan_refresh = () => ({ ...paused, answered: false });
  const account = page();
  account.render({ ...ada, premium_verification_required: true }, true); await settle();
  expect(buttons()).toEqual(["Check now"]);
  // Under the card stands what Keebye does by itself, and the answer takes its place there.
  expect(el("account-note").textContent).toBe("Keebye also checks by itself every ten minutes while you are online.");
  // The card has the button, so the row below has none.
  expect(el("account-offline").textContent).toMatch(/^Dictation works offline until/);
  expect(el("pro-check").hidden).toBe(true);
  el("account-retry").click(); await settle();
  expect(calls("account_plan_refresh")).toHaveLength(1);
  expect(el("account-note").textContent).toContain("could not reach its server");
  expect(el("account-checked").textContent).toBe("Your sign-in renews itself while you are online.");
  replies.account_plan_refresh = () => plan({ verified_at_ms: Date.now() });
  el("account-retry").click(); await settle();
  expect(el("account-note").textContent).toBe(`Checked today at ${time(Date.now())}.`);
  expect(buttons()).toEqual(["Manage plan"]);
  // The line stays until the page is opened again, so that nothing below it moves.
  account.opened();
  expect(el("account-note").hidden).toBe(true);
});

test("Check now stands in the row for offline use, for Pro only", async () => {
  const account = page();
  account.render(ada, true); await settle();
  expect(el("offline-row").contains(el("pro-check")) && el("offline-row").contains(el("account-offline"))).toBe(true);
  expect(el("account-checked").textContent).toMatch(/^Checked .* Keebye does this by itself while you are online\.$/);
  expect(el("account-offline").textContent).toMatch(/^Dictation and Pro work offline until/);
  expect(el("pro-check").hidden).toBe(false);
  replies.account_plan_refresh = () => plan({ verified_at_ms: Date.now() });
  el("pro-check").click(); await settle();
  expect(calls("account_plan_refresh")).toHaveLength(1);
  expect(el("account-checked").textContent).toBe(`Checked today at ${time(Date.now())}. Keebye does this by itself while you are online.`);
  replies.account_plan_now = () => plan({ check: "soon", answered: null });
  account.render({ ...ada, session_revision: 5 }, true); await settle();
  expect(el("account-offline").dataset.tone).toBe("warn");
  expect(el("pro-check").hidden).toBe(false);
  replies.account_plan_now = () => free({ signed_in_until_ms: NOW - 1 });
  account.render({ ...ada, session_revision: 6 }, false); await settle();
  expect(el("account-offline").textContent).toMatch(/^Your sign-in has run out\./);
  expect(el("account-offline").dataset.tone).toBe("warn");
  replies.account_plan_now = () => free();
  account.render({ ...ada, session_revision: 7 }, false); await settle();
  expect(el("account-offline").textContent).toMatch(/^Dictation works offline until/);
  expect(el("account-offline").dataset.tone).toBe("");
  expect(el("pro-check").hidden).toBe(true);
  expect(el("account-checked").textContent).toBe("Your sign-in renews itself while you are online.");
  // Nothing is known about how long: then there is no such row.
  replies.account_plan_now = () => free({ signed_in_until_ms: null });
  account.render({ ...ada, session_revision: 8 }, false); await settle();
  expect(el("offline-row").hidden).toBe(true);
});

test("a check of one account answers nothing about the next, which is asked for itself", async () => {
  const answers: Array<(value: unknown) => void> = [];
  replies.account_plan_refresh = () => new Promise(resolve => { answers.push(resolve); });
  const account = page();
  account.render(ada, true); account.opened(); await settle();
  account.render({ ...ada, session_revision: 5, user: { email: "grace@example.com", name: null } }, true); await settle();
  el("pro-check").click(); await settle();
  expect(answers).toHaveLength(2);
  answers[0](plan({ plan: "lifetime" })); await settle();
  expect(el("account-plan").textContent).toBe("Pro yearly");
  expect(el("account-checked").textContent).toBe("Checking your plan…");
  answers[1](plan({ plan: "monthly" })); await settle();
  expect(el("account-plan").textContent).toBe("Pro monthly");
  expect(el("account-checked").textContent).toMatch(/^Checked /);
});

test("what came of a check stays true while the page stays open", async () => {
  try {
    const account = page();
    account.render(ada, true); await settle();
    el("pro-check").click(); await settle();
    expect(el("account-checked").textContent).toMatch(`Checked today at ${time(NOW)}.`);
    // The next day anything that draws the page again says which day that was.
    vi.setSystemTime(NOW + DAY);
    replies.account_plan_now = () => plan({ answered: null });
    account.render(ada, true); await settle();
    expect(el("account-checked").textContent).toMatch(/^Checked on /);
    // Keebye could not reach its server, and did ten minutes later without being asked.
    replies.account_plan_refresh = () => plan({ answered: false });
    el("pro-check").click(); await settle();
    expect(el("account-checked").textContent).toContain("Check your connection");
    account.render(ada, true); await settle();
    expect(el("account-checked").textContent).toContain("Check your connection");
    replies.account_plan_now = () => plan({ answered: null, verified_at_ms: NOW + DAY });
    account.render(ada, true); await settle();
    expect(el("account-checked").textContent).toMatch(`Checked today at ${time(NOW + DAY)}.`);
  } finally { vi.useRealTimers(); }
});

test("a check asked for while the page is still asking waits for that answer", async () => {
  let answer!: (value: unknown) => void;
  replies.account_plan_refresh = () => new Promise(resolve => { answer = resolve; });
  const account = page();
  account.render(ada, true); account.opened(); await settle();
  el("pro-check").click(); await settle();
  expect(el("account-checked").textContent).toBe("Checking your plan…");
  answer(plan({ verified_at_ms: Date.now() })); await settle();
  expect(calls("account_plan_refresh")).toHaveLength(1);
  expect(el("account-checked").textContent).toMatch(/^Checked today at/);
  // Whoever has signed out meanwhile is told nothing about the plan of before.
  el("pro-check").click(); await settle();
  account.render({ authenticated: false, session_revision: 5, user: null }, false);
  answer(plan()); await settle();
  expect(el("account-note").hidden).toBe(true);
  expect(el("account-checked").textContent).not.toMatch(/server|Checked/);
});

test("the page says what is saved here and leads to the setting for it", async () => {
  replies.history_stats = () => ({ recording_enabled: false, problem: null });
  replies.insights_stats = () => month([]);
  const account = page();
  account.render(ada, true); account.opened(); await settle();
  expect(el("account-computer").hidden).toBe(false);
  expect(el("account-kept").textContent).toMatch(/^Your dictionary and your chats with Kee, but no new dictations\./);
  // The numbers above count dictations that are still there, and so does this line.
  replies.insights_stats = () => month([400, 0, 643], {}, 6);
  account.opened(); await settle();
  expect(text("month-dictations")).toBe("12");
  expect(el("account-kept").textContent).toMatch(/ and your earlier dictations until they are 30 days old, but no new ones\./);
  // Where nobody could count them, they may be there all the same.
  replies.insights_stats = () => { throw "busy"; };
  account.opened(); await settle();
  expect(el("account-kept").textContent).toMatch(/your earlier dictations/);
  const way = el("account-kept").closest(".set-row")!.querySelector("button")!;
  expect([way.textContent, way.dataset.navigate, way.dataset.focus]).toEqual(["History settings", "settings", "history-enabled"]);
  account.render({ authenticated: false, session_revision: 5, user: null }, false); await settle();
  expect(el("account-computer").hidden).toBe(true);
});

const foot = () => [...document.querySelectorAll<HTMLButtonElement>(".account-foot > button")].filter(button => !button.hidden).map(button => button.textContent);

test("below the rows stands what one can do, and nothing the card does already", async () => {
  ipc.openUrl.mockResolvedValue(undefined);
  const account = page();
  account.render(ada, true); await settle();
  expect(foot()).toEqual(["Write to us", "Sign out…"]);
  el("write-to-us").click(); await settle();
  expect(ipc.openUrl.mock.calls).toEqual([["mailto:hello@keebye.com"]]);
  expect(report).not.toHaveBeenCalled();
  // The sidebar always offers to invite friends.
  expect(document.querySelector('#panel-account [data-navigate="invite"]')).toBeNull();
  ipc.openUrl.mockRejectedValue("no mail app");
  el("write-to-us").click(); await settle();
  // Without a mail app the address is still of use.
  expect(report.mock.calls).toEqual([["Could not open your mail app. The address is hello@keebye.com."]]);
});

test("someone who pays finds the billing page while the card asks for something else", async () => {
  replies.account_plan_now = () => plan({ status: "paused", action: "check_plan", check: "needed" });
  const account = page();
  account.render({ ...ada, premium_verification_required: true }, true); await settle();
  expect(foot()).toEqual(["Write to us", "Billing page", "Sign out…"]);
  el("account-billing").click(); await settle();
  expect(calls("auth_open_site")).toEqual([{ path: "/dashboard/billing" }]);
});

test("signed out the page leads to what is still here and to help, and to nothing that needs a sign-in", async () => {
  replies.history_list = () => into("com.apple.mail");
  replies.get_settings = () => ({ dictionary: [["kube control", "kubectl"]], voice_snippets: [["my sign off", "Best wishes"]] });
  const account = page();
  account.render({ authenticated: false, session_revision: 5, user: null }, false); account.opened(); await settle();
  expect(el("account-away").hidden).toBe(false);
  expect(text("account-away-title")).toBe("Until you sign in");
  expect(el("away-history").hidden).toBe(false);
  expect(calls("history_list")).toEqual([{ limit: 1, offset: 0 }]);
  el("away-open").click();
  expect(ipc.emit).toHaveBeenCalledWith("open-history");
  expect(text("away-dictionary")).toBe("1 replacement and 1 snippet. Keebye uses them when you dictate.");
  expect(el("away-dictionary").closest(".set-row")!.querySelector("button")!.dataset.navigate).toBe("dictionary");
  // What happens in the browser, before one goes there.
  expect([el("account-help").hidden, text("account-help-title"), el("away-how").hidden]).toEqual([false, "Signing in", false]);
  expect(text("away-trouble")).toBe("Trouble signing in?");
  ipc.openUrl.mockResolvedValue(undefined);
  el("away-write").click(); await settle();
  expect(ipc.openUrl.mock.calls).toEqual([["mailto:hello@keebye.com"]]);
  expect(document.querySelector<HTMLElement>(".account-foot")!.hidden).toBe(true);
  // Nothing was ever saved, or it cannot be read: then there is nothing to open.
  replies.history_list = () => [];
  account.opened(); await settle();
  expect(el("away-history").hidden).toBe(true);
  account.render(ada, true); await settle();
  expect([el("account-away").hidden, el("account-help").hidden]).toEqual([true, true]);
  expect(document.querySelector<HTMLElement>(".account-foot")!.hidden).toBe(false);
  account.fail("offline"); await settle();
  expect([el("account-help").hidden, text("account-help-title"), el("away-how").hidden]).toEqual([false, "Help", true]);
  expect(el("account-away").hidden).toBe(false);
  // Another try that fails leaves in sight what already stands there.
  el("panel-account").removeAttribute("data-waiting");
  account.fail("offline");
  expect("waiting" in el("panel-account").dataset).toBe(false);
  expect([text("account-away-title"), text("away-trouble")]).toEqual(["Until your account can be read", "Still no answer?"]);
  expect(document.querySelector<HTMLElement>(".account-foot")!.hidden).toBe(true);
});

test("signing out says what is lost and asks once", async () => {
  page().render(ada, true); await settle();
  expect(el("sign-out-answer").hidden).toBe(true);
  const seen = vi.fn(); el("sign-out-answer").scrollIntoView = seen;
  el("sign-out-ask").click();
  // All of it can be read at once, not only its buttons.
  expect(seen).toHaveBeenCalledTimes(1);
  // The question takes the place of the line it was asked from, and says what is lost.
  expect(document.querySelector<HTMLElement>(".account-foot")!.hidden).toBe(true);
  expect(el("sign-out-answer").hidden).toBe(false);
  expect(el("sign-out-lost").textContent).toContain("Open drafts are cleared, and tasks and chats that are at work end.");
  expect(el("sign-out-lost").textContent).toContain("Open terminals keep running, but the list of runs to continue is deleted.");
  expect(el("sign-out-lost").textContent).toContain("Your chats with Kee are hidden until you are back.");
  expect(el("sign-out-answer").getAttribute("aria-describedby")).toBe("sign-out-lost");
  // The answer that keeps everything stands where the pointer is after the first click.
  expect(el("sign-out-answer").lastElementChild).toBe(el("sign-out-stay"));
  expect(document.activeElement).toBe(el("sign-out-stay"));
  el("sign-out-stay").click();
  expect(document.querySelector<HTMLElement>(".account-foot")!.hidden).toBe(false);
  expect(document.activeElement).toBe(el("sign-out-ask"));
  expect(calls("auth_logout")).toHaveLength(0);
  el("sign-out-ask").click(); el("sign-out").click(); await settle();
  expect(calls("auth_logout")).toHaveLength(1);
});

test("an account that cannot be read leaves nothing old on the page and can be asked again", async () => {
  const account = page();
  account.render(ada, true); await settle();
  account.fail("offline");
  expect(el("account-note").textContent).toBe("Could not read your account: offline");
  expect(el("account-pass").textContent).not.toMatch(/ada@|159|Pro yearly/);
  expect(buttons()).toEqual(["Try again"]);
  el("account-retry").click();
  expect(reload).toHaveBeenCalledTimes(1);
});

test("the ribbon has a bar for every day with words and a dot for every silent one", async () => {
  const days = Array.from({ length: 12 }, (_, i) => ({ date: `2026-12-${String(i + 1).padStart(2, "0")}`, words: i % 3 ? i * 10 : 0, dictations: 1 }));
  replies.insights_stats = () => ({ words_total: 9, dictations_total: 9, wpm: null, streak_current: 0, streak_longest: 0, days });
  const account = page();
  account.render(ada, true); account.opened(); await settle();
  expect(document.querySelectorAll("#account-wave .ribbon-bar")).toHaveLength(8);
  expect(document.querySelectorAll("#account-wave .ribbon-dot")).toHaveLength(22);
  expect(document.querySelector("#account-wave svg")!.getAttribute("aria-hidden")).toBe("true");
});

// --- The last 30 days ---------------------------------------------------------------

/** A reply whose totals are those of its days, `each` dictations on every day with words. */
const month = (words: number[], more: Partial<InsightsStats> = {}, each = 4): InsightsStats => ({
  words_total: words.reduce((sum, count) => sum + count, 0), dictations_total: words.filter(Boolean).length * each, wpm: 150, streak_current: 1, streak_longest: 6,
  days: words.map((count, i) => ({ date: `2026-12-${String(i + 1).padStart(2, "0")}`, words: count, dictations: count ? each : 0 })), ...more,
});
const into = (...bundles: string[]) => bundles.map((target_bundle, id) => ({ id: id + 1, text: "Good morning", target_bundle }));
const text = (id: string) => el(id).textContent;

test("below the card stands the month: what Insights counts, and the apps with their icons and shares", async () => {
  replies.insights_stats = () => month([400, 0, 643, 1957, 0, 3000]);
  replies.history_list = () => into(...Array(5).fill("com.tinyspeck.slackmacgap"), ...Array(3).fill("com.linear.Linear"), "com.apple.mail", "com.apple.notes");
  const account = page();
  account.render(ada, true); account.opened(); await settle();
  expect(el("account-month").hidden).toBe(false);
  expect([text("month-dictations"), text("month-saved"), text("month-days")]).toEqual(["16", "1 h 50 min", "4"]);
  const apps = [...document.querySelectorAll<HTMLElement>("#month-apps li")];
  expect(apps.map(app => app.textContent)).toEqual(["Slack50%", "Linear30%", "Mail10%"]);
  expect(apps[0].querySelector("img")!.src).toContain("/icons/apps/slack.png");
  // An app without an icon here shows its first letter, as on Home.
  expect(apps[1].querySelector<HTMLElement>("[data-initial]")!.dataset.initial).toBe("L");
  expect(apps[0].dataset.hover).toBe("5 of 10 dictations went into Slack");
  expect(apps.map(app => app.querySelector<HTMLElement>(".month-line")!.style.getPropertyValue("--share"))).toEqual(["0.5", "0.3", "0.1"]);
  const best = new Intl.DateTimeFormat(undefined, { weekday: "long", month: "long", day: "numeric" }).format(new Date(2026, 11, 6));
  expect(text("month-note")).toBe(`Share of your dictations by app. Best day: ${best}, with 3,000 words. Longest streak: 2 days.`);
  expect(el("month-insights").dataset.navigate).toBe("insights");
  // What the numbers measure can be read without a pointer too.
  expect(el("month-apps").getAttribute("aria-label")).toBe("Share of your dictations by app");
  expect(el("month-saved").parentElement!.textContent).toBe("saved compared with typing 40 words per minute1 h 50 min");
});

test("the dictionary has its row while the month has no list of apps", async () => {
  replies.get_settings = () => ({ dictionary: [["kube control", "kubectl"]], voice_snippets: [] });
  replies.insights_stats = () => month([30], {}, 3);
  replies.history_stats = () => ({ recording_enabled: true, problem: null });
  replies.history_list = () => into(...Array(12).fill("com.apple.mail"));
  const account = page();
  account.render(ada, true); account.opened(); await settle();
  expect(el("dictionary-row").hidden).toBe(false);
  expect(text("account-dictionary")).toBe("1 replacement. Keebye uses it when you dictate.");
  expect(el("dictionary-row").querySelector("button")!.dataset.navigate).toBe("dictionary");
  replies.insights_stats = () => month([400], {}, 12);
  account.opened(); await settle();
  expect([el("month-apps").hidden, el("dictionary-row").hidden]).toEqual([false, true]);
});

test("the numbers do not wait for the apps, whose place is kept until they are counted", async () => {
  let answer!: (value: unknown) => void;
  replies.insights_stats = () => month([400, 0, 643], {}, 6);
  replies.history_stats = () => ({ recording_enabled: true, problem: null });
  replies.history_list = () => new Promise(resolve => { answer = resolve; });
  const account = page();
  account.render(ada, true); account.opened(); await settle();
  expect([el("account-month").hidden, text("month-dictations"), text("account-words")]).toEqual([false, "12", "1,043 words on this computer in the last 30 days"]);
  expect([el("month-apps").hidden, el("month-apps").getAttribute("aria-busy"), text("month-apps")]).toEqual([false, "true", "Counting your apps…"]);
  expect(el("dictionary-row").hidden).toBe(true);
  answer(into(...Array(12).fill("com.apple.mail"))); await settle();
  expect([el("month-apps").hasAttribute("aria-busy"), text("month-apps")]).toEqual([false, "Mail100%"]);
  // What stands there stays until the next count is done.
  account.opened(); await settle();
  expect(text("month-apps")).toBe("Mail100%");
  answer(into(...Array(12).fill("com.apple.notes"))); await settle();
  expect(text("month-apps")).toBe("Notes100%");
  // Without an answer the row of the dictionary takes the place.
  account.opened(); await settle();
  answer(null); await settle();
  expect([el("month-apps").hidden, el("dictionary-row").hidden]).toEqual([true, false]);
});

test("someone who dictates every day reads the same numbers here and in Insights", async () => {
  // 30 times 24 hours touch 31 days, and the reply counts them all.
  const days = Array.from({ length: 31 }, (_, i) => new Date(2026, 10, 23 + i)).map(date =>
    ({ date: `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, "0")}-${String(date.getDate()).padStart(2, "0")}`, words: 310, dictations: 20 }));
  replies.insights_stats = () => ({ words_total: 9610, dictations_total: 620, wpm: 150, streak_current: 31, streak_longest: 31, days });
  const account = page();
  account.render(ada, true); account.opened(); await refreshInsights(); await settle();
  expect([text("month-dictations"), text("month-days")]).toEqual(["600", "30"]);
  expect(text("month-note")).toMatch(/Longest streak: 30 days\.$/);
  expect(text("account-words")).toBe("9,300 words on this computer in the last 30 days");
  expect([text("insights-words"), text("insights-dictations"), text("insights-streak"), text("insights-streak-longest")]).toEqual(["9,300", "600", "30 days", "Longest: 30 days"]);
});

test("without the list of dictations the numbers stand alone, and without a pace nothing is said to be saved", async () => {
  replies.insights_stats = () => month([40, 0, 60], { wpm: null }, 6);
  const account = page();
  account.render(ada, true); account.opened(); await settle();
  expect(el("account-month").hidden).toBe(false);
  expect(el("month-apps").hidden).toBe(true);
  expect(el("month-saved").parentElement!.hidden).toBe(true);
  expect(text("month-note")).toMatch(/^Best day: .*, with 60 words\.$/);
});

test("a dictation made while the page is open is counted, and one made while it is closed waits", async () => {
  replies.insights_stats = () => month([400, 0, 0], {}, 12);
  const account = page();
  account.render(ada, true); await settle();
  heard["history-updated"](); await settle();
  expect(calls("insights_stats")).toHaveLength(0);
  el("panel-account").hidden = false;
  account.opened(); await settle();
  expect(text("month-dictations")).toBe("12");
  replies.insights_stats = () => month([400, 0, 0, 643], {}, 12);
  heard["history-updated"](); await settle();
  expect(text("month-dictations")).toBe("24");
  // Whoever signs in on this page sees the month without opening it again.
  account.render({ authenticated: false, session_revision: 5, user: null }, false);
  account.render({ ...ada, session_revision: 6 }, true); await settle();
  expect(el("account-month").hidden).toBe(false);
});

test("nothing below the card is seen before it has its place, and it never waits long", async () => {
  const waits = () => "waiting" in el("panel-account").dataset;
  let answer!: (value: unknown) => void;
  replies.insights_stats = () => new Promise(resolve => { answer = resolve; });
  vi.useRealTimers(); vi.useFakeTimers();
  try {
    const account = page();
    account.render(ada, true); account.opened(); await settle();
    expect(waits()).toBe(true);
    answer(month([400, 0, 643], {}, 6)); await settle();
    expect(waits()).toBe(false);
    // What stands there already stays in sight while it is counted again.
    account.opened(); await settle();
    expect(waits()).toBe(false);
    account.render({ ...ada, session_revision: 5 }, true); account.opened(); await settle();
    expect(waits()).toBe(true);
    vi.advanceTimersByTime(600);
    expect(waits()).toBe(false);
  } finally { vi.useRealTimers(); }
});

test("a count that answers late never takes the place of a newer one", async () => {
  const answers: Array<(value: unknown) => void> = [];
  replies.insights_stats = () => new Promise(resolve => { answers.push(resolve); });
  replies.history_list = () => into(...Array(12).fill("com.apple.mail"));
  const account = page();
  el("panel-account").hidden = false;
  account.render(ada, true); account.opened(); await settle();
  expect(answers).toHaveLength(2);
  // The older one is done first. What it found is not drawn, and the page still waits for the newer one.
  answers[0](month([99], {}, 12)); await settle();
  expect([text("month-dictations"), "waiting" in el("panel-account").dataset]).toEqual(["", true]);
  answers[1](month([400, 0, 643], {}, 6)); await settle();
  expect([text("account-words"), "waiting" in el("panel-account").dataset]).toEqual(["1,043 words on this computer in the last 30 days", false]);
  // The other way round: the newer one is there already.
  account.opened(); account.opened(); await settle();
  answers[3](month([700], {}, 12)); await settle();
  answers[2](month([99], {}, 12)); await settle();
  expect(text("account-words")).toBe("700 words on this computer in the last 30 days");
  // The same for the apps, which are counted after the numbers.
  const lists: Array<(value: unknown) => void> = [];
  replies.insights_stats = () => month([700], {}, 12);
  replies.history_list = () => new Promise(resolve => { lists.push(resolve); });
  account.opened(); await settle(); account.opened(); await settle();
  lists[1](into(...Array(12).fill("com.apple.notes"))); await settle();
  lists[0](into(...Array(12).fill("com.apple.safari"))); await settle();
  expect(text("month-apps")).toBe("Notes100%");
});

test("the month is only there for someone who is signed in", async () => {
  replies.insights_stats = () => month([400, 0, 643], {}, 6);
  replies.history_list = () => into("com.apple.mail");
  const account = page();
  account.render(ada, true); account.opened(); await settle();
  account.render({ authenticated: false, session_revision: 5, user: null }, false); await settle();
  expect(el("account-month").hidden).toBe(true);
  account.render({ ...ada, session_revision: 6 }, true); account.opened(); await settle();
  account.fail("offline");
  expect(el("account-month").hidden).toBe(true);
});

test.each<[string, number, string]>([
  ["no dictation", 0, "No dictations yet|Once there are some, you see here how much time you save and which apps you talk into."],
  ["one", 1, "1 dictation so far|With a few more, you see here how much time you save and which apps you talk into."],
  ["nine", 9, "9 dictations so far|With a few more, you see here how much time you save and which apps you talk into."],
])("with %s the month is one kind line and the practice box, not a row of small numbers", async (_, count, line) => {
  replies.insights_stats = () => month([count && 3], {}, count);
  replies.history_stats = () => ({ recording_enabled: true, problem: null });
  const account = page();
  account.render(ada, true); account.opened(); await settle();
  expect(el("account-month").hidden).toBe(false);
  expect(el("month-start").hidden).toBe(false);
  expect(`${text("month-start-count")}|${text("month-start-text")}`).toBe(line);
  expect([...document.querySelectorAll<HTMLElement>("#month-start button")].filter(button => !button.hidden).map(button => button.textContent)).toEqual(["Test dictation"]);
  for (const id of ["month-stats", "month-insights", "month-apps", "month-note"]) expect(el(id).hidden, id).toBe(true);
  // Nobody needs the shares of so few, so the history stays unread.
  expect(calls("history_list")).toHaveLength(0);
  replies.insights_stats = () => month([400], {}, 10);
  account.opened(); await settle();
  expect(el("month-start").hidden).toBe(true);
  for (const id of ["month-stats", "month-insights", "month-note"]) expect(el(id).hidden, id).toBe(false);
});

test.each<[string, object, number, string]>([
  ["history is off", { recording_enabled: false, problem: null }, 0, "Time saved, days in use and your apps|You see them here once dictation history is on."],
  ["history was switched off after a few", { recording_enabled: false, problem: null }, 3, "Time saved, days in use and your apps|You see them here once dictation history is on."],
  ["the history could not be opened", { recording_enabled: true, problem: "The key is gone." }, 0,
    "Keebye could not open your saved history|Nothing was deleted, but new dictations are not saved. The settings say what to do."],
])("where %s, the month says what is missing and leads to the setting", async (_, history, count, line) => {
  replies.insights_stats = () => month([count && 30], {}, count);
  replies.history_stats = () => history;
  const account = page();
  el("panel-account").hidden = false;
  account.render(ada, true); account.opened(); await settle();
  expect(el("account-month").hidden).toBe(false);
  expect(`${text("month-start-count")}|${text("month-start-text")}`).toBe(line);
  const ways = () => [...document.querySelectorAll<HTMLElement>('#panel-account [data-focus="history-enabled"]')].filter(way => !way.closest("[hidden]"));
  // One way there is enough, and a practice box would not be counted.
  expect(ways()).toEqual([el("month-history")]);
  expect([el("month-history").textContent, el("month-history").dataset.navigate]).toEqual(["History settings", "settings"]);
  expect(document.querySelector<HTMLElement>("#month-start [data-test-dictation]")!.hidden).toBe(true);
  // Once there is something to count, the row about what is saved has the way again.
  replies.insights_stats = () => month([400], {}, 12);
  replies.history_stats = () => ({ recording_enabled: true, problem: null });
  account.opened(); await settle();
  expect(ways()).toEqual([el("account-kept").closest(".set-row")!.querySelector("button")]);
});
