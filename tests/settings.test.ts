// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { Settings } from "../src/settings-types";
import { lostClicks } from "./first-click";

const ipc = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: ipc.invoke }));
vi.mock("@tauri-apps/api/app", () => ({ getName: () => ipc.invoke("plugin:app|name") }));
vi.mock("@tauri-apps/api/event", () => ({ listen: ipc.listen, emit: vi.fn() }));
const html = readFileSync("settings.html", "utf8");
function deferred<T = void>() {
  let resolve!: (value: T) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}
// Drain finite controller/IPC promise chains without wall-clock sleeps.
async function settle() { for (let i = 0; i < 40; i++) await Promise.resolve(); }
const el = (selector: string) => document.querySelector<HTMLInputElement>(selector)!;
function change(selector: string, value: string | boolean) {
  const control = el(selector);
  if (typeof value === "boolean") control.checked = value;
  else control.value = value;
  control.dispatchEvent(new Event("change", { bubbles: true }));
}
let backend: Settings;
let writes: Settings[];
let saveGate: ReturnType<typeof deferred> | undefined;
let readGate: ReturnType<typeof deferred<Settings>> | undefined;
let models: ReturnType<typeof deferred<{ status: string }>>[] | undefined;
let events: Record<string, () => void>;
beforeEach(async () => {
  vi.resetModules();
  ipc.invoke.mockClear();
  ipc.listen.mockClear();
  vi.useFakeTimers();
  document.documentElement.innerHTML = html;
  backend = {
    hotkey: "RightCmd", engine: "auto", dictionary: [], voice_snippets: [], enhancement_default: true,
    per_app_enhancement: { "app.test": true }, restore_clipboard: true,
    onboarding_done: false, auto_gain: true, stt_engine: "parakeet_int8",
    polish_mode: "rule_based", stt_language: "en", translate_to_english: false,
    history_enabled: true, history_encrypted: true, insert_mode: "paste", terminal_mode: true,
    factory_destination: "tasks", task_autonomy_cap: "edit", easy_start_tasks: [], agents_can_ask: false,
    dictation_mode: "hold", live_preview: true, recognition_hints: true,
    factory_target: false, factory_modifier: "Option",
  };
  writes = []; events = {}; saveGate = undefined; readGate = undefined; models = undefined;
  ipc.listen.mockImplementation(async (name, callback) => { events[name] = callback; return () => {}; });
  ipc.invoke.mockImplementation(async (command, args) => {
    switch (command) {
      case "get_settings": return readGate ? readGate.promise : structuredClone(backend);
      case "set_settings": {
        const next = structuredClone(args.new);
        writes.push(next);
        if (saveGate) await saveGate.promise;
        backend = next;
        return;
      }
      case "model_status": {
        if (!models) return { status: "ready" };
        const reply = deferred<{ status: string }>(); models.push(reply); return reply.promise;
      }
      case "auth_get_state": return { authenticated: true, user: null, entitlement: { status: "pro" }, capabilities: { canary: true, localLlm: true }, entitled: true };
      case "get_autostart": return false;
      case "factory_drafts": case "tasks_list": return [];
      case "tasks_status": return { available: false };
      case "llm_model_status": return {status:"error"};
      case "permissions_status": return {microphone:true, accessibility:true};
      case "insertion_access": return "granted";
      case "plugin:app|name": return "Keebye Dev";
      case "request_accessibility": return;
      case "update_status": return {status:"idle", version:null, body:null, error:null};
      default: throw new Error(`Unexpected IPC: ${command}`);
    }
  });
  await import("../src/settings");
  await settle();
});
afterEach(() => { vi.clearAllTimers(); vi.useRealTimers(); });

const controls = [
  ["#enh-default", false, "enhancement_default"],
  ["#stt-engine", "canary", "stt_engine"],
  ["#stt-language", "ro", "stt_language"],
  ["#translate-english", true, "translate_to_english"],
  ["#history-enabled", false, "history_enabled"],
  ["#history-encrypted", false, "history_encrypted"],
  ["#insert-mode", "type", "insert_mode"],
  ["#restore-clipboard", false, "restore_clipboard"],
  ["#terminal-mode", false, "terminal_mode"],
  ["#draft-enabled", true, "factory_target"],
  ["#task-autonomy-cap", "read", "task_autonomy_cap"],
  ["#agents-can-ask", true, "agents_can_ask"],
  ["#dictation-mode", "tap", "dictation_mode"],
  ["#live-preview", false, "live_preview"],
  ["#recognition-hints", false, "recognition_hints"],
  ["#task-agent", "codex", "task_agent"],
  ["#mic-idle-release", false, "mic_idle_release"],
  ["#task-review-default", true, "task_review_by_default"],
  ["#task-voice-alerts", false, "task_voice_alerts"],
  ["#notices-level", "needs_me", "notices"],
  ["#notice-figures", false, "notice_figures"],
  ["#notice-question", true, "notice_question"],
  ["#notice-sound", true, "notice_sound"],
  ["#voice-commands", true, "voice_commands"],
] as const;
test.each(controls)("captures %s before an earlier save re-renders", async (selector, value, field) => {
  if (selector === "#stt-language" || selector === "#translate-english") {
    backend.stt_engine = "canary";
    if (selector === "#translate-english") backend.stt_language = "ro";
    events["settings-changed"](); await settle();
  }
  saveGate = deferred();
  change('input[value="LeftCmd"]', true);
  await settle();
  change(selector, value);
  saveGate.resolve();
  await settle();
  expect(writes).toHaveLength(2);
  expect(backend[field]).toBe(value);
});
test("captures per-app checkbox and hotkey primitives at dispatch", async () => {
  readGate = deferred<Settings>();
  change('#perapp-list input', false);
  el('#perapp-list input').checked = true;
  const radio = el('input[value="LeftCmd"]');
  change('input[value="LeftCmd"]', true);
  radio.value = "Fn";
  const gate = readGate;
  await settle();
  readGate = undefined;
  gate.resolve(structuredClone(backend));
  await settle();
  expect(backend.per_app_enhancement["app.test"]).toBe(false);
  expect(backend.hotkey).toBe("LeftCmd");
});
async function showDictionary(entries: [string, string][]) {
  backend.dictionary = entries;
  change("#history-enabled", false);
  await settle();
  writes = [];
}
test("queued removes use tuples after earlier rows shift, including duplicates", async () => {
  await showDictionary([["a", "A"], ["a", "B"], ["a", "A"], ["keep", "K"]]);
  saveGate = deferred();
  const buttons = [...document.querySelectorAll<HTMLButtonElement>("#dict-body [data-remove]")];
  buttons[0].click(); buttons[1].click(); buttons[2].click();
  await settle(); saveGate.resolve(); await settle();
  expect(backend.dictionary).toEqual([["keep", "K"]]);
});
test("a repeated click on one duplicate row removes only one copy", async () => {
  await showDictionary([["a", "A"], ["a", "A"], ["keep", "K"]]);
  const button = el("#dict-body [data-remove]");
  button.click(); button.click();
  await settle();
  expect(backend.dictionary).toEqual([["a", "A"], ["keep", "K"]]);
});
test("remove skips a tuple absent from the fresh baseline", async () => {
  await showDictionary([["a", "A"], ["keep", "K"]]);
  backend.dictionary = [["keep", "K"]];
  el("#dict-body [data-remove]").click(); await settle();
  expect(writes).toHaveLength(0);
  expect(el("#dict-body").textContent).not.toContain("a");
});
function draft(from = " a ", to = " A ") { el("#dict-from").value = from; el("#dict-to").value = to; }

async function sentenceEditor() {
  el("#tab-dictionary").click(); await settle();
  const native = ipc.invoke.getMockImplementation()!;
  const preview = vi.fn();
  ipc.invoke.mockImplementation((cmd, args) => cmd === "preview_correction" ? preview(args) : native(cmd, args));
  const panel = document.querySelector<HTMLDetailsElement>("#dict-try")!;
  const example = document.querySelector<HTMLTextAreaElement>("#dict-example")!;
  const toggle = (open: boolean) => {
    panel.open = open;
    panel.dispatchEvent(new Event("toggle"));
  };
  const change = (text: string, composing = false) => {
    example.value = text;
    example.dispatchEvent(new InputEvent("input", { isComposing: composing }));
  };
  const wait = async () => { vi.advanceTimersByTime(180); await settle(); };
  return { preview, panel, example, toggle, change, wait, output: el("#dict-preview"), status: el("#dict-preview-status") };
}

function dictionaryProfile(revision: number | undefined, email: string | null) {
  (events["auth-state-changed"] as Function)({ payload: {
    authenticated: !!email, user: email ? { email, name: null } : null,
    session_revision: revision, entitlement: null,
  } });
}

test.each(["logout", "session", "email"])("Dictionary clears only temporary fields and results on %s", async reason => {
  const rev = reason === "email" ? undefined : 8;
  dictionaryProfile(rev, "one@example.test");
  await showDictionary([["nova", "NovaLoom"]]);
  const { preview, example, panel, toggle, change, wait, output, status } = await sentenceEditor();
  const search = el("#dict-search");
  el("#dict-body [data-edit]").click();
  search.value = "private query";
  search.dispatchEvent(new Event("input"));
  toggle(true);
  preview.mockResolvedValue(["Private ", ""]);
  change("Private nova"); await wait();
  expect(output.textContent).toBe("Private NovaLoom");
  dictionaryProfile(rev, "one@example.test");
  expect(example.value).toBe("Private nova");
  if (rev) dictionaryProfile(rev - 1, null);
  expect(output.textContent).toBe("Private NovaLoom");
  if (reason === "logout") dictionaryProfile(9, null);
  else if (reason === "email") dictionaryProfile(undefined, "two@example.test");
  else dictionaryProfile(9, "one@example.test");
  expect(panel.open).toBe(false);
  expect([search, example, el("#dict-from"), el("#dict-to")].map(x => x.value)).toEqual(["", "", "", ""]);
  expect(output.hidden).toBe(true);
  expect(output.textContent).toBe("");
  expect(status.textContent).toBe("");
  expect(el("#dict-cancel").hidden).toBe(true);
  expect(el("#dict-body").textContent).toContain("NovaLoom");
  expect(writes).toEqual([]);
});

test("Dictionary ignores late previews and pending writes from an older account", async () => {
  dictionaryProfile(11, "one@example.test");
  const { preview, toggle, change, wait, output, status } = await sentenceEditor();
  const late = deferred<string[]>();
  preview.mockReturnValueOnce(late.promise);
  draft("nova", "NovaLoom");
  toggle(true);
  change("Private nova"); await wait();
  expect(status.textContent).toMatch(/checking/i);
  readGate = deferred<Settings>();
  el("#dict-add").click(); await settle();
  dictionaryProfile(12, null);
  dictionaryProfile(13, "two@example.test");
  late.resolve(["Private ", ""]); await settle();
  expect(output.textContent).toBe("");
  expect(status.textContent).toBe("");
  draft("new", "New");
  readGate.resolve(structuredClone(backend)); await settle();
  expect(el("#dict-from").value).toBe("new");
  expect(el("#dict-add").disabled).toBe(false);
  expect(writes).toEqual([]);
});

test("Dictionary previews only the typed example, preserving markup, protected code, case and accents", async () => {
  const { preview, example, toggle, change, wait, output, status } = await sentenceEditor();
  draft(" Ştefan ", " <ȘtefanJS> ");
  el("#dict-to").dispatchEvent(new Event("input"));
  await wait();
  expect(preview).not.toHaveBeenCalled();
  toggle(true); await wait();
  expect(preview).not.toHaveBeenCalled();
  const text = "  Ştefan, `Ştefan` şi <em>S\u0326TEFAN</em>\nhttps://ex.test/Ştefan";
  preview.mockResolvedValue(["  ", ", `Ştefan` şi <em>", "</em>\nhttps://ex.test/Ştefan"]);
  ipc.invoke.mockClear();
  example.focus();
  change(text, true); await wait();
  expect(preview).not.toHaveBeenCalled();
  example.dispatchEvent(new Event("compositionend")); await wait();
  expect(ipc.invoke.mock.calls).toEqual([["preview_correction", { text, heard: "Ştefan", written: "<ȘtefanJS>" }]]);
  expect(output.hidden).toBe(false);
  expect(output.textContent).toBe("  <ȘtefanJS>, `Ştefan` şi <em><ȘtefanJS></em>\nhttps://ex.test/Ştefan");
  expect([...output.children].map(node => node.tagName)).toEqual(["MARK", "MARK"]);
  expect(status.textContent).toMatch(/2 changes/);
  expect(document.activeElement).toBe(example);
  expect(writes).toEqual([]);
});

