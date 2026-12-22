// @vitest-environment jsdom
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { correctionButton, syncCorrectionSession } from "../src/correction";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
const original = "Ask Even about the <script> tag.";
const corrected = "Ask Evin about the <script> tag.";
const saved = { hotkey: "Fn", dictionary: [["bee", "B"]] };
const write = vi.fn();
const el = (selector: string) => document.querySelector<HTMLInputElement>(selector)!;
function input(selector: string, value: string) {
  el(selector).value = value;
  el(selector).dispatchEvent(new Event("input", { bubbles: true }));
}

beforeEach(() => {
  vi.useFakeTimers();
  document.body.replaceChildren();
  HTMLDialogElement.prototype.showModal = function () { this.open = true; };
  HTMLDialogElement.prototype.close = function () { this.open = false; this.dispatchEvent(new Event("close")); };
  Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText: write } });
  invoke.mockReset().mockImplementation(async (cmd: string) => {
    if (cmd === "preview_correction") return ["Ask ", " about the <script> tag."];
    if (cmd === "get_settings") return saved;
    if (cmd !== "set_settings") throw Error("Unexpected call");
  });
  document.body.append(correctionButton(original));
  el(".correct").click();
});

afterEach(() => { vi.useRealTimers(); write.mockReset(); });

function translation(text = original) {
  el("#cancel-correction").click();
  document.body.replaceChildren(correctionButton(text, true));
  el(".correct").click();
  return document.querySelector<HTMLTextAreaElement>("#translation-copy")!;
}

test("editing one occurrence in a translation copies the exact draft without rules or history writes", async () => {
  const field = translation("Ask Even about Even.\n<pre>key by</pre>");
  expect(document.activeElement).toBe(field);
  expect(el("#correction-title").textContent).toContain("translation");
  expect(el("#correction-note").textContent).toMatch(/Dictionary.*History/);
  expect(document.querySelector("#save-correction, #heard, #written, pre")).toBeNull();
  const copy = el("#copy-corrected");
  expect(copy.disabled).toBe(true);
  field.setSelectionRange(4, 8);
  field.setRangeText("Évin");
  field.dispatchEvent(new Event("input"));
  expect(copy.disabled).toBe(false);
  field.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
  expect(write).not.toHaveBeenCalled();
  copy.click(); copy.click();
  await vi.runAllTimersAsync();
  expect(write.mock.calls).toEqual([["Ask Évin about Even.\n<pre>key by</pre>"]]);
  expect(el("#correction-message").textContent).toContain("copied");
  expect(el("#cancel-correction").textContent).toBe("Done");
  expect(invoke).not.toHaveBeenCalled();
});

test.each([["Macintosh", "⌘C"], ["Windows", "Ctrl+C"]])("translation copy validates edits and falls back to the %s shortcut", async (platform, shortcut) => {
  const field = translation();
  const copy = el("#copy-corrected");
  for (const value of ["   ", original]) {
    input("#translation-copy", value);
    expect(copy.disabled).toBe(true);
  }
  field.value = corrected;
  field.dispatchEvent(new InputEvent("input", { isComposing: true }));
  expect(copy.disabled).toBe(true);
  field.dispatchEvent(new Event("compositionend"));
  expect(copy.disabled).toBe(false);
  write.mockRejectedValueOnce(new Error("Denied"));
  const agent = vi.spyOn(navigator, "userAgent", "get").mockReturnValue(platform);
  try {
    copy.click();
    await vi.runAllTimersAsync();
  } finally { agent.mockRestore(); }
  expect(document.activeElement).toBe(field);
  expect(field.value.slice(field.selectionStart, field.selectionEnd)).toBe(corrected);
  expect(el("#correction-message").textContent).toContain(shortcut);
  expect(invoke).not.toHaveBeenCalled();
});

test("an older clipboard refusal cannot select or replace a newer translation edit", async () => {
  const field = translation();
  let deny!: () => void;
  write.mockReturnValueOnce(new Promise((_, reject) => { deny = () => reject(new Error("Denied")); }));
  input("#translation-copy", corrected);
  el("#copy-corrected").click();
  input("#translation-copy", "A different name");
  el("#copy-corrected").click();
  deny();
  await vi.runAllTimersAsync();
  expect(write).toHaveBeenCalledOnce();
  expect(field.selectionStart).toBe(field.selectionEnd);
  expect(el("#correction-message").textContent).not.toContain("⌘C");
  expect(el("#copy-corrected").disabled).toBe(false);
  expect(invoke).not.toHaveBeenCalled();
});

