// @vitest-environment jsdom
import { readFileSync } from 'node:fs';
import { beforeEach, afterEach, expect, test, vi } from 'vitest';
import type { Settings } from '../src/settings-types';
import { lostClicks } from './first-click';
const ipc = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn(), emit: vi.fn(), close: vi.fn(), minimize: vi.fn(), toggleMaximize: vi.fn() }));
vi.mock('@tauri-apps/api/core', () => ({ invoke: ipc.invoke }));
vi.mock('@tauri-apps/api/event', () => ({ listen: ipc.listen, emit: ipc.emit }));
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ipc }));
// Node 22+ defines its own `localStorage` global, which is undefined without a
// backing file and hides the jsdom one the dashboard uses.
if (typeof localStorage === 'undefined') Object.defineProperty(globalThis, 'localStorage', { configurable: true, value: (globalThis as any).jsdom.window.localStorage });
const el = (id: string) => document.getElementById(id) as HTMLButtonElement;
const settle = async () => { for (let i=0;i<40;i++) await Promise.resolve(); };
function deferred<T>() { let resolve!: (value:T)=>void; const promise=new Promise<T>(r=>{resolve=r;});return {promise,resolve}; }
let events: Record<string,()=>void>;
let report: ReturnType<typeof vi.fn>;
let removeWindowListeners: () => void;
beforeEach(() => {
  vi.resetModules(); vi.resetAllMocks(); events={}; report=vi.fn(); localStorage.clear();
  const registrations = vi.spyOn(window, 'addEventListener');
  removeWindowListeners = () => { for (const [name, handler, options] of registrations.mock.calls) window.removeEventListener(name, handler, options); };
  document.documentElement.innerHTML=readFileSync('settings.html','utf8');
  delete document.body.dataset.collapsed;
  ipc.listen.mockImplementation(async(name,fn)=>{events[name]=fn;return ()=>{};});
  ipc.invoke.mockImplementation(async cmd=>cmd==='dictation_availability'?{available:true,reason:'ready'}:cmd==='effective_model_status'?{status:'ready'}:cmd==='history_list'?[]:undefined);
  for(const key of ['close','minimize','toggleMaximize','emit'] as const)ipc[key].mockResolvedValue(undefined);
});
afterEach(()=>{ removeWindowListeners(); vi.restoreAllMocks(); });
let views: string[];
async function boot() { views=[]; const module=await import('../src/dashboard'); module.wireDashboard(report, id=>views.push(id)); await settle(); return module; }

test('Home opens first, its hint about drafts navigates and keyboard Home returns there', async()=>{
  await boot(); expect(el('panel-home').hidden).toBe(false); expect(el('panel-settings').hidden).toBe(true);
  expect(el('tab-home').getAttribute('aria-selected')).toBe('true');
  expect(el('home-status').textContent).toBe('Ready to dictate');
  document.querySelector<HTMLButtonElement>('#panel-home [data-navigate="factory"]')!.click();
  expect(el('panel-factory').hidden).toBe(false);expect(document.activeElement?.id).toBe('tab-factory');
  el('tab-factory').dispatchEvent(new KeyboardEvent('keydown',{key:'Home'}));
  expect(document.activeElement?.id).toBe('tab-home');expect(el('context-title').textContent).toBe('Home');
  expect(document.querySelectorAll('[role="tabpanel"]:not([hidden])')).toHaveLength(1);
});
test('Home asks a new user only once to teach it a word', async () => {
  localStorage.setItem('keebye.first_steps', '[]');
  const module = await boot(), settings = { dictionary: [] } as unknown as Settings;
  module.renderHomeSettings(settings, false);
  expect([el('first-steps').hidden, el('feature-name').hidden]).toEqual([false, true]);
  // With the step done, or the list put away, the other list has the line.
  module.renderHomeSettings({ ...settings, dictionary: [['kibai', 'Keebye']] }, false);
  expect([el('first-steps').hidden, el('feature-name').hidden]).toEqual([false, false]);
  localStorage.setItem('keebye.first_steps', '[]');
  module.renderHomeSettings(settings, false);
  expect(el('feature-name').hidden).toBe(true);
  el('first-steps-hide').click();
  expect([el('first-steps').hidden, el('feature-name').hidden]).toEqual([true, false]);
});
test('the sidebar has one entry for the Factory, and a failure to open it is said', async () => {
  await boot();
  expect([...document.querySelectorAll('.sidebar button')].filter(button => /factory|terminals/i.test(button.textContent!)).map(button => button.id)).toEqual(['open-factory']);
  el('open-factory').click();
  await settle();
  expect(ipc.invoke.mock.calls.filter(([command]) => command === 'open_terminals')).toHaveLength(1);
  ipc.invoke.mockRejectedValue('no window');
  el('open-factory').click();
  await settle();
  expect(report).toHaveBeenCalledWith('Could not open the Factory. Try again.');
});
test('the entry for the Factory says what is open and how many need the person', async () => {
  let tasks: unknown = [];
  const answer = ipc.invoke.getMockImplementation()!;
  ipc.invoke.mockImplementation(async (cmd, args) => {
    if (cmd === 'terminals_overview') return { open: 1, waiting: 0 };
    if (cmd === 'factory_needs_you') return 0;
    if (cmd === 'tasks_list') { if (typeof tasks === 'string') throw tasks; return tasks; }
    return answer(cmd, args);
  });
  // More than one part of the page listens for the account.
  const heard: [string, (event: unknown) => void][] = [];
  ipc.listen.mockImplementation(async (name, fn) => { heard.push([name, fn]); return () => {}; });
  await boot();
  const badge = el('factory-badge'), says = () => [badge.hidden ? '' : badge.textContent, el('open-factory').dataset.hover];
  const tell = async (name: string, payload?: unknown) => { for (const [of, fn] of heard) if (of === name) fn({ payload }); await settle(); };
  expect(says()).toEqual(['', '1 terminal is open.']);
  await tell('terminals-overview', { open: 4, waiting: 2 });
  await tell('factory-needs-you', 1);
  expect(says()).toEqual(['1', '4 terminals are open, 1 needs you, 2 wait for a usage limit.']);
  tasks = [{ state: 'needs_you' }, { state: 'running', limit: { resets_at: null, retry_at: null } }, { state: 'done' }];
  await tell('tasks-changed');
  await tell('factory-needs-you', 2);
  expect(says()).toEqual(['2', '4 terminals are open, 2 tasks are in the background, 2 need you, 3 wait for a usage limit.']);
  expect(badge.getAttribute('aria-label')).toBe('2 need you');
  // Signed out, the tasks of the account are gone.
  tasks = 'Sign in first.';
  await tell('auth-state-changed', { authenticated: false });
  await tell('factory-needs-you', 1);
  expect(says()).toEqual(['1', '4 terminals are open, 1 needs you, 2 wait for a usage limit.']);
  await tell('terminals-overview', { open: 0, waiting: 0 });
  await tell('factory-needs-you', 0);
  expect(says()).toEqual(['', 'Opens Kee, your terminals and tasks']);
});
test('sidebar toggles, persists, and keeps accessible rail names', async()=>{
  await boot();el('sidebar-toggle').click();
  expect(document.body.dataset.collapsed).toBe('true');expect(localStorage.getItem('keebye.sidebar.collapsed')).toBe('true');
  expect(el('sidebar-toggle').getAttribute('aria-expanded')).toBe('false');
  expect(el('tab-settings').getAttribute('aria-label')).toBe('Settings');
  expect(el('sidebar-toggle').getAttribute('aria-label')).toBe('Expand sidebar');
  el('sidebar-toggle').click();expect(document.body.dataset.collapsed).toBe('false');
});
test('the marker of the open page is measured again once the styles are there', async()=>{
  let top=53,height=18;
  vi.spyOn(HTMLElement.prototype,'offsetTop','get').mockImplementation(()=>top);
  vi.spyOn(HTMLElement.prototype,'offsetHeight','get').mockImplementation(()=>height);
  await boot();
  const marker=()=>['--indicator-y','--indicator-h'].map(name=>document.querySelector<HTMLElement>('.tabs')!.style.getPropertyValue(name));
  expect(marker()).toEqual(['53px','18px']);
  top=0;height=38;window.dispatchEvent(new Event('load'));
  expect(marker()).toEqual(['0px','38px']);
});
test('without the names in the sidebar the hover text says which page it is', async()=>{
  await boot();
  expect(el('tab-insights').dataset.hover).toBe('Your words, pace and streak from the last 30 days');
  expect(el('sidebar-toggle').dataset.hover).toBe('Show only icons in the sidebar');
  el('sidebar-toggle').click();
  expect(el('tab-insights').dataset.hover).toBe('Insights. Your words, pace and streak from the last 30 days');
  expect(el('open-factory').dataset.hover).toBe('Factory. Opens Kee, your terminals and tasks');
  expect(el('tab-invite').dataset.hover).toBe('Invite friends. A message about Keebye that you send yourself');
  expect(el('sidebar-toggle').dataset.hover).toBe('Show the page names');
  el('sidebar-toggle').click();
  expect(el('tab-insights').dataset.hover).toBe('Your words, pace and streak from the last 30 days');
});
test('a saved rail opens at its final width and only animates deliberate changes', async () => {
  localStorage.setItem('keebye.sidebar.collapsed', 'true');
  await boot();
  expect(document.body.dataset.collapsed).toBe('true');
  expect(document.body.hasAttribute('data-animate-sidebar')).toBe(false);
  el('sidebar-toggle').click();
  expect(document.body.hasAttribute('data-animate-sidebar')).toBe(true);
  window.dispatchEvent(new Event('resize'));
  expect(document.body.hasAttribute('data-animate-sidebar')).toBe(false);
  expect(document.body.dataset.collapsed).toBe('false');
});

