// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { lostClicks } from "./first-click";
import { hotkeyActive, hotkeyId } from "../src/hotkey-status";
import type { Settings } from "../src/settings-types";

const ipc = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn(), close: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: ipc.invoke }));
vi.mock("@tauri-apps/api/app", () => ({ getName: () => ipc.invoke("plugin:app|name") }));
vi.mock("@tauri-apps/api/event", () => ({ listen: ipc.listen }));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => ({ close: ipc.close }) }));

const html = readFileSync("onboarding.html", "utf8");
const MB = 1_000_000;

let backend: Settings & Record<string, unknown>;
let writes: Array<Settings & Record<string, unknown>>;
let perms: { microphone: boolean; accessibility: boolean };
let events: Record<string, (event: { payload: unknown }) => void>;
let calls: string[];
let overrides: Record<string, (args?: unknown) => unknown>;

async function settle() { for (let i = 0; i < 60; i++) await Promise.resolve(); }
const $ = <T extends HTMLElement = HTMLElement>(selector: string) => document.querySelector<T>(selector)!;
const visibleStep = () => document.querySelector<HTMLElement>(".ob-step:not([hidden])")!.dataset.step;
const next = () => $<HTMLButtonElement>("#ob-next");
async function clickNext() { next().click(); await settle(); }

async function boot(): Promise<void> {
  await import("../src/onboarding");
  await settle();
}

beforeEach(() => {
  vi.resetModules();
  vi.useFakeTimers();
  vi.setSystemTime(0);
  ipc.invoke.mockReset(); ipc.listen.mockReset(); ipc.close.mockReset();
  // Node's own (file-less) localStorage global shadows jsdom's; use a memory one.
  const store = new Map<string, string>();
  vi.stubGlobal("localStorage", {
    getItem: (key: string) => store.get(key) ?? null,
    setItem: (key: string, value: string) => { store.set(key, String(value)); },
    removeItem: (key: string) => { store.delete(key); },
    clear: () => store.clear(),
  });
  document.documentElement.innerHTML = html;
  backend = {
    hotkey: "RightCmd", engine: "auto", dictionary: [], voice_snippets: [], enhancement_default: true,
    per_app_enhancement: {}, restore_clipboard: true, onboarding_done: false, auto_gain: true,
    stt_engine: "parakeet_int8", polish_mode: "rule_based", stt_language: "en", translate_to_english: false,
    history_enabled: true, history_encrypted: true, insert_mode: "paste", terminal_mode: true,
    task_autonomy_cap: "edit", easy_start_tasks: [], agents_can_ask: false,
    dictation_mode: "hold", live_preview: true, recognition_hints: true, factory_target: false,
    factory_modifier: "Option",
  };
  writes = []; events = {}; calls = []; overrides = {};
  perms = { microphone: false, accessibility: false };
  ipc.close.mockResolvedValue(undefined);
  ipc.listen.mockImplementation(async (name: string, callback: (event: { payload: unknown }) => void) => {
    // Like the app: everyone who listens hears of it.
    const others = events[name];
    events[name] = others ? event => { others(event); callback(event); } : callback;
    return () => {};
  });
  ipc.invoke.mockImplementation(async (command: string, args?: { new?: Settings }) => {
    calls.push(command);
    if (overrides[command]) return overrides[command](args);
    switch (command) {
      case "open_dashboard": return;
      case "get_settings": return structuredClone(backend);
      case "settings_problem": return null;
      case "set_settings": { const value = structuredClone(args!.new!) as typeof backend; writes.push(value); backend = value; return; }
      case "permissions_status": return { ...perms };
      case "insertion_access": return perms.accessibility ? "granted" : "blocked";
      case "hotkey_status": return { requested: hotkeyId(backend), armed: hotkeyId(backend) };
      case "dictation_availability": return perms.microphone && perms.accessibility
        ? { available: true, reason: "ready" } : { available: false, reason: "permissions" };
      case "request_microphone": perms.microphone = true; return;
      case "request_accessibility": perms.accessibility = true; return;
      case "effective_model_status": return { status: "error" };
      case "llm_model_status": return { status: "error" };
      case "auth_get_state": return { authenticated: true, capabilities: { canary: false, localLlm: true } };
      case "system_profile": return { chip: "Apple M3 Pro", memory_gb: 36, cores: 12, recommended: { engine: "parakeet_int8", label: "Parakeet", size_mb: 671, reason: "Fast and accurate on Apple silicon." } };
      case "set_hotkey_capture": return 7;
      case "validate_custom_hotkey": case "start_effective_model_download": case "start_llm_download": return;
      default: throw new Error(`unknown command ${command}`);
    }
  });
});
afterEach(() => { vi.useRealTimers(); vi.unstubAllGlobals(); });

/** Where a step is saved. The numbers outlive a version, so they stay fixed. */
const STEP = { languages: 0, microphone: 1, typing: 2, shortcut: 3, setup: 4, download: 5, try: 6, done: 7 };
async function bootAt(step: keyof typeof STEP) {
  backend.onboarding_step = STEP[step];
  await boot();
}

/** Allow both, and leave the pages that asked for them. */
async function grantAndContinue() {
  perms = { microphone: true, accessibility: true };
  vi.advanceTimersByTime(1600); await settle();
  await clickNext();
  if (visibleStep() === "typing") await clickNext();
}

describe("step navigation", () => {
  it("starts on the languages with six progress dots and no Back", async () => {
    await boot();
    expect(visibleStep()).toBe("languages");
    expect(document.querySelectorAll("#ob-dots li")).toHaveLength(6);
    expect($("#ob-dots li:nth-child(1)").getAttribute("aria-current")).toBe("step");
    expect($("#ob-back").hidden).toBe(true);
    // No permission is needed to answer the first question.
    expect(next().disabled).toBe(false);
    await clickNext();
    expect(visibleStep()).toBe("microphone");
  });

  it("explains each permission beside its button", async () => {
    await bootAt("microphone");
    expect($("#perm-cloud").hidden).toBe(true);
    expect($("#perm-mic-btn").getAttribute("aria-describedby")).toBe("perm-mic-info");
    expect($("#perm-mic-info").textContent).toBe("Keebye listens while you dictate.");
    perms.microphone = true;
    vi.advanceTimersByTime(1600); await settle();
    await clickNext();
    expect(visibleStep()).toBe("typing");
    expect($("#perm-ax-btn").getAttribute("aria-describedby")).toBe("perm-ax-info");
    expect($("#perm-ax-info").textContent).toBe("macOS wants your permission for this.");
  });

  it("says why setup starts again when the saved settings could not be read", async () => {
    const problem = "Keebye could not read your settings, so it is starting with new ones.";
    overrides.settings_problem = () => problem;
    await boot();
    expect(visibleStep()).toBe("languages");
    expect($("#settings-problem").hidden).toBe(false);
    expect($("#settings-problem").textContent).toBe(problem);
    // It is still there after a look at the next step.
    await clickNext();
    $("#ob-back").click(); await settle();
    expect($("#settings-problem").textContent).toBe(problem);
  });

  it("does not repeat that on an ordinary start or when setup runs again", async () => {
    await boot();
    expect($("#settings-problem").hidden).toBe(true);
    vi.resetModules();
    document.documentElement.innerHTML = html;
    overrides.settings_problem = () => "Keebye could not read your settings.";
    backend.onboarding_done = true;
    await boot();
    expect($("#settings-problem").hidden).toBe(true);
  });

  it.each([["microphone", "microphone", "typing"], ["typing", "accessibility", "shortcut"]] as const)("lets the user pass %s by and never on Escape", async (page, grant, following) => {
    perms = { microphone: true, accessibility: true, [grant]: false };
    await bootAt(page);
    // The page asks for one thing, so going on without it stays quiet.
    expect(next().textContent).toBe("Skip for now");
    expect(next().classList.contains("primary")).toBe(false);
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", code: "Escape", bubbles: true }));
    await settle();
    expect(visibleStep()).toBe(page);
    await clickNext();
    expect(visibleStep()).toBe(following);
    // It can be found again.
    $("#ob-back").click(); await settle();
    expect(visibleStep()).toBe(page);
    perms = { microphone: true, accessibility: true };
    vi.advanceTimersByTime(1600); await settle();
    expect(next().textContent).toBe("Continue");
    expect(next().classList.contains("primary")).toBe(true);
  });

  it("does not take the keyboard away from Skip for now while it keeps checking", async () => {
    await bootAt("microphone");
    next().focus();
    vi.advanceTimersByTime(3200); await settle();
    expect(document.activeElement).toBe(next());
  });

  it("asks for one permission at a time, and moves the keyboard on to Continue", async () => {
    await bootAt("microphone");
    $("#perm-mic-btn").focus();
    $("#perm-mic-btn").click(); await settle();
    expect($("#perm-mic-btn").hidden).toBe(true);
    expect($("#perm-mic-ok").hidden).toBe(false);
    expect(document.activeElement).toBe(next());
    await clickNext();
    expect(visibleStep()).toBe("typing");
    expect($("#perm-ax-btn").textContent).toBe("Open System Settings");
    expect(next().textContent).toBe("Skip for now");
    $("#perm-ax-btn").focus();
    $("#perm-ax-btn").click(); await settle();
    expect($("#perm-ax-ok").hidden).toBe(false);
    expect(document.activeElement).toBe(next());
    await clickNext();
    expect(visibleStep()).toBe("shortcut");
  });

  it("explains the current step, keeps illustrative words decorative and resets the scrolling stage", async () => {
    await boot();
    expect($("#ob-sky").getAttribute("aria-hidden")).toBe("true");
    expect($("#ob-progress").textContent).toMatch(/Languages.*1 of 6/);
    $("#ob-stage").scrollTop = 265;
    await clickNext();
    expect($("#ob-progress").textContent).toMatch(/Microphone.*2 of 6/);
    expect($("#ob-stage").scrollTop).toBe(0);
    expect(document.activeElement).toBe($("#t-microphone"));
    $("#ob-stage").scrollTop = 89;
    $("#ob-back").click();
    expect($("#ob-stage").scrollTop).toBe(0);
    expect(document.activeElement).toBe($("#t-languages"));
  });

  it("provides an accessible scroll shortcut only for clipped content", async () => {
    await boot();
    const stage = $("#ob-stage");
    const more = $("#ob-more");
    expect(more.hidden).toBe(true);
    Object.defineProperties(stage, { scrollHeight: { value: 500 }, clientHeight: { value: 300 } });
    stage.scrollBy = vi.fn();
    stage.dispatchEvent(new Event("scroll"));
    expect(more.hidden).toBe(false);
    expect(stage.classList.contains("is-scrolled")).toBe(false);
    expect(more.textContent).toContain("More");
    more.click();
    expect(stage.scrollBy).toHaveBeenCalledWith({ top: 264, behavior: "auto" });
    stage.scrollTop = 200;
    stage.dispatchEvent(new Event("scroll"));
    expect(stage.classList.contains("is-scrolled")).toBe(true);
    expect(more.textContent).toContain("Top");
    more.click();
    expect(stage.scrollBy).toHaveBeenCalledWith({ top: -200, behavior: "auto" });
    stage.scrollTop = 0;
    stage.dispatchEvent(new Event("scroll"));
    expect(stage.classList.contains("is-scrolled")).toBe(false);
  });

  it("shows the example in the user's language once a key is chosen, keeping free text private", async () => {
    perms = { microphone: true, accessibility: true };
    Object.assign(backend, { languages: ["ro"], use_cases: ["agents", "other:private project 204"] });
    await bootAt("typing");
    expect($("#ob-sky").textContent).not.toContain("testele");
    await clickNext();
    expect($("#ob-said-text").textContent).toBe("rulează testele");
    expect($("#ob-typed-text").textContent).toBe("Rulează testele.");
    expect($("#ob-sky").textContent).not.toContain("private project");
    $("#ob-back").click();
    expect($("#ob-sky").textContent).not.toContain("testele");
  });

  it.each(["silent", "error"])("explains a %s request for typing and lets the user retry", async mode => {
    perms.microphone = true;
    overrides.request_accessibility = () => { if (mode === "error") throw Error("Unavailable"); };
    await bootAt("typing");
    const button = $("#perm-ax-btn");
    button.click();
    button.click();
    await settle();
    expect(calls.filter(c => c === "request_accessibility")).toHaveLength(1);
    // The page itself shows the way. Only a page that did not open needs words.
    expect($("#ob-note").textContent).toBe(mode === "error" ? "Open System Settings, then Privacy & Security, then Accessibility." : "");
    expect($("#perm-ax-info").textContent).toBe("Waiting for your choice in System Settings.");
    expect(next().textContent).toBe("Skip for now");
    delete overrides.request_accessibility;
    button.click(); await settle();
    expect(button.hidden).toBe(true);
    expect($("#ob-note").textContent).toBe("");
    expect(next().textContent).toBe("Continue");
  });

  it("goes forward and back, moving the current dot", async () => {
    await boot();
    await clickNext();
    expect(visibleStep()).toBe("microphone");
    expect($("#ob-dots li:nth-child(2)").getAttribute("aria-current")).toBe("step");
    expect($("#ob-dots li:nth-child(1)").dataset.state).toBe("done");
    expect($("#ob-back").hidden).toBe(false);
    $<HTMLButtonElement>("#ob-back").click(); await settle();
    expect(visibleStep()).toBe("languages");
  });

  it("slides forward on Continue and back on Back, with the title split into rising words", async () => {
    await boot();
    expect($(".ob-top")).toBeNull();
    const title = $("#t-languages");
    expect(title.textContent).toBe("Which languages do you speak?");
    expect(title.querySelectorAll(".w")).toHaveLength(5);
    await clickNext();
    expect($(".ob-stage").dataset.dir).toBe("forward");
    $<HTMLButtonElement>("#ob-back").click(); await settle();
    expect($(".ob-stage").dataset.dir).toBe("back");
  });

  it("saves the step it moves to", async () => {
    await boot();
    await clickNext();
    expect(writes.at(-1)?.onboarding_step).toBe(1);
    expect(localStorage.getItem("keebye.onboarding_step")).toBe("1");
  });
});

describe("resume", () => {
  it("resumes at the saved onboarding_step", async () => {
    backend.onboarding_step = 3; perms = { microphone: true, accessibility: true };
    await boot();
    expect(visibleStep()).toBe("shortcut");
    expect($("#ob-dots li:nth-child(4)").getAttribute("aria-current")).toBe("step");
  });

  it("falls back to the step kept locally when settings do not carry it", async () => {
    localStorage.setItem("keebye.onboarding_step", "3"); perms = { microphone: true, accessibility: true };
    await boot();
    expect(visibleStep()).toBe("shortcut");
  });

  it.each([
    [{ microphone: false, accessibility: false }, "microphone"],
    [{ microphone: false, accessibility: true }, "microphone"],
    [{ microphone: true, accessibility: false }, "typing"],
  ])("returns to the permission a resumed step finds missing: %j", async (missing, page) => {
    perms = missing;
    await bootAt("setup");
    expect(visibleStep()).toBe(page);
    await grantAndContinue();
    expect(visibleStep()).toBe("setup");
  });

  it("keeps the download step through an Accessibility restart without starting another transfer", async () => {
    backend.onboarding_step = 5;
    perms.microphone = true;
    await boot();
    expect(visibleStep()).toBe("typing");
    $<HTMLButtonElement>("#perm-ax-btn").click(); await settle();
    const save = calls.lastIndexOf("set_settings");
    expect(save).toBeGreaterThanOrEqual(0);
    expect(save).toBeLessThan(calls.indexOf("request_accessibility"));
    expect(writes.at(-1)?.onboarding_step).toBe(5);
    expect(localStorage.getItem("keebye.onboarding_step")).toBe("5");
    await grantAndContinue();
    expect(visibleStep()).toBe("download");
    expect(calls).not.toContain("start_effective_model_download");
    expect(calls).not.toContain("start_llm_download");
  });

  it("resumes Speech directly when an interrupted permission check recovers", async () => {
    backend.onboarding_step = 4;
    backend.languages = ["ro", "en"]; backend.use_cases = ["agents"];
    overrides.permissions_status = () => { throw "interrupted"; };
    await boot();
    expect(visibleStep()).toBe("microphone");
    expect(next().textContent).toBe("Skip for now");
    expect($("#ob-note").textContent).toContain("try again");
    expect(calls).not.toContain("system_profile");
    delete overrides.permissions_status;
    await grantAndContinue();
    expect(visibleStep()).toBe("setup");
    expect(document.activeElement).toBe($("#t-setup"));
    expect(backend.languages).toEqual(["ro", "en"]);
    expect(backend.use_cases).toEqual(["agents"]);
    $("#ob-back").click(); await settle();
    expect(visibleStep()).toBe("shortcut");
    expect(next().textContent).toBe("Continue");
  });
});

describe("permissions polling", () => {
  beforeEach(() => { backend.onboarding_step = STEP.typing; perms.microphone = true; });
  const polls = () => calls.filter(name => name === "permissions_status").length;

  it("retries a failed insertion probe instead of showing an enabled badge", async () => {
    perms.accessibility = true;
    overrides.insertion_access = () => { throw "interrupted"; };
    await boot();
    expect($("#perm-ax-ok").hidden).toBe(true);
    expect($("#ob-note").textContent).toContain("try again");
    expect(next().textContent).toBe("Skip for now");
    delete overrides.insertion_access;
    vi.advanceTimersByTime(1500); await settle();
    expect(next().textContent).toBe("Continue");
  });

  it("identifies the running Mac build before a user goes to System Settings", async () => {
    overrides["plugin:app|name"] = () => "Keebye Local";
    overrides.request_accessibility = () => {};
    await boot();
    expect($("#typing-way").textContent).toContain("Keebye Local");
    expect(calls).not.toContain("request_accessibility");
    $("#perm-ax-btn").click(); await settle();
    expect(next().textContent).toBe("Skip for now");
  });

  it("keeps a completed account on a single repair page and returns directly to Home", async () => {
    backend.onboarding_done = true;
    backend.onboarding_step = 7;
    await boot();
    expect(visibleStep()).toBe("typing");
    expect($("#ob-progress").textContent).toBe("Restore access");
    expect($("#ob-dots").hidden).toBe(true);
    expect(next().textContent).toBe("Open dashboard");
    expect($("#ob-back").hidden).toBe(true);
    expect($("#perm-ax-btn").hidden).toBe(false);
    $("#perm-ax-btn").click(); await settle();
    expect($("#perm-ax-ok").hidden).toBe(false);
    await clickNext();
    expect(calls.filter(c => c === "open_dashboard")).toHaveLength(1);
    expect(ipc.close).toHaveBeenCalledOnce();
    expect(writes).toEqual([]);
  });

  it("lets a returning user manage settings without granting or pretending to enable dictation", async () => {
    backend.onboarding_done = true;
    backend.onboarding_step = 7;
    perms.accessibility = true;
    overrides.insertion_access = () => "blocked";
    overrides.open_dashboard = () => { throw Error("not available"); };
    await boot();
    expect($("#perm-ax-ok").hidden).toBe(true);
    expect(next().disabled).toBe(false);
    await clickNext();
    vi.advanceTimersByTime(1500); await settle();
    expect($("#ob-note").textContent).toContain("dashboard");
    expect(ipc.close).not.toHaveBeenCalled();
    delete overrides.open_dashboard;
    await clickNext();
    expect(ipc.close).toHaveBeenCalledOnce();
    expect(calls).not.toContain("request_accessibility");
    expect(writes).toEqual([]);
  });

  it("repairs both permissions of a completed account, one after the other", async () => {
    backend.onboarding_done = true;
    backend.onboarding_step = 7;
    perms.microphone = false;
    await boot();
    expect(visibleStep()).toBe("microphone");
    expect($("#perm-intro").textContent).toContain("Your settings are saved.");
    // The dashboard stays within reach without any permission.
    expect(next().disabled).toBe(false);
    expect(next().textContent).toBe("Open dashboard");
    $("#perm-mic-btn").click(); await settle();
    expect(next().textContent).toBe("Continue");
    await clickNext();
    expect(visibleStep()).toBe("typing");
    expect($("#ob-progress").textContent).toBe("Restore access");
    expect($("#typing-intro").textContent).toContain("Your settings are saved.");
    $("#perm-ax-btn").click(); await settle();
    await clickNext();
    expect(ipc.close).toHaveBeenCalledOnce();
    expect(writes).toEqual([]);
  });

  it("preserves an explicit setup replay from Settings on a completed account", async () => {
    backend.onboarding_done = true;
    backend.onboarding_step = 0;
    perms.microphone = false;
    await boot();
    expect($("#ob-dots").hidden).toBe(false);
    expect(visibleStep()).toBe("languages");
    await clickNext();
    expect(visibleStep()).toBe("microphone");
    expect(next().textContent).toBe("Skip for now");
  });

  it("does not mistake listener access for permission to insert text", async () => {
    perms.accessibility = true;
    overrides.insertion_access = () => "blocked";
    await boot();
    expect($("#perm-ax-ok").hidden).toBe(true);
    expect($("#perm-ax-btn").textContent).toBe("Request typing access");
    expect($("#perm-ax-info").textContent).toBe("Keebye is in the list, but may not type yet.");
    expect(next().textContent).toBe("Skip for now");
    overrides.insertion_access = () => "granted";
    vi.advanceTimersByTime(1500); await settle();
    expect($("#perm-ax-btn").hidden).toBe(true);
    expect($("#perm-ax-ok").textContent).toBe("Allowed");
    expect(next().textContent).toBe("Continue");
  });

  it("labels a selected-app grant without requiring control of all apps", async () => {
    perms.accessibility = true;
    overrides.insertion_access = () => "selected";
    await boot();
    expect($("#perm-ax-ok").textContent).toBe("Selected apps");
    expect($("#perm-ax-info").textContent).toBe("Keebye types only in the apps you chose. You can add more in System Settings.");
    expect(next().textContent).toBe("Continue");
  });

  it.each(["denied", "blocked"])("explains beside the button how to restore a %s microphone, and forgets it on grant", async outcome => {
    perms = { microphone: false, accessibility: true };
    backend.onboarding_step = STEP.microphone;
    overrides.request_microphone = () => { if (outcome === "denied") throw "Request denied"; };
    overrides.open_system_page = () => undefined;
    await boot();
    expect($("#perm-mic-btn").textContent).toBe("Allow microphone");
    $("#perm-mic-btn").focus();
    $("#perm-mic-btn").click(); await settle();
    expect(next().textContent).toBe("Skip for now");
    // macOS shows its question once. Whoever refused it before sees nothing.
    expect($("#perm-mic-info").textContent).toBe("Choose Allow in the window macOS shows. If there is none, turn on Keebye in System Settings.");
    expect($("#ob-note").textContent).toBe("");
    window.dispatchEvent(new Event("focus")); await settle();
    expect($("#perm-mic-info").textContent).toBe("macOS keeps the microphone closed. Turn on Keebye under Privacy & Security, Microphone. If macOS wants to reopen Keebye, let it. You come back to this page.");
    expect($("#perm-mic-btn").textContent).toBe("Open System Settings");
    $("#perm-mic-btn").click(); await settle();
    expect(calls.filter(command => command === "request_microphone")).toHaveLength(1);
    expect(ipc.invoke).toHaveBeenCalledWith("open_system_page", { page: "microphone" });
    perms.microphone = true;
    window.dispatchEvent(new Event("focus")); await settle();
    expect($("#perm-mic-info").textContent).not.toContain("System Settings");
    expect(next().textContent).toBe("Continue");
    expect(document.activeElement).toBe(next());
  });

  it("says how to open the microphone page by hand when it does not open", async () => {
    perms = { microphone: false, accessibility: true };
    backend.onboarding_step = STEP.microphone;
    overrides.request_microphone = () => undefined;
    overrides.open_system_page = () => { throw "Open System Settings, then Privacy & Security, then Microphone."; };
    await boot();
    $("#perm-mic-btn").click(); await settle();
    $("#perm-mic-btn").click(); await settle();
    expect($("#ob-note").textContent).toBe("Open System Settings, then Privacy & Security, then Microphone.");
  });

  it("discards old Enabled badges as soon as review begins and retries a failed check", async () => {
    perms = { microphone: true, accessibility: true };
    backend.onboarding_step = 6;
    await boot();
    perms.microphone = false;
    events["dictation-availability"]({ payload: { available: false, reason: "permissions" } }); await settle();
    let reject!: () => void;
    overrides.permissions_status = () => new Promise((_resolve, fail) => { reject = () => fail("offline"); });
    $("#try-recover").click();
    expect(visibleStep()).toBe("microphone");
    expect($("#perm-mic-ok").hidden && $("#perm-ax-ok").hidden).toBe(true);
    reject(); await settle();
    expect(next().textContent).toBe("Skip for now");
    expect($("#ob-note").textContent).toMatch(/permissions.*(again|retry)/i);
    delete overrides.permissions_status;
    vi.advanceTimersByTime(1600); await settle();
    expect($("#ob-note").textContent).toBe("");
    expect($("#perm-mic-btn").hidden).toBe(false);
    $("#perm-mic-btn").click(); await settle();
    expect(next().textContent).toBe("Return to practice");
    await clickNext();
    expect(visibleStep()).toBe("try");
  });

  it("ignores an earlier failed check after permission was confirmed", async () => {
    await boot();
    let reject!: () => void;
    overrides.permissions_status = () => new Promise((_resolve, fail) => { reject = () => fail("offline"); });
    window.dispatchEvent(new Event("focus"));
    delete overrides.permissions_status;
    perms = { microphone: true, accessibility: true };
    window.dispatchEvent(new Event("focus")); await settle();
    reject(); await settle();
    expect(next().textContent).toBe("Continue");
    expect($("#ob-note").textContent).toBe("");
  });

  it("goes straight to typing when the review finds only that missing", async () => {
    perms = { microphone: true, accessibility: true };
    await bootAt("try");
    perms.accessibility = false;
    events["dictation-availability"]({ payload: { available: false, reason: "permissions" } }); await settle();
    $("#try-recover").click(); await settle();
    expect(visibleStep()).toBe("typing");
    perms.accessibility = true;
    vi.advanceTimersByTime(1600); await settle();
    expect(next().textContent).toBe("Return to practice");
    await clickNext();
    expect(visibleStep()).toBe("try");
  });

  it("stops checking once both permissions are granted", async () => {
    await boot();
    perms.accessibility = true;
    vi.advanceTimersByTime(1600); await settle();
    const after = polls();
    vi.advanceTimersByTime(15_000); await settle();
    expect(polls()).toBe(after);
    expect(next().textContent).toBe("Continue");
  });

  it("does not check while another step is showing", async () => {
    perms = { microphone: true, accessibility: true }; backend.onboarding_step = 3;
    await boot();
    const after = polls();
    vi.advanceTimersByTime(15_000); await settle();
    expect(polls()).toBe(after);
  });

  it("checks again when the user comes back to a permission that is missing", async () => {
    perms = { microphone: true, accessibility: true }; backend.onboarding_step = STEP.shortcut;
    await boot();
    perms = { microphone: true, accessibility: false };
    const before = polls();
    $("#ob-back").click();
    expect(next().disabled).toBe(true);
    expect($("#perm-ax-ok").hidden).toBe(true);
    // A press before the answer goes nowhere.
    await clickNext();
    expect(visibleStep()).toBe("typing");
    expect($("#perm-ax-ok").hidden).toBe(true);
    const after = polls();
    expect(after).toBeGreaterThan(before);
    vi.advanceTimersByTime(1600); await settle();
    expect(polls()).toBeGreaterThan(after);
    expect(next().textContent).toBe("Skip for now");
  });
});