test("signing out during copy clears the draft and prevents late selection or a second write", async () => {
  const field = translation();
  let deny!: () => void;
  write.mockReturnValueOnce(new Promise((_, reject) => { deny = () => reject(new Error("Denied")); }));
  input("#translation-copy", corrected);
  const copy = el("#copy-corrected");
  copy.click();
  const select = vi.spyOn(field, "select");
  syncCorrectionSession({ authenticated: false });
  deny();
  await vi.runAllTimersAsync();
  expect(field.value).toBe("");
  expect(select).not.toHaveBeenCalled();
  select.mockRestore();
  expect(document.activeElement).toBe(el(".correct"));
  copy.click();
  expect(write).toHaveBeenCalledOnce();
  expect(invoke).not.toHaveBeenCalled();
});

test("a correction in Arabic or Hebrew is written from the right", () => {
  const own = [...document.querySelectorAll<HTMLElement>("dialog :is(textarea, input, #corrected)")];
  expect(own.map(part => [part.id, part.dir])).toEqual([["original-words", "auto"], ["heard", "auto"], ["written", "auto"], ["corrected", "auto"]]);
});

test("selection suggests only a phrase, preview is plain text, copying never persists", async () => {
  const quote = document.querySelector<HTMLTextAreaElement>("#original-words")!;
  expect(quote.value).toBe(original);
  quote.setSelectionRange(4,8);
  quote.dispatchEvent(new Event("select"));
  expect(el("#heard").value).toBe("Even");
  input("#written", "Evin");
  await vi.runAllTimersAsync();
  expect(invoke).toHaveBeenCalledWith("preview_correction", { text: original, heard: "Even", written: "Evin" });
  expect(el("#corrected").textContent).toBe(corrected);
  expect(el("#corrected mark").textContent).toBe("Evin");
  expect(document.querySelector("script")).toBeNull();
  el("#copy-corrected").click();
  await vi.runAllTimersAsync();
  expect(write).toHaveBeenCalledWith(corrected);
  expect(invoke.mock.calls.map(([cmd]) => cmd)).toEqual(["preview_correction"]);
  el("#cancel-correction").click();
  expect(document.querySelector("dialog")).toBeNull();
});

test("save persists just the explicit pair against a fresh snapshot once", async () => {
  input("#heard", " Even   ");
  input("#written", "Evin");
  await vi.runAllTimersAsync();
  el("#save-correction").click();
  el("#save-correction").click();
  await vi.runAllTimersAsync();
  expect(invoke.mock.calls.filter(([cmd]) => cmd === "set_settings")).toEqual([
    ["set_settings", { expected: saved, new: { ...saved, dictionary: [["bee", "B"], ["Even","Evin"]] } }]
  ]);
  expect(write).not.toHaveBeenCalled();
  expect(el("#correction-message").textContent).toContain("Saved");
  expect(el("#save-correction").disabled).toBe(true);
});

test("out of order or rejected previews cannot enable a wrong save", async () => {
  let finish!: (value: string) => void;
  invoke.mockReturnValueOnce(new Promise(resolve => { finish = resolve; }));
  input("#heard", "Even"); input("#written", "Evin");
  await vi.advanceTimersByTimeAsync(500);
  invoke.mockRejectedValueOnce("Select a whole word.");
  input("#heard", "Ev");
  await vi.advanceTimersByTimeAsync(500);
  finish(corrected);
  await vi.runAllTimersAsync();
  expect(el("#save-correction").disabled).toBe(true);
  expect(el("#copy-corrected").disabled).toBe(true);
  expect(el("#correction-message").textContent).toContain("whole word");
  expect(el("#corrected").textContent).toBe("");
});