test("Dictionary discards stale, malformed and late sentence results without saving or changing focus", async () => {
  const { preview, example, panel, toggle, change, wait, output, status } = await sentenceEditor();
  draft("alpha", "Alpha");
  toggle(true);
  example.focus();
  const old = deferred<string[]>(), closing = deferred<string[]>();
  preview.mockReturnValueOnce(old.promise).mockResolvedValueOnce(["Try ", "!"])
    .mockResolvedValueOnce(["", null]).mockReturnValueOnce(closing.promise);
  change("alpha"); await wait();
  el("#dict-to").value = "AlphaJS";
  el("#dict-to").dispatchEvent(new Event("input"));
  change("Try alpha!"); await wait();
  old.resolve(["", "."]); await settle();
  expect(output.textContent).toBe("Try AlphaJS!");
  change("alpha?");
  expect(output.textContent).toBe("");
  await wait();
  expect(status.textContent).toMatch(/unavailable|could not/i);
  expect(output.hidden).toBe(true);
  change("alpha"); await wait();
  example.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
  closing.resolve(["", ""]); await settle();
  expect(output.textContent).toBe("");
  expect(panel.open).toBe(false);
  expect(document.activeElement).toBe(panel.querySelector("summary"));
  expect(example.value).toBe("");
  expect(el("#dict-from").value).toBe("alpha");
  expect(writes).toEqual([]);
});

test("Dictionary rechecks a silently updated spelling and leaves keyboard focus alone when a correction arrives", async () => {
  const { preview, example, toggle, change, wait, output, status } = await sentenceEditor();
  const delayed = deferred<string[]>();
  preview.mockReturnValueOnce(delayed.promise).mockResolvedValueOnce(["Try ", "."]);
  draft("github", "Github");
  toggle(true); change("Try github."); await wait();
  el("#dict-to").value = "GitHub";
  delayed.resolve(["Try ", "."]); await settle();
  expect(output.hidden).toBe(true);
  await wait();
  expect(output.textContent).toBe("Try GitHub.");
  expect(status.textContent).toMatch(/1 change/);
  output.focus();
  backend.dictionary = [["key bye", "Keebye"]];
  events["settings-changed"](); await settle();
  expect(el("#dict-body").textContent).toContain("Keebye");
  expect(document.activeElement).toBe(output);
  expect(example.value).toBe("Try github.");
  expect(preview).toHaveBeenCalledTimes(2);
  expect(writes).toEqual([]);
});

test("Dictionary requires both spellings and a nonblank sample, and an unmatched sentence never writes History", async () => {
  const { preview, toggle, change, wait, output, status } = await sentenceEditor();
  toggle(true);
  change("Say `github`."); await wait();
  expect(status.textContent).toMatch(/both spellings/i);
  draft("GitHub", "GitHub");
  change("   "); await wait();
  expect(preview).not.toHaveBeenCalled();
  preview.mockRejectedValueOnce("Choose a whole word or phrase and a different spelling.").mockResolvedValueOnce(["", ""]);
  change("Say `github`."); await wait();
  expect(status.textContent).toMatch(/whole word|no change/i);
  expect(output.hidden).toBe(true);
  change("GITHUB"); await wait();
  expect(output.textContent).toBe("GitHub");
  expect(status.textContent).toMatch(/1 change\b/);
  expect(writes).toEqual([]);
});

test("Dictionary refreshes a saved spelling on edit, keeps a rejected duplicate, then clears the sample after saving", async () => {
  await showDictionary([["same", "Same"], ["other", "Other"]]);
  const { preview, example, panel, toggle, change, wait, output } = await sentenceEditor();
  preview.mockResolvedValue(["Keep ", "."]);
  toggle(true);
  change("Keep same.");
  el("#dict-body [data-edit]").click(); await wait();
  expect(output.textContent).toBe("Keep Same.");
  el("#dict-from").value = "other";
  el("#dict-from").dispatchEvent(new Event("input"));
  change("Keep other."); await wait();
  saveGate = deferred();
  el("#dict-add").click(); await settle();
  saveGate.reject("This phrase already has a replacement. Edit it in Dictionary."); await settle();
  expect(backend.dictionary).toEqual([["same", "Same"], ["other", "Other"]]);
  expect(el("#status").textContent).toMatch(/already has a replacement/);
  expect(example.value).toBe("Keep other.");
  expect(panel.open).toBe(true);
  saveGate = undefined;
  draft("same", "SameJS");
  change("Keep same."); await wait();
  el("#dict-add").click(); await settle();
  expect(backend.dictionary).toEqual([["same", "SameJS"], ["other", "Other"]]);
  expect(JSON.stringify(backend)).not.toContain("Keep same.");
  expect(example.value).toBe("");
  expect(output.textContent).toBe("");
  expect(panel.open).toBe(false);
});

test("Dictionary keeps a newer sample and focus during a slow save, but never stores that example", async () => {
  const { preview, example, panel, toggle, change, wait, output } = await sentenceEditor();
  preview.mockResolvedValue(["", ""]);
  draft("app", "App");
  toggle(true); change("app"); await wait();
  saveGate = deferred(); el("#dict-add").click(); await settle();
  example.focus(); change("A newer sentence.");
  saveGate.resolve(); await settle();
  expect(panel.open).toBe(true);
  expect(example.value).toBe("A newer sentence.");
  expect(document.activeElement).toBe(example);
  expect(el("#dict-from").value).toBe("");
  expect(output.textContent).toBe("");
  expect(backend.dictionary).toEqual([["app", "App"]]);
  expect(JSON.stringify(backend)).not.toContain("A newer sentence.");
});

test("add keeps draft until persistence succeeds, then clears it", async () => {
  saveGate = deferred(); draft(); el("#dict-add").click(); await settle();
  expect(el("#dict-from").value).toBe(" a ");
  saveGate.resolve(); await settle();
  expect(backend.dictionary).toEqual([["a", "A"]]);
  expect(el("#dict-from").value).toBe(""); expect(el("#dict-to").value).toBe("");
});
test("add preserves newer typing while the save is pending", async () => {
  saveGate = deferred(); draft(); el("#dict-add").click();
  draft("next", "Next"); await settle(); saveGate.resolve(); await settle();
  expect(el("#dict-from").value).toBe("next"); expect(el("#dict-to").value).toBe("Next");
});
test("failed add retains draft and allows retry without duplicate pending submits", async () => {
  saveGate = deferred(); draft(); el("#dict-add").click();
  el("#dict-from").dispatchEvent(new KeyboardEvent("keydown", { key: "Enter" }));
  await settle(); saveGate.reject("disk full"); await settle();
  expect(writes).toHaveLength(1);
  expect(el("#dict-from").value).toBe(" a ");
  expect(el("#status").textContent).toContain("disk full");
  saveGate = undefined; el("#dict-add").click(); await settle();
  expect(backend.dictionary).toEqual([["a", "A"]]);
  expect(el("#dict-from").value).toBe("");
});
test.each([false, true])("fresh baseline renders after no-op or rejected save (reject=%s)", async (reject) => {
  backend.stt_language = "ro";
  backend.dictionary = [["external", "change"]];
  if (reject) { saveGate = deferred(); change("#history-enabled", false); }
  else change("#history-enabled", true);
  await settle();
  if (reject) { saveGate!.reject("denied"); await settle(); }
  expect(el("#stt-language").value).toBe("ro");
  expect(el("#dict-body").textContent).toContain("external");
  expect(el("#history-enabled").checked).toBe(true);
  expect(writes).toHaveLength(reject ? 1 : 0);
});
test("the History group says why saved history cannot be opened, and only then", async () => {
  expect(el("#history-problem").hidden).toBe(true);
  const problem = "Your saved history is locked, and its key is no longer in your keychain.";
  const reply = ipc.invoke.getMockImplementation()!;
  ipc.invoke.mockImplementation(async (command, args) =>
    command === "history_stats" ? { available: false, problem } : reply(command, args));
  vi.resetModules();
  document.documentElement.innerHTML = html;
  await import("../src/settings");
  await settle();
  expect(el("#history-problem").hidden).toBe(false);
  expect(el("#history-problem").textContent).toBe(problem);
});
test.each(["same", "other", "outside"])("language saves keep %s focus through a delayed response", async where => {
  el("#tab-settings").click(); await settle();
  const ro = '#language-chips [data-lang="ro"]';
  const other = [...document.querySelectorAll<HTMLButtonElement>('#language-chips [data-lang]')]
    .find(chip => !["en", "ro"].includes(chip.dataset.lang!))!;
  const target = where === "same" ? ro : where === "other"
    ? '#language-chips [data-lang="' + other.dataset.lang + '"]' : "#polish-mode";
  saveGate = deferred();
  el(ro).focus();
  el(ro).click(); await settle();
  el(target).focus();
  expect(document.activeElement).toBe(el(target));
  saveGate.resolve(); await settle();
  expect(backend.languages).toEqual(["en", "ro"]);
  expect(document.activeElement).toBe(el(target));
});

test("a removed language outside the preview keeps keyboard navigation on More", async () => {
  backend.languages = ["en", "uk"];
  events["settings-changed"](); await settle();
  el("#tab-settings").click(); await settle();
  const uk = el('#language-chips [data-lang="uk"]');
  uk.focus(); uk.click(); await settle();
  expect(backend.languages).toEqual(["en"]);
  expect(document.activeElement).toBe(el("#language-chips [data-more]"));
});

test("the Romanian suggestion follows the selected languages without switching or downloading", async () => {
  const language = () => document.querySelector<HTMLButtonElement>('#language-chips [data-lang="ro"]')!;
  expect(el("#engine-build-hint").textContent).toBe("");
  language().click(); await settle();
  expect(el("#engine-build-hint").textContent).toMatch(/^For Romanian, try Parakeet · Dec 2026\./);
  expect(backend.stt_engine).toBe("parakeet_int8");
  expect(ipc.invoke.mock.calls.some(([cmd]) => cmd === "start_model_download")).toBe(false);
  language().click(); await settle();
  expect(el("#engine-build-hint").textContent).toBe("");
});
test("the December build is a free, separate opt-in and switching back preserves other settings", async () => {
  (events["auth-state-changed"] as Function)({ payload: { authenticated: true, user: null, entitlement: { status: "free" }, capabilities: { canary: false, localLlm: false } } });
  const build = "parakeet_int8_202612";
  const selector = el("#stt-engine");
  expect(selector.value).toBe("parakeet_int8");
  expect(el(`option[value="${build}"]`).disabled).toBe(false);
  expect(el(`option[value="${build}"]`).textContent).toMatch(/Parakeet.*Dec 2026.*660 MB/);
  backend.dictionary = [["key", "Keebye"]];
  const before = structuredClone(backend);
  change("#stt-engine", build); await settle();
  expect(ipc.invoke).toHaveBeenCalledWith("set_settings", { expected: before, new: { ...before, stt_engine: build } });
  expect(ipc.invoke.mock.calls.some(([cmd]) => cmd === "start_model_download")).toBe(false);
  expect(el("#engine-download").hidden).toBe(true);
  expect(el("#engine-hint").textContent).toBe("Model ready.");
  expect(selector.getAttribute("aria-describedby")).toContain("engine-build-hint");
  expect(el("#engine-build-hint").textContent).toMatch(/free on-device.*separate.*switch back to Parakeet Standard/i);
  change("#stt-engine", "parakeet_int8"); await settle();
  expect(backend).toEqual(before);
  expect(el("#engine-build-hint").textContent).toBe("");
});
test("a pending engine save cannot start a download for Standard or take its stale status", async () => {
  models = []; events["model-download-done"](); await settle();
  models[0].resolve({ status: "missing" }); await settle();
  const button = el("#engine-download");
  expect(button.textContent).toContain("671 MB");
  saveGate = deferred(); change("#stt-engine", "parakeet_int8_202612"); await settle();
  button.click(); await settle();
  expect(ipc.invoke.mock.calls.some(([cmd]) => cmd === "start_model_download")).toBe(false);
  saveGate.resolve(); await settle();
  models[1].resolve({ status: "missing" }); await settle();
  expect(button.hidden).toBe(false);
  expect(button.disabled).toBe(false);
  expect(button.textContent).toContain("660 MB");
});
test("December download shows selected model progress, error, retry and completion", async () => {
  const build = "parakeet_int8_202612";
  const original = ipc.invoke.getMockImplementation()!;
  let status: { status: string; pct?: number; message?: string } = { status: "error" };
  ipc.invoke.mockImplementation((cmd, args) => {
    if (cmd === "model_status") return Promise.resolve({ model: build, ...status });
    if (cmd === "start_model_download") { status = { status: "downloading", pct: 18 }; return Promise.resolve(); }
    return original(cmd, args);
  });
  change("#stt-engine", build); await settle();
  const button = el("#engine-download");
  button.click(); await settle();
  expect(ipc.invoke).toHaveBeenCalledWith("start_model_download", { model: build });
  expect(button.disabled).toBe(true);
  expect(el("#engine-hint").textContent).toContain("18%");
  status = { status: "error", message: "Model not downloaded." };
  (events["model-download-error"] as Function)({ payload: { model: build, message: "Download interrupted." } }); await settle();
  expect(button.disabled).toBe(false);
  expect(button.textContent).toBe("Try again (~660 MB)");
  expect(el("#engine-hint").textContent).toContain("Download interrupted.");
  (events["model-download-error"] as Function)({ payload: { model: "parakeet_int8", message: "Standard failed." } }); await settle();
  expect(el("#engine-hint").textContent).toContain("Download interrupted.");
  button.click(); await settle();
  status = { status: "ready" };
  (events["model-download-done"] as Function)({ payload: { model: build } }); await settle();
  expect(button.hidden).toBe(true);
  expect(el("#engine-hint").textContent).toBe("Model ready.");
});
test("a busy speech download can be retried and an external selection requires a refresh", async () => {
  const original = ipc.invoke.getMockImplementation()!;
  ipc.invoke.mockImplementation((cmd, args) => {
    if (cmd === "model_status") return Promise.resolve({ model: backend.stt_engine, status: "error" });
    if (cmd === "start_model_download") return Promise.reject("Another speech model is downloading.");
    return original(cmd, args);
  });
  change("#stt-engine", "parakeet_int8_202612"); await settle();
  const button = el("#engine-download");
  button.click(); await settle();
  expect(button.disabled).toBe(false);
  expect(button.textContent).toBe("Try again (~660 MB)");
  expect(el("#engine-hint").textContent).toContain("Another speech model is downloading.");
  backend.stt_engine = "parakeet_int8";
  (events["model-status"] as Function)({ payload: { model: backend.stt_engine } }); await settle();
  expect(button.hidden).toBe(true);
  expect(el("#settings-retry").hidden).toBe(false);
  el("#settings-retry").click(); await settle();
  expect(el("#stt-engine").value).toBe("parakeet_int8");
  expect(button.textContent).toMatch(/Download model.*671 MB/);
  expect(el("#engine-build-hint").textContent).toBe("");
});
test("settings events reconcile Native, Cloud and December without touching editor drafts or requiring model events", async () => {
  change("#stt-engine", "native"); await settle();
  writes = [];
  draft("spoken", "unsaved");
  snippetDraft("trigger", "draft snippet");
  backend.stt_engine = "cloud";
  events["settings-changed"](); await settle();
  expect(el("#stt-engine").value).toBe("cloud");
  expect(el('#stt-engine option[value="cloud"]').disabled).toBe(true);
  expect(el("#engine-hint").textContent).toContain("needs Pro");
  expect(el("#engine-download").hidden).toBe(true);
  backend.stt_engine = "parakeet_int8_202612";
  events["settings-changed"](); await settle();
  expect(el("#stt-engine").value).toBe("parakeet_int8_202612");
  expect(el("#engine-build-hint").textContent).toContain("Standard");
  expect(el("#engine-hint").textContent).toBe("Model ready.");
  expect(el("#dict-from").value).toBe("spoken");
  expect(el("#dict-to").value).toBe("unsaved");
  expect(el("#snippet-expansion").value).toBe("draft snippet");
  expect(writes).toHaveLength(0);
});
test("refreshes dependent cleanup and Factory indicators when setup changes speech settings", async () => {
  change("#draft-enabled", true); await settle();
  backend.stt_engine = "cloud";
  backend.polish_mode = "local_llm";
  events["settings-changed"](); await settle();
  expect(el("#factory-shortcut").textContent).toContain("Cloud dictation");
  expect(el("#factory-shortcut").textContent).not.toContain("never leaves");
  expect(el("#polish-mode").value).toBe("local_llm");
  expect(el("#polish-download").hidden).toBe(false);
  expect(el("#polish-status").textContent).toContain("Polish model unavailable");
  backend.stt_engine = "parakeet_int8";
  backend.polish_mode = "rule_based";
  events["settings-changed"](); await settle();
  expect(el("#factory-shortcut").textContent).not.toContain("Cloud dictation");
  expect(el("#polish-mode").value).toBe("rule_based");
  expect(el("#polish-download").hidden).toBe(true);
});