describe("typing in other apps", () => {
  const way = () => [...document.querySelectorAll<HTMLElement>("#typing-way .ob-way:not([hidden]) li")].map(step => step.textContent!.replace(/\s+/g, " ").trim());
  beforeEach(() => { perms = { microphone: true, accessibility: false }; overrides.request_accessibility = () => undefined; });

  it("shows the way through the page of this macOS, in the words that stand there", async () => {
    overrides.typing_page = () => "override";
    await bootAt("typing");
    expect(way()).toEqual([
      "Open System Settings at System & App Protection Override.",
      "Press + below the list and choose Keebye under Recently Requested.",
      "Pick Override System Protections to dictate in every app. For single apps, pick Choose Apps and set each one to Always.",
    ]);
    expect(document.querySelector<HTMLElement>('[data-typing-page="override"] .ob-sys')!.textContent).toContain("Recently Requested");
    expect(document.querySelector<HTMLElement>('[data-typing-page="accessibility"]')!.hidden).toBe(true);
  });

  it("shows the switch of an older macOS", async () => {
    overrides.typing_page = () => "accessibility";
    await bootAt("typing");
    expect(way()).toEqual(["Open System Settings at Accessibility.", "Turn on the switch beside Keebye."]);
    expect(document.querySelector<HTMLElement>('[data-typing-page="override"]')!.hidden).toBe(true);
  });

  it("says what the access is for, because macOS warns about it", async () => {
    await bootAt("typing");
    expect($("#typing-why").textContent).toBe("macOS warns you, because this access is wide. Keebye uses it to notice your key, find the text field and type your words.");
  });

  it("notices the grant by itself and puts the way aside", async () => {
    await bootAt("typing");
    $("#perm-ax-btn").focus();
    $("#perm-ax-btn").click(); await settle();
    expect($("#typing-way").hidden).toBe(false);
    perms.accessibility = true;
    vi.advanceTimersByTime(1500); await settle();
    expect($("#perm-ax-info").textContent).toBe("Keebye can type where your cursor is.");
    expect($("#typing-way").hidden).toBe(true);
    expect($("#typing-why").hidden).toBe(true);
    expect(document.activeElement).toBe(next());
  });

  it("offers one more way when the switch is on and nothing happens", async () => {
    await bootAt("typing");
    vi.advanceTimersByTime(30_000); await settle();
    expect($("#perm-ax-info").textContent).toBe("macOS wants your permission for this.");
    $("#perm-ax-btn").click(); await settle();
    vi.advanceTimersByTime(19_500); await settle();
    expect($("#perm-ax-info").textContent).toBe("Waiting for your choice in System Settings.");
    vi.advanceTimersByTime(3_000); await settle();
    expect($("#perm-ax-info").textContent).toBe("Already allowed? Turn Keebye off and on again there, or quit and reopen Keebye. You come back to this page.");
    perms.accessibility = true;
    vi.advanceTimersByTime(1500); await settle();
    expect($("#perm-ax-info").textContent).toBe("Keebye can type where your cursor is.");
  });
});

describe("the microphone", () => {
  type Reading = { name: string | null; level: number; state: string };
  const hear = (reading: Reading) => events["microphone-check"]({ payload: reading });
  const info = () => $("#perm-mic-info").textContent;
  const checks = () => ipc.invoke.mock.calls.filter(([name]) => name === "microphone_check").map(([, args]) => args.on);
  beforeEach(() => {
    perms = { microphone: true, accessibility: true };
    overrides.microphone_check = () => undefined;
    vi.spyOn(document, "hasFocus").mockReturnValue(true);
  });
  afterEach(() => vi.restoreAllMocks());

  it("shows the selected microphone and says when it hears a voice", async () => {
    await bootAt("microphone");
    expect(checks()).toEqual([true]);
    hear({ name: "Studio Display Microphone", level: 0, state: "connecting" });
    expect($("#mic-name").textContent).toBe("Studio Display Microphone");
    expect(info()).toBe("Opening the microphone…");
    hear({ name: "Studio Display Microphone", level: 0.001, state: "listening" });
    expect(info()).toBe("Say something, for example good morning.");
    hear({ name: "Studio Display Microphone", level: 0.05, state: "heard" });
    expect(info()).toBe("Keebye hears you.");
    expect($("#perm-mic-ok").textContent).toBe("Works");
    expect($("#mic-sound").hidden).toBe(true);
    await clickNext();
    expect(checks()).toEqual([true, false]);
  });

  it.each([
    ["quiet", "No voice heard yet. Say something. If you did, come closer or raise the input level."],
    ["silent", "No sound arrives. The microphone may be muted, or another one is selected."],
    ["none", "No microphone is connected. Connect one or choose one in the sound settings."],
  ])("names one way out for a microphone that is %s, without holding anyone back", async (state, text) => {
    overrides.open_system_page = () => undefined;
    await bootAt("microphone");
    hear({ name: state === "none" ? null : "USB Audio", level: 0, state });
    expect(info()).toBe(text);
    expect($("#mic-name").textContent).toBe(state === "none" ? "Microphone" : "USB Audio");
    // Nobody may have spoken yet, and then nothing is wrong with the microphone.
    expect($("#perm-mic-ok").hidden).toBe(state !== "quiet");
    expect($("#mic-sound").hidden).toBe(false);
    $("#mic-sound").click(); await settle();
    expect(ipc.invoke).toHaveBeenCalledWith("open_system_page", { page: "sound" });
    expect(next().disabled).toBe(false);
    expect(next().textContent).toBe("Continue");
  });

  it("listens again when the user comes back from the sound settings", async () => {
    await bootAt("microphone");
    window.dispatchEvent(new Event("blur"));
    // The app ends the check with the focus. A late reading changes nothing.
    hear({ name: "USB Audio", level: 0.1, state: "heard" });
    expect(info()).not.toBe("Keebye hears you.");
    window.dispatchEvent(new Event("focus")); await settle();
    expect(checks()).toEqual([true, true]);
  });

  it("does not open a microphone before it is allowed, or on another step", async () => {
    perms.microphone = false;
    await bootAt("microphone");
    expect(checks()).toEqual([]);
    perms.microphone = true;
    vi.advanceTimersByTime(1600); await settle();
    expect(checks()).toEqual([true]);
    await clickNext();
    window.dispatchEvent(new Event("focus")); await settle();
    expect(checks()).toEqual([true, false]);
  });

  it("draws the voice in the line above, and keeps it still for reduced motion", async () => {
    for (const reduce of [false, true]) {
      vi.resetModules();
      events = {};
      document.documentElement.innerHTML = html;
      vi.stubGlobal("matchMedia", (query: string) => ({ matches: query.includes("no-preference") ? !reduce : reduce, addEventListener() {}, removeEventListener() {} }));
      await bootAt("microphone");
      const last = () => [...document.querySelectorAll("#ob-sky .ob-sound path")].at(-1)!.getAttribute("d");
      const drawn = last();
      hear({ name: "USB Audio", level: 0.2, state: "heard" });
      expect(last() === drawn).toBe(reduce);
      expect(Number($("#perm-mic").style.getPropertyValue("--level")) > 0.5).toBe(!reduce);
      await clickNext();
      expect(last()).toBe(drawn);
    }
  });

  it("explains the half second before the key and when the microphone closes", async () => {
    await bootAt("microphone");
    expect($("#mic-note").textContent).toContain("half a second before you press the key");
    expect($("#mic-note").textContent).toContain("orange dot");
    expect($("#mic-note").textContent).toContain("five minutes");
  });
});

describe("languages", () => {
  async function profile(step: number) {
    perms = { microphone: true, accessibility: true };
    backend.onboarding_step = step;
    await boot();
  }

  it("starts a new user with the languages of the computer that it can hear", async () => {
    overrides.system_languages = () => ["ro-RO", "en-RO", "ja-JP", "en-US"];
    await boot();
    expect([...document.querySelectorAll<HTMLElement>("#lang-picked button")].map(chip => chip.dataset.code)).toEqual(["ro", "en"]);
    expect($("#lang-lede").textContent).toContain("your computer");
    await clickNext();
    expect(backend.languages).toEqual(["ro", "en"]);
  });

  it("takes them from the web view where the system does not tell", async () => {
    vi.spyOn(navigator, "languages", "get").mockReturnValue(["de-DE", "de", "en-US"]);
    await boot();
    expect([...document.querySelectorAll<HTMLElement>("#lang-picked button")].map(chip => chip.dataset.code)).toEqual(["de", "en"]);
    vi.restoreAllMocks();
  });

  it("says so when the computer speaks a language Keebye does not know yet", async () => {
    overrides.system_languages = () => ["tr-TR"];
    await boot();
    expect($("#lang-hint").textContent).toBe("Keebye does not understand Turkish yet.");
    expect([...document.querySelectorAll<HTMLElement>("#lang-picked button")].map(chip => chip.dataset.code)).toEqual(["en"]);
  });

  it("does not guess over languages that were chosen before", async () => {
    overrides.system_languages = () => ["de-DE"];
    backend.languages = ["fr"];
    await boot();
    expect([...document.querySelectorAll<HTMLElement>("#lang-picked button")].map(chip => chip.dataset.code)).toEqual(["fr"]);
    expect($("#lang-lede").textContent).not.toContain("your computer");
  });

  it("persists the accepted default language on a new profile with an empty native list", async () => {
    backend.languages = [];
    await profile(STEP.languages);
    await clickNext();
    expect(backend.languages).toEqual(["en"]);
    expect(backend.onboarding_step).toBe(STEP.microphone);
    expect(writes).toHaveLength(1);
  });

  it("leaves a language set elsewhere intact when accepting a previously empty profile", async () => {
    backend.languages = [];
    await profile(STEP.languages);
    backend.languages = ["ro"];
    await clickNext();
    expect(backend.languages).toEqual(["ro"]);
  });

  it("keeps chosen languages visible across searches and leaves translation off until configured", async () => {
    backend.languages = ["en", "ro", "zz"];
    await profile(STEP.languages);
    const search = $<HTMLInputElement>("#lang-search");
    search.value = "French"; search.dispatchEvent(new Event("input"));
    $('#lang-list input[value="fr"]').click();
    expect($("#lang-picked").textContent).toMatch(/English.*Romanian.*French/);
    $('#lang-picked button[data-code="en"]').click();
    expect($<HTMLInputElement>('#lang-list input[value="en"]').checked).toBe(false);
    expect($("#lang-hint").textContent).toBe("");
    await clickNext();
    expect(backend.languages).toEqual(["ro", "fr", "zz"]);
    expect(backend.translate_to_english).toBe(false);
    expect(backend.stt_language).toBe("en");
    expect(backend.onboarding_step).toBe(STEP.microphone);
    expect(writes).toHaveLength(1);
    expect(localStorage.getItem("keebye.onboarding_step")).toBe("1");
  });

  it("keeps chosen order while adding a single search result by keyboard and deduplicating locales", async () => {
    backend.languages = ["ro-RO", "en", "ro", "legacy"];
    await profile(STEP.languages);
    const search = $<HTMLInputElement>("#lang-search");
    const select = (query: string) => {
      search.value = query;
      search.dispatchEvent(new Event("input"));
      search.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter" }));
    };
    expect($("#lang-picked").textContent).toMatch(/Romanian.*English/);
    select("fr_CA");
    expect(search.value).toBe("");
    expect($("#lang-status").textContent).toContain("French added");
    select("romana");
    expect($("#lang-status").textContent).toContain("Already selected");
    expect($("#lang-picked").textContent).toMatch(/Romanian.*English.*French/);
    expect(writes).toHaveLength(0);
    await clickNext();
    expect(backend.languages).toEqual(["ro", "en", "fr", "legacy"]);
  });

  it("does not submit an ambiguous search or a composition, and reaches a match without a pointer", async () => {
    await profile(STEP.languages);
    const search = $<HTMLInputElement>("#lang-search");
    const key = (key: string, isComposing = false) => search.dispatchEvent(new KeyboardEvent("keydown", { key, isComposing }));
    search.value = "an"; search.dispatchEvent(new Event("input")); key("Enter");
    expect(search.value).toBe("an");
    search.value = "romana"; search.dispatchEvent(new Event("input")); key("Enter", true);
    expect($("#lang-picked").textContent).not.toContain("Romanian");
    key("ArrowDown");
    expect(document.activeElement).toBe($('#lang-list input[value="ro"]'));
    search.focus(); key("Escape");
    expect(search.value).toBe("");
    expect($("#lang-list").querySelectorAll("[hidden]")).toHaveLength(0);
    expect(document.activeElement).toBe(search);
    expect(visibleStep()).toBe("languages");
  });

  it("gives selections and search results one tab stop each while keeping the whole grid keyboard accessible", async () => {
    backend.languages = ["en", "ro", "fr"];
    await profile(STEP.languages);
    const key = (key: string) => document.activeElement!.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true }));
    const tabStop = (group: string) => [...document.querySelectorAll<HTMLElement>(group + " :is(button,input)")].filter(el => el.tabIndex === 0);
    expect(tabStop("#lang-picked")).toEqual([$('#lang-picked button[data-code="en"]')]);
    expect(tabStop("#lang-list")).toEqual([$('#lang-list input[value="en"]')]);
    tabStop("#lang-picked")[0].focus();
    key("ArrowRight");
    expect(document.activeElement).toBe($('#lang-picked button[data-code="ro"]'));
    key("ArrowDown");
    expect(document.activeElement).toBe($("#lang-search"));
    key("ArrowDown"); key("ArrowRight"); key("ArrowDown");
    expect(document.activeElement).toBe($('#lang-list input[value="hr"]'));
    key("End");
    expect(tabStop("#lang-list")).toEqual([$('#lang-list input[value="uk"]')]);
    key("Home"); key("ArrowUp");
    expect(document.activeElement).toBe($("#lang-search"));
    expect(writes).toHaveLength(0);
    expect($("#lang-picked").children.length).toBe(3);
  });

  it("keeps arrow navigation inside filtered languages and returns to the search without losing the query", async () => {
    await profile(STEP.languages);
    const search = $<HTMLInputElement>("#lang-search");
    search.focus();
    search.value = "an"; search.dispatchEvent(new Event("input"));
    const results = [...document.querySelectorAll<HTMLInputElement>("#lang-list li:not([hidden]) input")];
    expect(results.length).toBeGreaterThan(1);
    expect($('#lang-list input[value="en"]').tabIndex).toBe(-1);
    const key = (key: string) => document.activeElement!.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true }));
    key("ArrowDown"); key("ArrowRight");
    expect(document.activeElement).toBe(results[1]);
    key("End");
    expect(document.activeElement).toBe(results.at(-1));
    key("Escape");
    expect(document.activeElement).toBe(search);
    expect(search.value).toBe("an");
    key("Escape");
    expect(search.value).toBe("");
    expect($('#lang-list input[value="en"]').tabIndex).toBe(0);
  });

  it("brings focused language chips and their full checkbox labels into the visible area", async () => {
    backend.languages = ["en", "ro", "fr", "it", "de"];
    await profile(STEP.languages);
    const chip = $('#lang-picked button[data-code="de"]');
    const option = $<HTMLInputElement>('#lang-list input[value="uk"]');
    const label = option.closest("label")!;
    chip.scrollIntoView = vi.fn();
    label.scrollIntoView = vi.fn();
    chip.focus();
    option.focus();
    expect(chip.scrollIntoView).toHaveBeenCalledWith({ block: "nearest", inline: "nearest" });
    expect(label.scrollIntoView).toHaveBeenCalledWith({ block: "nearest", inline: "nearest" });
    expect(option.checked).toBe(false);
    expect(writes).toHaveLength(0);
  });

  it("saves an explicit edit and the resume step together and allows retry", async () => {
    await profile(STEP.languages);
    $('#lang-list input[value="ro"]').click();
    let fail!: (e: Error) => void;
    overrides.set_settings = () => new Promise((_res, reject) => { fail = reject; });
    await clickNext();
    expect(visibleStep()).toBe("languages");
    expect(next().disabled).toBe(true);
    expect($<HTMLButtonElement>("#ob-back").disabled).toBe(true);
    expect($('#lang-list input[value="ro"]').matches(":disabled")).toBe(true);
    fail(new Error("disk full")); await settle();
    expect(visibleStep()).toBe("languages");
    expect($("#ob-note").textContent).toContain("disk full");
    expect(next().disabled).toBe(false);
    expect($<HTMLButtonElement>("#ob-back").disabled).toBe(false);
    expect(backend.onboarding_step).toBe(STEP.languages);
    delete overrides.set_settings;
    await clickNext();
    expect(backend.languages).toEqual(["en", "ro"]);
    expect(backend.onboarding_step).toBe(STEP.microphone);
    expect(visibleStep()).toBe("microphone");
  });

  it("does not overwrite a newer language setting if the user left it untouched", async () => {
    backend.languages = ["ro"];
    await profile(STEP.languages);
    backend.languages = ["de"];
    await clickNext();
    expect(backend.languages).toEqual(["de"]);
    expect(visibleStep()).toBe("microphone");
  });

  it("offers an explicit way to go on when the languages cannot be saved", async () => {
    await profile(STEP.languages);
    overrides.set_settings = () => { throw "Cannot save"; };
    $('#lang-list input[value="ro"]').click();
    await clickNext();
    expect(visibleStep()).toBe("languages");
    expect($("#ob-discard").hidden).toBe(false);
    $("#ob-discard").click(); await settle();
    expect(visibleStep()).toBe("microphone");
    expect($("#ob-discard").hidden).toBe(true);
    expect(backend.languages).toBeUndefined();
  });

  it("lists English and Romanian first, filters by search and saves ISO codes", async () => {
    perms = { microphone: true, accessibility: true }; backend.onboarding_step = STEP.languages;
    await boot();
    const codes = [...document.querySelectorAll<HTMLInputElement>("#lang-list input")].map(input => input.value);
    expect(codes.slice(0, 2)).toEqual(["en", "ro"]);
    expect(codes.length).toBeGreaterThan(20);
    expect($<HTMLInputElement>('#lang-list input[value="en"]').checked).toBe(true);
    const search = $<HTMLInputElement>("#lang-search");
    search.value = "fren"; search.dispatchEvent(new Event("input"));
    const shown = [...document.querySelectorAll<HTMLElement>("#lang-list li")].filter(li => !li.hidden);
    expect(shown.map(li => li.querySelector("input")!.value)).toEqual(["fr"]);
    $<HTMLInputElement>('#lang-list input[value="fr"]').click();
    await clickNext();
    expect(writes.some(write => JSON.stringify(write.languages) === '["en","fr"]')).toBe(true);
    expect(visibleStep()).toBe("microphone");
  });

  it("matches languages by their own name", async () => {
    perms = { microphone: true, accessibility: true }; backend.onboarding_step = STEP.languages;
    await boot();
    const search = $<HTMLInputElement>("#lang-search");
    search.value = "romana"; search.dispatchEvent(new Event("input"));
    const shown = [...document.querySelectorAll<HTMLElement>("#lang-list li")].filter(li => !li.hidden);
    expect(shown.map(li => li.querySelector("input")!.value)).toEqual(["ro"]);
  });

  it("needs at least one language", async () => {
    perms = { microphone: true, accessibility: true }; backend.onboarding_step = STEP.languages;
    await boot();
    $<HTMLInputElement>('#lang-list input[value="en"]').click(); await settle();
    expect(next().disabled).toBe(true);
  });
});

