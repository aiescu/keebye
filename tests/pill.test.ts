// @vitest-environment jsdom
import { readFileSync } from 'node:fs';
import { beforeEach, afterEach, test, expect, vi } from 'vitest';

const ipc = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn() }));
vi.mock('@tauri-apps/api/core', () => ({ invoke: ipc.invoke }));
vi.mock('@tauri-apps/api/event', () => ({ listen: ipc.listen }));

let events: Record<string, (event: { payload: unknown }) => void>;
const preview = () => document.querySelector('.preview') as HTMLElement;
async function settle() {
  for (let i = 0; i < 50; i++) await Promise.resolve();
}

beforeEach(() => {
  vi.resetModules();
  vi.useFakeTimers();
  events = {};
  ipc.invoke.mockReset();
  ipc.listen.mockImplementation(async (name, fn) => {
    events[name] = fn;
    return () => {};
  });
  ipc.invoke.mockImplementation(async (cmd) =>
    cmd === 'effective_model_status'
      ? { status: 'ready' }
      : cmd === 'pipeline_snapshot'
        ? { state: 'idle' }
        : { available: true, reason: 'ready' },
  );
  document.documentElement.innerHTML = readFileSync('pill.html', 'utf8');
});
async function boot() {
  await import('../src/pill');
  await settle();
}
afterEach(() => {
  vi.clearAllTimers();
  vi.useRealTimers();
});

test('the words heard so far show while recording and go when it ends', async () => {
  await boot();
  events['pill-state']({ payload: 'recording' });
  expect(preview().textContent).toBe('');
  events['live-preview']({ payload: { text: '…has to go out on Monday morning' } });
  expect(preview().textContent).toBe('…has to go out on Monday morning');
  // The label keeps saying what the pill is doing.
  expect(document.querySelector('.label')?.textContent).toBe('Listening 0:00');

  events['pill-state']({ payload: 'transcribing' });
  expect(preview().textContent).toBe('');
});

test('a preview is plain text, never markup', async () => {
  await boot();
  events['pill-state']({ payload: 'recording' });
  events['live-preview']({ payload: { text: '<img src=x onerror=alert(1)> and <b>bold</b>' } });
  expect(preview().children.length).toBe(0);
  expect(preview().textContent).toBe('<img src=x onerror=alert(1)> and <b>bold</b>');
});

test('a preview arriving outside a recording is dropped, and an empty one clears', async () => {
  await boot();
  events['live-preview']({ payload: { text: 'late words' } });
  expect(preview().textContent).toBe('');

  events['pill-state']({ payload: 'recording' });
  events['live-preview']({ payload: { text: 'some words' } });
  events['live-preview']({ payload: { text: '' } });
  expect(preview().textContent).toBe('');

  events['pill-state']({ payload: 'idle' });
  events['live-preview']({ payload: { text: 'after the end' } });
  expect(preview().textContent).toBe('');
});

const pill = () => document.getElementById('pill') as HTMLElement;
const label = () => pill().querySelector('.label')?.textContent;
const state = (payload: string) => events['pill-state']({ payload });

test('an error survives the return to idle but cannot cover the next dictation', async () => {
  await boot();
  state('recording');
  events['session-error']({ payload: { message: 'No sound detected' } });
  state('idle');
  expect(label()).toBe('No sound detected');
  expect(pill().dataset.state).toBe('idle');

  await vi.advanceTimersByTimeAsync(450);
  state('recording');
  expect(pill().dataset.mode).toBe('status');
  expect(label()).toBe('Listening 0:00');
  events['live-preview']({ payload: { text: 'New words' } });
  expect(preview().textContent).toBe('New words');
  await vi.advanceTimersByTimeAsync(2500);
  expect(label()).toBe('Listening 0:02');
});

test('recording clock starts with the gesture, ignores duplicate states and stops on release', async () => {
  await boot();
  expect(vi.getTimerCount()).toBe(0);
  await vi.advanceTimersByTimeAsync(425);
  state('recording');
  await vi.advanceTimersByTimeAsync(700);
  state('recording');
  await vi.advanceTimersByTimeAsync(300);
  expect(label()).toBe('Listening 0:01');
  await vi.advanceTimersByTimeAsync(60_000);
  expect(label()).toBe('Listening 1:01');
  state('transcribing');
  expect(vi.getTimerCount()).toBe(0);
  expect(label()).toBe('Transcribing…');
  state('idle');
  expect(vi.getTimerCount()).toBe(0);
});