test("an external settings refresh waits for an in-flight local engine save", async () => {
  saveGate = deferred(); change("#stt-engine", "native"); await settle();
  const reads = () => ipc.invoke.mock.calls.filter(([cmd]) => cmd === "get_settings").length;
  const before = reads();
  events["settings-changed"](); await settle();
  expect(reads()).toBe(before);
  expect(el("#stt-engine").value).toBe("native");
  saveGate.resolve(); await settle();
  expect(reads()).toBeGreaterThan(before);
  expect(el("#stt-engine").value).toBe("native");
  expect(writes).toHaveLength(1);
});
test("a delayed external engine read cannot replace a later local choice", async () => {
  readGate = deferred<Settings>();
  const reply = readGate;
  events["settings-changed"](); await settle();
  readGate = undefined;
  saveGate = deferred();
  change("#stt-engine", "parakeet_int8_202612");
  reply.resolve({ ...backend, stt_engine: "native" }); await settle();
  expect(el("#stt-engine").value).toBe("parakeet_int8_202612");
  saveGate.resolve(); await settle();
  expect(backend.stt_engine).toBe("parakeet_int8_202612");
});
test("focus refreshes a missed engine change and cloud entitlement", async () => {
  const original = ipc.invoke.getMockImplementation()!;
  ipc.invoke.mockImplementation((cmd, args) => cmd === "auth_get_state" ? Promise.resolve({
    authenticated: true, user: null, entitlement: { status: "pro" },
    capabilities: { canary: true, localLlm: true, cloudStt: true },
  }) : original(cmd, args));
  backend.stt_engine = "cloud";
  window.dispatchEvent(new Event("focus")); await settle();
  expect(el("#stt-engine").value).toBe("cloud");
  expect(el('#stt-engine option[value="cloud"]').disabled).toBe(false);
  expect(el("#engine-hint").textContent).toContain("audio");
  expect(el("#engine-download").hidden).toBe(true);
  expect(writes).toHaveLength(0);
});
test("old model response cannot overwrite native engine state", async () => {
  models = []; events["model-download-done"](); await settle();
  change("#stt-engine", "native"); await settle();
  models[0].resolve({ status: "missing" }); await settle();
  expect(el("#engine-download").hidden).toBe(true);
  expect(el("#engine-hint").textContent).toContain("Apple Speech");
});
test("latest model generation wins even for the same engine", async () => {
  models = []; events["model-download-done"](); events["model-download-done"](); await settle();
  models[1].resolve({ status: "ready" }); await settle();
  models[0].resolve({ status: "missing" }); await settle();
  expect(el("#engine-download").hidden).toBe(true);
  expect(el("#engine-hint").textContent).toBe("Model ready.");
});

test("removing the later duplicate preserves the earlier occurrence's position", async () => {
  await showDictionary([["a", "A"], ["middle", "M"], ["a", "A"]]);
  document.querySelectorAll<HTMLButtonElement>("#dict-body [data-remove]")[2].click();
  await settle();
  expect(backend.dictionary).toEqual([["a", "A"], ["middle", "M"]]);
});
test("external duplicate count changes make removal a safe refresh", async () => {
  await showDictionary([["a", "A"], ["middle", "M"], ["a", "A"]]);
  backend.dictionary = [["middle", "M"], ["a", "A"]];
  el("#dict-body [data-remove]").click(); await settle();
  expect(writes).toHaveLength(0);
  expect(backend.dictionary).toEqual([["middle", "M"], ["a", "A"]]);
  expect(document.querySelectorAll("#dict-body tr")).toHaveLength(2);
});
test("failed fresh read retains add draft and the queue supports retry", async () => {
  readGate = deferred<Settings>(); draft(); el("#dict-add").click(); await settle();
  readGate.reject("offline"); await settle();
  expect(writes).toHaveLength(0);
  expect(el("#dict-from").value).toBe(" a ");
  readGate = undefined; el("#dict-add").click(); await settle();
  expect(backend.dictionary).toEqual([["a", "A"]]);
});
test("engine identity invalidates replies while a fresh baseline save is pending", async () => {
  models = []; events["model-download-done"](); await settle();
  backend.stt_engine = "canary";
  saveGate = deferred(); change("#history-enabled", false); await settle();
  const hint = el("#engine-hint").textContent;
  models[0].resolve({ status: "missing" }); await settle();
  expect(el("#engine-hint").textContent).toBe(hint);
  saveGate.resolve(); await settle();
  models[1].resolve({ status: "missing" }); await settle();
  expect(el("#engine-download").textContent).toContain("~1 GB");
});

test("Capability switches render what the backend holds, not what was clicked", async () => {
  backend = { ...backend, task_autonomy_cap: "read", dictation_mode: "tap", live_preview: false, agents_can_ask: true };
  saveGate = deferred(); change("#recognition-hints", false); await settle();
  saveGate.reject("disk full"); await settle();
  expect(el("#recognition-hints").checked).toBe(true);
  expect(el("#status").textContent).toContain("disk full");
  expect(el("#task-autonomy-cap").value).toBe("read");
  expect(el("#dictation-mode").value).toBe("tap");
  expect(el("#live-preview").checked).toBe(false);
  expect(el("#agents-can-ask").checked).toBe(true);
});
// Clicking a window that is not in front focuses it between press and release.
// WebKit drops the click when the pressed label is written again in that moment.
const account = (more: object) => ({ authenticated: true, user: null, entitlement: { status: "pro" }, capabilities: { canary: true, localLlm: true, aiFactory: true, terminalMode: true, agentTools: true }, ...more });
const model = (status: string, more = {}) => ({ model_status: { status, model: "parakeet_int8", ...more }, effective_model_status: { status, model: "parakeet_int8", ...more } });
test.each<[string, Record<string, unknown>, Partial<Settings>]>([
  ["everything as usual", { ...model("ready"), dictation_availability: { available: true, reason: "ready" } }, {}],
  ["nobody signed in", { auth_get_state: { authenticated: false, user: null, entitlement: { status: "none" }, capabilities: {} } }, {}],
  ["a free account", { auth_get_state: account({ entitlement: { status: "free" }, plan_label: "Free", capabilities: {} }) }, {}],
  ["Pro to be checked again", { auth_get_state: account({ premium_verification_required: true }) }, {}],
  ["a missing model", model("missing"), {}],
  ["a model that downloads", { ...model("downloading", { pct: 34 }), model_download_status: [{ model: "parakeet_int8", pct: 34 }] }, {}],
  ["a model that failed", model("error"), {}],
  ["AI polish to download", { llm_model_status: { status: "missing" } }, { polish_mode: "local_llm" }],
  ["missing permissions", { permissions_status: { microphone: false, accessibility: false }, insertion_access: "blocked", dictation_availability: { available: false, reason: "permissions" } }, {}],
  ["an update", { update_status: { status: "available", version: "1.5.0", body: "Faster.", error: null } }, {}],
  ["Factory and a coding task", { tasks_status: { available: true, name: "Factory" }, tasks_agents: { claude: true, codex: true, chosen: "auto", using: "claude" }, tasks_projects: [] }, { factory_target: true }],
  ["Factory and unsent drafts", { factory_drafts: [{ id: "u1", destination: "chatgpt", text: "A summary.", reason: "ChatGPT was not open.", expires_in_ms: 540000 }] }, { factory_target: true, factory_destination: "chatgpt" }],
  ["words and snippets", {}, { dictionary: [{ term: "Keebye", variants: ["key buy"] }], voice_snippets: [{ trigger: "my address", text: "Main Street 1" }] } as Partial<Settings>],
])("coming back to the window leaves every label alone, so the first click counts, with %s", async (_, answers, saved) => {
  // Pages of earlier tests still listen on the shared window, so start one whose listeners are known.
  const focus: EventListener[] = [];
  const add = window.addEventListener.bind(window);
  const listening = vi.spyOn(window, "addEventListener").mockImplementation((type: string, listener: EventListenerOrEventListenerObject | null, options?: boolean | AddEventListenerOptions) => {
    if (type === "focus" && typeof listener === "function") focus.push(listener); else add(type, listener!, options);
  });
  const original = ipc.invoke.getMockImplementation()!;
  ipc.invoke.mockImplementation(async (command, args) => command in answers ? structuredClone(answers[command]) : original(command, args));
  Object.assign(backend, saved);
  vi.resetModules();
  document.documentElement.innerHTML = html;
  await import("../src/settings");
  await settle();
  listening.mockRestore();
  expect(focus.length).toBeGreaterThan(3);
  for (const tab of ["home", "insights", "factory", "dictionary", "integrations", "settings", "account"]) {
    el("#tab-" + tab).click(); await settle();
    const held = document.querySelector("#panel-" + tab + " button:not([hidden])")!;
    expect(await lostClicks(async () => { for (const listener of focus) listener(new Event("focus")); await settle(); }, held), tab).toEqual([]);
    await vi.advanceTimersByTimeAsync(50); await settle();
  }
});

test("the draft shortcut is off by default and says no agent was found", async () => {
  expect(el("#draft-enabled").checked).toBe(false);
  expect(el("#factory-modifier").disabled).toBe(true);
  expect(el("#factory-shortcut").textContent).toContain("regular dictation key stays the same");
  expect(el("#factory-detect").textContent).toBe("Desktop drafts work without a coding agent.");
});

test("turning the draft shortcut on saves it, shows the gesture and re-detects", async () => {
  change("#draft-enabled", true);
  await settle();
  expect(backend.factory_target).toBe(true);
  expect(el("#factory-modifier").disabled).toBe(false);
  expect(el("#factory-shortcut").textContent).toContain("⌥ Option + Right ⌘");
  expect(el("#factory-detect").textContent).toBe("Desktop drafts work without a coding agent.");

  change("#factory-modifier", "Shift");
  await settle();
  expect(backend.factory_modifier).toBe("Shift");
  expect(el("#factory-shortcut").textContent).toContain("⇧ Shift + Right ⌘");
});

