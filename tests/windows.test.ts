// @vitest-environment jsdom
import { readFileSync } from 'node:fs';
import { beforeEach, afterEach, test, expect, vi } from 'vitest';
const ipc = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn(), close: vi.fn() }));
vi.mock('@tauri-apps/api/core', () => ({invoke:ipc.invoke}));
vi.mock('@tauri-apps/api/event', () => ({listen:ipc.listen}));
vi.mock('@tauri-apps/api/window', () => ({getCurrentWindow: () => ({close:ipc.close})}));
let events: Record<string, Function>;
const el = (id: string) => document.getElementById(id) as HTMLInputElement;
async function settle() { for(let i=0;i<50;i++) await Promise.resolve(); }
function deferred<T>() { let resolve!: (value:T)=>void; let reject!: (reason:unknown)=>void; const promise = new Promise<T>((a,b)=>{resolve=a;reject=b;}); return {resolve,reject,promise}; }
beforeEach(() => { vi.resetModules(); vi.useFakeTimers(); ipc.invoke.mockReset(); ipc.close.mockReset(); events={}; ipc.listen.mockImplementation(async (name, fn)=>{events[name]=fn; return ()=>{};}); });
afterEach(() => {vi.clearAllTimers();vi.useRealTimers();});
async function login() {document.documentElement.innerHTML=readFileSync('login.html','utf8'); await import('../src/login'); await settle();}
test('login opening blocks duplicate requests and waiting expires through cancellation', async () => {
  const open=deferred<void>(); ipc.invoke.mockImplementation((cmd)=>cmd==='auth_open_login'?open.promise:Promise.resolve());
  await login(); el('google').click();el('email').click();
  expect(ipc.invoke).toHaveBeenCalledTimes(1); expect(el('google').disabled).toBe(true);
  open.resolve();await settle();expect(el('waiting').hidden).toBe(false);
  await vi.advanceTimersByTimeAsync(300000);await settle();
  expect(ipc.invoke).toHaveBeenCalledWith('auth_cancel_login');expect(el('choices').hidden).toBe(false);
  expect(el('status').textContent).toContain('timed out');
});
test('login cancellation failure stays waiting and can retry', async () => {
  ipc.invoke.mockResolvedValue(undefined);await login();el('google').click();await settle();
  ipc.invoke.mockRejectedValueOnce('offline');el('retry').click();await settle();
  expect(el('waiting').hidden).toBe(false);expect(el('status').textContent).toContain('offline');
  el('retry').click();await settle();expect(el('choices').hidden).toBe(false);
});
test('login error before open reply cannot restore waiting', async () => {
  const open=deferred<void>();ipc.invoke.mockReturnValue(open.promise);await login();el('email').click();
  events['login-error']({payload:{message:'Expired'}});open.resolve();await settle();
  expect(el('waiting').hidden).toBe(true);expect(el('status').textContent).toBe('Expired');
});
test('pill queries effective model after unrelated events, reflects denial and recording timer', async () => {
  document.documentElement.innerHTML=readFileSync('pill.html','utf8');
  ipc.invoke.mockImplementation(async cmd=> cmd==='effective_model_status'?{status:'error'}:cmd==='pipeline_snapshot'?{state:'idle'}:{available:false,reason:'signed_out'});
  await import('../src/pill');await settle();
  expect(document.querySelector('.label')?.textContent).toBe('Sign in to dictate');
  events['dictation-availability']({payload:{available:true,reason:'ready'}});
  events['model-download-done']({payload:null});await settle();
  expect(el('pill').dataset.rest).toBe('error');
  events['pill-state']({payload:'recording'});await vi.advanceTimersByTimeAsync(2000);
  expect(document.querySelector('.label')?.textContent).toBe('Listening 0:02');
  events['pill-state']({payload:'idle'});expect(el('pill').dataset.state).toBe('idle');
});
test('pill late boot replies cannot replace live pipeline or availability', async () => {
  document.documentElement.innerHTML=readFileSync('pill.html','utf8');
  const snapshot=deferred<{state:string}>(), availability=deferred<unknown>();
  ipc.invoke.mockImplementation(cmd=>cmd==='pipeline_snapshot'?snapshot.promise:cmd==='dictation_availability'?availability.promise:Promise.resolve({status:'ready'}));
  await import('../src/pill');await settle();events['pill-state']({payload:'recording'});
  events['dictation-availability']({payload:{available:false,reason:'disabled'}});
  snapshot.resolve({state:'idle'});availability.resolve({available:true,reason:'ready'});await settle();
  expect(el('pill').dataset.state).toBe('recording');events['pill-state']({payload:'idle'});
  expect(document.querySelector('.label')?.textContent).toBe('Dictation is turned off');
});
test('pill refreshes engine readiness on settings-changed without download events', async () => {
  document.documentElement.innerHTML=readFileSync('pill.html','utf8');
  let model={status:'ready'};
  ipc.invoke.mockImplementation(async cmd=>cmd==='effective_model_status'?model:cmd==='pipeline_snapshot'?{state:'idle'}:{available:true,reason:'ready'});
  await import('../src/pill');await settle();expect(el('pill').dataset.rest).toBe('mic');
  model={status:'error'};events['settings-changed']({payload:null});await settle();
  expect(el('pill').dataset.rest).toBe('error');
  model={status:'ready'};events['settings-changed']({payload:null});await settle();
  expect(el('pill').dataset.rest).toBe('mic');
});
test('pill requeries effective model after auth changes and rejects late old replies', async () => {
  document.documentElement.innerHTML=readFileSync('pill.html','utf8');
  const old=deferred<{status:string}>();let calls=0;
  ipc.invoke.mockImplementation(async cmd=>{
    if(cmd==='effective_model_status')return ++calls===1 ? old.promise : {status:'ready'};
    if(cmd==='pipeline_snapshot')return {state:'idle'};
    if(cmd==='dictation_availability')return {available:true,reason:'ready'};
    throw new Error(`Unexpected command: ${cmd}`);
  });
  await import('../src/pill');await settle();
  events['auth-state-changed']({payload:{capabilities:{canary:false}}});await settle();
  old.resolve({status:'error'});await settle();
  expect(calls).toBe(2);expect(el('pill').dataset.rest).toBe('mic');
});
test('pill boot loading clears to permissions after init releases with only availability', async () => {
  document.documentElement.innerHTML=readFileSync('pill.html','utf8');
  let state='loading';
  ipc.invoke.mockImplementation(async cmd=>cmd==='pipeline_snapshot'?{state}:cmd==='effective_model_status'?{status:'ready'}:{available:false,reason:'busy'});
  await import('../src/pill');await settle();
  expect(document.querySelector('.label')?.textContent).toBe('Preparing dictation…');
  state='idle';events['dictation-availability']({payload:{available:false,reason:'permissions'}});await settle();
  expect(el('pill').dataset.state).toBe('idle');
  expect(document.querySelector('.label')?.textContent).toBe('Allow access in Settings');
});

