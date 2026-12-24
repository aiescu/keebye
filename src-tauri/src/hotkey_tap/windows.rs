//! Windows global hotkey listener built on a `WH_KEYBOARD_LL` low-level
//! keyboard hook.
//!
//! Mirrors the macOS CGEventTap design ([`super::macos`]): a dedicated thread
//! installs the hook and runs a `GetMessageW` message loop (a low-level hook is
//! delivered to the installing thread and only fires while that thread pumps
//! messages). Key-down / key-up events for the configured hotkey are fed into
//! [`HotkeyMachine`]; resulting [`Cmd`]s are forwarded to the caller via
//! `on_cmd` (invoked on the hook thread). A thread timer drives the recording
//! limit only during a gesture. A slow one looks whether the hook is still
//! there, because Windows can remove a hook without telling anyone.
//!
//! As on macOS, the machine is told before every hotkey event whether the key
//! is held or tapped (`trigger`), and it hears about every other non-modifier
//! key going down so a shortcut on the hotkey is not taken for a tap. What it
//! notices besides commands (`hotkey::Note`) goes to the caller through
//! `on_note`, on the hook thread.
//!
//! Unlike macOS there is no mouse hook here: a click with the hotkey held is
//! not reported. The machine's own limit on how long a tap may be held
//! (`hotkey::TAP_MAX_HOLD`) is what keeps such a press from leaving a
//! recording running; a quick Alt-click under the tap trigger still starts
//! one, which the next tap or Escape ends. `docs/WINDOWS.md` lists it.
//!
//! Windows has no Fn/Globe key, so [`HotKey::Fn`] maps to **Right-Ctrl** here.
//! See [`key_to_vk`] for the full mapping.
//!
//! ## State ownership
//!
//! A `WH_KEYBOARD_LL` hook proc is a bare `extern "system"` function with no
//! user-data pointer, but it always runs on the thread that installed the hook.
//! So the machine, the callback, and the hook/timer handles live in a
//! thread-local ([`HOOK_STATE`]) owned entirely by the hook thread — the direct
//! analogue of the macOS tap thread's `Rc<RefCell<..>>`, and likewise never
//! crossing a thread boundary.

use std::cell::RefCell;
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use std::time::Instant;

use keebye_core::custom_hotkey::{ChordMachine, Held, HookWatch, KeyEvent, Modifiers};
use keebye_core::gesture::Modifiers as HeldModifiers;
use keebye_core::hotkey::{Cmd, HotkeyMachine, Note, Trigger};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, MapVirtualKeyW, MAPVK_VSC_TO_VK_EX, VK_ESCAPE, VK_LCONTROL, VK_LMENU,
    VK_LSHIFT, VK_LWIN, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, KillTimer, PeekMessageW, PostThreadMessageW,
    SetTimer, SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, HC_ACTION, HHOOK,
    KBDLLHOOKSTRUCT, LLKHF_INJECTED, MSG, PM_NOREMOVE, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP,
    WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

use super::{HotKey, TapError};
use crate::paste_key::OWN_KEYS;

/// Keep the same maximum-utterance check cadence while recording.
const TICK_INTERVAL_MS: u32 = 100;
/// How often to look whether the hook is still there.
const WATCH_INTERVAL_MS: u32 = 10_000;

fn register_timer() -> usize {
    // SAFETY: null HWND ties the timer and callback to this thread's queue.
    let id = unsafe { SetTimer(None, 0, TICK_INTERVAL_MS, Some(tick_timer_proc)) };
    if id == 0 {
        eprintln!("keebye: recording timer unavailable, try the shortcut again");
    }
    id
}

struct CapTimer {
    id: usize,
    register: fn() -> usize,
}

impl CapTimer {
    fn new() -> Self {
        Self {
            id: 0,
            register: register_timer,
        }
    }

    /// Require a failsafe before starting capture, even for custom chords.
    fn arm(&mut self) -> bool {
        if self.id == 0 {
            self.id = (self.register)();
        }
        self.id != 0
    }

    fn stop(&mut self) {
        if self.id != 0 {
            // SAFETY: this timer lives only on the thread that installed it.
            let _ = unsafe { KillTimer(None, std::mem::take(&mut self.id)) };
        }
    }
}

impl Drop for CapTimer {
    fn drop(&mut self) {
        self.stop();
    }
}

thread_local! {
    /// Per-hook-thread state. `Some` only between [`install_hook`] and
    /// [`teardown_hook`]. Accessed by the hook proc and the timer proc, both of
    /// which run on this same thread, so a `RefCell` (not a `Mutex`) suffices.
    static HOOK_STATE: RefCell<Option<HookState>> = const { RefCell::new(None) };
}

/// State owned by the hook thread. Never crosses a thread boundary.
struct HookState {
    machine: HotkeyMachine,
    /// Polled between gestures; while it returns `false` the hotkey is passed
    /// through to the focused app instead of being swallowed. It stays `true`
    /// while Keebye is busy: `on_cmd` refuses that start, and the press is
    /// swallowed without one.
    armed: Box<dyn Fn(bool) -> bool>,
    on_cmd: Box<dyn Fn(Cmd, HeldModifiers) -> bool>,
    /// Told what the machine noticed besides commands.
    on_note: Box<dyn Fn(Note)>,
    /// Hold or tap, asked before each hotkey event.
    trigger: Box<dyn Fn() -> Trigger>,
    /// Virtual-key code of the watched hotkey (see [`key_to_vk`]).
    target_vk: u32,
    custom: Option<ChordMachine>,
    target_scan: u32,
    /// Who has the hotkey's current press, repeats and release included.
    /// Windows must see all of a press or none of it. Half of one leaves the
    /// key stuck down, and a lone tap opens the Start menu or a menu bar.
    held: Held,
    /// Windows is about to see a lone tap: of Alt, because Keebye kept the key
    /// that was pressed with it, or of the hotkey, because Windows has that one
    /// down. The hook has to show it another key (see [`keyboard_hook_proc`]).
    mask_alt: bool,
    anchor: Instant,
    hook: HHOOK,
    watch: HookWatch,
    timer: CapTimer,
}

impl HookState {
    fn now_ms(&self) -> u64 {
        self.anchor.elapsed().as_millis() as u64
    }

    /// Pass on what the last machine event gave to tell. Called before the
    /// event's command is emitted: a stopping press has to be known before
    /// the stop it leads to.
    fn tell(&mut self) {
        if let Some(note) = self.machine.take_note() {
            (self.on_note)(note);
        }
    }

    fn emit(&mut self, cmd: Cmd, held: HeldModifiers) {
        if cmd == Cmd::None {
            return;
        }
        if !(self.on_cmd)(cmd, held) && cmd == Cmd::StartRecording {
            self.machine.refuse();
        }
    }

    /// Handle one low-level keyboard event. Returns `true` to swallow it (so the
    /// focused app never sees our hotkey / a cancelling Escape), mirroring the
    /// macOS tap's `CallbackResult::Drop`.
    fn handle_key(&mut self, wparam: WPARAM, lparam: LPARAM) -> bool {
        // SAFETY: for a `WH_KEYBOARD_LL` hook with `code == HC_ACTION`, `lParam`
        // points at a `KBDLLHOOKSTRUCT` owned by the OS for the duration of the
        // call. We only read it.
        let kbd = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
        self.watch.called();
        self.process_key(wparam.0 as u32, kbd, key_is_down)
    }

    fn process_key(&mut self, msg: u32, kbd: &KBDLLHOOKSTRUCT, held: impl Fn(u32) -> bool) -> bool {
        let swallowed = self.route_key(msg, kbd, held);
        self.stop_timer_if_idle();
        swallowed
    }

