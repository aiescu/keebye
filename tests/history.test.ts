// @vitest-environment jsdom
import { readFileSync } from 'node:fs';
import { expect, test, vi } from 'vitest';
import { listen } from '@tauri-apps/api/event';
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
    .toEqual(['Parakeet', 'Parakeet · Dec 2026', 'Parakeet FP32', 'Canary · ro', 'Canary · Dec 2026 · ro → en']);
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
  await vi.waitFor(() => expect(document.querySelector('#list')?.textContent).toContain('Copy'));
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
  expect(document.querySelector<HTMLButtonElement>('#clear')!.disabled).toBe(false);
});
