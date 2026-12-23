// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { Settings } from "../src/settings-types";

const ipc = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn(), emit: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: ipc.invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: ipc.listen, emit: ipc.emit }));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => ({}) }));
const html = readFileSync("settings.html", "utf8");
const el = (id: string) => document.getElementById(id) as HTMLInputElement;
const calls = (command: string) => ipc.invoke.mock.calls.filter(([name]) => name === command);
const account = (pro: boolean) => ({
  authenticated: true, user: null, entitlement: { status: pro ? "pro" : "free" },
  capabilities: { canary: pro, localLlm: pro, cloudStt: pro },
});
let backend: Settings;
let events: Record<string, (event: { payload?: unknown }) => void>;
let replies: Record<string, (args: { new: Settings }) => unknown>;
async function settle() { for (let i = 0; i < 60; i++) await Promise.resolve(); }
async function boot() { await import("../src/settings"); await settle(); }
async function change(id: string, value: string | boolean) {
  const input = el(id);
  if (typeof value === "boolean") input.checked = value;
  else input.value = value;
  input.dispatchEvent(new Event("change", { bubbles: true }));
  await settle();
}

beforeEach(() => {
  vi.resetModules(); vi.resetAllMocks(); vi.useFakeTimers();
  document.documentElement.innerHTML = html;
  backend = {
    hotkey: "RightCmd", engine: "auto", dictionary: [["key by", "Keebye"]], voice_snippets: [],
    enhancement_default: true, per_app_enhancement: {}, restore_clipboard: true, onboarding_done: true,
    auto_gain: true, stt_engine: "canary", polish_mode: "rule_based", stt_language: "ro-RO",
    translate_to_english: false, languages: ["en", "ro"], history_enabled: true, history_encrypted: true,
    insert_mode: "paste", terminal_mode: true, task_autonomy_cap: "edit", easy_start_tasks: [],
    agents_can_ask: false, dictation_mode: "hold", live_preview: true, recognition_hints: true,
    factory_target: false, factory_modifier: "Option", factory_destination: "tasks",
  } as Settings;
  events = {};
  replies = {
    get_settings: () => structuredClone(backend),
    set_settings: ({ new: value }) => { backend = structuredClone(value); },
    auth_get_state: () => account(true),
    model_status: () => ({ status: "ready", model: backend.stt_engine }),
    effective_model_status: () => ({ status: "ready", model: backend.stt_engine }),
    permissions_status: () => ({ microphone: true, accessibility: true }),
    insertion_access: () => "granted",
    update_status: () => ({ status: "idle" }), get_autostart: () => false,
    history_list: () => [], tasks_list: () => [], tasks_projects: () => [],
    llm_model_status: () => ({ status: "missing" }),
  };
  ipc.listen.mockImplementation(async (name, callback) => { events[name] = callback; return () => {}; });
  ipc.invoke.mockImplementation(async (command, args) => {
    if (!replies[command]) throw new Error("Unmocked " + command);
    return replies[command](args);
  });
});
afterEach(() => { vi.clearAllTimers(); vi.useRealTimers(); vi.restoreAllMocks(); });

it("shows one source and the actual output, preserving the profile and changing no setting at startup", async () => {
  await boot();
  expect(el("stt-language").value).toBe("ro");
  expect(el("canary-spoken").textContent).toBe("Romanian");
  expect(el("canary-written").textContent).toBe("Romanian");
  expect(el("canary-mode").textContent).toBe("Dictation");
  expect(el("translate-english").disabled).toBe(false);
  expect(calls("set_settings")).toHaveLength(0);
  const old = structuredClone(backend);
  await change("translate-english", true);
  expect(ipc.invoke).toHaveBeenCalledWith("set_settings", {
    expected: old, new: { ...old, stt_language: "ro", translate_to_english: true },
  });
  expect(el("canary-mode").textContent).toBe("Translation");
  expect(el("canary-written").textContent).toBe("English");
  await change("stt-language", "fr");
  expect(el("canary-spoken").textContent).toBe("French");
  expect(backend.translate_to_english).toBe(true);
  expect(backend.languages).toEqual(["en", "ro"]);
  expect(calls("start_model_download")).toHaveLength(0);
});

const december = "canary_202612";

it("switches between Canary builds without downloading or resetting language, translation or hotkey", async () => {
  backend.translate_to_english = true;
  await boot();
  expect(el("stt-engine").value).toBe("canary");
  const option = document.querySelector<HTMLOptionElement>(`option[value="${december}"]`)!;
  expect(option.textContent).toMatch(/Canary.*Dec 2026.*Pro.*1\.05 GB/);
  const old = structuredClone(backend);
  await change("stt-engine", december);
  expect(backend).toEqual({ ...old, stt_engine: december, stt_language: "ro" });
  expect(el("canary-written").textContent).toBe("English");
  expect(el("engine-build-hint").textContent).toMatch(/separate.*request.*switch.*back/i);
  expect(el("languages-hint").textContent).toContain("Canary");
  await change("stt-language", "fr");
  expect(backend.translate_to_english).toBe(true);
  await change("translate-english", false);
  expect(backend.stt_engine).toBe(december);
  expect(el("canary-written").textContent).toBe("French");
  await change("translate-english", true);
  expect(backend.stt_engine).toBe(december);
  await change("stt-engine", "canary");
  expect(backend).toEqual({ ...old, stt_language: "fr" });
  expect(el("engine-build-hint").textContent).toBe("");
  expect(calls("start_model_download")).toHaveLength(0);
});

it.each(["parakeet_int8", "canary"])("chooses a source for the exact December build when leaving unsupported %s preferences", async previous => {
  Object.assign(backend, { stt_engine: previous, stt_language: "ja", languages: ["ro"] });
  replies.model_status = () => ({ status: "missing", model: backend.stt_engine });
  await boot();
  await change("stt-engine", december);
  expect(el("stt-engine").value).toBe(previous);
  expect(el("source-hint").textContent).toBe("Choose a spoken language for Canary · Dec 2026.");
  expect(el("engine-build-hint").textContent).not.toContain("Romanian");
  expect(el("languages-hint").textContent).toContain("Canary");
  expect(el("engine-download").hidden).toBe(true);
  expect(el("canary-cancel").hidden).toBe(false);
  el("canary-cancel").click(); await settle();
  expect(el("stt-engine").value).toBe(previous);
  expect(el("engine-download").hidden).toBe(false);
  expect(calls("set_settings")).toHaveLength(0);
  await change("stt-engine", december);
  events["settings-changed"]({}); await settle();
  await change("stt-language", "uk");
  expect(backend).toMatchObject({ stt_engine: december, stt_language: "uk", translate_to_english: false });
  expect(calls("set_settings")).toHaveLength(1);
  expect(calls("start_model_download")).toHaveLength(0);
});

