// @vitest-environment jsdom
// The redesigned dashboard as a whole: settings.ts boots every page, so these
// tests drive the real controller with a mocked backend.
import { readFileSync } from "node:fs";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { Settings } from "../src/settings-types";

const ipc = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn(), emit: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: ipc.invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: ipc.listen, emit: ipc.emit }));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => ({}) }));
if (typeof localStorage === "undefined") Object.defineProperty(globalThis, "localStorage", { configurable: true, value: (globalThis as any).jsdom.window.localStorage });

const settle = async () => { for (let i = 0; i < 60; i++) await Promise.resolve(); };
const el = <T extends HTMLElement = HTMLInputElement>(id: string) => document.getElementById(id) as T;
const calls = (command: string) => ipc.invoke.mock.calls.filter(([name]) => name === command).map(([, args]) => args);

const FREE = { aiFactory: false, terminalMode: false, agentTools: false, canary: false, localLlm: false };
const PRO = { aiFactory: true, terminalMode: true, agentTools: true, canary: true, localLlm: true };
const auth = (status: "free" | "pro", capabilities: Record<string, boolean>, name = "Ada Lovelace") =>
  ({ authenticated: true, user: { email: "ada@example.com", name }, entitlement: { status }, capabilities });

let backend: Settings;
let replies: Record<string, (args: any) => unknown>;
let events: Record<string, (event: { payload: unknown }) => void>;
let clipboard: ReturnType<typeof vi.fn>;

beforeEach(() => {
  vi.resetModules(); vi.resetAllMocks(); localStorage.clear();
  document.documentElement.innerHTML = readFileSync("settings.html", "utf8");
  clipboard = vi.fn(async () => {});
  Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: clipboard } });
  backend = {
    hotkey: "RightCmd", engine: "auto", dictionary: [], voice_snippets: [], enhancement_default: true,
    per_app_enhancement: {}, restore_clipboard: true, onboarding_done: true, auto_gain: true,
    stt_engine: "parakeet_int8", polish_mode: "rule_based", stt_language: "en", translate_to_english: false,
    history_enabled: true, history_encrypted: true, insert_mode: "paste", terminal_mode: true,
    factory_destination: "tasks", task_autonomy_cap: "edit", easy_start_tasks: [], agents_can_ask: false,
    dictation_mode: "hold", live_preview: true, recognition_hints: true, factory_target: true,
    factory_modifier: "Option", voice_commands: false,
  } as Settings;
  events = {};
  replies = {
    get_settings: () => structuredClone(backend),
    set_settings: ({ new: next }) => { backend = structuredClone(next); },
    auth_get_state: () => auth("free", FREE),
    supported_targets: () => ({ terminals: ["Terminal", "iTerm2"], agents: ["claude", "codex"] }),
    tasks_agents: () => ({ claude: true, codex: false, chosen: "auto", using: "claude" }),
    dictation_availability: () => ({ available: true, reason: "ready" }),
    effective_model_status: () => ({ status: "ready" }),
    model_status: () => ({ status: "ready" }),
    history_list: () => [],
    tasks_status: () => ({ available: true, name: "Factory" }),
    tasks_projects: () => [],
    factory_drafts: () => [],
    tasks_list: () => [],
    auth_open_site: () => undefined,
  };
  // Home and the open shortcut tester both receive the same native event.
  ipc.listen.mockImplementation(async (name: string, callback: typeof events[string]) => {
    const previous = events[name];
    let active = true;
    events[name] = event => { previous?.(event); if (active) callback(event); };
    return () => { active = false; };
  });
  ipc.emit.mockResolvedValue(undefined);
  ipc.invoke.mockImplementation(async (command: string, args: unknown) => {
    if (!replies[command]) throw `Command ${command} not found`;
    return replies[command](args);
  });
});
afterEach(() => vi.restoreAllMocks());

async function boot() { await import("../src/settings"); await settle(); }

function findSetting(query: string): void {
  const search = el("dashboard-search");
  search.focus();
  search.value = query;
  search.dispatchEvent(new Event("input", { bubbles: true }));
  search.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", cancelable: true }));
}

test.each(["free", "pro"] as const)("search explains Canary on %s without choosing an engine", async plan => {
  replies.auth_get_state = () => auth(plan, plan === "free" ? FREE : PRO);
  await boot();
  for (const query of ["translate", "translati", "translation", "spoken language", "language", "fixed language", "Canary", "Canary Dec 2026", "Canary December"]) {
    findSetting(query);
    expect(el("panel-settings").hidden, query).toBe(false);
    expect(document.activeElement?.id, query).toBe("stt-engine");
    expect(el("stt-engine").value).toBe("parakeet_int8");
    expect(el("canary-options").hidden).toBe(true);
    expect(el("stt-engine").getAttribute("aria-describedby")).toContain("engine-language-hint");
    expect(el("engine-language-hint").textContent).toMatch(/Canary.*Pro.*one language.*English/);
    el("tab-home").click();
  }
  await settle();
  expect(calls("set_settings")).toHaveLength(0);
  expect(calls("start_model_download")).toHaveLength(0);
});

test.each([
  ["en", "stt-language"], ["ro", "translate-english"],
])("translation search focuses the first usable control when the source is %s", async (language, id) => {
  Object.assign(backend, { stt_engine: "canary", stt_language: language });
  replies.auth_get_state = () => auth("pro", PRO);
  await boot();
  findSetting("translation");
  expect(document.activeElement?.id).toBe(id);
  findSetting("Ask by voice");
  expect(document.activeElement?.id).toBe("agents-can-ask");
  findSetting("spoken language");
  expect(document.activeElement?.id).toBe("stt-language");
  expect(calls("set_settings")).toHaveLength(0);
  expect(backend.translate_to_english).toBe(false);
});

test("search separates desktop drafts from CLI integrations and only focuses a destination", async () => {
  backend.factory_target = false;
  replies.auth_get_state = () => auth("pro", PRO);
  await boot();
  for (const [query, value] of [["ChatGPT", "chatgpt"], ["Claude", "claude"]]) {
    findSetting(query);
    expect(el("panel-factory").hidden, query).toBe(false);
    expect(document.activeElement).toBe(document.querySelector(`#draft-modes input[value="${value}"]`));
    expect(document.querySelector("#draft-modes input:checked")).toBeNull();
    el("tab-home").click();
  }
  // Coding tasks are in a window of their own, which is where the search leads.
  for (const query of ["coding task", "terminals"]) {
    const shown = calls("open_terminals").length;
    findSetting(query); await settle();
    expect(calls("open_terminals"), query).toHaveLength(shown + 1);
  }
  findSetting("Claude Code");
  expect(el("panel-integrations").hidden).toBe(false);
  findSetting("Right Option");
  expect(document.activeElement?.id).toBe("draft-quick");
  // Its name until the page was called Drafts.
  findSetting("Factory shortcut");
  expect(document.activeElement?.id).toBe("draft-quick");
  await settle();
  expect(calls("set_settings")).toHaveLength(0);
  expect(calls("factory_paste")).toHaveLength(0);
  expect(calls("tasks_start")).toHaveLength(0);
});

// --- Sidebar -----------------------------------------------------------------

test("the sidebar lists the six pages in order and each opens alone", async () => {
  await boot();
  expect(document.querySelector('[role="tabpanel"] [role="tabpanel"]')).toBeNull();
  const tabs = [...document.querySelectorAll<HTMLButtonElement>(".tabs [role='tab']")];
  expect(tabs.map(tab => tab.id)).toEqual(["tab-home", "tab-insights", "tab-factory", "tab-dictionary", "tab-integrations", "tab-settings"]);
  // The Factory opens a window of its own, so it stands among the pages without being a tab.
  const all = [...document.querySelectorAll<HTMLButtonElement>(".tabs button")];
  expect(all.map(entry => entry.querySelector(".nav-label")!.textContent)).toEqual(["Home", "Factory", "Insights", "Drafts", "Dictionary", "Integrations", "Settings"]);
  expect(document.querySelectorAll("[role='tablist'] :not([role='tab'], [role='tab'] *)")).toHaveLength(0);
  expect(el("panel-home").hidden).toBe(false);
  for (const tab of tabs) {
    tab.click();
    expect(el(tab.getAttribute("aria-controls")!).hidden).toBe(false);
    expect(document.querySelectorAll("[role='tabpanel']:not([hidden])")).toHaveLength(1);
    expect(el("context-title").textContent).toBe(tab.querySelector(".nav-label")!.textContent);
  }
});

test("the brand block and the small window title are gone; the traffic lights stay on a draggable bar", async () => {
  await boot();
  expect(document.querySelector(".sidebar-brand, .brand-mark, .brand-name, .window-title")).toBeNull();
  expect(document.body.textContent).not.toMatch(/(^|\s)k_/);
  for (const id of ["window-close", "window-minimize", "window-maximize"]) {
    expect(el(id).closest(".window-bar")?.hasAttribute("data-tauri-drag-region")).toBe(true);
  }
});

test.each([
  ["canary", "Canary Multilingual"], ["canary_202612", "Canary · Dec 2026"],
])("Home shows the saved %s languages and focuses translation without changing it", async (engine, name) => {
  Object.assign(backend, { stt_engine: engine, stt_language: "RO_ro", translate_to_english: true, languages: ["en", "de"] });
  replies.auth_get_state = () => auth("pro", PRO);
  replies.effective_model_status = () => ({ status: "ready", model: engine });
  await boot();
  const speech = el("home-speech");
  expect(speech.hidden).toBe(false);
  expect(speech.textContent).toContain("Romanian → English");
  expect(el("home-engine").textContent).toBe("Translation on · " + name);
  expect(speech.getAttribute("aria-label")).toMatch(/Romanian.*to English.*Speech settings/);
  speech.click();
  expect(el("panel-settings").hidden).toBe(false);
  expect(document.activeElement?.id).toBe("translate-english");
  expect(el("translate-english").checked).toBe(true);
  expect(calls("set_settings")).toHaveLength(0);
  el("translate-english").click(); await settle();
  el("tab-home").click(); await settle();
  expect(speech.textContent).toContain("Romanian dictation");
  expect(el("home-engine").textContent).toBe(name + " · On device");
  expect(backend.stt_engine).toBe(engine);
  expect(speech.textContent).not.toContain("English");
  speech.click();
  expect(document.activeElement?.id).toBe("stt-language");
  expect(calls("set_settings")).toHaveLength(1);
  expect(backend.translate_to_english).toBe(false);
});