test('folding is left to the styles: no script moves or measures anything, however fast one clicks', async () => {
  await boot();
  const measured = vi.spyOn(Element.prototype, 'getBoundingClientRect');
  const top = vi.spyOn(HTMLElement.prototype, 'offsetTop', 'get'), height = vi.spyOn(HTMLElement.prototype, 'offsetHeight', 'get');
  const animate = vi.fn(); Element.prototype.animate = animate as unknown as Element['animate'];
  try {
    for (const folded of ['true', 'false', 'true']) {
      el('sidebar-toggle').click();
      // The new state is there at once, only the picture follows.
      expect(document.body.dataset.collapsed).toBe(folded);
      expect(document.body.hasAttribute('data-animate-sidebar')).toBe(true);
    }
    for (const read of [measured, top, height, animate]) expect(read).not.toHaveBeenCalled();
  } finally { delete (Element.prototype as Partial<Element>).animate; }
});
test('sidebar remains usable when storage rejects access', async()=>{
  vi.spyOn(Storage.prototype,'getItem').mockImplementation(()=>{throw Error('blocked');});
  vi.spyOn(Storage.prototype,'setItem').mockImplementation(()=>{throw Error('blocked');});
  await boot();el('sidebar-toggle').click();expect(document.body.dataset.collapsed).toBe('true');expect(report).not.toHaveBeenCalled();
});
test('model and permission gates never show ready from one successful prerequisite', async()=>{
  ipc.invoke.mockImplementation(async cmd=>cmd==='dictation_availability'?{available:true,reason:'ready'}:cmd==='effective_model_status'?{status:'error'}:[]);
  await boot();expect(el('home-status').textContent).toBe('Set up your speech model');expect(el('home-status-action').dataset.navigate).toBe('settings');
  el('home-status-action').click();expect(el('panel-settings').hidden).toBe(false);expect(document.activeElement?.id).toBe('stt-engine');
  ipc.invoke.mockImplementation(async cmd=>cmd==='dictation_availability'?{available:false,reason:'permissions'}:cmd==='effective_model_status'?{status:'ready'}:[]);
  events['dictation-availability']();await settle();
  expect(el('home-status').textContent).toBe('Allow access to start dictating');el('home-status-action').click();expect(el('panel-settings').hidden).toBe(false);
  expect(document.activeElement).toBe(el('permissions-retry'));
});

