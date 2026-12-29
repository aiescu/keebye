// @vitest-environment jsdom
import { readFileSync } from 'node:fs';
import { expect, test, vi } from 'vitest';
import { listen } from '@tauri-apps/api/event';
import { lostClicks } from './first-click';
import { appName } from '../src/app-name';

const { invoke, session } = vi.hoisted(() => ({
  invoke: vi.fn(),
  session: vi.fn().mockResolvedValue({ authenticated: true, session_revision: 4 }),
}));
vi.mock('@tauri-apps/api/core', () => ({
  invoke: (cmd: string, ...args: unknown[]) => cmd === 'auth_get_state' ? session() : invoke(cmd, ...args),
}));
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn() }));

test('history labels identify Windows apps and macOS bundles', () => {
  expect(appName('Code.exe')).toBe('Code');
  expect(appName('C:\\Apps\\WindowsTerminal.EXE')).toBe('WindowsTerminal');
  expect(appName('com.apple.terminal')).toBe('Terminal');
  // Floating panels that take dictation without being the front app.
  expect(appName('com.apple.Spotlight')).toBe('Spotlight');
  expect(appName('com.raycast.macos')).toBe('Raycast');
  expect(appName('com.apple.notificationcenterui')).toBe('Notification Center');
});

test('History promises to save text only while it is on, and does not offer to change the 30 days', () => {
  document.documentElement.innerHTML = readFileSync('history.html', 'utf8');
  expect(document.querySelector('.hint')!.textContent!.trim())
    .toBe('While history is on in Settings, text stays on this device for 30 days and audio is discarded.');
});

test('older reads cannot replace newer search results or their empty state', async () => {
  document.documentElement.innerHTML = readFileSync('history.html', 'utf8');
  let finishList!: (items: unknown[]) => void;
  invoke.mockReturnValueOnce(new Promise(resolve => { finishList = resolve; }));
  await import('../src/history');
  const search = document.querySelector<HTMLInputElement>('#search')!;
  const list = document.querySelector('#list')!;
  const empty = document.querySelector<HTMLElement>('#empty')!;
  const item = { id: 1, created_at: 1700000000000, text: 'Recent note', engine: 'parakeet', target_bundle: 'Code.exe' };
  invoke.mockResolvedValueOnce([item, { ...item, id: 2, text: '[command] return' }]);
  search.value = 'Recent';
  search.dispatchEvent(new Event('input'));
  await vi.waitFor(() => expect(list.textContent).toContain('Recent note'));
  expect(list.querySelector('.app')?.textContent).toBe('Code');
  expect(list.querySelector('.app img')?.getAttribute("src")).toBe("/icons/apps/vscode.png");
  expect(list.querySelectorAll('.correct')).toHaveLength(1);
  finishList([]);
  await Promise.resolve();
  expect(list.textContent).toContain('Recent note');
  expect(empty.hidden).toBe(true);
  invoke.mockResolvedValueOnce([]);
  search.value = 'Missing';
  search.dispatchEvent(new Event('input'));
  await vi.waitFor(() => expect(empty.hidden).toBe(false));
  expect(empty.textContent).toContain('No matching');
  expect(list.childElementCount).toBe(0);
});

test('history distinguishes the December builds and preserves the translation route', async () => {
  vi.resetModules();
  document.documentElement.innerHTML = readFileSync('history.html', 'utf8');
  invoke.mockResolvedValueOnce(['parakeet_int8', 'parakeet_int8_202612', 'parakeet_fp32', 'canary', 'canary_202612'].map(
    (engine, id) => ({ id, engine, language: 'ro', translated: engine === 'canary_202612', created_at: 1700000000000, text: 'Recent note' }),
  ));
  await import('../src/history');
  await vi.waitFor(() => expect(document.querySelectorAll('#list .badge')).toHaveLength(5));
  expect(Array.from(document.querySelectorAll('#list .badge'), badge => badge.textContent))
    .toEqual(['Parakeet Standard', 'Parakeet · Dec 2026', 'Parakeet Max', 'Canary Multilingual · ro', 'Canary · Dec 2026 · ro → en']);
});

test('History and Search offer copy-only editing for translated tasks and approved replies', async () => {
  vi.resetModules();
  document.documentElement.innerHTML = readFileSync('history.html', 'utf8');
  const item = { created_at: 1700000000000, language: 'ro', translated: true };
  const task = { ...item, id: 7, text: 'Fix the tests', engine: 'canary', target_bundle: 'Factory' };
  const reply = { ...item, id: 6, text: 'Use the second option', engine: 'canary_202612', target_bundle: 'Agent question' };
  invoke.mockReset().mockResolvedValueOnce([task, { ...reply, translated: false }]).mockResolvedValueOnce([reply]);
  vi.mocked(listen).mockClear();
  await import('../src/history');
  const buttons = () => document.querySelectorAll<HTMLButtonElement>('#list .correct');
  const editor = () => document.querySelector<HTMLTextAreaElement>('#translation-copy');
  await vi.waitFor(() => expect(buttons()).toHaveLength(2));
  buttons()[0].click();
  expect(editor()?.value).toBe(task.text);
  expect(document.querySelector('#save-correction')).toBeNull();
  document.getElementById('cancel-correction')!.click();
  buttons()[1].click();
  expect(document.querySelector('#save-correction')).not.toBeNull();
  document.getElementById('cancel-correction')!.click();
  const search = document.querySelector<HTMLInputElement>('#search')!;
  search.value = 'option';
  search.dispatchEvent(new Event('input'));
  await vi.waitFor(() => expect(buttons()).toHaveLength(1));
  buttons()[0].click();
  const field = editor()!;
  expect(field.value).toBe(reply.text);
  field.value = 'Private edit';
  const onAuth = vi.mocked(listen).mock.calls.find(([name]) => name === 'auth-state-changed')![1];
  onAuth({ event: 'auth-state-changed', id: 1, payload: { authenticated: true, session_revision: 4 } });
  expect(editor()?.value).toBe('Private edit');
  onAuth({ event: 'auth-state-changed', id: 1, payload: { authenticated: false, session_revision: 5 } });
  expect(field.value).toBe('');
  expect(editor()).toBeNull();
  expect(document.querySelector('#list .text')?.textContent).toBe(reply.text);
  expect(invoke.mock.calls.map(([cmd]) => cmd)).toEqual(['history_list', 'history_search']);
});