test.each([
  ["parakeet_int8", "Parakeet Standard"],
  ["parakeet_int8_202612", "Parakeet · Dec 2026"],
  ["parakeet_fp32", "Parakeet Max"],
])("Home identifies automatic language detection for %s without using the old Canary pin", async (engine, name) => {
  Object.assign(backend, { stt_engine: engine, stt_language: "ro", languages: ["de"] });
  replies.effective_model_status = () => ({ status: "ready", model: engine });
  await boot();
  expect(el("home-speech").textContent).toContain("Auto-detect language");
  expect(el("home-speech").textContent).toContain(name);
  expect(el("home-speech").textContent).toContain("On device");
  expect(el("home-speech").textContent).not.toMatch(/Romanian|English|German/);
  el("home-speech").click();
  expect(document.activeElement?.id).toBe("stt-engine");
  expect(calls("set_settings")).toHaveLength(0);
});

test("Home labels remote transcription without exposing a stored source or making a request", async () => {
  Object.assign(backend, { stt_engine: "cloud", stt_language: "ro", languages: ["de", "en"] });
  replies.auth_get_state = () => auth("pro", { ...PRO, cloudStt: true });
  replies.effective_model_status = () => ({ status: "ready", model: "cloud" });
  await boot();
  expect(el("home-speech").textContent).toContain("Cloud");
  expect(el("home-speech").textContent).toContain("Sends audio to Keebye");
  expect(el("home-speech").textContent).not.toMatch(/On device|Romanian/);
  expect(calls("set_settings")).toHaveLength(0);
  expect(calls("start_model_download")).toHaveLength(0);
});

test("Home greets the signed-in user by first name and lists only today's dictations", async () => {
  replies.auth_get_state = () => auth("pro", PRO);
  const now = Date.now();
  replies.history_list = () => [
    { id: 1, text: "Ship the release notes", created_at: now },
    { id: 2, text: "From the day before", created_at: now - 2 * 86400000 },
  ];
  await boot();
  expect(el("home-greeting").textContent).toBe("Welcome back, Ada");
  expect(el("home-greeting").querySelector("em")!.textContent).toBe("Ada");
  expect(el("home-recent").textContent).toContain("Ship the release notes");
  expect(el("home-recent").textContent).not.toContain("From the day before");
  expect(el("panel-home").textContent).toContain("Start a coding task");
});

test.each([
  ["christian", "Christian", "Christian"], ["ana-maria pop", "Ana-Maria Pop", "Ana-Maria"],
  ["Jan de Vries", "Jan de Vries", "Jan"], ["McKenna", "McKenna", "McKenna"],
])("the sidebar and Home write the account name %s alike", async (stored, shown, first) => {
  replies.auth_get_state = () => auth("pro", PRO, stored);
  await boot();
  expect(el("sidebar-name").textContent).toBe(shown);
  expect(el("home-greeting").textContent).toBe("Welcome back, " + first);
});

test("with history off, Home says today is not counted instead of showing zeros", async () => {
  backend.history_enabled = false;
  replies.insights_stats = () => ({ words_total: 0, dictations_total: 0, wpm: 74, streak_current: 0, streak_longest: 0, days: [] });
  await boot();
  expect(el("home-history-message").textContent).toBe("Today’s dictations are not listed or counted while history is paused.");
  expect(el("home-words").textContent).toBe("—");
  expect(el("home-dictations").textContent).toBe("—");
  expect(el("home-saved").textContent).toBe("—");
  expect(el("home-wpm").textContent).toBe("74");
  backend.history_enabled = true;
  events["settings-changed"]({ payload: undefined }); await settle();
  expect(el("home-history-message").textContent).toContain("Nothing dictated yet today.");
  await vi.waitFor(() => expect(el("home-words").textContent).toBe("0"));
});

test("signed out, search does not offer the account row that is hidden", async () => {
  replies.auth_get_state = () => ({ authenticated: false, user: null, entitlement: null });
  await boot();
  expect(el("sign-out-ask").hidden).toBe(true);
  el("dashboard-search").value = "sign out";
  el("dashboard-search").dispatchEvent(new Event("input", { bubbles: true }));
  expect(el("search-results").textContent).toBe("No setting by that name.");
});

test("signed in, search leads to signing out and to the line for offline use", async () => {
  await boot();
  findSetting("log out");
  expect(el("panel-account").hidden).toBe(false);
  expect(document.activeElement).toBe(el("sign-out-ask"));
  el("tab-home").click();
  findSetting("offline");
  expect(document.activeElement?.closest("#account-pass")).not.toBeNull();
});

test("search finds the Factory before what is only about it, in the order of the sidebar", async () => {
  await boot();
  const search = el("dashboard-search");
  search.value = "factory"; search.dispatchEvent(new Event("input", { bubbles: true }));
  const found = [...document.querySelectorAll("#search-results li")].map(option => [...option.children].map(part => part.textContent));
  expect(found[0]).toEqual(["Factory", "Own window"]);
  expect(found.map(([title]) => title)).toContain("Draft shortcut");
});

test("search finds every page by its name in the sidebar, before a setting of the same name", async () => {
  await boot();
  const pages = [...document.querySelectorAll<HTMLElement>('.sidebar [role="tab"]')];
  expect(pages.map(tab => tab.getAttribute("aria-label"))).toEqual(["Home", "Insights", "Drafts", "Dictionary", "Integrations", "Settings", "Invite friends", "Account"]);
  for (const tab of pages) {
    const name = tab.getAttribute("aria-label")!;
    findSetting(name.toLowerCase()); await settle();
    expect(el("context-title").textContent).toBe(name);
    expect(el(tab.getAttribute("aria-controls")!).hidden, name).toBe(false);
    expect(document.activeElement, name).toBe(name === "Invite friends" ? el("invite-text") : tab);
    expect(tab.dataset.found, name).toBeUndefined();
  }
});

test("every search result moves the keyboard to the setting it names", async () => {
  // On Free, some rows start with a locked switch.
  replies.auth_get_state = () => auth("free", FREE);
  await boot();
  const search = el("dashboard-search");
  const titles = new Set<string>();
  for (const letter of "aeiou") {
    search.value = letter; search.dispatchEvent(new Event("input", { bubbles: true }));
    for (const option of document.querySelectorAll("#search-results li span:first-child")) titles.add(option.textContent!);
  }
  for (const node of document.querySelectorAll(".set-row label, .set-row .set-label, .int-row .int-title, .group-title")) titles.add(node.textContent!.trim());
  let checked = 0;
  // Its result opens a window of its own.
  expect(titles.delete("Factory")).toBe(true);
  for (const title of titles) {
    findSetting(title);
    if (!el("search-results").hidden) continue;
    ++checked;
    const focus = document.activeElement as HTMLElement;
    expect(focus === search || focus === document.body, title + " left the focus behind").toBe(false);
    expect(focus.closest("[hidden]"), title + " focused something hidden").toBeNull();
    expect(focus.matches(":disabled"), title + " focused a disabled control").toBe(false);
  }
  expect(checked).toBeGreaterThan(30);
}, 60_000);

test.each(["Plan", "Draft shortcut"])("Return held on the search result %s presses nothing there", async title => {
  replies.auth_get_state = () => auth("pro", PRO);
  await boot();
  findSetting(title);
  const landed = document.activeElement!;
  expect(landed.id).not.toBe("sign-out");
  const enter = (repeat: boolean) => {
    const event = new KeyboardEvent("keydown", { key: "Enter", repeat, bubbles: true, cancelable: true });
    landed.dispatchEvent(event);
    return event.defaultPrevented;
  };
  expect(enter(true)).toBe(true);
  landed.dispatchEvent(new KeyboardEvent("keyup", { key: "Enter", bubbles: true }));
  expect(enter(false)).toBe(false);
});

test("each of today's dictations reads time, app, words, then what you can do with it", async () => {
  const now = Date.now();
  replies.history_list = () => [
    { id: 1, text: "Ship the release notes", created_at: now, target_bundle: "com.tinyspeck.slackmacgap" },
    { id: 2, text: "An app Keebye has no icon for", created_at: now, target_bundle: "com.example.notebook" },
    { id: 3, text: "No app known", created_at: now, target_bundle: null },
  ];
  await boot();
  const cards = [...el("home-recent").querySelectorAll<HTMLElement>("li.recent-card")];
  expect(cards).toHaveLength(3);
  expect([...cards[0].children].map(part => part.className || part.localName)).toEqual(["time", "recent-app", "recent-text", "recent-actions"]);
  expect(cards[0].querySelector("time")!.dateTime).toBe(new Date(now).toISOString());
  expect(cards[0].querySelector(".recent-text")!.textContent).toBe("Ship the release notes");
  expect([...cards[0].querySelectorAll(".recent-actions button")].map(button => button.className)).toEqual(["correct", "recent-copy"]);
  expect(cards[0].querySelector(".correct")?.textContent).toBe("Correct");
  expect(cards[0].querySelector(".correct")?.getAttribute("aria-label")).toBe("Correct dictation: Ship the release notes");
  // Only the icon is drawn. Its name is the tooltip and what a screen reader says.
  const app = (card: HTMLElement) => card.querySelector<HTMLElement>(".recent-app");
  expect([app(cards[0])!.textContent, app(cards[0])!.title, app(cards[0])!.dataset.initial]).toEqual(["Slack", "Slack", undefined]);
  expect(app(cards[0])!.querySelector("img")).not.toBeNull();
  expect([app(cards[1])!.textContent, app(cards[1])!.title, app(cards[1])!.dataset.initial]).toEqual(["Notebook", "Notebook", "N"]);
  expect(app(cards[2])).toBeNull();
});