describe("the speech model on the way", () => {
  const strip = () => $("#ob-model");
  const starts = () => calls.filter(name => name === "start_effective_model_download");

  it("says on the first step what Continue downloads, and starts it while the user goes on", async () => {
    await boot();
    expect($("#lang-model").textContent).toBe("Continue also downloads the speech model, about 670 MB. It runs on this computer, so your voice stays here.");
    expect(starts()).toHaveLength(0);
    await clickNext();
    expect(visibleStep()).toBe("microphone");
    expect(starts()).toHaveLength(1);
    expect(strip().hidden).toBe(false);
    events["model-progress"]({ payload: { model: "parakeet_int8", pct: 45, bytes: 302 * MB, total: 671 * MB } });
    expect(strip().textContent).toContain("Downloading the speech model");
    expect(strip().textContent).toContain("45%");
    expect(strip().querySelector('[role="progressbar"]')!.getAttribute("aria-valuenow")).toBe("45");
    // Back and Continue again never start a second one.
    $("#ob-back").click(); await settle();
    expect(strip().hidden).toBe(true);
    await clickNext();
    expect(starts()).toHaveLength(1);
    expect(strip().textContent).toContain("45%");
  });

  it.each([
    ["is there already", { status: "ready", model: "parakeet_int8" }, "The speech model is already on this computer."],
    ["is on its way", { status: "downloading", model: "parakeet_int8", pct: 9 }, "The speech model is downloading. It runs on this computer, so your voice stays here."],
    ["is the cloud", { status: "ready", model: "cloud" }, "Dictation runs in the cloud, as you chose in Settings."],
  ])("downloads nothing when the model %s", async (_name, status, text) => {
    overrides.effective_model_status = () => status;
    await boot();
    expect($("#lang-model").textContent).toBe(text);
    await clickNext();
    expect(visibleStep()).toBe("microphone");
    expect(starts()).toHaveLength(0);
    expect(strip().hidden).toBe(status.status !== "downloading");
  });

  it("takes the model that hears the chosen languages best, when it is no larger", async () => {
    overrides.system_profile = () => ({ recommended: { engine: "parakeet_int8_202612", label: "Parakeet", size_mb: 660, reason: "" } });
    let model: unknown;
    overrides.start_effective_model_download = args => { model = args; };
    overrides.effective_model_status = () => ({ status: "error", reason: "missing", model: backend.stt_engine });
    await boot();
    await clickNext();
    expect(backend.stt_engine).toBe("parakeet_int8_202612");
    expect(model).toEqual({ model: "parakeet_int8_202612" });
  });

  it.each([
    ["a larger one", "parakeet_fp32", {}],
    ["an engine that someone chose", "parakeet_int8_202612", { stt_engine: "parakeet_fp32" }],
    ["a setup that was finished before", "parakeet_int8_202612", { onboarding_done: true }],
  ])("does not replace the model for %s", async (_name, engine, change) => {
    Object.assign(backend, change);
    const before = backend.stt_engine;
    overrides.system_profile = () => ({ recommended: { engine, label: "Parakeet", size_mb: 660, reason: "" } });
    await boot();
    await clickNext();
    expect(backend.stt_engine).toBe(before);
  });

  it("says what went wrong and tries again in place", async () => {
    await boot();
    await clickNext();
    events["model-download-error"]({ payload: { model: "parakeet_int8", message: "You are offline." } }); await settle();
    expect(strip().textContent).toContain("You are offline.");
    const again = strip().querySelector("button")!;
    expect(again.hidden).toBe(false);
    expect(again.textContent).toBe("Try again");
    again.click(); await settle();
    expect(starts()).toHaveLength(2);
    expect(again.hidden).toBe(true);
    expect(strip().textContent).not.toContain("You are offline.");
  });

  it("says when it is ready, until the next step", async () => {
    await boot();
    await clickNext();
    events["model-download-done"]({ payload: { model: "parakeet_int8" } }); await settle();
    expect(strip().hidden).toBe(false);
    expect(strip().textContent).toContain("The speech model is ready.");
    await clickNext();
    expect(strip().hidden).toBe(true);
  });

  it("goes on with it after macOS restarted Keebye for a permission", async () => {
    localStorage.setItem("keebye.onboarding_model", "wanted");
    await bootAt("microphone");
    expect(starts()).toHaveLength(1);
    expect(strip().hidden).toBe(false);
  });

  it("offers it, and starts nothing, on a computer that never agreed", async () => {
    await bootAt("microphone");
    expect(starts()).toHaveLength(0);
    const download = strip().querySelector("button")!;
    expect(strip().textContent).toContain("The speech model is not on this computer yet.");
    expect(download.textContent).toBe("Download 671 MB");
    download.click(); await settle();
    expect(starts()).toHaveLength(1);
  });
});

describe("shortcut", () => {
  it("keeps keyboard focus below the scrolled setup edge", async () => {
    perms = { microphone: true, accessibility: true }; backend.onboarding_step = 3;
    await boot();
    const key = $("#hk-capture");
    key.scrollIntoView = vi.fn();
    key.focus();
    expect(key.scrollIntoView).not.toHaveBeenCalled();
    next().focus();
    $("#ob-stage").scrollTop = 66;
    key.focus();
    expect(key.scrollIntoView).toHaveBeenCalledWith({ block: "nearest", inline: "nearest" });
    expect(writes).toHaveLength(0);
  });

  it("saves a preset chip and the Hold/Tap mode", async () => {
    perms = { microphone: true, accessibility: true }; backend.onboarding_step = 3;
    await boot();
    $<HTMLButtonElement>('#hk-chips [data-hotkey="RightOption"]').click(); await settle();
    expect(backend.hotkey).toBe("RightOption");
    expect($('#hk-chips [data-hotkey="RightOption"]').getAttribute("aria-pressed")).toBe("true");
    const tap = $<HTMLInputElement>('input[name="dictation-mode"][value="tap"]');
    tap.checked = true; tap.dispatchEvent(new Event("change", { bubbles: true })); await settle();
    expect(backend.dictation_mode).toBe("tap");
  });

  it("focuses a recorder opened by pointer so keys reach it and Escape releases the lease", async () => {
    perms = { microphone: true, accessibility: true }; backend.onboarding_step = 3;
    await boot();
    const box = $("#hk-capture");
    box.click(); await settle();
    expect(document.activeElement).toBe(box);
    document.activeElement?.dispatchEvent(new KeyboardEvent("keydown", { code: "Escape" }));
    await settle();
    expect(ipc.invoke).toHaveBeenCalledWith("set_hotkey_capture", { active: false, lease: 7 });
    expect(writes).toHaveLength(0);
  });

  it("captures a single modifier press as a preset and pauses the live hotkey meanwhile", async () => {
    perms = { microphone: true, accessibility: true }; backend.onboarding_step = 3;
    await boot();
    const box = $<HTMLButtonElement>("#hk-capture");
    box.click(); await settle();
    expect(ipc.invoke).toHaveBeenCalledWith("set_hotkey_capture", { active: true });
    box.dispatchEvent(new KeyboardEvent("keydown", { code: "AltLeft", altKey: true, bubbles: true }));
    expect($("#hk-keys").textContent).toContain("⌥");
    box.dispatchEvent(new KeyboardEvent("keyup", { code: "AltLeft", bubbles: true })); await settle();
    expect(backend.hotkey).toBe("LeftOption");
    expect(ipc.invoke).toHaveBeenCalledWith("set_hotkey_capture", { active: false, lease: 7 });
  });

  it("captures a chord as a custom shortcut after validating it", async () => {
    perms = { microphone: true, accessibility: true }; backend.onboarding_step = 3;
    await boot();
    const box = $<HTMLButtonElement>("#hk-capture");
    box.click(); await settle();
    box.dispatchEvent(new KeyboardEvent("keydown", { code: "KeyK", ctrlKey: true, bubbles: true })); await settle();
    expect(ipc.invoke).toHaveBeenCalledWith("validate_custom_hotkey", { hotkey: { code: "KeyK", ctrl: true, alt: false, shift: false, meta: false } });
    expect(backend.hotkey).toBe("Custom");
  });

  it("Escape cancels capture without changing the shortcut or the step", async () => {
    perms = { microphone: true, accessibility: true }; backend.onboarding_step = 3;
    await boot();
    const box = $<HTMLButtonElement>("#hk-capture");
    box.click(); await settle();
    box.dispatchEvent(new KeyboardEvent("keydown", { code: "Escape", key: "Escape", bubbles: true })); await settle();
    expect(backend.hotkey).toBe("RightCmd");
    expect(visibleStep()).toBe("shortcut");
  });
});

describe("the key lesson", () => {
  const status = () => $("#hk-status").textContent;
  const lessons = () => ipc.invoke.mock.calls.filter(([name]) => name === "key_lesson").map(([, args]) => args.on);
  const press = (down: boolean) => events["key-lesson"]({ payload: down });
  const marked = () => [...document.querySelectorAll("#hk-board .is-key")].map(key => key.textContent);
  beforeEach(() => { perms = { microphone: true, accessibility: true }; overrides.key_lesson = () => undefined; });

  it("draws the keyboard with the key on its side, and says what to do with it", async () => {
    await bootAt("shortcut");
    expect($("#t-shortcut").textContent).toBe("Press your dictation key");
    expect($("#hk-lede").textContent).toBe("Hold the right Command key for a moment, then let go. Nothing is recorded here.");
    expect(marked()).toEqual(["⌘command"]);
    const keys = [...document.querySelectorAll("#hk-board .ob-board-row:last-child > *")];
    expect(keys.findIndex(key => key.classList.contains("is-key"))).toBeGreaterThan(keys.findIndex(key => key.classList.contains("is-space")));
    $('#hk-chips [data-hotkey="Fn"]').click(); await settle();
    expect($("#hk-lede").textContent).toContain("Hold the Fn key");
    expect(marked()).toEqual(["fn"]);
    expect($("#hk-board").getAttribute("aria-hidden")).toBe("true");
  });

  it("lets the user press the key before anything is recorded, and says that it works", async () => {
    await bootAt("shortcut");
    expect(lessons()).toEqual([true]);
    expect(status()).toBe("Waiting for your key.");
    // Continue is there, but the key is the thing to press here.
    expect(next().disabled).toBe(false);
    expect(next().classList.contains("primary")).toBe(false);
    press(true);
    expect(status()).toBe("Keebye would listen now. Let go when you are done.");
    expect($("#hk-teach").classList.contains("is-down")).toBe(true);
    press(false);
    expect(status()).toBe("That works. Keebye types when you let go.");
    expect($("#hk-teach").classList.contains("is-down")).toBe(false);
    expect($("#hk-teach").classList.contains("is-saved")).toBe(true);
    expect(next().classList.contains("primary")).toBe(true);
    await clickNext();
    expect(lessons()).toEqual([true, false]);
    expect(calls).not.toContain("start_recording");
  });

  it("explains a quick tap, which keeps Keebye listening", async () => {
    await bootAt("shortcut");
    press(true);
    vi.advanceTimersByTime(3_000);
    expect(status()).toBe("Still on. After a quick tap Keebye keeps listening. Press the key once more to stop.");
    press(false);
    expect(status()).toContain("That works.");
  });

  it("teaches the tap when that is chosen, and asks for the key again", async () => {
    await bootAt("shortcut");
    press(true); press(false);
    $('input[value="tap"]').click(); await settle();
    expect($("#hk-lede").textContent).toBe("Tap the right Command key, then tap it again. Nothing is recorded here.");
    expect(next().classList.contains("primary")).toBe(false);
    press(true);
    expect(status()).toBe("Keebye would listen now. Tap again when you are done.");
    vi.advanceTimersByTime(3_000);
    expect(status()).toBe("Keebye would listen now. Tap again when you are done.");
    press(false);
    expect(status()).toBe("That works. Keebye types after the second tap.");
  });

  it("says what to do when Globe opens the emoji picker, as Test dictation does", async () => {
    await bootAt("shortcut");
    expect($("#hk-globe").hidden).toBe(true);
    $('#hk-chips [data-hotkey="Fn"]').click(); await settle();
    expect($("#hk-globe").hidden).toBe(false);
    expect($("#hk-globe").textContent).toBe("If Globe opens the emoji picker, try Right ⌘ or change the Globe key action in Mac Keyboard settings.");
    // It also shows while the other keys are folded away.
    expect($("#hk-globe").closest("details")).toBeNull();
    $('#hk-chips [data-hotkey="RightOption"]').click(); await settle();
    expect($("#hk-globe").hidden).toBe(true);
  });

  it("offers another key when no press arrives", async () => {
    await bootAt("shortcut");
    vi.advanceTimersByTime(14_000);
    expect(status()).toBe("Waiting for your key.");
    vi.advanceTimersByTime(2_000);
    expect(status()).toBe("No press yet. If your keyboard has no such key, choose another one below.");
    $('#hk-chips [data-hotkey="LeftOption"]').click(); await settle();
    expect(status()).toBe("Saved. Press it now to try it.");
    press(true); press(false);
    expect(status()).toContain("That works.");
  });

  it("pauses while a shortcut is recorded and while the window is in the background", async () => {
    await bootAt("shortcut");
    const box = $("#hk-capture");
    box.click(); await settle();
    expect(lessons()).toEqual([true, false]);
    press(true);
    expect($("#hk-teach").classList.contains("is-down")).toBe(false);
    box.dispatchEvent(new KeyboardEvent("keydown", { code: "Escape" })); await settle();
    expect(lessons()).toEqual([true, false, true]);
    press(true);
    window.dispatchEvent(new Event("blur"));
    expect($("#hk-teach").classList.contains("is-down")).toBe(false);
    window.dispatchEvent(new Event("focus")); await settle();
    expect(lessons()).toEqual([true, false, true, true]);
  });

  it("sends the user back to the access to type when the key needs it", async () => {
    perms.accessibility = false;
    overrides.hotkey_status = () => ({ requested: "RightCmd", armed: null });
    overrides.shortcut_access = () => "accessibility";
    await bootAt("typing");
    await clickNext();
    expect(visibleStep()).toBe("shortcut");
    expect(status()).toBe("Keebye hears the key only after you let it type for you.");
    expect($("#hk-access").textContent).toBe("Allow typing");
    expect(next().classList.contains("primary")).toBe(false);
    $("#hk-access").click(); await settle();
    expect(visibleStep()).toBe("typing");
    perms.accessibility = true;
    delete overrides.hotkey_status;
    vi.advanceTimersByTime(1_500); await settle();
    await clickNext();
    expect(visibleStep()).toBe("shortcut");
    expect($("#hk-access").hidden).toBe(true);
    expect(status()).toBe("Waiting for your key.");
  });

  it("shows a chord of one's own as keycaps in place of the drawn keyboard", async () => {
    backend.hotkey = "Custom";
    backend.custom_hotkey = { code: "KeyK", ctrl: true, alt: false, shift: true, meta: false };
    await bootAt("shortcut");
    expect($("#hk-board").hidden).toBe(true);
    expect($("#hk-keys").hidden).toBe(false);
    expect($("#hk-lede").textContent).toMatch(/^Hold .*K for a moment/);
    $('#hk-chips [data-hotkey="RightCmd"]').click(); await settle();
    expect($("#hk-board").hidden).toBe(false);
    expect($("#hk-keys").hidden).toBe(true);
  });

  it("draws a Windows keyboard with the key that dictates there", async () => {
    vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Windows NT 10.0; Win64; x64");
    backend.hotkey = "Fn";
    await bootAt("shortcut");
    expect($("#hk-lede").textContent).toBe("Hold the right Ctrl key for a moment, then let go. Nothing is recorded here.");
    expect(marked()).toEqual(["Ctrl"]);
    expect($("#hk-board").textContent).not.toMatch(/⌘|option/);
    expect($("#hk-chips button").textContent).toBe("Right Ctrl");
    vi.restoreAllMocks();
  });
});

describe("shortcut admission", () => {
  it("only trusts the exact saved key after the OS listener confirms it", () => {
    const requested = "Custom:Ctrl+Shift+KeyK";
    const status = { requested, armed: requested };
    expect(hotkeyActive(backend, status)).toBe(false);
    expect(hotkeyActive(backend, { requested: "RightCmd", armed: "RightCmd" })).toBe(true);
    backend.hotkey = "Custom";
    expect(hotkeyId(backend)).toBeNull();
    expect(hotkeyActive(backend, null)).toBe(false);
    backend.custom_hotkey = { ctrl: true, alt: false, shift: true, meta: false, code: "KeyK" };
    expect(hotkeyId(backend)).toBe(requested);
    expect(hotkeyActive(backend, status)).toBe(true);
    expect(hotkeyActive(backend, { requested, armed: "RightCmd" })).toBe(false);
    expect(hotkeyActive(backend, { requested, armed: null })).toBe(false);
    backend.custom_hotkey.alt = backend.custom_hotkey.meta = true;
    expect(hotkeyId(backend)).toBe("Custom:Ctrl+Alt+Shift+Meta+KeyK");
    expect(hotkeyActive(backend, status)).toBe(false);
  });

  async function picker() {
    perms = { microphone: true, accessibility: true }; backend.onboarding_step = 3;
    await boot();
    const box = $<HTMLButtonElement>("#hk-capture");
    box.click(); await settle();
    return box;
  }
  function press(box: HTMLElement, code: string) {
    box.dispatchEvent(new KeyboardEvent("keydown", { code, ctrlKey: code === "KeyK", bubbles: true }));
  }

  it("keeps the recorded key visible while saving and confirms only an accepted shortcut", async () => {
    const box = await picker();
    let accept!: () => void;
    overrides.set_settings = async args => {
      await new Promise<void>(resolve => { accept = resolve; });
      backend = structuredClone((args as { new: typeof backend }).new);
    };
    press(box, "AltLeft");
    const preview = $("#hk-keys kbd");
    expect(preview.textContent).toContain("⌥");
    box.dispatchEvent(new KeyboardEvent("keyup", { code: "AltLeft", bubbles: true })); await settle();
    expect($("#hk-keys kbd")).toBe(preview);
    expect($("#hk-status").textContent).toContain("Saving");
    expect($("#hk-teach").classList.contains("is-saved")).toBe(false);
    expect(next().disabled).toBe(true);
    accept(); await settle();
    expect($("#hk-keys kbd")).toBe(preview);
    expect($("#hk-teach").classList.contains("is-saved")).toBe(true);
    expect($("#hk-status").textContent).toContain("Saved");
    expect(backend.hotkey).toBe("LeftOption");
    expect(document.activeElement).toBe(box);
    box.click(); await settle();
    expect($("#hk-teach").classList.contains("is-saved")).toBe(false);
  });

  it("does not confirm a saved preset until the OS installs it and discards late checks", async () => {
    perms = { microphone: true, accessibility: true }; backend.onboarding_step = 3;
    await boot();
    let reply!: (result: unknown) => void;
    overrides.hotkey_status = () => new Promise(resolve => { reply = resolve; });
    $('#hk-chips [data-hotkey="Fn"]').click(); await settle();
    expect(backend.hotkey).toBe("Fn");
    expect($("#hk-teach").classList.contains("is-saved")).toBe(false);
    expect($("#hk-status").textContent).not.toContain("Saved");
    const refused = { requested: "Fn", armed: "RightCmd" };
    overrides.hotkey_status = () => refused;
    events["hotkey-armed"]({ payload: refused }); await settle();
    expect($("#hk-status").textContent).toMatch(/Right ⌘/);
    reply({ requested: "Fn", armed: "Fn" }); await settle();
    expect($("#hk-teach").classList.contains("is-saved")).toBe(false);
    overrides.hotkey_status = () => ({ requested: "LeftOption", armed: "LeftOption" });
    $('#hk-chips [data-hotkey="LeftOption"]').click(); await settle();
    expect($("#hk-teach").classList.contains("is-saved")).toBe(true);
    events["hotkey-armed"]({ payload: refused }); await settle();
    expect($("#hk-status").textContent).toContain("Saved");
    expect($("#hk-keys").textContent).toContain("left option");
  });

  it("withholds shortcut confirmation when the listener cannot be checked", async () => {
    overrides.hotkey_status = () => { throw "Bridge offline"; };
    const box = await picker();
    press(box, "AltLeft");
    box.dispatchEvent(new KeyboardEvent("keyup", { code: "AltLeft", bubbles: true })); await settle();
    expect(backend.hotkey).toBe("LeftOption");
    expect($("#hk-teach").classList.contains("is-saved")).toBe(false);
    expect($("#hk-status").textContent).toMatch(/check|verify/i);
    expect(next().disabled).toBe(false);
  });

  it("holds the chosen mode during save and restores the original on failure without replaying the key", async () => {
    perms = { microphone: true, accessibility: true }; backend.onboarding_step = 3;
    await boot();
    const preview = $("#hk-keys kbd");
    const tap = $<HTMLInputElement>('input[value="tap"]');
    let reject!: () => void;
    overrides.set_settings = () => new Promise((_resolve, fail) => { reject = () => fail("Disk full"); });
    tap.click(); await settle();
    expect(tap.checked).toBe(true);
    expect($("#hk-keys kbd")).toBe(preview);
    reject(); await settle();
    expect(tap.checked).toBe(false);
    expect($("#hk-keys kbd")).toBe(preview);
    expect($("#ob-note").textContent).toContain("Disk full");
  });

  it("waits for the native capture lease, returning that lease if Escape comes first", async () => {
    let grant!: (lease: number) => void;
    overrides.set_hotkey_capture = args => (args as {active: boolean}).active
      ? new Promise(resolve => { grant = resolve; }) : undefined;
    const box = await picker();
    press(box, "KeyK");
    expect(calls).not.toContain("validate_custom_hotkey");
    press(box, "Escape"); await settle();
    grant(73); await settle();
    expect(ipc.invoke).toHaveBeenCalledWith("set_hotkey_capture", { active: false, lease: 73 });
    expect(next().disabled).toBe(false);
    expect(writes).toHaveLength(0);
  });

  it("a rejected lease leaves the previous shortcut intact and the retry available", async () => {
    overrides.set_hotkey_capture = () => { throw "Wait for dictation to finish"; };
    const box = await picker();
    press(box, "KeyK"); await settle();
    expect(calls).not.toContain("validate_custom_hotkey");
    expect($("#hk-status").textContent).toContain("Wait for dictation");
    expect(box.disabled).toBe(false);
    expect(next().disabled).toBe(false);
    expect(writes).toHaveLength(0);
  });

  it.each(["Escape", "timeout", "blur", "Back"])("does not save a late validated chord after %s", async reason => {
    let complete!: () => void;
    overrides.validate_custom_hotkey = () => new Promise<void>(resolve => { complete = resolve; });
    const box = await picker();
    press(box, "KeyK");
    if (reason === "Escape") press(box, reason);
    if (reason === "timeout") vi.advanceTimersByTime(25_000);
    if (reason === "blur") box.dispatchEvent(new Event("blur"));
    if (reason === "Back") $("#ob-back").click();
    await settle();
    complete(); await settle();
    expect(backend.hotkey).toBe("RightCmd");
    expect(ipc.invoke).toHaveBeenCalledWith("set_hotkey_capture", { active: false, lease: 7 });
    expect(next().disabled).toBe(false);
  });

  it("does not report save success when settings reject a captured chord", async () => {
    const box = await picker();
    overrides.set_settings = () => { throw "Disk full"; };
    press(box, "KeyK"); await settle();
    expect($("#hk-status").textContent).not.toMatch(/saved/i);
    expect($("#hk-teach").classList.contains("is-saved")).toBe(false);
    expect($("#hk-keys").textContent).toContain("right command");
    expect($("#ob-note").textContent).toContain("Disk full");
    expect(backend.hotkey).toBe("RightCmd");
  });

  it("never inserts markup from old custom shortcut settings", async () => {
    backend.hotkey = "Custom";
    backend.custom_hotkey = { code: "<img src=x>", ctrl: true, alt: false, shift: false, meta: false };
    perms = { microphone: true, accessibility: true }; backend.onboarding_step = 3;
    await boot();
    expect($("#hk-keys img")).toBeNull();
    expect($("#hk-keys").textContent).toContain("<img");
  });
});