it.each([false, true])("signed-out Canary never promises Free fallback, translation %s", async translating => {
  Object.assign(backend, { stt_engine: december, translate_to_english: translating });
  replies.auth_get_state = () => ({ authenticated: false, user: null, entitlement: null });
  replies.dictation_availability = () => ({ available: false, reason: "signed_out" });
  await boot();
  el("tab-settings").click(); await settle();
  expect(el("engine-hint").textContent).toMatch(/sign in/i);
  expect(el("premium-hint").textContent).toMatch(/sign in/i);
  expect(el("engine-download").hidden).toBe(true);
  expect(el("speech-upgrade").hidden).toBe(true);
  expect(el("canary-mode").textContent).toBe("Paused");
  events["auth-state-changed"]({ payload: account(false) }); await settle();
  expect(el("engine-hint").textContent).toMatch(translating ? /translation is paused/i : /Parakeet Standard/);
  expect(calls("set_settings")).toHaveLength(0);
});

it.each(["downgrade", "another login", "same account", "unrelated focus"])(
  "an unfinished Canary source selection respects focus and ownership on %s", async action => {
    Object.assign(backend, { stt_engine: "parakeet_int8", stt_language: "ja" });
    replies.auth_get_state = () => ({ ...account(true), session_revision: 20 });
    await boot();
    el("tab-settings").click(); await settle();
    await change("stt-engine", december);
    expect(document.activeElement).toBe(el("stt-language"));
    if (action === "unrelated focus") el("tab-settings").focus();
    const switched = action === "another login" || action === "unrelated focus";
    events["auth-state-changed"]({ payload: {
      ...account(action !== "downgrade"), session_revision: switched ? 21 : 20,
    } }); await settle();
    if (action === "same account") {
      expect(document.activeElement).toBe(el("stt-language"));
      expect(el("canary-options").hidden).toBe(false);
      return;
    }
    expect(el("canary-options").hidden).toBe(true);
    expect(el("stt-engine").value).toBe("parakeet_int8");
    expect(document.activeElement).toBe(el(action === "unrelated focus" ? "tab-settings" : "stt-engine"));
    await change("stt-language", "fr");
    expect(calls("set_settings")).toHaveLength(0);
  },
);

it.each([
  ["parakeet_int8", "Parakeet Standard"], ["parakeet_fp32", "Parakeet Max"],
  ["parakeet_int8_202612", "Parakeet · Dec 2026"], ["canary", "Canary"], [december, "Canary · Dec 2026"],
])("checks installed speech files for %s only on request, preserving focus and preferences", async (model, label) => {
  backend.stt_engine = model;
  let finish!: (value: string) => void;
  replies.verify_speech_model = () => new Promise(resolve => { finish = resolve; });
  await boot(); el("tab-settings").click(); await settle();
  const check = el("engine-verify");
  expect(check.hidden).toBe(false);
  expect(check.getAttribute("aria-label")).toContain("Check files for " + label);
  expect(check.getAttribute("aria-describedby")).toBe("engine-hint");
  expect(el("engine-hint").getAttribute("role")).toBe("status");
  expect(calls("verify_speech_model")).toHaveLength(0);
  let oldStatus!: (status: unknown) => void;
  replies.model_status = () => new Promise(resolve => { oldStatus = resolve; });
  events["model-status"]({ payload: { model } });
  check.focus(); check.click();
  oldStatus({ model, status: "error", reason: "missing" }); await settle();
  expect(el("engine-hint").textContent).toContain("Checking");
  replies.model_status = () => ({ status: "ready", model });
  events["model-status"]({ payload: { model, status: "ready" } }); await settle();
  check.click();
  expect(calls("verify_speech_model")).toEqual([["verify_speech_model", { model }]]);
  expect(check.getAttribute("aria-busy")).toBe("true");
  expect(check.getAttribute("aria-disabled")).toBe("true");
  expect(el("engine-hint").textContent).toContain("Checking");
  expect(document.activeElement).toBe(check);
  finish("verified"); await settle();
  expect(check.getAttribute("aria-disabled")).not.toBe("true");
  expect(el("engine-hint").textContent).toContain("File check passed");
  expect(el("engine-hint").textContent).toContain(label);
  expect(document.activeElement).toBe(check);
  expect(el("engine-download").hidden).toBe(true);
  expect(calls("start_model_download")).toHaveLength(0);
  expect(calls("set_settings")).toHaveLength(0);
});

it("requires a fresh activation to change a file check into a download", async () => {
  backend.stt_engine = december;
  replies.verify_speech_model = () => "damaged";
  await boot(); el("tab-settings").click(); await settle();
  const check = el("engine-verify"), repair = el("engine-download");
  function key(button: HTMLElement, key: string, repeat: boolean) {
    return button.dispatchEvent(new KeyboardEvent("keydown", { bubbles: true, cancelable: true, key, repeat }));
  }
  expect(key(check, "Enter", true)).toBe(false);
  expect(key(check, " ", true)).toBe(false);
  check.dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 2 }));
  await settle();
  expect(calls("verify_speech_model")).toHaveLength(0);
  expect(key(check, "Enter", false)).toBe(true);
  check.focus(); check.click(); await settle();
  expect(document.activeElement).toBe(repair);
  expect(key(repair, "Enter", true)).toBe(false);
  expect(key(repair, " ", true)).toBe(false);
  repair.dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 2 }));
  await settle();
  expect(calls("start_model_download")).toHaveLength(0);
  expect(key(repair, "Enter", false)).toBe(true);
  repair.click(); await settle();
  expect(calls("start_model_download")).toHaveLength(1);
});