test('History waits for the account baseline and ignores an older snapshot after a switch', async () => {
  vi.resetModules();
  document.documentElement.innerHTML = readFileSync('history.html', 'utf8');
  let ready!: (value: { authenticated: boolean; session_revision: number }) => void;
  session.mockClear().mockReturnValueOnce(new Promise(resolve => { ready = resolve; }));
  vi.mocked(listen).mockClear();
  invoke.mockReset().mockResolvedValue([{ id: 22, created_at: 1700000000000, language: 'ro', translated: true,
    text: 'Notes for today', engine: 'canary', target_bundle: null }]);
  await import('../src/history');
  await vi.waitFor(() => expect(session).toHaveBeenCalledOnce());
  const auth = vi.mocked(listen).mock.calls.find(([name]) => name === 'auth-state-changed')![1];
  expect(document.querySelector('#list .correct')).toBeNull();
  const signIn = (session_revision: number) => auth({ event: 'auth-state-changed', id: 1, payload: { authenticated: true, session_revision } });
  signIn(8);
  ready({ authenticated: true, session_revision: 7 });
  await vi.waitFor(() => expect(document.querySelector('#list .correct')).not.toBeNull());
  document.querySelector<HTMLButtonElement>('#list .correct')!.click();
  const draft = document.querySelector<HTMLTextAreaElement>('#translation-copy')!;
  draft.value = 'An edit in this session';
  signIn(8);
  expect(draft.isConnected).toBe(true);
  expect(draft.value).toBe('An edit in this session');
  signIn(9);
  expect(draft.isConnected).toBe(false);
  expect(draft.value).toBe('');
});

test('History keeps local copies available without an account snapshot and clears drafts on the next change', async () => {
  vi.resetModules();
  document.documentElement.innerHTML = readFileSync('history.html', 'utf8');
  session.mockRejectedValueOnce(new Error('not available'));
  vi.mocked(listen).mockClear();
  invoke.mockReset().mockResolvedValue([{ id: 21, created_at: 1700000000000, language: 'ro', translated: true,
    text: 'Notes for today', engine: 'canary', target_bundle: null }]);
  await import('../src/history');
  await vi.waitFor(() => expect(document.querySelector('#list .correct')).not.toBeNull());
  document.querySelector<HTMLButtonElement>('#list .correct')!.click();
  const draft = document.querySelector<HTMLTextAreaElement>('#translation-copy')!;
  const auth = vi.mocked(listen).mock.calls.find(([name]) => name === 'auth-state-changed')![1];
  auth({ event: 'auth-state-changed', id: 1, payload: { authenticated: true, session_revision: 10 } });
  expect(draft.isConnected).toBe(false);
  expect(draft.value).toBe('');
});

test('History still allows copying without enabling draft edits if session observation fails', async () => {
  vi.resetModules();
  document.documentElement.innerHTML = readFileSync('history.html', 'utf8');
  vi.mocked(listen).mockRejectedValueOnce(new Error('not available'));
  invoke.mockReset().mockResolvedValue([{ id: 22, created_at: 1700000000000, language: 'ro', translated: true,
    text: 'Notes for today', engine: 'canary', target_bundle: null }]);
  await import('../src/history');
  await vi.waitFor(() => expect(document.querySelector('#list .copy')?.getAttribute('aria-label')).toBe('Copy dictation: Notes for today'));
  expect(document.querySelector('#list .correct')).toBeNull();
  expect(document.querySelector('#status')?.textContent).toContain('Reopen History');
});

test('holding a key or leaving Clear all cannot count as a second confirmation', async () => {
  vi.resetModules();
  document.documentElement.innerHTML = readFileSync('history.html', 'utf8');
  invoke.mockReset().mockResolvedValue([]);
  await import('../src/history');
  const clear = document.querySelector<HTMLButtonElement>('#clear')!;
  clear.focus(); clear.click();
  const repeat = new KeyboardEvent('keydown', { bubbles: true, repeat: true, key: 'Enter', cancelable: true });
  expect(clear.dispatchEvent(repeat)).toBe(false);
  document.getElementById('search')!.focus();
  clear.click();
  expect(invoke).not.toHaveBeenCalledWith('history_clear');
  clear.click();
  expect(invoke).toHaveBeenCalledWith('history_clear');
});

test('History rejects a pointer double-click and forgets a confirmation across sign-out', async () => {
  vi.resetModules();
  document.documentElement.innerHTML = readFileSync('history.html', 'utf8');
  vi.mocked(listen).mockClear();
  invoke.mockReset().mockResolvedValue([]);
  await import('../src/history');
  const clear = document.querySelector<HTMLButtonElement>('#clear')!;
  const click = (detail: number) => clear.dispatchEvent(new MouseEvent('click', { bubbles: true, detail }));
  click(1);
  click(2);
  expect(invoke).not.toHaveBeenCalledWith('history_clear');
  const onAuth = vi.mocked(listen).mock.calls.find(([name]) => name === 'auth-state-changed')![1];
  onAuth({ event: 'auth-state-changed', id: 1, payload: { authenticated: false, session_revision: 10 } });
  click(1);
  expect(invoke).not.toHaveBeenCalledWith('history_clear');
  click(1);
  expect(invoke).toHaveBeenCalledWith('history_clear');
});