test('a live keyboard listener with blocked insertion points to access, not another key', async () => {
  ipc.invoke.mockImplementation(async cmd => cmd === 'dictation_availability' ? { available: false, reason: 'insertion' }
    : cmd === 'effective_model_status' ? { status: 'ready' } : []);
  await boot();
  expect(el('home-status').dataset.ready).toBe('false');
  expect(el('home-status').textContent).toMatch(/typing|insertion/i);
  expect(el('home-paste-hint').hidden).toBe(false);
  expect(el('home-paste-hint').textContent).toContain('⌘V');
  expect(el('home-instruction').hidden).toBe(true);
  expect(el('home-status-action').textContent).toBe('Review permissions');
  el('home-status-action').click();
  expect(el('panel-settings').hidden).toBe(false);
  expect(document.activeElement).toBe(el('permissions-retry'));
});

test('a failed shortcut points directly to key selection even when the OS granted access', async () => {
  ipc.invoke.mockImplementation(async cmd => cmd === 'dictation_availability' ? { available: false, reason: 'shortcut' }
    : cmd === 'effective_model_status' ? { status: 'ready' } : []);
  await boot();
  expect(el('home-status').textContent).toBe('Dictation shortcut unavailable');
  expect(el('home-paste-hint').hidden).toBe(true);
  expect(el('home-status-action').textContent).toBe('Choose a shortcut');
  el('home-status-action').click();
  expect(el('panel-settings').hidden).toBe(false);
  expect(el('hotkey-group').contains(document.activeElement)).toBe(true);
});
test('secure input is a temporary pause, not a missing permission or a broken key', async () => {
  let secure = true;
  ipc.invoke.mockImplementation(async command => command === 'dictation_availability'
    ? { available: !secure, reason: secure ? 'secure_input' : 'ready' }
    : command === 'effective_model_status' ? { status: 'ready' } : []);
  await boot();
  expect(el('home-status').textContent).toMatch(/secure input/i);
  expect(el('home-status').dataset.ready).toBe('false');
  expect(el('home-status-action').textContent).toBe('Check again');
  secure = false;
  el('home-status-action').click();
  await settle();
  expect(el('home-status').textContent).toBe('Ready to dictate');
  expect(el('home-status-action').textContent).toBe('Change shortcut');
  expect(ipc.invoke).not.toHaveBeenCalledWith('resume_dictation');
});
test('a pause can be resumed once from Home without changing the saved hotkey', async () => {
  const started = deferred<void>();
  let paused = true;
  ipc.invoke.mockImplementation(async cmd => {
    if (cmd === 'dictation_availability') return { available: !paused, reason: paused ? 'disabled' : 'ready' };
    if (cmd === 'effective_model_status') return { status: 'ready' };
    if (cmd === 'resume_dictation') { await started.promise; paused = false; return; }
    return [];
  });
  await boot();
  const action = el('home-status-action');
  expect(action.textContent).toBe('Resume dictation');
  expect(ipc.invoke.mock.calls.filter(([cmd]) => cmd === 'resume_dictation')).toHaveLength(0);
  action.click(); action.click();
  expect(action.disabled).toBe(true);
  expect(ipc.invoke.mock.calls.filter(([cmd]) => cmd === 'resume_dictation')).toHaveLength(1);
  started.resolve(); await settle();
  expect(el('panel-home').hidden).toBe(false);
  expect(el('home-status').textContent).toBe('Ready to dictate');
  expect(action.textContent).toBe('Change shortcut');
  expect(action.disabled).toBe(false);
  expect(ipc.invoke.mock.calls.filter(([cmd]) => cmd === 'set_settings')).toHaveLength(0);
});

test.each([['Resume dictation', 'disabled'], ['Check again', 'secure_input']])('a double click on %s does not also open Settings', async (label, reason) => {
  let blocked = true;
  ipc.invoke.mockImplementation(async cmd => {
    if (cmd === 'dictation_availability') return { available: !blocked, reason: blocked ? reason : 'ready' };
    if (cmd === 'effective_model_status') return { status: 'ready' };
    return [];
  });
  await boot();
  const action = el('home-status-action');
  expect(action.textContent).toBe(label);
  blocked = false;
  // The second click lands on what the button says by then.
  for (const detail of [1, 2]) { action.dispatchEvent(new MouseEvent('click', { bubbles: true, detail })); await settle(); }
  expect(action.textContent).toBe('Change shortcut');
  expect(el('panel-home').hidden).toBe(false);
});

test('Resume dictation keeps the keyboard on its button, and a held Enter goes no further', async () => {
  let paused = true;
  ipc.invoke.mockImplementation(async cmd => {
    if (cmd === 'dictation_availability') return { available: !paused, reason: paused ? 'disabled' : 'ready' };
    if (cmd === 'effective_model_status') return { status: 'ready' };
    if (cmd === 'resume_dictation') paused = false;
    return [];
  });
  await boot();
  const action = el('home-status-action');
  action.focus(); action.click();
  // A browser takes the focus from a control that is switched off. jsdom leaves it there.
  const other = document.body.appendChild(document.createElement('button')); other.focus(); other.remove();
  await settle();
  expect(action.textContent).toBe('Change shortcut');
  expect(document.activeElement).toBe(action);
  const held = new KeyboardEvent('keydown', { key: 'Enter', repeat: true, bubbles: true, cancelable: true });
  action.dispatchEvent(held);
  expect(held.defaultPrevented).toBe(true);
});

test('a failed resume leaves a retry and points to the menu', async () => {
  ipc.invoke.mockImplementation(async cmd => {
    if (cmd === 'dictation_availability') return { available: false, reason: 'disabled' };
    if (cmd === 'effective_model_status') return { status: 'ready' };
    if (cmd === 'resume_dictation') throw new Error('test');
    return [];
  });
  await boot();
  const action = el('home-status-action');
  action.click(); await settle();
  expect(report).toHaveBeenCalledWith(expect.stringContaining('Enable Dictation'));
  expect(el('home-status').textContent).toBe('Dictation is paused');
  expect(action.disabled).toBe(false);
  expect(action.textContent).toBe('Resume dictation');
});