it.each(["before reply", "after reply", "already damaged", "focus elsewhere"])(
  "offers explicit repair for damaged speech files with native status %s", async order => {
    backend.stt_engine = december;
    let finish!: (value: string) => void;
    replies.verify_speech_model = () => new Promise(resolve => { finish = resolve; });
    const damage = { model: december, status: "error", reason: "damaged", message: "/private/path" };
    if (order === "already damaged") replies.model_status = () => damage;
    await boot(); el("tab-settings").click(); await settle();
    const check = el("engine-verify"), repair = el("engine-download");
    if (order !== "already damaged") {
      check.focus(); check.click();
      if (order === "focus elsewhere") el("polish-mode").focus();
      if (order === "before reply") {
        replies.model_status = () => damage;
        events["model-status"]({ payload: damage }); await settle();
        repair.click();
        expect(calls("start_model_download")).toHaveLength(0);
      }
      finish("damaged"); await settle();
      expect(repair.textContent).toBe("Repair Canary · Dec 2026");
      expect(document.activeElement).toBe(order === "focus elsewhere" ? el("polish-mode") : repair);
      replies.model_status = () => damage;
      events["model-status"]({ payload: damage }); await settle();
    }
    expect(repair.hidden).toBe(false);
    expect(repair.disabled).toBe(false);
    expect(repair.textContent).toBe("Repair Canary · Dec 2026");
    expect(check.hidden).toBe(true);
    expect(el("engine-hint").textContent).toMatch(/damaged.*~1\.05 GB/i);
    expect(el("engine-hint").textContent).not.toContain("/private/path");
    expect(calls("start_model_download")).toHaveLength(0);
    replies.start_model_download = () => {
      replies.model_status = () => ({ status: "downloading", model: december, pct: 32 });
    };
    repair.focus(); repair.click(); repair.click(); await settle();
    expect(calls("start_model_download")).toEqual([["start_model_download", { model: december }]]);
    expect(document.activeElement).toBe(el("stt-engine"));
    expect(el("engine-hint").textContent).toContain("32%");
    expect(check.hidden).toBe(true);
    replies.model_status = () => damage;
    events["model-download-error"]({ payload: { model: december, message: "Not enough disk space." } }); await settle();
    expect(el("engine-hint").textContent).toMatch(/^Not enough disk space\. Repair may download ~1\.05 GB/);
    expect(repair.textContent).toBe("Repair Canary · Dec 2026");
    replies.model_status = () => ({ status: "ready", model: december });
    events["model-download-done"]({ payload: { model: december } }); await settle();
    expect(check.hidden).toBe(false);
    expect(el("engine-hint").textContent).not.toContain("passed");
    expect(calls("verify_speech_model")).toHaveLength(order === "already damaged" ? 0 : 1);
  },
);

it("checks and repairs only the Free fallback speech files without switching the saved model", async () => {
  backend.stt_engine = december;
  replies.auth_get_state = () => account(false);
  const model = "parakeet_int8";
  replies.effective_model_status = () => ({ model, status: "ready" });
  replies.verify_speech_model = () => "verified";
  await boot();
  const check = el("engine-verify");
  expect(check.getAttribute("aria-label")).toBe("Check files for Parakeet Standard");
  check.click(); await settle();
  expect(calls("verify_speech_model")).toEqual([["verify_speech_model", { model }]]);
  expect(el("engine-hint").textContent).toMatch(/File check passed.*Parakeet Standard/);
  replies.verify_speech_model = () => {
    replies.effective_model_status = () => ({ model, status: "error", reason: "damaged" });
    return "damaged";
  };
  check.click(); await settle();
  const repair = el("engine-download");
  expect(repair.textContent).toBe("Repair Parakeet Standard");
  expect(repair.dataset.hover).toBe("Downloads the damaged files again. Your settings stay as they are.");
  expect(el("engine-hint").textContent).toMatch(/damaged.*~671 MB.*Canary/i);
  expect(calls("start_effective_model_download")).toHaveLength(0);
  replies.start_effective_model_download = () => { throw new Error("/private/path"); };
  repair.click(); await settle();
  expect(el("engine-hint").textContent).toMatch(/repair.*try again/i);
  expect(el("engine-hint").textContent).not.toContain("/private/path");
  expect(repair.disabled).toBe(false);
  expect(calls("start_effective_model_download")).toEqual([["start_effective_model_download", { model }]]);
  expect(calls("start_model_download")).toHaveLength(0);
  expect(calls("set_settings")).toHaveLength(0);
  expect(backend.stt_engine).toBe(december);
});

it("recovers a failed speech file check on demand and offers Download if the files disappeared", async () => {
  replies.verify_speech_model = () => { throw new Error("/private/path"); };
  await boot();
  const check = el("engine-verify");
  check.focus(); check.click(); await settle();
  expect(el("engine-hint").textContent).toMatch(/try again/i);
  expect(el("engine-hint").textContent).not.toContain("/private/path");
  expect(document.activeElement).toBe(check);
  expect(el("engine-download").hidden).toBe(true);
  replies.verify_speech_model = () => "verified";
  check.click(); await settle();
  expect(el("engine-hint").textContent).toContain("File check passed");
  replies.verify_speech_model = () => {
    replies.model_status = () => ({ status: "error", reason: "missing", model: "canary" });
    throw new Error("gone");
  };
  check.click(); await settle();
  expect(check.hidden).toBe(true);
  expect(el("engine-download").textContent).toContain("Download model");
  expect(el("engine-download").dataset.hover).toBe("Downloads the model once. Your speech then stays on this device.");
  expect(calls("start_model_download")).toHaveLength(0);
});

it("recovers an unavailable speech file status through Reload without offering a speculative download", async () => {
  replies.verify_speech_model = () => {
    replies.model_status = () => { throw new Error("/private/path"); };
    throw new Error("/private/path");
  };
  await boot();
  el("engine-verify").click(); await settle();
  expect(el("engine-verify").hidden).toBe(true);
  expect(el("engine-download").hidden).toBe(true);
  expect(el("engine-hint").textContent).toMatch(/Reload settings/);
  expect(el("engine-hint").textContent).not.toContain("/private/path");
  expect(el("settings-retry").hidden).toBe(false);
  replies.model_status = () => ({ status: "ready", model: "canary" });
  el("settings-retry").click(); await settle();
  expect(el("engine-verify").hidden).toBe(false);
  expect(calls("verify_speech_model")).toHaveLength(1);
  expect(calls("start_model_download")).toHaveLength(0);
});