test('a double-click on Delete removes only the dictation that was clicked', async () => {
  vi.resetModules();
  document.documentElement.innerHTML = readFileSync('history.html', 'utf8');
  let rows = [1, 2, 3].map(id => ({ id, created_at: 1700000000000, text: `Note ${id}`, engine: 'parakeet' }));
  invoke.mockReset().mockImplementation(async (command: string, args: { id: number }) => {
    if (command === 'history_delete') rows = rows.filter(row => row.id !== args.id);
    return rows;
  });
  await import('../src/history');
  const buttons = () => document.querySelectorAll<HTMLButtonElement>('#list .danger');
  const click = (detail: number) => buttons()[0].dispatchEvent(new MouseEvent('click', { bubbles: true, detail }));
  await vi.waitFor(() => expect(buttons()).toHaveLength(3));
  click(1);
  await vi.waitFor(() => expect(buttons()).toHaveLength(2));
  // The next dictation is now under the pointer.
  click(2);
  await new Promise(resolve => setTimeout(resolve));
  expect(rows.map(row => row.id)).toEqual([2, 3]);
});

test('a deletion that could not clean the file says so and shows what is left', async () => {
  vi.resetModules();
  document.documentElement.innerHTML = readFileSync('history.html', 'utf8');
  let rows = [1, 2].map(id => ({ id, created_at: 1700000000000, text: `Note ${id}`, engine: 'parakeet' }));
  let cleaned = false;
  invoke.mockReset().mockImplementation(async (command: string, args: { id: number }) => {
    if (command === 'history_list') return rows;
    rows = command === 'history_delete' ? rows.filter(row => row.id !== args.id) : [];
    return cleaned;
  });
  await import('../src/history');
  const buttons = () => document.querySelectorAll<HTMLButtonElement>('#list .danger');
  const status = document.querySelector<HTMLElement>('#status')!;
  const clear = document.querySelector<HTMLButtonElement>('#clear')!;
  await vi.waitFor(() => expect(buttons()).toHaveLength(2));
  buttons()[0].click();
  await vi.waitFor(() => expect(status.textContent).toMatch(/^Deleted, but the history file could not be cleaned completely\./));
  expect(status.dataset.tone).toBe('error');
  expect(buttons()).toHaveLength(1);
  status.textContent = '';
  clear.click();
  clear.click();
  await vi.waitFor(() => expect(status.textContent).toMatch(/^Deleted, but the history file could not be cleaned completely\./));
  expect(buttons()).toHaveLength(0);
  // It can be tried again with an empty list.
  cleaned = true;
  clear.click();
  clear.click();
  await vi.waitFor(() => expect(status.textContent).toBe('History cleared'));
});

test('History says why it cannot be opened for as long as that lasts', async () => {
  vi.resetModules();
  document.documentElement.innerHTML = readFileSync('history.html', 'utf8');
  const problem = 'Your saved history is locked, and its key is no longer in your keychain.';
  invoke.mockReset().mockImplementation(async (command: string) => {
    if (command === 'history_stats') return { available: false, problem };
    throw problem;
  });
  await import('../src/history');
  const empty = document.querySelector<HTMLElement>('#empty')!;
  await vi.waitFor(() => expect(empty.hidden).toBe(false));
  expect(empty.textContent).toBe(problem);
  // Trying again cannot help before Keebye restarts.
  expect(document.querySelector<HTMLElement>('#retry')!.hidden).toBe(true);
  // Nothing can be deleted, so nothing may report "History cleared".
  expect(document.querySelector<HTMLButtonElement>('#clear')!.disabled).toBe(true);
  const search = document.querySelector<HTMLInputElement>('#search')!;
  search.value = 'notes';
  search.dispatchEvent(new Event('input'));
  await vi.waitFor(() => expect(invoke).toHaveBeenCalledWith('history_search', { query: 'notes' }));
  await Promise.resolve();
  expect(empty.textContent).toBe(problem);
});

test('one failed read of a working history keeps the dictations on screen', async () => {
  vi.resetModules();
  document.documentElement.innerHTML = readFileSync('history.html', 'utf8');
  vi.mocked(listen).mockClear();
  let failed = false;
  invoke.mockReset().mockImplementation(async (command: string) => {
    if (command === 'history_stats') return { available: true, problem: null };
    if (failed) throw 'disk I/O error';
    return [{ id: 1, created_at: 1700000000000, text: 'Recent note', engine: 'parakeet' }];
  });
  await import('../src/history');
  const list = document.querySelector('#list')!;
  await vi.waitFor(() => expect(list.textContent).toContain('Recent note'));
  failed = true;
  const updated = vi.mocked(listen).mock.calls.find(([name]) => name === 'history-updated')![1];
  updated({ event: 'history-updated', id: 1, payload: undefined });
  await vi.waitFor(() => expect(document.querySelector('#status')?.textContent).toBe('Could not load history: disk I/O error'));
  expect(list.textContent).toContain('Recent note');
  expect(document.querySelector<HTMLElement>('#empty')!.hidden).toBe(true);
  expect(document.querySelector<HTMLElement>('#retry')!.hidden).toBe(true);
  expect(document.querySelector<HTMLButtonElement>('#clear')!.disabled).toBe(false);
});

test('a history that cannot be read says so until trying again works', async () => {
  vi.resetModules();
  document.documentElement.innerHTML = readFileSync('history.html', 'utf8');
  let failed = true;
  invoke.mockReset().mockImplementation(async (command: string) => {
    if (command === 'history_stats') return { available: true, problem: null };
    if (failed) throw 'disk I/O error';
    return longHistory(3);
  });
  vi.useFakeTimers();
  try {
    await import('../src/history');
    const empty = document.querySelector<HTMLElement>('#empty')!;
    const retry = document.querySelector<HTMLButtonElement>('#retry')!;
    const said = 'Could not load your dictations. If this keeps happening, restart Keebye.';
    await vi.advanceTimersByTimeAsync(5000);
    expect([empty.hidden, empty.textContent, retry.hidden]).toEqual([false, said, false]);
    expect(document.querySelector('#status')!.textContent).toBe('');
    retry.focus();
    retry.click();
    await vi.advanceTimersByTimeAsync(5000);
    // The sentence has not changed. The reason shows that it was tried, for long enough to read it.
    expect(document.querySelector('#status')!.textContent).toBe('Could not load history: disk I/O error');
    await vi.advanceTimersByTimeAsync(20_000);
    expect(document.querySelector('#status')!.textContent).toBe('');
    expect([empty.hidden, empty.textContent, retry.hidden]).toEqual([false, said, false]);
    failed = false;
    retry.click();
    await vi.advanceTimersByTimeAsync(0);
    expect(texts()).toHaveLength(3);
    expect([empty.hidden, retry.hidden]).toEqual([true, true]);
    // The button is gone, so the keyboard goes on in the list.
    expect(document.activeElement?.closest('li')).toBe(document.querySelector('#list li'));
  } finally {
    vi.useRealTimers();
  }
});