const todayKey = (d = new Date()) => `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;

test("Home shows today's words, dictations, pace and time saved from the local counts", async () => {
  replies.insights_stats = () => ({ words_total: 9000, dictations_total: 300, wpm: 150, streak_current: 2, streak_longest: 5,
    days: [{ date: "2020-01-01", words: 5, dictations: 1 }, { date: todayKey(), words: 1200, dictations: 24 }] });
  replies.history_list = () => [{ id: 1, text: "only one in the recent list", created_at: Date.now() }];
  await boot();
  expect(el("home-words").textContent).toBe((1200).toLocaleString());
  expect(el("home-dictations").textContent).toBe("24");
  expect(el("home-wpm").textContent).toBe("150");
  // 1,200 words typed at 40 wpm is 30 minutes; spoken at 150 wpm, 8.
  expect(el("home-saved").textContent).toBe("22 min");
});

test("pointing at a number or a dictation on Home says what it is, with its live value", async () => {
  const now = Date.now();
  replies.insights_stats = () => ({ words_total: 9000, dictations_total: 300, wpm: 150, streak_current: 2, streak_longest: 5,
    days: [{ date: todayKey(), words: 1200, dictations: 24 }] });
  replies.history_list = () => [
    { id: 1, text: "Ship the release notes", created_at: now, target_bundle: "com.tinyspeck.slackmacgap" },
    { id: 2, text: "[command] send", created_at: now },
  ];
  await boot();
  const said = (id: string) => el(id).closest<HTMLElement>("[data-hover]")?.dataset.hover;
  expect(said("home-words")).toBe(`Words spoken today: ${(1200).toLocaleString()}. Counted on this device.`);
  expect(said("home-dictations")).toBe("Dictations saved today: 24. Spoken commands are not counted.");
  // All saved dictations, not only today's.
  expect(said("home-wpm")).toBe("Speaking pace: average of your saved dictations, 150 words per minute");
  expect(said("home-saved")).toBe("Time saved today: 22 min, compared with typing 40 words per minute");
  expect(said("home-hotkey")).toBe("Your dictation shortcut. You can change it in Settings.");
  const [row, command] = el("home-recent").querySelectorAll<HTMLElement>("li");
  const at = row.querySelector("time")!.textContent;
  expect([...row.querySelectorAll<HTMLElement>("[data-hover]")].map(node => node.dataset.hover)).toEqual([
    `Dictated at ${at}: 4 words`, "Dictated into Slack", "Fix a misheard word and teach it to the Dictionary", "Copies this dictation"]);
  expect(command.querySelector("time")!.dataset.hover).toBe(`Spoken command at ${at}`);
});

test("Drafts says where the words go, in which order the keys count and what paste does", async () => {
  Object.assign(backend, { factory_target: true, factory_destination: "claude", hotkey: "Fn", factory_modifier: "Option" });
  await boot();
  expect(el("draft-enabled").dataset.hover).toBe("On. Turning it off clears unsent drafts.");
  expect(el("draft-output").dataset.hover).toBe("Where your words go with this shortcut");
  expect(el("start-shortcut").dataset.hover).toBe("⌥ Option first. The other way round starts a normal dictation.");
  expect(el("desktop-paste").dataset.hover).toBe("Brings Claude forward and pastes this text. It does not press Send.");
  Object.assign(backend, { factory_target: false });
  events["settings-changed"]({ payload: undefined }); await settle();
  expect(el("draft-enabled").dataset.hover).toBe("Off. Turn it on to use the second shortcut.");
  expect(el("draft-output").dataset.hover).toBe("Nothing goes anywhere yet. This shortcut is not active.");
});

test("the status on Home says why, and its button what it does", async () => {
  const said = () => [el("home-status").dataset.hover, el("home-status-action").dataset.hover];
  await boot();
  expect(said()).toEqual(["Sign-in, permissions, shortcut and speech model are all in order", "Pick a different dictation key in Settings"]);
  replies.dictation_availability = () => ({ available: false, reason: "disabled" });
  events["dictation-availability"]({ payload: undefined }); await settle();
  expect(said()).toEqual(["Dictation was switched off in the Keebye menu", "Switches dictation on again"]);
  replies.dictation_availability = () => { throw new Error("offline"); };
  events["dictation-availability"]({ payload: undefined }); await settle();
  expect(said()).toEqual([undefined, undefined]);
});

test("the day's numbers read as words beside Today and stay away when there is nothing to count", async () => {
  const stats = (words: number, dictations: number, wpm: number | null) => () => ({ words_total: words, dictations_total: dictations, wpm,
    streak_current: 1, streak_longest: 1, days: [{ date: todayKey(), words, dictations }] });
  replies.insights_stats = stats(1, 1, null);
  replies.history_list = () => [{ id: 1, text: "Yes", created_at: Date.now() }];
  await boot();
  const line = document.querySelector<HTMLElement>(".today-head .today-stats")!;
  const read = () => [...line.querySelectorAll<HTMLElement>(".today-stat:not([hidden])")]
    .map(part => part.querySelector("dd")!.textContent + " " + part.querySelector("dt")!.textContent);
  // Without measured speech there is no pace, so no dash stands in for one.
  await vi.waitFor(() => expect(read()).toEqual(["1 word", "1 dictation"]));
  expect(line.hidden).toBe(false);
  replies.insights_stats = stats(1200, 24, 150);
  events["history-updated"]({ payload: null });
  await vi.waitFor(() => expect(read()).toEqual([(1200).toLocaleString() + " words", "24 dictations", "150 wpm", "22 min saved"]));
  replies.insights_stats = stats(0, 0, 150);
  replies.history_list = () => [];
  events["history-updated"]({ payload: null }); await settle();
  expect(line.hidden).toBe(true);
});

test("Insights says when its numbers appear until there is something to count", async () => {
  replies.insights_stats = () => ({ words_total: 0, dictations_total: 0, wpm: null, streak_current: 0, streak_longest: 0, days: [{ date: todayKey(), words: 0, dictations: 0 }] });
  await boot();
  el("tab-insights").click(); await settle();
  const shown = () => [el("insights-empty").hidden, el("insights-body").hidden];
  expect(shown()).toEqual([false, true]);
  replies.insights_stats = () => ({ words_total: 12, dictations_total: 1, wpm: null, streak_current: 1, streak_longest: 1, days: [{ date: todayKey(), words: 12, dictations: 1 }] });
  events["history-updated"]({ payload: null }); await settle();
  expect(shown()).toEqual([true, false]);
});

test("a paused history says so above the list, and the privacy note stays below it", async () => {
  replies.history_list = () => [{ id: 1, text: "Said before the pause", created_at: Date.now() }];
  await boot();
  const note = el("home-history-note");
  const above = () => !!(note.compareDocumentPosition(el("home-recent")) & Node.DOCUMENT_POSITION_FOLLOWING);
  expect(above()).toBe(false);
  backend.history_enabled = false;
  events["settings-changed"]({ payload: undefined }); await settle();
  expect(note.textContent).toContain("History is paused");
  expect(above()).toBe(true);
  backend.history_enabled = true;
  events["settings-changed"]({ payload: undefined }); await settle();
  expect(above()).toBe(false);
});

test("on Free, Home offers drafts only for the apps a Free account can use", async () => {
  backend.factory_target = false;
  await boot();
  expect(el("home-talk-text").textContent).toBe("The draft shortcut is off. Turn it on to draft for ChatGPT or Claude.");
  // The keys were left with coding tasks, which this account cannot start. That is no reason to name Pro here.
  backend.factory_target = true;
  events["settings-changed"]({ payload: null }); await settle();
  expect(el("home-talk-title").textContent).toBe("Draft by voice");
  expect(el("home-talk-text").textContent).toBe("The draft shortcut is off. Turn it on to draft for ChatGPT or Claude.");
  chooseDestination("claude"); await settle();
  expect(el("home-talk-title").textContent).toBe("Draft in Claude");
  backend.factory_destination = "tasks";
  events["settings-changed"]({ payload: null });
  events["auth-state-changed"]({ payload: { ...auth("pro", PRO), session_revision: 2 } }); await settle();
  expect(el("home-talk-title").textContent).toBe("Start a coding task");
});

test("Home counts today from the recent list when the insights command is missing", async () => {
  const now = Date.now();
  replies.history_list = () => [
    { id: 1, text: "three words here", created_at: now },
    { id: 2, text: "and two", created_at: now },
    { id: 3, text: "yesterday is not counted", created_at: now - 2 * 86400000 },
  ];
  await boot();
  expect(el("home-words").textContent).toBe("5");
  expect(el("home-dictations").textContent).toBe("2");
  expect(el("home-wpm").textContent).toBe("—");
  expect(el("home-saved").textContent).toBe("—");
});

test("each Today row copies its own text and says so, and a refused clipboard fails quietly", async () => {
  replies.history_list = () => [{ id: 1, text: "Ship the release notes", created_at: Date.now() }];
  await boot();
  const copy = el("home-recent").querySelector<HTMLButtonElement>("li.recent-card button.recent-copy")!;
  expect(copy.getAttribute("aria-label")).toBe("Copy dictation: Ship the release notes");
  copy.click(); await settle();
  expect(clipboard).toHaveBeenCalledWith("Ship the release notes");
  expect(copy.getAttribute("aria-label")).toBe("Copied");
  clipboard.mockRejectedValueOnce(Error("denied"));
  copy.click(); await settle();
  expect(copy.getAttribute("aria-label")).toBe("Could not copy");
  expect(el("status").textContent).toBe("");
});

test("Home's list has a View all link to history and an empty state that says what to do", async () => {
  await boot();
  expect(el("home-history").textContent).toBe("View all");
  expect(el("home-history-message").hidden).toBe(false);
  expect(el("home-history-message").dataset.kind).toBe("empty");
  expect(el("home-history-message").textContent).toContain("Hold your key");
});

test("appName turns a bundle id into a short app name", async () => {
  const { appName } = await import("../src/dashboard");
  expect(appName("com.apple.Safari")).toBe("Safari");
  expect(appName("com.microsoft.VSCode")).toBe("VS Code");
  expect(appName("com.googlecode.iterm2")).toBe("iTerm2");
  expect(appName("com.openai.codex")).toBe("ChatGPT");
  expect(appName("com.openai.chat")).toBe("ChatGPT");
  // These ids end in a word that names nothing, such as "Desktop" or "Browser".
  expect(["com.figma.Desktop", "company.thebrowser.Browser", "com.brave.Browser", "com.microsoft.edgemac", "com.microsoft.teams2", "us.zoom.xos"].map(appName))
    .toEqual(["Figma", "Arc", "Brave", "Edge", "Teams", "Zoom"]);
  expect(appName("com.example.notes-app")).toBe("Notes app");
  expect(appName("")).toBe("");
});

test("Free users see the upgrade card; See plans opens pricing; Pro users see a badge instead", async () => {
  await boot();
  expect(el("upgrade-card").hidden).toBe(false); expect(el("sidebar-pro").hidden).toBe(true);
  expect(el("upgrade-text").textContent).toBe("Coding agents side by side, spoken commands, 25 languages and translation.");
  el("upgrade-plans").click(); await settle();
  expect(calls("auth_open_site")).toEqual([{ path: "/#pricing" }]);
  expect(el("sidebar-plan").textContent).toBe("Free plan");
  // A developer override reports Pro by label while the entitlement still says free.
  events["auth-state-changed"]({ payload: { ...auth("free", PRO), plan_label: "Pro (dev)" } }); await settle();
  expect(el("upgrade-card").hidden).toBe(true); expect(el("sidebar-pro").hidden).toBe(false);
  expect(el("sidebar-plan").textContent).toBe("Pro (dev)"); expect(el("sidebar-pro").textContent).toBe("Pro (dev)");
  events["auth-state-changed"]({ payload: { ...auth("pro", FREE), plan_label: "Free" } }); await settle();
  expect(el("upgrade-card").hidden).toBe(false); expect(el("sidebar-plan").textContent).toBe("Free");
});

// --- Invite friends ------------------------------------------------------------

test("Invite friends is a page of its own, found in the sidebar and by search, and asks the server nothing", async () => {
  await boot();
  el("tab-invite").click(); await settle();
  expect(el("panel-invite").hidden).toBe(false); expect(el("context-title").textContent).toBe("Invite friends");
  expect(el("invite-hint").textContent).toMatch(/^Click into the text, hold .+ and say it in your own words\.$/);
  expect(ipc.invoke.mock.calls.map(([command]) => command)).not.toContain("referral_info");
  el("tab-home").click(); findSetting("invite"); await settle();
  expect(el("panel-invite").hidden).toBe(false); expect(document.activeElement).toBe(el("invite-text"));
  const words = el<HTMLTextAreaElement>("invite-text");
  const first = words.value;
  words.value = "Only from Ada"; words.dispatchEvent(new Event("input", { bubbles: true }));
  events["auth-state-changed"]({ payload: { authenticated: false, user: null, entitlement: null } }); await settle();
  expect(words.value).toBe(first);
});

// --- Integrations --------------------------------------------------------------

test("Integrations shows one category at a time from its own list", async () => {
  await boot(); el("tab-integrations").click(); await settle();
  const cats = [...document.querySelectorAll<HTMLButtonElement>(".int-cat")];
  expect(cats.map(cat => cat.textContent!.trim())).toEqual(["Factory", "Terminal mode", "Agent tools", "Developer"]);
  expect(el("int-factory").hidden).toBe(false); expect(el("int-terminal").hidden).toBe(true);
  cats[1].click();
  expect(el("int-terminal").hidden).toBe(false); expect(el("int-factory").hidden).toBe(true);
  expect(cats[1].getAttribute("aria-current")).toBe("true");
  expect([...document.querySelectorAll("#int-targets .int-row .int-title")].map(node => node.textContent)).toEqual(["Terminal", "iTerm2", "Claude Code", "Codex"]);
  expect([...document.querySelectorAll("#int-targets .int-row img")].map(node => node.getAttribute("src")?.split("/").pop())).toEqual(["terminal.png", "iterm.png", "claude-code.png", "codex.png"]);
});

test.each(["free", "pro"] as const)("Windows offers the terminal switches for Keebye's own terminals and nothing that needs a Mac (%s)", async plan => {
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Windows NT 10.0; Win64; x64");
  Object.assign(backend, { terminal_mode: true, voice_commands: true, recognition_hints: false });
  replies.auth_get_state = () => auth(plan, plan === "free" ? FREE : PRO);
  replies.supported_targets = () => ({ terminals: ["Windows Terminal", "Command Prompt", "PowerShell"], agents: ["claude", "codex"] });
  await boot(); el("tab-integrations").click(); await settle();
  expect(el("status").textContent).toBe("");
  for (const id of ["panel-integrations", "upgrade-card", "panel-account", "panel-settings"]) {
    expect(el(id).textContent, id).not.toMatch(/project names|Where it works|\bReturn\b/i);
  }
  const cats = [...document.querySelectorAll<HTMLButtonElement>(".int-cat")];
  expect(cats.map(cat => cat.textContent!.trim())).toEqual(["Factory", "Terminal mode", "Agent tools", "Developer"]);
  el("tab-home").click();
  for (const query of ["project names", "PowerShell"]) {
    findSetting(query);
    expect(el("search-results").textContent, query).toBe("No setting by that name.");
    expect(el("panel-integrations").hidden, query).toBe(true);
  }
  cats[1].click();
  for (const id of ["terminal-mode", "voice-commands"]) {
    const row = el(id).closest<HTMLElement>(".int-row")!, hint = el(`${id}-hint`).textContent!;
    expect(row.dataset.locked, id).toBe(String(plan === "free"));
    expect(hint).toMatch(/^In a terminal you open in Keebye, /); expect(hint.match(/[.!?](\s|$)/g), id).toHaveLength(1);
  }
  expect(document.getElementById("int-targets")).toBeNull();
  if (plan === "pro") {
    el("terminal-mode").click(); await settle(); expect(backend.terminal_mode).toBe(false);
    el("terminal-mode").click(); await settle();
    el("voice-commands").click(); await settle(); expect(backend.voice_commands).toBe(false);
    el("voice-commands").click(); await settle();
  }
  // Ask by voice works on Windows, and saving it keeps the other choices.
  cats[2].click();
  expect(el("int-agents").hidden).toBe(false);
  expect(el("agents-can-ask").closest<HTMLElement>(".int-row")!.dataset.locked).toBe(String(plan === "free"));
  el("agents-can-ask").click(); await settle();
  expect(el("agents-can-ask").checked).toBe(true);
  expect(backend).toMatchObject({ agents_can_ask: true, terminal_mode: true, voice_commands: true, recognition_hints: false });
});

test("the plan is found on Account, permissions and app updates on Settings", async () => {
  await boot();
  findSetting("billing"); await settle();
  expect(el("panel-account").hidden).toBe(false); expect(el("account-pass").contains(document.activeElement)).toBe(true);
  for (const [query, group] of [["Accessibility", "permissions-title"], ["Permissions", "permissions-title"], ["App updates", "updates-title"]]) {
    el("tab-home").click();
    findSetting(query); await settle();
    expect(el("panel-settings").hidden, query).toBe(false);
    expect(el(group).closest(".group")!.contains(document.activeElement), query).toBe(true);
  }
});

test("Windows never names a place or a key that only a Mac has", async () => {
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Windows NT 10.0; Win64; x64");
  await boot();
  // A line for the Mac stays in the page, always hidden.
  expect(el("home-paste-hint").hidden).toBe(true); el("home-paste-hint").remove();
  expect(document.body.textContent).not.toMatch(/System Settings|[Mm]enu bar|Accessibility|\bReturn\b|Finder|[⌘⌥⌃]|[Kk]eychain|macOS/);
  expect(el("autostart-hint").textContent).toBe("Starts Keebye in the notification area when you log in.");
  expect(el("history-encrypted-hint").textContent).toBe("Encrypts saved history with a key in Windows Credential Manager; a change applies after you restart Keebye.");
});

test("Free users see Pro badges and Unlock with Pro instead of the switches", async () => {
  Object.assign(backend, { factory_target: false, terminal_mode: false, voice_commands: false, agents_can_ask: false });
  await boot(); el("tab-integrations").click(); await settle();
  for (const id of ["terminal-mode", "voice-commands", "agents-can-ask"]) {
    const row = el(id).closest<HTMLElement>(".int-row")!;
    expect(row.dataset.locked).toBe("true");
    expect(row.querySelector<HTMLElement>(".pro-badge")!.hidden).toBe(false);
    expect(el(id).hidden).toBe(true);
    const unlock = row.querySelector<HTMLButtonElement>(".int-unlock")!;
    expect(unlock.hidden).toBe(false); expect(unlock.textContent).toBe("Unlock with Pro");
  }
  for (const unlock of document.querySelectorAll<HTMLButtonElement>(".int-unlock")) {
    const title = document.getElementById(unlock.getAttribute("aria-describedby") ?? "");
    expect(title?.classList.contains("int-title")).toBe(true);
    expect(unlock.closest(".int-row")!.contains(title)).toBe(true);
  }
  document.querySelector<HTMLButtonElement>(".int-unlock")!.click(); await settle();
  expect(calls("auth_open_site")).toEqual([{ path: "/#pricing" }]);
});

test("with an overdue Pro check, Integrations lead to the check in Account and sell nothing, and drafts go on", async () => {
  Object.assign(backend, { terminal_mode: false, factory_target: true });
  replies.auth_get_state = () => ({ ...auth("pro", Object.fromEntries(Object.keys(PRO).map(key => [key, false]))), premium_verification_required: true, plan_label: "Pro, check needed" });
  await boot(); el("tab-factory").click(); await settle();
  expect(visible(el("panel-factory"))).not.toMatch(/\bPro\b|Unlock/);
  expect(el("factory-lede").textContent).toBe("Choose ChatGPT or Claude for your second shortcut.");
  const offers = [...document.querySelectorAll<HTMLButtonElement>(".int-unlock")];
  expect(offers.map(offer => offer.textContent)).toEqual(offers.map(() => "Check Pro access"));
  offers[0].click(); await settle();
  expect(el("panel-account").hidden).toBe(false);
  expect(document.activeElement).toBe(el("account-retry"));
  expect(calls("auth_open_site")).toEqual([]);
  // Once the check is done or the plan is gone, the usual offer is back.
  events["auth-state-changed"]({ payload: auth("free", { aiFactory: false, terminalMode: false }) }); await settle();
  expect(offers[0].textContent).toBe("Unlock with Pro");
});

test("a Free user whose Pro setting is still on keeps its switch to turn it off, beside Unlock with Pro", async () => {
  Object.assign(backend, { terminal_mode: true, factory_target: false });
  await boot(); el("tab-integrations").click(); await settle();
  const row = el("terminal-mode").closest<HTMLElement>(".int-row")!;
  expect(row.dataset.locked).toBe("true");
  expect(el("terminal-mode").hidden).toBe(false);
  expect(row.querySelector<HTMLElement>(".int-unlock")!.hidden).toBe(false);
  expect(row.querySelector<HTMLElement>(".int-status")!.hidden).toBe(true);
  el("terminal-mode").click(); await settle();
  expect(backend.terminal_mode).toBe(false);
  expect(el("terminal-mode").hidden).toBe(true);
});

test("Pro users get the switches, with On/Off and Installed statuses", async () => {
  replies.auth_get_state = () => auth("pro", PRO);
  await boot(); el("tab-integrations").click(); await settle();
  const row = el("terminal-mode").closest<HTMLElement>(".int-row")!;
  expect(row.dataset.locked).toBe("false");
  expect(row.querySelector<HTMLElement>(".pro-badge")!.hidden).toBe(true);
  expect(row.querySelector<HTMLElement>(".int-unlock")!.hidden).toBe(true);
  expect(el("terminal-mode").hidden).toBe(false);
  expect(row.querySelector(".int-status")!.textContent).toBe("On");
  el("terminal-mode").checked = false; el("terminal-mode").dispatchEvent(new Event("change")); await settle();
  expect(backend.terminal_mode).toBe(false);
  expect(row.querySelector(".int-status")!.textContent).toBe("Off");
  expect(document.querySelector('[data-agent="claude"] .int-status')!.textContent).toBe("Installed");
  expect(document.querySelector('[data-agent="codex"] .int-status')!.textContent).toBe("Not installed");
  expect([...document.querySelectorAll<HTMLElement>("[data-agent] .int-status")].map(status => status.dataset.hover))
    .toEqual(["Keebye found this command on your computer", "Keebye did not find this command on your computer"]);
});

test("an older backend without the Pro flags leaves every feature unlocked", async () => {
  replies.auth_get_state = () => auth("pro", { canary: true, localLlm: true });
  await boot();
  expect(document.querySelectorAll('.int-row[data-locked="true"]')).toHaveLength(0);
});

test("Developer gives the exact keebye mcp setup commands to copy", async () => {
  replies.agent_tool_path = () => "/Users/guest/Keebye Dev.app/Contents/MacOS/keebye";
  await boot(); el("tab-integrations").click();
  document.querySelector<HTMLButtonElement>('.int-cat[data-cat="developer"]')!.click(); await settle();
  expect(el("mcp-command-claude").textContent).toBe("claude mcp add --transport stdio --scope user keebye -- '/Users/guest/Keebye Dev.app/Contents/MacOS/keebye' mcp");
  expect(el("mcp-command-codex").textContent).toBe("codex mcp add keebye -- '/Users/guest/Keebye Dev.app/Contents/MacOS/keebye' mcp");
  document.querySelector<HTMLButtonElement>('[data-copy="mcp-command-claude"]')!.click(); await settle();
  expect(clipboard).toHaveBeenCalledWith(el("mcp-command-claude").textContent);
});

// --- Settings ------------------------------------------------------------------

test("Settings keeps General, Speech, Factory and Notices as grouped lists", async () => {
  await boot(); el("tab-settings").click();
  const groups = [...document.querySelectorAll("#panel-settings .group-title")].map(node => node.textContent);
  expect(groups).toEqual(["Dictation", "Permissions", "Speech", "Factory", "Notices", "History", "Setup", "App updates"]);
  for (const id of ["dictation-mode", "insert-mode", "stt-engine", "polish-mode", "task-agent", "history-enabled", "autostart"]) {
    expect(el(id).closest("[role='tabpanel']")?.id).toBe("panel-settings");
  }
});

test("Languages are chips that save the codes the user speaks", async () => {
  await boot(); el("tab-settings").click();
  const chip = (code: string) => document.querySelector<HTMLButtonElement>(`#language-chips [data-lang="${code}"]`)!;
  expect(chip("en").getAttribute("aria-pressed")).toBe("true");
  chip("ro").click(); await settle();
  expect(backend.languages).toEqual(["en", "ro"]);
  expect(chip("ro").getAttribute("aria-pressed")).toBe("true");
  chip("en").click(); await settle();
  expect(backend.languages).toEqual(["ro"]);
  chip("ro").click(); await settle();
  expect(backend.languages).toEqual(["ro"]);
});