describe("the first sentence in another app", () => {
  const phase = (state: string, destination?: string) => events["pill-state"]({ payload: { state, destination } });
  const status = () => $("#done-status").textContent;
  let focused = true;
  beforeEach(async () => {
    perms = { microphone: true, accessibility: true };
    overrides.effective_model_status = () => ({ status: "ready", model: backend.stt_engine });
    overrides.current_frontmost_bundle = () => "com.apple.Notes";
    focused = true;
    vi.spyOn(document, "hasFocus").mockImplementation(() => focused);
  });
  afterEach(() => vi.restoreAllMocks());

  it("asks for a sentence in an app of the user's own and notices that it landed", async () => {
    await bootAt("done");
    expect($("#t-done").textContent).toBe("Now in your own app");
    expect($("#done-how").textContent).toBe("Open a note, a mail or a chat and click where you write. Then hold the right Command key and speak.");
    expect(status()).toBe("This page notices when your words arrive.");
    expect(next().textContent).toBe("Open dashboard");
    expect(next().classList.contains("primary")).toBe(false);
    focused = false;
    phase("recording"); phase("transcribing"); phase("injecting"); await settle();
    expect(status()).toBe("This page notices when your words arrive.");
    phase("idle"); await settle();
    expect($("#t-done").textContent).toBe("You’re set.");
    expect(status()).toBe("Your words arrived in Notes.");
    expect(next().classList.contains("primary")).toBe(true);
    expect($("#done-draft").hidden).toBe(false);
    // Home greets them with the first step ticked.
    expect(localStorage.getItem("keebye.first_steps")).toBeNull();
    await clickNext();
    expect(localStorage.getItem("keebye.first_steps")).toBe('["app"]');
  });

  it.each([
    ["session-error", { message: "No sound from the microphone. Check that it is connected and not muted." }, "No sound from the microphone. Check that it is connected and not muted."],
    ["inject-refused", { reason: "Could not insert text. Your words are in History." }, "Could not insert text. Your words are in History."],
    ["inject-fallback", { rest: false }, "Your words are on the clipboard. Press ⌘V where you write to paste them."],
  ])("does not call it done when the words did not arrive (%s)", async (name, payload, text) => {
    await bootAt("done");
    focused = false;
    phase("recording"); phase("injecting"); await settle();
    events[name]({ payload });
    phase("idle"); await settle();
    expect($("#t-done").textContent).toBe("Now in your own app");
    expect(status()).toBe(text);
    phase("recording"); phase("injecting"); phase("idle"); await settle();
    expect(status()).toBe("Your words arrived in Notes.");
  });

  it("does not count a cancelled recording, a draft, or a sentence into Keebye itself", async () => {
    await bootAt("done");
    phase("recording"); phase("injecting"); phase("idle"); await settle();
    focused = false;
    phase("recording"); phase("transcribing"); phase("idle"); await settle();
    phase("recording", "chatgpt"); phase("injecting"); phase("idle"); await settle();
    expect($("#t-done").textContent).toBe("Now in your own app");
    await clickNext();
    expect(localStorage.getItem("keebye.first_steps")).toBe("[]");
  });

  it("does not greet someone again who only runs setup once more", async () => {
    backend.onboarding_done = true;
    await bootAt("try");
    next().click(); await settle();
    expect(visibleStep()).toBe("done");
    await clickNext();
    expect(calls).toContain("open_dashboard");
    expect(localStorage.getItem("keebye.first_steps")).toBeNull();
  });

  it("counts it without a name when the app is not known", async () => {
    overrides.current_frontmost_bundle = () => null;
    await bootAt("done");
    focused = false;
    phase("recording"); phase("injecting"); phase("idle"); await settle();
    expect(status()).toBe("Your words arrived.");
  });

  it("shows the download here too while the model is on its way", async () => {
    overrides.effective_model_status = () => ({ status: "downloading", model: "parakeet_int8", pct: 20 });
    await bootAt("done");
    expect($("#t-done").textContent).toBe("Almost ready");
    expect($("#done-wait").hidden).toBe(false);
    expect($("#done-status").hidden).toBe(true);
    events["model-progress"]({ payload: { model: "parakeet_int8", pct: 60, bytes: 403 * MB, total: 671 * MB } });
    expect($("#done-wait").textContent).toContain("60%");
  });
});

describe("drafts", () => {
  it("leaves the second pair of keys to Drafts, with one quiet line at the end", async () => {
    perms = { microphone: true, accessibility: true };
    overrides.effective_model_status = () => ({ status: "ready", model: backend.stt_engine });
    Object.assign(backend, { factory_target: true, factory_destination: "claude", factory_modifier: "RightOption" });
    await bootAt("shortcut");
    expect(document.querySelector('[data-step="shortcut"]')!.textContent).not.toMatch(/factory|draft/i);
    $('#hk-chips [data-hotkey="RightOption"]').click(); await settle();
    // What was chosen in Drafts stays as it was.
    expect(backend).toMatchObject({ hotkey: "RightOption", factory_target: true, factory_destination: "claude", factory_modifier: "RightOption" });
    $("#ob-next").click(); await settle(); $("#ob-next").click(); await settle();
    expect(visibleStep()).toBe("done");
    expect($("#done-draft").textContent).toBe("Later, try Drafts in the dashboard. It puts a longer spoken request into ChatGPT or Claude, for you to check and send.");
    expect(document.querySelector('[data-step="done"]')!.querySelector("select, input")).toBeNull();
  });
});

describe("platform shortcuts and setup", () => {
  async function windows(step: number, microphone = true) {
    vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Windows NT 10.0; Win64; x64");
    backend.onboarding_step = step;
    perms = { microphone, accessibility: true };
    await boot();
  }
  afterEach(() => vi.restoreAllMocks());

  it("explains the Windows microphone prompt without offering macOS permissions", async () => {
    await windows(STEP.microphone);
    expect(document.querySelectorAll("#ob-dots li")).toHaveLength(5);
    expect($("#perm-mic-btn").hidden).toBe(true);
    expect($("#perm-mic-ok").textContent).toMatch(/first use/i);
    expect(next().disabled).toBe(false);
    // Windows lets an app type without asking, so there is no page about it.
    await clickNext();
    expect(visibleStep()).toBe("shortcut");
    $("#ob-back").click(); await settle();
    expect(visibleStep()).toBe("microphone");
  });

  it("opens settings for blocked Windows microphones and resumes practice on return", async () => {
    overrides.request_microphone = () => undefined;
    overrides.effective_model_status = () => ({ status: "ready" });
    await windows(6, false);
    const action = $("#perm-mic-btn");
    expect(visibleStep()).toBe("microphone");
    expect(next().textContent).toBe("Skip for now");
    expect(action.hidden).toBe(false);
    expect(action.textContent).toBe("Open settings");
    expect(action.getAttribute("aria-label")).toMatch(/open settings.*microphone/i);
    expect(action.getAttribute("aria-describedby")).toBe("perm-mic-info perm-windows");
    expect($("#mic-note").textContent).toContain("half a second");
    expect($("#perm-windows").hidden).toBe(false);
    expect($("#perm-windows").textContent).toMatch(/desktop apps/i);
    action.focus(); action.click(); await settle();
    expect(calls).toContain("request_microphone");
    expect($("#ob-note").textContent).not.toContain("System Settings");
    expect(next().textContent).toBe("Skip for now");
    perms = { microphone: true, accessibility: false };
    overrides.dictation_availability = () => null;
    window.dispatchEvent(new Event("focus")); await settle();
    expect($("#perm-windows").hidden).toBe(true);
    expect(action.hidden).toBe(true);
    expect(next().textContent).toBe("Return to practice");
    expect(document.activeElement).toBe(next());
    await clickNext();
    expect(visibleStep()).toBe("try");
    expect($("#try-model").hidden).toBe(true);
    expect(calls).not.toContain("request_accessibility");
  });

  it("asks only for the microphone when a finished Windows setup needs access again", async () => {
    backend.onboarding_done = true;
    await windows(7, false);
    expect(visibleStep()).toBe("microphone");
    expect(next().textContent).toBe("Open dashboard");
    expect($("#perm-intro").textContent).toBe("Your settings are saved. Dictation needs your microphone.");
  });

  it("gives a manual Windows route when opening microphone settings fails", async () => {
    overrides.request_microphone = () => { throw "Unavailable"; };
    await windows(STEP.microphone, false);
    $("#perm-mic-btn").click(); await settle();
    expect($("#ob-note").textContent).toMatch(/Windows Settings.*microphone/i);
    expect($("#perm-mic-btn").hidden).toBe(false);
    expect(next().textContent).toBe("Skip for now");
  });

  it("distinguishes a missing shortcut from a blocked Windows microphone during practice", async () => {
    overrides.effective_model_status = () => ({ status: "ready" });
    await windows(6);
    events["dictation-availability"]({ payload: { available: false, reason: "permissions" } }); await settle();
    expect($("#try-model").textContent).toMatch(/desktop apps.*microphone/i);
    expect($("#try-recover").hidden).toBe(false);
    events["dictation-availability"]({ payload: { available: false, reason: "shortcut" } }); await settle();
    expect($("#try-model").textContent).toMatch(/choose another one/i);
    expect($("#try-recover").hidden).toBe(false);
    expect($("#try-recover").textContent).toContain("shortcut");
    $("#try-recover").click(); await settle();
    expect(visibleStep()).toBe("shortcut");
    $("#ob-back").click(); await settle();
    expect(visibleStep()).toBe("try");
    expect(writes).toHaveLength(0);
  });

  it("warns that Right Alt types characters on some Windows keyboards", async () => {
    await windows(3);
    expect($("#hk-altgr").hidden).toBe(true);
    $('#hk-chips [data-hotkey="RightOption"]').click(); await settle();
    expect(backend.hotkey).toBe("RightOption");
    expect($("#hk-altgr").hidden).toBe(false);
    expect($("#hk-altgr").textContent).toBe("Right Alt types characters on some keyboards. Right Ctrl does not.");
    $('#hk-chips [data-hotkey="Fn"]').click(); await settle();
    expect($("#hk-altgr").hidden).toBe(true);
    // There this is the right Ctrl key.
    expect($("#hk-globe").hidden).toBe(true);
  });

  it("labels the Windows keys", async () => {
    await windows(3);
    expect($(".ob-mode").getAttribute("aria-describedby")).toBe("hk-mode-hint");
    expect($("#hk-mode-hint").textContent).toMatch(/quick tap.*recording.*Hold.*Tap again.*Escape.*cancel/i);
    expect($("#hk-chips").textContent).toContain("Right Ctrl");
    expect($("#hk-chips").textContent).toContain("Right Win");
    expect($("#hk-chips").textContent).not.toMatch(/⌘|⌥|Globe/);
    expect($("#hk-keys").textContent).toContain("Win");
  });

  it("keeps AltGr out of Windows capture and recognizes Right Ctrl", async () => {
    await windows(3);
    const box = $("#hk-capture");
    box.click(); await settle();
    box.dispatchEvent(new KeyboardEvent("keydown", { code: "AltRight", altKey: true }));
    box.dispatchEvent(new KeyboardEvent("keydown", { code: "KeyQ", altKey: true, ctrlKey: true }));
    box.dispatchEvent(new KeyboardEvent("keyup", { code: "AltRight" })); await settle();
    expect($("#hk-status").textContent).toMatch(/AltGr/);
    expect(calls).not.toContain("validate_custom_hotkey");
    expect(writes).toHaveLength(0);
    box.dispatchEvent(new KeyboardEvent("keydown", { code: "ControlRight", ctrlKey: true }));
    box.dispatchEvent(new KeyboardEvent("keyup", { code: "ControlRight" })); await settle();
    expect(backend.hotkey).toBe("Fn");
  });

  it("replaces a legacy Mac-only recommendation reason on Windows", async () => {
    overrides.system_profile = () => ({
      chip: "Unknown", memory_gb: 0, cores: 4,
      recommended: { engine: "parakeet_int8", label: "Parakeet", size_mb: 671, reason: "On an Intel Mac the compact model keeps dictation fast." },
    });
    await windows(4);
    expect($("#setup-dictation-reason").textContent).not.toContain("Mac");
    expect($("#setup-dictation-reason").textContent).toBe("This compact model uses less memory than Parakeet Max.");
    expect($("#mac-chip").textContent).toContain("PC");
    expect($("#mac-cores").textContent).toContain("4");
  });

  it.each(["native", "cloud"])("ignores stale download events for a blocked %s engine", async engine => {
    backend.stt_engine = engine;
    overrides.effective_model_status = () => ({ status: "error", model: engine });
    await windows(5);
    events["model-download-done"]({ payload: { model: engine } }); await settle();
    expect($('[data-model="dictation"]').dataset.state).toBe("error");
    expect(next().textContent).toBe("Set up later");
    expect(calls).not.toContain("start_effective_model_download");
  });

  it("Windows setup describes the current device without an Apple Speech path", async () => {
    backend.stt_engine = "native";
    overrides.system_profile = () => ({ chip: "Unknown", memory_gb: 0 });
    overrides.effective_model_status = () => ({ status: "error", model: "native" });
    await windows(4);
    expect($("#mac-chip").textContent).toContain("PC");
    expect($("#setup-dictation-size").textContent).toBe("Unavailable");
    expect($("#setup-use-recommended").textContent).toContain("Parakeet");
    expect(next().textContent).toBe("Set up later");
    expect(calls).not.toContain("start_effective_model_download");
    $("#setup-use-recommended").click(); await clickNext();
    expect(backend.stt_engine).toBe("parakeet_int8");
  });

  it.each([5, 6, 7])("on Windows a saved Apple Speech preference is never presented as ready on step %s", async step => {
    backend.stt_engine = "native";
    overrides.effective_model_status = () => ({ model: "native", status: "ready" });
    await windows(step);
    const help = $(step === 5 ? "#dl-help" : step === 6 ? "#try-model" : "#done-how").textContent;
    expect(help).toMatch(/Apple Speech.*Parakeet/);
    expect(calls).not.toContain("start_effective_model_download");
    if (step === 5) {
      $(".dl-retry").click(); await settle();
      expect(visibleStep()).toBe("setup");
    }
  });
});

describe("first dictation", () => {
  it("offers a local prompt and compact illustration in each supported language for each goal", async () => {
    const { LANGUAGES, practiceExamples } = await import("../src/onboarding-data");
    for (const { code } of LANGUAGES) {
      const topics = ["agents", "terminal", "write"].map(goal => {
        const options = practiceExamples({ ...backend, languages: [code], use_cases: [goal, "other:private-data"] });
        expect(options.length).toBeGreaterThan(1);
        for (const option of options) {
          expect(option.lang).toBe(code);
          expect(option.text.length).toBeGreaterThan(2);
          expect(option.ribbon.length).toBeLessThanOrEqual(22);
          expect(option.text).not.toContain("private-data");
        }
        return options[0].text;
      });
      expect(new Set(topics).size).toBe(3);
    }
  });

  it("cycles saved languages locally without losing text, stealing the cursor or resetting on status", async () => {
    perms = { microphone: true, accessibility: true }; backend.onboarding_step = 6;
    backend.languages = ["ro-RO", "fr", "ro", "legacy"];
    backend.use_cases = ["agents", "other:private term"];
    overrides.effective_model_status = () => ({ status: "ready", model: "parakeet_int8" });
    await boot();
    const field = $<HTMLTextAreaElement>("#try-field"), example = $("#try-example");
    expect(example.lang).toBe("ro");
    field.value = "My real draft"; field.dispatchEvent(new Event("input"));
    field.setSelectionRange(3, 7);
    const requests = calls.length;
    $("#try-another").click(); await settle();
    expect(calls).toHaveLength(requests);
    expect(example.lang).toBe("fr");
    expect(example.textContent).toContain("tests");
    expect($("#try-label").textContent).toContain("French");
    expect($("#ob-typed-text").textContent).toContain("Lance les tests");
    expect($("#ob-sky").textContent).not.toMatch(/private term|draft/);
    expect(document.activeElement).toBe(field);
    expect([field.selectionStart, field.selectionEnd]).toEqual([3, 7]);
    events["model-status"]({ payload: null }); await settle();
    expect(example.lang).toBe("fr");
    expect(field.value).toBe("My real draft");
    expect(writes).toHaveLength(0);
    field.value = ""; field.dispatchEvent(new Event("input"));
    expect($("#try-cheer").textContent).toBe("");
    expect(next().textContent).toBe("Skip for now");
  });

  it.each(["canary", "canary_202612"])("pins translated examples to the configured source on effective %s", async engine => {
    perms = { microphone: true, accessibility: true };
    Object.assign(backend, { onboarding_step: 6, languages: ["fr", "en"], stt_engine: engine,
      stt_language: " RO-md ", translate_to_english: true });
    overrides.effective_model_status = () => ({ status: "ready", model: engine });
    await boot();
    expect($("#try-how").textContent).toContain("writes in English");
    const example = $("#try-example"), first = example.textContent;
    expect(example.lang).toBe("ro");
    $("#try-another").click();
    expect(example.lang).toBe("ro");
    expect(example.textContent).not.toBe(first);
    overrides.effective_model_status = () => ({ status: "ready", model: "parakeet_int8" });
    events["auth-state-changed"]({ payload: null }); await settle();
    expect(example.lang).toBe("fr");
    expect($("#try-how").textContent).not.toContain("English");
    expect(backend.translate_to_english).toBe(true);
    expect(writes).toHaveLength(0);
  });

  it.each([
    { languages: ["ro"], use_cases: ["agents"], phrase: /testele/, lang: "ro" },
    { languages: ["en"], use_cases: ["terminal"], phrase: /sign-in/, lang: "en" },
    { languages: ["fr"], use_cases: [], phrase: /vendredi/, lang: "fr" },
  ])("offers a practice phrase for a saved $lang profile", async ({ languages, use_cases, phrase, lang }) => {
    backend.languages = languages;
    backend.use_cases = use_cases;
    backend.onboarding_step = 6;
    perms = { microphone: true, accessibility: true };
    overrides.effective_model_status = () => ({ status: "ready", model: "parakeet_int8" });
    await boot();
    expect($("#try-example").textContent).toMatch(phrase);
    expect($("#try-example").lang).toBe(lang);
    expect($<HTMLTextAreaElement>("#try-field").value).toBe("");
  });

  it("celebrates the actual insertion, then clears its cue when the example changes", async () => {
    perms = { microphone: true, accessibility: true }; backend.onboarding_step = 6;
    overrides.effective_model_status = () => ({ status: "ready" });
    await boot();
    expect(next().textContent).toBe("Skip for now");
    const field = $<HTMLTextAreaElement>("#try-field");
    expect(document.activeElement).toBe(field);
    field.value = "Typed by hand"; field.dispatchEvent(new InputEvent("input", { inputType: "insertText" }));
    expect($("#try-cheer").textContent).toBe("");
    expect($('[data-step="try"]').classList.contains("is-celebrating")).toBe(false);
    events["pill-state"]({ payload: { state: "recording" } });
    events["pill-state"]({ payload: { state: "injecting" } });
    field.value = "Hello Keebye"; field.dispatchEvent(new Event("input"));
    events["pill-state"]({ payload: { state: "idle" } });
    expect($('[data-step="try"]').classList.contains("is-celebrating")).toBe(true);
    expect(next().textContent).toBe("Continue");
    field.setSelectionRange(6, 12);
    $("#try-another").click();
    expect($("#try-cheer").textContent).toBe("");
    expect($('[data-step="try"]').classList.contains("is-celebrating")).toBe(false);
    expect(field.value).toBe("Hello Keebye");
    expect([field.selectionStart, field.selectionEnd]).toEqual([6, 12]);
    expect(next().textContent).toBe("Continue");
  });

  it("only offers practice when the current model is ready, even after a resumed session", async () => {
    perms = { microphone: true, accessibility: true }; backend.onboarding_step = 6;
    await boot();
    expect($("#try-how").textContent).not.toMatch(/Hold|Tap/);
    expect($(".ob-chat").hidden).toBe(true);
    expect($("#try-model").textContent).toContain("needs a speech model");
    expect(next().disabled).toBe(false);
    backend.dictation_mode = "tap";
    overrides.effective_model_status = () => ({ status: "ready", model: "native" });
    events["settings-changed"]({ payload: null }); await settle();
    expect($("#try-how").textContent).toContain("Tap");
    expect($(".ob-chat").hidden).toBe(false);
    expect($(".ob-bubble").textContent).not.toMatch(/hold/i);
    overrides.effective_model_status = () => ({ status: "error", model: "parakeet_int8" });
    events["auth-state-changed"]({ payload: null }); await settle();
    expect($(".ob-chat").hidden).toBe(true);
    expect($("#try-model").textContent).toContain("needs a speech model");
    overrides.effective_model_status = () => ({ status: "ready", model: "parakeet_int8" });
    events["model-download-done"]({ payload: { model: "parakeet_int8" } }); await settle();
    expect($("#try-model").hidden).toBe(true);
    expect($(".ob-chat").hidden).toBe(false);
    expect(calls).not.toContain("start_effective_model_download");
  });

  it("shows the download where the practice waits, and opens by itself when the model is here", async () => {
    perms = { microphone: true, accessibility: true };
    overrides.effective_model_status = () => ({ status: "downloading", model: "parakeet_int8", pct: 20 });
    await bootAt("try");
    const wait = $("#try-wait");
    expect(wait.hidden).toBe(false);
    expect($("#try-model").textContent).toBe("Your speech model is downloading. Practice opens by itself when it is here.");
    events["model-progress"]({ payload: { model: "parakeet_int8", pct: 60, bytes: 403 * MB, total: 671 * MB } });
    expect(wait.textContent).toContain("60%");
    expect($("#try-recover").hidden).toBe(true);
    overrides.effective_model_status = () => ({ status: "ready", model: "parakeet_int8" });
    events["model-download-done"]({ payload: { model: "parakeet_int8" } }); await settle();
    expect(wait.hidden).toBe(true);
    expect($("#try-practice").hidden).toBe(false);
    expect(document.activeElement).toBe($("#try-field"));
  });

  it("offers one button when the model is missing or its download failed", async () => {
    perms = { microphone: true, accessibility: true };
    overrides.effective_model_status = () => ({ status: "error", reason: "missing", model: "parakeet_int8" });
    await bootAt("try");
    const act = $("#try-wait").querySelector("button")!;
    expect($("#try-model").textContent).toBe("Dictation needs a speech model on this computer.");
    expect(act.textContent).toBe("Download 671 MB");
    expect($("#try-recover").hidden).toBe(true);
    act.click(); await settle();
    expect(calls.filter(name => name === "start_effective_model_download")).toHaveLength(1);
    events["model-download-error"]({ payload: { model: "parakeet_int8", message: "You are offline." } }); await settle();
    expect($("#try-wait").textContent).toContain("You are offline.");
    expect(act.textContent).toBe("Try again");
    expect($("#try-model").textContent).toBe("Dictation needs a speech model on this computer.");
  });

  it("leaves the choice of another model within reach while it waits", async () => {
    perms = { microphone: true, accessibility: true };
    await bootAt("try");
    expect($("#try-choose").hidden).toBe(false);
    $("#try-choose").click(); await settle();
    expect(visibleStep()).toBe("setup");
  });

  it("on Done a late ready response cannot supersede a newer failed status", async () => {
    perms = { microphone: true, accessibility: true }; backend.onboarding_step = 7;
    let reply!: (result: unknown) => void;
    overrides.effective_model_status = () => new Promise(resolve => { reply = resolve; });
    await boot();
    expect($("#t-done").textContent).not.toContain("You’re set");
    expect($("#done-keys").hidden).toBe(true);
    overrides.effective_model_status = () => ({ status: "error" });
    events["model-download-error"]({ payload: { model: "parakeet_int8" } }); await settle();
    reply({ status: "ready" }); await settle();
    expect($("#done-how").textContent).toContain("Settings");
    expect($("#done-keys").hidden).toBe(true);
    overrides.effective_model_status = () => ({ status: "ready" });
    events["model-status"]({ payload: { status: "ready" } }); await settle();
    expect($("#done-how").textContent).toMatch(/hold/i);
    expect($("#done-keys").hidden).toBe(false);
    overrides.effective_model_status = () => { throw "offline"; };
    events["settings-changed"]({ payload: null }); await settle();
    expect($("#done-how").textContent).toContain("Settings");
    expect($("#done-how").textContent).not.toMatch(/hold/i);
  });

  it("a previously ready plan cannot mask an external model change or update the queue", async () => {
    perms = { microphone: true, accessibility: true }; backend.onboarding_step = 4;
    backend.polish_mode = "local_llm";
    overrides.effective_model_status = () => ({ model: "parakeet_int8", status: "ready" });
    await boot(); await clickNext();
    expect($('[data-model="dictation"]').dataset.state).toBe("ready");
    overrides.effective_model_status = () => ({ model: "parakeet_int8_202612", status: "error" });
    await clickNext();
    expect($("#try-model").textContent).toContain("needs a speech model");
    expect($("#try-recover").textContent).toBe("Choose a speech model");
    expect($(".ob-chat").hidden).toBe(true);
    events["model-download-done"]({ payload: { model: "parakeet_int8" } }); await settle();
    expect($('[data-model="cleanup"]').dataset.state).toBe("downloading");
    expect($("#try-model").textContent).toContain("needs a speech model");
    await clickNext();
    expect($("#done-how").textContent).toContain("Settings");
  });
});