interface Row { id: number; created_at: number; text: string; engine: string; target_bundle?: string | null }
const note = (id: number): Row => ({ id, created_at: 1700000000000 + id * 60_000, text: `Note ${id}`, engine: 'parakeet' });
const texts = () => Array.from(document.querySelectorAll('#list .text'), row => row.textContent);
const newest = (rows: Row[], count: number) => rows.slice(0, count).map(row => row.text);
const send = (name: string, payload?: unknown) => vi.mocked(listen).mock.calls.filter(([event]) => event === name)
  .forEach(([, handler]) => handler({ event: name, id: 1, payload }));
const pagesAsked = () => invoke.mock.calls.filter(([command]) => command === 'history_list').map(([, args]) => args);

/** Open History over `rows`, newest first, with commands that page, delete and report like the real ones. */
async function openHistory(rows: Row[]): Promise<void> {
  vi.resetModules();
  document.documentElement.innerHTML = readFileSync('history.html', 'utf8');
  vi.mocked(listen).mockClear();
  invoke.mockReset().mockImplementation(async (command: string, args: { limit: number; offset: number; id: number }) => {
    if (command === 'history_stats') return { available: true, problem: null };
    if (command === 'history_list') return rows.slice(args.offset, args.offset + args.limit);
    if (command !== 'history_delete') return undefined;
    rows.splice(rows.findIndex(row => row.id === args.id), 1);
    send('history-updated');
    return true;
  });
  await import('../src/history');
  await vi.waitFor(() => expect(texts().length).toBe(Math.min(rows.length, 200)));
}
const longHistory = (count: number) => Array.from({ length: count }, (_, i) => note(count - i));
const older = () => document.querySelector<HTMLButtonElement>('#older')!;

test('History shows older dictations 200 at a time for as long as there are any', async () => {
  const rows = longHistory(450);
  await openHistory(rows);
  expect(texts()).toEqual(newest(rows, 200));
  expect(older().hidden).toBe(false);
  older().click();
  await vi.waitFor(() => expect(texts()).toEqual(newest(rows, 400)));
  expect(pagesAsked()).toEqual([{ limit: 200, offset: 0 }, { limit: 200, offset: 200 }]);
  expect(older().hidden).toBe(false);
  older().click();
  await vi.waitFor(() => expect(texts()).toEqual(newest(rows, 450)));
  expect(pagesAsked()[2]).toEqual({ limit: 200, offset: 400 });
  expect(older().hidden).toBe(true);
});

test('leaving a search brings the first page back at once, and the older ones on request', async () => {
  const rows = longHistory(450);
  await openHistory(rows);
  older().click();
  await vi.waitFor(() => expect(texts()).toHaveLength(400));
  const list = invoke.getMockImplementation()!;
  invoke.mockImplementation(async (command, args) => command === 'history_search' ? [rows[3]] : list(command, args));
  const search = document.querySelector<HTMLInputElement>('#search')!;
  search.value = 'Note 447'; search.dispatchEvent(new Event('input'));
  await vi.waitFor(() => expect(texts()).toEqual(['Note 447']));
  const asked = pagesAsked().length;
  search.value = ''; search.dispatchEvent(new Event('input'));
  await vi.waitFor(() => expect(texts()).toEqual(newest(rows, 200)));
  expect(pagesAsked().slice(asked)).toEqual([{ limit: 200, offset: 0 }]);
  expect(older().hidden).toBe(false);
  older().click();
  await vi.waitFor(() => expect(texts()).toEqual(newest(rows, 400)));
});

test('Show older asks once however often it is pressed while it loads', async () => {
  const rows = longHistory(450);
  await openHistory(rows);
  let finish!: (page: Row[]) => void;
  invoke.mockReturnValueOnce(new Promise(resolve => { finish = resolve; }));
  older().focus();
  older().click();
  older().click();
  expect(pagesAsked().slice(1)).toEqual([{ limit: 200, offset: 200 }]);
  finish(rows.slice(200, 400));
  await vi.waitFor(() => expect(texts()).toEqual(newest(rows, 400)));
  expect(pagesAsked()).toHaveLength(2);
  // The keyboard goes on from the first dictation that was added.
  expect(document.activeElement?.closest('li')?.querySelector('.text')?.textContent).toBe(rows[200].text);
});

test('a new dictation leaves the keyboard on Show older', async () => {
  const rows = longHistory(450);
  await openHistory(rows);
  older().focus();
  rows.unshift(note(451));
  send('history-updated');
  await vi.waitFor(() => expect(texts()).toEqual(newest(rows, 201)));
  expect(document.activeElement).toBe(older());
});

test('a new dictation, a delete or an account change keeps the older dictations, each of them once', async () => {
  const rows = longHistory(450);
  await openHistory(rows);
  older().click();
  await vi.waitFor(() => expect(texts()).toHaveLength(400));
  const row = Array.from(document.querySelectorAll('#list li'))[300];
  rows.unshift(note(451));
  send('history-updated');
  // The last one is not pushed off the end, where it may be the one being read.
  await vi.waitFor(() => expect(texts()).toEqual(newest(rows, 401)));
  row.querySelector<HTMLButtonElement>('.danger')!.click();
  await vi.waitFor(() => expect(rows).toHaveLength(450));
  await vi.waitFor(() => expect(texts()).toEqual(newest(rows, 401)));
  expect(texts()).not.toContain('Note 150');
  const reads = invoke.mock.calls.length;
  send('auth-state-changed', { authenticated: true, session_revision: 90 });
  await new Promise(resolve => setTimeout(resolve));
  expect(texts()).toEqual(newest(rows, 401));
  expect(invoke.mock.calls).toHaveLength(reads);
  older().click();
  await vi.waitFor(() => expect(texts()).toEqual(newest(rows, 450)));
});

