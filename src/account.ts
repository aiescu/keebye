// The Account page: what do I have, and until when. The core decides the state
// (`crates/keebye-core/src/account.rs`); this file finds the words for it and
// draws the pass. Nothing here unlocks anything.

import { emit, listen } from "@tauri-apps/api/event";
import { invoke } from "@tauri-apps/api/core";
import { openUrl } from "@tauri-apps/plugin-opener";
import { appCounter, enough, plural, renderMonth, renderStart, uncounted, type Apps } from "./account-month";
import { write } from "./activation";
import { HEAT_DAYS, lastMonth, readStats, type InsightsStats } from "./insights";
import { prefersMotion } from "./motion";
import { released } from "./press";
import { drawRibbon } from "./ribbon";
import type { Settings } from "./settings-types";
import { uiError } from "./ui-error";

type Plan = "signed_out" | "free" | "pro" | "monthly" | "yearly" | "lifetime";
type Status = "active" | "trial" | "ends" | "payment_due" | "paused";
type Action = "sign_in" | "upgrade" | "manage" | "update_payment" | "check_plan";

/** Answer of `account_plan_now` and `account_plan_refresh`. */
export interface AccountPlan {
  plan: Plan;
  status: Status;
  action: Action;
  check: "fine" | "soon" | "needed";
  date_ms: number | null;
  price: { amount: number; currency: string } | null;
  pro_until_ms: number | null;
  verified_at_ms: number | null;
  signed_in_until_ms: number | null;
  /** When the billing service last answered. */
  details_from_ms: number | null;
  /** Whether it answered just now; null when it was not asked. */
  answered: boolean | null;
}

/** What the page needs of the sign-in state. */
export interface AccountAuth {
  authenticated: boolean;
  session_revision?: number;
  user: { email: string; name: string | null } | null;
  premium_verification_required?: boolean;
  premium_valid_until_ms?: number | null;
}

const ADDRESS = "hello@keebye.com";

const PLANS: Record<Plan, string> = {
  signed_out: "Signed out", free: "Free", pro: "Pro", monthly: "Pro monthly", yearly: "Pro yearly", lifetime: "Lifetime",
};
const pays = (plan: AccountPlan) => plan.plan !== "signed_out" && plan.plan !== "free";

/** The answer, if this page knows its states; a later version may send others. */
export function readPlan(value: unknown): AccountPlan | null {
  const plan = value as Partial<AccountPlan> | null;
  if (!plan || typeof plan !== "object" || !Object.keys(PLANS).includes(String(plan.plan))) return null;
  if (!["active", "trial", "ends", "payment_due", "paused"].includes(String(plan.status))) return null;
  if (!["sign_in", "upgrade", "manage", "update_payment", "check_plan"].includes(String(plan.action))) return null;
  const time = (ms: unknown) => typeof ms === "number" && Number.isFinite(ms) && ms > 0 ? ms : null;
  const price = plan.price && Number.isFinite(plan.price.amount) && /^[A-Z]{3}$/.test(plan.price.currency) ? plan.price : null;
  return {
    plan: plan.plan!, status: plan.status!, action: plan.action!, price,
    check: plan.check === "soon" || plan.check === "needed" ? plan.check : "fine",
    date_ms: time(plan.date_ms), pro_until_ms: time(plan.pro_until_ms), verified_at_ms: time(plan.verified_at_ms),
    signed_in_until_ms: time(plan.signed_in_until_ms), details_from_ms: time(plan.details_from_ms),
    answered: typeof plan.answered === "boolean" ? plan.answered : null,
  };
}

/** What the sign-in alone tells, until the first answer is there. */
export function planFromAuth(auth: AccountAuth, pro: boolean): AccountPlan {
  const paused = auth.authenticated && pro && auth.premium_verification_required === true;
  return {
    plan: !auth.authenticated ? "signed_out" : pro ? "pro" : "free",
    status: paused ? "paused" : "active",
    action: !auth.authenticated ? "sign_in" : paused ? "check_plan" : pro ? "manage" : "upgrade",
    check: paused ? "needed" : "fine", price: null, date_ms: null, verified_at_ms: null,
    pro_until_ms: pro ? auth.premium_valid_until_ms ?? null : null,
    signed_in_until_ms: null, details_from_ms: null, answered: null,
  };
}