test("Drafts explains that a custom shortcut always dictates", async () => {
  backend.hotkey = "Custom";
  backend.custom_hotkey = { code: "KeyK", ctrl: true, alt: false, shift: true, meta: false };
  change("#draft-enabled", true);
  await settle();
  expect(backend.factory_target).toBe(true);
  expect(el("#factory-shortcut").textContent).toContain("custom shortcut always dictates");
});

test("tabs respond to arrows, Home and End with one focus target", () => {
  el('#tab-dictionary').dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowRight' }));
  expect(document.activeElement?.id).toBe('tab-integrations');
  expect(el('#panel-dictionary').hidden).toBe(true);
  expect(el('#panel-integrations').hidden).toBe(false);
  el('#tab-integrations').dispatchEvent(new KeyboardEvent('keydown', { key: 'End' }));
  expect(document.activeElement?.id).toBe('tab-account');
  el('#tab-account').dispatchEvent(new KeyboardEvent('keydown', { key: 'Home' }));
  expect(document.activeElement?.id).toBe('tab-home');
  expect(document.querySelectorAll('[role="tab"][tabindex="0"]')).toHaveLength(1);
});
test.each(['free', 'trialing', 'trial_expired', 'unknown'])("%s never inherits a global Pro plan", async status => {
  (events['auth-state-changed'] as Function)({ payload: { authenticated: true, user: {email: 'test@example.com', plan: 'pro'}, entitlement: {status}, capabilities: {canary:false, localLlm:false} } });
  expect(el('#account-plan').textContent).toBe('Free');
  expect(el('#stt-engine option[value="canary"]').disabled).toBe(true);
  expect(el('#stt-engine option[value="parakeet_fp32"]').disabled).toBe(false);
  change('#stt-engine', 'canary'); change('#polish-mode', 'local_llm'); await settle();
  expect(writes).toHaveLength(0);
  expect(document.body.textContent).not.toMatch(/trial ended|days left/i);
});
test("gain and polish autosaves preserve queued values", async () => {
  saveGate = deferred(); change('#auto-gain', false); await settle();
  change('#polish-mode', 'local_llm'); saveGate.resolve(); await settle();
  expect(backend.auto_gain).toBe(false); expect(backend.polish_mode).toBe('local_llm');
});
test("account failure can be retried and a newer event wins the query", async () => {
  ipc.invoke.mockResolvedValueOnce(undefined).mockRejectedValueOnce('offline'); el('#storage-sign-out').click(); await settle();
  expect(el('#account-note').hidden).toBe(false);
  expect(el('#account-note').textContent).toContain('offline');
  const reply = deferred(); ipc.invoke.mockReturnValueOnce(reply.promise);
  el('#account-retry').click(); await settle();
  (events['auth-state-changed'] as Function)({payload: {authenticated:false, user:null, entitlement:null}});
  reply.resolve({authenticated:true, user:{email:'old'}, entitlement:{status:'pro'}} as never); await settle();
  expect(el('#account-plan').textContent).toBe('Signed out');
  expect(el('#account-note').hidden).toBe(true);
});
test("unrelated model events requery and do not mark the selected model ready", async () => {
  models = []; events['model-download-done'](); await settle();
  models[0].resolve({status:'downloading'}); await settle();
  expect(el('#engine-download').disabled).toBe(true);
  expect(el('#engine-hint').textContent).toContain('Downloading');
});
test("updates only install after explicit click and recover from rejection", async () => {
  (events['update-status'] as Function)({payload: {status:'available', version:'1.2', body:'Fixes', error:null}});
  expect(el('#update-install').hidden).toBe(false);
  expect(ipc.invoke.mock.calls.some(([name]) => name === 'install_update')).toBe(false);
  ipc.invoke.mockRejectedValueOnce('busy'); el('#update-install').click(); await settle();
  expect(el('#update-state').textContent).toContain('busy');
  expect(el('#update-check').disabled).toBe(false);
});
test("a look for updates without internet says so and not that an update failed", () => {
  (events['update-status'] as Function)({payload: {status:'look_failed', version:null, body:null, error:'error sending request'}});
  expect(el('#update-state').textContent).toBe('Keebye could not look for updates. It tries again later.');
  expect([el('#update-install').hidden, el('#update-download').hidden, el('#update-check').disabled]).toEqual([true, true, false]);
});
test("Settings carries a mark in the sidebar for as long as an update waits", async () => {
  const show = (status: string, version: string | null) => (events['update-status'] as Function)({payload: {status, version, body:null, error:null}});
  const tab = el('#tab-settings'), mark = el('#update-mark'), usual = tab.dataset.hover;
  for (const status of ['idle', 'checking', 'up_to_date', 'look_failed', 'by_hand']) {
    show(status, null);
    expect(mark.hidden, status).toBe(true);
  }
  // It stays through a look that the person asks for, the download, and an install that failed.
  for (const status of ['available', 'checking', 'installing', 'error']) {
    show(status, '0.3.1');
    expect(mark.hidden, status).toBe(false);
  }
  // VoiceOver reads it with the name of the page, and nothing is written on the mark.
  expect([tab.getAttribute('aria-label'), tab.getAttribute('aria-describedby'), mark.getAttribute('aria-label'), mark.textContent]).toEqual(['Settings', 'update-mark', 'Version 0.3.1 is available', '']);
  expect(tab.dataset.hover).toBe('Version 0.3.1 is available under App updates');
  el('#sidebar-toggle').click();
  expect(tab.dataset.hover).toBe('Settings. Version 0.3.1 is available under App updates');
  show('installed', '0.3.1');
  expect([mark.hidden, tab.dataset.hover]).toEqual([true, `Settings. ${usual}`]);
  expect(mark.hasAttribute('aria-label')).toBe(false);
  el('#sidebar-toggle').click();
  expect(tab.dataset.hover).toBe(usual);
  // Home says nothing about it.
  show('available', '0.3.1');
  expect(el('#panel-home').textContent).not.toMatch(/0\.3\.1|update/i);
});
test("the update in the menu leads to the button that installs it", async () => {
  const answer = ipc.invoke.getMockImplementation()!;
  let asked = false;
  ipc.invoke.mockImplementation(async (command, args) => {
    if (command !== 'update_asked') return answer(command, args);
    const now = asked; asked = false; return now;
  });
  (events['update-status'] as Function)({payload: {status:'available', version:'0.3.1', body:null, error:null}});
  events['update-open'](); await settle();
  expect(el('#panel-home').hidden).toBe(false);
  asked = true; events['update-open'](); await settle();
  expect([el('#panel-home').hidden, el('#panel-settings').hidden, document.activeElement?.id]).toEqual([true, false, 'update-install']);
  // While it is being installed there is no button, only the line about it.
  el('#tab-home').click();
  (events['update-status'] as Function)({payload: {status:'installing', version:'0.3.1', body:null, error:null}});
  asked = true; events['update-open'](); await settle();
  expect([el('#panel-settings').hidden, document.activeElement?.id]).toEqual([false, 'update-state']);
});
test("an update that has to wait says only what for, and can be tried again", async () => {
  (events['update-status'] as Function)({payload: {status:'available', version:'1.2', body:'Fixes', error:null}});
  const busy = 'Keebye is still busy. Finish your dictation or wait a moment, then choose Install update again.';
  // The sentence is the one that Rust sends.
  expect(readFileSync('src-tauri/src/updater.rs', 'utf8')).toContain(`"${busy}"`);
  ipc.invoke.mockRejectedValueOnce(busy); el('#update-install').click(); await settle();
  expect(el('#update-state').textContent).toBe(busy);
  expect([el('#update-install').hidden, el('#update-install').disabled]).toEqual([false, false]);
  // The bridge can fail on a look too.
  ipc.invoke.mockRejectedValueOnce(new TypeError('no bridge')); el('#update-check').click(); await settle();
  expect(el('#update-state').textContent).toBe('Keebye could not look for updates. Keebye could not connect to the app. Reopen this window to retry.');
});
test("an update that has to wait after its download says what for", () => {
  const show = (status: string, error: string | null) =>
    (events['update-status'] as Function)({payload: {status, version:'1.2', body:null, error}});
  show('installing', null);
  const reason = 'A terminal is still running, and Keebye closes to install the update. Close your terminals first.';
  show('available', reason);
  expect(el('#update-state').textContent).toBe(reason);
  expect([el('#update-install').hidden, el('#update-install').disabled]).toEqual([false, false]);
  show('available', null);
  expect(el('#update-state').textContent).toContain('Version 1.2 is available.');
});
test("Windows says before and during an update that Keebye closes", () => {
  const show = (status: string) => {
    (events['update-status'] as Function)({payload: {status, version:'1.2', body:null, error:null}});
    return el('#update-state').textContent;
  };
  expect(show('available')).toBe('Version 1.2 is available. Install when you have finished dictating.');
  expect(show('installing')).toBe('Installing update…');
  const agent = vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Windows NT 10.0; Win64; x64");
  try {
    for (const status of ['available', 'installing']) expect(show(status)).toContain('Keebye closes');
  } finally { agent.mockRestore(); }
});
test("an update that has to be installed by hand leads to the download page", async () => {
  const show = (status: string) =>
    (events['update-status'] as Function)({payload: {status, version:null, body:null, error:'windows-x86_64 was not found'}});
  show('error');
  expect(el('#update-download').hidden).toBe(true);
  show('by_hand');
  expect(el('#update-state').textContent).toBe('Updates for Windows are installed by hand. Download the latest version from keebye.com.');
  expect(el('#update-install').hidden).toBe(true);
  expect(el('#update-check').disabled).toBe(false);
  expect(el('#update-download').hidden).toBe(false);
  ipc.invoke.mockResolvedValueOnce(undefined); el('#update-download').click(); await settle();
  expect(ipc.invoke).toHaveBeenLastCalledWith('auth_open_site', { path: '/#download' });
  ipc.invoke.mockRejectedValueOnce('no browser'); el('#update-download').click(); await settle();
  expect(el('#status').textContent).toContain('Could not open the download page');
  show('checking');
  expect(el('#update-download').hidden).toBe(true);
});
test("bridge exceptions are actionable in account, permission and updater failures", async () => {
  const failure = new TypeError("Cannot read properties of undefined (reading 'transformCallback')");
  ipc.invoke.mockRejectedValue(failure);
  el('#account-retry').click(); el('#permissions-retry').click(); el('#update-check').click();
  await settle();
  for (const selector of ['#account-note', '#permissions-status', '#update-state']) {
    expect(el(selector).textContent).toContain('Reopen this window');
    expect(el(selector).textContent).not.toMatch(/TypeError|transformCallback/);
  }
});
test("permission query failure does not break settings edits", async () => {
  ipc.invoke.mockRejectedValueOnce('Permission service unavailable'); el('#permissions-retry').click(); await settle();
  expect(el('#permissions-status').textContent).toContain('Check again');
  change('#auto-gain', false); await settle(); expect(backend.auto_gain).toBe(false);
});
test("downgrade preserves premium preferences and explains execution fallback", async () => {
  change('#stt-engine','canary'); change('#polish-mode','local_llm'); await settle();
  (events['auth-state-changed'] as Function)({payload:{authenticated:true,user:null,entitlement:{status:'free'},capabilities:{canary:false,localLlm:false}}});
  await settle();
  expect(backend.stt_engine).toBe('canary');expect(backend.polish_mode).toBe('local_llm');
  expect(el('#premium-hint').textContent).toContain('preferences are kept');
  expect(el('#engine-download').hidden).toBe(true);
});
function mockPolish(initial: string) {
  const model = vi.fn(async () => ({ status: "ready" }));
  const engine = vi.fn(async () => initial);
  const start = vi.fn(async (_args: unknown) => {});
  const original = ipc.invoke.getMockImplementation()!;
  ipc.invoke.mockImplementation((command, args) => {
    if (command === "llm_model_status") return model();
    if (command === "llm_polish_status") return engine();
    if (command === "start_llm_download") return start(args);
    return original(command, args);
  });
  return { model, engine, start };
}

test("the progress of the polish download is a sentence of its own", async () => {
  const { model } = mockPolish("off");
  model.mockResolvedValue({ status: "downloading", pct: 12 } as { status: string });
  change("#polish-mode", "local_llm"); await settle();
  expect(el("#polish-status").textContent).toBe("Downloading polish model… 12%. You can keep dictating with standard cleanup.");
});

test("installed polish can retry a failed load once without a new download or restart", async () => {
  const { engine, start } = mockPolish("failed");
  change("#polish-mode", "local_llm"); await settle();
  const button = el("#polish-download");
  expect(button.hidden).toBe(false);
  expect(button.textContent).toBe("Retry loading");
  expect(el("#polish-status").textContent).toMatch(/standard cleanup/i);
  expect(el("#polish-status").textContent).not.toMatch(/restart|download/i);
  expect(start).not.toHaveBeenCalled();
  const gate = deferred();
  start.mockReturnValueOnce(gate.promise);
  button.click(); button.click();
  expect(button.disabled).toBe(true);
  events["llm-polish-changed"](); await settle();
  button.click();
  expect(start).toHaveBeenCalledTimes(1);
  expect(start).toHaveBeenCalledWith({ loadOnly: true });
  engine.mockResolvedValue("loading");
  gate.resolve(); await settle();
  expect(button.hidden).toBe(true);
  expect(el("#polish-status").textContent).toMatch(/loading.*standard cleanup/i);
  const reads = engine.mock.calls.length;
  await vi.advanceTimersByTimeAsync(12_000);
  expect(engine).toHaveBeenCalledTimes(reads);
  engine.mockResolvedValue("ready");
  events["llm-polish-changed"](); await settle();
  expect(el("#polish-status").textContent).toBe("AI polish ready.");
  expect(writes).toHaveLength(1);
});

