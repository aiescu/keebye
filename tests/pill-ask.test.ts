// @vitest-environment jsdom
import { readFileSync } from 'node:fs';
import { beforeEach, afterEach, test, expect, vi } from 'vitest';

const ipc = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn() }));
vi.mock('@tauri-apps/api/core', () => ({ invoke: ipc.invoke }));
vi.mock('@tauri-apps/api/event', () => ({ listen: ipc.listen }));

let pendingNow: unknown;
let events: Record<string, (event: { payload: unknown }) => void>;
const card = () => document.getElementById('ask') as HTMLElement;
const shown = () => card().querySelector('.ask-text') as HTMLElement;
async function settle() { for (let i = 0; i < 50; i++) await Promise.resolve(); }

/** Boot the pill with `pending` as the answer to the `ask_pending` snapshot. */
async function changeQuestion(question: string | null, id = 1) {
  pendingNow = question === null ? null : { id, question };
  events['ask-question']({ payload: null });
  await settle();
}

async function boot(pending: unknown = null) {
  pendingNow = pending;
  document.documentElement.innerHTML = readFileSync('pill.html', 'utf8');
  ipc.invoke.mockImplementation(async (cmd: string) => {
    if (cmd === 'ask_pending') {
      const current = typeof pendingNow === 'function' ? await pendingNow() : pendingNow;
      return typeof current === 'string' ? { id: 1, question: current } : current;
    }
    if (cmd === 'ask_visibility') return 1500;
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

  await changeQuestion('Which branch should I deploy?');
  expect(card().hidden).toBe(false);
  expect(shown().textContent).toBe('Which branch should I deploy?');

  await changeQuestion(null);
  expect(card().hidden).toBe(true);
  expect(shown().textContent).toBe('');
});

test('the question is shown as plain text, never parsed as markup', async () => {
  await boot();
  const hostile = '<img src=x onerror="window.pwned=1"><script>window.pwned=1</script><b>bold</b>';
  await changeQuestion(hostile);
  expect(shown().textContent).toBe(hostile);
  expect(shown().children.length).toBe(0);
  expect(document.querySelector('#ask img, #ask script, #ask b')).toBeNull();
  expect((window as unknown as { pwned?: number }).pwned).toBeUndefined();
});

test('a question takes its direction from its own text, as the live preview does', async () => {
  await boot();
  await changeQuestion('האם למחוק את הטבלה users?');
  expect(shown().dir).toBe('auto');
  expect(document.querySelector<HTMLElement>('.preview')!.dir).toBe('auto');
});

test('a question longer than 500 characters is cut', async () => {
  await boot();
  await changeQuestion('x'.repeat(900));
  expect(shown().textContent).toHaveLength(500);
});

test('a question is counted in characters, so one full of emoji is shown to its end', async () => {
  await boot();
  const question = '🗑'.repeat(496) + ' OK?';
  await changeQuestion(question);
  expect(shown().textContent).toBe(question);
});

test('the card has no line limit, wraps long words and scrolls what still does not fit', () => {
  const css = readFileSync('src/pill.css', 'utf8');
  const rule = (selector: string) => css.split(`\n${selector} {`)[1].split('}')[0];
  expect(rule('.ask-text')).not.toMatch(/line-clamp|overflow: hidden|text-overflow/);
  expect(rule('.ask-text')).toContain('overflow-wrap: anywhere;');
  // Above the pill the card may use all of its half of the window, and no more.
  expect(rule('.ask')).toContain('bottom: calc(50% + 24px);');
  expect(rule('.ask')).toContain('max-height: calc(50% - 24px);');
  expect(rule('.ask-text')).toContain('overflow-y: auto;');
  // A styled bar is always drawn. The Mac's own hides until you scroll.
  expect(rule('.ask-text::-webkit-scrollbar')).toContain('width:');
  expect(rule('.ask-text::-webkit-scrollbar-thumb')).toContain('background:');
});

test('the app is told where the painted card is, so only the card takes clicks', async () => {
  await boot();
  vi.stubGlobal('innerWidth', 560);
  vi.stubGlobal('innerHeight', 640);
  card().getBoundingClientRect = () => new DOMRect(60, 200, 440, 100);
  await changeQuestion('Which branch?', 4);
  await vi.advanceTimersByTimeAsync(60);
  expect(ipc.invoke).toHaveBeenCalledWith('ask_visibility', {
    id: 4, visible: true, card: [60 / 560, 200 / 640, 500 / 560, 300 / 640],
  });
  vi.unstubAllGlobals();
});

test('the dismiss button asks the app to dismiss; the card follows the app, not the click', async () => {
  await boot();
  await changeQuestion('Shall I continue?');
  (card().querySelector('.ask-dismiss') as HTMLButtonElement).click();
  await settle();
  expect(ipc.invoke).toHaveBeenCalledWith('ask_dismiss', { id: 1 });
  expect(card().hidden).toBe(false);
  await changeQuestion(null);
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
  await changeQuestion('Which branch?');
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

test('the accessible status warns about routing without announcing an agent’s private text', async () => {
  await boot('Private question');
  const status = document.getElementById('pill-status')!;
  expect(status.textContent).toContain('agent is waiting');
  expect(status.textContent).not.toContain('Private');
  events['model-status']({ payload: null });
  await settle();
  expect(status.textContent).toContain('agent is waiting');
  await changeQuestion(null);
  expect(status.textContent).toBe('Ready to dictate');
  await changeQuestion('Another secret question', 2);
  expect(status.textContent).toContain('agent is waiting');
  events['pill-state']({ payload: 'recording' });
  expect(status.textContent).toContain('Agent question open');
  expect(status.textContent).not.toContain('secret');
});

test('a pending question never selects the destination of a recording', async () => {
  await boot();
  const label = document.querySelector('#pill .label')!;
  const status = document.getElementById('pill-status')!;
  events['pill-state']({ payload: { state: 'recording', destination: 'claude' } });
  await changeQuestion('Private question');
  expect(label.textContent).toBe('Claude draft 0:00');
  expect(status.textContent).toContain('Agent question open');
  expect(status.textContent).not.toContain('Private');
  events['pill-state']({ payload: 'idle' });
  events['pill-state']({ payload: 'recording' });
  expect(label.textContent).toBe('Listening 0:00');
  events['pill-state']({ payload: { state: 'idle' } });
  events['pill-state']({ payload: { state: 'recording', destination: 'answer' } });
  expect(label.textContent).toBe('Reply to agent 0:00');
  expect(status.textContent).toBe('Recording your reply to the agent. Press Escape to cancel.');
});

test('only a painted card inside the resized window can start the grace period', async () => {
  await boot();
  let top = -20;
  card().getBoundingClientRect = () => new DOMRect(10, top, 400, 60);
  await changeQuestion('First card', 7);
  await vi.advanceTimersByTimeAsync(60);
  expect(ipc.invoke).not.toHaveBeenCalledWith('ask_visibility', expect.objectContaining({ id: 7, visible: true }));
  top = 5;
  window.dispatchEvent(new Event('resize'));
  await changeQuestion('Replacement', 8);
  expect(ipc.invoke).not.toHaveBeenCalledWith('ask_visibility', expect.objectContaining({ id: 8, visible: true }));
  await vi.advanceTimersByTimeAsync(60);
  expect(ipc.invoke).not.toHaveBeenCalledWith('ask_visibility', expect.objectContaining({ id: 7, visible: true }));
  expect(ipc.invoke).toHaveBeenCalledWith('ask_visibility', expect.objectContaining({ id: 8, visible: true }));
  expect(card().querySelector('.ask-hint')?.textContent).toContain('Wait');
  await vi.advanceTimersByTimeAsync(1500);
  expect(card().querySelector('.ask-hint')?.textContent).toContain('answers this agent');
  window.dispatchEvent(new Event('pagehide'));
  expect(ipc.invoke).toHaveBeenCalledWith('ask_visibility', { id: 8, visible: false });
});

test('permanent listener failure cannot acknowledge an unseen question', async () => {
  ipc.listen.mockImplementation(async (name, fn) => {
    if (name === 'ask-question') throw new Error('unavailable');
    events[name] = fn;
    return () => {};
  });
  await boot();
  await vi.advanceTimersByTimeAsync(10_000);
  pendingNow = { id: 2, question: 'Unseen' };
  await vi.advanceTimersByTimeAsync(5_000);
  expect(card().hidden).toBe(true);
  expect(ipc.invoke).not.toHaveBeenCalledWith('ask_visibility', expect.anything());
});

test('a translated reply suspends voice routing until a freshly painted retry', async () => {
  await boot();
  card().getBoundingClientRect = () => new DOMRect(10, 5, 400, 60);
  await changeQuestion('Private question', 34);
  await vi.advanceTimersByTimeAsync(60);
  const acknowledgements = () => ipc.invoke.mock.calls.filter(([cmd, arg]) =>
    cmd === 'ask_visibility' && arg.id === 34 && arg.visible).length;
  const before = acknowledgements();
  const status = document.getElementById('pill-status')!;
  const hint = card().querySelector('.ask-hint')!;
  pendingNow = { id: 34, question: 'Private question', review: true };
  events['ask-question']({ payload: null });
  await settle();
  window.dispatchEvent(new Event('resize'));
  await vi.advanceTimersByTimeAsync(3000);
  expect(hint.textContent).toContain('Review');
  expect(hint.textContent).toContain('cursor');
  expect(status.textContent).toContain('Review');
  expect(status.textContent).not.toContain('Private');
  expect(acknowledgements()).toBe(before);
  events['pill-state']({ payload: 'recording' });
  expect(status.textContent).not.toContain('Agent question open');
  events['pill-state']({ payload: 'idle' });
  await changeQuestion('Private question', 34);
  expect(hint.textContent).toContain('Wait');
  await vi.advanceTimersByTimeAsync(1700);
  expect(hint.textContent).toContain('answers this agent');
  expect(acknowledgements()).toBe(before + 1);
});

test('a late launch with a staged translation never arms the question', async () => {
  await boot({ id: 9, question: 'Where?', review: true });
  await vi.advanceTimersByTimeAsync(2100);
  expect(card().querySelector('.ask-hint')?.textContent).toContain('Review');
  expect(ipc.invoke).not.toHaveBeenCalledWith('ask_visibility', expect.objectContaining({ id: 9, visible: true }));
  await changeQuestion(null);
  expect(document.getElementById('pill-status')!.textContent).not.toContain('Review');
});