    fn stop_timer_if_idle(&mut self) {
        if self.timer.id != 0
            && !self.machine.is_active()
            && self
                .custom
                .as_ref()
                .and_then(ChordMachine::cap_deadline_ms)
                .is_none()
        {
            self.timer.stop();
        }
    }

    fn route_key(&mut self, msg: u32, kbd: &KBDLLHOOKSTRUCT, held: impl Fn(u32) -> bool) -> bool {
        // Never let a paste or another key that Keebye sends start, stop or
        // cancel a recording.
        if !is_key_press(kbd) {
            return false;
        }
        let vk = kbd.vkCode;
        let is_down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
        let is_up = msg == WM_KEYUP || msg == WM_SYSKEYUP;

        if let Some(custom) = &mut self.custom {
            if !is_down && !is_up {
                return false;
            }
            if kbd.scanCode == self.target_scan && kbd.flags.0 & 0x01 == 0 {
                // The hook runs before asynchronous state is updated for this
                // terminal key. Modifier events have already been delivered.
                custom.set_trigger((self.trigger)());
                let modifiers = Modifiers {
                    ctrl: held(0xA2) || held(0xA3),
                    alt: held(0xA4) || held(0xA5),
                    shift: held(0xA0) || held(0xA1),
                    meta: held(0x5B) || held(0x5C),
                };
                let mut refused = false;
                let owned = custom.key_event(
                    KeyEvent {
                        down: is_down,
                        repeat: false,
                        modifiers,
                        alt_graph: held(0xA5),
                        now_ms: self.anchor.elapsed().as_millis() as u64,
                    },
                    &self.armed,
                    |cmd| {
                        if cmd == Cmd::StartRecording && !self.timer.arm() {
                            return false;
                        }
                        let accepted = (self.on_cmd)(cmd, HeldModifiers::default());
                        refused = cmd == Cmd::StartRecording && !accepted;
                        accepted
                    },
                );
                if custom.take_refused() {
                    (self.on_note)(Note::Refused);
                }
                if is_down && self.held == Held::Up {
                    // The chord machine hands a refused start to the app in
                    // front, which would run its own shortcut for it. Keep it.
                    let ours = owned || refused;
                    self.held = if ours { Held::Owned } else { Held::Passed };
                    self.mask_alt = ours && modifiers.alt;
                }
                let swallowed = self.held == Held::Owned;
                if is_up {
                    self.held = Held::Up;
                    // Windows can have it down, as with the presets below.
                    return swallowed && !held(vk);
                }
                return swallowed;
            }
            if is_down && vk == VK_ESCAPE.0 as u32 {
                return custom.cancel(|cmd| (self.on_cmd)(cmd, HeldModifiers::default()));
            }
            return false;
        }

        if vk == self.target_vk {
            if self.machine.is_active() && !(self.armed)(true) {
                self.machine.escape();
            }
            self.machine.set_trigger((self.trigger)());
            if is_down {
                // A repeat goes where the press went and never starts anything,
                // even if Keebye was switched on or became idle since.
                if self.held != Held::Up {
                    return self.held == Held::Owned;
                }
                self.held = Held::Passed;
                // Inert hotkey (dictation off, signed out, trial over): pass the
                // key through rather than swallowing it. The swallow decision
                // here happens before the caller's gate in `on_cmd`, so without
                // this a gated-off Keebye would still eat the chosen key
                // system-wide. Only checked between gestures — an in-flight
                // gesture must run to completion.
                if !self.machine.is_active() && !(self.armed)(false) {
                    // The hook sees no mouse, so a long Ctrl-click counts too.
                    if let Some(modifiers) = held_modifiers(self.target_vk, held) {
                        let now = self.now_ms();
                        self.machine
                            .pass(now, modifiers != HeldModifiers::default());
                    }
                    return false;
                }
                let Some(modifiers) = held_modifiers(self.target_vk, held) else {
                    return false;
                };
                if !self.machine.is_active() && !self.timer.arm() {
                    // Pass this press, including repeats and its release.
                    return false;
                }
                // Keebye's from here on, even if the start is refused.
                self.held = Held::Owned;
                self.mask_alt = modifiers.option;
                let now = self.now_ms();
                let cmd = self
                    .machine
                    .preset_down(now, modifiers != HeldModifiers::default());
                self.tell();
                self.emit(cmd, modifiers);
                return true;
            }
            if is_up {
                // A pass-through AltGr press (or a key held before the hook
                // started) owns its release, including during a tap recording.
                let now = self.now_ms();
                if std::mem::replace(&mut self.held, Held::Up) != Held::Owned {
                    self.machine.passed_up(now);
                    self.tell();
                    return false;
                }
                let cmd = self.machine.key_up(now);
                self.tell();
                self.emit(cmd, HeldModifiers::default());
                // Windows has the key down if it stopped waiting for an answer,
                // or if the press began in front of an elevated window, where
                // the hook is not called. Then it needs the release as well.
                self.mask_alt = held(self.target_vk);
                return !self.mask_alt;
            }
            return false;
        }

        // Escape cancels an in-progress gesture (and is swallowed); outside a
        // gesture it is none of our business.
        if is_down && vk == VK_ESCAPE.0 as u32 {
            if !self.machine.is_active() {
                return false;
            }
            let cmd = self.machine.escape();
            self.emit(cmd, HeldModifiers::default());
            return true;
        }

        // Any other key pressed while the hotkey is down makes that press a
        // shortcut, not a tap (see `HotkeyMachine::other_key`). Modifiers do
        // not count, matching macOS where they are not key-downs.
        if is_down && !is_modifier_vk(vk) {
            let cmd = self.machine.other_key();
            self.tell();
            self.emit(cmd, HeldModifiers::default());
        }

        false
    }

    /// Go on with a fresh hook and give the old one back. That one can have
    /// missed a release, so do not take the next press for a repeat.
    fn renew(&mut self, hook: HHOOK) -> HHOOK {
        self.watch = HookWatch::default();
        self.held = Held::Up;
        if let Some(custom) = &mut self.custom {
            custom.resync(false);
        }
        std::mem::replace(&mut self.hook, hook)
    }

    /// Drive the max-utterance cap timer.
    fn tick(&mut self, id: usize, now: u64) {
        // A WM_TIMER already in the queue can outlive KillTimer. The machine
        // rechecks the current deadline even if Windows reused the same id.
        if id == 0 || id != self.timer.id {
            return;
        }
        // A failed mic start or worker cancellation can end a toggle without
        // any further input. Retire it locally without sending another Cancel.
        if !(self.armed)(true) {
            if let Some(custom) = &mut self.custom {
                custom.cancel(|_| true);
            } else {
                self.machine.escape();
            }
            self.timer.stop();
            return;
        }
        if let Some(custom) = &mut self.custom {
            custom.tick(now, |cmd| (self.on_cmd)(cmd, HeldModifiers::default()));
        } else {
            let cmd = self.machine.tick(now);
            self.emit(cmd, HeldModifiers::default());
        }
        self.stop_timer_if_idle();
    }
}

/// PowerToys puts this mark on a key-up that it sends right after the key it
/// presses in place of Caps Lock, so that input methods do not see both. It
/// hides the event from the hooks that run after its own. This one can run first.
const POWERTOYS_HIDDEN: usize = 0x111;