const day = (ms: number) => new Intl.DateTimeFormat(undefined, { day: "numeric", month: "long", year: "numeric" }).format(ms);
/** For a day so near that its year goes without saying. */
const nearDay = (ms: number) => new Intl.DateTimeFormat(undefined, { day: "numeric", month: "long" }).format(ms);
const clock = (ms: number) => new Intl.DateTimeFormat(undefined, { hour: "numeric", minute: "2-digit" }).format(ms);
const moment = (ms: number) => new Intl.DateTimeFormat(undefined, { weekday: "long", day: "numeric", month: "long", hour: "numeric", minute: "2-digit" }).format(ms);

function priceText({ plan, price }: AccountPlan): string {
  if (!price) return "";
  let amount: string;
  try { amount = new Intl.NumberFormat(undefined, { style: "currency", currency: price.currency }).format(price.amount); }
  catch { return ""; }
  return plan === "monthly" ? `${amount} a month` : plan === "yearly" ? `${amount} a year` : plan === "lifetime" ? `${amount}, paid once` : amount;
}

export interface PassWords { title: string; when: string; until: string; more: string; note: string }
/** The words of the pass. `until` is the large answer to "until when?". */
export function passWords(plan: AccountPlan): PassWords {
  const title = PLANS[plan.plan], price = priceText(plan), date = plan.date_ms === null ? "" : day(plan.date_ms);
  const say = (when: string, until: string, more: string, note = ""): PassWords => ({ title, when, until, more, note });
  if (plan.plan === "signed_out") return say("", "Sign in to dictate", "Your dictionary, history and settings are still on this computer.");
  if (plan.plan === "free") return say("", "No end date", "Dictation without a monthly limit.");
  if (plan.status === "payment_due") {
    return say("", "Payment due", plan.pro_until_ms ? "The last payment did not go through." : "The last payment did not go through. Pro is paused until it does.");
  }
  if (plan.status === "paused") {
    return say("", "Check needed", plan.verified_at_ms && plan.pro_until_ms
      ? `Last confirmed on ${day(plan.verified_at_ms)}. Pro is paused, Free dictation works.`
      : "Connect to the internet to confirm your plan. Free dictation works.");
  }
  // Without an answer the page says what is missing instead of guessing.
  // A check that is due soon is more urgent, and `offlineWords` asks for it.
  const note = plan.answered !== false || plan.check === "soon" ? ""
    : plan.details_from_ms === null ? "Price and next date appear once Keebye reaches its server."
    : `Keebye could not reach its server. The plan above is as it was on ${day(plan.details_from_ms)}.`;
  if (plan.status === "ends") return say(date ? "Ends on" : "", date || "Ending soon", "Then you are on Free. Dictation stays.", note);
  if (plan.status === "trial") return say(date ? "First payment on" : "", date || "Trial", price, note);
  if (plan.plan === "lifetime") return say("", "No end date", price || "Paid once.", note);
  return say(date ? "Renews on" : "", date || "Active", price, note);
}

/**
 * How long it goes on without a connection. The last confirmation of Pro and
 * the sign-in run out on their own; what counts is the one that ends first.
 * Without the sign-in nothing works. Keebye asks for a new one at its next
 * start, so one that ran out while it was open lasts until then.
 */
export function offlineWords(plan: AccountPlan, now: number): string {
  if (plan.plan === "signed_out") return "";
  const signIn = plan.signed_in_until_ms, pro = pays(plan) && plan.check !== "needed" ? plan.pro_until_ms : null;
  if (signIn !== null && signIn <= now) return "Your sign-in has run out. Dictation works until you quit Keebye, then you need the internet to sign in.";
  if (pro === null || pro <= now) return signIn === null ? "" : `Dictation works offline until ${nearDay(signIn)}.`;
  const soon = plan.check === "soon";
  if (signIn !== null && signIn <= pro) return soon ? `Connect to the internet before ${moment(signIn)} to stay signed in.` : `Dictation and Pro work offline until ${nearDay(signIn)}.`;
  return soon ? `Connect to the internet before ${moment(pro)} to keep Pro.` : `Pro works offline until ${nearDay(pro)}.`;
}