test('pill availability snapshots cannot overwrite newer pipeline events or restart recording timer', async () => {
  document.documentElement.innerHTML=readFileSync('pill.html','utf8');
  const pending=deferred<{state:string}>();let queries=0;
  ipc.invoke.mockImplementation(async cmd=>cmd==='pipeline_snapshot'?(++queries===1?{state:'loading'}:pending.promise):cmd==='effective_model_status'?{status:'ready'}:{available:false,reason:'busy'});
  await import('../src/pill');await settle();
  events['dictation-availability']({payload:{available:false,reason:'permissions'}});await settle();
  expect(queries).toBe(2);
  events['pill-state']({payload:'recording'});
  await vi.advanceTimersByTimeAsync(2000);
  pending.resolve({state:'idle'});await settle();
  events['dictation-availability']({payload:{available:false,reason:'busy'}});await settle();
  expect(el('pill').dataset.state).toBe('recording');
  expect(document.querySelector('.label')?.textContent).toBe('Listening 0:02');
  events['pill-state']({payload:'idle'});
  expect(document.querySelector('.label')?.textContent).toBe('Dictation is busy');
});

test('pill newest availability snapshot wins over boot and overlapping refreshes', async () => {
  document.documentElement.innerHTML=readFileSync('pill.html','utf8');
  const replies=[deferred<{state:string}>(),deferred<{state:string}>(),deferred<{state:string}>()];let queries=0;
  ipc.invoke.mockImplementation(async cmd=>cmd==='pipeline_snapshot'?replies[queries++].promise:cmd==='effective_model_status'?{status:'ready'}:{available:false,reason:'busy'});
  await import('../src/pill');await settle();
  events['dictation-availability']({payload:{available:false,reason:'busy'}});await settle();
  events['dictation-availability']({payload:{available:false,reason:'permissions'}});await settle();
  expect(queries).toBe(3);
  replies[2].resolve({state:'idle'});await settle();
  replies[1].resolve({state:'loading'});replies[0].resolve({state:'loading'});await settle();
  expect(el('pill').dataset.state).toBe('idle');
  expect(document.querySelector('.label')?.textContent).toContain('Allow access in Settings');
});