test("Re-run setup resets the onboarding step and opens onboarding", async () => {
  backend.onboarding_step = 4;
  replies.open_onboarding = () => undefined;
  await boot(); el("tab-settings").click();
  el("rerun-setup").click(); await settle();
  expect(backend.onboarding_step).toBe(0);
  expect(calls("open_onboarding")).toHaveLength(1);
});

test("Re-run setup falls back to the open-onboarding event on an older backend", async () => {
  await boot();
  el("rerun-setup").click(); await settle();
  expect(ipc.emit).toHaveBeenCalledWith("open-onboarding");
});

test("Speech shows what this Mac is and the engine it suits, and nothing without the command", async () => {
  replies.system_profile = () => ({ chip: "Apple M3 Pro", memory_gb: 36, cores: 12, recommended: { engine: "parakeet_fp32", label: "Parakeet Max", size_mb: 2400, reason: "Plenty of memory for the most accurate model." } });
  await boot();
  expect(el("system-profile").hidden).toBe(false);
  expect(el("system-profile").textContent).toBe("This Mac: Apple M3 Pro, 36 GB. Suggested model: Parakeet Max");
  vi.resetModules(); document.documentElement.innerHTML = readFileSync("settings.html", "utf8");
  delete replies.system_profile;
  await boot();
  expect(el("system-profile").hidden).toBe(true);
});

