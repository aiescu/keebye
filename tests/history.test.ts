// @vitest-environment jsdom
import { readFileSync } from 'node:fs';
import { expect, test, vi } from 'vitest';
import { listen } from '@tauri-apps/api/event';
import { appName } from '../src/app-name';

const invoke = vi.hoisted(() => vi.fn());
vi.mock('@tauri-apps/api/core', () => ({ invoke }));
vi.mock('@tauri-apps/api/event', () => ({ listen: vi.fn() }));

test('history labels identify Windows apps and macOS bundles', () => {
  expect(appName('Code.exe')).toBe('Code');
  expect(appName('C:\\Apps\\WindowsTerminal.EXE')).toBe('WindowsTerminal');
  expect(appName('com.apple.terminal')).toBe('Terminal');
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
  onAuth({ event: 'auth-state-changed', id: 1, payload: { authenticated: false, session_revision: 5 } });
  expect(field.value).toBe('');
  expect(editor()).toBeNull();
  expect(document.querySelector('#list .text')?.textContent).toBe(reply.text);
  expect(invoke.mock.calls.map(([cmd]) => cmd)).toEqual(['history_list', 'history_search']);
});
