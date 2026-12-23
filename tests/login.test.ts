// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const ipc = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: ipc.invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: ipc.listen }));

const html = readFileSync("login.html", "utf8");
const el = (id: string) => document.getElementById(id) as HTMLButtonElement;
let onError: (event: { payload: { message: string } }) => void;
const settle = () => vi.advanceTimersByTimeAsync(0);
const open = async () => { await import("../src/login"); await settle(); };

beforeEach(() => {
  vi.useFakeTimers();
  vi.resetModules();
  document.documentElement.innerHTML = html;
  ipc.invoke.mockReset().mockResolvedValue(undefined);
  ipc.listen.mockReset().mockImplementation(async (name, callback) => {
    if (name === "login-error") onError = callback;
    return () => {};
  });
});
afterEach(() => {
  vi.clearAllTimers();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

it.each([
  ["google", "google", "Google", "Google account"],
  ["email", "otp", "email", "code from your inbox"],
])("opens %s only on request, explains the browser step and cancels with Escape", async (button, method, label, instructions) => {
  await open();
  expect(ipc.invoke).not.toHaveBeenCalled();
  expect(document.querySelector("input,form")).toBeNull();
  el(button).click();
  expect(el("instructions").textContent).toContain("Opening your browser");
  await settle();
  expect(ipc.invoke).toHaveBeenCalledWith("auth_open_login", { method });
  expect(el("provider").textContent).toBe(label);
  expect(el("instructions").textContent).toContain(instructions);
  expect(el("deadline").textContent).toContain("5 minutes");
  expect(el("retry").getAttribute("aria-describedby")).toBe("instructions deadline");
  expect(document.activeElement).toBe(el("retry"));
  el("retry").dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", isComposing: true, bubbles: true }));
  expect(ipc.invoke).toHaveBeenCalledTimes(1);
  el("privacy").focus();
  el("privacy").dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
  el("retry").click();
  await settle();
  expect(ipc.invoke).toHaveBeenCalledTimes(2);
  expect(ipc.invoke).toHaveBeenLastCalledWith("auth_cancel_login");
  expect(el("waiting").hidden).toBe(true);
  expect(el("status").textContent).toContain("canceled");
  expect(document.activeElement).toBe(el(button));
  await vi.advanceTimersByTimeAsync(300_000);
  expect(ipc.invoke).toHaveBeenCalledTimes(2);
});

it("times out even if the native opener stalls and ignores the old reply on retry", async () => {
  let finish!: () => void;
  ipc.invoke.mockImplementationOnce(() => new Promise<void>(resolve => { finish = resolve; }));
  await open();
  el("google").click();
  await vi.advanceTimersByTimeAsync(300_000);
  expect(el("status").textContent).toContain("timed out");
  expect(document.activeElement).toBe(el("google"));
  el("email").click(); await settle();
  finish(); await settle();
  expect(el("waiting").hidden).toBe(false);
  expect(el("provider").textContent).toBe("email");
  expect(ipc.invoke).toHaveBeenCalledTimes(3);
});

it("lets the user cancel an opening attempt without a late browser reply restoring it", async () => {
  let finish!: () => void;
  ipc.invoke.mockImplementationOnce(() => new Promise<void>(resolve => { finish = resolve; }));
  await open();
  el("email").click();
  el("retry").click(); await settle();
  finish(); await settle();
  expect(el("choices").hidden).toBe(false);
  expect(document.activeElement).toBe(el("email"));
  expect(el("status").textContent).toContain("canceled");
  expect(vi.getTimerCount()).toBe(0);
});

it("does not let a stale cancellation hide a callback error or a new request", async () => {
  let reject!: (e: string) => void;
  await open();
  el("email").click(); await settle();
  ipc.invoke.mockImplementationOnce(() => new Promise((_resolve, fail) => { reject = fail; }));
  el("retry").click();
  expect(el("retry").disabled).toBe(true);
  onError({ payload: { message: "Sign-in expired. Please try again." } });
  expect(el("status").textContent).toContain("expired");
  el("google").click(); await settle();
  reject("offline"); await settle();
  expect(el("provider").textContent).toBe("Google");
  expect(el("status").textContent).toBe("");
  expect(el("waiting").hidden).toBe(false);
  expect(el("retry").disabled).toBe(false);
  expect(document.activeElement).toBe(el("retry"));
});

it("offers an explicit retry if expiration could not cancel the native request", async () => {
  await open();
  el("email").click(); await settle();
  ipc.invoke.mockRejectedValueOnce("offline");
  await vi.advanceTimersByTimeAsync(300_000);
  expect(el("instructions").textContent).toContain("timed out");
  expect(el("deadline").hidden).toBe(true);
  expect(el("retry").getAttribute("aria-describedby")).toBe("instructions");
  expect(el("retry").textContent).toBe("Start over");
  expect(el("retry").disabled).toBe(false);
  expect(document.activeElement).toBe(el("retry"));
  el("retry").click(); await settle();
  expect(el("choices").hidden).toBe(false);
  expect(el("status").textContent).toContain("timed out");
  el("google").click(); await settle();
  expect(el("deadline").hidden).toBe(false);
  expect(el("retry").getAttribute("aria-describedby")).toBe("instructions deadline");
});

it("keeps browser URLs and bridge failures out of recovery copy and console logs", async () => {
  const logged = vi.spyOn(console, "error").mockImplementation(() => {});
  const privateLink = "https://example.test/auth/desktop?state=sentinel";
  await open();
  ipc.invoke.mockRejectedValueOnce(new Error("could not open browser: " + privateLink));
  el("email").click(); await settle();
  expect(el("status").textContent).toContain("browser");
  expect(document.activeElement).toBe(el("email"));
  expect(document.body.textContent).not.toContain("sentinel");
  onError({ payload: { message: privateLink } });
  expect(document.body.textContent).not.toContain("sentinel");
  expect(el("status").textContent).toContain("Try again");
  expect(logged).not.toHaveBeenCalled();
});

it("routes legal links through the native host without overwriting a newer status", async () => {
  let reject!: (e: string) => void;
  ipc.invoke.mockImplementationOnce(() => new Promise((_resolve, fail) => { reject = fail; }));
  await open();
  el("terms").click();
  expect(ipc.invoke).toHaveBeenCalledWith("auth_open_site", { path: "/terms" });
  el("google").click(); await settle();
  reject("unavailable"); await settle();
  expect(el("status").textContent).toBe("");
  ipc.invoke.mockRejectedValueOnce("failure");
  el("privacy").click(); await settle();
  expect(ipc.invoke).toHaveBeenCalledWith("auth_open_site", { path: "/privacy" });
  expect(el("waiting").hidden).toBe(false);
  expect(el("status").textContent).toContain("browser");
  expect(ipc.invoke).not.toHaveBeenCalledWith("auth_cancel_login");
});
