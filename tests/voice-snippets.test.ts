import { expect, test } from 'vitest';
import { normalizeSnippetTrigger, validateSnippet } from '../src/voice-snippets';
test('trigger normalization follows whole phrase rules', () => {
  expect(normalizeSnippetTrigger('  HELLO\n  World?!…  ')).toBe('hello world');
  expect(normalizeSnippetTrigger('hello, world.')).toBe('hello, world');
});
test.each([
  [' ...?!… ', 'text', 'spoken phrase'],
  ['phrase', ' \n ', 'text to insert'],
  ['x'.repeat(121), 'text', '120'],
  ['phrase', 'x'.repeat(10001), '10,000'],
])('rejects invalid snippet %s', (phrase, text, message) => {
  expect(validateSnippet([], [phrase, text])).toContain(message);
});
test('limits allow boundaries and editing at capacity', () => {
  const entries: [string,string][] = Array.from({length:100}, (_,i)=>[`phrase ${i}`, 'text']);
  expect(validateSnippet(entries, ['new phrase','text'])).toContain('100 snippets');
  expect(validateSnippet(entries, ['phrase 0','edited'], 0)).toBeNull();
  expect(validateSnippet([], ['😀'.repeat(120), 'x'.repeat(10000)])).toBeNull();
});

test('snippet Rust whitespace treats U+0085 as whitespace for duplicates and blank expansions', () => {
  expect(normalizeSnippetTrigger('\u0085HELLO\u0085world?!\u0085')).toBe('hello world');
  expect(validateSnippet([['hello world', 'saved']], ['\u0085HELLO\u0085world?!\u0085', 'text'])).toContain('already exists');
  expect(validateSnippet([], ['phrase', '\u0085'])).toContain('text to insert');
  expect(validateSnippet([], ['\u0085', 'text'])).toContain('spoken phrase');
});
test('snippet Rust whitespace preserves U+FEFF as distinct trigger content and nonblank text', () => {
  expect(normalizeSnippetTrigger('\uFEFFphrase\uFEFF')).toBe('\uFEFFphrase\uFEFF');
  expect(validateSnippet([['phrase', 'saved']], ['\uFEFFphrase', 'text'])).toBeNull();
  expect(validateSnippet([], ['\uFEFF', '\uFEFF'])).toBeNull();
  expect(normalizeSnippetTrigger('HELLO\uFEFFWORLD')).toBe('hello\uFEFFworld');
});