test('Show older does not come back once every dictation is listed', async () => {
  const rows = longHistory(250);
  await openHistory(rows);
  older().click();
  await vi.waitFor(() => expect(texts()).toEqual(newest(rows, 250)));
  expect(older().hidden).toBe(true);
  rows.unshift(note(251));
  send('history-updated');
  await vi.waitFor(() => expect(texts()).toEqual(newest(rows, 251)));
  expect(older().hidden).toBe(true);
  rows.splice(100, 1);
  send('history-updated');
  await vi.waitFor(() => expect(texts()).toEqual(newest(rows, 250)));
  expect(older().hidden).toBe(true);
});

test('the last few older dictations stay within reach when a new one is saved', async () => {
  const rows = longHistory(202);
  await openHistory(rows);
  rows.unshift(note(203));
  send('history-updated');
  await vi.waitFor(() => expect(texts()).toEqual(newest(rows, 201)));
  expect(older().hidden).toBe(false);
  older().click();
  await vi.waitFor(() => expect(texts()).toEqual(newest(rows, 203)));
  expect(older().hidden).toBe(true);
});

test('Show older while the list is being read again leaves nothing out', async () => {
  const rows = longHistory(650);
  await openHistory(rows);
  older().click();
  await vi.waitFor(() => expect(texts()).toHaveLength(400));
  let finish!: (page: Row[]) => void;
  invoke.mockReturnValueOnce(new Promise(resolve => { finish = resolve; }));
  rows.unshift(note(651));
  send('history-updated');
  older().click();
  await vi.waitFor(() => expect(texts()).toEqual(newest(rows, 601)));
  // Nobody waits for the first answer any more, so it does not ask for the pages after it.
  const reads = pagesAsked().length;
  finish(rows.slice(0, 200));
  await new Promise(resolve => setTimeout(resolve));
  expect(texts()).toEqual(newest(rows, 601));
  expect(pagesAsked()).toHaveLength(reads);
});

test('a search starts at the top, and leaving it brings back the list as long as it was', async () => {
  const rows = longHistory(450);
  await openHistory(rows);
  const page = document.documentElement;
  const search = document.querySelector<HTMLInputElement>('#search')!;
  const type = (query: string) => { search.value = query; search.dispatchEvent(new Event('input')); };
  let finish!: (matches: Row[]) => void;
  invoke.mockReturnValueOnce(new Promise(resolve => { finish = resolve; })).mockResolvedValueOnce([rows[30]]);
  page.scrollTop = 900;
  type('Note');
  type('Note 420');
  await vi.waitFor(() => expect(texts()).toEqual(['Note 420']));
  expect(page.scrollTop).toBe(0);
  // The answer to the first letters comes too late.
  finish(rows);
  await new Promise(resolve => setTimeout(resolve));
  expect(texts()).toEqual(['Note 420']);
  type('');
  await vi.waitFor(() => expect(texts()).toEqual(newest(rows, 200)));
});

test('an error that comes too late does not hide what has loaded since', async () => {
  const rows = longHistory(3);
  await openHistory(rows);
  let explain!: (stats: unknown) => void;
  invoke.mockRejectedValueOnce('disk I/O error').mockReturnValueOnce(new Promise(resolve => { explain = resolve; }));
  send('history-updated');
  await vi.waitFor(() => expect(invoke).toHaveBeenLastCalledWith('history_stats'));
  rows.unshift(note(4));
  send('history-updated');
  await vi.waitFor(() => expect(texts()).toEqual(newest(rows, 4)));
  explain({ available: false, problem: 'Your saved history is locked.' });
  await new Promise(resolve => setTimeout(resolve));
  expect(texts()).toEqual(newest(rows, 4));
  expect(document.querySelector('#status')!.textContent).toBe('');
});

test('a dictation saved while older ones load is neither shown twice nor left out', async () => {
  const rows = longHistory(450);
  await openHistory(rows);
  let finish!: (page: Row[]) => void;
  invoke.mockReturnValueOnce(new Promise(resolve => { finish = resolve; }));
  older().click();
  rows.unshift(note(451));
  // The page was read after the dictation was saved, so its first row is already on screen.
  finish(rows.slice(200, 400));
  await vi.waitFor(() => expect(texts()).toHaveLength(399));
  expect(new Set(texts()).size).toBe(399);
  send('history-updated');
  await vi.waitFor(() => expect(texts()).toEqual(newest(rows, 400)));
  // The same, with the news arriving before the page.
  invoke.mockReturnValueOnce(new Promise(resolve => { finish = resolve; }));
  older().click();
  rows.unshift(note(452));
  send('history-updated');
  await vi.waitFor(() => expect(texts()).toEqual(newest(rows, 452)));
  finish([]);
  await new Promise(resolve => setTimeout(resolve));
  expect(texts()).toEqual(newest(rows, 452));
  expect(older().hidden).toBe(true);
});

test('older dictations that fail to load leave the list alone and can be asked for again', async () => {
  const rows = longHistory(450);
  await openHistory(rows);
  invoke.mockRejectedValueOnce('disk I/O error');
  older().click();
  const said = document.querySelector('#note')!;
  await vi.waitFor(() => expect(said.textContent).toBe('Could not load older dictations. Try again.'));
  expect(document.querySelector('#status')!.textContent).toBe('');
  expect(texts()).toEqual(newest(rows, 200));
  expect(older().hidden).toBe(false);
  older().click();
  await vi.waitFor(() => expect(texts()).toEqual(newest(rows, 400)));
  expect(pagesAsked().slice(1)).toEqual([{ limit: 200, offset: 200 }, { limit: 200, offset: 200 }]);
  expect(said.textContent).toBe('');
});