test('pill waits for pipeline listener registration before boot snapshots', async () => {
  document.documentElement.innerHTML=readFileSync('pill.html','utf8');
  const registered=deferred<void>();
  ipc.listen.mockImplementation(async (name,fn)=>{
    if(name==='pill-state')await registered.promise;
    events[name]=fn;return ()=>{};
  });
  ipc.invoke.mockImplementation(async cmd=>cmd==='pipeline_snapshot'?{state:'idle'}:cmd==='effective_model_status'?{status:'ready'}:{available:false,reason:'permissions'});
  await import('../src/pill');await settle();
  expect(ipc.invoke.mock.calls.some(([cmd])=>cmd==='pipeline_snapshot')).toBe(false);
  registered.resolve();await settle();
  expect(ipc.invoke).toHaveBeenCalledWith('pipeline_snapshot');
  expect(document.querySelector('.label')?.textContent).toContain('Allow access in Settings');
});

test('pill failed availability snapshot retries without another event', async () => {
  document.documentElement.innerHTML=readFileSync('pill.html','utf8');let queries=0;
  ipc.invoke.mockImplementation(async cmd=>{
    if(cmd==='pipeline_snapshot') {
      if(++queries===2)throw 'Unavailable';
      return {state:queries===1?'loading':'idle'};
    }
    return cmd==='effective_model_status'?{status:'ready'}:{available:false,reason:'busy'};
  });
  await import('../src/pill');await settle();
  events['dictation-availability']({payload:{available:false,reason:'permissions'}});await settle();
  expect(el('pill').dataset.state).toBe('loading');
  await vi.advanceTimersByTimeAsync(1000);await settle();
  expect(el('pill').dataset.state).toBe('idle');
  expect(document.querySelector('.label')?.textContent).toContain('Allow access in Settings');
});

test('pill reconciliation retries stop after a bounded budget', async () => {
  document.documentElement.innerHTML=readFileSync('pill.html','utf8');let queries=0;
  ipc.invoke.mockImplementation(async cmd=>{
    if(cmd==='pipeline_snapshot'){queries++;throw 'Unavailable';}
    return cmd==='effective_model_status'?{status:'ready'}:{available:false,reason:'permissions'};
  });
  await import('../src/pill');await settle();
  await vi.advanceTimersByTimeAsync(10000);
  expect(queries).toBeGreaterThan(1);expect(queries).toBeLessThanOrEqual(3);
  const stopped=queries;await vi.advanceTimersByTimeAsync(60000);expect(queries).toBe(stopped);
  expect(el('pill').classList.contains('visible')).toBe(true);
});

test('pill retry timer is invalidated by recording and does not reset its timer', async () => {
  document.documentElement.innerHTML=readFileSync('pill.html','utf8');let queries=0;
  ipc.invoke.mockImplementation(async cmd=>{
    if(cmd==='pipeline_snapshot'){queries++;throw 'Unavailable';}
    return cmd==='effective_model_status'?{status:'ready'}:{available:false,reason:'busy'};
  });
  await import('../src/pill');await settle();
  events['pill-state']({payload:'recording'});
  await vi.advanceTimersByTimeAsync(2000);
  expect(queries).toBe(1);expect(el('pill').dataset.state).toBe('recording');
  expect(document.querySelector('.label')?.textContent).toBe('Listening 0:02');
});

test.each(['dictation-availability','pill-state'])('pill recovers rejected %s registration with fallback snapshots', async failed => {
  document.documentElement.innerHTML=readFileSync('pill.html','utf8');let registrations=0;
  ipc.listen.mockImplementation(async (name,fn)=>{
    if(name===failed && ++registrations===1)throw 'Unavailable';
    events[name]=fn;return ()=>{};
  });
  ipc.invoke.mockImplementation(async cmd=>cmd==='pipeline_snapshot'?{state:'idle'}:cmd==='effective_model_status'?{status:'ready'}:{available:false,reason:'permissions'});
  await import('../src/pill');await settle();
  expect(el('pill').classList.contains('visible')).toBe(true);
  expect(ipc.invoke).toHaveBeenCalledWith('pipeline_snapshot');
  expect(ipc.invoke).toHaveBeenCalledWith('dictation_availability');
  expect(document.querySelector('.label')?.textContent).toContain('status unavailable');
  await vi.advanceTimersByTimeAsync(1000);await settle();
  expect(registrations).toBe(2);
  expect(document.querySelector('.label')?.textContent).toContain('Allow access in Settings');
  events['pill-state']({payload:'recording'});
  expect(el('pill').dataset.state).toBe('recording');
});