describe("setup and downloads", () => {
  const december = "parakeet_int8_202612";
  async function resume(engine = december, step = 5) {
    perms = { microphone: true, accessibility: true };
    backend.stt_engine = engine; backend.onboarding_step = step;
    await boot();
  }

  const canaryDecember = "canary_202612";
  function translateWithDecember() {
    Object.assign(backend, { stt_language: "ro", translate_to_english: true });
    overrides.auth_get_state = () => ({ authenticated: true, capabilities: { canary: true } });
  }

  it("keeps December Canary translation and starts its separate download only after consent", async () => {
    translateWithDecember();
    overrides.effective_model_status = () => ({ status: "error", reason: "missing", model: canaryDecember });
    await resume(canaryDecember, 4);
    expect($("#setup-dictation-label").textContent).toMatch(/Canary.*Dec.*2026/);
    expect($("#setup-dictation-size").textContent).toBe("1.05 GB");
    expect($("#setup-dictation-reason").textContent).toMatch(/Romanian.*English/);
    expect($("#setup-use-recommended").hidden).toBe(true);
    expect($("#setup-recommended-reason").hidden).toBe(true);
    expect(next().textContent).toBe("Download model");
    expect(calls).not.toContain("start_effective_model_download");
    await clickNext();
    expect($(".dl-name").textContent).toMatch(/Canary.*Dec.*2026/);
    expect($(".dl-bar").getAttribute("aria-describedby")).toBe($(".dl-name").id);
    expect(ipc.invoke).toHaveBeenCalledWith("start_effective_model_download", { model: canaryDecember });
    expect(writes.every(s => s.stt_engine === canaryDecember && s.stt_language === "ro" && s.translate_to_english)).toBe(true);
  });

  it.each([4, 5])("observes a December Canary download from step %s without starting another or accepting older events", async step => {
    translateWithDecember();
    overrides.effective_model_status = () => ({ status: "downloading", model: canaryDecember, pct: 34 });
    await resume(canaryDecember, step);
    if (step === 4) {
      expect(next().textContent).toBe("Continue");
      await clickNext();
    }
    const row = $('[data-model="dictation"]');
    expect(row.querySelector(".dl-name")!.textContent).toMatch(/Canary.*Dec.*2026/);
    expect(row.querySelector(".dl-bytes")!.textContent).toContain("1.05 GB");
    expect(row.querySelector(".dl-pct")!.textContent).toBe("34%");
    events["model-progress"]({ payload: { model: canaryDecember, pct: 47 } });
    events["model-progress"]({ payload: { model: "canary", pct: 83 } });
    events["model-download-done"]({ payload: { model: "canary" } });
    expect(row.dataset.state).toBe("downloading");
    expect(row.querySelector(".dl-pct")!.textContent).toBe("47%");
    events["model-download-done"]({ payload: { model: canaryDecember } });
    expect(row.dataset.state).toBe("ready");
    expect(calls).not.toContain("start_effective_model_download");
  });

  it.each([true, false])("an unsaved recommendation cannot replace a newer December Canary translation (event delivered: %s)", async notified => {
    overrides.auth_get_state = () => ({ authenticated: true, capabilities: { canary: true } });
    overrides.effective_model_status = () => ({ status: "ready", model: backend.stt_engine });
    await resume(december, 4);
    $("#setup-use-recommended").click();
    expect($("#setup-dictation-label").textContent).toBe("Parakeet");
    Object.assign(backend, { stt_engine: canaryDecember, stt_language: "uk", translate_to_english: true });
    if (notified) {
      events["settings-changed"]({ payload: null }); await settle();
    } else {
      await clickNext();
      expect(visibleStep()).toBe("setup");
      expect($("#ob-note").textContent).toContain("changed");
    }
    expect($("#setup-dictation-label").textContent).toMatch(/Canary.*Dec.*2026/);
    expect($("#setup-dictation-reason").textContent).toMatch(/Ukrainian.*English/);
    expect($("#ob-typed-text").textContent).toBe("До зустрічі!");
    await clickNext();
    expect(backend).toMatchObject({ stt_engine: canaryDecember, stt_language: "uk", translate_to_english: true });
    expect(calls).not.toContain("start_effective_model_download");
  });

  it("rechecks the December Canary source before honoring an older setup selection", async () => {
    translateWithDecember();
    overrides.effective_model_status = () => ({ status: "error", reason: "missing", model: canaryDecember });
    await resume(canaryDecember, 4);
    backend.stt_language = "fr";
    await clickNext();
    expect(visibleStep()).toBe("setup");
    expect($("#ob-note").textContent).toContain("changed");
    expect(calls).not.toContain("start_effective_model_download");
    expect(writes).toHaveLength(0);
    expect(backend.stt_language).toBe("fr");
  });

  function decemberTransfer(pct?: number) {
    const model = canaryDecember;
    overrides.effective_model_status = () => pct === undefined
      ? { model, status: "error", reason: "missing" } : { model, status: "downloading", pct };
    overrides.model_download_status = () => pct === undefined ? []
      : [{ model, pct, bytes: 10_500_000 * pct, total: 1050 * MB, done: false }];
  }

  it.each(["error", "done", "progress", "missed"])("catches December transfer %s during the handoff from setup", async outcome => {
    translateWithDecember();
    decemberTransfer(34);
    await resume(canaryDecember, 4);
    let resolve!: (settings: Settings) => void;
    overrides.get_settings = () => new Promise(finish => { resolve = finish; });
    await clickNext();
    const model = canaryDecember;
    if (outcome === "error" || outcome === "missed") decemberTransfer();
    if (outcome === "error") {
      events["model-status"]({ payload: overrides.effective_model_status() });
      events["model-download-error"]({ payload: { model, message: "Network timed out" } });
    }
    if (outcome === "done") events["model-download-done"]({ payload: { model } });
    if (outcome === "progress") events["model-progress"]({ payload: { model, pct: 75 } });
    delete overrides.get_settings;
    resolve(structuredClone(backend)); await settle();
    expect(visibleStep()).toBe("download");
    expect(calls).not.toContain("start_effective_model_download");
    if (outcome === "done") expect($(".dl-row").dataset.state).toBe("ready");
    else if (outcome === "progress") expect($(".dl-pct").textContent).toBe("75%");
    else {
      expect($(".dl-retry").hidden).toBe(false);
      expect($(".dl-retry").textContent).toBe("Try again");
      expect($(".dl-pct").textContent).toBe("34%");
      expect($(".dl-bytes").textContent).toBe("1.05 GB total");
      if (outcome === "error") expect($(".dl-eta").textContent).toBe("Network timed out");
      $(".dl-retry").click(); await settle();
      expect(ipc.invoke).toHaveBeenCalledWith("start_effective_model_download", { model });
    }
  });

  it.each([4, 5])("recovers missed December progress and failure on focus after step %s", async step => {
    translateWithDecember();
    decemberTransfer(34);
    await resume(canaryDecember, step);
    if (step === 4) await clickNext();
    const row = $(".dl-row");
    expect($(".dl-pct").textContent).toBe("34%");
    decemberTransfer(81);
    window.dispatchEvent(new Event("focus")); await settle();
    expect($(".dl-pct").textContent).toBe("81%");
    expect($(".dl-bytes").textContent).toBe("851 MB of 1.05 GB");
    decemberTransfer();
    window.dispatchEvent(new Event("focus")); await settle();
    expect(row.dataset.state).toBe("error");
    expect($(".dl-retry").hidden).toBe(false);
    expect(next().textContent).toBe("Set up later");
    expect(calls).not.toContain("start_effective_model_download");
    expect(calls.filter(c => c === "auth_get_state")).toHaveLength(1);
  });

  it("a delayed December byte snapshot cannot suppress a newer foreground failure", async () => {
    translateWithDecember();
    decemberTransfer(34);
    let bytes!: (snapshot: unknown) => void;
    overrides.model_download_status = () => new Promise(resolve => { bytes = resolve; });
    await resume(canaryDecember);
    decemberTransfer();
    let finish!: () => void;
    overrides.llm_model_status = () => new Promise(resolve => { finish = () => resolve({ status: "error" }); });
    window.dispatchEvent(new Event("focus")); await settle();
    bytes([{ model: canaryDecember, pct: 34, bytes: 357 * MB, total: 1050 * MB }]); await settle();
    finish(); await settle();
    expect($(".dl-row").dataset.state).toBe("error");
    expect($(".dl-retry").hidden).toBe(false);
    expect(calls).not.toContain("start_effective_model_download");
  });

  it.each(["before", "during", "after"])("a December start %s a foreground read wins over stale missing or ready status", async when => {
    translateWithDecember();
    decemberTransfer();
    await resume(canaryDecember);
    let accept!: () => void;
    overrides.start_effective_model_download = () => new Promise<void>(resolve => { accept = resolve; });
    if (when === "before") { $(".dl-retry").click(); await settle(); }
    let finish!: () => void;
    overrides.llm_model_status = () => new Promise(resolve => { finish = () => resolve({ status: "error" }); });
    if (when !== "before") overrides.effective_model_status = () => ({ status: "ready", model: canaryDecember });
    window.dispatchEvent(new Event("focus")); await settle();
    if (when !== "before") { $(".dl-retry").click(); await settle(); }
    if (when === "during") { accept(); await settle(); }
    finish(); await settle();
    if (when !== "during") { accept(); await settle(); }
    expect($(".dl-row").dataset.state).toBe("downloading");
    expect($(".dl-retry").hidden).toBe(true);
    expect(calls.filter(c => c === "start_effective_model_download")).toHaveLength(1);
  });

  it.each(["start", "external", "retry"])("moves focus off a hidden December download action after %s", async transition => {
    translateWithDecember();
    decemberTransfer();
    await resume(canaryDecember);
    const action = $(".dl-retry");
    if (transition === "retry") {
      events["model-download-error"]({ payload: { model: canaryDecember, message: "Disk full" } });
    }
    action.focus();
    if (transition === "external") {
      decemberTransfer(23);
      window.dispatchEvent(new Event("focus"));
    } else action.click();
    await settle();
    expect(action.hidden).toBe(true);
    expect(document.activeElement).toBe(next());
    expect(calls.filter(c => c === "start_effective_model_download")).toHaveLength(transition === "external" ? 0 : 1);
  });

  it("adopts a December Canary download started in Settings while setup was in the background", async () => {
    translateWithDecember();
    overrides.effective_model_status = () => ({ status: "error", reason: "missing", model: canaryDecember });
    await resume(canaryDecember);
    expect($(".dl-retry").hidden).toBe(false);
    overrides.effective_model_status = () => ({ status: "downloading", model: canaryDecember, pct: 29 });
    window.dispatchEvent(new Event("focus")); await settle();
    expect($(".dl-pct").textContent).toBe("29%");
    expect($(".dl-retry").hidden).toBe(true);
    $(".dl-retry").click(); await settle();
    expect(calls).not.toContain("start_effective_model_download");
  });

  it("resumes a missing December Canary download without fetching until a deliberate click", async () => {
    translateWithDecember();
    overrides.effective_model_status = () => ({ status: "error", reason: "missing", model: canaryDecember });
    await resume(canaryDecember);
    const download = $(".dl-retry");
    expect(download.textContent).toBe("Download Canary · Dec 2026");
    expect(calls).not.toContain("start_effective_model_download");
    download.click(); download.click(); await settle();
    expect(calls.filter(name => name === "start_effective_model_download")).toHaveLength(1);
    expect(ipc.invoke).toHaveBeenCalledWith("start_effective_model_download", { model: canaryDecember });
  });

  it("keeps the saved December build on setup without changing the machine recommendation", async () => {
    overrides.effective_model_status = () => ({ status: "error", model: december });
    await resume(december, 4);
    expect($("#setup-dictation-label").textContent).toMatch(/Parakeet.*Dec.*2026/);
    expect($("#setup-dictation-size").textContent).toBe("660 MB");
    expect($("#setup-use-recommended").hidden).toBe(false);
    expect(calls).not.toContain("start_effective_model_download");
    await clickNext();
    expect($('[data-model="dictation"] .dl-name').textContent).toMatch(/Dec.*2026/);
    expect(writes.every(s => s.stt_engine === december)).toBe(true);
    expect(ipc.invoke).toHaveBeenCalledWith("start_effective_model_download", { model: december });
  });

  it.each([null, 8, 64])("keeps local polish opt-in for Pro, including on reopen (%s GB)", async memory_gb => {
    overrides.system_profile = () => ({ chip: "Device", memory_gb });
    overrides.effective_model_status = () => ({ status: "ready", model: december });
    await resume(december, 4);
    const cleanup = $<HTMLInputElement>("#setup-cleanup");
    expect(cleanup.checked).toBe(false);
    expect(cleanup.disabled).toBe(false);
    expect(next().textContent).toBe("Continue");
    await clickNext();
    expect(document.querySelector('[data-model="cleanup"]')).toBeNull();
    expect(backend.polish_mode).toBe("rule_based");
    expect(calls).not.toContain("start_llm_download");
    $("#ob-back").click(); await settle();
    expect(cleanup.checked).toBe(false);
  });

  it("explains the December alternative before switching and labels the actual download", async () => {
    const reason = "Recommended for your Romanian practice.";
    overrides.system_profile = () => ({
      recommended: { engine: december, label: "Parakeet · Dec 2026", size_mb: 660, reason },
    });
    await resume("parakeet_int8", 4);
    const use = $("#setup-use-recommended"), why = $("#setup-recommended-reason");
    expect(use.hidden).toBe(false);
    expect(why.hidden).toBe(false);
    expect(why.textContent).toBe(reason);
    expect($("#setup-dictation-size").textContent).toBe("671 MB");
    use.click();
    expect(why.hidden).toBe(true);
    expect($("#setup-dictation-reason").textContent).toBe(reason);
    expect($("#setup-dictation-size").textContent).toBe("660 MB");
    expect(backend.stt_engine).toBe("parakeet_int8");
    await clickNext();
    expect(backend.stt_engine).toBe(december);
    expect($('[data-model="dictation"] .dl-name').textContent).toBe("Parakeet · Dec 2026");
    expect(ipc.invoke).toHaveBeenCalledWith("start_effective_model_download", { model: december });
  });

  it("shares pending probes across model notifications and rechecks access on an auth change", async () => {
    let finish!: (value: unknown) => void;
    overrides.auth_get_state = () => new Promise(resolve => { finish = resolve; });
    await resume(december, 4);
    for (let i = 0; i < 6; i++) events["model-status"]({ payload: null });
    expect(next().disabled).toBe(true);
    finish({ authenticated: true, capabilities: { localLlm: true } }); await settle();
    const cleanup = $<HTMLInputElement>("#setup-cleanup");
    expect(cleanup.disabled).toBe(false);
    expect(calls.filter(c => c === "system_profile")).toHaveLength(1);
    events["settings-changed"]({ payload: null }); await settle();
    expect(calls.filter(c => c === "auth_get_state")).toHaveLength(1);
    overrides.auth_get_state = () => ({ authenticated: false });
    events["auth-state-changed"]({ payload: null }); await settle();
    expect(cleanup.disabled).toBe(true);
    expect(calls.filter(c => c === "auth_get_state")).toHaveLength(2);
    expect(calls.filter(c => c === "system_profile")).toHaveLength(2);
  });

  it.each([4, 5])("uses native auth events without a refresh loop or stale access on step %s", async step => {
    backend.polish_mode = "local_llm";
    overrides.auth_get_state = () => ({ authenticated: true, session_revision: 10, capabilities: { localLlm: true } });
    await resume(december, step);
    const hasPolish = () => step === 4 ? $<HTMLInputElement>("#setup-cleanup").checked : !!$('[data-model="cleanup"]');
    expect(hasPolish()).toBe(true);
    events["auth-state-changed"]({ payload: { authenticated: false, session_revision: 11 } }); await settle();
    expect(hasPolish()).toBe(false);
    events["auth-state-changed"]({ payload: { authenticated: true, session_revision: 10, capabilities: { localLlm: true } } }); await settle();
    expect(hasPolish()).toBe(false);
    expect(calls.filter(c => c === "auth_get_state")).toHaveLength(1);
    expect(calls).not.toContain("start_llm_download");
  });

  it("drops pending cloud and cleanup choices when the account changes", async () => {
    let owner = "one@example.test";
    overrides.auth_get_state = () => ({ authenticated: true, user: { email: owner }, capabilities: { localLlm: true, cloudStt: true } });
    await resume(december, 4);
    const cleanup = $<HTMLInputElement>("#setup-cleanup");
    const cloud = $<HTMLInputElement>('input[value="cloud"]');
    cloud.click(); cleanup.click();
    expect(cloud.checked && cleanup.checked).toBe(true);
    owner = "two@example.test";
    events["auth-state-changed"]({ payload: null }); await settle();
    expect(cloud.checked).toBe(false);
    expect(cleanup.checked).toBe(false);
    await clickNext();
    expect(backend.stt_engine).toBe(december);
    expect(backend.polish_mode).toBe("rule_based");
    expect(document.querySelector('[data-model="cleanup"]')).toBeNull();
  });

  it("remembers turning off local polish even when its model is already installed", async () => {
    backend.polish_mode = "local_llm";
    overrides.llm_model_status = () => ({ status: "ready" });
    await resume(december, 4);
    const cleanup = $<HTMLInputElement>("#setup-cleanup");
    expect(cleanup.checked).toBe(true);
    cleanup.click();
    await clickNext();
    expect(backend.polish_mode).toBe("rule_based");
    expect(calls).not.toContain("start_llm_download");
    expect(document.querySelector('[data-model="cleanup"]')).toBeNull();
  });

  it("requires a saved polish choice before requesting its large download", async () => {
    await resume(december, 4);
    $("#setup-cleanup").click();
    overrides.set_settings = () => { throw "disk full"; };
    await clickNext();
    expect(visibleStep()).toBe("setup");
    expect($("#ob-note").textContent).toContain("disk full");
    expect(calls).not.toContain("start_effective_model_download");
    expect(calls).not.toContain("start_llm_download");
  });

  it("retains a saved Pro polish preference when the switch is disabled", async () => {
    backend.polish_mode = "local_llm";
    overrides.auth_get_state = () => ({ authenticated: true, capabilities: { localLlm: false } });
    await resume(december, 4);
    expect($<HTMLInputElement>("#setup-cleanup").disabled).toBe(true);
    await clickNext();
    expect(backend.polish_mode).toBe("local_llm");
    expect(document.querySelector('[data-model="cleanup"]')).toBeNull();
  });

  it("does not restart a Pro-only polish download on a free account", async () => {
    backend.polish_mode = "local_llm";
    overrides.auth_get_state = () => ({ authenticated: true, capabilities: { localLlm: false } });
    overrides.effective_model_status = () => ({ status: "ready", model: december });
    await resume();
    expect(calls).not.toContain("start_llm_download");
    expect(document.querySelector('[data-model="cleanup"]')).toBeNull();
    expect(backend.polish_mode).toBe("local_llm");
  });

  it.each([false, true])("locks every setup control until Cloud saves and restores them on failure (%s)", async fail => {
    overrides.auth_get_state = () => ({ authenticated: true, capabilities: { localLlm: true, cloudStt: true } });
    await resume(december, 4);
    const cloud = $<HTMLInputElement>('input[name="setup-where"][value="cloud"]');
    const local = $<HTMLInputElement>('input[name="setup-where"][value="local"]');
    const cleanup = $<HTMLInputElement>("#setup-cleanup");
    const use = $<HTMLButtonElement>("#setup-use-recommended");
    const back = $<HTMLButtonElement>("#ob-back");
    let finish!: () => void;
    const saving = new Promise<void>(resolve => { finish = resolve; });
    overrides.set_settings = async args => {
      await saving;
      if (fail) throw "Disk full";
      backend = structuredClone((args as { new: typeof backend }).new);
    };
    cloud.click(); cleanup.click(); await clickNext();
    const controls = [cloud, local, cleanup, use, back, next()];
    expect(controls.every(control => control.disabled)).toBe(true);
    local.click(); use.click(); cleanup.click(); back.click(); next().click();
    expect(visibleStep()).toBe("setup");
    expect(cloud.checked).toBe(true);
    expect(cleanup.checked).toBe(true);
    finish(); await settle();
    expect(controls.every(control => !control.disabled)).toBe(true);
    if (fail) {
      expect(visibleStep()).toBe("setup");
      expect(backend.stt_engine).toBe(december);
      expect($("#ob-note").textContent).toContain("Disk full");
      expect(calls).not.toContain("start_llm_download");
      local.click();
      expect(local.checked).toBe(true);
    } else {
      expect(visibleStep()).toBe("download");
      expect(backend.stt_engine).toBe("cloud");
      expect(cloud.checked).toBe(true);
      expect($('[data-model="dictation"]').dataset.state).toBe("ready");
      expect(calls).not.toContain("start_effective_model_download");
    }
  });

  it("saves an explicit local choice against a fresh snapshot even when the previous setting was local", async () => {
    overrides.auth_get_state = () => ({ authenticated: true, capabilities: { cloudStt: true } });
    await resume("native", 4);
    backend.stt_engine = "cloud"; // Another window changed it, notification still in flight.
    $('input[value="cloud"]').click();
    $('input[value="local"]').click();
    await clickNext();
    expect(backend.stt_engine).toBe("native");
    expect(visibleStep()).toBe("download");
  });

  it("refreshes untouched choices without replacing unsaved explicit picks", async () => {
    backend.polish_mode = "local_llm";
    overrides.auth_get_state = () => ({ authenticated: true, capabilities: { cloudStt: true, localLlm: true } });
    overrides.effective_model_status = () => ({ model: backend.stt_engine, status: "ready" });
    await resume("native", 4);
    backend.stt_engine = "cloud";
    events["settings-changed"]({ payload: null }); await settle();
    expect($<HTMLInputElement>('input[value="cloud"]').checked).toBe(true);
    $('input[value="local"]').click();
    $("#setup-cleanup").click();
    backend.polish_mode = "local_llm";
    events["settings-changed"]({ payload: null }); await settle();
    expect($<HTMLInputElement>('input[value="local"]').checked).toBe(true);
    expect($<HTMLInputElement>("#setup-cleanup").checked).toBe(false);
    await clickNext();
    expect(backend.stt_engine).toBe("parakeet_int8");
    expect(backend.polish_mode).toBe("rule_based");
  });

  it("stops and refreshes when the engine changed silently before Continue", async () => {
    overrides.auth_get_state = () => ({ authenticated: true, capabilities: { cloudStt: true } });
    overrides.effective_model_status = () => ({ model: backend.stt_engine, status: "ready" });
    await resume("native", 4);
    backend.stt_engine = "cloud";
    await clickNext();
    expect(visibleStep()).toBe("setup");
    expect($<HTMLInputElement>('input[value="cloud"]').checked).toBe(true);
    expect($("#ob-note").textContent).toContain("changed");
    expect(calls).not.toContain("start_effective_model_download");
  });

  it("waits for the new selection to be saved before starting its download", async () => {
    await resume(december, 4);
    let finish!: () => void;
    const saved = new Promise<void>(resolve => { finish = resolve; });
    overrides.set_settings = async args => {
      await saved;
      backend = structuredClone((args as { new: typeof backend }).new);
    };
    $("#setup-use-recommended").click(); await clickNext();
    expect(calls).not.toContain("start_effective_model_download");
    finish(); await settle();
    expect(backend.stt_engine).toBe("parakeet_int8");
    expect(calls).toContain("start_effective_model_download");
  });

  it("does not download the previous build when a selection change fails", async () => {
    await resume(december, 4);
    overrides.set_settings = () => { throw "Settings conflict: changed elsewhere"; };
    $("#setup-use-recommended").click(); await clickNext();
    expect(calls).not.toContain("start_effective_model_download");
    expect(visibleStep()).toBe("setup");
    expect($("#ob-note").textContent).toContain("Could not save");
    expect(next().disabled).toBe(false);
  });

  it("does not start a newly selected model or optional cleanup just because setup reopened on downloads", async () => {
    backend.polish_mode = "local_llm";
    overrides.effective_model_status = () => ({ status: "error", model: december });
    await resume();
    const speech = $<HTMLButtonElement>('[data-model="dictation"] .dl-retry');
    const cleanup = $<HTMLButtonElement>('[data-model="cleanup"] .dl-retry');
    expect(speech.hidden).toBe(false);
    expect(speech.textContent).toMatch(/Download.*Parakeet.*Dec.*2026/);
    expect(cleanup.textContent).toContain("Download Local AI polish");
    expect($("#t-download").textContent).toBe("Choose your downloads");
    expect(calls).not.toContain("start_effective_model_download");
    expect(calls).not.toContain("start_llm_download");
    speech.click(); await settle();
    expect(ipc.invoke).toHaveBeenCalledWith("start_effective_model_download", { model: december });
    events["model-download-done"]({ payload: { model: december } }); await settle();
    expect(calls).not.toContain("start_llm_download");
    // Two were left to choose from, now it is one.
    expect($("#t-download").textContent).toBe("Download your model");
    cleanup.click(); await settle();
    expect(calls.filter(name => name === "start_llm_download")).toHaveLength(1);
  });

  it("shows the current engine behind Choose another model and waits for explicit consent", async () => {
    await resume(december, 6);
    backend.stt_engine = "parakeet_fp32";
    overrides.effective_model_status = () => ({ status: "error", model: "parakeet_fp32" });
    $("#try-choose").click(); await settle();
    expect(visibleStep()).toBe("setup");
    expect($("#setup-dictation-label").textContent).toBe("Parakeet Max");
    expect(next().textContent).toBe("Download model");
    expect(calls).not.toContain("start_effective_model_download");
    expect(calls).not.toContain("start_llm_download");
    await clickNext();
    expect(visibleStep()).toBe("download");
    expect(ipc.invoke).toHaveBeenCalledWith("start_effective_model_download", { model: "parakeet_fp32" });
  });

  it("keeps the pages for another model beside the path", async () => {
    await resume(december, 3);
    await clickNext();
    // Nobody has to choose a model to reach the practice.
    expect(visibleStep()).toBe("try");
    $("#try-choose").click(); await settle();
    expect($("#ob-progress").textContent).toBe("Speech");
    $("#ob-back").click(); await settle();
    expect(visibleStep()).toBe("try");
    $("#ob-back").click(); await settle();
    expect(visibleStep()).toBe("shortcut");
  });

  it("reconciles an older download plan on Back without reusing its consent", async () => {
    overrides.effective_model_status = () => ({ status: "ready", model: december });
    await resume(); await clickNext();
    overrides.effective_model_status = () => ({ status: "error", model: "parakeet_int8" });
    events["settings-changed"]({ payload: null }); await settle();
    $("#ob-back").click(); await settle();
    expect($('[data-model="dictation"] .dl-name').textContent).toBe("Parakeet Standard");
    expect($('[data-model="dictation"] .dl-retry').textContent).toContain("Download Parakeet Standard");
    expect(calls).not.toContain("start_effective_model_download");
  });

  it("tracks external downloads from a missing row, including completion without any progress", async () => {
    backend.polish_mode = "local_llm";
    await resume();
    const speech = $('[data-model="dictation"]');
    expect(speech.dataset.state).toBe("missing");
    events["model-progress"]({ payload: { model: december, pct: 61 } });
    expect(speech.dataset.state).toBe("downloading");
    expect(speech.querySelector(".dl-pct")!.textContent).toBe("61%");
    events["model-download-done"]({ payload: { model: december } });
    events["model-download-done"]({ payload: { model: "local_llm" } });
    expect(speech.dataset.state).toBe("ready");
    expect($('[data-model="cleanup"]').dataset.state).toBe("ready");
    expect(calls).not.toContain("start_effective_model_download");
    expect(calls).not.toContain("start_llm_download");
  });

  it.each(["error", "done"])("does not lose an early %s while restoring a plan with delayed auth", async outcome => {
    backend.polish_mode = "local_llm";
    let resolve!: (value: unknown) => void;
    const pending = new Promise(finish => { resolve = finish; });
    overrides.auth_get_state = () => pending;
    overrides.effective_model_status = () => ({ status: "downloading", model: december });
    await resume();
    overrides.effective_model_status = () => ({ status: outcome === "done" ? "ready" : "error", model: december });
    events["model-download-" + outcome]({ payload: { model: december, message: "Disk full" } });
    resolve({ authenticated: true, capabilities: { localLlm: true } });
    await settle();
    expect($('[data-model="dictation"]').dataset.state).toBe(outcome === "done" ? "ready" : "error");
    if (outcome === "error") {
      expect($('[data-model="dictation"] .dl-retry').hidden).toBe(false);
      expect($('[data-model="dictation"] .dl-eta').textContent).toContain("Disk full");
    }
    $('[data-model="cleanup"] .dl-retry').click(); await settle();
    expect(calls).toContain("start_llm_download");
  });

  it.each(["same", "model", "preference", "account", "access"])("only keeps an explicit queued request on Back for the unchanged plan (%s)", async edit => {
    let owner = "one@example.test", access = true;
    overrides.auth_get_state = () => ({ authenticated: true, user: { email: owner }, capabilities: { localLlm: access } });
    overrides.effective_model_status = () => ({ status: "error", model: december });
    await resume(december, 4);
    $("#setup-cleanup").click();
    await clickNext();
    expect($('[data-model="cleanup"]').dataset.state).toBe("waiting");
    await clickNext();
    if (edit === "account") owner = "two@example.test";
    if (edit === "access") access = false;
    if (edit === "model") backend.stt_engine = "parakeet_int8";
    if (edit === "preference") backend.polish_mode = "rule_based";
    overrides.effective_model_status = () => ({ status: "downloading", model: backend.stt_engine });
    $("#ob-back").click(); await settle();
    expect(visibleStep()).toBe("download");
    if (edit === "same") expect($('[data-model="cleanup"]').dataset.state).toBe("waiting");
    events["model-download-done"]({ payload: { model: backend.stt_engine } }); await settle();
    expect(calls.filter(call => call === "start_llm_download")).toHaveLength(edit === "same" ? 1 : 0);
    expect(calls.filter(call => call === "start_effective_model_download")).toHaveLength(1);
  });

  it.each(["account", "preference", "model", "access"])("rechecks queued consent before starting a background download after a change of %s", async change => {
    let owner = "one@example.test", access = true;
    overrides.auth_get_state = () => ({ authenticated: true, user: { email: owner }, capabilities: { localLlm: access } });
    await resume(december, 4);
    $("#setup-cleanup").click();
    await clickNext(); await clickNext();
    if (change === "account") owner = "two@example.test";
    if (change === "preference") backend.polish_mode = "rule_based";
    if (change === "model") backend.stt_engine = "native";
    if (change === "access") access = false;
    events["model-download-done"]({ payload: { model: december } }); await settle();
    expect(calls).not.toContain("start_llm_download");
  });

  it("ignores an earlier cleanup check after a failed attempt is retried", async () => {
    backend.polish_mode = "local_llm";
    overrides.effective_model_status = () => ({ status: "ready", model: december });
    await resume();
    let finish!: () => void;
    overrides.llm_model_status = () => new Promise(resolve => { finish = () => resolve({ status: "error" }); });
    const retry = $('[data-model="cleanup"] .dl-retry');
    retry.click(); await settle();
    events["model-download-error"]({ payload: { model: "local_llm", message: "Disk full" } });
    expect(retry.hidden).toBe(false);
    delete overrides.llm_model_status;
    retry.click(); await settle();
    expect(calls.filter(c => c === "start_llm_download")).toHaveLength(1);
    finish(); await settle();
    expect(calls.filter(c => c === "start_llm_download")).toHaveLength(1);
  });

  it("replaces a stale Downloads plan when the selected engine or access changes there", async () => {
    backend.polish_mode = "local_llm";
    overrides.effective_model_status = () => ({ status: "error", model: backend.stt_engine });
    await resume();
    backend.stt_engine = "parakeet_fp32";
    events["settings-changed"]({ payload: null }); await settle();
    expect($('[data-model="dictation"] .dl-retry').textContent).toContain("Download Parakeet Max");
    overrides.auth_get_state = () => ({ authenticated: false });
    events["auth-state-changed"]({ payload: null }); await settle();
    expect(document.querySelector('[data-model="cleanup"]')).toBeNull();
    expect(calls).not.toContain("start_effective_model_download");
    expect(calls).not.toContain("start_llm_download");
  });

  it("distinguishes delayed progress after an error from a confirmed retry in Settings", async () => {
    overrides.effective_model_status = () => ({ status: "downloading", model: december });
    await resume();
    const item = $('[data-model="dictation"]');
    events["model-progress"]({ payload: { model: december, pct: 15, bytes: 99 * MB, total: 660 * MB } });
    overrides.effective_model_status = () => ({ status: "error", model: december });
    events["model-download-error"]({ payload: { model: december, message: "Disk full" } });
    events["model-progress"]({ payload: { model: december, pct: 16 } });
    await settle();
    expect(item.dataset.state).toBe("error");
    overrides.effective_model_status = () => ({ status: "downloading", model: december });
    events["model-progress"]({ payload: { model: december, pct: 72 } });
    await settle();
    expect(item.dataset.state).toBe("downloading");
    expect(item.querySelector(".dl-pct")!.textContent).toBe("72%");
    expect(item.querySelector(".dl-bytes")!.textContent).not.toContain("99 MB");
    expect(item.querySelector<HTMLButtonElement>(".dl-retry")!.hidden).toBe(true);
    expect(item.textContent).not.toContain("Disk full");
    events["model-download-done"]({ payload: { model: december } });
    expect(item.dataset.state).toBe("ready");
    expect(calls).not.toContain("start_effective_model_download");
  });

  it("observes active speech and cleanup downloads without reissuing either request", async () => {
    backend.polish_mode = "local_llm";
    overrides.effective_model_status = () => ({ status: "downloading", model: december });
    overrides.llm_model_status = () => ({ status: "downloading" });
    await resume();
    events["model-download-done"]({ payload: null });
    expect($('[data-model="dictation"]').dataset.state).toBe("downloading");
    expect($('[data-model="cleanup"]').dataset.state).toBe("downloading");
    events["model-download-done"]({ payload: { model: "local_llm" } });
    expect($('[data-model="cleanup"]').dataset.state).toBe("ready");
    expect($('[data-model="dictation"]').dataset.state).toBe("downloading");
    events["model-download-done"]({ payload: { model: december } });
    expect($('[data-model="dictation"]').dataset.state).toBe("ready");
    expect(calls).not.toContain("start_effective_model_download");
    expect(calls).not.toContain("start_llm_download");
  });

  it("reconciles an installed speech model on focus without replacing the other download or its focus", async () => {
    backend.polish_mode = "local_llm";
    overrides.effective_model_status = () => ({ status: "downloading", model: december, pct: 15 });
    await resume();
    const cleanup = $('[data-model="cleanup"] .dl-retry');
    const speech = $('[data-model="dictation"]');
    cleanup.focus();
    overrides.effective_model_status = () => ({ status: "ready", model: december });
    window.dispatchEvent(new Event("focus")); await settle();
    expect(speech.dataset.state).toBe("ready");
    expect(speech.querySelector(".dl-pct")!.textContent).toBe("100%");
    expect(speech.querySelector('[role="progressbar"]')!.getAttribute("aria-valuenow")).toBe("100");
    expect(document.activeElement).toBe(cleanup);
    expect(calls.filter(c => c === "auth_get_state")).toHaveLength(1);
    expect(calls).not.toContain("start_llm_download");
    overrides.llm_model_status = () => ({ status: "ready" });
    window.dispatchEvent(new Event("focus")); await settle();
    expect(document.activeElement).toBe(next());
    expect($("#t-download").textContent).toContain("ready");
  });

  it("checks a freshly chosen plan on focus without starting an already installed queued model", async () => {
    await resume(december, 4);
    $("#setup-cleanup").click();
    await clickNext();
    overrides.effective_model_status = () => ({ status: "ready", model: december });
    overrides.llm_model_status = () => ({ status: "ready" });
    window.dispatchEvent(new Event("focus")); await settle();
    expect($("#t-download").textContent).toContain("ready");
    expect(calls.filter(c => c === "auth_get_state")).toHaveLength(1);
    expect(calls).not.toContain("start_llm_download");
  });

  it.each(["error", "progress", "legacy"])("keeps a newer %s event over a delayed foreground status", async kind => {
    overrides.effective_model_status = () => ({ status: "downloading", model: december, pct: 15 });
    await resume();
    overrides.effective_model_status = () => ({ status: "ready", model: december });
    let finish!: () => void;
    overrides.llm_model_status = () => new Promise(resolve => { finish = () => resolve({ status: "error" }); });
    window.dispatchEvent(new Event("focus")); await settle();
    if (kind === "error") events["model-download-error"]({ payload: { model: december, message: "Disk full" } });
    else events["model-progress"]({ payload: { model: kind === "legacy" ? undefined : december, pct: 74 } });
    finish(); await settle();
    expect($('[data-model="dictation"]').dataset.state).toBe(kind === "error" ? "error" : "downloading");
    if (kind !== "error") expect($(".dl-pct").textContent).toBe("74%");
  });

  it("resumes the December model without accepting progress or completion from another build", async () => {
    overrides.effective_model_status = () => ({ status: "downloading", model: december, pct: 26 });
    overrides.model_download_status = () => ({ model: "parakeet_int8", pct: 87, bytes: 554 * MB, total: 640 * MB });
    await resume();
    const row = $('[data-model="dictation"]');
    expect(row.querySelector(".dl-name")!.textContent).toMatch(/Dec.*2026/);
    expect(row.querySelector(".dl-pct")!.textContent).toBe("26%");
    expect(row.querySelector(".dl-bytes")!.textContent).toContain("660 MB");
    events["model-progress"]({ payload: { model: december, pct: 50, bytes: 330 * MB, total: 660 * MB } });
    for (const model of ["parakeet_int8", "parakeet_fp32", "unknown", "local_llm"]) {
      events["model-progress"]({ payload: { model, pct: 92 } });
      events["model-download-error"]({ payload: { model, message: "Other download failed" } });
      events["model-download-done"]({ payload: { model } });
    }
    expect(row.dataset.state).toBe("downloading");
    expect(row.querySelector(".dl-pct")!.textContent).toBe("50%");
    expect(row.querySelector(".dl-bytes")!.textContent).toBe("330 MB of 660 MB");
    events["model-download-error"]({ payload: { model: december, message: "Disk full" } });
    events["model-progress"]({ payload: { model: december, pct: 52 } });
    expect(row.dataset.state).toBe("error");
    expect(row.querySelector(".dl-eta")!.textContent).toContain("Disk full");
    const retry = row.querySelector<HTMLButtonElement>(".dl-retry")!;
    expect(retry.hidden).toBe(false);
    expect(retry.getAttribute("aria-label")).toBe("Try again, dictation download");
    retry.click(); await settle();
    expect(row.dataset.state).toBe("downloading");
    expect(row.querySelector(".dl-pct")!.textContent).toBe("0%");
    expect(retry.hidden).toBe(true);
    events["model-download-done"]({ payload: { model: december } });
    expect(row.dataset.state).toBe("ready");
    expect(row.querySelector('[role="progressbar"]')!.getAttribute("aria-valuenow")).toBe("100");
  });

  it("keeps a failed speech download actionable all the way to the dashboard", async () => {
    overrides.start_effective_model_download = () => { throw new Error("Another download is running."); };
    await resume();
    $(".dl-retry").click(); await settle();
    expect($("#t-download").textContent).toBe("Your download stopped");
    expect($("#dl-help").textContent).toContain("Settings");
    expect($(".dl-eta").textContent).toBe("Another download is running.");
    expect(next().textContent).toBe("Set up later");
    await clickNext();
    expect($("#try-model").hidden).toBe(false);
    expect($("#try-wait").textContent).toContain("Another download is running.");
    expect($("#try-wait").querySelector("button")!.hidden).toBe(false);
    await clickNext();
    expect($("#t-done").textContent).not.toContain("You’re set");
    expect($("#done-how").textContent).toContain("Settings");
    expect($("#done-how").textContent).not.toContain("downloading");
    expect(next().textContent).toBe("Open dashboard");
  });

  it("updates the practice step when its speech model arrives in the background", async () => {
    overrides.effective_model_status = () => ({ status: "downloading", model: december });
    await resume();
    await clickNext();
    expect($("#try-model").textContent).toMatch(/download/i);
    expect($("#try-model").textContent).not.toContain("later step");
    overrides.effective_model_status = () => ({ status: "ready", model: december });
    events["model-download-done"]({ payload: { model: december } }); await settle();
    expect($("#try-model").hidden).toBe(true);
    await clickNext();
    expect($("#done-how").textContent).toMatch(/hold/i);
    expect($("#done-how").textContent).not.toContain("downloading");
  });

  it("keeps dictation ready and reports an optional polish failure separately", async () => {
    backend.polish_mode = "local_llm";
    overrides.llm_model_status = () => ({ status: "downloading" });
    overrides.effective_model_status = () => ({ status: "ready", model: december });
    await resume();
    events["model-download-error"]({ payload: { model: "local_llm", message: "Disk full" } });
    expect($("#dl-help").textContent).toContain("Standard cleanup");
    await clickNext();
    expect($("#try-model").hidden).toBe(true);
    await clickNext();
    expect($("#done-how").textContent).toContain("Standard cleanup");
    expect($("#done-how").textContent).toMatch(/hold/i);
  });

  it("says that a PC cannot run local polish, downloads nothing and still finishes setup", async () => {
    const reason = "This PC’s processor can’t run AI polish. Dictation uses standard cleanup.";
    overrides.start_llm_download = () => { throw reason; };
    await resume(december, 4);
    $("#setup-cleanup").click();
    await clickNext();
    overrides.effective_model_status = () => ({ status: "ready", model: december });
    events["model-download-done"]({ payload: { model: december } }); await settle();
    const polish = $('[data-model="cleanup"]');
    expect(polish.dataset.state).toBe("error");
    expect(polish.querySelector('[role="alert"]')!.textContent).toBe(reason);
    expect($('[data-model="dictation"]').dataset.state).toBe("ready");
    await clickNext(); await clickNext(); await clickNext();
    expect(backend.onboarding_done).toBe(true);
    expect(ipc.close).toHaveBeenCalledOnce();
    expect(calls.filter(c => c === "start_llm_download")).toHaveLength(1);
  });

  it("clears a stale finish message when the in-flight model completes", async () => {
    overrides.effective_model_status = () => ({ status: "downloading", model: december });
    await resume();
    await clickNext(); await clickNext();
    expect($("#done-how").textContent).toMatch(/downloading/i);
    overrides.effective_model_status = () => ({ status: "ready", model: december });
    events["model-download-done"]({ payload: { model: december } }); await settle();
    expect($("#done-how").textContent).not.toMatch(/downloading/i);
    expect($("#done-how").textContent).toMatch(/hold/i);
  });

  it("resumes a ready December model without requesting another download", async () => {
    overrides.effective_model_status = () => ({ status: "ready", model: december });
    await resume();
    expect($('[data-model="dictation"] .dl-name').textContent).toMatch(/Dec.*2026/);
    expect($('[data-model="dictation"]').dataset.state).toBe("ready");
    expect(calls).not.toContain("start_effective_model_download");
    expect(writes).toHaveLength(0);
  });

  it.each(["speech first", "cleanup first", "live speech update"])(
    "restores both approved model downloads in one snapshot (%s)", async order => {
      backend.polish_mode = "local_llm";
      overrides.effective_model_status = () => ({ status: "downloading", model: december });
      overrides.llm_model_status = () => ({ status: "downloading", model: "local_llm" });
      let reply!: (result: unknown) => void;
      overrides.model_download_status = () => new Promise(resolve => { reply = resolve; });
      await resume();
      const speech = { model: december, pct: 40, bytes: 264 * MB, total: 660 * MB };
      const polish = { model: "local_llm", pct: 64, bytes: 640 * MB, total: 1000 * MB };
      if (order === "live speech update") {
        events["model-progress"]({ payload: { ...speech, pct: 50, bytes: 330 * MB } });
      }
      reply(order === "cleanup first" ? [polish, speech] : [speech, polish]);
      await settle();
      expect($('[data-model="dictation"] .dl-pct').textContent).toBe(order === "live speech update" ? "50%" : "40%");
      expect($('[data-model="cleanup"] .dl-pct').textContent).toBe("64%");
      expect(calls).not.toContain("start_llm_download");
      expect(calls).not.toContain("start_effective_model_download");
    },
  );

  it("a delayed catch-up cannot replace more recent progress for the same model", async () => {
    let reply!: (result: unknown) => void;
    overrides.effective_model_status = () => ({ status: "downloading", model: december });
    overrides.model_download_status = () => new Promise(resolve => { reply = resolve; });
    await resume();
    events["model-progress"]({ payload: { model: december, pct: 60, bytes: 396 * MB, total: 660 * MB } });
    reply({ model: december, pct: 50, bytes: 330 * MB, total: 660 * MB });
    await settle();
    expect($('[data-model="dictation"] .dl-pct').textContent).toBe("60%");
    expect($('[data-model="dictation"] .dl-bytes').textContent).toBe("396 MB of 660 MB");
  });

  it("recovers a matching completion missed before the download step opened", async () => {
    overrides.effective_model_status = () => ({ status: "downloading", model: december, pct: 95 });
    overrides.model_download_status = () => ({ model: december, pct: 100, done: true });
    await resume();
    expect($('[data-model="dictation"]').dataset.state).toBe("ready");
  });

  it("ignores duplicate dictation completion while the cleanup model is downloading", async () => {
    backend.polish_mode = "local_llm";
    await resume(december, 4); await clickNext();
    events["model-download-done"]({ payload: { model: december } }); await settle();
    events["model-download-done"]({ payload: { model: december } });
    events["model-download-error"]({ payload: { model: december, message: "Late error" } });
    expect($('[data-model="dictation"]').dataset.state).toBe("ready");
    expect($('[data-model="cleanup"]').dataset.state).toBe("downloading");
    events["model-download-done"]({ payload: { model: "local_llm" } });
    expect($('[data-model="cleanup"]').dataset.state).toBe("ready");
  });

  it.each(["canary", "canary_202612"])("tracks the effective Free model without replacing saved %s on setup or resume", async saved => {
    overrides.effective_model_status = () => ({ status: "error", model: "parakeet_int8" });
    await resume(saved, 4);
    expect($("#setup-dictation-size").textContent).toBe("671 MB");
    await clickNext();
    expect(backend.stt_engine).toBe(saved);
    events["model-download-done"]({ payload: { model: saved } });
    expect($('[data-model="dictation"]').dataset.state).toBe("downloading");
    events["model-download-done"]({ payload: { model: "parakeet_int8" } });
    expect($('[data-model="dictation"]').dataset.state).toBe("ready");
    vi.resetModules(); document.documentElement.innerHTML = html;
    await resume(saved);
    expect($('[data-model="dictation"] .dl-name').textContent).toContain("Parakeet");
    expect(backend.stt_engine).toBe(saved);
  });

  it("explains the audio transfer for a saved cloud choice", async () => {
    backend.stt_engine = "cloud";
    backend.onboarding_step = 4;
    perms = { microphone: true, accessibility: true };
    overrides.auth_get_state = () => ({ authenticated: true, capabilities: { cloudStt: true } });
    overrides.effective_model_status = () => ({ model: "cloud", status: "ready" });
    await boot();
    expect($("#perm-cloud").hidden).toBe(false);
    expect($("#perm-cloud").textContent).toContain("sends audio online");
    expect($("#setup-where").hidden).toBe(false);
    expect($("#setup-dictation-label").textContent).toContain("Keebye's servers and a speech provider");
    await clickNext(); await clickNext();
    expect(backend.stt_engine).toBe("cloud");
    expect(calls).not.toContain("start_effective_model_download");
    expect($("#try-how").textContent).toContain("Hold");
  });

  function expiredCloud() {
    overrides.auth_get_state = () => ({ authenticated: true, capabilities: { cloudStt: false, localLlm: false } });
    overrides.effective_model_status = () => ({
      model: "cloud", status: "error", message: "Cloud dictation is unavailable. Choose an on-device engine in Settings → Speech.",
    });
  }

  it("keeps unavailable Cloud selected when setup is deferred", async () => {
    expiredCloud();
    await resume("cloud", 4);
    expect($("#setup-dictation-label").textContent).toContain("Cloud dictation is unavailable");
    expect($("#setup-use-recommended").hidden).toBe(false);
    expect(next().textContent).toBe("Set up later");
    await clickNext();
    expect(backend.stt_engine).toBe("cloud");
    expect(calls).not.toContain("start_effective_model_download");
  });

  it("allows explicit recovery to a local model even without a machine profile", async () => {
    expiredCloud();
    overrides.system_profile = () => { throw "offline"; };
    await resume("cloud", 4);
    expect($("#setup-use-recommended").textContent).toMatch(/Parakeet/);
    $("#setup-use-recommended").click(); await settle();
    expect(backend.stt_engine).toBe("cloud");
    expect(next().textContent).toBe("Download model");
    await clickNext();
    expect(backend.stt_engine).toBe("parakeet_int8");
    expect(ipc.invoke).toHaveBeenCalledWith("start_effective_model_download", { model: "parakeet_int8" });
  });

  it.each([5, 6, 7])("on resuming step %s, unavailable Cloud offers local recovery without any download", async step => {
    expiredCloud();
    await resume("cloud", step);
    const help = $(step === 5 ? "#dl-help" : step === 6 ? "#try-model" : "#done-how").textContent;
    expect(help).toMatch(/Cloud dictation is unavailable.*on-device.*Settings/);
    expect(help).not.toMatch(/retry|download/i);
    expect(calls).not.toContain("start_effective_model_download");
    expect(writes).toHaveLength(0);
    if (step === 5) {
      expect($(".dl-retry").textContent).toMatch(/on-device/i);
      $(".dl-retry").click(); await settle();
      expect(visibleStep()).toBe("setup");
      expect($("#setup-use-recommended").hidden).toBe(false);
    }
    expect(backend.stt_engine).toBe("cloud");
  });

  it("rechecks Cloud access after switching accounts on the setup screen", async () => {
    overrides.auth_get_state = () => ({ authenticated: true, capabilities: { cloudStt: true } });
    overrides.effective_model_status = () => ({ model: "cloud", status: "ready" });
    await resume("cloud", 4);
    expect($("#setup-where").hidden).toBe(false);
    expiredCloud();
    events["auth-state-changed"]({ payload: null }); await settle();
    expect($("#setup-dictation-label").textContent).toContain("Cloud dictation is unavailable");
    expect($("#setup-where").hidden).toBe(true);
    expect(next().textContent).toBe("Set up later");
    expect(backend.stt_engine).toBe("cloud");
  });

  it("says how many models it downloads", async () => {
    await resume(december, 4);
    expect($('[data-step="setup"] .ob-lede').textContent).not.toMatch(/choose/i);
    expect(next().textContent).toBe("Download model");
    await clickNext();
    expect($("#t-download").textContent).toBe("Downloading your model");
    expect($("#dl-help").textContent).toBe("You can continue while your model downloads.");
    events["model-download-done"]({ payload: { model: december } });
    expect($("#t-download").textContent).toBe("Your model is ready");
  });

  it("says so when AI polish adds a second one", async () => {
    await resume(december, 4);
    $("#setup-cleanup").click();
    expect(next().textContent).toBe("Download models");
    await clickNext();
    expect($("#t-download").textContent).toBe("Downloading your models");
    expect($("#dl-help").textContent).toBe("You can continue while your models download.");
  });

  it("shows the machine and the recommended models", async () => {
    perms = { microphone: true, accessibility: true }; backend.onboarding_step = 4;
    await boot();
    expect($("#mac-chip").textContent).toBe("Apple M3 Pro");
    expect($("#mac-memory").textContent).toContain("36 GB");
    expect($("#setup-dictation-size").textContent).toBe("671 MB");
    expect(next().textContent).toBe("Download model");
  });

  it("falls back quietly when system_profile and model_download_status are missing", async () => {
    overrides.system_profile = () => { throw new Error("unknown command system_profile"); };
    overrides.auth_get_state = () => { throw new Error("offline"); };
    perms = { microphone: true, accessibility: true }; backend.onboarding_step = 4;
    await boot();
    expect($("#mac-chip").textContent).toBe("Your Mac");
    expect($("#setup-dictation-size").textContent).toBe("671 MB");
    expect($("#ob-note").textContent).toBe("");
    await clickNext();
    expect(visibleStep()).toBe("download");
    expect(calls).toContain("start_effective_model_download");
    expect($("#ob-note").textContent).toBe("");
    expect(next().disabled).toBe(false);
  });

  it("shows real progress: percent, MB of MB, speed and time left", async () => {
    perms = { microphone: true, accessibility: true }; backend.onboarding_step = 4;
    await boot();
    await clickNext();
    events["model-progress"]({ payload: { pct: 0, bytes: 0, total: 640 * MB } });
    vi.setSystemTime(10_000);
    events["model-progress"]({ payload: { pct: 50, bytes: 320 * MB, total: 640 * MB } });
    await settle();
    const row = $('[data-model="dictation"]');
    expect(row.querySelector(".dl-pct")!.textContent).toBe("50%");
    expect(row.querySelector(".dl-bytes")!.textContent).toBe("320 MB of 640 MB");
    expect(row.querySelector(".dl-speed")!.textContent).toBe("32 MB/s");
    expect(row.querySelector(".dl-eta")!.textContent).toBe("10 s left");
    expect(row.querySelector('[role="progressbar"]')!.getAttribute("aria-valuenow")).toBe("50");
  });

  it("starts the cleanup model after dictation finishes", async () => {
    perms = { microphone: true, accessibility: true }; backend.onboarding_step = 4;
    await boot();
    $("#setup-cleanup").click();
    await clickNext();
    expect(calls).not.toContain("start_llm_download");
    overrides.effective_model_status = () => ({ status: "ready" });
    events["model-download-done"]({ payload: null }); await settle();
    expect($('[data-model="dictation"]').dataset.state).toBe("ready");
    expect($('[data-model="dictation"] .dl-check')).not.toBeNull();
    expect(calls).toContain("start_llm_download");
    expect(backend.polish_mode).toBe("local_llm");
  });

  it("catches up from model_download_status when it exists", async () => {
    overrides.effective_model_status = () => ({ status: "downloading" });
    overrides.model_download_status = () => ({ pct: 40, bytes: 256 * MB, total: 640 * MB });
    perms = { microphone: true, accessibility: true }; backend.onboarding_step = 5;
    await boot();
    expect($('[data-model="dictation"] .dl-bytes').textContent).toBe("256 MB of 640 MB");
  });
});