test('a search that finds more than it can list says so', async () => {
  const rows = longHistory(500);
  await openHistory(rows);
  const search = document.querySelector<HTMLInputElement>('#search')!;
  const find = async (matches: Row[]) => {
    invoke.mockResolvedValueOnce(matches);
    search.value += 'n';
    search.dispatchEvent(new Event('input'));
    await vi.waitFor(() => expect(texts()).toEqual(newest(matches, 500)));
    // A search has one page only.
    expect(older().hidden).toBe(true);
    return document.querySelector('#note')!.textContent;
  };
  expect(await find(rows)).toBe('Only the newest 500 matches are shown. Use a longer phrase to find older ones.');
  expect(await find(rows.slice(0, 499))).toBe('');
});

test('a dictation saved above the rows in view does not move them', async () => {
  const rows = longHistory(20);
  await openHistory(rows);
  const page = document.documentElement;
  // A 60px header that stays on top, then rows of 40px each.
  const layout = vi.spyOn(Element.prototype, 'getBoundingClientRect').mockImplementation(function (this: Element) {
    const row = this.closest('#list li');
    const top = row ? 60 + Array.from(document.querySelectorAll('#list li')).indexOf(row) * 40 - page.scrollTop : 0;
    return new DOMRect(0, top, 800, row ? 40 : 60);
  });
  const add = async (id: number) => {
    rows.unshift(note(id));
    send('history-updated');
    await vi.waitFor(() => expect(texts()).toEqual(newest(rows, 200)));
  };
  try {
    // At the top there is nothing to hold on to, and the new one should be seen.
    await add(21);
    expect(page.scrollTop).toBe(0);
    page.scrollTop = 130;
    const inView = document.querySelectorAll('#list li')[4];
    const top = inView.getBoundingClientRect().top;
    await add(22);
    expect(page.scrollTop).toBe(170);
    expect(inView.isConnected).toBe(true);
    expect(inView.getBoundingClientRect().top).toBe(top);
    // The topmost one in view is deleted, and the next one takes its place.
    document.querySelectorAll<HTMLButtonElement>('#list .danger')[4].click();
    await vi.waitFor(() => expect(texts()).toHaveLength(21));
    expect(page.scrollTop).toBe(170);
  } finally {
    layout.mockRestore();
    page.scrollTop = 0;
  }
});

test('History lists each day under its own heading and names today and yesterday', async () => {
  vi.useFakeTimers({ toFake: ['Date'], now: new Date(2026, 0, 2, 9, 30) });
  try {
    const moments = [new Date(2026, 0, 2, 9), new Date(2026, 0, 1, 23, 59), new Date(2026, 0, 1), new Date(2025, 11, 31, 18, 5)];
    await openHistory(moments.map((at, i) => ({ ...note(9 - i), created_at: at.getTime() })));
    const days = () => Array.from(document.querySelectorAll('#list h2'), heading => [heading.textContent,
      ...Array.from(heading.nextElementSibling!.querySelectorAll('li .text'), text => text.textContent)]);
    const date = (at: Date, year?: 'numeric') => new Intl.DateTimeFormat(undefined, { weekday: 'long', month: 'long', day: 'numeric', year }).format(at);
    // The year only says something when it is not this one.
    expect(days()).toEqual([['Today', 'Note 9'], ['Yesterday', 'Note 8', 'Note 7'], [date(moments[3], 'numeric'), 'Note 6']]);
    const clock = new Intl.DateTimeFormat(undefined, { hour: 'numeric', minute: '2-digit' });
    expect(Array.from(document.querySelectorAll<HTMLTimeElement>('#list li time'), time => [time.dateTime, time.textContent]))
      .toEqual(moments.map(at => [at.toISOString(), clock.format(at)]));
    // A window left open overnight says so when it is used again, without reading anything.
    const reads = invoke.mock.calls.length;
    vi.setSystemTime(new Date(2026, 0, 3, 8));
    window.dispatchEvent(new Event('focus'));
    expect(days().map(([name]) => name)).toEqual(['Yesterday', date(moments[1]), date(moments[3], 'numeric')]);
    expect(invoke.mock.calls).toHaveLength(reads);
  } finally {
    vi.useRealTimers();
  }
});

test('after a change of the time zone every dictation has the day and the time of the new one', async () => {
  const before = process.env.TZ;
  vi.useFakeTimers({ toFake: ['Date'] });
  const shown = (parts: string) => Array.from(document.querySelectorAll(parts), part => part.textContent);
  const inNewYork = (at: string, format: Intl.DateTimeFormatOptions) => new Intl.DateTimeFormat(undefined, { ...format, timeZone: 'America/New_York' }).format(new Date(at));
  const time = (at: string) => inNewYork(at, { hour: 'numeric', minute: '2-digit' });
  try {
    process.env.TZ = 'Europe/Bucharest';
    vi.setSystemTime(new Date('2026-12-22T06:30:00+02:00'));
    const [today, earlier] = ['2026-12-22T00:30:00+02:00', '2026-12-19T00:30:00+02:00'];
    const rows = [today, earlier].map((at, i) => ({ ...note(2 - i), created_at: Date.parse(at) }));
    await openHistory(rows);
    expect(shown('#list h2')[0]).toBe('Today');
    process.env.TZ = 'America/New_York';
    const now = '2026-12-22T13:00:00-05:00';
    vi.setSystemTime(new Date(now));
    // In New York both were made on the day before.
    const friday = inNewYork('2026-12-18T12:00:00-05:00', { weekday: 'long', month: 'long', day: 'numeric' });
    window.dispatchEvent(new Event('focus'));
    expect(shown('#list h2')).toEqual(['Yesterday', friday]);
    rows.unshift({ ...note(3), created_at: Date.now() });
    send('history-updated');
    await vi.waitFor(() => expect(texts()).toHaveLength(3));
    expect(shown('#list h2, #list time')).toEqual(['Today', time(now), 'Yesterday', time(today), friday, time(earlier)]);
  } finally {
    vi.useRealTimers();
    if (before === undefined) delete process.env.TZ;
    else process.env.TZ = before;
  }
});

test('a search in Arabic or Hebrew runs in its own direction', async () => {
  await openHistory([note(1)]);
  expect(document.querySelector('#search')!.getAttribute('dir')).toBe('auto');
});