test('pipeline listener recovery reconciles a recording that ended during disconnection', async () => {
  let connected = false;
  ipc.listen.mockImplementation(async (name, fn) => {
    if (name === 'pill-state' && !connected) throw new Error('Offline');
    events[name] = fn;
    return () => {};
  });
  ipc.invoke.mockImplementation(async (cmd) => {
    if (cmd === 'pipeline_snapshot') return { state: connected ? 'idle' : 'recording' };
    if (cmd === 'effective_model_status') return { status: 'ready' };
    return { available: true, reason: 'ready' };
  });
  await boot();
  expect(label()).toContain('status unavailable');
  connected = true;
  await vi.advanceTimersByTimeAsync(1000);
  expect(pill().dataset.state).toBe('idle');
  expect(pill().dataset.rest).toBe('mic');
  expect(label()).toBe('');
});

const meter = () => [...document.querySelectorAll<HTMLElement>('.bars span')].map(
  (bar) => Number(bar.style.transform.match(/scaleY\(([\d.]+)\)/)?.[1] ?? 0),
);
const sound = (payload: number) => events['audio-level']({ payload });

test('the meter tracks the recent sound envelope, making quiet speech visible without clipping', async () => {
  await boot();
  state('recording');
  // Normalized RMS samples from a quiet room, quiet speech, normal speech and a loud peak.
  [0.0007, 0.007, 0.08, 1].forEach(sound);
  const [noise, quiet, speech, peak] = meter().slice(-4);
  expect(noise).toBeLessThanOrEqual(0.2);
  expect(quiet).toBeGreaterThan(0.35);
  expect(speech).toBeGreaterThan(quiet);
  expect(speech).toBeLessThan(peak);
  expect(peak).toBe(1);
  [NaN, Infinity, -0.5, 0].forEach(sound);
  expect(meter().slice(-4)).toEqual([noise, noise, noise, noise]);
});

test('a late sample or interrupted input cannot leave a previous recording on the meter', async () => {
  await boot();
  sound(0.4);
  state('recording');
  const blank = meter();
  expect(blank.every((bar) => bar === 0)).toBe(true);
  sound(0.2);
  expect(meter()).not.toEqual(blank);
  await vi.advanceTimersByTimeAsync(2000);
  expect(meter()).toEqual(blank);
  sound(0.2);
  state('transcribing');
  sound(0.3);
  expect(meter()).toEqual(blank);
  state('recording');
  expect(meter()).toEqual(blank);
});

test.each(['updating', 'transcribing'])('a snapshot-only %s state clears when availability returns', async (phase) => {
  let current = 'idle';
  ipc.invoke.mockImplementation(async (cmd) => {
    if (cmd === 'pipeline_snapshot') return { state: current };
    if (cmd === 'effective_model_status') return { status: 'ready' };
    return { available: true, reason: 'ready' };
  });
  await boot();
  current = phase;
  events['dictation-availability']({ payload: { available: false, reason: 'busy' } });
  await settle();
  expect(pill().dataset.state).toBe(phase);
  // The updater never sends a pill-state event. The session worker may also
  // have sent idle just before releasing its busy reservation.
  current = 'idle';
  events['dictation-availability']({ payload: { available: true, reason: 'ready' } });
  await settle();
  expect(pill().dataset.state).toBe('idle');
  expect(pill().dataset.rest).toBe('mic');
});

test('status changes are announced once, without the running clock or dictated words', async () => {
  await boot();
  const status = document.querySelector('[role="status"]') as HTMLElement;
  expect(status?.textContent).toBe('Ready to dictate');
  state('recording');
  expect(status.textContent).toBe('Listening. Press Escape to cancel.');
  const announcement = status.firstChild;
  events['live-preview']({ payload: { text: 'a private dictation' } });
  events['dictation-availability']({ payload: { available: false, reason: 'busy' } });
  await vi.advanceTimersByTimeAsync(3000);
  expect(label()).toBe('Listening 0:03');
  expect(status.firstChild).toBe(announcement);
  expect(status.textContent).toBe('Listening. Press Escape to cancel.');
  state('transcribing');
  expect(status.textContent).toBe('Transcribing…');
  events['inject-fallback']({ payload: null });
  state('idle');
  expect(status.textContent).toBe('Text left on clipboard — paste manually');
  await vi.advanceTimersByTimeAsync(3000);
  expect(status.textContent).toBe('Dictation is busy');
});

