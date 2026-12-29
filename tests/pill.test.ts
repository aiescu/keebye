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

test('the window is put in its place each time the pill rises, and never while it is there', async () => {
  await boot();
  const placed = () => ipc.invoke.mock.calls.filter(([cmd]) => cmd === 'pill_rises').length;
  expect(placed()).toBe(0);
  events['pill-state']({ payload: 'recording' });
  expect(placed()).toBe(1);
  events['pill-state']({ payload: 'transcribing' });
  events['session-error']({ payload: { message: 'No microphone' } });
  expect(placed()).toBe(1);
  events['pill-state']({ payload: 'idle' });
  vi.advanceTimersByTime(20_000);
  expect(shown()).toBe(false);
  // The displays can be others by now.
  events['factory-sent']({ payload: { message: 'Sent' } });
  expect(placed()).toBe(2);
});

test('the pill rises even if nobody can place it', async () => {
  await boot();
  ipc.invoke.mockRejectedValue('no');
  events['pill-state']({ payload: 'recording' });
  await settle();
  expect(shown()).toBe(true);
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

test.each(['signed_out', 'permissions', 'disabled', 'shortcut'])(
  'access loss (%s) clears the preview even while recognition is still running',
  async (reason) => {
    await boot();
    events['pill-state']({ payload: 'recording' });
    events['live-preview']({ payload: { text: 'Personal words' } });
    expect(preview().textContent).toBe('Personal words');
    events['dictation-availability']({ payload: { available: false, reason } });
    expect(preview().textContent).toBe('');
    events['live-preview']({ payload: { text: 'Delayed result' } });
    events['dictation-availability']({ payload: { available: true, reason: 'ready' } });
    events['live-preview']({ payload: { text: 'Still delayed' } });
    expect(preview().textContent).toBe('');
    events['pill-state']({ payload: 'idle' });
    events['pill-state']({ payload: 'recording' });
    events['live-preview']({ payload: { text: 'New recording' } });
    expect(preview().textContent).toBe('New recording');
  },
);

test('secure input is explained when it is in the way and hides active previews', async () => {
  await boot();
  const secure = { payload: { available: false, reason: 'secure_input' } };
  events['dictation-availability'](secure);
  expect(shown()).toBe(false);
  events['press-refused']({ payload: null });
  expect(label()).toMatch(/secure input/i);
  events['dictation-availability']({ payload: { available: true, reason: 'ready' } });
  events['pill-state']({ payload: 'recording' });
  events['live-preview']({ payload: { text: 'Before pause' } });
  events['dictation-availability'](secure);
  expect(preview().textContent).toBe('');
});

test('secure input immediately hides a live preview and busy alone keeps it', async () => {
  await boot();
  events['pill-state']({ payload: 'recording' });
  events['live-preview']({ payload: { text: 'Ordinary speech' } });
  events['dictation-availability']({ payload: { available: false, reason: 'busy' } });
  expect(preview().textContent).toBe('Ordinary speech');
  events['secure-input-active']({ payload: { culprit: null } });
  events['live-preview']({ payload: { text: 'Late on this recording' } });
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
const shown = () => pill().classList.contains('visible');
const state = (payload: unknown) => events['pill-state']({ payload });
const announcement = () => document.getElementById('pill-status')!;

test.each([
  ['chatgpt', 'ChatGPT draft', /ChatGPT draft/],
  ['claude', 'Claude draft', /Claude draft/],
  ['task', 'Task for review', /coding task.*review/],
  ['answer', 'Reply to agent', /reply.*agent/],
  ['english', 'Translate to English', /translat.*English/],
  ['factory', 'Factory draft', /Factory draft/],
] as const)('recording for %s identifies the destination without reading the clock or transcript', async (destination, title, description) => {
  await boot();
  state({ state: 'recording', destination });
  expect(label()).toBe(`${title} 0:00`);
  const first = announcement().firstChild;
  expect(announcement().textContent).toMatch(description);
  expect(announcement().textContent).toContain('Press Escape to cancel');
  events['live-preview']({ payload: { text: 'Private words' } });
  await vi.advanceTimersByTimeAsync(2100);
  state({ state: 'recording', destination });
  expect(label()).toBe(`${title} 0:02`);
  expect(announcement().firstChild).toBe(first);
  expect(preview().textContent).toBe('Private words');
  expect(announcement().textContent).not.toMatch(/Private|0:02/);
  await vi.advanceTimersByTimeAsync(268_000);
  expect(label()).toBe(`${title} 4:30 / 5:00`);
  expect(announcement().textContent).toMatch(description);
  expect(announcement().textContent).toContain('five minutes');
  expect(announcement().textContent).toContain('Escape');
  state({ state: 'transcribing', destination });
  expect(label()).toBe('Transcribing…');
  expect(preview().textContent).toBe('');
  expect(vi.getTimerCount()).toBe(0);
  state({ state: 'idle' });
  state('recording');
  expect(label()).toBe('Listening 0:00');
});

test('a late boot snapshot cannot replace a live destination and an error cannot leak it into the next gesture', async () => {
  let resolve!: (value: unknown) => void;
  const stale = new Promise(done => { resolve = done; });
  ipc.invoke.mockImplementation(async command => command === 'pipeline_snapshot' ? stale
    : command === 'effective_model_status' ? { status: 'ready' } : { available: true, reason: 'ready' });
  await boot();
  state({ state: 'recording', destination: 'chatgpt' });
  resolve({ state: 'recording', destination: 'claude' });
  await settle();
  expect(label()).toBe('ChatGPT draft 0:00');
  events['session-error']({ payload: { message: 'No sound detected' } });
  state({ state: 'idle', destination: 'chatgpt' });
  expect(label()).toBe('No sound detected');
  state({ state: 'recording', destination: 'english' });
  await vi.advanceTimersByTimeAsync(3000);
  expect(label()).toBe('Translate to English 0:03');
  state('idle');
  state({ state: 'recording' });
  expect(label()).toBe('Listening 0:00');
  expect(announcement().textContent).toBe('Listening. Press Escape to cancel.');
});

test('a recording snapshot restores the caption across a temporary warning and releases it on idle', async () => {
  ipc.invoke.mockImplementation(async cmd => cmd === 'pipeline_snapshot' ? { state: 'recording', destination: 'task' }
    : cmd === 'effective_model_status' ? { status: 'ready' } : { available: true, reason: 'ready' });
  await boot();
  expect(label()).toBe('Task for review 0:00');
  events['inject-refused']({ payload: { reason: 'Check the destination' } });
  expect(label()).toContain('Check the destination');
  await vi.advanceTimersByTimeAsync(3000);
  expect(label()).toBe('Task for review 0:03');
  state({ state: 'idle' });
  expect(shown()).toBe(false);
  expect(announcement().textContent).toBe('');
  expect(vi.getTimerCount()).toBe(0);
});

test('a late webview shows the remaining limit from the native recording clock', async () => {
  ipc.invoke.mockImplementation(async cmd => cmd === 'pipeline_snapshot'
    ? { state: 'recording', destination: 'english', elapsedMs: 269500 }
    : cmd === 'effective_model_status' ? { status: 'ready' } : { available: true, reason: 'ready' });
  await boot();
  expect(label()).toBe('Translate to English 4:29');
  await vi.advanceTimersByTimeAsync(499);
  expect(label()).toBe('Translate to English 4:29');
  await vi.advanceTimersByTimeAsync(1);
  expect(label()).toBe('Translate to English 4:30 / 5:00');
  state({ state: 'recording', elapsedMs: 0 });
  expect(label()).toBe('Listening 4:30 / 5:00');
  state('idle');
  state({state: 'recording', elapsedMs: -5000});
  expect(label()).toBe('Listening 0:00');
});

test('elapsed time stays on the native second after a webview joins mid-recording', async () => {
  await boot();
  state({ state: 'recording', destination: 'chatgpt', elapsedMs: 925 });
  expect(label()).toBe('ChatGPT draft 0:00');
  await vi.advanceTimersByTimeAsync(75);
  expect(label()).toBe('ChatGPT draft 0:01');
  await vi.advanceTimersByTimeAsync(2000);
  expect(label()).toBe('ChatGPT draft 0:03');
  state('idle');
  expect(vi.getTimerCount()).toBe(0);
});

test('only the active desktop draft gets its app icon, once per destination', async () => {
  await boot();
  const icon = () => document.querySelector('.recording-caption img');
  state({ state: 'recording', destination: 'chatgpt' });
  const chat = icon();
  expect(chat?.getAttribute('src')).toBe('/icons/apps/chatgpt.png');
  await vi.advanceTimersByTimeAsync(2100);
  expect(icon()).toBe(chat);
  state({ state: 'recording', destination: 'claude' });
  expect(icon()?.getAttribute('src')).toBe('/icons/apps/claude.png');
  expect(icon()?.getAttribute('alt')).toBe('');
  state({ state: 'recording', destination: 'task' });
  expect(icon()).toBeNull();
  state({ state: 'recording', destination: 'claude' });
  state({ state: 'transcribing' });
  expect(icon()).toBeNull();
  state({ state: 'recording' });
  expect(icon()).toBeNull();
});

test('only recognized native values may label a recording', async () => {
  await boot();
  state({ state: 'recording', destination: 'claude' });
  for (const payload of [null, {}, { state: 'toString' }, 'unknown']) state(payload);
  expect(label()).toBe('Claude draft 0:00');
  for (const destination of ['__proto__', 'constructor', '<b>private</b>', ['claude'], null, undefined]) {
    state({ state: 'recording', destination });
    expect(label()).toBe('Listening 0:00');
    expect(announcement().textContent).toBe('Listening. Press Escape to cancel.');
  }
});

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

test('a slow microphone says it is connecting until sound can be recorded', async () => {
  await boot();
  // The message about the previous dictation must not hide it.
  events['inject-refused']({ payload: { reason: 'the app changed' } });
  state({ state: 'connecting' });
  expect(label()).toBe('Connecting microphone…');
  expect(announcement().textContent).toBe('Connecting microphone…');
  events['dictation-availability']({ payload: { available: false, reason: 'busy' } });
  await settle();
  expect(label()).toBe('Connecting microphone…');
  await vi.advanceTimersByTimeAsync(2000);
  expect(label()).toBe('Connecting microphone…');
  state({ state: 'recording' });
  expect(label()).toBe('Listening 0:00');
  state('idle');
  events['dictation-availability']({ payload: { available: true, reason: 'ready' } });
  expect(shown()).toBe(false);
});

test('a microphone that cannot connect gives its reason and then goes', async () => {
  await boot();
  state({ state: 'connecting' });
  events['session-error']({ payload: { message: 'The microphone is still connecting. Wait a moment and try again.' } });
  state('idle');
  expect(label()).toBe('The microphone is still connecting. Wait a moment and try again.');
  await vi.advanceTimersByTimeAsync(4000);
  expect(shown()).toBe(false);
  expect(announcement().textContent).toBe('');
});

test('an audio sample catches up a delayed clock without creating a second timer', async () => {
  await boot();
  state('recording');
  const start = performance.now();
  const clock = vi.spyOn(performance, 'now').mockReturnValue(start + 2150);
  try {
    events['audio-level']({payload: 0.02});
    expect(label()).toBe('Listening 0:02');
    expect(vi.getTimerCount()).toBe(1);
    clock.mockReturnValue(start + 271_100);
    events['audio-level']({payload: 0.03});
    expect(label()).toBe('Listening 4:31 / 5:00');
    expect(vi.getTimerCount()).toBe(1);
    state('idle');
    events['audio-level']({payload: 0.04});
    expect(vi.getTimerCount()).toBe(0);
  } finally {
    clock.mockRestore();
  }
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
  expect(shown()).toBe(false);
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

test.each(['updating', 'transcribing'])('a snapshot-only %s state is known and clears when availability returns', async (phase) => {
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
  // An update is only said to a person who wants to dictate meanwhile.
  expect(shown()).toBe(phase === 'transcribing');
  events['press-refused']({ payload: null });
  expect(label()).toBe(phase === 'transcribing' ? 'Transcribing…' : 'Installing update…');
  await vi.advanceTimersByTimeAsync(3000);
  // The updater never sends a pill-state event. The session worker may also
  // have sent idle just before releasing its busy reservation.
  current = 'idle';
  events['dictation-availability']({ payload: { available: true, reason: 'ready' } });
  await settle();
  expect(shown()).toBe(false);
  events['press-refused']({ payload: null });
  expect(shown()).toBe(false);
});

test('status changes are announced once, without the running clock or dictated words', async () => {
  await boot();
  const status = document.querySelector('[role="status"]') as HTMLElement;
  expect(status?.textContent).toBe('');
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
  events['inject-fallback']({ payload: { rest: false } });
  state('idle');
  expect(status.textContent).toBe('Text left on clipboard. Paste manually.');
  events['inject-fallback']({ payload: { rest: true } });
  expect(status.textContent).toBe('The rest is on clipboard. Paste manually.');
  await vi.advanceTimersByTimeAsync(3000);
  expect(status.textContent).toBe('');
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
  expect(shown()).toBe(false);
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

test('one minute of parallel download progress updates the pill without rechecking the model on disk', async () => {
  let speech = { model: 'parakeet_int8', status: 'downloading', pct: 0 };
  ipc.invoke.mockImplementation(async cmd => cmd === 'effective_model_status' ? speech
    : cmd === 'pipeline_snapshot' ? { state: 'idle' } : { available: true, reason: 'ready' });
  await boot();
  ipc.invoke.mockClear();
  const progress = (model: string, pct: number) => events['model-progress']({ payload: { model, pct } });
  for (let tick = 0; tick < 240; tick++) {
    progress('parakeet_int8', Math.floor(tick / 4));
    progress('local_llm', 10 + Math.floor(tick / 4));
    await vi.advanceTimersByTimeAsync(250);
  }
  expect(ipc.invoke.mock.calls.length).toBe(0);
  expect(label()).toContain('59%');
  progress('parakeet_int8', 100);
  expect(pill().dataset.rest).toBe('downloading'); // Verification still has to finish.
  speech = { ...speech, status: 'ready', pct: 100 };
  events['model-download-done']({ payload: speech });
  await settle();
  expect(shown()).toBe(false);
});

test('only the effective download is on the screen and it cannot cover a recording', async () => {
  let speech = { model: 'canary', status: 'downloading', pct: 19 };
  ipc.invoke.mockImplementation(async cmd => cmd === 'effective_model_status' ? speech
    : cmd === 'pipeline_snapshot' ? { state: 'idle' } : { available: true, reason: 'ready' });
  await boot();
  state('recording');
  events['model-progress']({ payload: { model: 'canary', pct: 22 } });
  expect(label()).toBe('Listening 0:00');
  expect(pill().dataset.rest).toBeUndefined();
  state('idle');
  expect(label()).toContain('22%');
  speech = { ...speech, model: 'parakeet_int8', pct: 7 };
  events['auth-state-changed']({ payload: null });
  await settle();
  events['model-progress']({ payload: { model: 'canary', pct: 99 } });
  expect(label()).toContain('7%');
  speech.pct = 9;
  events['model-progress']({ payload: { pct: 77 } }); // Old, untagged backends.
  await settle();
  expect(label()).toContain('9%');
});

test('a late status snapshot cannot roll back a newer update for the same download', async () => {
  const speech = { model: 'canary', status: 'downloading', pct: 10 };
  ipc.invoke.mockImplementation(async cmd => cmd === 'effective_model_status' ? speech
    : cmd === 'pipeline_snapshot' ? { state: 'idle' } : { available: true, reason: 'ready' });
  await boot();
  let finish!: (value: typeof speech) => void;
  ipc.invoke.mockReturnValueOnce(new Promise<typeof speech>(resolve => { finish = resolve; }));
  events['model-status']({ payload: speech });
  events['model-progress']({ payload: { model: 'canary', pct: 11 } });
  finish(speech);
  await settle();
  expect(label()).toContain('11%');
  // A retry can legitimately start at a lower percentage.
  events['model-progress']({ payload: { model: 'canary', pct: 1 } });
  expect(label()).toContain('1%');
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
  expect(shown()).toBe(false);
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
  expect(shown()).toBe(false);
  events['press-refused']({ payload: null });
  expect(label()).toContain('Checking');
  state('recording');
  finish({ status: 'ready' });
  await settle();
  expect(label()).toBe('Listening 0:00');
  state('idle');
  expect(shown()).toBe(false);
});

test('a blocked translation needs configuration, not another model download', async () => {
  let reason = 'configuration';
  ipc.invoke.mockImplementation(async cmd => {
    if (cmd === 'effective_model_status') return { model: 'canary', status: 'error', reason };
    if (cmd === 'pipeline_snapshot') return { state: 'idle' };
    return { available: true, reason: 'ready' };
  });
  await boot();
  expect(await answer()).toContain('Settings → Speech');
  expect(label()).not.toContain('download');
  reason = 'damaged';
  events['model-status']({ payload: null });
  await settle();
  expect(await answer()).toContain('Repair');
  expect(label()).toContain('Settings → Speech');
  reason = 'missing';
  events['auth-state-changed']({ payload: null });
  await settle();
  expect(await answer()).toContain('download');
});

test('blocked cloud access calls for a local choice and clears on engine change', async () => {
  let speech = { model: 'cloud', status: 'error' };
  ipc.invoke.mockImplementation(async cmd => {
    if (cmd === 'effective_model_status') return speech;
    if (cmd === 'pipeline_snapshot') return { state: 'idle' };
    return { available: true, reason: 'ready' };
  });
  await boot();
  expect(await answer()).toContain('Choose an on-device engine');
  expect(label()).not.toContain('download');
  speech = { model: 'parakeet_int8', status: 'error' };
  events['settings-changed']({ payload: null });
  await settle();
  expect(await answer()).toContain('download');
  speech = { model: 'cloud', status: 'ready' };
  events['auth-state-changed']({ payload: null });
  await settle();
  await vi.advanceTimersByTimeAsync(5000);
  expect(shown()).toBe(false);
});

test('a long failure stays long enough to read, and a short one does not linger', async () => {
  await boot();
  const reason = 'Keebye couldn’t verify the same terminal session and command access. No key was pressed. Keep one terminal tab open and try again.';
  events['inject-refused']({ payload: { reason } });
  await vi.advanceTimersByTimeAsync(5000);
  expect(label()).toContain(reason);
  expect(shown()).toBe(true);
  await vi.advanceTimersByTimeAsync(5000);
  expect(shown()).toBe(false);
  events['inject-refused']({ payload: { reason: 'Try again.' } });
  expect(label()).toContain('Try again.');
  await vi.advanceTimersByTimeAsync(2700);
  expect(shown()).toBe(false);
});

/** What a key press is told now, once any earlier answer is gone. */
async function answer() {
  await vi.advanceTimersByTimeAsync(10_000);
  events['press-refused']({ payload: null });
  return label();
}
const available = (reason: string) => events['dictation-availability']({ payload: { available: reason === 'ready', reason } });

test.each([
  ['signed_out', 'Sign in to dictate'],
  ['disabled', 'Dictation is paused'],
  ['busy', 'Dictation is busy'],
])('a key press that cannot dictate (%s) is answered with the reason', async (reason, words) => {
  await boot();
  available(reason);
  await settle();
  events['press-refused']({ payload: null });
  expect(shown()).toBe(true);
  expect(pill().dataset.mode).toBe('message');
  expect(label()).toBe(words);
  expect(announcement().textContent).toBe(words);
});

test('a key press during the start says that dictation is being prepared', async () => {
  ipc.invoke.mockImplementation(async cmd => cmd === 'pipeline_snapshot' ? { state: 'loading' }
    : cmd === 'effective_model_status' ? { status: 'ready' } : { available: false, reason: 'busy' });
  await boot();
  events['press-refused']({ payload: null });
  expect(pill().dataset.mode).toBe('message');
  expect(label()).toBe('Preparing dictation…');
});

test('a refused press never covers what is already on the screen', async () => {
  await boot();
  state('transcribing');
  available('busy');
  events['press-refused']({ payload: null });
  expect(label()).toBe('Transcribing…');
  state('idle');
  events['session-error']({ payload: { message: 'No sound detected' } });
  events['press-refused']({ payload: null });
  expect(label()).toBe('No sound detected');
});

test('when dictation stops working the pill says so once, if it lasts', async () => {
  let speech = { model: 'canary', status: 'ready' };
  ipc.invoke.mockImplementation(async cmd => cmd === 'effective_model_status' ? speech
    : cmd === 'pipeline_snapshot' ? { state: 'idle' } : { available: true, reason: 'ready' });
  await boot();
  // Another shortcut was chosen: there is none for a moment.
  available('shortcut');
  await vi.advanceTimersByTimeAsync(1000);
  available('ready');
  await vi.advanceTimersByTimeAsync(5000);
  expect(shown()).toBe(false);
  // Access was taken away. No key press reaches Keebye any more.
  available('permissions');
  await vi.advanceTimersByTimeAsync(2000);
  expect(pill().dataset.mode).toBe('message');
  expect(label()).toBe('Allow access in Settings');
  await vi.advanceTimersByTimeAsync(3000);
  available('permissions');
  await vi.advanceTimersByTimeAsync(5000);
  expect(shown()).toBe(false);
  available('ready');
  // A download that failed is not simply over.
  speech = { ...speech, status: 'error' };
  events['model-status']({ payload: null });
  await settle();
  await vi.advanceTimersByTimeAsync(2000);
  expect(pill().dataset.mode).toBe('message');
  expect(label()).toContain('Speech model unavailable');
});

test.each(['permissions', 'signed_out'])('what was never set up (%s) is left to the setup', async (reason) => {
  ipc.invoke.mockImplementation(async cmd => cmd === 'effective_model_status' ? { status: 'error' }
    : cmd === 'pipeline_snapshot' ? { state: 'idle' } : { available: false, reason });
  await boot();
  await vi.advanceTimersByTimeAsync(10_000);
  expect(shown()).toBe(false);
});

test('a dictation that is cut off says why, whichever arrives first', async () => {
  await boot();
  for (const idleFirst of [true, false]) {
    state('recording');
    if (idleFirst) state('idle');
    available('secure_input');
    state('idle');
    expect(label()).toBe('Paused for secure input');
    expect(pill().dataset.mode).toBe('message');
    await vi.advanceTimersByTimeAsync(3000);
    available('ready');
  }
  // A password field long after a dictation is nobody's news.
  available('secure_input');
  events['secure-input-active']({ payload: { culprit: null } });
  expect(shown()).toBe(false);
});

test('at rest nothing is on the screen and a screen reader hears nothing', async () => {
  expect(shown()).toBe(false);
  expect(announcement().textContent).toBe('');
  await boot();
  for (const reason of ['ready', 'busy', 'signed_out', 'disabled', 'insertion', 'ready']) {
    available(reason);
    await settle();
    expect(shown(), reason).toBe(false);
    expect(announcement().textContent, reason).toBe('');
  }
});

test('the pill comes with the dictation, stays for the result and goes as it was', async () => {
  await boot();
  state({ state: 'connecting' });
  expect(shown()).toBe(true);
  for (const phase of ['recording', 'transcribing', 'injecting']) {
    state(phase);
    expect(shown(), phase).toBe(true);
  }
  state('idle');
  expect(shown()).toBe(false);
  // It sinks with its last words. An empty or another pill would flash.
  expect(label()).toBe('Inserting…');
  expect(pill().dataset.state).toBe('injecting');
  expect(announcement().textContent).toBe('');
  events['factory-sent']({ payload: { message: 'Sent to Factory' } });
  expect(shown()).toBe(true);
  expect(pill().dataset.state).toBe('idle');
  await vi.advanceTimersByTimeAsync(3000);
  expect(shown()).toBe(false);
  expect(label()).toBe('Sent to Factory');
  expect(pill().dataset.tone).toBe('ok');
});

test('the download that dictation waits for is on the screen until it ends', async () => {
  let speech = { model: 'canary', status: 'downloading', pct: 19 };
  ipc.invoke.mockImplementation(async cmd => cmd === 'effective_model_status' ? speech
    : cmd === 'pipeline_snapshot' ? { state: 'idle' } : { available: true, reason: 'ready' });
  await boot();
  expect(shown()).toBe(true);
  expect(announcement().textContent).toBe('Downloading speech model.');
  // Signed out, the download is not what one waits for.
  available('signed_out');
  expect(shown()).toBe(false);
  available('ready');
  expect(shown()).toBe(true);
  speech = { ...speech, status: 'ready' };
  events['model-download-done']({ payload: speech });
  await settle();
  expect(shown()).toBe(false);
});