it.each(["switch model", "switch account"])("never overlaps a speech file repair or replays its failure on %s", async action => {
  replies.auth_get_state = () => ({ ...account(true), session_revision: 10 });
  replies.model_status = () => backend.stt_engine === "canary"
    ? { status: "error", reason: "damaged", model: "canary" }
    : { status: "ready", model: backend.stt_engine };
  let fail!: (e: Error) => void;
  replies.start_model_download = () => new Promise((_, reject) => { fail = reject; });
  await boot();
  el("engine-download").click();
  if (action === "switch account") {
    events["auth-state-changed"]({ payload: { ...account(true), session_revision: 11 } });
    await settle();
  } else await change("stt-engine", december);
  el("engine-verify").click(); el("engine-download").click(); await settle();
  expect(calls("verify_speech_model")).toHaveLength(0);
  expect(calls("start_model_download")).toHaveLength(1);
  fail(new Error("stale failure")); await settle();
  expect(el("engine-hint").textContent).not.toMatch(/failed|failure/);
  if (action === "switch account") expect(el("engine-download").disabled).toBe(false);
  else expect(el("engine-verify").hidden).toBe(false);
});

it.each(["engine", "owner", "downgrade", "transfer", "removed access"])(
  "discards a late speech file check on %s change", async changeKind => {
    replies.auth_get_state = () => ({ ...account(true), session_revision: 20 });
    replies.effective_model_status = () => ({ model: "parakeet_int8", status: "ready" });
    let finish!: (value: string) => void;
    replies.verify_speech_model = () => new Promise(resolve => { finish = resolve; });
    await boot(); el("tab-settings").click(); await settle();
    const check = el("engine-verify");
    check.focus(); check.click();
    if (changeKind === "engine") {
      await change("stt-engine", december);
      await change("stt-engine", "canary");
    } else if (changeKind === "transfer") {
      replies.model_status = () => ({ model: "canary", status: "downloading", pct: 32 });
      events["model-status"]({ payload: { model: "canary" } });
    } else {
      events["auth-state-changed"]({ payload: {
        ...account(changeKind === "owner"), authenticated: changeKind !== "removed access",
        session_revision: changeKind === "owner" ? 21 : 20,
      } });
    }
    await settle();
    expect(document.activeElement).not.toBe(check);
    check.click(); await settle();
    expect(calls("verify_speech_model")).toHaveLength(1);
    finish("damaged"); await settle();
    expect(el("engine-hint").textContent).not.toMatch(/damaged|passed|checking/i);
    if (changeKind === "transfer") expect(el("engine-hint").textContent).toContain("32%");
    else expect(el("engine-download").hidden).toBe(true);
    if (changeKind === "downgrade") expect(check.getAttribute("aria-label")).toContain("Parakeet Standard");
    if (changeKind !== "removed access" && changeKind !== "transfer") {
      expect(check.hidden).toBe(false);
      expect(check.getAttribute("aria-disabled")).not.toBe("true");
    }
    expect(calls("start_model_download")).toHaveLength(0);
  },
);

it.each(["native", "cloud", "signed out", "paused", "wrong model", "missing tag", "unsupported", "invalid translation"])(
  "never offers a speech file check or repair for %s", async state => {
    if (["native", "cloud", "signed out"].includes(state)) {
      backend.stt_engine = state === "signed out" ? "parakeet_int8" : state;
    }
    if (state === "paused" || state === "invalid translation") backend.translate_to_english = true;
    if (state === "invalid translation") backend.stt_language = "en";
    if (state === "unsupported") backend.stt_language = "ja";
    replies.auth_get_state = () => ({ ...account(state !== "paused"), authenticated: state !== "signed out" });
    const model = state === "wrong model" ? "parakeet_int8" : state === "missing tag" ? undefined : backend.stt_engine;
    replies.model_status = () => ({ status: "ready", model });
    await boot();
    expect(el("engine-verify").hidden).toBe(true);
    el("engine-verify").click(); await settle();
    replies.model_status = () => ({ status: "error", reason: "damaged", model });
    events["model-status"]({ payload: { model } }); await settle();
    expect(el("engine-download").hidden).toBe(true);
    expect(calls("verify_speech_model")).toHaveLength(0);
    expect(calls("start_model_download")).toHaveLength(0);
  },
);

it.each(["canary", december])("recovers a missing Free fallback without changing the saved %s model", async engine => {
  backend.stt_engine = engine;
  replies.auth_get_state = () => account(false);
  let status: Record<string, unknown> = { status: "error", reason: "missing", model: "parakeet_int8" };
  replies.effective_model_status = () => status;
  replies.dictation_availability = () => ({ available: true, reason: "ready" });
  await boot();
  el("home-status-action").click(); await settle();
  const btn = el("engine-download");
  expect(btn.hidden).toBe(false);
  expect(btn.textContent).toBe("Download Parakeet Standard");
  expect(el("engine-hint").textContent).toMatch(/671 MB/);
  expect(el("stt-engine").value).toBe(engine);
  expect(calls("start_effective_model_download")).toHaveLength(0);
  replies.start_effective_model_download = () => {
    status = { status: "downloading", model: "parakeet_int8", pct: 43 };
  };
  btn.click(); btn.click(); await settle();
  expect(calls("start_effective_model_download")).toEqual([["start_effective_model_download", { model: "parakeet_int8" }]]);
  expect(btn.disabled).toBe(true);
  expect(el("engine-hint").textContent).toContain("43%");
  events["model-progress"]({ payload: { model: "parakeet_int8", pct: 55 } });
  expect(el("engine-hint").textContent).toContain("55%");
  status = { status: "error", reason: "missing", model: "parakeet_int8" };
  events["model-download-error"]({ payload: { model: "parakeet_int8", message: "Disk full" } }); await settle();
  expect(el("engine-hint").textContent).toContain("Disk full");
  expect(btn.textContent).toBe("Try again (~671 MB)");
  btn.click(); await settle();
  status = { status: "ready", model: "parakeet_int8" };
  events["model-download-done"]({ payload: { model: "parakeet_int8" } }); await settle();
  expect(btn.hidden).toBe(true);
  expect(el("engine-hint").textContent).toContain("Parakeet Standard");
  expect(calls("start_model_download")).toHaveLength(0);
  expect(calls("set_settings")).toHaveLength(0);
  expect(backend.stt_engine).toBe(engine);
});