/// Whether an event stands for a key press of the user. A sent key counts, as
/// that is how PowerToys and AutoHotkey remap one.
fn is_key_press(kbd: &KBDLLHOOKSTRUCT) -> bool {
    let hidden = matches!(kbd.dwExtraInfo, OWN_KEYS | POWERTOYS_HIDDEN);
    // Programs send Alt (VK_MENU, VK_LMENU, VK_RMENU) and VK_LWIN for reasons
    // of their own. Keebye's window library taps Alt to bring a window to the
    // front. VK_PACKET is a typed character and not a key.
    let ambiguous = matches!(kbd.vkCode, 0x12 | 0x5B | 0xA4 | 0xA5 | 0xE7);
    // Some tools mark the Ctrl of a Ctrl+C they send as an extended key, and
    // Windows takes that for VK_RCONTROL. They leave out the scan code, which
    // a remapping tool fills in.
    let bare_ctrl = kbd.vkCode == 0xA3 && kbd.scanCode == 0;
    !(kbd.flags.contains(LLKHF_INJECTED) && (hidden || ambiguous || bare_ctrl))
}

/// Shift, Ctrl, Alt, Win and Caps Lock, in their generic and left/right forms.
fn is_modifier_vk(vk: u32) -> bool {
    // VK_SHIFT..VK_MENU, VK_CAPITAL, VK_LWIN/VK_RWIN, VK_LSHIFT..VK_RMENU.
    matches!(vk, 0x10..=0x12 | 0x14 | 0x5B | 0x5C | 0xA0..=0xA5)
}

/// Whether a virtual key is physically down right now.
fn key_is_down(vk: u32) -> bool {
    // SAFETY: plain state query; the high bit of the result means "down".
    (unsafe { GetAsyncKeyState(vk as i32) } as u16) & 0x8000 != 0
}

/// Read each side independently. An AltGr press may arrive as a synthetic
/// Left Ctrl followed by Right Alt. Reserve that sequence and all combinations
/// with an already-held Right Alt for typing, even when a recording is active.
fn held_modifiers(target_vk: u32, down: impl Fn(u32) -> bool) -> Option<HeldModifiers> {
    let other = |key: u16| u32::from(key) != target_vk && down(u32::from(key));
    let control = other(VK_LCONTROL.0) || other(VK_RCONTROL.0);
    if other(VK_RMENU.0) || (target_vk == u32::from(VK_RMENU.0) && control) {
        return None;
    }
    let left = other(VK_LSHIFT.0);
    let right = other(VK_RSHIFT.0);
    Some(HeldModifiers {
        option: other(VK_LMENU.0),
        control,
        shift: left || right,
        right_option: false,
        right_shift: right && !left && !other(VK_LWIN.0) && !other(VK_RWIN.0),
    })
}

/// Handle to the running hook. Dropping it (or calling [`TapHandle::stop`])
/// posts `WM_QUIT` to the hook thread's message loop and joins the thread.
pub struct TapHandle {
    thread_id: u32,
    thread: Option<JoinHandle<()>>,
}

impl TapHandle {
    pub(crate) fn is_running(&self) -> bool {
        self.thread
            .as_ref()
            .is_some_and(|thread| !thread.is_finished())
    }

    pub fn stop(self) {
        // Drop impl does the work.
    }
}

impl Drop for TapHandle {
    fn drop(&mut self) {
        // Break the `GetMessageW` loop; the thread then tears the hook down.
        // SAFETY: FFI post to a thread we own; harmless if the thread already
        // exited (the post simply fails).
        if self.is_running() {
            unsafe {
                let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
            }
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Spawn the low-level keyboard-hook listener thread for `key`.
///
/// `armed` is polled on the hook thread at the start of each gesture; while it
/// returns `false` the hotkey is passed straight through to the focused app
/// instead of being swallowed. `on_cmd` is called from the hook thread with
/// every non-`None` command the hotkey machine produces. A start it refuses
/// ends the gesture, but the press stays swallowed. `trigger` is asked on
/// the hook thread before each hotkey event whether the key is held or tapped.
/// `on_note` is called on the hook thread with what the machine noticed
/// besides commands. Blocks until the hook is installed (or fails).
/// Windows has no Accessibility gate, so this never returns
/// [`TapError::NotTrusted`]; a failed hook install returns
/// [`TapError::CreateFailed`].
pub fn spawn_tap(
    key: HotKey,
    armed: impl Fn(bool) -> bool + Send + 'static,
    on_cmd: impl Fn(Cmd, HeldModifiers) -> bool + Send + 'static,
    trigger: impl Fn() -> Trigger + Send + 'static,
    on_note: impl Fn(Note) + Send + 'static,
) -> Result<TapHandle, TapError> {
    let (ready_tx, ready_rx) = mpsc::channel::<Result<u32, TapError>>();

    let thread = thread::Builder::new()
        .name("keebye-hotkey-hook".into())
        .spawn(move || {
            hook_thread(
                key,
                Box::new(armed),
                Box::new(on_cmd),
                Box::new(trigger),
                Box::new(on_note),
                ready_tx,
            )
        })
        .map_err(|_| TapError::CreateFailed)?;

    match ready_rx.recv() {
        Ok(Ok(thread_id)) => Ok(TapHandle {
            thread_id,
            thread: Some(thread),
        }),
        Ok(Err(e)) => {
            let _ = thread.join();
            Err(e)
        }
        Err(_) => {
            let _ = thread.join();
            Err(TapError::CreateFailed)
        }
    }
}

/// The hook thread: install the hook, report readiness, pump messages until
/// `WM_QUIT`, then tear the hook down.
fn hook_thread(
    key: HotKey,
    armed: Box<dyn Fn(bool) -> bool>,
    on_cmd: Box<dyn Fn(Cmd, HeldModifiers) -> bool>,
    trigger: Box<dyn Fn() -> Trigger>,
    on_note: Box<dyn Fn(Note)>,
    ready_tx: mpsc::Sender<Result<u32, TapError>>,
) {
    let thread_id = unsafe { GetCurrentThreadId() };
    // Establish the thread queue before signaling readiness so an immediate
    // shutdown can post WM_QUIT even before the first GetMessageW.
    // SAFETY: the call uses a local buffer and leaves queued messages intact.
    let _ = unsafe { PeekMessageW(&mut MSG::default(), None, 0, 0, PM_NOREMOVE) };
    // SAFETY: installs the hook on this thread and stores its handle
    // in the thread-local. All FFI here targets the current thread only.
    match unsafe { install_hook(key, armed, on_cmd, trigger, on_note) } {
        Ok(()) => {
            let _ = ready_tx.send(Ok(thread_id));
        }
        Err(e) => {
            let _ = ready_tx.send(Err(e));
            return;
        }
    }

    // SAFETY: standard message-pump FFI; runs until `WM_QUIT`.
    unsafe { run_message_loop() };

    // SAFETY: removes the hook + timer installed above, on the same thread.
    unsafe { teardown_hook() };
}

/// Map the platform-agnostic [`HotKey`] to a Windows virtual-key code.
///
/// Windows has no Fn/Globe key and no Command key, so:
/// - [`HotKey::Fn`] → Right-Ctrl (the documented Fn→Right-Ctrl mapping),
/// - [`HotKey::LeftCmd`] / [`HotKey::RightCmd`] → Left/Right-Win (closest
///   physical position to the macOS Command keys),
/// - [`HotKey::LeftOption`] / [`HotKey::RightOption`] → Left/Right-Alt.
///
// TODO(windows): verify on VM — Win as push-to-talk is swallowed by the hook
// (return 1), so it should not open the Start menu, but confirm in practice.
fn key_to_vk(key: HotKey) -> u32 {
    match key {
        HotKey::Custom(_) => 0,
        HotKey::Fn => VK_RCONTROL.0 as u32,
        HotKey::LeftCmd => VK_LWIN.0 as u32,
        HotKey::RightCmd => VK_RWIN.0 as u32,
        HotKey::LeftOption => VK_LMENU.0 as u32,
        HotKey::RightOption => VK_RMENU.0 as u32,
    }
}

/// Install the keyboard hook and store the thread-local state.
///
/// # Safety
/// Must be called on the hook thread; the installed hook and timer are torn down
/// by [`teardown_hook`] on the same thread.
unsafe fn install_hook(
    key: HotKey,
    armed: Box<dyn Fn(bool) -> bool>,
    on_cmd: Box<dyn Fn(Cmd, HeldModifiers) -> bool>,
    trigger: Box<dyn Fn() -> Trigger>,
    on_note: Box<dyn Fn(Note)>,
) -> Result<(), TapError> {
    let hook = set_hook().map_err(|_| TapError::CreateFailed)?;

    let (custom, target_scan) = match key {
        HotKey::Custom(chord) => {
            let scan = u32::from(chord.code.windows_scan_code());
            let vk = MapVirtualKeyW(scan, MAPVK_VSC_TO_VK_EX);
            (
                Some(ChordMachine::new(chord, GetAsyncKeyState(vk as i32) < 0)),
                scan,
            )
        }
        _ => (None, 0),
    };
    HOOK_STATE.with(|cell| {
        *cell.borrow_mut() = Some(HookState {
            machine: HotkeyMachine::new(),
            armed,
            on_cmd,
            on_note,
            trigger,
            target_vk: key_to_vk(key),
            custom,
            target_scan,
            held: if key_is_down(key_to_vk(key)) {
                Held::Passed
            } else {
                Held::Up
            },
            mask_alt: false,
            anchor: Instant::now(),
            hook,
            watch: HookWatch::default(),
            timer: CapTimer::new(),
        });
    });
    // It ends with this thread.
    SetTimer(None, 0, WATCH_INTERVAL_MS, Some(watch_timer_proc));
    Ok(())
}

/// # Safety
/// Must be called on the hook thread.
unsafe fn set_hook() -> windows::core::Result<HHOOK> {
    let hinstance = HINSTANCE(GetModuleHandleW(PCWSTR::null())?.0);
    SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_hook_proc), Some(hinstance), 0)
}

/// Remove the hook + timer and drop the thread-local state.
///
/// # Safety
/// Must be called on the hook thread that installed them.
unsafe fn teardown_hook() {
    HOOK_STATE.with(|cell| {
        if let Some(state) = cell.borrow_mut().take() {
            let _ = UnhookWindowsHookEx(state.hook);
        }
    });
}

/// Pump the hook thread's message queue until `WM_QUIT` (posted by
/// [`TapHandle::drop`]) or a `GetMessageW` error.
///
/// # Safety
/// Standard message-loop FFI; must run on the hook thread.
unsafe fn run_message_loop() {
    let mut msg = MSG::default();
    loop {
        // GetMessageW returns > 0 for a message, 0 on WM_QUIT, -1 on error.
        let ret = GetMessageW(&mut msg, None, 0, 0);
        if ret.0 <= 0 {
            break;
        }
        let _ = TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
}

/// The low-level keyboard hook procedure. Runs on the hook thread during message
/// dispatch. Swallows the hotkey's own events (returns 1) when they are part of
/// a gesture; otherwise passes them on via `CallNextHookEx`.
unsafe extern "system" fn keyboard_hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let (swallow, mask_alt) = HOOK_STATE.with(|cell| match cell.borrow_mut().as_mut() {
            Some(state) => (
                state.handle_key(wparam, lparam),
                std::mem::take(&mut state.mask_alt),
            ),
            None => (false, false),
        });
        // A lone Alt tap moves the app in front to its menu bar, and one of a
        // Windows key opens the Start menu. The text would go there. The key is
        // still down here. Sending a key runs this procedure again before it
        // returns, so the state is free by now.
        if mask_alt {
            crate::paste_key::press_mask_key();
        }
        if swallow {
            return LRESULT(1);
        }
    }
    // The `hhk` argument is ignored by modern Windows; `None` is the documented
    // call.
    CallNextHookEx(None, code, wparam, lparam)
}