describe("dictation availability during practice", () => {
  async function practice(step = 6, status = "ready") {
    perms = { microphone: true, accessibility: true };
    backend.onboarding_step = step;
    backend.languages = ["ro", "en", "fr"];
    overrides.effective_model_status = () => ({ status, model: "parakeet_int8" });
    await boot();
  }

  const phase = (state: string, destination?: string) => events["pill-state"]({ payload: { state, destination } });

  it("keeps the reason of a dictation that failed on the page, with the way to the microphone", async () => {
    await practice();
    const said = $("#try-cheer"), mic = $("#try-mic");
    phase("recording"); phase("transcribing");
    events["session-error"]({ payload: { message: "No sound from the microphone. Check that it is connected and not muted." } });
    phase("idle");
    expect(said.textContent).toBe("No sound from the microphone. Check that it is connected and not muted.");
    expect(mic.hidden).toBe(false);
    // The next try starts clean.
    phase("recording");
    expect(said.textContent).toContain("Listening…");
    expect(mic.hidden).toBe(true);
    events["session-error"]({ payload: { message: "No words recognised. Try again, closer to the microphone." } });
    phase("idle");
    mic.click(); await settle();
    expect(visibleStep()).toBe("microphone");
    expect(next().textContent).toBe("Return to practice");
    await clickNext();
    expect(visibleStep()).toBe("try");
    expect(said.textContent).toBe("");
  });

  it.each([
    ["inject-refused", { reason: "Could not insert text. Check clipboard access and try again." }, "Could not insert text. Check clipboard access and try again."],
    ["inject-fallback", { rest: false }, "Your words are on the clipboard. Press ⌘V to paste them here."],
    ["inject-fallback", { rest: true }, "The rest of your words is on the clipboard. Press ⌘V to paste it here."],
  ])("says what to do when the practice words did not arrive (%s)", async (name, payload, text) => {
    await practice();
    phase("recording"); phase("injecting");
    events[name]({ payload }); phase("idle");
    expect($("#try-cheer").textContent).toBe(text);
    expect($("#try-mic").hidden).toBe(true);
    expect(document.activeElement).toBe($("#try-field"));
  });

  it.each(["Finish", "revoked access"])("keeps the phrase without replaying success after %s", async reason => {
    await practice();
    const field = $<HTMLTextAreaElement>("#try-field");
    phase("recording"); phase("injecting");
    field.value = "Bună ziua!"; field.dispatchEvent(new Event("input"));
    phase("idle");
    expect($("#try-cheer").textContent).toContain("Your words");
    if (reason === "Finish") {
      await clickNext();
      expect(visibleStep()).toBe("done");
      $("#ob-back").click(); await settle();
    } else {
      perms.microphone = false;
      window.dispatchEvent(new Event("focus")); await settle();
      expect(field.disabled).toBe(true);
      perms.microphone = true;
      window.dispatchEvent(new Event("focus")); await settle();
    }
    expect(field.disabled).toBe(false);
    expect(field.value).toBe("Bună ziua!");
    expect($("#try-cheer").textContent).toBe("");
    expect($('[data-step="try"]').classList.contains("is-celebrating")).toBe(false);
  });

  it("reveals the focused practice field and its changing feedback without following unrelated recordings", async () => {
    const field = $<HTMLTextAreaElement>("#try-field"), status = $("#try-cheer");
    field.scrollIntoView = vi.fn();
    status.scrollIntoView = vi.fn();
    await practice();
    const nearest = { block: "nearest", inline: "nearest" };
    expect(field.scrollIntoView).toHaveBeenCalledWith(nearest);
    phase("recording", "claude");
    expect(status.scrollIntoView).not.toHaveBeenCalled();
    phase("recording");
    expect(status.scrollIntoView).toHaveBeenCalledWith(nearest);
    phase("injecting");
    field.value = "Bună ziua!"; field.dispatchEvent(new Event("input"));
    vi.mocked(status.scrollIntoView).mockClear();
    phase("idle");
    expect(status.scrollIntoView).toHaveBeenCalledWith(nearest);
    expect(document.activeElement).toBe(field);
    $("#try-another").focus();
    vi.mocked(status.scrollIntoView).mockClear();
    phase("recording");
    expect(status.scrollIntoView).not.toHaveBeenCalled();
  });

  it("keeps a slow practice result on its original language and step until insertion finishes", async () => {
    await practice();
    const field = $<HTMLTextAreaElement>("#try-field");
    phase("recording"); phase("transcribing");
    expect($("#try-cheer").textContent).toMatch(/transcribing/i);
    expect(field.disabled).toBe(false);
    expect(next().disabled).toBe(true);
    $("#try-another").click(); $("#ob-back").click(); await clickNext();
    expect(visibleStep()).toBe("try");
    expect($("#try-example").lang).toBe("ro");
    expect(document.activeElement).toBe(field);
    phase("injecting");
    field.value = "Bună ziua!"; field.dispatchEvent(new Event("input"));
    expect($("#try-cheer").textContent).not.toContain("Your words");
    expect(next().disabled).toBe(true);
    phase("idle");
    expect($("#try-cheer").textContent).toContain("Your words");
    expect(next().disabled).toBe(false);
    $("#try-another").click();
    expect($("#try-example").lang).toBe("en");
    expect(field.value).toBe("Bună ziua!");
  });

  it("greets the words of a long practice dictation too", async () => {
    await practice();
    const field = $<HTMLTextAreaElement>("#try-field"), said = $("#try-cheer");
    phase("recording");
    // The app ends a recording after five minutes.
    vi.advanceTimersByTime(300_000);
    expect(said.textContent).toMatch(/listening/i);
    phase("transcribing");
    vi.advanceTimersByTime(20_000);
    expect(said.textContent).toMatch(/transcribing/i);
    phase("injecting");
    field.value = "Bună ziua!"; field.dispatchEvent(new Event("input"));
    phase("idle");
    expect(said.textContent).toContain("Your words are here");
  });

  it("gives the controls back when the end of a recording is never told", async () => {
    await practice();
    phase("recording");
    expect(next().disabled).toBe(true);
    vi.advanceTimersByTime(310_000);
    expect(next().disabled).toBe(false);
    expect($("#try-cheer").textContent).toBe("");
  });

  it.each(["blur", "timeout", "escape", "idle"])("releases practice on %s and ignores a late injection", async reason => {
    await practice();
    const field = $<HTMLTextAreaElement>("#try-field");
    phase("recording", "english"); phase("transcribing");
    expect(next().disabled).toBe(true);
    if (reason === "blur") window.dispatchEvent(new Event("blur"));
    if (reason === "escape") field.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    if (reason === "timeout") vi.advanceTimersByTime(60_000);
    if (reason === "idle") phase("idle");
    phase("injecting");
    expect(next().disabled).toBe(false);
    expect($<HTMLButtonElement>("#ob-back").disabled).toBe(false);
    expect($<HTMLButtonElement>("#try-another").disabled).toBe(false);
    expect($("#try-cheer").textContent).toBe("");
  });

  it("leaves keyboard focus and navigation alone for unrelated or unfocused recordings", async () => {
    await practice();
    phase("recording", "claude"); phase("transcribing");
    expect(next().disabled).toBe(false);
    $("#try-another").focus();
    phase("recording"); phase("transcribing");
    expect(next().disabled).toBe(false);
    expect(document.activeElement).toBe($("#try-another"));
  });

  it("protects the first Tab during insertion but allows a deliberate keyboard exit", async () => {
    await practice();
    const field = $<HTMLTextAreaElement>("#try-field");
    const tab = () => field.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", cancelable: true }));
    phase("recording"); phase("transcribing");
    expect(tab()).toBe(false);
    expect($("#try-cheer").textContent).toMatch(/Tab again/i);
    phase("injecting");
    expect(tab()).toBe(true);
    expect(next().disabled).toBe(false);
    next().focus();
    phase("idle");
    expect(document.activeElement).toBe(next());
  });

  it("does not mistake editing while waiting for a successful dictation", async () => {
    await practice();
    const field = $<HTMLTextAreaElement>("#try-field");
    phase("recording"); phase("transcribing");
    field.value = "My correction"; field.setSelectionRange(3, 5);
    field.dispatchEvent(new InputEvent("input", { inputType: "insertText" }));
    phase("idle");
    expect($("#try-cheer").textContent).toBe("");
    expect(document.activeElement).toBe(field);
    expect([field.selectionStart, field.selectionEnd]).toEqual([3, 5]);
    expect(field.value).toBe("My correction");
  });

  it("repairs a refused key in place while preserving a corrected phrase, language and selection", async () => {
    await practice();
    $("#try-another").click();
    const field = $<HTMLTextAreaElement>("#try-field");
    field.value = "Bună, Keebye!";
    field.dispatchEvent(new Event("input"));
    field.setSelectionRange(6, 12);
    const refused = { requested: "RightCmd", armed: "LeftOption" };
    overrides.hotkey_status = () => refused;
    events["hotkey-armed"]({ payload: refused }); await settle();
    expect(field.disabled).toBe(true);
    expect($("#try-how").textContent).toBe("");
    expect($("#try-model").textContent).toContain("Left ⌥");
    expect(document.activeElement).toBe($("#try-recover"));
    $("#try-recover").click(); await settle();
    expect(visibleStep()).toBe("shortcut");
    expect(next().textContent).toMatch(/return to practice/i);
    expect(backend.onboarding_step).toBe(6);
    delete overrides.hotkey_status;
    $('#hk-chips [data-hotkey="Fn"]').click(); await settle();
    await clickNext();
    expect(visibleStep()).toBe("try");
    expect(document.activeElement).toBe(field);
    expect(field.value).toBe("Bună, Keebye!");
    expect([field.selectionStart, field.selectionEnd]).toEqual([6, 12]);
    expect($("#try-example").lang).toBe("en");
    expect($("#try-how").textContent).toContain("Fn");
    expect(writes.map(item => item.onboarding_step)).toEqual([6]);
    expect(calls).not.toContain("start_effective_model_download");
    expect(calls).not.toContain("system_profile");
  });

  it("offers a permission repair when the Mac listener is missing and clears it after rearming", async () => {
    overrides.hotkey_status = () => ({ requested: "RightCmd", armed: null });
    overrides.shortcut_access = () => "monitoring";
    await practice(7);
    $("#done-recover").click(); await settle();
    expect($("#hk-status").textContent).toContain("Input Monitoring");
    expect($("#hk-access").hidden).toBe(false);
    expect(calls).not.toContain("open_input_monitoring");
    $("#hk-access").click(); await settle();
    expect(calls).toContain("open_input_monitoring");
    delete overrides.hotkey_status;
    events["hotkey-armed"]({ payload: { requested: "RightCmd", armed: "RightCmd" } }); await settle();
    expect($("#hk-access").hidden).toBe(true);
    await clickNext();
    expect($("#done-keys").hidden).toBe(false);
  });

  it("withholds the final shortcut recap when the listener is missing and restores it after repair", async () => {
    Object.assign(backend, { use_cases: ["agents"], factory_target: true, factory_destination: "claude" });
    overrides.hotkey_status = () => ({ requested: "RightCmd", armed: null });
    await practice(7);
    expect($("#t-done").textContent).not.toMatch(/set/);
    expect($("#done-keys").hidden).toBe(true);
    expect($("#done-draft").hidden).toBe(true);
    expect($("#done-recover").hidden).toBe(false);
    $("#done-recover").click(); await settle();
    expect(visibleStep()).toBe("shortcut");
    delete overrides.hotkey_status;
    $('#hk-chips [data-hotkey="Fn"]').click(); await settle();
    await clickNext();
    expect(visibleStep()).toBe("done");
    expect($("#done-keys").hidden).toBe(false);
    expect($("#done-status").hidden).toBe(false);
    expect($("#done-how").textContent).toContain("Fn");
    expect(calls).not.toContain("open_dashboard");
  });

  it("keeps practice available after a late, superseded listener check", async () => {
    let reply!: (result: unknown) => void;
    overrides.hotkey_status = () => new Promise(resolve => { reply = resolve; });
    await practice();
    expect($("#try-practice").hidden).toBe(true);
    delete overrides.hotkey_status;
    events["hotkey-armed"]({ payload: { requested: "RightCmd", armed: "RightCmd" } }); await settle();
    reply({ requested: "RightCmd", armed: null }); await settle();
    expect($("#try-practice").hidden).toBe(false);
    expect(document.activeElement).toBe($("#try-field"));
  });

  it("resumes practice when secure input ends without asking for a different key", async () => {
    await practice();
    events["dictation-availability"]({ payload: { available: false, reason: "secure_input" } }); await settle();
    expect($("#try-model").textContent).toMatch(/secure input/i);
    expect($("#try-recover").hidden).toBe(true);
    events["dictation-availability"]({ payload: { available: true, reason: "ready" } }); await settle();
    expect(document.activeElement).toBe($("#try-field"));
  });

  it("keeps keyboard focus in practice if the shortcut action disappears while paused", async () => {
    await practice();
    events["dictation-availability"]({ payload: { available: false, reason: "shortcut" } }); await settle();
    expect(document.activeElement).toBe($("#try-recover"));
    events["dictation-availability"]({ payload: { available: false, reason: "disabled" } }); await settle();
    expect($("#try-recover").hidden).toBe(true);
    expect(document.activeElement).toBe($("#t-try"));
    events["dictation-availability"]({ payload: { available: true, reason: "ready" } }); await settle();
    expect(document.activeElement).toBe($("#try-field"));
  });

  it("checks actual access after a delayed model download and returns directly to practice", async () => {
    await practice(6, "downloading");
    perms.microphone = false;
    overrides.effective_model_status = () => ({ status: "ready", model: "parakeet_int8" });
    events["model-download-done"]({ payload: { model: "parakeet_int8" } }); await settle();
    expect($("#try-practice").hidden).toBe(true);
    expect($("#try-model").textContent).toMatch(/permission/i);
    expect($("#try-recover").hidden).toBe(false);
    expect($("#try-recover").textContent).toMatch(/permission/i);
    $("#try-recover").click(); await settle();
    expect(visibleStep()).toBe("microphone");
    expect(next().textContent).toBe("Skip for now");
    expect($("#perm-mic-btn").hidden).toBe(false);
    expect(calls).not.toContain("request_microphone");
    expect(backend.onboarding_step).toBe(6);
    $("#perm-mic-btn").click(); await settle();
    expect(next().textContent).toMatch(/practice/i);
    await clickNext();
    expect(visibleStep()).toBe("try");
    expect(document.activeElement).toBe($("#try-field"));
    expect($("#try-example").lang).toBe("ro");
    expect(backend.languages).toEqual(["ro", "en", "fr"]);
    expect(calls).not.toContain("start_effective_model_download");
  });

  it("keeps the active text field and selection during a recording and across a permission repair", async () => {
    await practice();
    const field = $<HTMLTextAreaElement>("#try-field");
    field.value = "Bună ziua";
    field.setSelectionRange(4, 4);
    events["dictation-availability"]({ payload: { available: false, reason: "busy" } }); await settle();
    expect(field.disabled).toBe(false);
    expect(document.activeElement).toBe(field);
    expect(field.selectionStart).toBe(4);
    perms.accessibility = false;
    events["dictation-availability"]({ payload: { available: false, reason: "permissions" } }); await settle();
    expect(field.disabled).toBe(true);
    expect(document.activeElement).toBe($("#try-recover"));
    $("#try-recover").click(); await settle();
    $("#perm-ax-btn").click(); await settle();
    expect(writes.at(-1)?.onboarding_step).toBe(6);
    await clickNext();
    expect(visibleStep()).toBe("try");
    expect(field.value).toBe("Bună ziua");
    expect(field.selectionStart).toBe(4);
  });

  it("rechecks on foreground, discards late availability, and never claims disabled dictation is ready", async () => {
    await practice(7);
    let reply!: (result: unknown) => void;
    overrides.dictation_availability = () => new Promise(resolve => { reply = resolve; });
    window.dispatchEvent(new Event("focus")); await settle();
    events["dictation-availability"]({ payload: { available: false, reason: "disabled" } }); await settle();
    expect($("#done-how").textContent).toContain("Enable Dictation");
    reply({ available: true, reason: "ready" }); await settle();
    expect($("#done-keys").hidden).toBe(true);
    expect($("#t-done").textContent).not.toMatch(/set/);
    delete overrides.dictation_availability;
    window.dispatchEvent(new Event("focus")); await settle();
    expect($("#done-keys").hidden).toBe(false);
    expect($("#done-how").textContent).toMatch(/hold/i);
    expect(calls).not.toContain("auth_get_state");
  });

  it("returns from the permission step to Finish instead of restarting personalization", async () => {
    await practice(7);
    perms.accessibility = false;
    window.dispatchEvent(new Event("focus")); await settle();
    expect($("#done-how").textContent).toMatch(/permission/i);
    expect($("#done-keys").hidden).toBe(true);
    $("#done-recover").click(); await settle();
    expect(visibleStep()).toBe("typing");
    perms.accessibility = true;
    window.dispatchEvent(new Event("focus")); await settle();
    await clickNext();
    expect(visibleStep()).toBe("done");
    expect($("#done-keys").hidden).toBe(false);
    expect(calls).not.toContain("request_accessibility");
  });

  it("falls back to fresh permission checks on older clients", async () => {
    overrides.dictation_availability = () => { throw "unknown command"; };
    await practice();
    expect($("#try-practice").hidden).toBe(false);
    perms.microphone = false;
    events["model-status"]({ payload: { status: "ready" } }); await settle();
    expect($("#try-practice").hidden).toBe(true);
    expect($("#try-model").textContent).toMatch(/permission/i);
  });

  it("keeps an insertion denial visible when the live availability check fails", async () => {
    await practice();
    overrides.dictation_availability = () => { throw "interrupted"; };
    overrides.insertion_access = () => "blocked";
    events["model-status"]({ payload: { status: "ready" } }); await settle();
    expect($("#try-practice").hidden).toBe(true);
    expect($("#try-model").textContent).toMatch(/blocking text insertion/i);
  });

  it("only starts practicing once the running dictation finishes and an account is available", async () => {
    overrides.dictation_availability = () => ({ available: false, reason: "busy" });
    await practice();
    expect($("#try-practice").hidden).toBe(true);
    expect($("#try-model").textContent).toMatch(/current dictation/);
    events["dictation-availability"]({ payload: { available: false, reason: "signed_out" } }); await settle();
    expect($("#try-model").textContent).toContain("Sign in");
    delete overrides.dictation_availability;
    events["dictation-availability"]({ payload: { available: true, reason: "ready" } }); await settle();
    expect(document.activeElement).toBe($("#try-field"));
    expect(calls).not.toContain("auth_get_state");
  });
});