test.each(["save", "copy"])("a silent spelling change needs a fresh preview before %s", async action => {
  input("#heard", "Even"); input("#written", "Evin");
  await vi.runAllTimersAsync();
  el("#written").value = "Évin";
  el(action === "save" ? "#save-correction" : "#copy-corrected").click();
  expect(el("#save-correction").disabled).toBe(true);
  expect(el("#copy-corrected").disabled).toBe(true);
  await vi.runAllTimersAsync();
  expect(invoke.mock.calls.map(([cmd]) => cmd)).toEqual(["preview_correction", "preview_correction"]);
  expect(write).not.toHaveBeenCalled();
  expect(el("#corrected mark").textContent).toBe("Évin");
  expect(el("#save-correction").disabled).toBe(false);
});

test("a delayed preview cannot offer an older autofilled spelling", async () => {
  let finish!: (value: string[]) => void;
  invoke.mockReturnValueOnce(new Promise(resolve => { finish = resolve; }));
  input("#heard", "Even"); input("#written", "Evin");
  await vi.advanceTimersByTimeAsync(150);
  el("#written").value = "Évin";
  finish(["Ask ", "."]);
  await vi.runAllTimersAsync();
  expect(el("#corrected mark").textContent).toBe("Évin");
  expect(invoke.mock.calls.map(([cmd]) => cmd)).toEqual(["preview_correction", "preview_correction"]);
});

test("saving uses exactly the reviewed pair even if the native read is delayed", async () => {
  input("#heard", "Even"); input("#written", "Evin");
  await vi.runAllTimersAsync();
  let finish!: (value: typeof saved) => void;
  invoke.mockReturnValueOnce(new Promise(resolve => { finish = resolve; }));
  el("#save-correction").click();
  el("#written").value = "different";
  el("#save-correction").click();
  finish(saved);
  await vi.runAllTimersAsync();
  expect(invoke.mock.calls.filter(([cmd]) => cmd === "set_settings")).toEqual([
    ["set_settings", { expected: saved, new: { ...saved, dictionary: [["bee", "B"], ["Even","Evin"]] } }]
  ]);
  expect(document.activeElement).toBe(el("#cancel-correction"));
});

test("signing out during the settings read discards a pending correction and its fields", async () => {
  input("#heard", "Even"); input("#written", "Evin");
  await vi.runAllTimersAsync();
  let finish!: (value: typeof saved) => void;
  invoke.mockReturnValueOnce(new Promise(resolve => { finish = resolve; }));
  const field = el("#written");
  el("#save-correction").click();
  syncCorrectionSession({ authenticated: false });
  expect(document.querySelector("dialog")).toBeNull();
  expect(field.value).toBe("");
  finish(saved);
  await vi.runAllTimersAsync();
  expect(invoke.mock.calls.map(([cmd]) => cmd)).toEqual(["preview_correction", "get_settings"]);
  expect(write).not.toHaveBeenCalled();
});

test("an unfinished input composition cannot be previewed, saved or copied", async () => {
  input("#heard", "Even"); input("#written", "Evin");
  await vi.runAllTimersAsync();
  el("#written").value = "É";
  el("#written").dispatchEvent(new InputEvent("input", { isComposing: true }));
  await vi.runAllTimersAsync();
  expect(invoke).toHaveBeenCalledTimes(1);
  expect(el("#save-correction").disabled).toBe(true);
  expect(el("#copy-corrected").disabled).toBe(true);
  el("#written").value = "Évin";
  el("#written").dispatchEvent(new Event("compositionend"));
  await vi.runAllTimersAsync();
  expect(el("#corrected mark").textContent).toBe("Évin");
  expect(invoke).toHaveBeenCalledTimes(2);
});

test("settings conflicts preserve the correction for review and retry", async () => {
  input("#heard", "Even"); input("#written", "Evin");
  await vi.runAllTimersAsync();
  invoke.mockResolvedValueOnce(saved).mockRejectedValueOnce("Settings conflict: reload");
  el("#save-correction").click(); await vi.runAllTimersAsync();
  expect(el("#written").value).toBe("Evin");
  expect(el("#correction-message").textContent).toContain("changed");
  expect(el("#save-correction").disabled).toBe(false);
  el("#save-correction").click(); await vi.runAllTimersAsync();
  expect(el("#correction-message").textContent).toContain("Saved");
});

