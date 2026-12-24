// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { Settings } from "../src/settings-types";
import { wireDictationCheck } from "../src/dictation-check";

const ipc = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn(), navigate: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: ipc.invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: ipc.listen }));
vi.mock("../src/dashboard", () => ({ openPage: ipc.navigate }));
const html = readFileSync("settings.html", "utf8");
const el = (id: string) => document.getElementById(id)!;
const state = () => el("check-result").dataset.state;
let field: HTMLTextAreaElement;
let panel: HTMLDialogElement;
let events: Record<string, (event: { payload: unknown }) => void>;
function insert(text: string) {
  field.value = text;
  field.dispatchEvent(new Event("input"));
}
function phase(state: string) { events["pill-state"]({ payload: { state } }); }

beforeEach(() => {
  vi.useFakeTimers();
  vi.clearAllMocks();
  document.documentElement.innerHTML = html;
  field = el("check-field") as HTMLTextAreaElement;
  panel = el("dictation-check") as HTMLDialogElement;
  panel.showModal = () => { panel.open = true; };
  panel.close = () => { panel.open = false; panel.dispatchEvent(new Event("close")); };
  events = {};
  ipc.listen.mockImplementation(async (name, callback) => { events[name] = callback; return () => {}; });
  ipc.invoke.mockImplementation(async command => {
    if (command === "hotkey_status") return { requested: "Fn", armed: "Fn" };
    if (command === "dictation_availability") return { available: true, reason: "ready" };
    if (command === "insertion_access") return "granted";
    if (command === "test_insertion") return;
    throw new Error("Unexpected command");
  });
  wireDictationCheck(() => ({ hotkey: "Fn", dictation_mode: "tap", history_enabled: true }) as Settings);
});
afterEach(() => { vi.clearAllTimers(); vi.useRealTimers(); });

test.each(["paste", "type"])("the %s test requires the exact text to arrive", async method => {
  el("home-test").click();
  expect(document.activeElement).toBe(field);
  expect(ipc.invoke).not.toHaveBeenCalledWith("test_insertion", expect.anything());
  el("check-" + method).click();
  expect(ipc.invoke).toHaveBeenCalledWith("test_insertion", { typing: method === "type" });
  await vi.advanceTimersByTimeAsync(75);
  expect(state()).toBe("active");
  insert("Hello from");
  expect(state()).toBe("active");
  insert("Hello from Keebye.");
  expect(state()).toBe("success");
  await vi.advanceTimersByTimeAsync(4000);
  expect(state()).toBe("success");
  el("check-done").click();
  expect(field.value).toBe("");
});

test("Windows asks for the microphone only, not for permissions it does not have", async () => {
  const agent = vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Windows NT 10.0; Win64; x64");
  document.documentElement.innerHTML = html;
  (el("dictation-check") as HTMLDialogElement).showModal = function () { this.open = true; };
  wireDictationCheck(() => ({ hotkey: "Fn", dictation_mode: "tap" }) as Settings);
  agent.mockRestore();
  let reason = "permissions";
  const reply = ipc.invoke.getMockImplementation()!;
  ipc.invoke.mockImplementation(async command => command === "dictation_availability" ? { available: false, reason } : reply(command));
  el("home-test").click(); await vi.advanceTimersByTimeAsync(0);
  expect(el("check-result").textContent).toBe("Allow desktop apps to use your microphone in Windows Settings.");
  reason = "shortcut";
  el("home-test").click(); await vi.advanceTimersByTimeAsync(0);
  expect(el("check-result").textContent).toBe("The shortcut listener is off. Choose another shortcut or restart Keebye.");
  events["dictation-availability"]({ payload: { available: true, reason: "ready" } });
  phase("recording");
  events["inject-fallback"]({ payload: { rest: true } });
  expect(el("check-result").textContent).toBe("The rest of your words is on the clipboard. Press Ctrl+V to paste them.");
  const own = el("check-field") as HTMLTextAreaElement;
  own.value = "My copied sentence";
  own.dispatchEvent(new InputEvent("input", { inputType: "insertFromPaste" }));
  expect(el("check-result").textContent).toBe("Manual paste detected. Dictate again to check automatic insertion.");
});