test("model advice follows the chosen languages and work without changing the saved model", async () => {
  backend.languages = ["ro-RO", "de"];
  replies.system_profile = () => ({ chip: "Apple M2", memory_gb: 16, recommended: { label:
    backend.languages?.some(lang => lang.startsWith("ro")) || backend.use_cases?.includes("terminal")
      ? "December" : "Standard" } });
  await boot();
  expect(el("system-profile").textContent).toContain("December");
  const language = (code: string) => document.querySelector<HTMLButtonElement>('#language-chips [data-lang="' + code + '"]')!;
  language("en").click(); await settle();
  expect(backend.languages).toEqual(["ro", "de", "en"]);
  language("ro").click(); await settle();
  expect(backend.languages).toEqual(["de", "en"]);
  expect(el("system-profile").textContent).toContain("Standard");
  backend.use_cases = ["terminal"];
  events["settings-changed"]({ payload: null }); await settle();
  expect(el("system-profile").textContent).toContain("December");
  expect(backend.stt_engine).toBe("parakeet_int8");
  expect(calls("start_model_download")).toHaveLength(0);
  const hits = calls("system_profile").length;
  events["settings-changed"]({ payload: null }); await settle();
  expect(calls("system_profile")).toHaveLength(hits);
});

test("translation keeps hardware information without suggesting a dictation-only model", async () => {
  replies.auth_get_state = () => auth("pro", PRO);
  replies.system_profile = () => ({ chip: "M2", memory_gb: 16, recommended: { label: "Parakeet December" } });
  Object.assign(backend, { languages: ["ro"], stt_language: "ro" });
  await boot();
  expect(el("system-profile").textContent).toContain("Parakeet December");
  const reads = calls("system_profile").length;
  Object.assign(backend, { stt_engine: "canary", translate_to_english: true });
  events["settings-changed"]({ payload: null }); await settle();
  expect(el("system-profile").textContent).toBe("This Mac: M2, 16 GB");
  expect(el("engine-build-hint").textContent).toBe("");
  expect(el("translate-english").checked).toBe(true);
  Object.assign(backend, { stt_engine: "parakeet_int8", translate_to_english: false });
  events["settings-changed"]({ payload: null }); await settle();
  expect(el("system-profile").textContent).toContain("Parakeet December");
  expect(calls("system_profile")).toHaveLength(reads);
  expect(calls("start_model_download")).toHaveLength(0);
});

test.each(["canary", "canary_202612"])("translation on %s ignores a delayed recommendation for the previous engine", async engine => {
  let finish!: (p: unknown) => void;
  replies.auth_get_state = () => auth("pro", PRO);
  replies.system_profile = () => new Promise(done => { finish = done; });
  await boot();
  Object.assign(backend, { stt_engine: engine, stt_language: "ro", translate_to_english: true });
  events["settings-changed"]({ payload: null }); await settle();
  finish({ chip: "Unknown", memory_gb: 0, recommended: { label: "Standard" } }); await settle();
  expect(el("system-profile").hidden).toBe(true);
  expect(el("system-profile").textContent).toBe("");
});

test("a delayed model recommendation cannot overwrite newer advice", async () => {
  let resolve!: (p: unknown) => void;
  replies.system_profile = () => new Promise(done => { resolve = done; });
  await boot();
  replies.system_profile = () => ({ chip: "Apple M2", memory_gb: 16, recommended: { label: "December" } });
  backend.languages = ["ro"];
  events["settings-changed"]({ payload: null }); await settle();
  resolve({ chip: "Unknown", memory_gb: 0, recommended: { label: "Old" } }); await settle();
  expect(el("system-profile").textContent).toContain("December");
});

test("reconciling identical history keeps a user's click and keyboard focus", async () => {
  const item = { id: 8, text: "Check the spelling", created_at: Date.now(), target_bundle: null };
  replies.history_list = () => [{ ...item }];
  await boot();
  const correct = el("home-recent").querySelector<HTMLButtonElement>(".correct")!;
  correct.focus();
  events["history-updated"]({ payload: null });
  await settle();
  expect(document.activeElement).toBe(correct);
  item.text = "Different text at the same id";
  events["history-updated"]({ payload: null });
  await settle();
  expect(el("home-recent").textContent).toContain(item.text);
  expect(correct.isConnected).toBe(false);
});

