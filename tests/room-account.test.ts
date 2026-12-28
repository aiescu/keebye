// @vitest-environment jsdom
import { beforeEach, expect, test, vi } from "vitest";
const bridge = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: bridge.invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: bridge.listen }));
import { wireAccount } from "../src/room-account";
import type { Settings } from "../src/settings-types";

let events: Record<string, (event: { payload: unknown }) => void>;
let answers: Record<string, (args: any) => unknown>;
let saved: Record<string, unknown>;
const owner = { render: vi.fn(), setAccount: vi.fn(), notice: vi.fn() };
const settle = async () => { for (let i = 0; i < 12; i++) await Promise.resolve(); };
const pro = (revision: number) => ({ authenticated: true, session_revision: revision, capabilities: { aiFactory: true } });
const calls = (command: string) => bridge.invoke.mock.calls.filter(call => call[0] === command).map(call => call[1]);

beforeEach(() => {
  vi.resetAllMocks();
  events = {}; saved = { task_agent: "auto" };
  answers = {
    auth_get_state: () => pro(1), get_settings: () => structuredClone(saved),
    set_settings: ({ new: next, expected }) => { if (JSON.stringify(expected) !== JSON.stringify(saved)) throw "Settings changed elsewhere."; saved = next; },
  };
  bridge.listen.mockImplementation(async (name, hear) => { events[name] = hear; return () => {}; });
  bridge.invoke.mockImplementation(async (command, args) => answers[command](args));
});

test("the page hears who is signed in, what they may do, and every change of it", async () => {
  wireAccount(owner); await settle();
  expect(owner.setAccount).toHaveBeenLastCalledWith("1", true);
  expect(owner.render).toHaveBeenLastCalledWith({ task_agent: "auto" });
  events["auth-state-changed"]({ payload: { authenticated: false, session_revision: 2 } });
  expect(owner.setAccount).toHaveBeenLastCalledWith(null, false);
  // News about the session before this one.
  events["auth-state-changed"]({ payload: pro(1) });
  expect(owner.setAccount).toHaveBeenLastCalledWith(null, false);
});

test("Pro that has to be checked again starts no task", async () => {
  answers.auth_get_state = () => ({ ...pro(1), premium_verification_required: true });
  wireAccount(owner); await settle();
  expect(owner.setAccount).toHaveBeenLastCalledWith("1", false);
});

test("an answer that comes after a sign-out does not sign in again", async () => {
  let late!: (auth: unknown) => void;
  answers.auth_get_state = () => new Promise(done => { late = done; });
  wireAccount(owner); await settle();
  events["auth-state-changed"]({ payload: { authenticated: false } });
  late(pro(1)); await settle();
  expect(owner.setAccount.mock.calls).toEqual([[null, false]]);
});

test("a change is made to the newest settings, one after the other", async () => {
  const apply = wireAccount(owner); await settle();
  const set = (agent: string) => apply(next => { (next as unknown as Record<string, unknown>).task_agent = agent; });
  expect(await Promise.all([set("codex"), set("claude")])).toEqual([true, true]);
  expect(calls("set_settings")).toEqual([
    { new: { task_agent: "codex" }, expected: { task_agent: "auto" } }, { new: { task_agent: "claude" }, expected: { task_agent: "codex" } }]);
  // Nothing to save, and a change that was refused by the one who asked for it.
  expect(await set("claude")).toBe(false);
  expect(await apply(() => { throw new Error("Too many."); })).toBe(false);
  expect(calls("set_settings")).toHaveLength(2);
  expect(owner.notice).not.toHaveBeenCalled();
});

test("a change that cannot be saved says why and shows what is saved", async () => {
  const apply = wireAccount(owner); await settle();
  answers.set_settings = () => { throw "The disk is full."; };
  expect(await apply((next: Settings) => { next.task_agent = "codex"; })).toBe(false);
  expect(owner.notice).toHaveBeenCalledExactlyOnceWith("Could not save: The disk is full.");
  expect(owner.render).toHaveBeenLastCalledWith({ task_agent: "auto" });
});