test("shows each changed match safely and saves only on an explicit button press", async () => {
  invoke.mockResolvedValueOnce(["", " 🦊 <img> ", ""]);
  input("#heard", "Even");
  input("#written", "<Evin>");
  await vi.runAllTimersAsync();
  expect(el("#corrected").textContent).toBe("<Evin> 🦊 <img> <Evin>");
  expect(document.querySelectorAll("#corrected mark")).toHaveLength(2);
  expect(document.querySelector("#corrected img, #corrected evin")).toBeNull();
  expect(el("#correction-message").textContent).toMatch(/2 changes/);
  expect(el("#save-correction").type).toBe("button");
  el("form").dispatchEvent(new Event("submit", { cancelable: true }));
  await vi.runAllTimersAsync();
  expect(invoke.mock.calls.map(([cmd]) => cmd)).toEqual(["preview_correction"]);
});

test("selecting a phrase across a line break keeps its word boundary", async () => {
  el("#cancel-correction").click();
  const original = "Ask Nova\nLoom about it.";
  document.body.replaceChildren(correctionButton(original));
  el(".correct").click();
  const quote = el("#original-words");
  quote.setSelectionRange(4, 13);
  quote.dispatchEvent(new Event("select"));
  expect(el("#heard").value).toBe("Nova Loom");
  input("#written", "NovaLoom");
  await vi.runAllTimersAsync();
  expect(invoke).toHaveBeenCalledWith("preview_correction", { text: original, heard: "Nova Loom", written: "NovaLoom" });
});

test("a denied copy leaves the corrected text selected for copying by keyboard", async () => {
  input("#heard", "Even"); input("#written", "Evin");
  await vi.runAllTimersAsync();
  const preview = el("#corrected");
  expect(preview.tabIndex).toBe(0);
  write.mockRejectedValueOnce(new Error("Denied"));
  el("#copy-corrected").focus();
  el("#copy-corrected").click();
  await vi.runAllTimersAsync();
  expect(document.activeElement).toBe(preview);
  expect(window.getSelection()?.toString()).toBe(corrected);
  expect(el("#correction-message").textContent).toContain("⌘C");
  expect(invoke).toHaveBeenCalledTimes(1);
});

test.each(["home-history", "search"])("closing after a live refresh moves focus to %s if the opener disappeared", id => {
  const fallback = document.createElement(id === "search" ? "input" : "button");
  fallback.id = id;
  document.body.prepend(fallback);
  el(".correct").remove();
  el("#cancel-correction").click();
  expect(document.activeElement).toBe(fallback);
});

test("the legacy dialog contains focus and shields History until it closes", () => {
  el("#cancel-correction").click();
  const opener = el(".correct");
  const background = document.createElement("button");
  const clear = vi.fn();
  background.addEventListener("click", clear);
  document.body.append(background);
  const old = HTMLDialogElement.prototype.showModal;
  try {
    Reflect.deleteProperty(HTMLDialogElement.prototype, "showModal");
    opener.click();
    expect(document.querySelector(".correction-backdrop")).not.toBeNull();
    expect(el("dialog").getAttribute("aria-modal")).toBe("true");
    background.focus();
    expect(document.activeElement).toBe(el("#heard"));
    background.click();
    expect(clear).not.toHaveBeenCalled();
    el("#heard").dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    expect(document.querySelector(".correction-backdrop")).toBeNull();
    expect(document.activeElement).toBe(opener);
    background.click();
    expect(clear).toHaveBeenCalledTimes(1);
  } finally {
    HTMLDialogElement.prototype.showModal = old;
  }
});

test.each([true, false])("a successful translation copy restores focus only if the user stayed on Copy (%s)", async stay => {
  const field = translation();
  let resolve!: () => void;
  write.mockReturnValueOnce(new Promise<void>(finish => { resolve = finish; }));
  input("#translation-copy", corrected);
  const copy = el("#copy-corrected");
  copy.focus();
  copy.click();
  if (stay) copy.blur();
  else field.focus();
  resolve();
  await vi.runAllTimersAsync();
  const done = el("#cancel-correction");
  expect(done.textContent).toBe("Done");
  expect(document.activeElement).toBe(stay ? done : field);
  expect(done.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", cancelable: true, repeat: true }))).toBe(false);
});

test("the source text opens at its beginning", () => {
  expect(document.querySelector<HTMLTextAreaElement>("#original-words")!.selectionStart).toBe(0);
});