test('a dictation in History reads like one on Home, with all of its words and its speech model', async () => {
  const long = 'First line\n\n  Second line. ' + 'word '.repeat(300).trim();
  await openHistory([
    { ...note(3), text: long, target_bundle: 'com.tinyspeck.slackmacgap' },
    { ...note(2), target_bundle: 'com.example.notebook' },
    { ...note(1), target_bundle: null },
  ]);
  const rows = Array.from(document.querySelectorAll<HTMLElement>('#list li'));
  expect(Array.from(rows[0].children, part => part.className || part.localName)).toEqual(['time', 'app', 'text', 'badge', 'actions']);
  expect(Array.from(rows[0].querySelectorAll('.actions button'), button => button.className)).toEqual(['correct', 'copy', 'danger']);
  expect(rows[0].querySelector('.text')!.textContent).toBe(long);
  // Arabic and Hebrew begin at the right, and their punctuation follows them.
  expect(rows.map(row => row.querySelector<HTMLElement>('.text')!.dir)).toEqual(['auto', 'auto', 'auto']);
  expect(rows[0].querySelector('.danger')!.textContent).toBe('Delete');
  // Only the icon or the first letter is drawn. The name is the tooltip and what a screen reader says.
  const app = (row: HTMLElement) => row.querySelector<HTMLElement>('.app');
  expect([app(rows[0])!.textContent, app(rows[0])!.title, app(rows[0])!.dataset.initial]).toEqual(['Slack', 'Slack', undefined]);
  expect(app(rows[0])!.querySelector('img')).not.toBeNull();
  expect([app(rows[1])!.textContent, app(rows[1])!.title, app(rows[1])!.dataset.initial]).toEqual(['Notebook', 'Notebook', 'N']);
  expect(app(rows[2])).toBeNull();
  // The badge with the speech model fades under the pointer, so the time says it too.
  expect(rows[0].querySelector('time')!.dataset.hover).toMatch(/^Dictated on .+ at .+ with ./);
  expect(app(rows[0])!.dataset.hover).toBe('Dictated into Slack');
  expect(rows[0].querySelector<HTMLElement>('.danger')!.dataset.hover).toBe('Deletes this dictation at once. There is no undo.');
});

test('Clear all says before each of its two clicks what it will do', async () => {
  await openHistory([note(1)]);
  const clear = document.querySelector<HTMLButtonElement>('#clear')!;
  expect(clear.dataset.hover).toBe('Deletes all saved dictations. Your chats with Kee stay. Keebye asks once more.');
  clear.click();
  expect(clear.dataset.hover).toBe('Click now to delete all saved dictations. There is no undo.');
  clear.blur(); window.dispatchEvent(new Event('blur'));
  expect(clear.dataset.hover).toBe('Deletes all saved dictations. Your chats with Kee stay. Keebye asks once more.');
});

test('copying in History confirms on the button, as on Home, and a refused clipboard says how to copy', async () => {
  const writeText = vi.fn().mockResolvedValue(undefined);
  vi.stubGlobal('navigator', { userAgent: 'Mac', clipboard: { writeText } });
  try {
    await openHistory([note(1)]);
    const copy = document.querySelector<HTMLButtonElement>('#list .copy')!;
    const said = () => [copy.getAttribute('aria-label'), copy.title, copy.dataset.copied];
    expect(said()).toEqual(['Copy dictation: Note 1', 'Copy', undefined]);
    expect(copy.dataset.hover).toBe('Copies this dictation');
    copy.click();
    await vi.waitFor(() => expect(said()).toEqual(['Copied', 'Copied', 'true']));
    expect(copy.dataset.hover).toBe('Copied');
    expect(writeText).toHaveBeenCalledWith('Note 1');
    writeText.mockRejectedValueOnce(Error('denied'));
    copy.click();
    await vi.waitFor(() => expect(said()).toEqual(['Could not copy', 'Could not copy. Select the text and press ⌘C.', 'false']));
    await vi.waitFor(() => expect(said()).toEqual(['Copy dictation: Note 1', 'Copy', undefined]), 3000);
  } finally {
    vi.unstubAllGlobals();
  }
});

test('coming back to the window, or news that changes nothing, takes no click away', async () => {
  await openHistory(longHistory(3));
  expect(await lostClicks(async () => { window.dispatchEvent(new Event('focus')); await vi.waitFor(() => {}); })).toEqual([]);
  expect(await lostClicks(async () => { send('history-updated'); await new Promise(resolve => setTimeout(resolve, 20)); })).toEqual([]);
});

test('rows do not move away while a button is being pressed', async () => {
  const rows = longHistory(3);
  await openHistory(rows);
  const button = document.querySelector('#list button')!;
  const pointer = (type: string, target: Element = button, which = 0) =>
    target.dispatchEvent(new MouseEvent(type, { bubbles: true, button: which }));
  const add = async (wait: number) => {
    rows.unshift(note(rows.length + 1));
    send('history-updated');
    await vi.advanceTimersByTimeAsync(wait);
  };
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
  try {
    pointer('pointerdown');
    await add(1500);
    expect(texts()).toEqual(['Note 3', 'Note 2', 'Note 1']);
    // Wherever the button is let go.
    pointer('pointerup', document.body);
    await vi.advanceTimersByTimeAsync(50);
    expect(texts()).toEqual(['Note 4', 'Note 3', 'Note 2', 'Note 1']);
    // Not for ever, if nothing reports the end of the press.
    pointer('pointerdown');
    await add(2000);
    expect(texts()[0]).toBe('Note 5');
    // A press that became something else, a click for the menu, and a selection of words hold nothing back.
    pointer('pointercancel');
    await add(0);
    expect(texts()[0]).toBe('Note 6');
    pointer('pointerdown', button, 2);
    await add(0);
    expect(texts()[0]).toBe('Note 7');
    pointer('pointerdown', document.querySelector('#list .text')!);
    await add(0);
    expect(texts()[0]).toBe('Note 8');
  } finally {
    vi.useRealTimers();
  }
});

