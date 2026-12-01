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

beforeEach(async () => {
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
  await import('../src/pill');
  await settle();
});
afterEach(() => {
  vi.clearAllTimers();
  vi.useRealTimers();
});

test('the words heard so far show while recording and go when it ends', () => {
  events['pill-state']({ payload: 'recording' });
  expect(preview().textContent).toBe('');
  events['live-preview']({ payload: { text: '…has to go out on Monday morning' } });
  expect(preview().textContent).toBe('…has to go out on Monday morning');
  // The label keeps saying what the pill is doing.
  expect(document.querySelector('.label')?.textContent).toBe('Listening 0:00');

  events['pill-state']({ payload: 'transcribing' });
  expect(preview().textContent).toBe('');
});

test('a preview is plain text, never markup', () => {
  events['pill-state']({ payload: 'recording' });
  events['live-preview']({ payload: { text: '<img src=x onerror=alert(1)> and <b>bold</b>' } });
  expect(preview().children.length).toBe(0);
  expect(preview().textContent).toBe('<img src=x onerror=alert(1)> and <b>bold</b>');
});

test('a preview arriving outside a recording is dropped, and an empty one clears', () => {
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