test('later readiness invalidation rejects an older success and failures have retry', async()=>{
  const old=deferred<{available:boolean;reason:string}>();let queries=0;
  ipc.invoke.mockImplementation(async cmd=>cmd==='dictation_availability'?(++queries===1?old.promise:{available:false,reason:'signed_out'}):cmd==='effective_model_status'?{status:'ready'}:[]);
  await boot();events['auth-state-changed']();await settle();old.resolve({available:true,reason:'ready'});await settle();
  expect(el('home-status').textContent).toBe('Sign in to dictate');
  ipc.invoke.mockRejectedValue(Error('offline'));el('home-retry').click();await settle();expect(el('home-retry').hidden).toBe(false);
  expect(el('home-status').textContent).toBe('Could not check dictation status');
});
test('history uses bounded local reads, text content, and truthful error recovery', async()=>{
  ipc.invoke.mockImplementation(async cmd=>cmd==='history_list'?[{id:1,text:'<img src=x onerror=bad()>',created_at:Date.now()}]:cmd==='dictation_availability'?{available:true,reason:'ready'}:{status:'ready'});
  await boot();expect(ipc.invoke).toHaveBeenCalledWith('history_list',{limit:50,offset:0});
  expect(el('home-recent').querySelector('img')).toBeNull();expect(el('home-recent').textContent).toContain('<img');
  ipc.invoke.mockRejectedValue(Error('offline'));events['history-updated']();await settle();
  expect(el('home-history-message').textContent).toBe('Could not load recent dictations.');expect(el('home-history-retry').hidden).toBe(false);
  ipc.invoke.mockResolvedValue([]);el('home-history-retry').click();await settle();expect(el('home-history-message').textContent).toContain('Hold your key');
});
test('Home does not say it saves history that cannot be opened', async () => {
  ipc.invoke.mockImplementation(async cmd => {
    if (cmd === 'history_list') throw 'Your saved history is locked.';
    if (cmd === 'history_stats') return { available: false, problem: 'Your saved history is locked.' };
    return [];
  });
  const home = await boot();
  home.renderHomeSettings(spoken, false);
  expect(el('home-history-message').textContent).toBe('Saved history is not available. Choose View all to see why.');
  // It stays this way until Keebye starts again, so trying again cannot help.
  expect(el('home-history-retry').hidden).toBe(true);
  expect(el('home-history-note').hidden).toBe(true);
});
test('Home chooses corrections per saved row even when history is paused and the speech mode changed', async () => {
  const item = { id: 8, created_at: Date.now(), text: 'Send the project notes', target_bundle: 'Factory' };
  let latest = { ...item, translated: false };
  ipc.invoke.mockImplementation(async command => command === 'history_list'
    ? [latest, { ...item, id: 7 }, { ...item, id: 6, text: '[command] return' }] : []);
  const home = await boot();
  home.renderHomeAccount({ ...signedIn, session_revision: 10 });
  home.renderHomeSettings({ ...spoken, history_enabled: false }, false);
  expect(el('home-history-note').textContent).toContain('paused');
  const buttons = () => el('home-recent').querySelectorAll<HTMLButtonElement>('.correct');
  expect(buttons()).toHaveLength(2);
  buttons()[0].click();
  expect(el('save-correction')).not.toBeNull();
  el('cancel-correction').click();
  // Only metadata changes. A cached button must not keep the previous route.
  latest = { ...latest, translated: true };
  events['history-updated'](); await settle();
  home.renderHomeSettings({ ...spoken, translate_to_english: false, history_enabled: false }, false);
  buttons()[0].click();
  const draft = el('translation-copy');
  expect(draft.value).toBe(item.text);
  expect(el('save-correction')).toBeNull();
  draft.value = 'Private edit';
  home.renderHomeAccount({ ...signedIn, session_revision: 10 });
  expect(draft.isConnected).toBe(true);
  home.renderHomeAccount({ ...signedIn, session_revision: 11 });
  expect(draft.isConnected).toBe(false);
  expect(draft.value).toBe('');
  buttons()[1].click();
  expect(el('save-correction')).not.toBeNull();
  el('cancel-correction').click();
  expect(el('home-recent').textContent).not.toContain('Private edit');
  expect(ipc.invoke.mock.calls.some(([cmd]) => /set_settings|preview_correction/.test(cmd))).toBe(false);
});

test('Home keeps visible totals on focus, animates only the change and cancels stale frames on error', async () => {
  const pending: FrameRequestCallback[] = [];
  vi.stubGlobal('requestAnimationFrame', (fn: FrameRequestCallback) => pending.push(fn));
  vi.stubGlobal('matchMedia', () => ({ matches: true }));
  const frame = (time: number) => pending.splice(0).forEach(fn => fn(time));
  const now = new Date();
  const date = [now.getFullYear(), String(now.getMonth()+1).padStart(2,'0'), String(now.getDate()).padStart(2,'0')].join('-');
  const day = { date, words: 1200, dictations: 24 };
  const stats = { words_total: 5000, dictations_total: 100, wpm: 150, streak_current: 2, streak_longest: 3, days: [day] };
  const values = () => ['home-words','home-dictations','home-wpm','home-saved'].map(id => el(id).textContent);
  let failed = false;
  ipc.invoke.mockImplementation(async cmd => {
    if (cmd === 'insights_stats') return stats;
    if (cmd === 'history_list' && failed) throw new Error('unavailable');
    return [];
  });
  try {
    await boot();
    frame(0); frame(1000);
    const first = [(1200).toLocaleString(), '24', '150', '22 min'];
    expect(values()).toEqual(first);
    window.dispatchEvent(new Event('focus')); await settle();
    expect(values()).toEqual(first);
    expect(pending).toHaveLength(0);
    day.words += 200; day.dictations++;
    events['history-updated'](); await settle(); frame(1100);
    expect(values()).toEqual(first);
    frame(1250);
    expect(pending.length).toBeGreaterThan(0);
    failed = true;
    events['history-updated'](); await settle();
    frame(2500); frame(3500);
    expect(values()).toEqual(['—', '—', '—', '—']);
    failed = false;
    el('home-history-retry').click(); await settle();
    frame(4000); frame(5000);
    expect(values()).toEqual([(1400).toLocaleString(), '25', '150', '26 min']);
  } finally { vi.unstubAllGlobals(); }
});
test('window buttons call only their intended actions and expose errors', async()=>{
  await boot();el('window-minimize').click();el('window-maximize').click();el('window-close').click();await settle();
  expect(ipc.minimize).toHaveBeenCalledOnce();expect(ipc.toggleMaximize).toHaveBeenCalledOnce();expect(ipc.close).toHaveBeenCalledOnce();
  ipc.close.mockRejectedValue(Error('denied'));el('window-close').click();await settle();expect(report).toHaveBeenCalledWith('Could not change the window. Try again.');
  el('home-history').click();await settle();expect(ipc.emit).toHaveBeenCalledWith('open-history');
});
test('failed listener registration still loads Home snapshots', async()=>{
  ipc.listen.mockRejectedValue(Error('offline'));await boot();expect(el('home-status').textContent).toBe('Ready to dictate');expect(el('home-history-message').hidden).toBe(false);
});