const checkedOn = (ms: number, now: number) =>
  `Checked ${new Date(ms).toDateString() === new Date(now).toDateString() ? `today at ${clock(ms)}` : `on ${nearDay(ms)}`}.`;

/** Under it: what is known of the plan, and that nobody has to keep it known. */
export function checkedWords(plan: AccountPlan, now: number): string {
  if (!pays(plan) || plan.check === "needed" || plan.verified_at_ms === null) return "Your sign-in renews itself while you are online.";
  return passWords(plan).note || `${checkedOn(plan.verified_at_ms, now)} Keebye does this by itself while you are online.`;
}

/** What `history_stats` tells besides its numbers. `chats` and `runs`: the account has some in the same file. */
export interface HistoryState { recording_enabled: boolean; problem: string | null; chats?: boolean; runs?: boolean }
/** What stays on this computer, and what does not. `left`: dictations from before history was switched off. */
export function keptWords(plan: AccountPlan, history: HistoryState | null, left = false): string {
  const online = "Your name, email and plan are kept online.";
  if (history?.problem) return `Your dictionary, and the file with your dictations${pays(plan) ? " and chats" : ""}, which Keebye cannot open now. ${online}`;
  const list = (...items: string[]) => items.length < 2 ? items.join("") : `${items.slice(0, -1).join(", ")} and ${items[items.length - 1]}`;
  // Kee needs Pro, but chats from before stay when Pro ends.
  const rest = ["your dictionary", ...pays(plan) || history?.chats ? ["your chats with Kee"] : [], ...history?.runs ? ["your list of open runs"] : []];
  const here = history?.recording_enabled !== false ? list("your dictations for 30 days", ...rest)
    : left ? `${list(...rest, "your earlier dictations until they are 30 days old")}, but no new ones` : `${list(...rest)}, but no new dictations`;
  return `${here[0].toUpperCase()}${here.slice(1)}. ${online}`;
}

/** What one has taught Keebye. Null while the settings cannot be read. */
export function dictionaryWords(settings: Pick<Settings, "dictionary" | "voice_snippets"> | null): string {
  const purpose = "Names that Keebye mishears, and phrases that insert a longer text.";
  if (!settings) return purpose;
  const replacements = settings.dictionary.length, snippets = settings.voice_snippets?.length ?? 0;
  if (!replacements && !snippets) return `Still empty. ${purpose}`;
  const both = [replacements && plural(replacements, "replacement"), snippets && plural(snippets, "snippet")].filter(Boolean).join(" and ");
  return `${both}. Keebye uses ${replacements + snippets === 1 ? "it" : "them"} when you dictate.`;
}

/** The caption under the ribbon. History is the only place that counts words. */
export function wordsText(stats: InsightsStats | null, history: HistoryState | null): string {
  const words = stats ? lastMonth(stats).words : 0;
  if (words > 0) return `${words.toLocaleString()} ${words === 1 ? "word" : "words"} on this computer in the last ${HEAT_DAYS} days`;
  if (history?.problem) return "Keebye cannot count your words right now";
  return history?.recording_enabled === false ? "History is off, so Keebye counts no words" : "Your words of the last 30 days appear here";
}

const byId = <T extends HTMLElement = HTMLElement>(id: string) => document.getElementById(id) as T;
const show = (id: string, visible: boolean) => { byId(id).hidden = !visible; };
/** Fill a line, and take it off the page while it is empty. */
const line = (id: string, text: string) => { write(byId(id), text); byId(id).hidden = !text; };

export interface AccountPage {
  render(auth: AccountAuth, pro: boolean): void;
  /** The account could not be read at all. */
  fail(error: unknown): void;
  /** The page was opened: ask the service, and count the words. */
  opened(): void;
  /** Whether this sign-in is known to have a payment due. */
  paymentDue(auth: AccountAuth): boolean;
  wire(): void;
}