it.each(["signed out", "translation", "different engine", "no status", "configuration"])(
  "withholds Free fallback download for %s", async state => {
    backend.stt_engine = december;
    backend.translate_to_english = state === "translation";
    replies.auth_get_state = () => ({ ...account(false), authenticated: state !== "signed out" });
    replies.effective_model_status = () => state === "no status" ? null : {
      status: "error", reason: state === "configuration" ? "configuration" : "missing",
      model: state === "different engine" ? "parakeet_fp32" : "parakeet_int8",
    };
    await boot();
    el("tab-settings").click(); await settle();
    expect(el("engine-download").hidden).toBe(true);
    el("engine-download").click(); await settle();
    expect(calls("start_effective_model_download")).toHaveLength(0);
    expect(calls("start_model_download")).toHaveLength(0);
  },
);

it.each(["local start", "external start", "external finish", "focus elsewhere"])(
  "keeps keyboard focus usable when the recovery action disappears on %s", async action => {
    backend.stt_engine = december;
    replies.auth_get_state = () => account(false);
    replies.effective_model_status = () => ({ status: "error", reason: "missing", model: "parakeet_int8" });
    await boot();
    el("tab-settings").click(); await settle();
    const button = el("engine-download");
    button.focus();
    expect(document.activeElement).toBe(button);
    if (action === "focus elsewhere") el("polish-mode").focus();
    replies.effective_model_status = () => ({
      status: action === "external start" ? "downloading" : "ready", model: "parakeet_int8",
    });
    if (action === "local start") {
      replies.start_effective_model_download = () => {};
      button.click();
      expect(button.disabled).toBe(true);
      expect(document.activeElement).toBe(el("stt-engine"));
    } else {
      events["model-status"]({ payload: { model: "parakeet_int8" } });
    }
    await settle();
    expect(button.hidden || button.disabled).toBe(true);
    expect(document.activeElement).toBe(el(action === "focus elsewhere" ? "polish-mode" : "stt-engine"));
  },
);

it("does not retarget a Free download button to Canary when Pro returns", async () => {
  backend.stt_engine = december;
  replies.auth_get_state = () => account(false);
  replies.effective_model_status = () => ({ status: "error", reason: "missing", model: "parakeet_int8" });
  await boot();
  const button = el("engine-download");
  expect(button.hidden).toBe(false);
  events["auth-state-changed"]({ payload: account(true) });
  button.click(); await settle();
  expect(calls("start_model_download")).toHaveLength(0);
  expect(calls("start_effective_model_download")).toHaveLength(0);
  expect(button.hidden).toBe(true);
});

it("discards pending December choices on a tray change or loss of Pro", async () => {
  Object.assign(backend, { stt_engine: "parakeet_int8", stt_language: "auto" });
  await boot();
  await change("stt-engine", december);
  expect(el("canary-options").hidden).toBe(false);
  backend.stt_engine = "parakeet_fp32";
  events["settings-changed"]({}); await settle();
  expect(el("canary-options").hidden).toBe(true);
  await change("stt-language", "fr");
  await change("stt-engine", december);
  events["auth-state-changed"]({ payload: account(false) });
  events["auth-state-changed"]({ payload: account(true) }); await settle();
  expect(el("canary-options").hidden).toBe(true);
  await change("stt-language", "fr");
  expect(calls("set_settings")).toHaveLength(0);
  expect(calls("start_model_download")).toHaveLength(0);
});

it("rejects a stale December source save after another window selects the original build", async () => {
  Object.assign(backend, { stt_engine: "parakeet_int8", stt_language: "auto" });
  await boot();
  await change("stt-engine", december);
  backend.stt_engine = "canary";
  await change("stt-language", "de");
  expect(el("status").textContent).toContain("changed");
  expect(el("stt-engine").value).toBe("canary");
  expect(el("canary-cancel").hidden).toBe(true);
  expect(calls("set_settings")).toHaveLength(0);
});

it("keeps December status and transfer independent of a late original build result and repeated clicks", async () => {
  await boot();
  let resolve!: (value: unknown) => void;
  replies.model_status = () => new Promise(finish => { resolve = finish; });
  events["model-status"]({});
  let downloading = false;
  replies.model_status = () => ({ model: december, status: downloading ? "downloading" : "missing", pct: 15 });
  await change("stt-engine", december);
  resolve({ model: "canary", status: "ready" }); await settle();
  const button = el("engine-download");
  expect(button.hidden).toBe(false);
  expect(button.textContent).toMatch(/Download.*1\.05 GB/);
  let accept!: () => void;
  replies.start_model_download = () => new Promise<void>(finish => { accept = finish; });
  button.click(); await settle();
  events["model-status"]({}); await settle();
  button.click(); await settle();
  expect(calls("start_model_download")).toEqual([["start_model_download", { model: december }]]);
  downloading = true;
  accept(); await settle();
  expect(button.disabled).toBe(true);
  expect(el("engine-hint").textContent).toContain("15%");
  el("tab-settings").click(); await settle();
  events["model-progress"]({ payload: { model: december, pct: 45 } });
  events["model-progress"]({ payload: { model: "canary", pct: 90 } });
  events["model-download-error"]({ payload: { model: "canary", message: "Other download failed" } });
  expect(el("engine-hint").textContent).toContain("45%");
  replies.model_status = () => ({ model: december, status: "ready" });
  events["model-download-done"]({ payload: { model: december } }); await settle();
  expect(button.hidden).toBe(true);
  expect(el("engine-hint").textContent).toBe("Model ready.");
});

it("choosing English clears translation in the same write and another source stays off until explicitly enabled", async () => {
  backend.translate_to_english = true;
  await boot();
  await change("stt-language", "en");
  expect(backend.stt_language).toBe("en");
  expect(backend.translate_to_english).toBe(false);
  expect(el("translate-english").checked).toBe(false);
  expect(el("translate-english").disabled).toBe(true);
  expect(el("translate-hint").textContent).toMatch(/non-English/);
  await change("translate-english", true); // synthetic event on disabled input
  expect(calls("set_settings")).toHaveLength(1);
  expect(el("translate-english").checked).toBe(false);
  await change("stt-language", "ro");
  expect(el("translate-english").disabled).toBe(false);
  expect(el("translate-english").checked).toBe(false);
});

