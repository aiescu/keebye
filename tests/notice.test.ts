// @vitest-environment jsdom
import { readFileSync } from 'node:fs';
import { beforeEach, afterEach, test, expect, vi } from 'vitest';

const ipc = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn() }));
vi.mock('@tauri-apps/api/core', () => ({ invoke: ipc.invoke }));
vi.mock('@tauri-apps/api/event', () => ({ listen: ipc.listen }));

let now: unknown;
let events: Record<string, () => void>;
const root = () => document.getElementById('notice') as HTMLElement;
const said = () => document.getElementById('notice-status')!.textContent;
const buttons = () => [...root().querySelectorAll('button')];
const press = (label: string) => buttons().find(button => button.textContent === label)!.click();
const calls = (command: string) => ipc.invoke.mock.calls.filter(([name]) => name === command).map(([, args]) => args);
async function settle() { for (let i = 0; i < 50; i++) await Promise.resolve(); }

const run = (id: string, name = 'Claude Code', project = 'harbor-web', kind = 'terminal') => ({ id, name, project, kind });
const card = (over: object = {}) => ({
  id: 1, kind: 'needs_you', title: 'Claude Code needs an answer', runs: [run('a')], more: 0, question: null, ...over,
});

async function show(next: object | null, figures = true) {
  now = { card: next, figures };
  events['notice-changed']();
  await settle();
}

beforeEach(async () => {
  vi.resetModules();
  vi.useFakeTimers();
  vi.stubGlobal('requestAnimationFrame', (then: FrameRequestCallback) => setTimeout(() => then(0), 16));
  events = {};
  now = { card: null, figures: true };
  ipc.invoke.mockReset();
  ipc.invoke.mockImplementation(async (command: string) => (command === 'notice_card' ? (typeof now === 'function' ? now() : now) : undefined));
  ipc.listen.mockImplementation(async (name: string, then: () => void) => { events[name] = then; return () => {}; });
  document.documentElement.innerHTML = readFileSync('notice.html', 'utf8');
  await import('../src/notice');
  await settle();
});
afterEach(() => { vi.clearAllTimers(); vi.useRealTimers(); vi.unstubAllGlobals(); });

test('the card says who, what and where, and goes when the app takes it away', async () => {
  expect(root().hidden).toBe(true);
  await show(card());
  expect(root().hidden).toBe(false);
  expect(root().querySelector('.title')!.textContent).toBe('Claude Code needs an answer');
  expect(root().querySelector('.project')!.textContent).toBe('harbor-web');
  expect(root().querySelector('.question')).toBeNull();
  await show(null);
  expect(root().hidden).toBe(true);
  expect(root().textContent).toBe('');
});

test('a question stands there as plain text, never as markup', async () => {
  const hostile = '<img src=x onerror="window.pwned=1"><b>Ship it?</b>';
  await show(card({ question: hostile }));
  expect(root().querySelector('.question')!.textContent).toBe(hostile);
  expect(root().querySelector('.question')!.children.length).toBe(0);
});

test('Open and Later name the card they were pressed on, once', async () => {
  await show(card({ id: 7 }));
  expect(buttons().map(button => button.textContent)).toEqual(['Later', 'Open']);
  press('Open');
  press('Open');
  press('Later');
  await settle();
  expect(calls('notice_open')).toEqual([{ card: 7, run: 'a' }]);
  expect(calls('notice_later')).toEqual([]);
  await show(card({ id: 8, runs: [run('b')] }));
  press('Later');
  expect(calls('notice_later')).toEqual([{ card: 8 }]);
});

test('a press that did not arrive can be repeated', async () => {
  await show(card());
  ipc.invoke.mockRejectedValueOnce(new Error('gone'));
  press('Later');
  await settle();
  press('Later');
  expect(calls('notice_later')).toHaveLength(2);
});

