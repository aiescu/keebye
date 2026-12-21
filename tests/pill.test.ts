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