test("a successful native call with no input is not a successful paste", async () => {
  el("home-test").click();
  el("check-paste").click();
  await vi.advanceTimersByTimeAsync(3600);
  expect(state()).toBe("warning");
  expect(el("check-result").textContent).toContain("didn’t arrive");
  insert("My own words");
  el("check-type").click();
  expect(field.value).toBe("My own words");
  expect(el("check-type").hasAttribute("disabled")).toBe(true);
});

test("the normal pipeline and a focused input are both required for dictation success", async () => {
  phase("recording");
  document.querySelector<HTMLElement>("#panel-settings [data-test-dictation]")!.click();
  expect(el("check-guide").textContent).toContain("Tap once");
  phase("recording");
  expect(el("check-result").textContent).toContain("Shortcut detected");
  phase("transcribing");
  phase("injecting");
  phase("idle");
  insert("Text received");
  await vi.advanceTimersByTimeAsync(500);
  expect(state()).toBe("success");
  el("check-clear").click();
  phase("recording");
  phase("idle");
  await vi.advanceTimersByTimeAsync(500);
  expect(state()).toBe("warning");
  el("check-access").click();
  expect(panel.open).toBe(false);
  expect(ipc.navigate).toHaveBeenCalledWith("settings", "permissions-retry");
});

test("the test field explains secure input and recovers when the system clears it", async () => {
  ipc.invoke.mockResolvedValueOnce({ requested: "Fn", armed: "Fn" })
    .mockResolvedValueOnce({ available: false, reason: "secure_input" });
  el("home-test").click();
  await vi.advanceTimersByTimeAsync(0);
  expect(el("check-result").textContent).toMatch(/secure input/i);
  expect(el("check-paste").hasAttribute("disabled")).toBe(true);
  expect(el("check-done").hasAttribute("disabled")).toBe(false);
  events["dictation-availability"]({ payload: { available: true, reason: "ready" } });
  expect(el("check-result").textContent).toBe("Waiting for your shortcut");
  expect(el("check-paste").hasAttribute("disabled")).toBe(false);
  expect(document.activeElement).toBe(field);
  events["dictation-availability"]({ payload: { available: false, reason: "secure_input" } });
  expect(el("check-result").textContent).toMatch(/secure input/i);
});

test("the keyboard can be active while macOS blocks insertion", async () => {
  ipc.invoke.mockResolvedValueOnce({ requested: "Fn", armed: "Fn" })
    .mockResolvedValueOnce({ available: false, reason: "insertion" })
    .mockResolvedValueOnce("blocked");
  el("home-test").click();
  await vi.advanceTimersByTimeAsync(0);
  expect(el("check-result").textContent).toMatch(/insertion.*(permissions|accessibility)/i);
  expect(el("check-result").textContent).not.toContain("Choose");
  expect(el("check-help").textContent).toContain("Request typing access");
  expect(el("check-help").textContent).not.toContain("another shortcut");
  events["dictation-availability"]({ payload: { available: true, reason: "ready" } });
  expect(el("check-result").textContent).toBe("Waiting for your shortcut");
  expect(el("check-help").textContent).not.toContain("Request typing access");
});

test("editing the field before insertion cannot make a failed dictation look successful", async () => {
  el("home-test").click();
  phase("recording");
  insert("I typed this");
  phase("transcribing");
  phase("injecting");
  phase("idle");
  await vi.advanceTimersByTimeAsync(500);
  expect(state()).toBe("warning");
  expect(field.value).toBe("I typed this");
});

test("the permission update may arrive before the clipboard fallback", async () => {
  el("home-test").click();
  await vi.advanceTimersByTimeAsync(0);
  phase("recording");
  phase("transcribing");
  phase("injecting");
  events["dictation-availability"]({ payload: { available: false, reason: "insertion" } });
  events["inject-fallback"]({ payload: null });
  phase("idle");
  await vi.advanceTimersByTimeAsync(500);
  expect(el("check-result").textContent).toMatch(/clipboard.*⌘V/i);
  expect(el("check-paste").hasAttribute("disabled")).toBe(true);
  field.value = "My copied sentence";
  field.dispatchEvent(new InputEvent("input", { inputType: "insertFromPaste" }));
  expect(el("check-result").textContent).toMatch(/manual paste/i);
  expect(state()).not.toBe("success");
});