/// Timer callback driving [`HotkeyMachine::tick`] on the hook thread.
unsafe extern "system" fn tick_timer_proc(_hwnd: HWND, _msg: u32, id: usize, _time: u32) {
    HOOK_STATE.with(|cell| {
        if let Some(state) = cell.borrow_mut().as_mut() {
            state.tick(id, state.now_ms());
        }
    });
}

/// Put in a fresh hook if Windows has removed the old one (see [`HookWatch`]).
unsafe extern "system" fn watch_timer_proc(_hwnd: HWND, _msg: u32, _id: usize, _time: u32) {
    // Win, Shift, Ctrl and Alt. Every shortcut has one of them. The low bit says
    // that the key went down since a program last asked for it. If another
    // program was faster, the next press tells.
    let keys = [0x5B, 0x5C, 0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5]
        .into_iter()
        .fold(0, |all, vk| all | GetAsyncKeyState(vk) as u16);
    let renew = HOOK_STATE.with(|cell| {
        cell.borrow_mut().as_mut().is_some_and(|state| {
            let recording = state.timer.id != 0;
            let watch = &mut state.watch;
            watch.may_renew(keys & 1 != 0, keys & 0x8000 != 0, recording, state.held)
        })
    });
    if !renew {
        return;
    }
    // Without a new hook the old one stays. This thread takes no key events in
    // between, so none of them can reach both.
    let Ok(new) = set_hook() else { return };
    let old = HOOK_STATE.with(|cell| cell.borrow_mut().as_mut().map(|state| state.renew(new)));
    if let Some(old) = old {
        let _ = UnhookWindowsHookEx(old);
    }
}

#[cfg(test)]
#[path = "windows_speech_route_ci.rs"]
mod win32_speech_route_ci;

#[cfg(test)]
mod tests {
    use super::*;
    use keebye_core::admission::Admission;
    use keebye_core::gesture::{select, Gesture, Modifier};
    use std::sync::Arc;
    use windows::Win32::UI::Input::KeyboardAndMouse::{VK_CAPITAL, VK_PACKET};

    pub(super) fn harness(key: HotKey) -> (HookState, mpsc::Receiver<(Cmd, HeldModifiers)>) {
        let (tx, rx) = mpsc::channel();
        (
            HookState {
                machine: HotkeyMachine::new(),
                armed: Box::new(|_| true),
                on_cmd: Box::new(move |cmd, held| tx.send((cmd, held)).is_ok()),
                on_note: Box::new(|_| {}),
                trigger: Box::new(|| Trigger::Tap),
                target_vk: key_to_vk(key),
                custom: None,
                target_scan: 0,
                held: Held::Up,
                mask_alt: false,
                anchor: Instant::now(),
                hook: HHOOK::default(),
                watch: HookWatch::default(),
                timer: CapTimer::new(),
            },
            rx,
        )
    }

    pub(super) fn press(hook: &mut HookState, msg: u32, held: &[u16]) -> bool {
        let event = KBDLLHOOKSTRUCT {
            vkCode: hook.target_vk,
            ..Default::default()
        };
        hook.process_key(msg, &event, |vk| held.contains(&(vk as u16)))
    }

    #[test]
    fn no_timer_means_no_start_and_the_next_press_can_retry() {
        let (mut hook, rx) = harness(HotKey::RightCmd);
        hook.timer.register = || 0;
        assert!(!press(&mut hook, WM_KEYDOWN, &[]));
        hook.timer.register = register_timer;
        assert!(!press(&mut hook, WM_KEYDOWN, &[]), "repeat of passed key");
        assert!(!press(&mut hook, WM_KEYUP, &[]));
        assert_eq!(hook.timer.id, 0);
        assert!(rx.try_recv().is_err());
        assert!(press(&mut hook, WM_KEYDOWN, &[]));
        assert_eq!(rx.try_recv().unwrap().0, Cmd::StartRecording);
        let id = hook.timer.id;
        assert_ne!(id, 0);
        assert!(press(&mut hook, WM_KEYUP, &[]));
        assert_eq!(hook.timer.id, id, "tap still active");
        hook.tick(id.wrapping_add(1), 400_000);
        assert_eq!(hook.timer.id, id);
        assert!(press(&mut hook, WM_KEYDOWN, &[]));
        assert!(press(&mut hook, WM_KEYUP, &[]));
        assert_eq!(hook.timer.id, 0);
        assert_eq!(rx.try_recv().unwrap().0, Cmd::StopAndInsert);
    }