function chooseDestination(to: string) {
  document.querySelector<HTMLInputElement>('#draft-modes input[value="' + to + '"]')!.click();
}

function writeDraft(text: string) {
  el("desktop-prompt").value = text;
  el("desktop-prompt").dispatchEvent(new Event("input"));
}

test("a free account can draft for either desktop app without a coding runtime or submission", async () => {
  replies.factory_paste = () => "Review in Claude before sending";
  await boot();
  el("tab-factory").click();
  chooseDestination("claude"); await settle();
  expect(backend.factory_destination).toBe("claude");
  expect(el("draft-desktop").hidden).toBe(false);
  expect(el("draft-enabled").checked).toBe(true);
  expect(el("desktop-note").textContent).toContain("Claude");
  writeDraft("Check this patch.\nKeep tabs.");
  el("desktop-prompt").dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", metaKey: true }));
  expect(calls("factory_paste")).toHaveLength(0);
  el("desktop-paste").click(); el("desktop-paste").click(); await settle();
  expect(calls("factory_paste")).toEqual([{ destination: "claude", text: "Check this patch.\nKeep tabs.", draftId: null }]);
  expect(el("desktop-status").textContent).toContain("Review in Claude");
  expect(calls("tasks_start")).toHaveLength(0);
  expect(calls("tasks_respond")).toHaveLength(0);
  chooseDestination("chatgpt"); await settle();
  expect(el("desktop-prompt").value).toBe("");
  expect(el("desktop-paste").disabled).toBe(true);
  writeDraft("Different draft.");
  chooseDestination("claude"); await settle();
  expect(el("desktop-prompt").value).toBe("Check this patch.\nKeep tabs.");
  events["auth-state-changed"]({ payload: { authenticated: false, user: null, entitlement: null } });
  await settle();
  expect(el("desktop-prompt").value).toBe("");
  expect(el("desktop-paste").disabled).toBe(true);
  chooseDestination("chatgpt"); await settle();
  expect(el("desktop-prompt").value).toBe("");
});

/** What a person can read or point at in a part of the page. */
function visible(root: HTMLElement): string {
  const copy = root.cloneNode(true) as HTMLElement;
  for (const node of copy.querySelectorAll("[hidden]")) node.remove();
  const said = [...copy.querySelectorAll<HTMLElement>("[data-hover], [aria-label]")]
    .map(node => `${node.dataset.hover ?? ""} ${node.getAttribute("aria-label") ?? ""}`);
  return [copy.textContent, ...said].join(" ");
}

test("a free account keeps its keys, both apps, unsent and typed drafts, and never meets Pro", async () => {
  // As a fresh install leaves it: off, with coding tasks as the destination.
  Object.assign(backend, { factory_target: false, factory_destination: "tasks" });
  replies.factory_paste = () => "Review in Claude before sending";
  await boot();
  el("tab-factory").click(); await settle();
  const panel = el("panel-factory");
  const plain = (when: string) => expect(visible(panel), when).not.toMatch(/\bPro\b|Unlock|agent|coding task/i);
  const offered = () => [...panel.querySelectorAll<HTMLInputElement>("#draft-modes input")]
    .filter(input => !input.closest("[hidden]")).map(input => input.value);
  plain("off");
  expect(offered()).toEqual(["chatgpt", "claude"]);
  // The switch alone is enough to draft: an app is chosen with it.
  el("draft-enabled").click(); await settle();
  expect(backend).toMatchObject({ factory_target: true, factory_destination: "chatgpt" });
  expect(document.querySelector<HTMLInputElement>("#draft-modes input:checked")?.value).toBe("chatgpt");
  expect(el("start-shortcut").hidden).toBe(false);
  plain("on");
  chooseDestination("claude"); await settle();
  expect(backend.factory_destination).toBe("claude");
  expect(el("draft-desktop").hidden).toBe(false);
  writeDraft("Check this patch.");
  el("desktop-paste").click(); await settle();
  replies.factory_drafts = () => [{ id: "held", destination: "claude", reason: "Claude was not open.", text: "Hello" }];
  events["factory-draft-ready"]({ payload: null }); await settle();
  expect(el("draft-recovery").hidden).toBe(false);
  document.querySelector<HTMLButtonElement>("[data-retry-draft]")!.click(); await settle();
  expect(calls("factory_paste")).toEqual([
    { destination: "claude", text: "Check this patch.", draftId: null },
    { destination: "claude", text: "Hello", draftId: "held" },
  ]);
  plain("in use");
  expect(calls("auth_open_site")).toHaveLength(0);
});

test("the dashboard says whether it holds unsent work each time it goes for the terminals", async () => {
  backend.factory_destination = "chatgpt";
  await boot();
  const goes = async () => {
    events["dashboard-content"]({ payload: false });
    await settle();
    return calls("dashboard_unsent").at(-1);
  };
  expect(await goes()).toEqual({ unsent: false });
  writeDraft("Summarize the release.");
  expect(await goes()).toEqual({ unsent: true });
  // Written for the other app, and out of sight now.
  chooseDestination("claude"); await settle();
  expect(el("desktop-prompt").value).toBe("");
  expect(await goes()).toEqual({ unsent: true });
  chooseDestination("chatgpt"); await settle();
  writeDraft("");
  expect(await goes()).toEqual({ unsent: false });
  replies.factory_drafts = () => [{ id: "draft1", destination: "chatgpt", reason: "ChatGPT was not open.", text: "Hello" }];
  events["factory-draft-ready"]({ payload: null }); await settle();
  expect(await goes()).toEqual({ unsent: true });
});

test("a coding task that runs does not bring the dashboard back when Terminals is closed", async () => {
  replies.auth_get_state = () => auth("pro", PRO);
  replies.tasks_list = () => [{ id:"job", label:"Fix parser", project:"parser", task:"Add tests",
    state:"running", updated_at:new Date().toISOString(), summary:null, question:null }];
  await boot();
  events["dashboard-content"]({ payload: false });
  await settle();
  expect(calls("dashboard_unsent").at(-1)).toEqual({ unsent: false });
});

test("the person's own words run in their own direction on Home, in the dictionary, a snippet and an unsent draft", async () => {
  Object.assign(backend, { factory_destination: "chatgpt", dictionary: [["שלום!", "שלום, עולם!"]], voice_snippets: [["החתימה שלי", "תודה, מאיה!"]] });
  replies.history_list = () => [{ id: 1, text: "שלום מאיה, אפשר להיפגש מחר?", created_at: Date.now(), target_bundle: null }];
  replies.factory_drafts = () => [{ id: "draft1", destination: "chatgpt", reason: "ChatGPT was not open.", text: "תסכם את זה." }];
  await boot();
  events["factory-draft-ready"]({ payload: null }); await settle();
  const words = [...document.querySelectorAll<HTMLElement>("#home-recent .recent-text, #dict-body td:not(:last-child), #snippet-list li > :not(.row), #draft-text-draft1")];
  expect(words.map(part => [part.localName, part.dir])).toEqual(
    [["p", "auto"], ["textarea", "auto"], ["td", "auto"], ["td", "auto"], ["strong", "auto"], ["p", "auto"]]);
  expect(el("dict-search").getAttribute("dir")).toBe("auto");
});

test("recovery fetches drafts only from the dashboard command and retries edited text once", async () => {
  Object.assign(backend, {factory_destination:"chatgpt"});
  await boot();
  let ready = false;
  replies.factory_drafts = () => [{ id:"draft1", destination:"chatgpt", reason:"Select the message box.", text:"<private> data" }];
  replies.factory_paste = () => { if (!ready) throw "Try again."; return "Review in ChatGPT before sending"; };
  events["factory-draft-ready"]({ payload: { text:"ignored" } }); await settle();
  expect(el("panel-factory").hidden).toBe(false);
  expect(el("draft-recovery").hidden).toBe(false);
  const text = el("draft-text-draft1");
  expect(text.value).toBe("<private> data");
  expect(el("unsent-list").querySelector("private")).toBeNull();
  text.value = "Revised"; text.dispatchEvent(new Event("input"));
  const retry = document.querySelector<HTMLButtonElement>("[data-retry-draft]")!;
  retry.click(); await settle();
  expect(el("draft-msg-draft1").textContent).toBe("Try again.");
  expect(text.value).toBe("Revised");
  chooseDestination("claude"); await settle();
  expect(retry.disabled).toBe(true);
  chooseDestination("chatgpt"); await settle();
  expect(retry.disabled).toBe(false);
  ready = true;
  retry.click(); await settle();
  expect(calls("factory_paste").at(-1)).toEqual({ destination:"chatgpt", draftId:"draft1", text:"Revised" });
  expect(el("draft-recovery").hidden).toBe(true);
});

test("an unsent draft for another destination says what Retry is waiting for", async () => {
  Object.assign(backend, {factory_destination:"chatgpt"});
  replies.factory_drafts = () => ["chatgpt", "claude"].map(destination => ({ id:destination, destination, reason:"Missing field", text:"Hello" }));
  await boot();
  const rows = () => [...document.querySelectorAll("#unsent-list article")].map(draft => [
    draft.querySelector<HTMLButtonElement>("[data-retry-draft]")!.disabled,
    [...draft.querySelectorAll<HTMLElement>(".row p:not([hidden])")].map(line => line.textContent).join(""),
  ]);
  expect(rows()).toEqual([[false, ""], [true, "Choose Claude above to retry."]]);
  chooseDestination("claude"); await settle();
  expect(rows()).toEqual([[true, "Choose ChatGPT above to retry."], [false, ""]]);
});