test("installed but inactive polish makes no next-dictation promise, and unrelated settings keep the download hidden", async () => {
  const { engine, start } = mockPolish("off");
  change("#polish-mode", "local_llm"); await settle();
  expect(el("#polish-status").textContent).toMatch(/installed.*standard cleanup/i);
  expect(el("#polish-status").textContent).not.toMatch(/next dictation|ready/i);
  backend.history_enabled = false;
  events["settings-changed"](); await settle();
  expect(el("#polish-download").hidden).toBe(true);
  expect(engine).toHaveBeenCalledTimes(1);
  el("#polish-download").click();
  expect(start).not.toHaveBeenCalled();
});

test("a missing polish model restores explicit download after a failed load", async () => {
  const { model, engine, start } = mockPolish("failed");
  change("#polish-mode", "local_llm"); await settle();
  const button = el("#polish-download");
  expect(button.textContent).toBe("Retry loading");
  model.mockResolvedValue({ status: "error" });
  (events["model-status"] as Function)({ payload: { model: "local_llm" } }); await settle();
  expect(button.textContent).toMatch(/^Download polish model.*1.28 GB/);
  expect(button.disabled).toBe(false);
  model.mockResolvedValue({ status: "downloading" });
  button.click(); await settle();
  expect(start).toHaveBeenCalledWith(undefined);
  expect(button.disabled).toBe(true);
  engine.mockResolvedValue("ready");
  model.mockResolvedValue({ status: "ready" });
  (events["model-download-done"] as Function)({ payload: { model: "local_llm" } });
  events["llm-polish-changed"](); await settle();
  expect(button.hidden).toBe(true);
  expect(model).toHaveBeenCalledTimes(4);
  expect(engine).toHaveBeenCalledTimes(2);
});

test("a polish status read failure can be rechecked without downloading", async () => {
  const { engine, start } = mockPolish("ready");
  engine.mockRejectedValueOnce("Status unavailable");
  change("#polish-mode", "local_llm"); await settle();
  const button = el("#polish-download");
  expect(button.hidden).toBe(false);
  expect(button.textContent).toBe("Check again");
  button.click(); await settle();
  expect(start).not.toHaveBeenCalled();
  expect(el("#polish-status").textContent).toBe("AI polish ready.");
});

test("starting a polish retry keeps keyboard focus on a visible control", async () => {
  const { engine } = mockPolish("failed");
  change("#polish-mode", "local_llm"); await settle();
  const retry = el("#polish-download");
  engine.mockResolvedValue("loading");
  retry.focus();
  retry.click(); await settle();
  expect(retry.hidden).toBe(true);
  expect(document.activeElement).toBe(el("#polish-mode"));
  el("#auto-gain").focus();
  engine.mockResolvedValue("ready");
  events["llm-polish-changed"](); await settle();
  expect(document.activeElement).toBe(el("#auto-gain"));
});

test("unrelated autosaves leave a ready polish model alone", async () => {
  const { engine, model } = mockPolish("ready");
  change("#polish-mode", "local_llm"); await settle();
  change("#auto-gain", false); await settle();
  change("#history-enabled", false); await settle();
  expect(engine).toHaveBeenCalledTimes(1);
  expect(model).toHaveBeenCalledTimes(1);
  expect(el("#polish-status").textContent).toBe("AI polish ready.");
});

test("a stale readiness answer cannot override a newer failure or standard cleanup selection", async () => {
  const { engine, start } = mockPolish("failed");
  const old = deferred<string>();
  engine.mockReturnValueOnce(old.promise);
  change("#polish-mode", "local_llm"); await settle();
  events["llm-polish-changed"](); await settle();
  old.resolve("ready"); await settle();
  expect(el("#polish-download").textContent).toBe("Retry loading");
  const next = deferred<string>();
  engine.mockReturnValueOnce(next.promise);
  events["llm-polish-changed"](); await settle();
  backend.polish_mode = "rule_based";
  events["settings-changed"](); await settle();
  next.resolve("failed"); await settle();
  expect(el("#polish-status").textContent).toBe("Standard cleanup · Free");
  expect(el("#polish-download").hidden).toBe(true);
  el("#polish-download").click();
  expect(start).not.toHaveBeenCalled();
});

test("a queued polish opt-in rechecks access before saving", async () => {
  const { model, start } = mockPolish("ready");
  saveGate = deferred();
  change("#auto-gain", false); await settle();
  change("#polish-mode", "local_llm");
  (events["auth-state-changed"] as Function)({ payload: {
    authenticated: true, premium_verification_required: true,
    capabilities: { canary: true, localLlm: true }
  } });
  saveGate.resolve(); await settle();
  expect(backend.polish_mode).toBe("rule_based");
  expect(writes).toHaveLength(1);
  expect(el('#polish-mode option[value="local_llm"]').disabled).toBe(true);
  expect(model).not.toHaveBeenCalled();
  expect(start).not.toHaveBeenCalled();
});

test("signing out while retrying polish ignores a late command rejection", async () => {
  const { start } = mockPolish("failed");
  change("#polish-mode", "local_llm"); await settle();
  const gate = deferred();
  start.mockReturnValueOnce(gate.promise);
  el("#polish-download").click();
  (events["auth-state-changed"] as Function)({ payload: { authenticated: false } });
  expect(el("#polish-download").hidden).toBe(true);
  gate.reject("Late failure"); await settle();
  expect(el("#polish-status").textContent).toBe("Standard cleanup · Free");
  expect(el("#polish-download").hidden).toBe(true);
  expect(backend.polish_mode).toBe("local_llm");
});

test("a polish file disappearing during a retry requires separate download consent", async () => {
  const { start, model } = mockPolish("failed");
  change("#polish-mode", "local_llm"); await settle();
  model.mockResolvedValue({ status: "error" });
  start.mockRejectedValueOnce("Model no longer installed.");
  el("#polish-download").click(); await settle();
  expect(start).toHaveBeenCalledTimes(1);
  expect(start).toHaveBeenCalledWith({ loadOnly: true });
  expect(el("#polish-download").textContent).toMatch(/^Download polish model/);
  expect(el("#polish-download").disabled).toBe(false);
  expect(el("#polish-status").textContent).toContain("no longer installed");
});

test("polish download is explicit, Pro-only and errors are retryable", async () => {
  change('#polish-mode','local_llm'); await settle();
  expect(ipc.invoke.mock.calls.some(([name])=>name==='start_llm_download')).toBe(false);
  expect(el('#polish-download').hidden).toBe(false);
  ipc.invoke.mockRejectedValueOnce('Download unavailable'); el('#polish-download').click(); await settle();
  expect(el('#polish-status').textContent).toContain('Download unavailable');
  expect(el('#polish-download').disabled).toBe(false);
  (events['auth-state-changed'] as Function)({payload:{authenticated:true,user:null,entitlement:{status:'free'},capabilities:{canary:false,localLlm:false}}});
  expect(el('#polish-download').hidden).toBe(true);
});
test("polish readiness follows its own query and late replies cannot undo downgrade", async () => {
  change('#polish-mode','local_llm'); await settle();
  const original=ipc.invoke.getMockImplementation()!;
  const reply=deferred<{status:string; pct?:number}>();
  ipc.invoke.mockImplementation((command,args)=>command==='llm_model_status'?reply.promise:original(command,args));
  events['model-progress'](); await settle();
  (events['auth-state-changed'] as Function)({payload:{authenticated:true,user:null,entitlement:{status:'free'},capabilities:{canary:false,localLlm:false}}});
  reply.resolve({status:'ready'});await settle();
  expect(el('#polish-download').hidden).toBe(true);expect(el('#polish-status').textContent).toBe('Standard cleanup · Free');
});
test("speech progress uses authoritative query percentage", async () => {
  const original=ipc.invoke.getMockImplementation()!;
  ipc.invoke.mockImplementation((command,args)=>command==='model_status'?Promise.resolve({status:'downloading',pct:42}):original(command,args));
  events['model-progress']();await settle();
  expect(el('#engine-hint').textContent).toContain('42%');expect(el('#engine-download').disabled).toBe(true);
});
test("secure-storage failures remain visible after logout and expose retry", async () => {
  (events['auth-state-changed'] as Function)({payload:{authenticated:false,user:null,entitlement:null,storage_error:'keychain clear failed'}});
  expect(el('#account-storage-error').hidden).toBe(false);
  expect(el('#account-storage-message').textContent).toContain('could not use the protected storage of this computer');
  expect(el('#storage-sign-out').textContent).toBe('Sign out');
  ipc.invoke.mockResolvedValueOnce(undefined);
  el('#storage-sign-out').click();await settle();
  expect(ipc.invoke).toHaveBeenCalledWith('auth_logout');
  expect(el('#account-storage-error').hidden).toBe(true);
});
test("secure-storage save failure does not falsely claim persistent sign-in", () => {
  (events['auth-state-changed'] as Function)({payload:{authenticated:true,user:null,entitlement:null,storage_error:'keychain write failed'}});
  expect(el('#account-storage-message').textContent).toContain('could not use the protected storage of this computer');
  expect(el('#account-storage-message').textContent).toContain('may have to sign in again after a restart');
});

test("storage failures reveal Account without labeling an unknown operation", () => {
  (events['auth-state-changed'] as Function)({payload:{authenticated:false,user:null,entitlement:null,storage_error:'storage unavailable'}});
  expect(el('#panel-account').hidden).toBe(false);
  expect(el('#account-storage-message').textContent).not.toContain('could not remove');
  el('#tab-settings').click();
  (events['auth-state-changed'] as Function)({payload:{authenticated:false,user:null,entitlement:null,storage_error:'storage unavailable'}});
  expect(el('#panel-settings').hidden).toBe(false);
});
test("settings CAS sends fresh baseline and preserves draft after concurrent conflict", async () => {
  const baseline=structuredClone(backend);
  const original=ipc.invoke.getMockImplementation()!;
  ipc.invoke.mockImplementation(async (command,args)=>{
    if(command==='set_settings') {
      expect(args.expected).toEqual(baseline);
      expect(args.expected.dictionary).toEqual([]);
      expect(args.new.dictionary).toEqual([['a','A']]);
      backend={...backend,hotkey:'LeftOption',dictionary:[['external','External']]};
      throw 'Settings conflict: settings changed in another window. Reload and retry your changes.';
    }
    return original(command,args);
  });
  draft();el('#dict-add').click();await settle();
  expect(el('#dict-from').value).toBe(' a ');expect(el('#dict-to').value).toBe(' A ');
  expect(el('#dict-body').textContent).toContain('external');
  expect(document.querySelector<HTMLInputElement>('input[name="hotkey"]:checked')?.value).toBe('LeftOption');
  expect(el('#status').textContent).toContain('Settings changed elsewhere. Try again.');
  expect(ipc.invoke.mock.calls.filter(([command])=>command==='set_settings')).toHaveLength(1);
});

test("a local preview cannot check for or install a production update", () => {
  (events['update-status'] as Function)({payload: {status:'preview', version:null, body:null, error:null}});
  expect(el('#update-state').textContent).toContain('Preview build');
  expect(el('#update-check').hidden).toBe(true);
  expect(el('#update-check').disabled).toBe(true);
  expect(el('#update-install').hidden).toBe(true);
  expect(el('#update-install').disabled).toBe(true);
});

test("update status failures show recovery without native diagnostic paths", async () => {
  (events['update-status'] as Function)({payload: {status:'error', version:null, body:null, error:'StartingBinary current_exe contains symlink /private/test/app'}});
  expect(el('#update-state').textContent).toBe('Could not update Keebye. Check again to retry.');
  expect(el('#update-check').disabled).toBe(false);
  expect(el('#update-install').hidden).toBe(true);
});

test('sidebar supports vertical arrows and keeps context aligned with the active panel', () => {
  expect(document.querySelector('[role="tablist"]')?.getAttribute('aria-orientation')).toBe('vertical');
  el('#tab-integrations').dispatchEvent(new KeyboardEvent('keydown', {key:'ArrowDown'}));
  expect(document.activeElement?.id).toBe('tab-settings');
  expect(el('#context-title').textContent).toBe('Settings');
  expect(el('#panel-settings').hidden).toBe(false);
  el('#tab-settings').dispatchEvent(new KeyboardEvent('keydown', {key:'ArrowUp'}));
  expect(document.activeElement?.id).toBe('tab-integrations');
  expect(el('#context-title').textContent).toBe('Integrations');
  expect(document.querySelectorAll('[role="tabpanel"]:not([hidden])')).toHaveLength(1);
});