test('external settings refresh the Home summary and reject older snapshots', async()=>{
  const module=await boot(); const old=deferred<any>(); let queries=0;
  const settings={hotkey:'RightCmd',dictionary:[],history_enabled:true} as any;
  module.renderHomeSettings(settings,false);
  ipc.invoke.mockImplementation(async cmd=>cmd==='get_settings'?(++queries===1?old.promise:{...settings,hotkey:'Fn'}):cmd==='dictation_availability'?{available:true,reason:'ready'}:cmd==='history_list'?[]:{status:'ready'});
  events['settings-changed']();await settle();events['settings-changed']();await settle();
  expect(el('home-hotkey').textContent).toBe('Fn');old.resolve(settings);await settle();expect(el('home-hotkey').textContent).toBe('Fn');
});
test('returning focus removes history deleted in the history window', async()=>{
  ipc.invoke.mockImplementation(async cmd=>cmd==='history_list'?[{id:1,text:'Deleted elsewhere',created_at:Date.now()}]:cmd==='dictation_availability'?{available:true,reason:'ready'}:{status:'ready'});
  await boot();expect(el('home-recent').textContent).toContain('Deleted elsewhere');
  ipc.invoke.mockImplementation(async cmd=>cmd==='history_list'?[]:cmd==='dictation_availability'?{available:true,reason:'ready'}:cmd==='get_settings'?{hotkey:'Fn',dictionary:[],history_enabled:true}:{status:'ready'});
  window.dispatchEvent(new Event('focus'));await settle();expect(el('home-recent').textContent).toBe('');expect(el('home-history-message').hidden).toBe(false);
});

test('the window bar owns the collapse control and the profile is the only Account tab', async () => {
  await boot();
  expect(el('sidebar-toggle').closest('.window-bar')).not.toBeNull();
  expect(document.querySelector('.context-bar #sidebar-toggle')).toBeNull();
  expect(document.querySelector('.tabs #tab-account')).toBeNull();
  // The list of tabs names all of them, those in the foot of the sidebar too.
  const owned=document.querySelector('[role="tablist"]')!.getAttribute('aria-owns')!.split(' ');
  expect(owned).toEqual([...document.querySelectorAll('[role="tab"]')].map(tab=>tab.id));
  expect(el('tab-account').classList.contains('sidebar-account')).toBe(true);
  expect(document.querySelectorAll('[aria-controls="panel-account"]')).toHaveLength(1);
  el('tab-account').click();
  expect(el('panel-account').hidden).toBe(false); expect(el('context-title').textContent).toBe('Account');
  el('tab-account').dispatchEvent(new KeyboardEvent('keydown', {key:'Home'}));
  expect(document.activeElement?.id).toBe('tab-home'); expect(el('panel-account').hidden).toBe(true);
  el('tab-home').dispatchEvent(new KeyboardEvent('keydown', {key:'End'}));
  expect(document.activeElement?.id).toBe('tab-account'); expect(el('panel-account').hidden).toBe(false);
});
test('a link to a control opens the page the control is on now, even under the name of its old page', async () => {
  const { openPage } = await boot();
  expect(openPage('account', 'rerun-setup')).toBe(true);
  expect(el('panel-settings').hidden).toBe(false); expect(el('panel-account').hidden).toBe(true);
  expect(document.activeElement).toBe(el('rerun-setup'));
  expect(openPage('account', 'no-such-control')).toBe(true);
  expect(el('panel-account').hidden).toBe(false);
});
test('Dictionary contains both editors and all tabs target one visible page', async () => {
  await boot(); el('tab-dictionary').click();
  expect(el('context-title').textContent).toBe('Dictionary');
  expect(el('dict-from').closest('[role="tabpanel"]')?.id).toBe('panel-dictionary');
  expect(el('snippet-form').closest('[role="tabpanel"]')?.id).toBe('panel-dictionary');
  expect(el('panel-snippets').hidden).toBe(false);
  for (const tab of document.querySelectorAll<HTMLButtonElement>('[role="tab"]')) {
    tab.click(); expect(document.querySelectorAll('[role="tabpanel"]:not([hidden])')).toHaveLength(1);
  }
  expect(el('custom-hotkey-controls').previousElementSibling?.id).toBe('hotkey-group');
});
test('traffic lights have decorative controls and retain accessible names', async () => {
  await boot();
  for (const id of ['close','minimize','maximize']) {
    const button = el(`window-${id}`);
    expect(button.querySelector('.glyph[aria-hidden="true"]')).not.toBeNull();
    expect(button.textContent).toBe('');
    expect(button.type).toBe('button');
    expect(button.getAttribute('aria-label')).toContain('dashboard');
    // The drag region must never sit on a light: Tauri drags only from an element carrying the attribute itself.
    expect(button.closest('[data-tauri-drag-region]')).toBe(document.querySelector('.window-bar'));
    expect(button.hasAttribute('data-tauri-drag-region')).toBe(false);
    expect(button.parentElement!.hasAttribute('data-tauri-drag-region')).toBe(false);
  }
});
test('a press on a light does not take focus, and the frame follows maximize and window focus', async () => {
  let maximized = false;
  const resized: Array<() => void> = [];
  Object.assign(ipc, { isMaximized: vi.fn(async () => maximized), onResized: vi.fn(async (fn: () => void) => { resized.push(fn); return () => {}; }) });
  ipc.toggleMaximize.mockImplementation(async () => { maximized = !maximized; });
  await boot();
  expect(document.body.dataset.maximized).toBe('false');
  const press = new MouseEvent('mousedown', { bubbles: true, cancelable: true });
  el('window-maximize').dispatchEvent(press);
  expect(press.defaultPrevented).toBe(true);
  el('window-maximize').click(); await settle();
  expect(document.body.dataset.maximized).toBe('true');
  expect(el('window-maximize').getAttribute('aria-label')).toBe('Restore dashboard size');
  maximized = false; resized[0](); await settle();
  expect(document.body.dataset.maximized).toBe('false');
  window.dispatchEvent(new Event('blur')); expect(document.body.dataset.windowFocused).toBe('false');
  window.dispatchEvent(new Event('focus')); expect(document.body.dataset.windowFocused).toBe('true');
  delete (ipc as any).isMaximized; delete (ipc as any).onResized;
});