test("a double-click on Dismiss leaves the next unsent draft alone", async () => {
  Object.assign(backend, {factory_destination:"chatgpt"});
  let drafts = ["first", "second"].map(id => ({ id, destination:"chatgpt", reason:"Missing field", text:id }));
  replies.factory_drafts = () => drafts;
  replies.factory_discard = ({ draftId }) => { drafts = drafts.filter(draft => draft.id !== draftId); };
  await boot();
  // The second draft moves up under the pointer between the two clicks.
  for (const detail of [1, 2]) {
    document.querySelector("[data-dismiss]")!.dispatchEvent(new MouseEvent("click", { bubbles: true, detail }));
    await settle();
  }
  expect(calls("factory_discard")).toHaveLength(1);
  expect(el("draft-text-second").value).toBe("second");
});

test("the keyboard keeps its place in Drafts after saving, sending and dismissing", async () => {
  Object.assign(backend, {factory_destination:"chatgpt"});
  replies.factory_drafts = () => ["first", "second"].map(id => ({ id, destination:"chatgpt", reason:"Missing field", text:id }));
  replies.factory_discard = () => undefined;
  await boot();
  el("tab-factory").click();
  const to = (value: string) => document.querySelector<HTMLInputElement>(`#draft-modes input[value="${value}"]`)!;
  const inDraft = (id: string, action: string) => document.querySelector<HTMLButtonElement>(`#draft-${id} [data-${action}]`)!;
  const press = async (control: HTMLElement) => {
    control.focus(); control.click();
    // A browser takes the focus from a control that is switched off. jsdom leaves it there.
    if (control.matches(":disabled")) { const other = document.body.appendChild(document.createElement("button")); other.focus(); other.remove(); }
    await settle();
    return document.activeElement;
  };
  expect(await press(to("claude"))).toBe(to("claude"));
  expect(await press(to("chatgpt"))).toBe(to("chatgpt"));
  replies.factory_paste = () => { throw "Open ChatGPT."; };
  expect(await press(inDraft("first", "retry-draft"))).toBe(inDraft("first", "retry-draft"));
  replies.factory_paste = () => "Review in ChatGPT before sending";
  expect(await press(inDraft("first", "retry-draft"))).toBe(inDraft("second", "retry-draft"));
  // Enter that is still held down must not act on the control that the focus came to.
  for (const control of [inDraft("second", "retry-draft"), inDraft("second", "dismiss"), el("desktop-paste")]) {
    const held = new KeyboardEvent("keydown", { key: "Enter", repeat: true, bubbles: true, cancelable: true });
    control.dispatchEvent(held);
    expect(held.defaultPrevented).toBe(true);
  }
  expect(await press(inDraft("second", "dismiss"))).toBe(to("chatgpt"));
  // Someone who went on is left alone.
  let finish!: () => void;
  replies.set_settings = () => new Promise<void>(resolve => { finish = resolve; });
  await press(to("claude"));
  el("dashboard-search").focus();
  finish(); await settle();
  expect(document.activeElement).toBe(el("dashboard-search"));
});

test("the native deadline removes even an edited draft without polling or persisting it", async () => {
  vi.useFakeTimers();
  try {
    Object.assign(backend, {factory_destination:"chatgpt"});
    replies.factory_drafts = () => [{ id:"short", destination:"chatgpt", reason:"Missing field", text:"Original", expires_in_ms: 750 }];
    await boot();
    const before = calls("factory_drafts").length;
    el("draft-text-short").value = "private revision";
    await vi.advanceTimersByTimeAsync(749);
    expect(el("draft-text-short").value).toBe("private revision");
    await vi.advanceTimersByTimeAsync(1);
    expect(document.getElementById("draft-text-short")).toBeNull();
    expect(calls("factory_drafts")).toHaveLength(before);
    expect(el("draft-recovery").hidden).toBe(true);
  } finally { vi.clearAllTimers(); vi.useRealTimers(); }
});

test("when a draft expires under the keyboard, the focus goes to the destination and not to another draft", async () => {
  vi.useFakeTimers();
  try {
    Object.assign(backend, {factory_destination:"chatgpt"});
    replies.factory_drafts = () => [["short", 750], ["long", 5000]].map(([id, expires_in_ms]) => ({ id, destination:"chatgpt", reason:"Missing field", text:id, expires_in_ms }));
    await boot();
    el("tab-factory").click();
    document.querySelector<HTMLElement>("#draft-short [data-dismiss]")!.focus();
    await vi.advanceTimersByTimeAsync(750);
    expect(document.getElementById("draft-short")).toBeNull();
    expect(document.activeElement).toBe(document.querySelector('#draft-modes input[value="chatgpt"]'));
  } finally { vi.clearAllTimers(); vi.useRealTimers(); }
});

test("a successful retry invalidates a recovery already in flight and keeps edits frozen while sending", async () => {
  Object.assign(backend, {factory_destination:"chatgpt"});
  const draft = { id:"held", destination:"chatgpt", reason:"Select the message box.", text:"Original" };
  replies.factory_drafts = () => [draft];
  await boot();
  let resolve!: (value: unknown) => void;
  let sent!: (value: string) => void;
  replies.factory_drafts = () => new Promise(done => { resolve = done; });
  replies.factory_paste = () => new Promise<string>(done => { sent = done; });
  events["factory-draft-ready"]({ payload: null }); await settle();
  const field = el("draft-text-held");
  field.value = "Only this version"; field.dispatchEvent(new Event("input"));
  document.querySelector<HTMLButtonElement>("[data-retry-draft]")!.click(); await settle();
  expect(field.readOnly).toBe(true);
  sent("Review in ChatGPT"); await settle();
  resolve([draft]); await settle();
  expect(el("draft-recovery").hidden).toBe(true);
  expect(el("unsent-list").childElementCount).toBe(0);
});

test("switching drafts off removes voice recovery and a new sign-in forgets typed drafts for the same address", async () => {
  Object.assign(backend, {factory_destination:"chatgpt"});
  const draft = { id:"held", destination:"chatgpt", reason:"Missing field", text:"For one account" };
  replies.factory_drafts = () => [draft];
  await boot();
  expect(el("draft-recovery").hidden).toBe(false);
  el("draft-enabled").click(); await settle();
  expect(backend.factory_target).toBe(true);
  expect(el("draft-recovery").hidden).toBe(false);
  el("factory-off-confirm").click(); await settle();
  expect(backend.factory_target).toBe(false);
  expect(el("draft-recovery").hidden).toBe(true);
  expect(el("unsent-list").textContent).not.toContain("For one account");
  replies.factory_drafts = () => [];
  events["auth-state-changed"]({ payload: { ...auth("free",FREE), session_revision: 3 } }); await settle();
  writeDraft("For this login only");
  events["auth-state-changed"]({ payload: { ...auth("free",FREE), session_revision: 4 } }); await settle();
  expect(el("desktop-prompt").value).toBe("");
  writeDraft("Current login");
  events["auth-state-changed"]({ payload: { authenticated:false, session_revision: 3 } }); await settle();
  expect(el("desktop-prompt").value).toBe("Current login");
});

test("an unsent draft asks first when the shortcut is turned off", async () => {
  Object.assign(backend, { factory_target: true, factory_destination: "chatgpt" });
  await boot();
  writeDraft("Not sent yet");
  el("draft-enabled").click(); await settle();
  expect(el("factory-off-note").textContent).toBe("Turning off this shortcut clears your unsent drafts.Keep onTurn it off");
  expect(el("draft-enabled").checked).toBe(true);
  expect(document.activeElement?.id).toBe("factory-off-keep");
  el("factory-off-keep").dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
  expect(document.activeElement?.id).toBe("draft-enabled");
  expect(backend.factory_target).toBe(true);
  expect(el("factory-off-note")).toBeNull();
  el("draft-enabled").click(); await settle();
  el("factory-off-confirm").click(); await settle();
  expect(backend.factory_target).toBe(false);
  expect(el("factory-off-note")).toBeNull();
});

test("a signed-out draft confirmation cannot disable a new user's shortcut", async () => {
  backend.factory_destination = "chatgpt";
  await boot();
  writeDraft("About to leave");
  el("draft-enabled").click(); await settle();
  const confirm = el("factory-off-confirm");
  events["auth-state-changed"]({ payload: { authenticated:false, session_revision: 3 } }); await settle();
  expect(el("factory-off-note")).toBeNull();
  confirm.click(); await settle();
  expect(backend.factory_target).toBe(true);
});

test("a signing-out user never sees drafts from a slow recovery response", async () => {
  let resolve!: (v: unknown) => void;
  replies.factory_drafts = () => new Promise(done => { resolve = done; });
  await boot();
  events["auth-state-changed"]({ payload: { authenticated: false, user: null, entitlement: null } });
  resolve([{id: "other", destination: "claude", reason:"No field", text: "private"}]);
  await settle();
  expect(el("unsent-list").childElementCount).toBe(0);
  expect(el("draft-recovery").hidden).toBe(true);
});

test.each(["claude", "chatgpt", "tasks"] as const)("the %s shortcut follows Tap and Hold across Home, Drafts and Settings", async destination => {
  backend.factory_destination = destination;
  backend.factory_modifier = "RightOption";
  backend.dictation_mode = "tap";
  replies.auth_get_state = () => auth("pro", PRO);
  await boot();
  expect(el("factory-modifier").querySelector<HTMLOptionElement>('[value="RightOption"]')?.disabled).toBe(false);
  expect(el("dictation-mode-hint").textContent).toMatch(/quick tap.*recording.*Hold.*Tap again.*Escape.*cancel/i);
  const stop = "Tap Right Command again";
  const tap = /Right Option.*then tap Right Command/;
  expect(el("home-talk-text").textContent).toMatch(tap);
  expect(el("home-talk-text").textContent).toContain(stop);
  expect(el("start-shortcut-label").textContent).toMatch(/tap/i);
  expect(el("start-shortcut").getAttribute("aria-label")).toMatch(tap);
  for (const id of ["start-shortcut-note", "factory-shortcut"]) {
    expect(el(id).textContent).toMatch(tap);
    expect(el(id).textContent).toContain(stop);
    expect(el(id).textContent).not.toContain("Release");
    expect(el(id).textContent).toMatch(destination === "tasks" ? /review.*task/i : /draft/i);
  }
  expect(calls("set_settings")).toHaveLength(0);
  const mode = el("dictation-mode");
  mode.value = "hold";
  mode.dispatchEvent(new Event("change"));
  await settle();
  expect(backend.dictation_mode).toBe("hold");
  expect(backend.factory_destination).toBe(destination);
  expect(el("start-shortcut-label").textContent).toMatch(/hold/i);
  expect(el("start-shortcut-note").textContent).toMatch(destination === "tasks" ? /Release to review/ : /Release to paste/);
  for (const id of ["home-talk-text", "start-shortcut-note", "factory-shortcut"]) {
    expect(el(id).textContent).not.toContain(stop);
  }
  expect(calls("tasks_start")).toHaveLength(0);
  expect(calls("factory_paste")).toHaveLength(0);
});