function snippetDraft(phrase: string, text: string) {
  el('#snippet-trigger').value = phrase; el('#snippet-expansion').value = text;
}
function submitSnippet() { el('#snippet-form').dispatchEvent(new Event('submit', { bubbles: true, cancelable: true })); }
async function showSnippets(entries: [string, string][]) {
  backend.voice_snippets = entries; change('#history-enabled', false); await settle(); writes = [];
}
test('snippets add literal multiline text, edit and delete independently of dictionary', async () => {
  backend.dictionary = [['name', 'Name']];
  snippetDraft('my sign off', '  Best wishes,\nName\n'); submitSnippet(); await settle();
  expect(backend.voice_snippets).toEqual([['my sign off', '  Best wishes,\nName\n']]);
  expect(el('#snippet-status').textContent).toBe('Saved'); expect(el('#snippet-expansion').value).toBe('');
  el('#snippet-list button').click(); snippetDraft('my signature', '<b>Name</b>\n$(literal)'); submitSnippet(); await settle();
  expect(backend.voice_snippets).toEqual([['my signature', '<b>Name</b>\n$(literal)']]);
  expect(el('#snippet-list').querySelector('b')).toBeNull();
  el('#snippet-list button:last-child').click(); await settle();
  expect(backend.voice_snippets).toEqual([]); expect(backend.dictionary).toEqual([['name', 'Name']]);
});
test('snippet normalized duplicates fail while internal punctuation remains significant', async () => {
  await showSnippets([['Hello world', 'original']]);
  snippetDraft('  HELLO   world?!…  ', 'duplicate'); submitSnippet(); await settle();
  expect(writes).toHaveLength(0); expect(el('#snippet-status').textContent).toContain('already exists');
  expect(el('#snippet-expansion').value).toBe('duplicate');
  snippetDraft('Hello, world', 'distinct'); submitSnippet(); await settle(); expect(backend.voice_snippets).toHaveLength(2);
});
test('snippet save failure retains editing draft and supports retry through the queue', async () => {
  await showSnippets([['sign off', 'original']]); el('#snippet-list button').click();
  saveGate = deferred(); snippetDraft('sign off', 'edited\ntext'); submitSnippet(); await settle();
  expect(el('#snippet-status').textContent).toBe('Saving…'); expect(el('#snippet-save').disabled).toBe(true);
  saveGate.reject(Error('disk full')); await settle(); saveGate = undefined;
  expect(el('#snippet-expansion').value).toBe('edited\ntext'); expect(backend.voice_snippets[0][1]).toBe('original');
  expect(el('#snippet-status').textContent).toContain('Could not save'); expect(el('#snippet-save').disabled).toBe(false);
  submitSnippet(); await settle(); expect(backend.voice_snippets[0][1]).toBe('edited\ntext');
});
test('snippet conflicts retain drafts and do not overwrite a changed tuple on retry', async () => {
  await showSnippets([['sign off', 'original']]); el('#snippet-list button').click();
  saveGate = deferred(); snippetDraft('sign off', 'my draft'); submitSnippet(); await settle();
  backend.voice_snippets = [['sign off', 'external']]; saveGate.reject(Error('Settings conflict')); await settle(); saveGate = undefined;
  expect(el('#snippet-expansion').value).toBe('my draft');
  submitSnippet(); await settle(); expect(backend.voice_snippets).toEqual([['sign off', 'external']]);
  expect(el('#snippet-status').textContent).toContain('changed elsewhere');
});
test('snippet edits capture values while other settings are queued, and keep continued typing', async () => {
  saveGate = deferred(); change('#auto-gain', false); await settle();
  snippetDraft('phrase', 'captured'); submitSnippet(); snippetDraft('next phrase', 'new draft');
  saveGate.resolve(); await settle();
  expect(backend.voice_snippets).toEqual([['phrase', 'captured']]); expect(backend.auto_gain).toBe(false);
  expect(el('#snippet-trigger').value).toBe('next phrase'); expect(el('#snippet-expansion').value).toBe('new draft');
});
test('legacy settings missing snippets remain editable without losing other fields', async () => {
  delete (backend as Partial<Settings>).voice_snippets;
  snippetDraft('phrase', 'text'); submitSnippet(); await settle();
  expect(backend.voice_snippets).toEqual([['phrase', 'text']]); expect(backend.per_app_enhancement).toEqual({'app.test':true});
});
test('failed snippet fresh read retains draft and can retry', async () => {
  readGate = deferred<Settings>(); snippetDraft('phrase', 'text'); submitSnippet(); await settle();
  readGate.reject(Error('unavailable')); await settle(); readGate = undefined;
  expect(writes).toHaveLength(0); expect(el('#snippet-trigger').value).toBe('phrase');
  submitSnippet(); await settle(); expect(backend.voice_snippets).toEqual([['phrase', 'text']]);
});

test('saving an unchanged snippet is successful without a redundant settings write', async () => {
  await showSnippets([['phrase','text']]); el('#snippet-list button').click(); submitSnippet(); await settle();
  expect(writes).toHaveLength(0); expect(el('#snippet-status').textContent).toBe('Saved');
});
test('snippet deletion failure retains saved row and allows retry', async () => {
  await showSnippets([['phrase','text']]); saveGate = deferred();
  el('#snippet-list button:last-child').click(); await settle(); saveGate.reject(Error('disk full')); await settle(); saveGate = undefined;
  expect(el('#snippet-list').textContent).toContain('phrase');
  el('#snippet-list button:last-child').click(); await settle(); expect(backend.voice_snippets).toEqual([]);
});

test.each(['phrase', '  PHRASE?!… '])('pending add keeps continued snippet typing editable for %s', async continuedPhrase => {
  saveGate = deferred(); snippetDraft('phrase', 'first version'); submitSnippet(); await settle();
  snippetDraft(continuedPhrase, 'latest\nversion');
  saveGate.resolve(); await settle(); saveGate = undefined;
  expect(backend.voice_snippets).toEqual([['phrase', 'first version']]);
  expect(el('#snippet-save').textContent).toBe('Save snippet');
  expect(el('#snippet-expansion').value).toBe('latest\nversion');
  submitSnippet(); await settle();
  expect(backend.voice_snippets).toEqual([[continuedPhrase, 'latest\nversion']]);
  expect(el('#snippet-status').textContent).toBe('Saved');
});
test('deleting the snippet being edited keeps its draft as a new one', async () => {
  await showSnippets([['one', '1'], ['two', '2']]);
  el('#snippet-list button[aria-label="Edit snippet two"]').click();
  snippetDraft('two', 'second');
  el('#snippet-list button[aria-label="Delete snippet two"]').click(); await settle();
  expect(backend.voice_snippets).toEqual([['one', '1']]);
  expect(el('#snippet-expansion').value).toBe('second');
  submitSnippet(); await settle();
  expect(backend.voice_snippets).toEqual([['one', '1'], ['two', 'second']]);
});

test('pending add with a different snippet trigger keeps the continued draft as an addition', async () => {
  saveGate = deferred(); snippetDraft('phrase', 'first version'); submitSnippet(); await settle();
  snippetDraft('new phrase', 'new text'); saveGate.resolve(); await settle(); saveGate = undefined;
  expect(el('#snippet-save').textContent).toBe('Add snippet'); submitSnippet(); await settle();
  expect(backend.voice_snippets).toEqual([['phrase','first version'], ['new phrase','new text']]);
});


test('Vocabulary navigation preserves both unsaved editor drafts', async () => {
  el('#tab-dictionary').click(); el('#dict-from').value = 'heard'; el('#dict-to').value = 'written';
  snippetDraft('phrase', 'draft text'); el('#tab-account').click(); el('#tab-dictionary').click();
  expect(el('#dict-from').value).toBe('heard'); expect(el('#dict-to').value).toBe('written');
  expect(el('#snippet-expansion').value).toBe('draft text'); expect(writes).toHaveLength(0);
});
test('Account says what one has, and compares no plans', () => {
  expect(document.querySelector('#panel-account ul')).toBeNull();
  expect(el('#panel-account').textContent).not.toMatch(/In every plan|With your Pro|Pro adds/);
});
test('permission rows show granted states, needed actions and query recovery', async () => {
  expect(el('#permission-mic-state').textContent).toBe('Granted'); expect(el('#permission-mic-state').dataset.state).toBe('granted'); expect(el('#permission-mic').hidden).toBe(true);
  const previous = ipc.invoke.getMockImplementation()!;
  ipc.invoke.mockImplementation((cmd, args) => cmd === 'permissions_status' ? Promise.resolve({microphone:false,accessibility:true}) : previous(cmd,args));
  el('#permissions-retry').click(); await settle();
  expect(el('#permission-mic-state').textContent).toBe('Needed'); expect(el('#permission-mic-state').dataset.state).toBe('needed'); expect(el('#permission-mic').hidden).toBe(false);
  expect(el('#permission-ax').hidden).toBe(true);
  ipc.invoke.mockImplementation((cmd, args) => cmd === 'permissions_status' ? Promise.reject('offline') : previous(cmd,args));
  el('#permissions-retry').click(); await settle();
  expect(el('#permission-ax-state').textContent).toBe('Unknown'); expect(el('#permission-ax-state').dataset.state).toBe('unknown'); expect(el('#permissions-status').textContent).toContain('Check again');
});


test('a failed insertion check never becomes a Mac grant', async () => {
  const previous = ipc.invoke.getMockImplementation()!;
  ipc.invoke.mockImplementation((cmd, args) => cmd === 'insertion_access' ? Promise.reject('interrupted') : previous(cmd,args));
  el('#permissions-retry').click(); await settle();
  expect(el('#permission-ax-state').textContent).toBe('Unknown');
  expect(el('#permissions-status').textContent).toContain('Check again');
});

test('a missing Accessibility grant names the running app and the correct Mac pane', async () => {
  const previous = ipc.invoke.getMockImplementation()!;
  ipc.invoke.mockImplementation((cmd, args) => cmd === 'permissions_status'
    ? Promise.resolve({microphone:true, accessibility:false}) : previous(cmd,args));
  el('#permissions-retry').click(); await settle();
  expect(el('#permissions-status').textContent).toContain('Keebye Dev');
  expect(el('#permissions-status').textContent).toContain('System & App Protection Override');
  expect(el('#permission-ax').textContent).toBe('Allow Accessibility');
  expect(ipc.invoke).not.toHaveBeenCalledWith('request_accessibility');
});

test('partial Mac access is actionable even when basic Accessibility is granted', async () => {
  const previous = ipc.invoke.getMockImplementation()!;
  let scope = 'selected';
  ipc.invoke.mockImplementation((cmd, args) => cmd === 'insertion_access' ? Promise.resolve(scope) : previous(cmd,args));
  el('#permissions-retry').click(); await settle();
  expect(el('#permission-ax-state').textContent).toBe('Selected apps');
  expect(el('#permission-ax').hidden).toBe(false);
  expect(el('#permissions-status').textContent).toContain('destination app');
  scope = 'blocked';
  el('#permissions-retry').click(); await settle();
  expect(el('#permission-ax-state').textContent).toBe('Insertion blocked');
  expect(el('#permission-ax').textContent).toBe('Request typing access');
  expect(ipc.invoke).not.toHaveBeenCalledWith('request_accessibility', { typing: true });
  el('#permission-ax').click(); await settle();
  expect(ipc.invoke).toHaveBeenCalledWith('request_accessibility', { typing: true });
  scope = 'granted';
  el('#permissions-retry').click(); await settle();
  expect(el('#permission-ax-state').textContent).toBe('Granted');
  expect(el('#permission-ax').hidden).toBe(true);
});

test('custom hotkey controls are wired before the first settings render', () => {
  expect(el('#custom-hotkey-record')).not.toBeNull();
  expect(el('#custom-hotkey-value').textContent).toBe('No custom shortcut');
  expect(el('#status').textContent).not.toContain('failed to load');
});
test('shared hotkey status ignores custom identifiers and stale presets', async () => {
  const sharedListener = ipc.listen.mock.calls.find(([name]) => name === 'hotkey-armed')![1];
  change('input[value="LeftCmd"]', true); await settle();
  const previous = el('#status').textContent;
  sharedListener({payload:{requested:'Custom:Ctrl+Shift+KeyK', armed:null}});
  expect(el('#status').textContent).toBe(previous);
  sharedListener({payload:{requested:'RightCmd', armed:null}});
  expect(el('#status').textContent).toBe(previous);
  sharedListener({payload:{requested:'LeftCmd', armed:null}});
  expect(el('#status').textContent).toContain('Couldn’t activate Left ⌘');
});


test('a shortcut warning goes away once that shortcut works, and never clears another error', async () => {
  const armed = ipc.listen.mock.calls.find(([name]) => name === 'hotkey-armed')![1];
  change('input[value="LeftCmd"]', true); await settle();
  armed({payload:{requested:'LeftCmd', armed:null}});
  expect(el('#status').textContent).toContain('Couldn’t activate Left ⌘');
  armed({payload:{requested:'LeftCmd', armed:'LeftCmd'}});
  expect(el('#status').textContent).toBe('');
  armed({payload:{requested:'LeftCmd', armed:null}});
  el('#dict-from').value = 'only one side';
  el('#dict-add').click();
  expect(el('#status').textContent).toContain('Enter both spellings');
  armed({payload:{requested:'LeftCmd', armed:'LeftCmd'}});
  expect(el('#status').textContent).toContain('Enter both spellings');
});