test('each page tells its owner it was opened, in the order clicked', async () => {
  await boot();
  for (const id of ['factory','integrations','insights','home']) {
    el(`tab-${id}`).click();
    expect(el(`panel-${id}`).hidden).toBe(false);
    expect(document.querySelectorAll('[role="tab"][aria-selected="true"]')).toHaveLength(1);
  }
  expect(views).toEqual(['tab-factory', 'tab-integrations', 'tab-insights', 'tab-home']);
});
test('every capability switch and select has a label and a one-sentence description', async () => {
  await boot();
  const ids = ['terminal-mode','task-agent','task-review-default','task-autonomy-cap','agents-can-ask','dictation-mode','live-preview','recognition-hints','history-enabled','history-encrypted','restore-clipboard'];
  for (const id of ids) {
    expect(document.querySelectorAll(`#${id}`)).toHaveLength(1);
    expect(['panel-settings', 'panel-integrations']).toContain(el(id).closest('[role="tabpanel"]')?.id);
    expect(document.querySelector(`label[for="${id}"]`)?.textContent).not.toBe('');
    const hint = el(`${id}-hint`).textContent!.trim();
    expect(el(id).getAttribute('aria-describedby')).toContain(`${id}-hint`);
    expect(hint.endsWith('.')).toBe(true); expect(hint.slice(0, -1)).not.toMatch(/[.!?] /);
  }
});
test('the Factory switches for spoken alerts and voice commands are labelled and described', async () => {
  await boot();
  for (const id of ['task-voice-alerts', 'voice-commands']) {
    expect(document.querySelectorAll(`#${id}`)).toHaveLength(1);
    expect(el(id).closest('section')?.getAttribute('aria-labelledby')).toBe(id === 'voice-commands' ? 'int-agents-title' : 'settings-factory');
    expect(document.querySelector(`label[for="${id}"]`)?.textContent).not.toBe('');
    expect(el(id).getAttribute('aria-describedby')).toContain(`${id}-hint`);
    expect(el(`${id}-hint`).textContent!.trim().endsWith('.')).toBe(true);
  }
  expect(document.querySelector('label[for="task-voice-alerts"]')!.textContent).toBe('Speak when a task finishes');
  expect(document.querySelector('label[for="voice-commands"]')!.textContent).toBe('Voice commands');
});

test('blocked cloud setup opens the engine picker without proposing a download', async () => {
  ipc.invoke.mockImplementation(async cmd => cmd === 'dictation_availability'
    ? { available: true, reason: 'ready' }
    : cmd === 'effective_model_status' ? { model: 'cloud', status: 'error' } : []);
  await boot();
  expect(el('home-status').textContent).toContain('Choose an on-device engine');
  expect(el('home-status').dataset.ready).toBe('false');
  expect(el('home-status-action').textContent).toBe('Open speech settings');
  el('home-status-action').click();
  expect(document.activeElement?.id).toBe('stt-engine');
});

const spoken = {
  hotkey: 'RightCmd', stt_engine: 'canary', stt_language: 'ro-RO', translate_to_english: true,
} as Settings;
const signedIn = { authenticated: true, user: null, entitlement: { status: 'pro' }, capabilities: { canary: true } };
function speechReplies(model: () => unknown, settings: () => unknown = () => spoken) {
  ipc.invoke.mockImplementation(async command => {
    if (command === 'dictation_availability') return { available: true, reason: 'ready' };
    if (command === 'effective_model_status') return model();
    if (command === 'get_settings') return settings();
    return [];
  });
}

test('only the latest read can describe the next dictation, even when model and settings replies arrive out of order', async () => {
  const oldSettings = deferred<Settings>();
  const oldModel = deferred<{ model: string; status: string }>();
  speechReplies(() => ({ model: 'canary', status: 'ready' }));
  const home = await boot();
  home.renderHomeAccount(signedIn);
  home.renderHomeSettings(spoken, false);
  expect(el('home-speech').textContent).toContain('Romanian → English');
  speechReplies(() => oldModel.promise, () => oldSettings.promise);
  events['settings-changed']();
  expect(el('home-speech').textContent).not.toContain('Romanian');
  const fresh = { ...spoken, stt_language: 'PT_br', translate_to_english: false };
  speechReplies(() => ({ model: 'canary', status: 'ready' }), () => fresh);
  events['settings-changed'](); await settle();
  expect(el('home-speech').textContent).toContain('Portuguese dictation');
  oldSettings.resolve(spoken); oldModel.resolve({ model: 'cloud', status: 'ready' }); await settle();
  expect(el('home-speech').textContent).toContain('Portuguese dictation');
  expect(ipc.invoke.mock.calls.filter(([name]) => name === 'get_settings')).toHaveLength(2);
  expect(ipc.invoke).not.toHaveBeenCalledWith('set_settings', expect.anything());
});