    #[test]
    fn worker_cancellation_retires_the_timer_without_another_key_or_command() {
        let (mut hook, rx) = harness(HotKey::RightCmd);
        assert!(press(&mut hook, WM_KEYDOWN, &[]));
        assert!(press(&mut hook, WM_KEYUP, &[]));
        assert_eq!(rx.try_recv().unwrap().0, Cmd::StartRecording);
        let id = hook.timer.id;
        hook.armed = Box::new(|active| !active);
        hook.tick(id, 100);
        assert_eq!(hook.timer.id, 0);
        assert!(!hook.machine.is_active());
        hook.tick(id, 500_000);
        assert!(rx.try_recv().is_err());
        assert!(press(&mut hook, WM_KEYDOWN, &[]));
        assert_eq!(rx.try_recv().unwrap().0, Cmd::StartRecording);
    }

    #[test]
    fn custom_shortcuts_need_a_timer_and_do_not_restart_it_on_repeat_or_tap() {
        use keebye_core::custom_hotkey::{Chord, KeyCode};
        let chord = Chord {
            code: KeyCode::parse("KeyK").unwrap(),
            modifiers: Modifiers {
                ctrl: true,
                shift: true,
                ..Default::default()
            },
        };
        let event = KBDLLHOOKSTRUCT {
            vkCode: u32::from(b'K'),
            scanCode: u32::from(chord.code.windows_scan_code()),
            ..Default::default()
        };
        let held = |vk| matches!(vk, 0xA2 | 0xA0);
        for trigger in [Trigger::Tap, Trigger::Hold] {
            let (mut hook, rx) = harness(HotKey::Custom(chord));
            hook.custom = Some(ChordMachine::new(chord, false));
            hook.target_scan = event.scanCode;
            hook.trigger = Box::new(move || trigger);
            hook.timer.register = || 0;
            assert!(!hook.process_key(WM_KEYDOWN, &event, held));
            hook.timer.register = register_timer;
            assert!(!hook.process_key(WM_KEYDOWN, &event, held));
            assert!(!hook.process_key(WM_KEYUP, &event, held));
            assert!(rx.try_recv().is_err());
            assert!(hook.process_key(WM_KEYDOWN, &event, held));
            let id = hook.timer.id;
            assert_ne!(id, 0);
            assert!(hook.process_key(WM_KEYDOWN, &event, held));
            if trigger == Trigger::Tap {
                assert!(hook.process_key(WM_KEYUP, &event, held));
            }
            assert_eq!(hook.timer.id, id);
            let end = hook.custom.as_ref().unwrap().cap_deadline_ms().unwrap();
            hook.tick(id, end - 1);
            assert_eq!(hook.timer.id, id);
            hook.tick(id, end);
            assert_eq!(hook.timer.id, 0);
            hook.tick(id, end + 1);
            assert_eq!(rx.try_recv().unwrap().0, Cmd::StartRecording);
            assert_eq!(rx.try_recv().unwrap().0, Cmd::StopAndInsert);
            assert!(rx.try_recv().is_err());
        }
    }

    #[test]
    fn a_refused_custom_shortcut_never_reaches_the_app_in_front() {
        use keebye_core::custom_hotkey::{Chord, KeyCode};
        // Ctrl+Shift+K deletes a line in some editors.
        let chord = Chord {
            code: KeyCode::parse("KeyK").unwrap(),
            modifiers: Modifiers {
                ctrl: true,
                shift: true,
                ..Default::default()
            },
        };
        let event = KBDLLHOOKSTRUCT {
            vkCode: u32::from(b'K'),
            scanCode: u32::from(chord.code.windows_scan_code()),
            ..Default::default()
        };
        let held = |vk| matches!(vk, 0xA2 | 0xA0);
        for trigger in [Trigger::Hold, Trigger::Tap] {
            let (mut hook, admission) = wired(HotKey::Custom(chord), trigger);
            hook.custom = Some(ChordMachine::new(chord, false));
            hook.target_scan = event.scanCode;
            assert!(admission.admit(Cmd::StartRecording));
            assert!(admission.admit(Cmd::StopAndInsert));
            assert!(hook.process_key(WM_KEYDOWN, &event, held));
            admission.release();
            assert!(hook.process_key(WM_KEYDOWN, &event, held), "repeat");
            assert_eq!((admission.state(), hook.timer.id), ("idle", 0));
            assert!(hook.process_key(WM_KEYUP, &event, |_| false));
            // The plain letter was never Keebye's.
            assert!(!hook.process_key(WM_KEYDOWN, &event, |_| false));
            assert!(!hook.process_key(WM_KEYUP, &event, |_| false));
            assert!(hook.process_key(WM_KEYDOWN, &event, held));
            assert_eq!(admission.state(), "recording");
        }
    }

    #[test]
    fn a_shortcut_with_left_alt_never_leaves_windows_a_lone_alt_tap() {
        use keebye_core::custom_hotkey::{Chord, KeyCode};
        let chord = Chord {
            code: KeyCode::parse("KeyK").unwrap(),
            modifiers: Modifiers {
                alt: true,
                ..Default::default()
            },
        };
        let letter = KBDLLHOOKSTRUCT {
            vkCode: u32::from(b'K'),
            scanCode: u32::from(chord.code.windows_scan_code()),
            ..Default::default()
        };
        let alt = |vk| vk == u32::from(VK_LMENU.0);
        for trigger in [Trigger::Hold, Trigger::Tap] {
            let (mut hook, admission) = wired(HotKey::Custom(chord), trigger);
            hook.custom = Some(ChordMachine::new(chord, false));
            hook.target_scan = letter.scanCode;
            // The press that starts, one that stops or comes too early, and
            // one after dictation was switched off, which the app gets whole.
            for kept in [true, true, false] {
                if !kept {
                    hook.armed = Box::new(|_| false);
                }
                assert_eq!(hook.process_key(WM_SYSKEYDOWN, &letter, alt), kept);
                assert_eq!(std::mem::take(&mut hook.mask_alt), kept, "{trigger:?}");
                assert_eq!(hook.process_key(WM_SYSKEYDOWN, &letter, alt), kept);
                assert!(!hook.mask_alt, "once, not on every repeat");
                if trigger == Trigger::Hold {
                    thread::sleep(std::time::Duration::from_millis(450));
                }
                assert_eq!(hook.process_key(WM_SYSKEYUP, &letter, alt), kept);
                assert!(!hook.mask_alt);
            }
            assert_eq!(admission.state(), "transcribing");
        }
    }

    #[test]
    fn a_draft_with_left_alt_is_masked_and_other_presses_are_not() {
        for (held, masked) in [
            (vec![VK_LMENU.0], true),
            (vec![VK_RSHIFT.0], false),
            (vec![], false),
        ] {
            let (mut hook, admission) = wired(HotKey::Fn, Trigger::Hold);
            assert!(press(&mut hook, WM_KEYDOWN, &held));
            assert_eq!(std::mem::take(&mut hook.mask_alt), masked, "{held:x?}");
            assert!(press(&mut hook, WM_KEYDOWN, &held));
            assert!(press(&mut hook, WM_KEYUP, &held));
            assert!(!hook.mask_alt);
            assert_eq!(admission.state(), "recording");
        }
        // Left Alt as the dictation key is swallowed whole.
        let (mut hook, _) = wired(HotKey::LeftOption, Trigger::Hold);
        assert!(press(&mut hook, WM_SYSKEYDOWN, &[VK_LMENU.0]));
        assert!(!hook.mask_alt);
    }