test('expired Pro verification has an online recovery action without an upgrade prompt', async () => {
  const expired = {authenticated:true, user:null, entitlement:{status:'pro'}, capabilities:{canary:false,localLlm:false}, premium_verification_required:true, premium_valid_until_ms:1};
  (events['auth-state-changed'] as Function)({payload:expired});
  expect(el('#account-until').textContent).toBe('Check needed');
  expect(el('#sidebar-plan').textContent).toBe('Pro, check needed');
  // The sentence needs the whole line. The badge would stand on its last word.
  expect([el('#sidebar-plan').hidden, el('#sidebar-pro').hidden]).toEqual([false, true]);
  expect(el('#account-retry').hidden).toBe(false);
  expect(el('#account-retry').textContent).toBe('Check now');
  expect(el('#upgrade').hidden).toBe(true); expect(el('#speech-upgrade').hidden).toBe(true);
  expect(el('#stt-engine option[value="canary"]').disabled).toBe(true);
  el('#account-retry').click(); await settle(); expect(ipc.invoke).toHaveBeenCalledWith('account_plan_refresh');
  expect(el('#account-until').textContent).toBe('Check needed');
  (events['auth-state-changed'] as Function)({payload:{...expired, premium_verification_required:false, capabilities:{canary:true,localLlm:true}}});
  expect(el('#account-plan').textContent).toBe('Pro'); expect(el('#sidebar-plan').textContent).toBe('Pro plan');
  expect([el('#sidebar-plan').hidden, el('#sidebar-pro').hidden]).toEqual([true, false]);
  expect(el('#account-until').textContent).toBe('Active'); expect(el('#account-retry').hidden).toBe(true);
  expect(el('#stt-engine option[value="canary"]').disabled).toBe(false);
});

test("Run tasks on offers only installed agents and says what Automatic uses", async () => {
  // An older backend without tasks_agents: every choice stays open, defaults apply.
  expect(el("#task-agent").value).toBe("auto");
  expect([...document.querySelectorAll<HTMLOptionElement>("#task-agent option")].map(option => option.disabled)).toEqual([false, false, false]);
  expect(el("#mic-idle-release").checked).toBe(true);
  expect(el("#mic-idle-release-hint").textContent).toContain("macOS no longer shows it as in use");

  const original = ipc.invoke.getMockImplementation()!;
  let agents = { claude: true, codex: false, chosen: "auto", using: "claude" as string | null };
  ipc.invoke.mockImplementation(async (command, args) => command === "tasks_agents" ? agents : original(command, args));
  window.dispatchEvent(new Event("focus")); await settle();
  const options = [...document.querySelectorAll<HTMLOptionElement>("#task-agent option")];
  expect(options.map(option => [option.value, option.disabled, option.textContent])).toEqual([
    ["auto", false, "Automatic"], ["claude", false, "Claude Code"], ["codex", true, "Codex (not found)"],
  ]);
  expect(el("#task-agent-hint").textContent).toContain("Automatic uses Claude Code");

  change("#task-agent", "claude"); await settle();
  expect(backend.task_agent).toBe("claude");
  expect(el("#task-agent-hint").textContent).toContain("Keebye uses Claude Code");
  change("#task-agent", "codex"); await settle();
  expect(backend.task_agent).toBe("claude");
  expect(el("#task-agent").value).toBe("claude");
  change("#task-agent", "auto"); await settle();
  expect(el("#task-agent").value).toBe("auto");
  expect(backend.task_agent).toBe("auto");

  agents = { claude: false, codex: false, chosen: "claude", using: null };
  window.dispatchEvent(new Event("focus")); await settle();
  expect(el("#task-agent-hint").textContent).toBe("Keebye cannot find Claude Code or Codex. Install one of them to run a coding task on this computer.");
});

test("spoken task alerts default on and voice commands default off for settings that predate them", async () => {
  // `backend` has neither field, like a settings file written before them.
  expect(el("#task-voice-alerts").checked).toBe(true);
  expect(el("#voice-commands").checked).toBe(false);
  expect(el("#task-voice-alerts").closest(".group")?.getAttribute("aria-labelledby")).toBe("settings-factory");
  expect(el("#voice-commands").closest(".int-section")?.getAttribute("aria-labelledby")).toBe("int-agents-title");
  expect(el("#task-voice-alerts-hint").textContent).toContain("built-in voice");
  expect(el("#voice-commands-hint").textContent).toContain("never presses Return unless you turn this on");

  change("#voice-commands", true); await settle();
  expect(backend.voice_commands).toBe(true);
  expect(backend.task_voice_alerts).not.toBe(false);
  change("#task-voice-alerts", false); await settle();
  expect(backend.task_voice_alerts).toBe(false);
  expect(el("#voice-commands").checked).toBe(true);
});

test("both switches show what the backend saved", async () => {
  backend = { ...backend, task_voice_alerts: false, voice_commands: true };
  saveGate = deferred(); change("#recognition-hints", false); await settle();
  saveGate.reject("disk full"); await settle();
  expect(el("#task-voice-alerts").checked).toBe(false);
  expect(el("#voice-commands").checked).toBe(true);
});

test("project names are spelled right by default for settings that lack the switch", async () => {
  delete (backend as Partial<Settings>).recognition_hints;
  saveGate = deferred(); change("#live-preview", false); await settle();
  saveGate.reject("disk full"); await settle();
  expect(el("#recognition-hints").checked).toBe(true);
});

test("editing a dictionary rule keeps its priority and unrelated changes", async () => {
  await showDictionary([["open sky", "Sky"], ["open", "Open"]]);
  el("#dict-body [data-edit]").click();
  expect(el("#dict-from").value).toBe("open sky");
  expect(el("#dict-to").value).toBe("Sky");
  backend.hotkey = "LeftCmd";
  el("#dict-to").value = "Open Sky";
  el("#dict-add").click(); await settle();
  expect(backend.dictionary).toEqual([["open sky", "Open Sky"], ["open", "Open"]]);
  expect(backend.hotkey).toBe("LeftCmd");
  expect(el("#dict-add").textContent).toBe("Add");
});

test.each(["remove", "append"])("a duplicate dictionary %s cannot transfer an edit to another identical row", async operation => {
  await showDictionary([["same", "First"], ["same", "First"], ["other", "Other"]]);
  el("#dict-body [data-edit]").click();
  el("#dict-to").value = "Changed";
  if (operation === "remove") {
    el("#dict-body [data-remove]").click(); await settle();
  } else {
    backend.dictionary.push(["same", "First"]);
  }
  const before = structuredClone(backend.dictionary);
  const saves = writes.length;
  el("#dict-add").click(); await settle();
  expect(writes).toHaveLength(saves);
  expect(backend.dictionary).toEqual(before);
  expect(el("#dict-from").value).toBe("same");
  expect(el("#dict-to").value).toBe("Changed");
  expect(el("#dict-add").textContent).toBe("Save");
  expect(el("#dict-cancel").hidden).toBe(false);
  expect(el("#status").textContent).toContain("changed");
});

test("continuing a draft snapshots the count of its newly saved replacement", async () => {
  await showDictionary([["same", "First"], ["same", "First"], ["other", "Other"]]);
  el("#dict-body [data-edit]").click();
  el("#dict-to").value = "Changed";
  saveGate = deferred(); el("#dict-add").click(); await settle();
  el("#dict-to").value = "Further change";
  saveGate.resolve(); await settle(); saveGate = undefined;
  expect(backend.dictionary[0]).toEqual(["same", "Changed"]);
  el("#dict-add").click(); await settle();
  expect(backend.dictionary).toEqual([["same", "Further change"], ["same", "First"], ["other", "Other"]]);
});

test("an edit is saved as a new replacement when its own row is removed", async () => {
  await showDictionary([["a", "A"], ["b", "B"]]);
  el("#dict-body [data-edit]").click();
  el("#dict-to").value = "Alpha";
  el("#dict-body [data-remove]").click(); await settle();
  expect(el("#dict-add").textContent).toBe("Add");
  expect(el("#dict-to").value).toBe("Alpha");
  el("#dict-add").click(); await settle();
  expect(backend.dictionary).toEqual([["b", "B"], ["a", "Alpha"]]);
  expect(el("#dict-from").value).toBe("");
});

test("removing earlier replacements leaves an open edit on its own row", async () => {
  await showDictionary([["a", "A"], ["b", "B"], ["c", "C"], ["d", "D"]]);
  [...document.querySelectorAll<HTMLButtonElement>("#dict-body [data-edit]")][2].click();
  el("#dict-to").value = "See";
  saveGate = deferred();
  const remove = [...document.querySelectorAll<HTMLButtonElement>("#dict-body [data-remove]")];
  remove[3].click(); remove[0].click(); remove[1].click();
  await settle(); saveGate.resolve(); await settle(); saveGate = undefined;
  el("#dict-add").click(); await settle();
  expect(backend.dictionary).toEqual([["c", "See"]]);
  expect(el("#status").textContent).toBe("");
  expect(el("#dict-from").value).toBe("");
});

test("holding Return after saving a replacement does not report an error", async () => {
  await showDictionary([]);
  el("#dict-from").value = "cube control"; el("#dict-to").value = "kubectl";
  const enter = (repeat: boolean) => el("#dict-to").dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", repeat, bubbles: true }));
  enter(false); await settle();
  expect(backend.dictionary).toEqual([["cube control", "kubectl"]]);
  enter(true); await settle();
  expect(el("#status").textContent).toBe("");
});

test.each([
  ["replacement", "#dict-body [data-remove]", () => backend.dictionary.length],
  ["voice snippet", '#snippet-list button[aria-label^="Delete"]', () => backend.voice_snippets.length],
  ["app override", "#perapp-list button", () => Object.keys(backend.per_app_enhancement).length],
])("a double-click removes only the %s that was clicked", async (_name, selector, count) => {
  backend.voice_snippets = [["one", "1"], ["two", "2"], ["three", "3"]];
  backend.per_app_enhancement = { "app.one": true, "app.two": true, "app.three": false };
  await showDictionary([["a", "A"], ["b", "B"], ["c", "C"]]);
  const click = async (detail: number) => {
    document.querySelector(selector)!.dispatchEvent(new MouseEvent("click", { bubbles: true, detail }));
    await settle();
  };
  await click(1);
  expect(count()).toBe(2);
  await click(2);
  expect(count()).toBe(2);
});

test("after Remove the keyboard is on the next replacement, then on the one before, then on the empty field", async () => {
  backend.per_app_enhancement = { "app.one": true, "app.two": true };
  await showDictionary([["a", "A"], ["b", "B"], ["c", "C"]]);
  const remove = async (label: string) => {
    const button = el(`#dict-body [aria-label='Remove "${label}" → "${label.toUpperCase()}"']`);
    button.focus(); button.click(); await settle();
    return document.activeElement!.getAttribute("aria-label");
  };
  expect(await remove("b")).toBe('Remove "c" → "C"');
  // Enter that is still held down must not remove that one as well.
  const held = new KeyboardEvent("keydown", { key: "Enter", repeat: true, bubbles: true, cancelable: true });
  document.activeElement!.dispatchEvent(held);
  expect(held.defaultPrevented).toBe(true);
  expect(await remove("c")).toBe('Remove "a" → "A"');
  expect(await remove("a")).toBe(el("#dict-from").getAttribute("aria-label"));
  // The apps with their own polish setting behave the same.
  const app = el("#perapp-list [data-remove]");
  app.focus(); app.click(); await settle();
  expect(document.activeElement).toBe(el("#perapp-list [data-remove]"));
  expect(document.querySelectorAll("#perapp-list [data-remove]")).toHaveLength(1);
});

test("cancel or conflicting dictionary edits never overwrite a new rule", async () => {
  await showDictionary([["open", "Open"]]);
  el("#dict-body [data-edit]").click();
  el("#dict-to").value = "O";
  backend.dictionary = [["open", "OPEN"]];
  el("#dict-add").click(); await settle();
  expect(writes).toHaveLength(0);
  expect(el("#dict-to").value).toBe("O");
  expect(el("#status").textContent).toContain("changed");
  el("#dict-cancel").click();
  expect(el("#dict-from").value).toBe("");
  expect(el("#dict-cancel").hidden).toBe(true);
  expect(backend.dictionary).toEqual([["open", "OPEN"]]);
});

function filterDictionary(query: string) {
  el("#dict-search").value = query;
  el("#dict-search").dispatchEvent(new Event("input"));
  return [...document.querySelectorAll("#dict-body tr")].map(row => [row.children[0].textContent, row.children[1].textContent]);
}

test("Dictionary finds equivalent heard and written spellings without folding accents or technical punctuation", async () => {
  const entries: [string, string][] = [
    ["ŞTEFAN  ŢIGAN", "Ștefan"], ["novă", "E\u0301lodie"], ["d’Artagnan", "Dumas"],
    ["see plus plus", "C++"], ["see sharp", "C#"], ["node", "Node.js"],
  ];
  await showDictionary(entries);
  expect(filterDictionary(" șTEFAN\u00a0țigan  ")).toEqual([entries[0]]);
  expect(filterDictionary("élo")).toEqual([entries[1]]);
  for (const quote of ["'", "‘", "ʼ"]) expect(filterDictionary("D" + quote + "art")).toEqual([entries[2]]);
  expect(filterDictionary("c++")).toEqual([entries[3]]);
  expect(filterDictionary("C#")).toEqual([entries[4]]);
  expect(filterDictionary("node.js")).toEqual([entries[5]]);
  for (const q of ["stefan", "nova", "elodie", "nodejs", "d-art", "Ｃ++"]) expect(filterDictionary(q)).toEqual([]);
  expect(filterDictionary("")).toEqual(entries);
  expect(writes).toHaveLength(0);
});