test('news from the app waits while the row that leads to the speech settings is pressed', async () => {
  speechReplies(() => ({ model: 'canary', status: 'ready' }));
  const home = await boot();
  home.renderHomeAccount(signedIn);
  home.renderHomeSettings(spoken, false);
  const row = el('home-speech'), fresh = { ...spoken, stt_language: 'pt', translate_to_english: false };
  speechReplies(() => ({ model: 'canary', status: 'ready' }), () => fresh);
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] });
  try {
    for (const name of ['model-status', 'dictation-availability', 'settings-changed']) {
      expect(await lostClicks(async () => { events[name](); await settle(); }, row)).toEqual([]);
      expect(row.hidden).toBe(false);
    }
    await vi.advanceTimersByTimeAsync(50); await settle();
    expect(row.textContent).toContain('Portuguese dictation');
  } finally { vi.useRealTimers(); }
});

test('an unverified plan cannot display active translation, even from a cached ready model', async () => {
  speechReplies(() => ({ model: 'canary', status: 'ready' }));
  const home = await boot();
  home.renderHomeSettings(spoken, false);
  expect(el('home-speech').textContent).not.toContain('English');
  home.renderHomeAccount(signedIn);
  expect(el('home-speech').textContent).toContain('Translation on');
  home.renderHomeAccount({ ...signedIn, premium_verification_required: true });
  expect(el('home-speech').textContent).not.toContain('English');
  speechReplies(() => ({ model: 'canary', status: 'error' }));
  events['auth-state-changed'](); await settle();
  expect(el('home-status').textContent).toContain('Translation unavailable');
  expect(el('home-instruction').hidden).toBe(true);
  expect(el('home-speech').hidden).toBe(true);
  el('home-status-action').click();
  expect(document.activeElement?.id).toBe('stt-engine');
});

test('a damaged model directs Home to Speech for repair even with translation selected', async () => {
  speechReplies(() => ({ model: 'canary', status: 'error', reason: 'damaged' }));
  const home = await boot();
  home.renderHomeAccount(signedIn);
  home.renderHomeSettings(spoken, false);
  expect(el('home-status').textContent).toBe('Repair your speech model');
  expect(el('home-status').dataset.ready).toBe('false');
  expect(el('home-status-action').textContent).toBe('Open speech settings');
  el('home-status-action').click();
  expect(document.activeElement?.id).toBe('stt-engine');
});

test('invalid saved language settings do not ask for a new model', async () => {
  speechReplies(() => ({ model: 'canary', status: 'error', reason: 'configuration' }));
  const home = await boot();
  home.renderHomeSettings({ ...spoken, translate_to_english: false }, false);
  home.renderHomeAccount(signedIn);
  expect(el('home-status').textContent).toContain('Check speech settings');
  expect(el('home-status-action').textContent).toBe('Open speech settings');
});

test('an effective Free fallback describes Standard only when translation is off', async () => {
  speechReplies(() => ({ model: 'parakeet_int8', status: 'ready' }));
  const home = await boot();
  home.renderHomeAccount({ ...signedIn, capabilities: { canary: false } });
  home.renderHomeSettings(spoken, false);
  expect(el('home-speech').textContent).not.toMatch(/Romanian|English|Parakeet/);
  home.renderHomeSettings({ ...spoken, translate_to_english: false }, false);
  expect(el('home-speech').textContent).toContain('Parakeet Standard');
  expect(el('home-speech').textContent).not.toMatch(/Romanian|English|Canary/);
});

test('missing models, failed summary reads, permission loss and unknown source tags clear a previous route', async () => {
  speechReplies(() => ({ model: 'canary', status: 'ready' }));
  const home = await boot();
  home.renderHomeAccount(signedIn);
  for (const tag of ['en', 'auto', 'private-client-string', 'ro-']) {
    home.renderHomeSettings({ ...spoken, stt_language: tag }, false);
    expect(el('home-speech').textContent).not.toMatch(/English|private-client-string/);
  }
  home.renderHomeSettings(spoken, true);
  expect(el('home-speech').textContent).not.toContain('Romanian');
  home.renderHomeSettings(spoken, false);
  expect(el('home-speech').textContent).toContain('Romanian');
  speechReplies(() => ({ model: 'canary', status: 'ready' }), () => { throw Error('private-error'); });
  events['settings-changed'](); await settle();
  expect(el('home-speech').textContent).not.toMatch(/Romanian|private-error/);
  home.renderHomeSettings(spoken, false);
  speechReplies(() => ({ model: 'canary', status: 'downloading' }));
  events['model-status'](); await settle();
  expect(el('home-speech').hidden).toBe(true);
  expect(el('home-speech').textContent).not.toContain('Romanian');
  ipc.invoke.mockImplementation(async command => command === 'dictation_availability'
    ? { available: false, reason: 'permissions' } : { model: 'canary', status: 'ready' });
  events['dictation-availability'](); await settle();
  expect(el('home-speech').textContent).not.toContain('Romanian');
});

test('a saved Apple Speech choice can never appear as an active Windows engine', async () => {
  speechReplies(() => ({ model: 'native', status: 'ready' }));
  const home = await boot();
  const settings = { ...spoken, stt_engine: 'native', translate_to_english: false };
  home.renderHomeSettings(settings, false);
  expect(el('home-speech').textContent).toContain('System language');
  vi.spyOn(navigator, 'userAgent', 'get').mockReturnValue('Windows NT 10.0; Win64; x64');
  home.renderHomeSettings(settings, false);
  expect(el('home-speech').textContent).not.toMatch(/System language|Apple Speech/);
});

test('a pending refresh keeps keyboard focus and removes stale language claims until readiness is known', async () => {
  speechReplies(() => ({ model: 'canary', status: 'ready' }));
  const home = await boot();
  home.renderHomeAccount(signedIn);
  home.renderHomeSettings(spoken, false);
  const speech = el('home-speech');
  speech.focus();
  expect(el('home-instruction').hidden).toBe(false);
  events['settings-changed']();
  expect(speech.hidden).toBe(false);
  expect(speech.textContent).toContain('Speech settings');
  expect(speech.textContent).not.toContain('English');
  await settle();
  expect(document.activeElement).toBe(speech);
  expect(speech.textContent).toContain('Romanian → English');
  ipc.invoke.mockRejectedValue(Error('offline'));
  events['model-status'](); await settle();
  expect(el('home-instruction').hidden).toBe(true);
  expect(speech.hidden).toBe(true);
  expect(document.activeElement).toBe(el('home-status-action'));
});