    #[test]
    fn private_thread_timer_wakes_for_a_missing_release_and_retires_at_the_cap() {
        use std::time::Duration;
        use windows::Win32::UI::WindowsAndMessaging::{PeekMessageW, PM_REMOVE, WM_TIMER};
        // The worker has no hook or windows. Only dispatch our own timer.
        thread::spawn(|| {
            let (mut hook, rx) = harness(HotKey::Fn);
            assert_eq!(hook.timer.id, 0);
            assert!(press(&mut hook, WM_KEYDOWN, &[]));
            let id = hook.timer.id;
            assert_ne!(id, 0);
            HOOK_STATE.with(|cell| *cell.borrow_mut() = Some(hook));
            let started = Instant::now();
            loop {
                let mut msg = MSG::default();
                // SAFETY: this test owns the thread queue and the timer.
                if unsafe { PeekMessageW(&mut msg, None, WM_TIMER, WM_TIMER, PM_REMOVE) }.as_bool()
                {
                    assert_eq!(msg.wParam.0, id);
                    unsafe { DispatchMessageW(&msg) };
                    break;
                }
                assert!(
                    started.elapsed() < Duration::from_secs(3),
                    "timer never fired"
                );
                thread::sleep(Duration::from_millis(5));
            }
            let mut hook = HOOK_STATE.with(|cell| cell.borrow_mut().take().unwrap());
            assert_eq!(hook.timer.id, id);
            // Advance the gesture clock instead of requiring five minutes of OS uptime.
            hook.tick(id, hook.machine.cap_deadline_ms().unwrap());
            assert_eq!(hook.timer.id, 0);
            assert!(
                unsafe { KillTimer(None, id) }.is_err(),
                "timer is still active"
            );
            assert!(press(&mut hook, WM_KEYUP, &[]));
            assert_eq!(rx.try_recv().unwrap().0, Cmd::StartRecording);
            assert_eq!(rx.try_recv().unwrap().0, Cmd::StopAndInsert);
            assert!(rx.try_recv().is_err());
        })
        .join()
        .unwrap();
    }