test("filtered lookalikes retain distinct rule identities when edited and removed", async () => {
  const entries: [string, string][] = [["Şef", "A"], ["Șef", "A"], ["S\u0326ef", "A"]];
  await showDictionary(entries);
  expect(filterDictionary("s\u0326ef")).toEqual(entries);
  const action = (index: number, kind: string) => el(`#dict-body tr:nth-child(${index}) [data-${kind}]`).click();
  action(3, "edit");
  expect(el("#dict-from").value).toBe("S\u0326ef");
  el("#dict-from").value = "nou";
  el("#dict-add").click(); await settle();
  expect(backend.dictionary).toEqual([entries[0], entries[1], ["nou", "A"]]);
  expect(filterDictionary("ŞEF")).toEqual(entries.slice(0, 2));
  action(1, "remove"); await settle();
  expect(backend.dictionary).toEqual([entries[1], ["nou", "A"]]);
});

test("a slow dictionary save leaves a newer search and its keyboard focus alone", async () => {
  await showDictionary([["open", "Open"], ["nova", "Nova"]]);
  el("#tab-dictionary").click(); await settle();
  filterDictionary("open");
  draft("app", "App");
  saveGate = deferred(); el("#dict-add").click(); await settle();
  el("#dict-search").focus();
  filterDictionary("nova");
  saveGate.resolve(); await settle();
  expect(el("#dict-search").value).toBe("nova");
  expect(document.activeElement).toBe(el("#dict-search"));
  expect(el("#dict-body").children.length).toBe(1);
  expect(el("#dict-body").textContent).toContain("Nova");
  expect(el("#dict-from").value).toBe("");
  expect(backend.dictionary.at(-1)).toEqual(["app", "App"]);
  expect(writes).toHaveLength(1);
});

test("saving from the editor still reveals the saved row and focuses the next replacement", async () => {
  await showDictionary([["open", "Open"]]);
  el("#tab-dictionary").click(); await settle();
  filterDictionary("open");
  draft("app", "App");
  el("#dict-to").focus();
  el("#dict-to").dispatchEvent(new KeyboardEvent("keydown", { key: "Enter" }));
  await settle();
  expect(el("#dict-search").value).toBe("");
  expect(el("#dict-body").textContent).toContain("App");
  expect(document.activeElement).toBe(el("#dict-from"));
});

test("filtering dictionary rows preserves their identities and the add draft", async () => {
  await showDictionary([["one", "Word"], ["two", "Other"]]);
  draft("input", "Output");
  el("#dict-search").value = "OTHE";
  el("#dict-search").dispatchEvent(new Event("input"));
  expect(el("#dict-body").children.length).toBe(1);
  el("#dict-body [data-remove]").click(); await settle();
  expect(backend.dictionary).toEqual([["one", "Word"]]);
  expect(el("#dict-empty").textContent).toContain("No matching");
  expect(el("#dict-from").value).toBe("input");
});

test("a settings event updates the first correction before the Dictionary tab is opened", async () => {
  await showDictionary([]);
  expect(el("#dict-search").hidden).toBe(true);
  draft("nova", "New");
  backend.dictionary = [["nova loom", "NovaLoom"]];
  events["settings-changed"](); await settle();
  el("#tab-dictionary").click(); await settle();
  expect(el("#dict-body").textContent).toContain("NovaLoom");
  expect(el("#dict-search").hidden).toBe(false);
  expect(el("#dict-empty").hidden).toBe(true);
  expect(el("#dict-from").value).toBe("nova");
  expect(el("#dict-to").value).toBe("New");

  filterDictionary("nova");
  el("#dict-search").focus();
  backend.dictionary = [["other", "Other"], ["nova two", "NovaTwo"]];
  events["settings-changed"](); await settle();
  expect(el("#dict-search").value).toBe("nova");
  expect(document.activeElement).toBe(el("#dict-search"));
  expect(el("#dict-body").textContent).toContain("NovaTwo");
  expect(el("#dict-body").textContent).not.toMatch(/Other|NovaLoom/);
  expect(writes).toHaveLength(0);
});

test("reopening Dictionary shows corrections from another window and preserves the add draft", async () => {
  await showDictionary([["open", "Open"]]);
  draft("input", "Output");
  backend.dictionary = [...backend.dictionary, ["even", "Evin"]];
  el("#tab-dictionary").click();
  await settle();
  expect(el("#dict-body").textContent).toContain("Evin");
  expect(el("#dict-from").value).toBe("input");
  expect(el("#dict-to").value).toBe("Output");
  expect(writes).toHaveLength(0);
});

test("a refused snippet is explained once, beside the form", async () => {
  const shown = vi.fn();
  await showSnippets([]); el("#snippet-status").scrollIntoView = shown;
  snippetDraft("", "text"); submitSnippet(); await settle();
  expect(el("#snippet-status").textContent).toContain("spoken phrase");
  expect(document.querySelector(".statusbar")!.textContent).not.toContain("spoken phrase");
  expect(shown).toHaveBeenCalledWith({ block: "nearest" });
});

test("per-app cleanup keeps the whole id of an app Keebye has no name for", async () => {
  backend.per_app_enhancement = { "com.microsoft.onenote.mac": true, "me.blueone.mac": false };
  change("#history-enabled", false); await settle();
  expect([...document.querySelectorAll("#perapp-list [title]")].map(node => node.textContent)).toEqual(["com.microsoft.onenote.mac", "me.blueone.mac"]);
});

test("per-app cleanup names the app and keeps its id in the tooltip", async () => {
  backend.per_app_enhancement = { "com.tinyspeck.slackmacgap": true };
  change("#history-enabled", false); await settle();
  expect(el("#perapp-list li").textContent).toContain("Slack");
  expect(el("#perapp-list li").textContent).not.toContain("com.tinyspeck");
  expect(el("#perapp-list [title]").title).toBe("com.tinyspeck.slackmacgap");
});

test.each(["canary", "canary_202612", "native", "cloud"])("Show words as you speak waits for Parakeet while %s dictates, and says why", async engine => {
  const says = el("#live-preview-hint").textContent;
  expect([el("#live-preview").disabled, el("#live-preview").checked]).toEqual([false, true]);
  backend.stt_engine = engine; events["settings-changed"](); await settle();
  expect(el("#stt-engine").value).toBe(engine);
  expect([el("#live-preview").disabled, el("#live-preview").checked]).toEqual([true, false]);
  expect(el("#live-preview-hint").textContent).toMatch(/Parakeet/);
  change("#history-enabled", false); await settle();
  expect(el("#live-preview").disabled).toBe(true);
  // The choice stays as it was saved and is back with Parakeet.
  expect(backend.live_preview).toBe(true);
  backend.stt_engine = "parakeet_fp32"; events["settings-changed"](); await settle();
  expect([el("#live-preview").disabled, el("#live-preview").checked]).toEqual([false, true]);
  expect(el("#live-preview-hint").textContent).toBe(says);
});

test("without Pro, Show words as you speak follows the Parakeet that dictates in place of Canary", async () => {
  backend.stt_engine = "canary"; events["settings-changed"](); await settle();
  expect(el("#live-preview").disabled).toBe(true);
  (events["auth-state-changed"] as Function)({ payload: { authenticated: true, user: null, entitlement: { status: "free" }, capabilities: { canary: false, localLlm: false } } });
  await settle();
  expect(el("#live-preview").disabled).toBe(false);
});

test("changing the cleanup of one app keeps the keyboard on its check box", async () => {
  backend.per_app_enhancement = { "com.apple.mail": true, "com.tinyspeck.slackmacgap": true };
  change("#history-enabled", false); await settle();
  const boxes = () => [...document.querySelectorAll<HTMLInputElement>("#perapp-list input")];
  boxes()[1].focus(); boxes()[1].click(); await settle();
  expect(backend.per_app_enhancement["com.tinyspeck.slackmacgap"]).toBe(false);
  expect(document.activeElement).toBe(boxes()[1]);
  // Another save that ends while the keyboard is on Remove.
  const remove = () => document.querySelectorAll<HTMLElement>("#perapp-list [data-remove]")[0];
  remove().focus();
  change("#history-enabled", true); await settle();
  expect(document.activeElement).toBe(remove());
});

test("adding an app that is listed already keeps the choice made for it and shows its row", async () => {
  backend.per_app_enhancement = { "com.apple.mail": true, "com.tinyspeck.slackmacgap": false };
  change("#history-enabled", false); await settle();
  const answer = ipc.invoke.getMockImplementation()!;
  let front = "com.apple.mail";
  ipc.invoke.mockImplementation(async (command, args) => command === "current_frontmost_bundle" ? front : answer(command, args));
  const rows = () => [...document.querySelectorAll<HTMLElement>("#perapp-list li")];
  el("#add-current-app").click(); await settle();
  expect(backend.per_app_enhancement).toEqual({ "com.apple.mail": true, "com.tinyspeck.slackmacgap": false });
  expect(document.activeElement).toBe(rows()[0].querySelector("input"));
  expect(rows().map(row => row.dataset.found)).toEqual(["true", undefined]);
  // A new one still starts with the opposite of the default.
  front = "com.apple.Notes";
  el("#add-current-app").click(); await settle();
  expect(backend.per_app_enhancement["com.apple.Notes"]).toBe(false);
});

test("a hint about an unfinished replacement goes with its page, a failed save stays", async () => {
  const said = () => el("#status").textContent;
  el("#tab-dictionary").click(); await settle();
  el("#dict-from").value = "type script"; el("#dict-add").click(); await settle();
  expect(said()).toBe("Enter both spellings to save a replacement.");
  el("#tab-home").click(); await settle();
  expect(said()).toBe("");
  expect(el("#status").dataset.tone).toBeUndefined();
  expect(el("#dict-from").value).toBe("type script");
  saveGate = deferred(); change("#history-enabled", false); await settle();
  saveGate.reject("disk full"); await settle();
  el("#tab-settings").click(); await settle();
  expect(said()).toContain("disk full");
});

test("finishing the replacement takes the hint about it away", async () => {
  await showDictionary([["open sky", "Sky"], ["kube control", "kubectl"]]);
  const edit = document.querySelectorAll<HTMLElement>("#dict-body [data-edit]");
  edit[0].click(); edit[1].click();
  expect(el("#status").textContent).toContain("Finish or cancel");
  // Saved as it was, so there is nothing to write.
  el("#dict-add").click(); await settle();
  expect(el("#status").textContent).toBe("");
});

test("with notices off, what belongs to a card cannot be switched on for nothing and comes back as it was", async () => {
  const parts = ["#notice-figures", "#notice-question", "#notice-sound"].map(el);
  Object.assign(backend, { notices: "needs_me", notice_figures: false, notice_question: true, notice_sound: true });
  change("#history-enabled", false); await settle();
  const says = el("#notices-level-hint").textContent!;
  expect(parts.map(part => [part.disabled, part.checked])).toEqual([[false, false], [false, true], [false, true]]);
  change("#notices-level", "off"); await settle();
  expect(parts.map(part => [part.disabled, part.checked])).toEqual([[true, false], [true, false], [true, false]]);
  expect(el("#notices-level-hint").textContent).toMatch(/when you turn notices on\.$/);
  expect(el("#task-voice-alerts").disabled).toBe(false);
  change("#notices-level", "everything"); await settle();
  expect(parts.map(part => [part.disabled, part.checked])).toEqual([[false, false], [false, true], [false, true]]);
  expect(el("#notices-level-hint").textContent).toBe(says);
  expect(backend).toMatchObject({ notice_figures: false, notice_question: true, notice_sound: true });
});

test("pointing at a language or an app in Settings says what a click does", async () => {
  Object.assign(backend, { languages: ["en"], per_app_enhancement: { "com.tinyspeck.slackmacgap": true } });
  change("#history-enabled", false); await settle();
  const chip = (code: string) => el(`#language-chips [data-lang="${code}"]`).dataset.hover;
  expect(chip("en")).toBe("English. Keebye needs at least one language.");
  const other = [...document.querySelectorAll<HTMLElement>("#language-chips [aria-pressed=false]")][0];
  expect(other.dataset.hover).toMatch(/^\p{L}.*\. Click to add it\.$/u);
  expect([...document.querySelectorAll<HTMLElement>("#perapp-list [data-hover]")].map(node => node.dataset.hover))
    .toEqual(["App ID: com.tinyspeck.slackmacgap", "This app then follows your default again"]);
  backend.languages = ["en", other.dataset.lang!];
  change("#history-enabled", true); await settle();
  expect(chip("en")).toBe("English. Click to remove it.");
});

test("Return held after adding a snippet does not submit the empty form", async () => {
  await showDictionary([]);
  const enter = (repeat: boolean) => {
    const event = new KeyboardEvent("keydown", { key: "Enter", repeat, bubbles: true, cancelable: true });
    el("#snippet-trigger").dispatchEvent(event);
    return event.defaultPrevented;
  };
  expect(enter(false)).toBe(false);
  expect(enter(true)).toBe(true);
});