test('several share the card, each opens its own, and the others are a number', async () => {
  await show(card({ title: '5 agents need you', runs: [run('a'), run('b', 'Codex', 'calc'), run('c', 'Planner', 'notes')], more: 2 }));
  const rows = [...root().querySelectorAll<HTMLButtonElement>('.run')];
  expect(rows.map(row => row.getAttribute('aria-label'))).toEqual(['Open Claude Code, harbor-web', 'Open Codex, calc', 'Open Planner, notes']);
  expect(root().querySelector('.more')!.textContent).toBe('and 2 more in the Factory');
  rows[1].click();
  expect(calls('notice_open')).toEqual([{ card: 1, run: 'b' }]);
});

test('a screen reader hears each notice once', async () => {
  const heard: string[] = [];
  new MutationObserver(() => { if (said()) heard.push(said()!); }).observe(document.getElementById('notice-status')!, { childList: true });
  await show(card());
  await show(card());
  await show(card({ runs: [run('a'), run('b')], title: '2 agents need you' }));
  await show(null);
  await show(card({ id: 2 }));
  expect(heard).toEqual([
    'Claude Code needs an answer, harbor-web', '2 agents need you', 'Claude Code needs an answer, harbor-web',
  ]);
});

test('the app hears where the card stands, only after it is drawn', async () => {
  const box = (left: number, top: number, right: number, bottom: number) => () => ({ left, top, right, bottom }) as DOMRect;
  vi.stubGlobal('innerWidth', 500);
  vi.stubGlobal('innerHeight', 200);
  root().getBoundingClientRect = box(50, 100, 450, 180);
  await show(card());
  expect(calls('notice_area')).toEqual([]);
  vi.advanceTimersByTime(32);
  expect(calls('notice_area')).toEqual([{ card: 1, area: [0.1, 0.5, 0.9, 0.9] }]);
  await show(null);
  vi.advanceTimersByTime(100);
  expect(calls('notice_area')).toHaveLength(1);
});

test('an answer that comes late does not bring back an older card', async () => {
  let late!: (value: unknown) => void;
  now = () => new Promise(done => { late = done; });
  events['notice-changed']();
  await settle();
  await show(card({ id: 2, title: 'Codex is ready', kind: 'ready' }));
  late({ card: card(), figures: true });
  await settle();
  expect(root().querySelector('.title')!.textContent).toBe('Codex is ready');
});

test('a plain terminal shows the mark of its agent, the mini form shows none', async () => {
  await show(card());
  expect(root().querySelector<HTMLImageElement>('.stage img')!.src).toContain('/icons/apps/claude-code.png');
  await show(card(), false);
  expect(root().querySelector('.stage')).toBeNull();
  expect(root().querySelector('.title')).not.toBeNull();
  expect(buttons()).toHaveLength(2);
});

const figure = () => root().querySelector<HTMLElement>('.figure')!;

test('Kee stands on the card of its chat and looks up once', async () => {
  const kee = [run('c-1', 'Kee', '', 'chat')];
  await show(card({ title: 'Kee needs an answer', runs: kee }));
  expect(figure().dataset).toMatchObject({ size: 'notice', state: 'resting' });
  await vi.advanceTimersByTimeAsync(40);
  expect(figure().dataset.state).toBe('needs_you');
  // The title says who and what, so nobody hears it twice.
  expect(figure().closest('[aria-hidden="true"]')).not.toBeNull();
  // A chat without a folder has no second line.
  expect(root().querySelector('.project')).toBeNull();
  expect(said()).toBe('Kee needs an answer');
  // The same card with news: it is awake already.
  await show(card({ title: 'Kee needs an answer', runs: kee, question: 'Which way?' }));
  expect(figure().dataset.state).toBe('needs_you');
  await show(card({ id: 2, kind: 'ready', title: 'Kee is ready', runs: kee }));
  await vi.advanceTimersByTimeAsync(40);
  expect(figure().dataset.state).toBe('ready');
});