/** `reload` reads the sign-in state again after it could not be read. */
export function createAccount(report: (message: string) => void, reload: () => void): AccountPage {
  let auth: AccountAuth | null = null;
  let known: AccountPlan | null = null;
  let knownFor: number | undefined;
  let asking: Promise<boolean> | null = null;
  let history: HistoryState | null = null;
  let left = false;
  /** What came of a check, next to the button that asked for it, until the page is opened again. Without a text it went well, and the line says when. */
  let said: { at: "card" | "row"; text: string | null } | null = null;

  const draw = () => {
    const plan = known;
    if (!auth || !plan) return;
    const pass = byId("account-pass"), words = passWords(plan), now = Date.now(), offline = offlineWords(plan, now);
    const note = said?.at === "card" ? said.text ?? (plan.verified_at_ms ? checkedOn(plan.verified_at_ms, now) : "")
      : plan.status === "paused" ? "Keebye also checks by itself every ten minutes while you are online." : "";
    pass.removeAttribute("aria-busy");
    pass.dataset.tone = plan.plan === "signed_out" ? "empty" : plan.plan === "free" ? "paper" : plan.status === "payment_due" || plan.status === "paused" ? "stopped" : "sky";
    const name = auth.user?.name?.trim() ?? "", email = auth.user?.email ?? "";
    line("account-name", auth.authenticated ? name : "");
    line("account-email", auth.authenticated ? email : "");
    write(byId("account-plan"), words.title);
    line("account-when", words.when);
    write(byId("account-until"), words.until);
    line("account-more", words.more);
    line("account-note", note);
    show("sign-in", plan.action === "sign_in");
    show("upgrade", plan.action === "upgrade");
    show("manage-plan", plan.action === "manage");
    show("update-payment", plan.action === "update_payment");
    show("account-retry", plan.action === "check_plan");
    write(byId("account-retry"), "Check now");
    show("account-words", auth.authenticated);
    if (!auth.authenticated) { silence(); show("account-month", false); }

    show("account-computer", auth.authenticated);
    show("offline-row", offline !== "");
    write(byId("account-offline"), offline);
    byId("account-offline").dataset.tone = plan.check === "soon" || plan.signed_in_until_ms !== null && plan.signed_in_until_ms <= now ? "warn" : "";
    write(byId("account-checked"), said?.at === "row" && said.text || checkedWords(plan, now));
    show("pro-check", pays(plan) && plan.action !== "check_plan");
    write(byId("account-kept"), keptWords(plan, history, left));

    // Otherwise the button on the card leads there.
    show("account-billing", pays(plan) && plan.action === "check_plan");
    show("sign-out-ask", auth.authenticated);
    askToLeave(auth.authenticated && !byId("sign-out-answer").hidden);
    away(!auth.authenticated, "Until you sign in", "Signing in", "Trouble signing in?");

    // The sidebar repeats only what needs a hand: an offer, or a payment.
    const due = plan.action === "update_payment", offer = plan.action === "upgrade";
    if (due) { write(byId("sidebar-plan"), "Payment due"); show("sidebar-plan", true); show("sidebar-pro", false); }
    show("upgrade-card", due || offer);
    write(byId("upgrade-title"), due ? "Payment due" : "Keebye Pro");
    write(byId("upgrade-text"), due ? "The last payment did not go through." : "Coding agents side by side, spoken commands, 25 languages and translation.");
    write(byId("upgrade-plans"), due ? "Update payment" : "See plans");
    byId("upgrade-plans").dataset.hover = due ? "Opens your billing page on keebye.com" : "Opens the Keebye price list in your browser";
  };

  /** Take an answer unless the sign-in has changed since it was asked for. */
  const take = (value: unknown, revision: number | undefined): boolean => {
    const plan = readPlan(value);
    if (!plan || !auth || auth.session_revision !== revision || auth.authenticated !== (plan.plan !== "signed_out")) return false;
    // A plain reading says nothing about the service, so what it said last still stands, unless the plan was checked since.
    const checked = plan.verified_at_ms !== known?.verified_at_ms;
    if (plan.answered === null && known && knownFor === revision && !checked) plan.answered = known.answered;
    if (said && checked) said.text = null;
    known = plan; knownFor = revision;
    draw();
    return true;
  };
  const read = async () => {
    const revision = auth?.session_revision;
    try { take(await invoke<unknown>("account_plan_now"), revision); } catch { /* The sign-in state alone is on the page. */ }
  };
  /** Two who ask at the same time get the same answer. */
  const refresh = (): Promise<boolean> => {
    if (!auth?.authenticated) return Promise.resolve(false);
    const revision = auth.session_revision;
    return asking ??= invoke<unknown>("account_plan_refresh").then(value => take(value, revision)).finally(() => { asking = null; });
  };
  let counts = 0;
  /** Until it is known what stands below the card, nothing there is seen, so that nothing seen ever moves. */
  const wait = (waiting: boolean) => { byId("panel-account").toggleAttribute("data-waiting", waiting); };
  const count = async (opened: boolean) => {
    const request = ++counts, late = setTimeout(wait, 600, false);
    await countUp(request, opened);
    clearTimeout(late);
    if (request === counts) wait(false);
  };
  const taught = () => invoke<Settings>("get_settings").catch(() => null);
  const countApps = appCounter();
  let apps: Apps | null | undefined;
  const countUp = async (request: number, opened: boolean) => {
    if (!auth?.authenticated) {
      const saved = await invoke<unknown[]>("history_list", { limit: 1, offset: 0 }).catch(() => null);
      const settings = await taught();
      await released();
      if (request !== counts) return;
      show("away-history", !!saved?.length);
      write(byId("away-dictionary"), dictionaryWords(settings));
      return;
    }
    const stats = readStats(await invoke<unknown>("insights_stats").catch(() => null));
    const state = await invoke<HistoryState | null>("history_stats").catch(() => null);
    const settings = await taught();
    const full = stats && enough(stats) ? stats : null;
    await released();
    if (request !== counts || !auth?.authenticated) return;
    history = state;
    left = stats?.dictations_total !== 0;
    draw();
    write(byId("account-words"), wordsText(stats, state));
    const days = stats ? lastMonth(stats).days.map(entry => entry.words) : [];
    drawMonth([...Array<number>(Math.max(0, HEAT_DAYS - days.length)).fill(0), ...days]);
    if (full) renderMonth(full, apps); else renderStart(stats ? lastMonth(stats).dictations : 0, state);
    // Without an answer about the history there is nothing true to say about what comes.
    show("account-month", !!full || !!stats && state !== null);
    // The line of the month leads there already.
    show("kept-settings", !!full || !uncounted(state));
    write(byId("account-dictionary"), dictionaryWords(settings));
    // The apps take its place once there are any.
    const spare = () => show("dictionary-row", !full || byId("month-apps").hidden);
    spare();
    if (!full) return;
    const counted = await countApps(full, opened).catch(() => null);
    await released();
    if (request !== counts || !auth?.authenticated) return;
    renderMonth(full, apps = counted);
    spare();
  };
  /** For news while the page is on the screen. Opening it counts anyway. */
  const countShown = () => { if (!byId("panel-account").hidden) void count(false); };
  const drawMonth = (month: number[]) => {
    const drawn = JSON.stringify(month), host = byId("account-wave");
    if (host.dataset.drawn === drawn) return;
    host.dataset.drawn = drawn;
    drawRibbon(host, month, { width: 600, height: 84, weight: 4 });
  };

  /** Nobody to count for: the line of the voice without a word on it. */
  const silence = () => drawMonth(Array<number>(HEAT_DAYS).fill(0));
  /** Without a sign-in: what works all the same, and who helps. */
  const away = (shown: boolean, title: string, help: string, trouble: string) => {
    show("account-away", shown);
    show("account-help", shown);
    show("away-how", !!auth);
    write(byId("account-away-title"), title);
    write(byId("account-help-title"), help);
    write(byId("away-trouble"), trouble);
  };
  const askToLeave = (asked: boolean) => {
    document.querySelector<HTMLElement>(".account-foot")!.hidden = asked || !auth?.authenticated;
    show("sign-out-answer", asked);
  };
  const leave = async (button: HTMLButtonElement) => {
    button.disabled = true;
    try { await invoke("auth_logout"); reload(); }
    catch (error) { report(`Could not sign out: ${uiError(error)}`); }
    finally { button.disabled = false; askToLeave(false); }
  };
  const open = (path: string, what: string) => () => {
    void invoke("auth_open_site", { path }).catch(error => report(`Could not open ${what}: ${uiError(error)}`));
  };
  const check = async (button: HTMLButtonElement) => {
    if (button.getAttribute("aria-busy") === "true") return;
    button.setAttribute("aria-busy", "true");
    const revision = auth?.session_revision;
    const say = (text: string | null) => { said = { at: button.id === "account-retry" ? "card" : "row", text }; draw(); };
    say("Checking your plan…");
    let result: string | null;
    try {
      result = await refresh() && known?.check === "fine" && known.answered !== false ? null
        : "Keebye could not reach its server. Check your connection and try again.";
    } catch (error) { result = `Could not check your plan: ${uiError(error)}`; }
    button.removeAttribute("aria-busy");
    if (auth?.session_revision === revision) say(result);
  };

  return {
    render(next, pro) {
      const same = auth && auth.authenticated === next.authenticated && auth.session_revision === next.session_revision && auth.user?.email === next.user?.email;
      auth = next;
      const first = planFromAuth(next, pro);
      // Keep the details of the same sign-in, unless its plan has changed.
      if (!same || !known || pays(known) !== pays(first) || (known.status === "paused") !== (first.status === "paused")) { known = first; knownFor = next.session_revision; }
      if (!same) said = asking = null;
      draw();
      if (next.authenticated) void read();
      if (!same) { wait(true); countShown(); }
    },
    fail(error) {
      // What the page said before may no longer be true.
      auth = known = null;
      const pass = byId("account-pass");
      pass.removeAttribute("aria-busy");
      pass.dataset.tone = "empty";
      write(byId("account-plan"), "Account");
      write(byId("account-until"), "No answer");
      line("account-note", `Could not read your account: ${uiError(error)}`);
      for (const id of ["account-name", "account-email", "account-when", "account-more"]) line(id, "");
      silence();
      askToLeave(false);
      if (byId("account-away").hidden) wait(true);
      away(true, "Until your account can be read", "Help", "Still no answer?");
      countShown();
      for (const id of ["account-month", "account-computer", "account-words", "account-billing", "sign-out-ask", "sign-in", "upgrade", "manage-plan", "update-payment"]) show(id, false);
      write(byId("account-retry"), "Try again");
      show("account-retry", true);
    },
    opened() { said = null; draw(); void count(true); void refresh().catch(() => { /* What is known stays on the page. */ }); askToLeave(false); },
    paymentDue: next => !!known && known.action === "update_payment" && knownFor === next.session_revision && next.authenticated,
    wire() {
      silence();
      void listen("history-updated", countShown).catch(() => { /* Opening the page counts again. */ });
      byId("upgrade").addEventListener("click", open("/#pricing", "the price list"));
      byId("upgrade-plans").addEventListener("click", () => known?.action === "update_payment"
        ? open("/dashboard/billing", "your billing page")() : open("/#pricing", "the price list")());
      for (const id of ["manage-plan", "update-payment", "account-billing"]) byId(id).addEventListener("click", open("/dashboard/billing", "your billing page"));
      byId("sign-in").addEventListener("click", () => {
        void emit("open-login").catch(error => report(`Could not open sign in: ${uiError(error)}`));
      });
      byId("away-open").addEventListener("click", () => {
        void emit("open-history").catch(() => report("Could not open history. Try again."));
      });
      for (const id of ["write-to-us", "away-write"]) byId(id).addEventListener("click", () => {
        void openUrl(`mailto:${ADDRESS}`).catch(() => report(`Could not open your mail app. The address is ${ADDRESS}.`));
      });
      byId("pro-check").addEventListener("click", () => void check(byId("pro-check")));
      byId("account-retry").addEventListener("click", () => { if (known) void check(byId("account-retry")); else reload(); });
      byId("sign-out-ask").addEventListener("click", () => {
        askToLeave(true);
        byId("sign-out-stay").focus({ preventScroll: true });
        byId("sign-out-answer").scrollIntoView?.({ block: "end", behavior: prefersMotion() ? "smooth" : "auto" });
      });
      byId("sign-out-stay").addEventListener("click", () => { askToLeave(false); byId("sign-out-ask").focus(); });
      byId("sign-out").addEventListener("click", () => void leave(byId("sign-out")));
      byId("storage-sign-out").addEventListener("click", () => void leave(byId("storage-sign-out")));
    },
  };
}