test('a new dictation leaves every other row and the focus alone', async () => {
  const rows = longHistory(3);
  await openHistory(rows);
  const list = document.querySelector('#list')!;
  const copy = list.querySelector<HTMLButtonElement>('.copy')!;
  copy.focus();
  const taken: Node[] = [];
  const watch = new MutationObserver(changes => taken.push(...changes.flatMap(change => [...change.removedNodes])));
  watch.observe(list, { childList: true, subtree: true });
  // The first one of a new day, so its heading goes above the others.
  rows.unshift({ ...note(4), created_at: rows[0].created_at + 86_400_000 });
  send('history-updated');
  await vi.waitFor(() => expect(texts()).toEqual(['Note 4', 'Note 3', 'Note 2', 'Note 1']));
  expect(list.querySelectorAll('h2')).toHaveLength(2);
  watch.takeRecords();
  expect(taken).toEqual([]);
  expect(document.activeElement).toBe(copy);
  expect(copy.closest('li')!.querySelector('.text')!.textContent).toBe('Note 3');
  watch.disconnect();
});

test('no button of a dictation can be pressed before it is seen, or is covered once it is', () => {
  const css = readFileSync('src/history.css', 'utf8');
  const [always, pointer] = css.split('@media (hover: hover) and (not (any-pointer: coarse)) {');
  // A tap has no hover before it, so a touch screen shows every button from the start.
  expect(always).not.toContain('opacity: 0');
  expect(pointer).toMatch(/\.actions \{[^}]*opacity: 0/);
  // The faded label is drawn above the buttons that take its place.
  expect(pointer).toMatch(/\.badge \{[^}]*pointer-events: none/);
});

test('the keyboard goes on at the next dictation when one is deleted, then the one before, then the search', async () => {
  const rows = longHistory(4);
  // On a day of its own, so the next one is under another heading.
  rows[0].created_at += 86_400_000;
  await openHistory(rows);
  const place = () => {
    const at = document.activeElement!;
    return [at.className || at.id, at.closest('li')?.querySelector('.text')?.textContent];
  };
  const remove = async (index: number) => {
    const left = newest(rows, 9).filter((_, i) => i !== index);
    const button = document.querySelectorAll<HTMLButtonElement>('#list .danger')[index];
    button.focus();
    button.click();
    await vi.waitFor(() => expect(texts()).toEqual(left));
  };
  await remove(0);
  expect(place()).toEqual(['danger', 'Note 3']);
  // A key that is still held down must not go through the list row by row.
  const held = new KeyboardEvent('keydown', { bubbles: true, repeat: true, key: 'Enter', cancelable: true });
  expect(document.activeElement!.dispatchEvent(held)).toBe(false);
  await remove(2);
  expect(place()).toEqual(['danger', 'Note 2']);
  await remove(1);
  expect(place()).toEqual(['danger', 'Note 3']);
  await remove(0);
  expect(place()).toEqual(['search', undefined]);
});

test('every button of a dictation says which one it is for, in at most 60 characters and whole words', async () => {
  const names = {
    'Call Ana.': 'Call Ana.',
    'Ask the printer for the new price\n\nand tell Maria that the second delivery comes on Friday': 'Ask the printer for the new price and tell Maria that the…',
    [`${'x'.repeat(60)} more`]: `${'x'.repeat(60)}…`,
    [`${'x'.repeat(29)} ${'y'.repeat(30)}`]: `${'x'.repeat(29)} ${'y'.repeat(30)}`,
    ['😀'.repeat(61)]: `${'😀'.repeat(60)}…`,
  };
  await openHistory(Object.keys(names).map((text, i) => ({ ...note(9 - i), text, translated: i === 0 })));
  const said = (button: string) => Array.from(document.querySelectorAll(`#list ${button}`), found => found.getAttribute('aria-label'));
  const words = Object.values(names);
  expect(said('.danger')).toEqual(words.map(name => `Delete dictation: ${name}`));
  expect(said('.copy')).toEqual(words.map(name => `Copy dictation: ${name}`));
  expect(said('.correct')).toEqual(words.map((name, i) => `Correct ${i === 0 ? 'a copy of this translation' : 'dictation'}: ${name}`));
  expect(new Set(Array.from(document.querySelectorAll('#list .danger'), button => button.textContent))).toEqual(new Set(['Delete']));
});

test('a dictation that leaves the list by itself never hands the keyboard to Delete', async () => {
  const rows = [note(3), { ...note(2), text: '[command] return' }, note(1)];
  await openHistory(rows);
  document.querySelector<HTMLButtonElement>('#list .correct')!.focus();
  rows.shift();
  send('history-updated');
  await vi.waitFor(() => expect(texts()).toHaveLength(2));
  // A command has nothing to correct.
  expect(document.activeElement).toBe(document.querySelector('#list li .copy'));
});

test('a message is in view wherever the list is scrolled to', () => {
  const css = readFileSync('src/history.css', 'utf8');
  const rule = (selector: string) => css.split(`\n${selector} {`)[1].split('}')[0];
  // The end of the page can be hundreds of rows away.
  expect(rule('.status')).toContain('position: fixed;');
  // Letting clicks through would press a button that the message covers.
  expect(css).not.toMatch(/\.status[^{]*\{[^}]*pointer-events/);
});

test('after a mouse click the next key press cannot reach a button nobody chose', async () => {
  const rows = longHistory(450);
  await openHistory(rows);
  // Some browsers focus a button that was clicked, but do not show it.
  const click = (button: HTMLButtonElement) => {
    button.focus();
    vi.spyOn(button, 'matches').mockImplementation(selector => selector !== ':focus-visible');
    button.click();
  };
  click(document.querySelector<HTMLButtonElement>('#list .danger')!);
  await vi.waitFor(() => expect(texts()[0]).toBe('Note 449'));
  // A space would delete that one too, although it is meant to scroll.
  expect(document.querySelector('#list')!.contains(document.activeElement)).toBe(false);
  click(older());
  await vi.waitFor(() => expect(texts()).toHaveLength(400));
  expect(document.querySelector('#list')!.contains(document.activeElement)).toBe(false);
});