test('Today follows the saved gesture and drops the cue if the shortcut or dictation becomes unavailable', async () => {
  const home = await boot();
  const message = el('home-history-message');
  home.renderHomeSettings({ ...spoken, dictation_mode: 'tap' }, false);
  expect(message.textContent).toContain('Tap your key');
  expect(message.textContent).not.toContain('Hold');
  home.renderHomeSettings(spoken, true);
  expect(message.textContent).toBe('Nothing dictated yet today.');
  home.renderHomeSettings({ ...spoken, dictation_mode: 'hold' }, false);
  expect(message.textContent).toContain('Hold your key');
  speechReplies(() => ({ model: 'canary', status: 'error' }));
  events['model-status'](); await settle();
  expect(message.textContent).toBe('Nothing dictated yet today.');
  expect(el('home-instruction').hidden).toBe(true);
});

test('busy dictation keeps a stable Home layout and suppresses unconfirmed speech details', async () => {
  let busy = false;
  ipc.invoke.mockImplementation(async command => {
    if (command === 'dictation_availability') return { available: !busy, reason: busy ? 'busy' : 'ready' };
    if (command === 'effective_model_status') return { model: 'canary', status: 'ready' };
    return [];
  });
  const home = await boot();
  home.renderHomeAccount(signedIn);
  home.renderHomeSettings(spoken, false);
  const button = el('home-speech');
  button.focus();
  busy = true;
  events['dictation-availability'](); await settle();
  // An update or a check of the model files makes Keebye busy as well.
  expect(el('home-status').textContent).toBe('Keebye is busy');
  expect(el('home-status').dataset.ready).toBe('false');
  // Nothing needs fixing while Keebye listens or transcribes.
  expect(el('home-status-action').textContent).toBe('Change shortcut');
  expect(el('home-status-action').dataset.focus).toBe('hotkey-group');
  expect(button.hidden).toBe(false);
  expect(button.textContent).toContain('Speech settings');
  expect(button.textContent).not.toContain('Translation');
  expect(document.activeElement).toBe(button);
  expect(el('home-instruction').hidden).toBe(true);
  busy = false;
  events['dictation-availability'](); await settle();
  expect(button.textContent).toContain('Romanian → English');
});

test('the draft guide distinguishes setup from a working shortcut and explains the key order', async () => {
  const home = await boot();
  const prefs: Settings = { ...spoken, factory_modifier: 'RightOption', factory_destination: 'claude', factory_target: false };
  home.renderHomeSettings(prefs, false);
  // Words spoken now stay in the current app, so say first that the shortcut is off.
  expect(el('home-talk-text').textContent).toBe('The draft shortcut is off. Turn it on to draft for ChatGPT or Claude.');
  expect(el('home-talk-title').textContent).not.toContain('Draft in Claude');
  home.renderHomeSettings({ ...prefs, factory_target: true }, false);
  expect(el('home-talk-title').textContent).toBe('Draft in Claude');
  expect(el('home-talk-text').textContent).toBe('Hold Right Option, then Right Command and speak. Review before sending.');
});

test('the line for drafts reads as a finished sentence before the settings arrive', () => {
  expect(el('home-talk-title').textContent).toBe('Draft by voice');
  expect(el('home-talk-text').textContent).toBe('Draft for ChatGPT or Claude.');
});

test('settings that cannot be read are no reason to ask for different keys', async () => {
  const home = await boot();
  home.renderHomeSettings(spoken, true);
  expect(el('home-talk-text').textContent).toBe('Draft for ChatGPT or Claude.');
});

test('the line for drafts comes before the list, which can be long', async () => {
  await boot();
  const row = el('home-talk-title').closest('section')!;
  expect(row.compareDocumentPosition(el('home-recent')) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
});

test('an overdue Pro check is named on Home instead of a coding task that would be refused', async () => {
  const home = await boot();
  const prefs: Settings = { ...spoken, factory_modifier: 'RightOption', factory_destination: 'tasks', factory_target: true };
  const row = () => [el('home-talk-title').textContent, el('home-talk-text').textContent];
  home.renderHomeSettings(prefs, false);
  home.renderHomeAccount({ ...signedIn, plan_label: 'Pro, check needed', premium_verification_required: true });
  expect(row()).toEqual(['Draft by voice', 'Coding tasks are paused. Check Pro access in Account, or choose ChatGPT or Claude.']);
  // Drafts for ChatGPT and Claude need no Pro, so nothing else is promised and they still work.
  home.renderHomeSettings({ ...prefs, factory_target: false }, false);
  expect(row()[1]).toBe('The draft shortcut is off. Turn it on to draft for ChatGPT or Claude.');
  home.renderHomeSettings({ ...prefs, factory_destination: 'claude' }, false);
  expect(row()[0]).toBe('Draft in Claude');
  home.renderHomeSettings(prefs, false);
  home.renderHomeAccount({ ...signedIn, plan_label: 'Pro' });
  expect(row()[0]).toBe('Start a coding task');
});

test('the scene for drafts shows the app that gets them', async () => {
  const home = await boot();
  el('feature-draft').click();
  const logos = () => [...document.querySelectorAll<HTMLImageElement>('#feature-draft-panel .fs-window img')]
    .map(icon => icon.getAttribute('src')?.split('/').pop());
  const prefs: Settings = { ...spoken, factory_modifier: 'RightOption', factory_destination: 'claude', factory_target: true };
  home.renderHomeSettings(prefs, false);
  expect(logos()).toEqual(['claude.png']);
  home.renderHomeSettings({ ...prefs, factory_destination: 'chatgpt' }, false);
  expect(logos()).toEqual(['chatgpt.png']);
  home.renderHomeSettings({ ...prefs, factory_destination: 'tasks', task_agent: 'codex' }, false);
  expect(logos()).toEqual(['codex.png']);
  home.renderHomeSettings({ ...prefs, factory_destination: 'tasks', task_agent: 'claude' }, false);
  expect(logos()).toEqual(['claude-code.png']);
  // Off, it shows what a draft would be like, and that needs no Pro.
  home.renderHomeSettings({ ...prefs, factory_destination: 'tasks', factory_target: false }, false);
  expect(logos()).toEqual(['chatgpt.png']);
});