describe("speech configuration recovery", () => {
  const reason = "English translation needs Canary access. Turn off translation or check your plan.";
  async function resume(step: number, status: Record<string, unknown> = { reason: "configuration", message: reason }) {
    perms = { microphone: true, accessibility: true };
    Object.assign(backend, { onboarding_step: step, stt_engine: "canary", stt_language: "ro", translate_to_english: true });
    overrides.effective_model_status = () => ({ status: "error", model: "canary", ...status });
    await boot();
  }

  it("pauses a resumed December Canary transfer after access expires, ignoring stale completion", async () => {
    perms = { microphone: true, accessibility: true };
    const model = "canary_202612";
    Object.assign(backend, { onboarding_step: 5, stt_engine: model, stt_language: "ro", translate_to_english: true });
    overrides.effective_model_status = () => ({ status: "downloading", model, pct: 26 });
    await boot();
    overrides.effective_model_status = () => ({ status: "error", model, reason: "configuration", message: reason });
    events["auth-state-changed"]({ payload: { authenticated: true, capabilities: { canary: false } } }); await settle();
    events["model-download-done"]({ payload: { model } }); await settle();
    expect($(".dl-bar").hidden).toBe(true);
    expect($("#dl-help").textContent).toBe(reason);
    expect($(".dl-retry").textContent).toMatch(/Choose/);
    expect(calls).not.toContain("start_effective_model_download");
    expect(writes).toHaveLength(0);
  });

  it("explains a blocked translation without downloading or clearing the saved choice", async () => {
    await resume(4);
    expect($("#setup-dictation-reason").textContent).toBe(reason);
    expect($("#setup-dictation-size").textContent).toBe("Unavailable");
    expect($("#setup-recommended-reason").textContent).toMatch(/turns off.*translation/i);
    expect($("#setup-cleanup-row").hidden).toBe(true);
    expect(next().textContent).toBe("Set up later");
    await clickNext();
    expect(visibleStep()).toBe("done");
    expect($("#done-how").textContent).toBe(reason);
    expect($("#done-recover").hidden).toBe(false);
    $("#done-recover").click(); await settle();
    expect(visibleStep()).toBe("setup");
    expect(calls).not.toContain("start_effective_model_download");
    expect(writes.every(s => s.stt_engine === "canary" && s.translate_to_english)).toBe(true);
    $("#setup-use-recommended").click(); await settle();
    expect(document.activeElement).toBe(next());
    expect($("#setup-cleanup-row").hidden).toBe(false);
    expect(backend.stt_engine).toBe("canary");
    expect(next().textContent).toBe("Download model");
    await clickNext();
    expect(backend.stt_engine).toBe("parakeet_int8");
    expect(backend.translate_to_english).toBe(false);
    expect(backend.stt_language).toBe("ro");
    expect(ipc.invoke).toHaveBeenCalledWith("start_effective_model_download", { model: "parakeet_int8" });
  });

  it("keeps a resumed download blocked through stale transfer events until access returns", async () => {
    await resume(5);
    events["model-progress"]({ payload: { model: "canary", pct: 55 } });
    events["model-download-done"]({ payload: { model: "canary" } }); await settle();
    expect($("#dl-help").textContent).toBe(reason);
    expect($(".dl-bar").hidden).toBe(true);
    expect($(".dl-retry").textContent).toMatch(/Choose/);
    overrides.effective_model_status = () => ({ status: "ready", model: "canary" });
    events["auth-state-changed"]({ payload: { authenticated: true, capabilities: { canary: true } } }); await settle();
    expect($('[data-model="dictation"]').dataset.state).toBe("ready");
    expect($("#dl-help").textContent).not.toContain(reason);
    expect(calls).not.toContain("start_effective_model_download");
    expect(writes).toHaveLength(0);
  });

  it("rechecks a resumed blocked model on foreground without polling or fetching another account", async () => {
    await resume(5);
    overrides.effective_model_status = () => ({ status: "ready", model: "canary" });
    window.dispatchEvent(new Event("focus")); await settle();
    expect($('[data-model="dictation"]').dataset.state).toBe("ready");
    expect(calls.filter(name => name === "auth_get_state")).toHaveLength(1);
    expect(calls).not.toContain("start_effective_model_download");
    expect(writes).toHaveLength(0);
  });

  it("replaces a previously available download with the current configuration issue", async () => {
    await resume(5, { reason: "missing", message: "Selected speech model is not downloaded." });
    expect($(".dl-retry").textContent).toMatch(/Download Canary/);
    overrides.effective_model_status = () => ({ status: "error", model: "canary", reason: "configuration", message: reason });
    events["auth-state-changed"]({ payload: { authenticated: true, capabilities: { canary: false } } }); await settle();
    expect($("#dl-help").textContent).toBe(reason);
    $(".dl-retry").click(); await settle();
    expect(visibleStep()).toBe("setup");
    expect(calls).not.toContain("start_effective_model_download");
  });

  it("stops a retry loop when access changes as the user requests the download", async () => {
    await resume(5, { reason: "missing" });
    overrides.start_effective_model_download = () => { throw reason; };
    $(".dl-retry").click(); await settle();
    expect($("#dl-help").textContent).toBe(reason);
    expect($(".dl-retry").textContent).toMatch(/Choose/);
    $(".dl-retry").click(); await settle();
    expect(visibleStep()).toBe("setup");
    expect(calls.filter(name => name === "start_effective_model_download")).toHaveLength(1);
  });

  it.each([{ message: reason }, { reason: "configuration", message: "Select a valid <source> language." }])(
    "shows the current configuration message on Practice and puts recovery in reach ($message)", async status => {
      await resume(6, status);
      expect($("#try-model").textContent).toBe(status.message);
      expect($("#try-model").children).toHaveLength(0);
      expect($("#try-recover").hidden).toBe(false);
      $("#try-recover").click(); await settle();
      expect(visibleStep()).toBe("setup");
      expect(document.activeElement).toBe($("#t-setup"));
      expect(calls).not.toContain("start_effective_model_download");
    });
});

