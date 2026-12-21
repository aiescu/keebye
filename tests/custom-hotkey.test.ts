// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Settings } from "../src/settings-types";

const mocked = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn().mockResolvedValue(() => {}) }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocked.invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: mocked.listen }));
const settle = async () => { for (let i = 0; i < 12; i++) await Promise.resolve(); };
const button = (id: string) => document.getElementById(id) as HTMLButtonElement;
let removeListeners: () => void;
beforeEach(() => {
  vi.useFakeTimers();
  const registrations = vi.spyOn(window, "addEventListener");
  removeListeners = () => { for (const [name, handler, options] of registrations.mock.calls) window.removeEventListener(name, handler, options); };
  mocked.listen.mockReset().mockResolvedValue(() => {});
  vi.resetModules();
  mocked.invoke.mockReset().mockImplementation(async (command: string) => command === "hotkey_status" ? { requested: "RightCmd", armed: "RightCmd" } : undefined);
  document.body.innerHTML = '<section role="tabpanel"><div id="custom-hotkey-controls"></div></section>';
});

afterEach(() => { removeListeners(); vi.clearAllTimers(); vi.useRealTimers(); vi.restoreAllMocks(); });

async function setup() {
  const module = await import("../src/custom-hotkey");
  const settings = { hotkey: "RightCmd", custom_hotkey: null } as Settings;
  const apply = vi.fn(async (mutate: (settings: Settings) => void) => { mutate(settings); module.renderCustomHotkey(settings); return true; });
  module.wireCustomHotkey(apply); module.renderCustomHotkey(settings);
  await settle();
  return { module, apply, settings };
}

describe("custom shortcut recorder", () => {
  it("labels the assistant chord by physical side on a Mac", async () => {
    vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Macintosh");
    const { module } = await setup();
    expect(module.factoryShortcut({ hotkey: "RightCmd", factory_modifier: "RightOption" })).toBe("Right ⌥ + Right ⌘");
    expect(module.factoryShortcut({ hotkey: "RightCmd", factory_modifier: "Option" })).toBe("⌥ Option + Right ⌘");
  });

  it("labels the Windows keys used by the native hook in every preset", async () => {
    vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Windows NT 10.0");
    const { module } = await setup();
    expect(module.factoryShortcut({ hotkey: "Fn", factory_modifier: "RightShift" })).toBe("Right Shift + Right Ctrl");
    expect((["LeftCmd", "RightCmd", "LeftOption", "RightOption"] as const).map(hotkey => module.formatHotkey({ hotkey })))
      .toEqual(["Left Win", "Right Win", "Left Alt", "Right Alt"]);
    expect(module.factoryShortcut({ hotkey: "RightCmd", factory_modifier: "Option" })).toBe("Left Alt + Right Win");
  });

  it("accepts modified physical keys but not plain typing, Shift-only or Escape", async () => {
    const { module } = await setup();
    const event = { code: "KeyK", ctrlKey: true, altKey: false, shiftKey: true, metaKey: false };
    expect(module.chordFromEvent(event)).toEqual({ code: "KeyK", ctrl: true, alt: false, shift: true, meta: false });
    expect(module.chordFromEvent({ ...event, ctrlKey: false })).toBeNull();
    expect(module.chordFromEvent({ ...event, code: "Escape" })).toBeNull();
    expect(module.formatHotkey({ hotkey: "RightCmd" })).toBe("Right ⌘");
  });

  it("requires native capture admission before accepting a key", async () => {
    const { apply } = await setup();
    mocked.invoke.mockRejectedValueOnce(new Error("Dictation is busy"));
    button("custom-hotkey-record").click(); await settle();
    expect(document.getElementById("custom-hotkey-status")!.textContent).toContain("Dictation is busy");
    expect(button("custom-hotkey-save").disabled).toBe(true);
    expect(apply).not.toHaveBeenCalled();
  });

  it("validates, releases capture and saves through the existing mutation queue", async () => {
    const { apply, settings } = await setup();
    button("custom-hotkey-record").click(); await settle();
    button("custom-hotkey-record").dispatchEvent(new KeyboardEvent("keydown", { code: "KeyK", ctrlKey: true, shiftKey: true, bubbles: true }));
    await settle();
    expect(mocked.invoke).toHaveBeenCalledWith("validate_custom_hotkey", { hotkey: { code: "KeyK", ctrl: true, shift: true, alt: false, meta: false } });
    expect(mocked.invoke).toHaveBeenCalledWith("set_hotkey_capture", { active: false });
    expect(apply).not.toHaveBeenCalled();
    button("custom-hotkey-save").click(); await settle();
    expect(settings.hotkey).toBe("Custom");
    expect(settings.custom_hotkey?.code).toBe("KeyK");
    expect(apply).toHaveBeenCalledOnce();
  });

  it("Escape releases capture without saving", async () => {
    const { apply } = await setup();
    button("custom-hotkey-record").click(); await settle();
    button("custom-hotkey-record").dispatchEvent(new KeyboardEvent("keydown", { code: "Escape", bubbles: true }));
    await settle();
    expect(mocked.invoke).toHaveBeenCalledWith("set_hotkey_capture", { active: false });
    expect(button("custom-hotkey-save").disabled).toBe(true);
    expect(apply).not.toHaveBeenCalled();
  });
});