test('on a shared card Kee stands small in its line, and an agent in a terminal shows its mark', async () => {
  await show(card({ runs: [run('c-1', 'Kee', '', 'chat'), run('b', 'Codex', 'notes')] }));
  expect(root().querySelectorAll('.figure')).toHaveLength(1);
  expect(figure().dataset).toMatchObject({ size: 'row', state: 'needs_you' });
  expect(root().querySelectorAll('.stage img')).toHaveLength(1);
  expect(buttons().map(one => one.getAttribute('aria-label')).filter(Boolean)).toEqual(['Open Kee', 'Open Codex, notes']);
  await show(card({ runs: [run('c-1', 'Kee', '', 'chat')] }), false);
  expect(figure()).toBeNull();
});

test('the last word before a silence has nothing to press', async () => {
  await show(card({ kind: 'quiet', title: 'Quiet until you open the Factory', runs: [] }));
  expect(root().textContent).toBe('Quiet until you open the Factory');
  expect(buttons()).toEqual([]);
});

test('every button says what it does', async () => {
  await show(card({ runs: [run('a'), run('b')] }));
  expect(buttons().every(button => button.dataset.hover)).toBe(true);
  await show(card({ id: 2 }));
  expect(buttons().every(button => button.dataset.hover)).toBe(true);
});

test('it arrives within 0.4 seconds, and stands still with reduced motion', () => {
  const css = readFileSync('src/notice.css', 'utf8');
  const [, ms] = css.match(/animation: arrive (\d+)ms/)!;
  expect(Number(ms)).toBeLessThanOrEqual(400);
  expect(css.replace(/@media \(prefers-reduced-motion: no-preference\) \{[^@]*/g, '')).not.toMatch(/\banimation:|\btransition:/);
});

/** Speakers that write down each tone. */
function speakers() {
  const heard: { start: number; stop: number; loudest: number; closed: boolean }[] = [];
  vi.stubGlobal('AudioContext', class {
    currentTime = 0;
    destination = {};
    tone = { start: -1, stop: -1, loudest: 0, closed: false };
    constructor() { heard.push(this.tone); }
    resume = async () => {};
    close = async () => { this.tone.closed = true; };
    createGain = () => {
      const level = (value: number) => { this.tone.loudest = Math.max(this.tone.loudest, value); };
      return { connect: (next: unknown) => next, gain: { setValueAtTime: level, linearRampToValueAtTime: level, exponentialRampToValueAtTime: level } };
    };
    createOscillator = () => ({
      frequency: { value: 0 }, connect: (next: unknown) => next,
      start: () => { this.tone.start = 0; }, stop: (at: number) => { this.tone.stop = at; },
    });
  });
  return heard;
}

test('one short soft tone comes with a card that asks for it, and never again with the same card', async () => {
  const heard = speakers();
  await show(card({ tone: false }));
  expect(heard).toEqual([]);
  await show(card({ id: 2, tone: true }));
  expect(heard).toHaveLength(1);
  expect(heard[0].start).toBe(0);
  expect(heard[0].stop).toBeLessThanOrEqual(0.6);
  expect(heard[0].loudest).toBeLessThanOrEqual(0.1);
  // One more agent on the same card, and the card after a dictation.
  await show(card({ id: 2, tone: true, title: '2 agents need you', runs: [run('a'), run('b')] }));
  await show(null);
  await show(card({ id: 2, tone: true }));
  expect(heard).toHaveLength(1);
});

test('the tone ends with its card, so that no recording hears it', async () => {
  const heard = speakers();
  await show(card({ tone: true }));
  expect(heard[0].closed).toBe(false);
  await show(null);
  expect(heard[0].closed).toBe(true);
});

test('a computer without speakers still shows the card', async () => {
  vi.stubGlobal('AudioContext', class { constructor() { throw new Error('no device'); } });
  await show(card({ tone: true }));
  expect(root().hidden).toBe(false);
  expect(buttons().map(button => button.textContent)).toEqual(['Later', 'Open']);
});