it.each(["EN-GB", "auto", "ja-JP", "ro-"])("gates an imported impossible translation from %s", async code => {
  backend.stt_language = code;
  backend.translate_to_english = true;
  await boot();
  expect(el("stt-language").value).toBe(code === "EN-GB" ? "en" : "");
  expect(el("translate-english").checked).toBe(false);
  expect(el("translate-english").disabled).toBe(true);
  await change("translate-english", true);
  expect(calls("set_settings")).toHaveLength(0);
  await change("stt-language", "de");
  expect(backend.stt_language).toBe("de");
  expect(backend.translate_to_english).toBe(false);
});

it("asks for a valid source before switching to Canary from a legacy unsupported locale", async () => {
  backend.stt_language = "ja";
  backend.stt_engine = "parakeet_int8";
  await boot();
  await change("stt-engine", "canary");
  expect(calls("set_settings")).toHaveLength(0);
  expect(el("canary-options").hidden).toBe(false);
  expect(el("stt-language").value).toBe("");
  expect(el("translate-english").disabled).toBe(true);
  el("canary-cancel").click();
  expect(el("canary-options").hidden).toBe(true);
  await change("stt-engine", "canary");
  await change("stt-language", "uk");
  expect(backend.stt_engine).toBe("canary");
  expect(backend.stt_language).toBe("uk");
  expect(calls("set_settings")).toHaveLength(1);
});

it.each(["native", "parakeet_int8", "cloud"])("remembers the last source but clears translation on switching to %s", async engine => {
  backend.translate_to_english = true;
  await boot();
  await change("stt-engine", engine);
  expect(el("canary-options").hidden).toBe(true);
  expect(el("translate-english").disabled).toBe(true);
  expect(el("stt-language").disabled).toBe(true);
  expect(backend.translate_to_english).toBe(false);
  await change("stt-language", "fi");
  await change("translate-english", true);
  expect(calls("set_settings")).toHaveLength(1);
  await change("stt-engine", "canary");
  expect(el("stt-language").value).toBe("ro");
  expect(el("translate-english").checked).toBe(false);
  expect(calls("start_model_download")).toHaveLength(0);
});

it("rolls back both settings and the output preview after native rejection", async () => {
  backend.translate_to_english = true;
  await boot();
  replies.set_settings = () => { throw "Wait for dictation to finish"; };
  await change("stt-language", "en");
  expect(el("stt-language").value).toBe("ro");
  expect(el("canary-written").textContent).toBe("English");
  expect(el("canary-spoken").textContent).toBe("Romanian");
  expect(el("translate-english").checked).toBe(true);
  expect(el("translate-english").disabled).toBe(false);
  expect(el("status").textContent).toContain("Wait for dictation");
});

it("downloads behind Home catch up on opening Settings and after a missed completion while minimized", async () => {
  const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(false);
  backend.polish_mode = "local_llm";
  replies.model_status = () => ({ status: "downloading", model: "canary", pct: 10 });
  replies.llm_model_status = () => ({ status: "downloading", model: "local_llm" });
  await boot();
  const advance = async () => {
    ipc.invoke.mockClear();
    for (let pct = 11; pct < 51; pct++) {
      events["model-progress"]({ payload: { model: "canary", pct } });
      events["model-progress"]({ payload: { model: "local_llm", pct } });
      await vi.advanceTimersByTimeAsync(250);
    }
    expect(calls("model_status")).toHaveLength(0);
    expect(calls("llm_model_status")).toHaveLength(0);
  };
  await advance();
  replies.model_status = () => ({ status: "downloading", model: "canary", pct: 55 });
  el("tab-settings").click(); await settle();
  expect(el("engine-hint").textContent).toContain("55%");
  hidden.mockReturnValue(true);
  document.dispatchEvent(new Event("visibilitychange"));
  await advance();
  replies.model_status = () => ({ status: "ready", model: "canary" });
  replies.llm_model_status = () => ({ status: "ready", model: "local_llm" });
  replies.llm_polish_status = () => "ready";
  hidden.mockReturnValue(false);
  document.dispatchEvent(new Event("visibilitychange")); await settle();
  expect(el("engine-hint").textContent).toBe("Model ready.");
  expect(el("polish-status").textContent).toBe("AI cleanup ready.");
  expect(calls("start_model_download")).toHaveLength(0);
  expect(calls("start_llm_download")).toHaveLength(0);
});

it("uses the matching progress only during a confirmed download and keeps verification native", async () => {
  backend.polish_mode = "local_llm";
  replies.model_status = () => ({ status: "downloading", model: "canary", pct: 10 });
  replies.llm_model_status = () => ({ status: "downloading", model: "local_llm" });
  await boot(); el("tab-settings").click(); await settle();
  ipc.invoke.mockClear();
  const progress = (model: string, pct: number) => events["model-progress"]({ payload: { model, pct } });
  progress("canary", 55);
  progress("parakeet_int8", 78);
  progress("local_llm", 17);
  await settle();
  expect(calls("model_status")).toHaveLength(0);
  expect(calls("llm_model_status")).toHaveLength(0);
  expect(el("engine-hint").textContent).toContain("55%");
  expect(el("polish-status").textContent).toContain("17%");
  progress("canary", 100); await settle();
  expect(calls("model_status")).toHaveLength(1);
  expect(el("engine-download").disabled).toBe(true);
  events["auth-state-changed"]({ payload: account(false) });
  progress("canary", 19);
  progress("local_llm", 18); await settle();
  expect(el("engine-hint").textContent).toContain("Canary is paused");
  expect(el("polish-status").textContent).toBe("Standard cleanup · Free");
});