function deferred<T>() { let resolve!: (value: T) => void; const promise = new Promise<T>(yes => { resolve = yes; }); return {promise, resolve}; }
const chord = {code:'KeyK', ctrl:true, alt:false, shift:true, meta:false};
const press = () => button('custom-hotkey-record').dispatchEvent(new KeyboardEvent('keydown', {code:'KeyK', ctrlKey:true, shiftKey:true, bubbles:true}));
it.each(['blur','pagehide'])('cancels pending admission on %s and releases a late admission', async event => {
  await setup(); const admission = deferred<void>();
  mocked.invoke.mockImplementation((cmd,args) => cmd === 'set_hotkey_capture' && args.active ? admission.promise : Promise.resolve());
  button('custom-hotkey-record').click(); window.dispatchEvent(new Event(event));
  admission.resolve(); await settle();
  expect(button('custom-hotkey-record').textContent).toBe('Record shortcut');
  expect(button('custom-hotkey-save').disabled).toBe(true);
  expect(mocked.invoke).toHaveBeenLastCalledWith('set_hotkey_capture', {active:false});
});
it.each(['blur','navigation'])('invalidates pending validation on %s', async event => {
  await setup(); const validation = deferred<void>();
  mocked.invoke.mockImplementation(cmd => cmd === 'validate_custom_hotkey' ? validation.promise : Promise.resolve());
  button('custom-hotkey-record').click(); await settle(); press();
  if (event === 'blur') button('custom-hotkey-record').dispatchEvent(new Event('blur'));
  else document.querySelector('section')!.hidden = true;
  await settle(); validation.resolve(); await settle();
  expect(button('custom-hotkey-save').disabled).toBe(true);
  expect(button('custom-hotkey-status').textContent).not.toContain('Ready to save');
  expect(mocked.invoke).toHaveBeenCalledWith('set_hotkey_capture', {active:false});
});
it('keeps cancellation effective while capture release is pending', async () => {
  await setup(); const release = deferred<void>();
  mocked.invoke.mockImplementation((cmd,args) => cmd === 'set_hotkey_capture' && !args.active ? release.promise : Promise.resolve());
  button('custom-hotkey-record').click(); await settle(); press(); await settle();
  button('custom-hotkey-cancel').click(); release.resolve(); await settle();
  expect(button('custom-hotkey-save').disabled).toBe(true);
  expect(button('custom-hotkey-status').textContent).not.toContain('Ready to save');
});
it('keeps failed saves retryable and blocks cancellation during persistence', async () => {
  const {apply} = await setup(); const save = deferred<boolean>(); apply.mockImplementationOnce(() => save.promise);
  button('custom-hotkey-record').click(); await settle(); press(); await settle(); button('custom-hotkey-save').click();
  expect(button('custom-hotkey-cancel').disabled).toBe(true);
  save.resolve(false); await settle(); expect(button('custom-hotkey-save').disabled).toBe(false);
  button('custom-hotkey-save').click(); await settle(); expect(apply).toHaveBeenCalledTimes(2);
});
it('new armed events beat old snapshots, ignore other chords, and clear recovered warnings', async () => {
  const snapshot = deferred<{requested:string;armed:string|null}>();
  mocked.invoke.mockImplementation(cmd => cmd === 'hotkey_status' ? snapshot.promise : Promise.resolve());
  const {module, settings} = await setup(); settings.hotkey='Custom'; settings.custom_hotkey=chord; module.renderCustomHotkey(settings);
  const handler = mocked.listen.mock.calls.find(([name])=>name==='hotkey-armed')![1];
  const requested = 'Custom:Ctrl+Shift+KeyK';
  handler({payload:{requested,armed:requested}}); snapshot.resolve({requested,armed:null}); await settle();
  expect(button('custom-hotkey-status').textContent).toBe('Shortcut active.');
  handler({payload:{requested:'Custom:Ctrl+KeyJ',armed:null}});
  expect(button('custom-hotkey-status').textContent).toBe('Shortcut active.');
  handler({payload:{requested,armed:null}}); expect(button('custom-hotkey-status').textContent).toContain('not active');
  handler({payload:{requested,armed:requested}}); expect(button('custom-hotkey-status').textContent).toBe('Shortcut active.');
  settings.hotkey='Fn'; module.renderCustomHotkey(settings);
  expect(button('custom-hotkey-status').textContent).toBe('');
});