test.each([["Fn", "RightOption"], ["RightOption", "Control"]])("reserves AltGr on Windows without replacing the saved %s and %s", async (hotkey, factory_modifier) => {
  replies.auth_get_state = () => auth("pro", PRO);
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Windows NT 10.0; Win64; x64");
  Object.assign(backend, { hotkey, factory_modifier });
  await boot();
  const select = document.querySelector<HTMLSelectElement>("#factory-modifier")!;
  expect(select.disabled).toBe(false);
  expect(select.value).toBe(factory_modifier);
  expect(select.selectedOptions[0].disabled).toBe(true);
  expect(el("start-shortcut").hidden).toBe(true);
  for (const id of ["home-talk-text", "start-shortcut-note", "factory-shortcut", "task-speak-hint"]) {
    expect(el(id).textContent).toMatch(/AltGr/);
  }
  expect(el("draft-quick").textContent).toMatch(/Right Shift.*Right Ctrl/);
  expect(calls("set_settings")).toHaveLength(0);
  el("draft-quick").click(); await settle();
  expect(backend.factory_modifier).toBe("RightShift");
  expect(backend.hotkey).toBe("Fn");
  expect(el("home-talk-text").textContent).toMatch(/Right Shift.*Right Ctrl/);
  expect(select.selectedOptions[0].disabled).toBe(false);
  expect(el("factory-shortcut").textContent).not.toContain("AltGr");
});

test.each(["chatgpt", "tasks"])("a custom shortcut is told apart from two equal keys on every page (%s)", async destination => {
  replies.auth_get_state = () => auth("pro", PRO);
  Object.assign(backend, { hotkey: "Custom", custom_hotkey: { code: "KeyK", ctrl: true, alt: false, shift: true, meta: false },
    factory_target: true, factory_destination: destination, factory_modifier: "Option" });
  await boot();
  for (const id of ["home-talk-text", "start-shortcut-note", "factory-shortcut", "task-speak-hint"]) {
    expect(el(id).textContent, id).toMatch(/^A custom shortcut always dictates\. Pick a single key to (draft|speak a task) with it\.$/);
  }
  expect(el("start-shortcut-label").textContent).toBe("Pick a single key");
  Object.assign(backend, { hotkey: "RightOption", factory_modifier: "RightOption" });
  events["settings-changed"]({ payload: null }); await settle();
  for (const id of ["home-talk-text", "start-shortcut-note", "factory-shortcut", "task-speak-hint"]) {
    expect(el(id).textContent, id).toMatch(/two different keys/);
  }
});

test("Windows keeps Right Alt as a trigger and offers Left Alt as a modifier", async () => {
  replies.auth_get_state = () => auth("pro", PRO);
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Windows NT 10.0; Win64; x64");
  backend.hotkey = "RightOption";
  backend.factory_modifier = "RightShift";
  await boot();
  expect(el("home-hotkey").textContent).toBe("Right Alt");
  expect(el("start-shortcut").textContent).toMatch(/Right Shift.*Right Alt/);
  const select = document.querySelector<HTMLSelectElement>("#factory-modifier")!;
  const option = (value: string) => select.querySelector<HTMLOptionElement>(`[value="${value}"]`)!;
  expect(option("RightOption").disabled).toBe(true);
  expect(option("Control").disabled).toBe(true);
  expect(option("Option").textContent).toBe("Left Alt");
  expect(option("Option").disabled).toBe(false);
  select.value = "Control";
  select.dispatchEvent(new Event("change")); await settle();
  expect(calls("set_settings")).toHaveLength(0);
  select.value = "Option";
  select.dispatchEvent(new Event("change")); await settle();
  expect(backend.factory_modifier).toBe("Option");
  expect(el("home-talk-text").textContent).toMatch(/Left Alt.*Right Alt/);
  backend.hotkey = "RightCmd";
  events["settings-changed"]({ payload: null }); await settle();
  expect(option("Control").disabled).toBe(false);
  expect(option("RightOption").disabled).toBe(true);
  expect(calls("set_settings")).toHaveLength(1);
});

test("the pending Windows shortcut describes its actual tap key before activation", async () => {
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Windows NT 10.0; Win64; x64");
  backend.factory_target = false;
  backend.dictation_mode = "tap";
  await boot();
  expect(el("draft-quick").getAttribute("aria-label")).toMatch(/Right Shift.*then tap Right Ctrl/);
  expect(el("start-shortcut-note").textContent).toContain("Turn this on");
  expect(calls("set_settings")).toHaveLength(0);
});

test("changing destination or choosing the quick pair leaves drafts off until enabled", async () => {
  backend.factory_target = false;
  await boot();
  chooseDestination("chatgpt"); await settle();
  el("draft-quick").click(); await settle();
  expect(backend.hotkey).toBe("RightCmd");
  expect(backend.factory_modifier).toBe("RightOption");
  expect(backend.factory_target).toBe(false);
  expect(el("start-shortcut").textContent).toContain("Right ⌥");
  expect(el("start-shortcut-note").textContent).toContain("Turn this on");
  writeDraft("Review");
  expect(el("desktop-paste").disabled).toBe(true);
  el("draft-enabled").click(); await settle();
  expect(backend.factory_target).toBe(true);
  expect(backend.factory_destination).toBe("chatgpt");
  expect(el("desktop-paste").disabled).toBe(false);
});

test.each([false, true])("saving the two-key preset keeps keyboard focus and the existing opt-in (%s)", async enabled => {
  backend.factory_target = enabled;
  backend.factory_destination = "claude";
  await boot();
  el("tab-factory").click();
  const quick = el("draft-quick");
  quick.focus();
  quick.click();
  await settle();
  expect(quick.hidden).toBe(true);
  expect(document.activeElement).toBe(enabled ? document.querySelector("#draft-modes input:checked") : el("draft-enabled"));
  expect(el("draft-enabled").checked).toBe(enabled);
  expect(el("start-shortcut-note").textContent).toMatch(/Right Option.*Right Command/);
  expect(el("start-shortcut").getAttribute("aria-label")).toMatch(/Right Option.*Right Command/);
  expect(backend.factory_target).toBe(enabled);
  expect(backend.factory_destination).toBe("claude");
  expect(calls("set_settings")).toHaveLength(1);
});

test("a delayed key-pair save does not steal focus after the user leaves Drafts", async () => {
  let finish!: () => void;
  replies.set_settings = () => new Promise<void>(resolve => { finish = resolve; });
  await boot();
  el("tab-factory").click();
  el("draft-quick").focus();
  el("draft-quick").click();
  await settle();
  el("dashboard-search").focus();
  finish();
  await settle();
  expect(document.activeElement).toBe(el("dashboard-search"));
});

test("a rejected destination save restores the current recipient and draft", async () => {
  backend.factory_destination = "claude";
  await boot();
  writeDraft("Keep my words.");
  replies.set_settings = () => { throw "Finish dictating first"; };
  chooseDestination("chatgpt"); await settle();
  expect(backend.factory_destination).toBe("claude");
  expect(document.querySelector<HTMLInputElement>('#draft-modes input:checked')?.value).toBe("claude");
  expect(el("desktop-prompt").value).toBe("Keep my words.");
  expect(el("desktop-paste").textContent).toBe("Paste in Claude");
});

test("Home and Drafts never teach an inactive key, and recover when it installs", async () => {
  replies.auth_get_state = () => auth("pro", PRO);
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Windows NT 10.0; Win64; x64");
  backend.hotkey = "Fn";
  backend.factory_modifier = "RightShift";
  replies.hotkey_status = () => ({ requested: "Fn", armed: "RightCmd" });
  await boot();
  expect(el("home-hotkey").textContent).toBe("Right Win");
  expect(el("home-status").textContent).toMatch(/previous shortcut/i);
  expect(el("home-talk-text").textContent).not.toContain("Right Ctrl");
  expect(el("start-shortcut").hidden).toBe(true);
  for (const id of ["start-shortcut-note", "factory-shortcut"]) {
    expect(el(id).textContent).toContain("Settings");
  }
  expect(el("task-speak-hint").textContent).toBe("Choose a working dictation shortcut before speaking a task.");
  events["hotkey-armed"]({ payload: { requested: "RightOption", armed: "RightOption" } });
  expect(el("home-hotkey").textContent).toBe("Right Win");
  events["hotkey-armed"]({ payload: { requested: "Fn", armed: "Fn" } });
  expect(el("home-hotkey").textContent).toBe("Right Ctrl");
  expect(el("home-status").textContent).toBe("Ready to dictate");
  expect(el("start-shortcut").hidden).toBe(false);
  expect(el("start-shortcut").textContent).toContain("Right Ctrl");
  expect(el("home-talk-text").textContent).toContain("Right Shift");
  expect(calls("set_settings")).toHaveLength(0);
});

test("an old shortcut query cannot override a newer refusal or mask a permission error", async () => {
  let finish!: (value: unknown) => void;
  replies.hotkey_status = () => new Promise(resolve => { finish = resolve; });
  await boot();
  events["hotkey-armed"]({ payload: { requested: "RightCmd", armed: null } });
  finish({ requested: "RightCmd", armed: "RightCmd" });
  await settle();
  expect(el("home-hotkey").textContent).toBe("—");
  expect(el("home-status").textContent).toMatch(/shortcut unavailable/i);
  expect(el("start-shortcut").hidden).toBe(true);
  replies.dictation_availability = () => ({ available: false, reason: "permissions" });
  events["dictation-availability"]({ payload: {} });
  await settle();
  expect(el("home-status-action").textContent).toBe("Review permissions");
  expect(el("home-status").textContent).toContain("Allow access");
});