it("a failed download subscription is visible and returning to Settings checks the disk without a polling timer", async () => {
  const attach = ipc.listen.getMockImplementation()!;
  ipc.listen.mockImplementation((name, listener) => name === "model-download-done"
    ? Promise.reject(new Error("not available")) : attach(name, listener));
  await boot();
  expect(el("status").textContent).toContain("Live model updates unavailable");
  ipc.invoke.mockClear();
  replies.model_status = () => ({ status: "downloading", model: "canary", pct: 80 });
  el("tab-settings").click(); await settle();
  expect(el("engine-hint").textContent).toContain("80%");
  await vi.advanceTimersByTimeAsync(30_000);
  expect(calls("model_status")).toHaveLength(1);
  replies.model_status = () => ({ status: "ready", model: "canary" });
  el("tab-home").click(); el("tab-settings").click(); await settle();
  expect(el("engine-hint").textContent).toBe("Model ready.");
});

it.each(["canary", "canary_202612"])("a late downgrade pauses %s translation and download controls without dropping the saved preference", async engine => {
  backend.stt_engine = engine;
  backend.translate_to_english = true;
  await boot();
  let resolve!: (value: { model: string; status: string }) => void;
  replies.model_status = () => new Promise(finish => { resolve = finish; });
  events["model-status"]({});
  events["auth-state-changed"]({ payload: account(false) });
  resolve({ model: engine, status: "missing" }); await settle();
  for (const build of ["canary", "canary_202612"]) {
    expect(document.querySelector<HTMLOptionElement>(`#stt-engine option[value="${build}"]`)?.disabled).toBe(true);
    await change("stt-engine", build);
  }
  expect(el("stt-engine").value).toBe(engine);
  expect(el("engine-download").hidden).toBe(true);
  expect(el("stt-language").disabled).toBe(true);
  expect(el("translate-english").disabled).toBe(false);
  expect(el("translate-english").checked).toBe(true);
  expect(el("canary-mode").textContent).toContain("Paused");
  expect(el("engine-hint").textContent).toContain("Translation is paused");
  expect(el("languages-hint").textContent).toContain("Canary");
  expect(el("engine-hint").textContent).toContain("choose Parakeet");
  expect(el("engine-hint").textContent).not.toContain("Dictation uses");
  await change("stt-language", "en");
  expect(calls("set_settings")).toHaveLength(0);
  expect(backend.translate_to_english).toBe(true);
  events["auth-state-changed"]({ payload: account(true) }); await settle();
  expect(el("translate-english").checked).toBe(true);
  expect(el("translate-english").disabled).toBe(false);
});

it.each(["canary", december])("a saved translation can be turned off without Pro, but not on again, in %s", async engine => {
  Object.assign(backend, { stt_engine: engine, translate_to_english: true });
  replies.auth_get_state = () => account(false);
  replies.effective_model_status = () => ({ status: "ready", model: "parakeet_int8" });
  await boot();
  const translate = el("translate-english");
  expect(translate.checked).toBe(true);
  expect(translate.disabled).toBe(false);
  expect(el("translate-hint").textContent).toContain("Turn this off");
  expect(el("engine-hint").textContent).toContain("Turn off Translate into English");
  const old = structuredClone(backend);
  el("tab-settings").click(); await settle();
  translate.focus();
  translate.click(); await settle();
  // Another spoken language would need Pro, so nothing else may change.
  expect(calls("set_settings").map(([, args]) => args)).toEqual([
    { expected: old, new: { ...old, translate_to_english: false } },
  ]);
  expect(translate.checked).toBe(false);
  expect(translate.disabled).toBe(true);
  expect(document.activeElement).toBe(el("stt-engine"));
  expect(el("engine-hint").textContent).toContain("Dictation uses Parakeet Standard");
  await change("translate-english", true);
  expect(calls("set_settings")).toHaveLength(1);
  expect(translate.checked).toBe(false);
});

it("keeps the keyboard on a saved translation when Pro ends while Settings is open", async () => {
  backend.translate_to_english = true;
  await boot();
  el("tab-settings").click(); await settle();
  el("translate-english").focus();
  events["auth-state-changed"]({ payload: account(false) }); await settle();
  expect(document.activeElement).toBe(el("translate-english"));
  expect(el("translate-english").checked).toBe(true);
  await change("translate-english", false);
  expect(backend.translate_to_english).toBe(false);
});

it("describes the Standard fallback only when no translation was requested", async () => {
  replies.auth_get_state = () => account(false);
  await boot();
  expect(el("engine-hint").textContent).toContain("Dictation uses Parakeet Standard");
  expect(el("engine-hint").textContent).not.toContain("Translation is paused");
  expect(calls("set_settings")).toHaveLength(0);
});

it("rejects a translation request if a newer tray change picked another source first", async () => {
  await boot();
  backend.stt_language = "de";
  await change("translate-english", true);
  expect(calls("set_settings")).toHaveLength(0);
  expect(el("stt-language").value).toBe("de");
  expect(el("translate-english").checked).toBe(false);
  expect(el("status").textContent).toContain("changed");
});

it("blocks a queued edit when capability expires while the native read is pending", async () => {
  await boot();
  let resolve!: (value: Settings) => void;
  replies.get_settings = () => new Promise(finish => { resolve = finish; });
  await change("translate-english", true);
  events["auth-state-changed"]({ payload: account(false) });
  resolve(structuredClone(backend)); await settle();
  expect(calls("set_settings")).toHaveLength(0);
  expect(backend.translate_to_english).toBe(false);
  expect(el("translate-english").disabled).toBe(true);
});

it("reconciles an external language change and ignores an older, slower refresh", async () => {
  await boot();
  let resolve!: (value: Settings) => void;
  replies.get_settings = () => new Promise(finish => { resolve = finish; });
  events["settings-changed"]({}); await settle();
  backend.stt_language = "PT_br";
  backend.translate_to_english = true;
  replies.get_settings = () => structuredClone(backend);
  events["settings-changed"]({});
  resolve({ ...backend, stt_language: "en", translate_to_english: false }); await settle();
  expect(el("stt-language").value).toBe("pt");
  expect(el("canary-spoken").textContent).toBe("Portuguese");
  expect(el("canary-written").textContent).toBe("English");
  expect(calls("set_settings")).toHaveLength(0);
});