it('Windows capture rejects right Alt, accepts left Alt, and resets tracking between recordings', async () => {
  vi.spyOn(navigator, 'userAgent', 'get').mockReturnValue('Windows NT 10.0');
  const {module, settings} = await setup();
  button('custom-hotkey-record').click(); await settle();
  button('custom-hotkey-record').dispatchEvent(new KeyboardEvent('keydown', {code:'AltRight', altKey:true}));
  button('custom-hotkey-record').dispatchEvent(new KeyboardEvent('keydown', {code:'KeyK', altKey:true})); await settle();
  expect(button('custom-hotkey-status').textContent).toBe('Use left Alt; right Alt is reserved for typing.');
  expect(mocked.invoke.mock.calls.some(([cmd])=>cmd==='validate_custom_hotkey')).toBe(false);
  button('custom-hotkey-cancel').click(); await settle(); button('custom-hotkey-record').click(); await settle();
  button('custom-hotkey-record').dispatchEvent(new KeyboardEvent('keydown', {code:'AltLeft', altKey:true}));
  button('custom-hotkey-record').dispatchEvent(new KeyboardEvent('keydown', {code:'KeyK', altKey:true})); await settle();
  expect(button('custom-hotkey-save').disabled).toBe(false); button('custom-hotkey-save').click(); await settle();
  expect(settings.custom_hotkey?.alt).toBe(true); expect(module.formatHotkey(settings)).toBe('Left Alt + K');
});
it('Windows capture rejects AltGraph even when the initial right Alt event was missed', async () => {
  vi.spyOn(navigator, 'userAgent', 'get').mockReturnValue('Windows NT 10.0'); await setup();
  button('custom-hotkey-record').click(); await settle();
  const event = new KeyboardEvent('keydown', {code:'KeyK', altKey:true, ctrlKey:true});
  vi.spyOn(event, 'getModifierState').mockImplementation(key=>key==='AltGraph');
  button('custom-hotkey-record').dispatchEvent(event); await settle();
  expect(button('custom-hotkey-status').textContent).toBe('Use left Alt; right Alt is reserved for typing.');
  expect(button('custom-hotkey-save').disabled).toBe(true);
});
