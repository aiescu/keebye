// @vitest-environment jsdom
import { readFileSync } from 'node:fs';
import { beforeEach, afterEach, test, expect, vi } from 'vitest';

const ipc = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn() }));
vi.mock('@tauri-apps/api/core', () => ({ invoke: ipc.invoke }));
vi.mock('@tauri-apps/api/event', () => ({ listen: ipc.listen }));

let events: Record<string, (event: { payload: unknown }) => void>;
const card = () => document.getElementById('ask') as HTMLElement;
const shown = () => card().querySelector('.ask-text') as HTMLElement;
async function settle() { for (let i = 0; i < 50; i++) await Promise.resolve(); }

/** Boot the pill with `pending` as the answer to the `ask_pending` snapshot. */
async function boot(pending: unknown = null) {
  document.documentElement.innerHTML = readFileSync('pill.html', 'utf8');
  ipc.invoke.mockImplementation(async (cmd: string) => {
    if (cmd === 'ask_pending') return typeof pending === 'function' ? pending() : pending;
    if (cmd === 'ask_dismiss') return true;
    if (cmd === 'effective_model_status') return { status: 'ready' };
    if (cmd === 'pipeline_snapshot') return { state: 'idle' };
    return { available: true, reason: 'ready' };
  });
  await import('../src/pill');
  await settle();
}

beforeEach(() => {
  vi.resetModules();
  vi.useFakeTimers();
  ipc.invoke.mockReset();
  events = {};
  ipc.listen.mockImplementation(async (name: string, fn: (event: { payload: unknown }) => void) => {
    events[name] = fn;
    return () => {};
  });
});
afterEach(() => { vi.clearAllTimers(); vi.useRealTimers(); });

test('the question card is hidden until an agent asks and hides again when the question ends', async () => {
  await boot();
  expect(card().hidden).toBe(true);

  events['ask-question']({ payload: { question: 'Which branch should I deploy?' } });
  expect(card().hidden).toBe(false);
  expect(shown().textContent).toBe('Which branch should I deploy?');

  events['ask-question']({ payload: { question: null } });
  expect(card().hidden).toBe(true);
  expect(shown().textContent).toBe('');
});

test('the question is shown as plain text, never parsed as markup', async () => {
  await boot();
  const hostile = '<img src=x onerror="window.pwned=1"><script>window.pwned=1</script><b>bold</b>';
  events['ask-question']({ payload: { question: hostile } });
  expect(shown().textContent).toBe(hostile);
  expect(shown().children.length).toBe(0);
  expect(document.querySelector('#ask img, #ask script, #ask b')).toBeNull();
  expect((window as unknown as { pwned?: number }).pwned).toBeUndefined();
});

test('a question longer than 500 characters is cut', async () => {
  await boot();
  events['ask-question']({ payload: { question: 'x'.repeat(900) } });
  expect(shown().textContent).toHaveLength(500);
});

test('the dismiss button asks the app to dismiss; the card follows the app, not the click', async () => {
  await boot();
  events['ask-question']({ payload: { question: 'Shall I continue?' } });
  (card().querySelector('.ask-dismiss') as HTMLButtonElement).click();
  await settle();
  expect(ipc.invoke).toHaveBeenCalledWith('ask_dismiss');
  expect(card().hidden).toBe(false);
  events['ask-question']({ payload: { question: null } });
  expect(card().hidden).toBe(true);
});

test('a question asked before the pill loaded is recovered at boot', async () => {
  await boot('Still waiting?');
  expect(card().hidden).toBe(false);
  expect(shown().textContent).toBe('Still waiting?');
});

test('a boot snapshot that is not a question shows nothing', async () => {
  await boot({ unexpected: true });
  expect(card().hidden).toBe(true);
});

test('the question card does not disturb the pill itself', async () => {
  await boot();
  const pill = document.getElementById('pill') as HTMLElement;
  const before = { state: pill.dataset.state, mode: pill.dataset.mode, rest: pill.dataset.rest };
  events['ask-question']({ payload: { question: 'Which branch?' } });
  expect({ state: pill.dataset.state, mode: pill.dataset.mode, rest: pill.dataset.rest }).toEqual(before);
  expect(pill.querySelector('.label')?.textContent).toBe('');
});

test('a question arriving while the card listener connects is recovered after registration', async () => {
  let connect!: () => void;
  const connected = new Promise<void>((resolve) => { connect = resolve; });
  let question: string | null = null;
  ipc.listen.mockImplementation(async (name, fn) => {
    if (name === 'ask-question') await connected;
    events[name] = fn;
    return () => {};
  });
  await boot(() => question);
  question = 'Which branch should I use?';
  expect(events['ask-question']).toBeUndefined();
  connect();
  await settle();
  expect(shown().textContent).toBe(question);
  expect(card().hidden).toBe(false);
});

test('a late pending check cannot hide the question recovered after a retry', async () => {
  let finish!: (value: null) => void;
  const old = new Promise<null>((resolve) => { finish = resolve; });
  let registrations = 0;
  let checks = 0;
  ipc.listen.mockImplementation(async (name, fn) => {
    if (name === 'ask-question' && ++registrations === 1) throw new Error('Try again');
    events[name] = fn;
    return () => {};
  });
  await boot(() => ++checks === 1 ? old : 'Where should I save it?');
  await vi.advanceTimersByTimeAsync(500);
  expect(shown().textContent).toBe('Where should I save it?');
  finish(null);
  await settle();
  expect(shown().textContent).toBe('Where should I save it?');
});