it("rechecks Windows microphone access on Settings entry and return without asking for Accessibility", async () => {
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Windows NT 10.0; Win64; x64");
  let microphone = true;
  replies.permissions_status = () => ({ microphone, accessibility: false });
  let reject!: () => void;
  replies.request_microphone = () => new Promise((_resolve, fail) => { reject = () => fail("late error"); });
  await boot();
  expect(document.getElementById("permission-ax")).toBeNull();
  expect(el("permission-mic-state").textContent).toMatch(/on use/i);
  expect(el("permission-mic").hidden).toBe(true);
  microphone = false;
  el("tab-settings").click(); await settle();
  const action = el("permission-mic");
  expect(el("permission-mic-state").textContent).toBe("Blocked");
  expect(el("permissions-status").textContent).toMatch(/desktop apps/i);
  expect(action.textContent).toBe("Open settings");
  expect(action.hidden).toBe(false);
  action.focus(); action.click(); action.click(); await settle();
  expect(calls("request_microphone")).toHaveLength(1);
  microphone = true;
  window.dispatchEvent(new Event("focus")); await settle();
  reject(); await settle();
  expect(el("permissions-status").textContent).not.toMatch(/late error|desktop apps/i);
  expect(action.hidden).toBe(true);
  expect(document.activeElement).toBe(el("permissions-retry"));
  expect(el("permission-mic-state").textContent).toMatch(/on use/i);
  expect(calls("request_accessibility")).toHaveLength(0);
});

it("recovers if Windows cannot open microphone settings", async () => {
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Windows NT 10.0; Win64; x64");
  replies.permissions_status = () => ({ microphone: false, accessibility: true });
  replies.request_microphone = () => { throw "Unavailable"; };
  await boot();
  el("tab-settings").click(); await settle();
  el("permission-mic").click(); await settle();
  expect(el("permissions-status").textContent).toMatch(/Windows Settings.*microphone/i);
  expect(el("permission-mic").hasAttribute("aria-busy")).toBe(false);
  replies.request_microphone = () => undefined;
  el("permission-mic").click(); await settle();
  expect(el("permissions-status").textContent).toMatch(/desktop apps/i);
  expect(calls("request_microphone")).toHaveLength(2);
});

it("explains Windows shortcut failures with the physical keys", async () => {
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Windows NT 10.0; Win64; x64");
  await boot();
  const report = ipc.listen.mock.calls.find(([name]) => name === "hotkey-armed")![1];
  report({ payload: { requested: "RightCmd", armed: null } });
  expect(el("status").textContent).toMatch(/Right Win.*another/i);
  expect(el("status").textContent).not.toMatch(/Accessibility|RightCmd/);
  report({ payload: { requested: "RightCmd", armed: "Fn" } });
  expect(el("status").textContent).toMatch(/Right Win.*Right Ctrl/);
});

it("shows the physical Windows keys without changing the saved hotkey ids", async () => {
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Windows NT 10.0; Win64; x64");
  await boot();
  const presets = Array.from(document.querySelectorAll<HTMLInputElement>('#hotkey-group input'));
  expect(presets.map(key => [key.value, key.parentElement?.textContent?.trim()])).toEqual([
    ["Fn", "Right Ctrl"], ["LeftCmd", "Left Win"], ["RightCmd", "Right Win"],
    ["LeftOption", "Left Alt"], ["RightOption", "Right Alt"],
  ]);
  expect(calls("set_settings")).toHaveLength(0);
  presets[0].click(); await settle();
  expect(backend.hotkey).toBe("Fn");
  expect(el("home-hotkey").textContent).toBe("Right Ctrl");
  expect(el("mic-idle-release-hint").textContent).toContain("five idle minutes");
  expect(document.body.textContent).not.toMatch(/on this Mac|macOS no longer/);
  const { confirmCopied } = await import("../src/copy");
  const button = document.createElement("button");
  confirmCopied(button, false);
  expect(button.textContent).toBe("Press Ctrl+C");
});

it("refreshes the saved onboarding shortcut and keeps typed text with its destination", async () => {
  backend.factory_target = true;
  backend.factory_destination = "claude";
  await boot();
  const editor = el("desktop-prompt");
  editor.value = "Only for Claude";
  editor.dispatchEvent(new Event("input"));
  Object.assign(backend, { hotkey: "RightOption", factory_modifier: "RightShift", dictation_mode: "tap", factory_destination: "chatgpt" });
  events["settings-changed"]({}); await settle();
  expect(el("home-hotkey").textContent).toBe("Right ⌥");
  expect(el("home-instruction").textContent).toMatch(/Tap/);
  expect(el("desktop-paste").textContent).toContain("ChatGPT");
  expect(el("factory-modifier").value).toBe("RightShift");
  expect(el("draft-output").textContent).toBe("ChatGPT");
  expect(el("start-shortcut").textContent).toContain("Right ⇧");
  expect(editor.value).toBe("");
  backend.factory_destination = "claude";
  events["settings-changed"]({}); await settle();
  expect(editor.value).toBe("Only for Claude");
  expect(calls("set_settings")).toHaveLength(0);
});

it.each(["missing", "ready"])("a PC that cannot run AI polish says so and offers no download (model %s)", async status => {
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Windows NT 10.0; Win64; x64");
  backend.polish_mode = "local_llm";
  replies.llm_model_status = () => ({ status, model: "local_llm" });
  replies.llm_polish_status = () => "unsupported";
  await boot(); el("tab-settings").click(); await settle();
  expect(el("polish-status").textContent).toBe("This PC’s processor can’t run AI polish. Dictation uses standard cleanup.");
  expect(el("polish-download").hidden).toBe(true);
});

it("does not offer or silently replace Apple Speech on Windows", async () => {
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Windows NT 10.0; Win64; x64");
  backend.stt_engine = "native";
  replies.system_profile = () => ({ chip: "Unknown", memory_gb: 0, recommended: { label: "Parakeet" } });
  await boot();
  expect(document.querySelector('#stt-engine option[value="native"]')).toBeNull();
  expect(el("stt-engine").querySelector("option:checked")?.textContent).toContain("Windows");
  expect(el("engine-hint").textContent).toMatch(/macOS.*Parakeet/);
  expect(el("system-profile").textContent).not.toMatch(/Mac|Unknown|0 GB/);
  expect(el("engine-download").hidden).toBe(true);
  await change("stt-engine", "native");
  expect(calls("set_settings")).toHaveLength(0);
  await change("stt-engine", "parakeet_int8");
  expect(backend.stt_engine).toBe("parakeet_int8");
  expect(calls("start_model_download")).toHaveLength(0);
});