describe("setup keeps the engine the user has", () => {
  it("a Free user with Canary keeps it and finishes without downloading", async () => {
    backend.stt_engine = "canary";
    overrides.effective_model_status = () => ({ status: "ready" });
    overrides.llm_model_status = () => ({ status: "ready" });
    overrides.auth_get_state = () => ({ authenticated: true, capabilities: { canary: false, localLlm: false } });
    perms = { microphone: true, accessibility: true }; backend.onboarding_step = 4;
    await boot();
    expect($("#setup-dictation-label").textContent).toContain("Canary");
    expect($("#setup-dictation-size").textContent).toBe("Ready");
    expect(next().textContent).toBe("Continue");
    await clickNext(); await clickNext(); await clickNext();
    expect(visibleStep()).toBe("done");
    await clickNext();
    expect(backend.stt_engine).toBe("canary");
    expect(backend.onboarding_done).toBe(true);
    expect(calls.some(name => name.includes("download") && name.startsWith("start"))).toBe(false);
    expect(writes.every(write => write.stt_engine === "canary")).toBe(true);
  });

  it("offers a different recommendation and saves it only when the user picks it", async () => {
    overrides.system_profile = () => ({ chip: "Apple M4 Max", memory_gb: 64, cores: 16, recommended: { engine: "parakeet_fp32", label: "Parakeet Max", size_mb: 2550, reason: "Plenty of memory." } });
    perms = { microphone: true, accessibility: true }; backend.onboarding_step = 4;
    await boot();
    expect($("#setup-dictation-label").textContent).toBe("Parakeet Standard");
    const use = $<HTMLButtonElement>("#setup-use-recommended");
    expect(use.hidden).toBe(false);
    expect(use.textContent).toContain("Parakeet Max");
    use.click(); await settle();
    expect($("#setup-dictation-label").textContent).toBe("Parakeet Max");
    expect(use.hidden).toBe(true);
    await clickNext();
    expect(backend.stt_engine).toBe("parakeet_fp32");
  });

  it("leaves the engine alone when the recommendation is not picked", async () => {
    overrides.system_profile = () => ({ chip: "Apple M4 Max", memory_gb: 64, cores: 16, recommended: { engine: "parakeet_fp32", label: "Parakeet Max", size_mb: 2550, reason: "" } });
    perms = { microphone: true, accessibility: true }; backend.onboarding_step = 4;
    await boot();
    await clickNext();
    expect(backend.stt_engine).toBe("parakeet_int8");
  });
});

describe("shortcut saves", () => {
  it("a save conflict shows the hotkey that is really saved", async () => {
    perms = { microphone: true, accessibility: true }; backend.onboarding_step = 3;
    await boot();
    overrides.set_settings = () => { backend = { ...backend, hotkey: "LeftOption" }; throw "Settings conflict: settings changed in another window. Reload and retry your changes."; };
    $<HTMLButtonElement>('#hk-chips [data-hotkey="Fn"]').click(); await settle();
    expect(backend.hotkey).toBe("LeftOption");
    expect($('#hk-chips [data-hotkey="LeftOption"]').getAttribute("aria-pressed")).toBe("true");
    expect($('#hk-chips [data-hotkey="Fn"]').getAttribute("aria-pressed")).toBe("false");
    expect($("#ob-note").textContent).toContain("Could not save");
  });

  it("keeps a custom chord when a preset is chosen, through to finishing", async () => {
    const chord = { code: "KeyK", ctrl: true, shift: true, alt: false, meta: false };
    Object.assign(backend, { hotkey: "Custom", custom_hotkey: chord, onboarding_step: 3 });
    perms = { microphone: true, accessibility: true };
    await boot();
    $<HTMLButtonElement>('#hk-chips [data-hotkey="Fn"]').click(); await settle();
    expect(backend.hotkey).toBe("Fn");
    expect(backend.custom_hotkey).toEqual(chord);
    backend.onboarding_step = 7;
    vi.resetModules(); document.documentElement.innerHTML = html;
    await boot();
    await clickNext();
    expect(backend.onboarding_done).toBe(true);
    expect(backend.custom_hotkey).toEqual(chord);
  });
});

describe("done", () => {
  const engine = "parakeet_int8_202612";
  const account = { authenticated: true, session_revision: 0, capabilities: { localLlm: true } };

  async function queueCleanup() {
    perms = { microphone: true, accessibility: true };
    backend.stt_engine = engine; backend.onboarding_step = 4;
    overrides.auth_get_state = () => account;
    overrides.effective_model_status = () => ({ status: "error", model: engine });
    overrides.start_effective_model_download = () => {
      overrides.effective_model_status = () => ({ status: "downloading", model: engine });
    };
    await boot();
    $("#setup-cleanup").click();
    await clickNext();
    events["settings-changed"]({ payload: null }); await settle();
    expect($('[data-model="cleanup"]').dataset.state).toBe("waiting");
    await clickNext(); await clickNext();
    expect(visibleStep()).toBe("done");
    expect(calls).not.toContain("start_llm_download");
  }

  it.each(["before", "during", "after"])("waits for one cleanup request even if speech finishes %s dashboard handoff", async timing => {
    await queueCleanup();
    let accept!: () => void;
    overrides.start_llm_download = () => new Promise<void>(resolve => { accept = resolve; });
    const finishSpeech = () => events["model-download-done"]({ payload: { model: engine } });
    if (timing === "before") { finishSpeech(); await settle(); }
    await clickNext();
    if (timing === "during") { finishSpeech(); await settle(); }
    expect(ipc.invoke).toHaveBeenCalledWith("start_llm_download", { expectedSessionRevision: 0, expectedEngine: engine });
    expect(next().disabled).toBe(true);
    expect(calls).not.toContain("open_dashboard");
    expect(ipc.close).not.toHaveBeenCalled();
    await clickNext();
    accept(); await settle();
    expect(calls).toContain("open_dashboard");
    expect(ipc.close).toHaveBeenCalledOnce();
    if (timing === "after") { finishSpeech(); await settle(); }
    expect(calls.filter(c => c === "start_llm_download")).toHaveLength(1);
  });

  it.each(["ready", "downloading", "account", "pro", "verification", "polish", "engine", "effective"])(
    "skips a stale or unnecessary cleanup handoff after a change to %s", async change => {
      await queueCleanup();
      if (change === "ready" || change === "downloading") overrides.llm_model_status = () => ({ status: change });
      if (change === "account") overrides.auth_get_state = () => ({ ...account, session_revision: 1 });
      if (change === "pro") overrides.auth_get_state = () => ({ ...account, capabilities: { localLlm: false } });
      if (change === "verification") overrides.auth_get_state = () => ({ ...account, premium_verification_required: true });
      if (change === "polish") backend.polish_mode = "rule_based";
      if (change === "engine") backend.stt_engine = "native";
      if (change === "effective") overrides.effective_model_status = () => ({ status: "ready", model: "parakeet_int8" });
      await clickNext();
      expect(ipc.close).toHaveBeenCalledOnce();
      events["model-download-done"]({ payload: { model: engine } }); await settle();
      expect(calls).not.toContain("start_llm_download");
    });

  it("cancels a pending cleanup handoff when a newer notification withdraws Pro", async () => {
    await queueCleanup();
    let resolve!: () => void;
    overrides.llm_model_status = () => new Promise(finish => { resolve = () => finish({ status: "error" }); });
    await clickNext();
    expect(ipc.close).not.toHaveBeenCalled();
    events["auth-state-changed"]({ payload: { ...account, capabilities: { localLlm: false } } });
    resolve(); await settle();
    expect(calls).not.toContain("start_llm_download");
    expect(ipc.close).toHaveBeenCalledOnce();
  });

  it("does not turn a saved polish setting into download consent on dashboard handoff", async () => {
    perms = { microphone: true, accessibility: true };
    backend.onboarding_step = 5; backend.polish_mode = "local_llm";
    await boot();
    await clickNext(); await clickNext(); await clickNext();
    expect(calls).not.toContain("start_llm_download");
    expect(ipc.close).toHaveBeenCalledOnce();
  });

  it("keeps a rejected cleanup request recoverable without silently retrying on Open dashboard", async () => {
    await queueCleanup();
    overrides.start_llm_download = () => { throw "Unavailable"; };
    await clickNext();
    expect(ipc.close).not.toHaveBeenCalled();
    expect($("#ob-note").textContent).toMatch(/polish.*Settings.*Speech/);
    expect(next().disabled || $<HTMLButtonElement>("#ob-back").disabled).toBe(false);
    await clickNext();
    expect(calls.filter(c => c === "start_llm_download")).toHaveLength(1);
    expect(ipc.close).toHaveBeenCalledOnce();
  });

  it("never resubmits an accepted download when the dashboard fails to open", async () => {
    await queueCleanup();
    overrides.open_dashboard = () => { throw "Not yet"; };
    await clickNext();
    expect(ipc.close).not.toHaveBeenCalled();
    delete overrides.open_dashboard;
    await clickNext();
    expect(calls.filter(c => c === "start_llm_download")).toHaveLength(1);
    expect(ipc.close).toHaveBeenCalledOnce();
  });

  it("locks navigation during handoff and lets the user retry a failed dashboard open", async () => {
    perms = { microphone: true, accessibility: true }; backend.onboarding_step = 7;
    let fail!: (e: string) => void;
    overrides.open_dashboard = () => new Promise((_resolve, reject) => { fail = reject; });
    await boot();
    await clickNext();
    const back = $<HTMLButtonElement>("#ob-back");
    expect(next().disabled && back.disabled).toBe(true);
    back.click(); await clickNext();
    expect(visibleStep()).toBe("done");
    expect(calls.filter(c => c === "open_dashboard")).toHaveLength(1);
    expect(ipc.close).not.toHaveBeenCalled();
    delete overrides.open_dashboard;
    fail("Window unavailable"); await settle();
    expect(backend.onboarding_done).toBe(true);
    expect(ipc.close).not.toHaveBeenCalled();
    expect($("#ob-note").textContent).toContain("dashboard");
    expect(back.disabled || next().disabled).toBe(false);
    await clickNext();
    expect(ipc.close).toHaveBeenCalledOnce();
  });

  it("finishes onboarding and opens the dashboard", async () => {
    perms = { microphone: true, accessibility: true }; backend.onboarding_step = 7;
    await boot();
    expect(next().textContent).toBe("Open dashboard");
    await clickNext();
    expect(backend.onboarding_done).toBe(true);
    expect(ipc.invoke).toHaveBeenCalledWith("open_dashboard");
    expect(calls.indexOf("open_dashboard")).toBeGreaterThan(calls.lastIndexOf("set_settings"));
    expect(ipc.close).toHaveBeenCalled();
  });
});

// Clicking a window that is not in front focuses it between press and release.
describe("the click that brings the window to the front", () => {
  it.each([0, 1, 2, 3, 4, 5, 6, 7])("counts on step %i, and so does one while the app reports news", async step => {
    perms = { microphone: step > 0, accessibility: step > 0 }; backend.onboarding_step = step;
    await boot();
    expect(await lostClicks(async () => { window.dispatchEvent(new Event("focus")); await settle(); })).toEqual([]);
    expect(await lostClicks(async () => { await vi.advanceTimersByTimeAsync(3200); await settle(); })).toEqual([]);
    expect(await lostClicks(async () => { events["model-status"]?.({ payload: { status: "error" } }); await settle(); }, next())).toEqual([]);
  });

  it("goes on from the setup with what the look back has found", async () => {
    perms = { microphone: true, accessibility: true }; backend.onboarding_step = 4;
    overrides.effective_model_status = () => ({ status: "ready", model: "parakeet_int8" });
    await boot();
    expect(next().textContent).toBe("Continue");
    let answer!: (status: string) => void;
    const slowly = () => { overrides.effective_model_status = () => new Promise(resolve => { answer = status => resolve({ status, model: "parakeet_int8" }); }); };
    // The model has gone meanwhile. Nobody asked for a download with that click.
    slowly(); window.dispatchEvent(new Event("focus")); await settle();
    await clickNext();
    expect(visibleStep()).toBe("setup");
    answer("missing"); await settle();
    expect(visibleStep()).toBe("setup"); expect(next().textContent).toBe("Download model");
    expect(calls).not.toContain("start_effective_model_download");
    slowly(); window.dispatchEvent(new Event("focus")); await settle(); answer("ready"); await settle();
    slowly(); window.dispatchEvent(new Event("focus")); await settle();
    next().click(); next().click(); await settle();
    expect(visibleStep()).toBe("setup");
    answer("ready"); await settle();
    expect(visibleStep()).toBe("download");
  });
});

describe("saving", () => {
  it("writes onto a fresh read, so changes made elsewhere are kept", async () => {
    perms = { microphone: true, accessibility: true }; backend.onboarding_step = 3;
    await boot();
    backend.history_enabled = false; // changed in Settings while onboarding is open
    $<HTMLButtonElement>('#hk-chips [data-hotkey="LeftCmd"]').click(); await settle();
    expect(backend.hotkey).toBe("LeftCmd");
    expect(backend.history_enabled).toBe(false);
    expect(ipc.invoke).toHaveBeenCalledWith("set_settings", expect.objectContaining({ expected: expect.objectContaining({ history_enabled: false }) }));
  });

  it("a failed finish says so and keeps the window open", async () => {
    overrides.set_settings = () => { throw new Error("disk full"); };
    perms = { microphone: true, accessibility: true }; backend.onboarding_step = 7;
    await boot();
    await clickNext();
    expect($("#ob-note").textContent).toContain("disk full");
    expect(ipc.close).not.toHaveBeenCalled();
    expect(visibleStep()).toBe("done");
  });

  it("optional saves fail quietly and never block the next step", async () => {
    overrides.set_settings = () => { throw new Error("unknown field"); };
    perms = { microphone: true, accessibility: true };
    await bootAt("typing");
    await clickNext();
    expect(visibleStep()).toBe("shortcut");
    expect($("#ob-note").textContent).toBe("");
  });
});