test('pill persistent critical listener failures stay visible and stop retrying', async () => {
  document.documentElement.innerHTML=readFileSync('pill.html','utf8');let registrations=0;
  ipc.listen.mockImplementation(async (name,fn)=>{
    if(name==='pill-state'||name==='dictation-availability'){registrations++;throw 'Unavailable';}
    events[name]=fn;return ()=>{};
  });
  ipc.invoke.mockImplementation(async cmd=>cmd==='pipeline_snapshot'?{state:'idle'}:cmd==='effective_model_status'?{status:'ready'}:{available:true,reason:'ready'});
  await import('../src/pill');await settle();await vi.advanceTimersByTimeAsync(10000);
  expect(registrations).toBe(6);
  expect(el('pill').classList.contains('visible')).toBe(true);
  expect(document.querySelector('.label')?.textContent).toContain('status unavailable');
  await vi.advanceTimersByTimeAsync(60000);expect(registrations).toBe(6);
});

test('pill newer availability cancels the failed snapshot retry timer', async () => {
  document.documentElement.innerHTML=readFileSync('pill.html','utf8');let queries=0;
  ipc.invoke.mockImplementation(async cmd=>{
    if(cmd==='pipeline_snapshot') {
      if(++queries===1)throw 'Unavailable';
      return {state:'idle'};
    }
    return cmd==='effective_model_status'?{status:'ready'}:{available:false,reason:'busy'};
  });
  await import('../src/pill');await settle();
  events['dictation-availability']({payload:{available:false,reason:'permissions'}});await settle();
  await vi.advanceTimersByTimeAsync(10000);
  expect(queries).toBe(2);
  expect(document.querySelector('.label')?.textContent).toContain('Allow access in Settings');
});

test('pill listener recovery snapshots cannot undo a newer live recording event', async () => {
  document.documentElement.innerHTML=readFileSync('pill.html','utf8');let registrations=0,queries=0;
  const snapshot=deferred<{state:string}>();
  ipc.listen.mockImplementation(async (name,fn)=>{
    if(name==='pill-state' && ++registrations===1)throw 'Unavailable';
    events[name]=fn;return ()=>{};
  });
  ipc.invoke.mockImplementation(async cmd=>cmd==='pipeline_snapshot'?(++queries===1?{state:'loading'}:snapshot.promise):cmd==='effective_model_status'?{status:'ready'}:{available:false,reason:'permissions'});
  await import('../src/pill');await settle();
  await vi.advanceTimersByTimeAsync(250);await settle();
  expect(queries).toBe(2);
  events['pill-state']({payload:'recording'});
  await vi.advanceTimersByTimeAsync(2750);
  snapshot.resolve({state:'idle'});await settle();
  expect(el('pill').dataset.state).toBe('recording');
  expect(document.querySelector('.label')?.textContent).toBe('Listening 0:02');
});

test('pill boot waits for availability registration when init finishes before attachment', async () => {
  document.documentElement.innerHTML=readFileSync('pill.html','utf8');
  const registered=deferred<void>();let state='loading';
  ipc.listen.mockImplementation(async (name,fn)=>{
    if(name==='dictation-availability')await registered.promise;
    events[name]=fn;return ()=>{};
  });
  ipc.invoke.mockImplementation(async cmd=>cmd==='pipeline_snapshot'?{state}:cmd==='effective_model_status'?{status:'ready'}:{available:false,reason:'permissions'});
  await import('../src/pill');await settle();
  expect(el('pill').classList.contains('visible')).toBe(true);
  expect(ipc.invoke.mock.calls.some(([cmd])=>cmd==='pipeline_snapshot')).toBe(false);
  // The worker releases initialization before the availability listener exists;
  // its completion notification is therefore missed, with no later event.
  state='idle';expect(events['dictation-availability']).toBeUndefined();
  registered.resolve();await settle();
  expect(ipc.invoke).toHaveBeenCalledWith('pipeline_snapshot');
  expect(el('pill').dataset.state).toBe('idle');
  expect(document.querySelector('.label')?.textContent).toContain('Allow access in Settings');
});