test('the widget gives a warning near the five-minute recording limit', async () => {
  await boot();
  state('recording');
  await vi.advanceTimersByTimeAsync(270_000);
  expect(label()).toBe('Listening 4:30 / 5:00');
  expect(document.querySelector('[role="status"]')?.textContent).toMatch(/five minutes/);
  state('idle');
  state('recording');
  expect(label()).toBe('Listening 0:00');
});

test('a dropped meter or preview registration recovers without blocking the status indicator', async () => {
  let meterAttempts = 0;
  let previewAttempts = 0;
  ipc.listen.mockImplementation(async (name, fn) => {
    if (name === 'audio-level' && ++meterAttempts === 1) throw new Error('Try again');
    if (name === 'live-preview' && ++previewAttempts === 1) throw new Error('Try again');
    events[name] = fn;
    return () => {};
  });
  await boot();
  expect(pill().dataset.rest).toBe('mic');
  state('recording');
  await vi.advanceTimersByTimeAsync(500);
  expect(meterAttempts).toBe(2);
  expect(previewAttempts).toBe(2);
  sound(0.1);
  expect(meter().some((bar) => bar > 0.5)).toBe(true);
  events['live-preview']({ payload: { text: 'Recovered words' } });
  expect(preview().textContent).toBe('Recovered words');
  expect(label()).toBe('Listening 0:00');
});

test('model setup completing during listener registration cannot leave a stale progress label', async () => {
  let connect!: () => void;
  const connected = new Promise<void>((resolve) => { connect = resolve; });
  let ready = false;
  ipc.listen.mockImplementation(async (name, fn) => {
    if (name === 'model-status') await connected;
    events[name] = fn;
    return () => {};
  });
  ipc.invoke.mockImplementation(async (cmd) => {
    if (cmd === 'effective_model_status') return ready ? { status: 'ready' } : { status: 'downloading', pct: 96 };
    if (cmd === 'pipeline_snapshot') return { state: 'idle' };
    return { available: true, reason: 'ready' };
  });
  await boot();
  expect(events['model-status']).toBeUndefined();
  ready = true;
  connect();
  await settle();
  expect(pill().dataset.rest).toBe('mic');
});

test('the model is pending rather than failed until the first status query returns', async () => {
  let finish!: (value: { status: string }) => void;
  const status = new Promise<{ status: string }>((resolve) => { finish = resolve; });
  ipc.invoke.mockImplementation(async (cmd) => {
    if (cmd === 'effective_model_status') return status;
    if (cmd === 'pipeline_snapshot') return { state: 'idle' };
    return { available: true, reason: 'ready' };
  });
  await boot();
  expect(label()).toContain('Checking');
  state('recording');
  finish({ status: 'ready' });
  await settle();
  expect(label()).toBe('Listening 0:00');
  state('idle');
  expect(pill().dataset.rest).toBe('mic');
});

test('blocked cloud access calls for a local choice and clears on engine change', async () => {
  let speech = { model: 'cloud', status: 'error' };
  ipc.invoke.mockImplementation(async cmd => {
    if (cmd === 'effective_model_status') return speech;
    if (cmd === 'pipeline_snapshot') return { state: 'idle' };
    return { available: true, reason: 'ready' };
  });
  await boot();
  expect(label()).toContain('Choose an on-device engine');
  expect(label()).not.toContain('download');
  speech = { model: 'parakeet_int8', status: 'error' };
  events['settings-changed']({ payload: null });
  await settle();
  expect(label()).toContain('download');
  speech = { model: 'cloud', status: 'ready' };
  events['auth-state-changed']({ payload: null });
  await settle();
  expect(pill().dataset.rest).toBe('mic');
});