test("a shortcut recovery on the open test page replaces the stale warning", async () => {
  ipc.invoke.mockResolvedValueOnce({ requested: "Fn", armed: null })
    .mockResolvedValueOnce({ available: false, reason: "shortcut" });
  el("home-test").click();
  await vi.advanceTimersByTimeAsync(0);
  expect(el("check-result").textContent).toMatch(/shortcut/i);
  events["dictation-availability"]({ payload: { available: true, reason: "ready" } });
  expect(el("check-result").textContent).toBe("Waiting for your shortcut");
});

test("the native clipboard fallback survives the blocked status after recording", async () => {
  el("home-test").click();
  await vi.advanceTimersByTimeAsync(0);
  phase("recording");
  phase("transcribing");
  events["inject-fallback"]({ payload: null });
  phase("idle");
  events["dictation-availability"]({ payload: { available: false, reason: "insertion" } });
  await vi.advanceTimersByTimeAsync(500);
  expect(el("check-result").textContent).toMatch(/clipboard.*⌘V/i);
  expect(el("check-paste").hasAttribute("disabled")).toBe(true);
  expect(el("check-done").hasAttribute("disabled")).toBe(false);
  events["dictation-availability"]({ payload: { available: true, reason: "ready" } });
  expect(el("check-result").textContent).toBe("Waiting for your shortcut");
});

test("a silent listener or a blocked target gets actionable feedback", async () => {
  ipc.invoke.mockResolvedValueOnce({ requested: "Fn", armed: null });
  el("home-test").click();
  await vi.advanceTimersByTimeAsync(0);
  expect(el("check-result").textContent).toContain("isn’t active");
  phase("recording");
  events["inject-refused"]({ payload: { reason: "Secure input is on" } });
  phase("idle");
  await vi.advanceTimersByTimeAsync(500);
  expect(el("check-result").textContent).toBe("Secure input is on");
  el("check-settings").click();
  expect(ipc.navigate).toHaveBeenCalledWith("settings", "hotkey-group");
});

test("busy does not claim a dictation, because an update keeps Keebye busy too", async () => {
  const reply = ipc.invoke.getMockImplementation()!;
  ipc.invoke.mockImplementation(async command => command === "dictation_availability" ? { available: false, reason: "busy" } : reply(command));
  el("home-test").click(); await vi.advanceTimersByTimeAsync(0);
  expect(el("check-result").textContent).toBe("Keebye is busy. Try again in a moment.");
});

test.each(["busy", "permissions", "disabled", "signed_out", "shortcut"])("a %s warning clears when dictation is ready again", async reason => {
  ipc.invoke.mockResolvedValueOnce({ requested: "Fn", armed: "Fn" }).mockResolvedValueOnce({ available: false, reason });
  el("home-test").click();
  await vi.advanceTimersByTimeAsync(0);
  expect(state()).toBe("warning");
  events["dictation-availability"]({ payload: { available: true, reason: "ready" } });
  expect(el("check-result").textContent).toBe("Waiting for your shortcut");
  expect(state()).toBe("idle");
});

test("a second problem replaces the first and still clears", async () => {
  ipc.invoke.mockResolvedValueOnce({ requested: "Fn", armed: "Fn" }).mockResolvedValueOnce({ available: false, reason: "signed_out" });
  el("home-test").click();
  await vi.advanceTimersByTimeAsync(0);
  events["dictation-availability"]({ payload: { available: false, reason: "permissions" } });
  expect(el("check-result").textContent).toContain("Check microphone");
  events["dictation-availability"]({ payload: { available: true, reason: "ready" } });
  expect(el("check-result").textContent).toBe("Waiting for your shortcut");
});

test("the dialog opens from its button, so closing it returns focus there", () => {
  const opener = el("home-test");
  let focused: Element | null = null;
  panel.showModal = () => { focused = document.activeElement; panel.open = true; };
  opener.click();
  expect(focused).toBe(opener);
});