    #[test]
    fn right_shift_then_right_ctrl_picks_the_assistant_once_even_on_repeat() {
        let (mut hook, rx) = harness(HotKey::Fn);
        assert_eq!(hook.target_vk, u32::from(VK_RCONTROL.0));
        assert!(press(&mut hook, WM_KEYDOWN, &[VK_RSHIFT.0]));
        assert!(press(&mut hook, WM_KEYDOWN, &[VK_RSHIFT.0]));
        let (cmd, modifiers) = rx.try_recv().unwrap();
        assert_eq!(cmd, Cmd::StartRecording);
        assert_eq!(
            select(modifiers, Some(Modifier::RightShift)),
            Gesture::SendToFactory
        );
        assert!(press(&mut hook, WM_KEYUP, &[]));
        assert!(press(&mut hook, WM_KEYDOWN, &[]));
        assert!(press(&mut hook, WM_KEYUP, &[]));
        assert_eq!(rx.try_recv().unwrap().0, Cmd::StopAndInsert);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn modified_shortcut_passes_the_letter_through_and_cancels() {
        let (mut hook, rx) = harness(HotKey::Fn);
        hook.trigger = Box::new(|| Trigger::Hold);
        assert!(press(&mut hook, WM_KEYDOWN, &[VK_RSHIFT.0]));
        let letter = KBDLLHOOKSTRUCT {
            vkCode: u32::from(b'K'),
            ..Default::default()
        };
        assert!(!hook.process_key(WM_KEYDOWN, &letter, |_| false));
        assert_eq!(rx.try_recv().unwrap().0, Cmd::StartRecording);
        assert_eq!(rx.try_recv().unwrap().0, Cmd::Cancel);
        assert_eq!(hook.timer.id, 0);
        assert!(press(&mut hook, WM_KEYUP, &[]));
        assert!(rx.try_recv().is_err());
    }

    /// The hook on a real admission slot, idle and wired as in `app_state`.
    fn wired(key: HotKey, trigger: Trigger) -> (HookState, Arc<Admission>) {
        let (mut hook, _) = harness(key);
        let admission = Arc::new(Admission::default());
        admission.release();
        let (armed, admit) = (admission.clone(), admission.clone());
        hook.armed = Box::new(move |active| armed.gesture_claimed(active));
        hook.on_cmd = Box::new(move |cmd, _| admit.admit(cmd));
        hook.trigger = Box::new(move || trigger);
        (hook, admission)
    }

    #[test]
    fn a_press_while_busy_is_swallowed_whole_and_never_starts_later() {
        for key in [HotKey::RightCmd, HotKey::Fn, HotKey::LeftOption] {
            for trigger in [Trigger::Hold, Trigger::Tap] {
                let (mut hook, admission) = wired(key, trigger);
                assert!(admission.admit(Cmd::StartRecording));
                assert!(admission.admit(Cmd::StopAndInsert));
                assert_eq!(admission.state(), "transcribing");
                assert!(press(&mut hook, WM_KEYDOWN, &[]), "{key:?} {trigger:?}");
                assert!(press(&mut hook, WM_KEYDOWN, &[]), "repeat while busy");
                // The first text is in, and the key has not been let go yet.
                admission.release();
                assert!(press(&mut hook, WM_KEYDOWN, &[]), "repeat once idle");
                assert_eq!(admission.state(), "idle");
                assert!(press(&mut hook, WM_KEYUP, &[]));
                assert_eq!((admission.state(), hook.timer.id), ("idle", 0));
                assert!(press(&mut hook, WM_KEYDOWN, &[]));
                assert_eq!(admission.state(), "recording");
            }
        }
    }

    #[test]
    fn a_press_while_switched_off_belongs_to_windows_whole() {
        for trigger in [Trigger::Hold, Trigger::Tap] {
            let (mut hook, rx) = harness(HotKey::RightCmd);
            hook.trigger = Box::new(move || trigger);
            hook.armed = Box::new(|_| false);
            assert!(!press(&mut hook, WM_KEYDOWN, &[]));
            // Switched on, or signed in, with the key still down.
            hook.armed = Box::new(|_| true);
            assert!(!press(&mut hook, WM_KEYDOWN, &[]), "repeat");
            assert!(!press(&mut hook, WM_KEYUP, &[]));
            assert!(rx.try_recv().is_err());
            assert!(press(&mut hook, WM_KEYDOWN, &[]));
            assert_eq!(rx.try_recv().unwrap().0, Cmd::StartRecording);
        }
    }

    #[test]
    fn a_recording_that_ends_under_the_held_key_keeps_the_rest_of_the_press() {
        for cause in [
            "no microphone",
            "no microphone, seen by a repeat",
            "cap",
            "escape",
        ] {
            let (mut hook, admission) = wired(HotKey::RightCmd, Trigger::Hold);
            assert!(press(&mut hook, WM_KEYDOWN, &[]));
            assert_eq!(admission.state(), "recording");
            let id = hook.timer.id;
            match cause {
                "cap" => hook.tick(id, hook.machine.cap_deadline_ms().unwrap()),
                "escape" => {
                    let escape = KBDLLHOOKSTRUCT {
                        vkCode: u32::from(VK_ESCAPE.0),
                        ..Default::default()
                    };
                    assert!(hook.process_key(WM_KEYDOWN, &escape, |_| false));
                }
                _ => {
                    assert!(admission.finished(Cmd::StartRecording, true));
                    if cause == "no microphone" {
                        hook.tick(id, 100);
                    }
                }
            }
            admission.release();
            assert!(press(&mut hook, WM_KEYDOWN, &[]), "{cause}: repeat");
            assert_eq!(admission.state(), "idle", "{cause}: started again");
            assert!(press(&mut hook, WM_KEYUP, &[]), "{cause}: release");
            assert_eq!((admission.state(), hook.timer.id), ("idle", 0));
        }
    }

    #[test]
    fn a_refused_start_is_swallowed_with_its_release() {
        let (mut hook, _) = harness(HotKey::RightCmd);
        hook.on_cmd = Box::new(|_, _| false);
        assert!(press(&mut hook, WM_KEYDOWN, &[]));
        assert!(press(&mut hook, WM_KEYDOWN, &[]), "repeat");
        assert!(press(&mut hook, WM_KEYUP, &[]));
        assert!(!hook.machine.is_active());
        assert_eq!(hook.timer.id, 0);
    }

    #[test]
    fn a_press_that_cannot_start_is_told_unless_another_key_joined_it() {
        let letter = KBDLLHOOKSTRUCT {
            vkCode: 0x43,
            ..Default::default()
        };
        for switched_off in [true, false] {
            for joined in [true, false] {
                let (mut hook, _) = harness(HotKey::Fn);
                let (tx, notes) = mpsc::channel();
                hook.on_note = Box::new(move |note| tx.send(note).unwrap());
                hook.armed = Box::new(move |_| !switched_off);
                hook.on_cmd = Box::new(|_, _| false);
                press(&mut hook, WM_KEYDOWN, &[]);
                if joined {
                    assert!(!hook.process_key(WM_KEYDOWN, &letter, |_| false));
                }
                press(&mut hook, WM_KEYUP, &[]);
                let told = notes.try_iter().collect::<Vec<_>>();
                assert_eq!(told, [Note::Refused][usize::from(joined)..]);
            }
        }
    }

    #[test]
    fn extra_keys_and_left_shift_do_not_match_the_right_shift_preset() {
        let trigger = key_to_vk(HotKey::Fn);
        for held in [
            vec![VK_LSHIFT.0],
            vec![VK_RSHIFT.0, VK_LSHIFT.0],
            vec![VK_RSHIFT.0, VK_RWIN.0],
            vec![VK_RSHIFT.0, VK_LCONTROL.0],
        ] {
            let modifiers = held_modifiers(trigger, |vk| held.contains(&(vk as u16))).unwrap();
            assert!(!modifiers.holds(Modifier::RightShift));
        }
        let held = held_modifiers(trigger, |vk| vk == u32::from(VK_LMENU.0)).unwrap();
        assert!(held.holds(Modifier::Option));
        assert!(!held.holds(Modifier::RightOption));
    }

    #[test]
    fn altgr_input_cannot_start_or_stop_a_recording() {
        let (mut alt, rx) = harness(HotKey::RightOption);
        assert!(!press(&mut alt, WM_SYSKEYDOWN, &[VK_LCONTROL.0]));
        assert!(!press(&mut alt, WM_SYSKEYUP, &[]));
        assert!(rx.try_recv().is_err());

        let (mut hook, rx) = harness(HotKey::RightCmd);
        assert!(press(&mut hook, WM_KEYDOWN, &[]));
        assert!(press(&mut hook, WM_KEYUP, &[]));
        assert_eq!(rx.try_recv().unwrap().0, Cmd::StartRecording);
        assert!(!press(
            &mut hook,
            WM_SYSKEYDOWN,
            &[VK_RMENU.0, VK_LCONTROL.0]
        ));
        // AltGr goes up first. Windows saw this key go down, so it keeps it.
        assert!(!press(&mut hook, WM_KEYDOWN, &[]), "repeat");
        assert!(!press(&mut hook, WM_SYSKEYUP, &[]));
        assert!(hook.machine.is_active());
        assert!(rx.try_recv().is_err());
    }

    fn sent(vk: u32, scan: u16, by: usize) -> KBDLLHOOKSTRUCT {
        KBDLLHOOKSTRUCT {
            vkCode: vk,
            scanCode: scan.into(),
            flags: LLKHF_INJECTED,
            dwExtraInfo: by,
            ..Default::default()
        }
    }

    #[test]
    fn a_remapped_key_works_like_a_real_one_and_keebyes_own_keys_do_nothing() {
        for (key, scan) in [(HotKey::Fn, 0x1D), (HotKey::RightCmd, 0x5C)] {
            let (mut hook, admission) = wired(key, Trigger::Hold);
            let (own, remapped) = (
                sent(hook.target_vk, scan, OWN_KEYS),
                sent(hook.target_vk, scan, 7),
            );
            assert!(!hook.process_key(WM_KEYDOWN, &own, |_| false));
            assert!(!hook.process_key(WM_KEYUP, &own, |_| false));
            assert_eq!(admission.state(), "idle");
            // PowerToys or AutoHotkey makes the key out of another one.
            assert!(hook.process_key(WM_KEYDOWN, &remapped, |_| false));
            assert!(hook.process_key(WM_KEYDOWN, &remapped, |_| false), "repeat");
            assert_eq!(admission.state(), "recording");
            for vk in [hook.target_vk, u32::from(VK_ESCAPE.0), u32::from(b'V')] {
                let own = sent(vk, scan, OWN_KEYS);
                assert!(!hook.process_key(WM_KEYDOWN, &own, |_| false));
                assert!(!hook.process_key(WM_KEYUP, &own, |_| false));
            }
            assert!(hook.machine.is_active());
            let escape = sent(VK_ESCAPE.0.into(), 0, 7);
            assert!(hook.process_key(WM_KEYDOWN, &escape, |_| false));
            assert!(!hook.machine.is_active());
            assert!(hook.process_key(WM_KEYUP, &remapped, |_| false));
        }
    }

    #[test]
    fn keys_that_programs_send_for_themselves_are_not_key_presses() {
        use keebye_core::custom_hotkey::{Chord, KeyCode};
        // Alt before a window comes to the front, Windows+D from a mouse, or
        // the Ctrl of a Ctrl+C that Windows takes for the right one.
        for key in [
            HotKey::LeftOption,
            HotKey::RightOption,
            HotKey::LeftCmd,
            HotKey::Fn,
        ] {
            let (mut hook, admission) = wired(key, Trigger::Tap);
            let tap = sent(hook.target_vk, 0, 0);
            assert!(!hook.process_key(WM_SYSKEYDOWN, &tap, |_| false));
            assert!(!hook.process_key(WM_KEYUP, &tap, |_| false));
            assert_eq!(admission.state(), "idle");
        }
        // A typed character comes with its own code where a key has its place
        // on the keyboard. For the percent sign that is the place of K.
        let chord = Chord {
            code: KeyCode::parse("KeyK").unwrap(),
            modifiers: Modifiers {
                ctrl: true,
                ..Default::default()
            },
        };
        let (mut hook, admission) = wired(HotKey::Custom(chord), Trigger::Tap);
        hook.custom = Some(ChordMachine::new(chord, false));
        hook.target_scan = chord.code.windows_scan_code().into();
        assert_eq!(hook.target_scan, u32::from('%'));
        let ctrl = |vk| vk == u32::from(VK_LCONTROL.0);
        let percent = sent(VK_PACKET.0.into(), '%' as u16, 0);
        assert!(!hook.process_key(WM_KEYDOWN, &percent, ctrl));
        assert_eq!(admission.state(), "idle");
        let remapped = sent(u32::from(b'K'), chord.code.windows_scan_code(), 0);
        assert!(hook.process_key(WM_KEYDOWN, &remapped, ctrl));
        assert_eq!(admission.state(), "recording");
    }

    #[test]
    fn a_remapped_caps_lock_does_not_cancel_the_recording_it_started() {
        // This hook can see the real key before the tool that remaps it does.
        let (mut hook, admission) = wired(HotKey::Fn, Trigger::Tap);
        let caps_lock = KBDLLHOOKSTRUCT {
            vkCode: VK_CAPITAL.0.into(),
            ..Default::default()
        };
        let right_ctrl = sent(hook.target_vk, 0x1D, 7);
        for _ in 0..2 {
            assert!(!hook.process_key(WM_KEYDOWN, &caps_lock, |_| false));
            assert!(hook.process_key(WM_KEYDOWN, &right_ctrl, |_| false));
        }
        assert!(hook.process_key(WM_KEYUP, &right_ctrl, |_| false));
        assert_eq!(admission.state(), "recording");
    }

    #[test]
    fn a_key_that_powertoys_makes_from_caps_lock_is_held_as_long_as_caps_lock() {
        let (mut hook, admission) = wired(HotKey::Fn, Trigger::Hold);
        let right_ctrl = sent(hook.target_vk, 0x1D, 0x11);
        let hidden = sent(hook.target_vk, 0x1D, POWERTOYS_HIDDEN);
        for _ in 0..3 {
            assert!(hook.process_key(WM_KEYDOWN, &right_ctrl, |_| false));
            assert!(!hook.process_key(WM_KEYUP, &hidden, |_| false));
            assert_eq!((admission.state(), hook.held), ("recording", Held::Owned));
        }
        assert!(hook.process_key(WM_KEYUP, &right_ctrl, |_| false));
        assert_eq!(hook.held, Held::Up);
    }

    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Answer {
        InTime,
        /// Windows had stopped waiting when the hook looked at the key.
        Late,
        /// Windows stopped waiting right after that.
        JustLate,
        /// An elevated window is in front, so Windows does not call the hook.
        NotCalled,
    }

    /// The hotkey as Windows sees it. Windows takes an event that the hook lets
    /// through and one that it stopped waiting for.
    #[derive(Default)]
    struct Key {
        event: KBDLLHOOKSTRUCT,
        modifiers: Vec<u32>,
        down: bool,
        /// What Windows took, `true` for a key-down.
        taken: Vec<bool>,
    }

    impl Key {
        fn take(&mut self, down: bool) {
            self.down = down;
            self.taken.push(down);
        }

        /// A press, one repeat of it and the release.
        fn press(&mut self, hook: &mut HookState, answers: [Answer; 3]) {
            for (down, answer) in [true, true, false].into_iter().zip(answers) {
                if matches!(answer, Answer::Late | Answer::NotCalled) {
                    self.take(down);
                }
                if answer == Answer::NotCalled {
                    continue;
                }
                let msg = if down { WM_KEYDOWN } else { WM_KEYUP };
                let swallowed = hook.process_key(msg, &self.event, |vk| {
                    (vk == self.event.vkCode && self.down) || self.modifiers.contains(&vk)
                });
                if answer == Answer::JustLate || (answer == Answer::InTime && !swallowed) {
                    self.take(down);
                }
            }
        }
    }

    fn ctrl_shift_k() -> HotKey {
        use keebye_core::custom_hotkey::{Chord, KeyCode};
        HotKey::Custom(Chord {
            code: KeyCode::parse("KeyK").unwrap(),
            modifiers: Modifiers {
                ctrl: true,
                shift: true,
                ..Default::default()
            },
        })
    }

    /// The hook as in `wired`, and its hotkey.
    fn wired_key(hotkey: HotKey, trigger: Trigger) -> (HookState, Arc<Admission>, Key) {
        let (mut hook, admission) = wired(hotkey, trigger);
        let mut key = Key::default();
        key.event.vkCode = hook.target_vk;
        if let HotKey::Custom(chord) = hotkey {
            hook.custom = Some(ChordMachine::new(chord, false));
            hook.target_scan = chord.code.windows_scan_code().into();
            key.event.vkCode = b'K'.into();
            key.event.scanCode = hook.target_scan;
            key.modifiers = vec![0xA2, 0xA0];
        }
        (hook, admission, key)
    }

    #[test]
    fn a_hotkey_that_windows_saw_go_down_comes_up_for_it_too() {
        use Answer::*;
        for hotkey in [
            HotKey::RightCmd,
            HotKey::LeftCmd,
            HotKey::Fn,
            HotKey::RightOption,
            HotKey::LeftOption,
            ctrl_shift_k(),
        ] {
            for (trigger, busy) in [
                (Trigger::Hold, false),
                (Trigger::Tap, false),
                (Trigger::Hold, true),
            ] {
                for answers in [
                    [Late, InTime, InTime],
                    [JustLate, InTime, InTime],
                    [InTime, Late, InTime],
                    [InTime, JustLate, InTime],
                    [NotCalled, InTime, InTime],
                ] {
                    let case = format!("{hotkey:?} {trigger:?}, busy: {busy}, {answers:?}");
                    let (mut hook, admission, mut key) = wired_key(hotkey, trigger);
                    if busy {
                        assert!(admission.admit(Cmd::StartRecording));
                        assert!(admission.admit(Cmd::StopAndInsert));
                    }
                    key.press(&mut hook, answers);
                    // No repeat got through. In some editors every Ctrl+Shift+K
                    // deletes a line.
                    assert_eq!(key.taken, [true, false], "{case}");
                    let masked = std::mem::take(&mut hook.mask_alt);
                    assert_eq!(masked, hook.custom.is_none(), "lone tap: {case}");
                    let state = if busy { "transcribing" } else { "recording" };
                    assert_eq!(admission.state(), state, "{case}");
                    // Windows sees nothing of an ordinary press.
                    key.taken.clear();
                    key.press(&mut hook, [InTime; 3]);
                    assert_eq!((key.taken, hook.mask_alt), (vec![], false), "{case}");
                }
            }
        }
    }

    #[test]
    fn a_fresh_hook_does_not_take_the_next_press_for_a_repeat() {
        for hotkey in [HotKey::RightCmd, ctrl_shift_k()] {
            let (mut hook, admission, mut key) = wired_key(hotkey, Trigger::Hold);
            let held = |vk| key.modifiers.contains(&vk);
            assert!(hook.process_key(WM_KEYDOWN, &key.event, held));
            // There was no microphone. Then Windows removed the hook, so
            // nobody saw the key come up.
            assert!(admission.finished(Cmd::StartRecording, true));
            hook.tick(hook.timer.id, 100);
            admission.release();
            assert_eq!((admission.state(), hook.held), ("idle", Held::Owned));
            hook.renew(HHOOK::default());
            key.press(&mut hook, [Answer::InTime; 3]);
            assert_eq!(admission.state(), "recording", "{hotkey:?}");
            assert!(key.taken.is_empty(), "{hotkey:?}");
        }
    }

    #[test]
    fn a_recording_with_the_key_up_goes_on_until_the_next_press_on_a_fresh_hook() {
        for hotkey in [HotKey::RightCmd, ctrl_shift_k()] {
            for trigger in [Trigger::Hold, Trigger::Tap] {
                let case = format!("{hotkey:?} {trigger:?}");
                let (mut hook, admission, mut key) = wired_key(hotkey, trigger);
                key.press(&mut hook, [Answer::InTime; 3]);
                assert_eq!(hook.held, Held::Up, "{case}");
                hook.renew(HHOOK::default());
                assert_eq!(admission.state(), "recording", "{case}");
                key.press(&mut hook, [Answer::InTime; 3]);
                assert_eq!(admission.state(), "transcribing", "{case}");
                assert!(key.taken.is_empty(), "{case}");
            }
        }
    }
}
