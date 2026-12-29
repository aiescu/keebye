//! macOS global hotkey listener built on a CGEventTap.
//!
//! Carbon hotkey APIs cannot observe Fn or distinguish right-side modifiers;
//! only a `CGEventTap` watching `flagsChanged` can. This module spawns a
//! dedicated thread running its own `CFRunLoop` with an *active* session-level
//! tap (rides Accessibility permission, can swallow events). Key events are
//! fed into `keebye_core::hotkey::HotkeyMachine`, and resulting commands are
//! forwarded to the caller via `on_cmd` (invoked on the tap thread).
//!
//! Machine state lives entirely inside the tap thread (`Rc<RefCell<..>>`, no
//! cross-thread mutability). The run loop's existing shutdown checks also
//! enforce the maximum recording length without a separate timer.
//!
//! The machine is told before every hotkey event whether the key is worked
//! by holding or by tapping (`trigger`, read live from settings). It also
//! hears about every *other* physical key going down, which is how it tells
//! a tap from a shortcut that merely uses the hotkey as a modifier. Those
//! keys are never swallowed.
//!
//! A modifier is held for the mouse as often as for a key: Command-click,
//! Option-drag, Command-scroll. The key tap's mask has no mouse events, and
//! must not get any: it is an *active* tap, so every event in its mask waits
//! for this callback before it is delivered. A second tap is therefore
//! installed on the same run loop, **listen-only**, for mouse buttons going
//! down and the wheel turning. A listen-only tap is handed a copy after the
//! event has gone on its way; it can neither swallow nor delay it. Its
//! callback does one thing, report "another key" to the machine. Synthetic
//! events and the coasting of a scroll that ended before the hotkey went
//! down do not count. If the system refuses the second tap the first still
//! works, and the machine's own limit on how long a tap may be held
//! (`hotkey::TAP_MAX_HOLD`) is what keeps a Command-click from leaving a
//! recording running.
//!
//! What the machine notices besides commands (`hotkey::Note`: the hotkey
//! was used as a modifier; the press that may end a tap recording went
//! down) is passed to the caller through `on_note`, on the tap thread.
//!
//! The public [`HotKey`] and [`TapError`] types live in the parent module
//! ([`super`]); this file is the macOS arm behind `#[cfg(target_os = "macos")]`.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use core_foundation::runloop::{
    kCFRunLoopCommonModes, kCFRunLoopDefaultMode, CFRunLoop, CFRunLoopRunResult,
};
use core_graphics::event::{
    CGEventFlags, CGEventTap, CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement,
    CGEventType, CallbackResult, EventField,
};
use keebye_core::custom_hotkey::{ChordMachine, KeyEvent, Modifiers};
use keebye_core::gesture::Modifiers as HeldModifiers;
use keebye_core::hotkey::{Cmd, HotkeyMachine, Note, Trigger};

use super::{HotKey, TapError};

/// `kCGEventSourceStateHIDSystemState`: the keyboards themselves, without
/// what programs post.
const HARDWARE: i32 = 1;

/// Query hardware state when arming, so a held key cannot start via repeats,
/// and after the tap was off, when a release can have been missed.
fn physical_key_down(keycode: u16) -> bool {
    extern "C" {
        fn CGEventSourceKeyState(state_id: i32, key: u16) -> bool;
    }
    unsafe { CGEventSourceKeyState(HARDWARE, keycode) }
}

/// Whether the hotkey is held now. For Fn, Command and Option their flag counts
/// as well: a recording that runs on is better than one that ends in the middle
/// of a sentence because macOS does not list them among the keys.
fn held_now(key: HotKey) -> bool {
    extern "C" {
        fn CGEventSourceFlagsState(state_id: i32) -> u64;
    }
    let flags = unsafe { CGEventSourceFlagsState(HARDWARE) };
    physical_key_down(key.keycode() as u16) || preset_pressed(key, flags)
}

/// How long ago the keyboard last sent an event of this type.
fn since_last(etype: CGEventType) -> Duration {
    extern "C" {
        fn CGEventSourceSecondsSinceLastEventType(state_id: i32, etype: u32) -> f64;
    }
    let seconds = unsafe { CGEventSourceSecondsSinceLastEventType(HARDWARE, etype as u32) };
    Duration::try_from_secs_f64(seconds).unwrap_or_default()
}

/// Virtual keycode for the Escape key (kVK_Escape).
const ESCAPE_KEYCODE: i64 = 53;
/// The key press of its own that macOS adds when Fn is tapped, for Globe.
const GLOBE_KEYCODE: i64 = 179;
/// `kCGScrollWheelEventMomentumPhase`: non-zero while a scroll coasts on
/// after the fingers have left the trackpad.
const SCROLL_MOMENTUM_PHASE: u32 = 123;
/// How long each `CFRunLoopRunInMode` slice runs before the tap thread
/// re-checks its stop flag.
const RUNLOOP_SLICE: Duration = Duration::from_millis(250);

/// Device-specific modifier bits carried in the raw `CGEventFlags` value.
/// Values are NX_DEVICE*KEYMASK from IOKit's IOLLEvent.h; they distinguish
/// left/right siblings that share one generic CG flag.
const NX_DEVICELSHIFTKEYMASK: u64 = 0x0000_0002;
const NX_DEVICERSHIFTKEYMASK: u64 = 0x0000_0004;
const NX_DEVICELCMDKEYMASK: u64 = 0x0000_0008;
const NX_DEVICERCMDKEYMASK: u64 = 0x0000_0010;
const NX_DEVICELALTKEYMASK: u64 = 0x0000_0020;
const NX_DEVICERALTKEYMASK: u64 = 0x0000_0040;

impl HotKey {
    /// macOS virtual keycode (`<HIToolbox/Events.h>`), as reported in the
    /// `flagsChanged` event's `KEYBOARD_EVENT_KEYCODE` field. Left and right
    /// siblings have distinct keycodes even though they share a CG flag.
    fn keycode(self) -> i64 {
        match self {
            HotKey::Custom(chord) => i64::from(chord.code.mac_keycode()),
            HotKey::Fn => 63,          // kVK_Function
            HotKey::LeftCmd => 55,     // kVK_Command
            HotKey::RightCmd => 54,    // kVK_RightCommand
            HotKey::LeftOption => 58,  // kVK_Option
            HotKey::RightOption => 61, // kVK_RightOption
        }
    }
}

/// Inspect the flags alone. Only explicit side bits may select a Factory
/// modifier. An ambiguous Option must never count as Right Option.
///
/// The generic CG flags (`CGEventFlagCommand`, `CGEventFlagAlternate`) stay
/// set while *either* sibling is held, so releasing one side under a held
/// other side would read as another key-down and recording would stick. The
/// raw flags also carry NX device bits that name the exact side; use those.
/// Fn has no sibling, so `CGEventFlagSecondaryFn` presence suffices.
fn is_key_down(key: HotKey, flags_raw: u64) -> bool {
    match key {
        HotKey::Custom(_) => false,
        HotKey::Fn => flags_raw & CGEventFlags::CGEventFlagSecondaryFn.bits() != 0,
        HotKey::LeftCmd => flags_raw & NX_DEVICELCMDKEYMASK != 0,
        HotKey::RightCmd => flags_raw & NX_DEVICERCMDKEYMASK != 0,
        HotKey::LeftOption => flags_raw & NX_DEVICELALTKEYMASK != 0,
        HotKey::RightOption => flags_raw & NX_DEVICERALTKEYMASK != 0,
    }
}

/// For a flagsChanged event whose *keycode* matched the preset, and in doubt
/// for `held_now`.
/// Some keyboards send the family flag without either device-specific bit.
/// The changed key's virtual keycode still identifies the actual side. When
/// a sibling bit is present, trust the device bits even on a release.
fn preset_pressed(key: HotKey, flags: u64) -> bool {
    let (sides, family) = match key {
        HotKey::LeftCmd | HotKey::RightCmd => (
            NX_DEVICELCMDKEYMASK | NX_DEVICERCMDKEYMASK,
            CGEventFlags::CGEventFlagCommand,
        ),
        HotKey::LeftOption | HotKey::RightOption => (
            NX_DEVICELALTKEYMASK | NX_DEVICERALTKEYMASK,
            CGEventFlags::CGEventFlagAlternate,
        ),
        _ => return is_key_down(key, flags),
    };
    is_key_down(key, flags) || (flags & sides == 0 && flags & family.bits() != 0)
}

/// Modifiers held alongside the hotkey, read from the same event's raw flags
/// (so they are exactly what was down at key-down, with no second query).
///
/// The hotkey's own key never counts: with Left ⌥ as the hotkey, "Option held"
/// means the *right* Option device bit, and vice versa. Any other hotkey uses
/// the generic Option flag.
fn held_modifiers(key: HotKey, flags_raw: u64) -> HeldModifiers {
    let option = match key {
        HotKey::LeftOption => flags_raw & NX_DEVICERALTKEYMASK != 0,
        HotKey::RightOption => flags_raw & NX_DEVICELALTKEYMASK != 0,
        _ => flags_raw & CGEventFlags::CGEventFlagAlternate.bits() != 0,
    };
    // Generic choices keep their old meaning. Side-specific choices also
    // exclude another Command or Fn key, such as a system shortcut.
    let other_command = match key {
        HotKey::LeftCmd => is_key_down(HotKey::RightCmd, flags_raw),
        HotKey::RightCmd => is_key_down(HotKey::LeftCmd, flags_raw),
        _ => flags_raw & CGEventFlags::CGEventFlagCommand.bits() != 0,
    };
    let exact = !other_command && (key == HotKey::Fn || !is_key_down(HotKey::Fn, flags_raw));
    HeldModifiers {
        option,
        control: flags_raw & CGEventFlags::CGEventFlagControl.bits() != 0,
        shift: flags_raw & CGEventFlags::CGEventFlagShift.bits() != 0,
        right_option: exact
            && key != HotKey::RightOption
            && is_key_down(HotKey::RightOption, flags_raw)
            && (key == HotKey::LeftOption || !is_key_down(HotKey::LeftOption, flags_raw)),
        right_shift: exact
            && flags_raw & (NX_DEVICELSHIFTKEYMASK | NX_DEVICERSHIFTKEYMASK)
                == NX_DEVICERSHIFTKEYMASK,
    }
}

/// Should a `flagsChanged` for our hotkey be handed to the focused app
/// untouched, without the machine ever seeing it?
///
/// Yes exactly when the hotkey is inert *and* no gesture is under way. The
/// inert case keeps a disabled / signed-out / unentitled Keebye from sitting on
/// the user's key — the swallow decision happens before the caller's `on_cmd`
/// gate, so nothing downstream can undo it. The in-flight case is the reason
/// this is not a plain `!armed`: a gate that flips mid-hold must not strand the
/// machine with a key it will never see released.
fn should_pass_through(gesture_active: bool, armed: bool) -> bool {
    !gesture_active && !armed
}

/// State owned by the tap thread. Never crosses a thread boundary.
struct Shared {
    machine: RefCell<HotkeyMachine>,
    custom: Option<RefCell<ChordMachine>>,
    armed: Box<dyn Fn(bool) -> bool>,
    on_cmd: Box<dyn Fn(Cmd, HeldModifiers) -> bool>,
    /// Told what the machine noticed besides commands.
    on_note: Box<dyn Fn(Note)>,
    /// Hold or tap, asked before each hotkey event.
    trigger: Box<dyn Fn() -> Trigger>,
    anchor: Instant,
}

impl Shared {
    fn now_ms(&self) -> u64 {
        self.anchor.elapsed().as_millis() as u64
    }

    /// The recording limit exceeds one shutdown slice, so a new press
    /// cannot expire within the current slice. Shorten only the last one.
    fn next_slice(&self, now: u64) -> Duration {
        let deadline = match &self.custom {
            Some(custom) => custom.borrow().cap_deadline_ms(),
            None => self.machine.borrow().cap_deadline_ms(),
        };
        let Some(deadline) = deadline else {
            return RUNLOOP_SLICE;
        };
        if deadline > now {
            return RUNLOOP_SLICE.min(Duration::from_millis(deadline - now));
        }
        if let Some(custom) = &self.custom {
            custom
                .borrow_mut()
                .tick(now, |cmd| (self.on_cmd)(cmd, HeldModifiers::default()));
        } else {
            let cmd = self.machine.borrow_mut().tick(now);
            self.emit(cmd, HeldModifiers::default());
        }
        RUNLOOP_SLICE
    }

    /// Feed one hotkey down/up to the machine; `held` are the other modifiers
    /// down with it (see [`held_modifiers`]). Returns whether to swallow it.
    fn gesture(&self, down: bool, now: u64, held: HeldModifiers) -> bool {
        let (was_active, cmd, note) = {
            let mut machine = self.machine.borrow_mut();
            if machine.is_active() && !(self.armed)(true) {
                machine.escape();
            }
            let was_active = machine.is_active();
            machine.set_trigger((self.trigger)());
            let cmd = if should_pass_through(was_active, (self.armed)(false)) {
                if down {
                    machine.pass(now, held != HeldModifiers::default());
                } else {
                    machine.passed_up(now);
                }
                Cmd::None
            } else if down {
                machine.preset_down(now, held != HeldModifiers::default())
            } else {
                machine.key_up(now)
            };
            (was_active, cmd, machine.take_note())
        };
        // The note first: a stopping press has to be known before the stop
        // it leads to.
        if let Some(note) = note {
            (self.on_note)(note);
        }
        self.emit(cmd, held);
        was_active || self.machine.borrow().is_active()
    }

    /// A key other than the hotkey and Escape went down, or a mouse button,
    /// or the wheel turned (see [`HotkeyMachine::other_key`]).
    fn other_key(&self) {
        let (cmd, note) = {
            let mut machine = self.machine.borrow_mut();
            (machine.other_key(), machine.take_note())
        };
        if let Some(note) = note {
            (self.on_note)(note);
        }
        self.emit(cmd, HeldModifiers::default());
    }

    /// The tap was off for a while. With the key still down, or up all along,
    /// a recording goes on. A key that came up unseen, about `ago`, ends its
    /// press now, or the recording would run on to its limit. What was said
    /// until then is kept.
    fn catch_up(&self, down: bool, ago: Duration) {
        if down {
            return;
        }
        let now = self.now_ms();
        let at = now.saturating_sub(ago.as_millis() as u64);
        if let Some(custom) = &self.custom {
            custom
                .borrow_mut()
                .missed_up(at, now, |cmd| (self.on_cmd)(cmd, HeldModifiers::default()));
        } else {
            let cmd = self.machine.borrow_mut().missed_up(at, now);
            self.emit(cmd, HeldModifiers::default());
        }
    }

    fn emit(&self, cmd: Cmd, held: HeldModifiers) {
        if cmd == Cmd::None {
            return;
        }
        if !(self.on_cmd)(cmd, held) && cmd == Cmd::StartRecording {
            self.machine.borrow_mut().refuse();
        }
    }

    fn cancel(&self) -> bool {
        if let Some(custom) = &self.custom {
            return custom
                .borrow_mut()
                .cancel(|cmd| (self.on_cmd)(cmd, HeldModifiers::default()));
        }
        let cmd = self.machine.borrow_mut().escape();
        self.emit(cmd, HeldModifiers::default());
        cmd == Cmd::Cancel
    }
}

/// Handle to the running tap. Dropping it (or calling [`TapHandle::stop`])
/// stops the tap thread's run loop and joins the thread.
pub struct TapHandle {
    runloop: CFRunLoop,
    stop: Arc<AtomicBool>,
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
        // `CFRunLoopStop` on a loop that is not (yet) running is a no-op, so
        // it alone could miss the window between the thread sending its run
        // loop back and actually entering it, hanging the join below. The
        // flag is checked between run slices and guarantees termination;
        // `stop()` just wakes the loop up early.
        self.stop.store(true, Ordering::Release);
        self.runloop.stop();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Spawn the CGEventTap listener thread for `key`.
///
/// `armed` is polled on the tap thread at the start of each gesture; while it
/// returns `false` the hotkey is passed straight through to the focused app
/// instead of being swallowed. `on_cmd` is called from the tap thread with
/// every non-`None` command the hotkey machine produces. Returns
/// `Err(TapError::NotTrusted)` without prompting if the process lacks
/// Accessibility trust. `on_cmd` also receives the modifiers held with the
/// hotkey (see [`held_modifiers`]); they are only meaningful on a key-down,
/// and a custom chord (exact-modifier match) always reports none. `trigger`
/// is asked on the tap thread before each hotkey event whether the key is
/// held or tapped (the `dictation_mode` setting). `on_note` is called on the
/// tap thread with what the machine noticed besides commands; a custom chord
/// only notes a press that was refused.
pub fn spawn_tap(
    key: HotKey,
    armed: impl Fn(bool) -> bool + Send + 'static,
    on_cmd: impl Fn(Cmd, HeldModifiers) -> bool + Send + 'static,
    trigger: impl Fn() -> Trigger + Send + 'static,
    on_note: impl Fn(Note) + Send + 'static,
) -> Result<TapHandle, TapError> {
    if !unsafe { accessibility_sys::AXIsProcessTrusted() } {
        return Err(TapError::NotTrusted);
    }

    let (ready_tx, ready_rx) = mpsc::channel::<Result<CFRunLoop, TapError>>();
    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = Arc::clone(&stop);

    let thread = std::thread::Builder::new()
        .name("keebye-hotkey-tap".into())
        .spawn(move || {
            tap_thread(
                key,
                Box::new(armed),
                Box::new(on_cmd),
                Box::new(trigger),
                Box::new(on_note),
                ready_tx,
                thread_stop,
            )
        })
        .map_err(|_| TapError::CreateFailed)?;

    match ready_rx.recv() {
        Ok(Ok(runloop)) => Ok(TapHandle {
            runloop,
            stop,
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

/// Clears the tap cell on drop, breaking the `tap_cell` ↔ tap-callback `Rc`
/// cycle even if the run phase unwinds. Otherwise the tap and everything
/// captured by its callback would leak.
struct TapCellClearGuard {
    cell: Rc<RefCell<Option<CGEventTap<'static>>>>,
}

impl Drop for TapCellClearGuard {
    fn drop(&mut self) {
        *self.cell.borrow_mut() = None;
    }
}

fn tap_thread(
    key: HotKey,
    armed: Box<dyn Fn(bool) -> bool>,
    on_cmd: Box<dyn Fn(Cmd, HeldModifiers) -> bool>,
    trigger: Box<dyn Fn() -> Trigger>,
    on_note: Box<dyn Fn(Note)>,
    ready_tx: mpsc::Sender<Result<CFRunLoop, TapError>>,
    stop: Arc<AtomicBool>,
) {
    let shared = Rc::new(Shared {
        machine: RefCell::new(HotkeyMachine::new()),
        custom: match key {
            HotKey::Custom(chord) => Some(RefCell::new(ChordMachine::new(
                chord,
                physical_key_down(chord.code.mac_keycode()),
            ))),
            _ => None,
        },
        armed,
        on_cmd,
        on_note,
        trigger,
        anchor: Instant::now(),
    });

    // The tap handle is needed inside its own callback (to re-enable after
    // TapDisabledByTimeout/UserInput), so it lives in a shared cell that the
    // callback captures before the tap exists.
    let tap_cell: Rc<RefCell<Option<CGEventTap<'static>>>> = Rc::new(RefCell::new(None));

    let cb_shared = Rc::clone(&shared);
    let cb_tap = Rc::clone(&tap_cell);

    // SAFETY (new_unchecked): the callback captures non-Send `Rc`s, which the
    // safe `CGEventTap::new` forbids. Per the wrapper's documented contract,
    // this is sound as long as "the tap [is] only installed on the current
    // thread's run loop" — which is exactly what we do below. The tap (and the
    // callback) are dropped before this thread exits, and the callback only
    // ever runs on this thread while the run loop spins.
    // The HID insertion point is reserved for root. Listen in the signed-in user’s session.
    let tap = unsafe {
        CGEventTap::new_unchecked(
            CGEventTapLocation::Session,
            CGEventTapPlacement::HeadInsertEventTap,
            // Active tap (not ListenOnly): rides Accessibility, can swallow.
            CGEventTapOptions::Default,
            vec![
                CGEventType::FlagsChanged,
                CGEventType::KeyDown,
                CGEventType::KeyUp,
            ],
            move |_proxy, etype, event| handle_event(&cb_shared, &cb_tap, key, etype, event),
        )
    };

    let tap = match tap {
        Ok(t) => t,
        Err(()) => {
            let _ = ready_tx.send(Err(TapError::CreateFailed));
            return;
        }
    };

    let loop_source = match tap.mach_port().create_runloop_source(0) {
        Ok(s) => s,
        Err(()) => {
            let _ = ready_tx.send(Err(TapError::CreateFailed));
            return;
        }
    };

    let runloop = CFRunLoop::get_current();
    runloop.add_source(&loop_source, unsafe { kCFRunLoopCommonModes });
    tap.enable();
    *tap_cell.borrow_mut() = Some(tap);
    let _tap_guard = TapCellClearGuard {
        cell: Rc::clone(&tap_cell),
    };

    // The mouse, watched but never touched (see the module docs). Only a
    // modifier hotkey can be held for a click; a custom chord has no use for
    // this. A refusal is not an error: the key tap above is the product.
    let mouse_cell: Rc<RefCell<Option<CGEventTap<'static>>>> = Rc::new(RefCell::new(None));
    let _mouse_guard = TapCellClearGuard {
        cell: Rc::clone(&mouse_cell),
    };
    if shared.custom.is_none() {
        let cb_shared = Rc::clone(&shared);
        let cb_tap = Rc::clone(&mouse_cell);
        // SAFETY (new_unchecked): as for the key tap above. Installed on
        // this thread's run loop only, dropped before the thread exits.
        let mouse = unsafe {
            CGEventTap::new_unchecked(
                CGEventTapLocation::Session,
                CGEventTapPlacement::TailAppendEventTap,
                CGEventTapOptions::ListenOnly,
                vec![
                    CGEventType::LeftMouseDown,
                    CGEventType::RightMouseDown,
                    CGEventType::OtherMouseDown,
                    CGEventType::ScrollWheel,
                ],
                move |_proxy, etype, event| {
                    handle_mouse(&cb_shared, &cb_tap, etype, event);
                    CallbackResult::Keep
                },
            )
        };
        if let Ok(mouse) = mouse {
            if let Ok(source) = mouse.mach_port().create_runloop_source(0) {
                runloop.add_source(&source, unsafe { kCFRunLoopCommonModes });
                mouse.enable();
                *mouse_cell.borrow_mut() = Some(mouse);
            }
        }
    }

    let _ = ready_tx.send(Ok(runloop));

    // Re-check the stop flag between bounded slices. See `TapHandle::drop`
    // for why a plain `CFRunLoopRun` + `CFRunLoopStop` pair is not enough.
    while !stop.load(Ordering::Acquire) {
        let slice = shared.next_slice(shared.now_ms());
        if CFRunLoop::run_in_mode(unsafe { kCFRunLoopDefaultMode }, slice, false)
            == CFRunLoopRunResult::Finished
        {
            // No sources left. Do not spin or submit an interrupted recording.
            shared.cancel();
            break;
        }
    }

    // `_tap_guard` (dropped after this frame ends, even on unwind) tears the
    // tap down before the Rcs captured by its callback go away.
}

/// Whether a mouse event counts as the hotkey being used as a modifier: a
/// button going down or the wheel being turned by the user's hand. Events a
/// process posted (`source_pid` non-zero) are not the user's, and a scroll
/// still coasting (`momentum`) began before the hotkey went down.
fn is_chording_mouse_event(etype: CGEventType, source_pid: i64, momentum: i64) -> bool {
    if source_pid != 0 {
        return false;
    }
    match etype {
        CGEventType::LeftMouseDown | CGEventType::RightMouseDown | CGEventType::OtherMouseDown => {
            true
        }
        CGEventType::ScrollWheel => momentum == 0,
        _ => false,
    }
}

/// The listen-only mouse tap's callback. Never asked to decide anything
/// about the event itself.
fn handle_mouse(
    shared: &Rc<Shared>,
    tap_cell: &Rc<RefCell<Option<CGEventTap<'static>>>>,
    etype: CGEventType,
    event: &core_graphics::event::CGEvent,
) {
    if matches!(
        etype,
        CGEventType::TapDisabledByTimeout | CGEventType::TapDisabledByUserInput
    ) {
        if let Some(tap) = tap_cell.borrow().as_ref() {
            tap.enable();
        }
        return;
    }
    let source_pid = event.get_integer_value_field(EventField::EVENT_SOURCE_UNIX_PROCESS_ID);
    let momentum = event.get_integer_value_field(SCROLL_MOMENTUM_PHASE);
    if is_chording_mouse_event(etype, source_pid, momentum) {
        shared.other_key();
    }
}

fn handle_event(
    shared: &Rc<Shared>,
    tap_cell: &Rc<RefCell<Option<CGEventTap<'static>>>>,
    key: HotKey,
    etype: CGEventType,
    event: &core_graphics::event::CGEvent,
) -> CallbackResult {
    if let Some(custom) = &shared.custom {
        if matches!(etype, CGEventType::KeyDown | CGEventType::KeyUp) {
            // Events synthesized by a process are not physical shortcut input.
            if event.get_integer_value_field(EventField::EVENT_SOURCE_UNIX_PROCESS_ID) != 0 {
                return CallbackResult::Keep;
            }
            let code = event.get_integer_value_field(EventField::KEYBOARD_EVENT_KEYCODE);
            if code == key.keycode() {
                let flags = event.get_flags();
                let input = KeyEvent {
                    down: matches!(etype, CGEventType::KeyDown),
                    repeat: event.get_integer_value_field(EventField::KEYBOARD_EVENT_AUTOREPEAT)
                        != 0,
                    modifiers: Modifiers {
                        ctrl: flags.contains(CGEventFlags::CGEventFlagControl),
                        alt: flags.contains(CGEventFlags::CGEventFlagAlternate),
                        shift: flags.contains(CGEventFlags::CGEventFlagShift),
                        meta: flags.contains(CGEventFlags::CGEventFlagCommand),
                    },
                    alt_graph: false,
                    now_ms: shared.now_ms(),
                };
                custom.borrow_mut().set_trigger((shared.trigger)());
                let swallowed = custom.borrow_mut().key_event(
                    input,
                    |active| {
                        (shared.armed)(active)
                            && (active || unsafe { accessibility_sys::AXIsProcessTrusted() })
                    },
                    |cmd| (shared.on_cmd)(cmd, HeldModifiers::default()),
                );
                if custom.borrow_mut().take_refused() {
                    (shared.on_note)(Note::Refused);
                }
                return if swallowed {
                    CallbackResult::Drop
                } else {
                    CallbackResult::Keep
                };
            }
            if matches!(etype, CGEventType::KeyDown) && code == ESCAPE_KEYCODE {
                return if shared.cancel() {
                    CallbackResult::Drop
                } else {
                    CallbackResult::Keep
                };
            }
            return CallbackResult::Keep;
        }
        if matches!(etype, CGEventType::FlagsChanged) {
            return CallbackResult::Keep;
        }
    }
    match etype {
        // The system disables taps that stall or (for active taps) on user
        // input events it deems protected. Never let the tap die silently.
        CGEventType::TapDisabledByTimeout | CGEventType::TapDisabledByUserInput => {
            if let Some(tap) = tap_cell.borrow().as_ref() {
                tap.enable();
            }
            // Look after the tap is back, so no release falls in between.
            let released = match key {
                HotKey::Custom(_) => CGEventType::KeyUp,
                _ => CGEventType::FlagsChanged,
            };
            shared.catch_up(held_now(key), since_last(released));
            CallbackResult::Keep
        }
        CGEventType::FlagsChanged => {
            let keycode = event.get_integer_value_field(EventField::KEYBOARD_EVENT_KEYCODE);
            if keycode != key.keycode() {
                return CallbackResult::Keep;
            }
            let flags = event.get_flags().bits();
            let down = preset_pressed(key, flags);
            // Swallow our hotkey whenever it is part of a gesture (machine
            // non-idle before or after the event) so apps never see it.
            if shared.gesture(down, shared.now_ms(), held_modifiers(key, flags)) {
                CallbackResult::Drop
            } else {
                CallbackResult::Keep
            }
        }
        CGEventType::KeyDown => {
            let keycode = event.get_integer_value_field(EventField::KEYBOARD_EVENT_KEYCODE);
            if keycode != ESCAPE_KEYCODE {
                // A physical key pressed while the hotkey is down makes that
                // press a shortcut, not a tap. Keys Keebye itself posts (the
                // paste) are not the user's and do not count. Neither does
                // Globe when Fn is the hotkey, since they are one key.
                let posted =
                    event.get_integer_value_field(EventField::EVENT_SOURCE_UNIX_PROCESS_ID) != 0;
                if !posted && (key, keycode) != (HotKey::Fn, GLOBE_KEYCODE) {
                    shared.other_key();
                }
                return CallbackResult::Keep;
            }
            if shared.cancel() {
                CallbackResult::Drop
            } else {
                CallbackResult::Keep
            }
        }
        _ => CallbackResult::Keep,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn harness() -> (
        Shared,
        std::sync::Arc<keebye_core::admission::Admission>,
        std::sync::mpsc::Receiver<Cmd>,
    ) {
        let admission = std::sync::Arc::new(keebye_core::admission::Admission::default());
        let armed = admission.clone();
        let producer = admission.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let shared = Shared {
            machine: RefCell::new(HotkeyMachine::new()),
            custom: None,
            anchor: Instant::now(),
            trigger: Box::new(|| Trigger::Hold),
            on_note: Box::new(|_| {}),
            armed: Box::new(move |active| armed.gesture_allowed(active)),
            on_cmd: Box::new(move |cmd, _held| {
                if !producer.admit(cmd) {
                    return false;
                }
                tx.send(cmd).is_ok()
            }),
        };
        (shared, admission, rx)
    }

    // Real CGEvent field encoding, fed to the callback in-process. No event is
    // posted to the user's keyboard stream and no microphone is opened.
    #[test]
    fn preset_events_start_and_finish_on_all_five_keys() {
        use core_graphics::event::CGEvent;
        use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
        let source = CGEventSource::new(CGEventSourceStateID::Private).unwrap();
        let command = CGEventFlags::CGEventFlagCommand.bits();
        let option = CGEventFlags::CGEventFlagAlternate.bits();
        for (key, family, side) in [
            (HotKey::Fn, CGEventFlags::CGEventFlagSecondaryFn.bits(), 0),
            (HotKey::LeftCmd, command, NX_DEVICELCMDKEYMASK),
            (HotKey::RightCmd, command, NX_DEVICERCMDKEYMASK),
            (HotKey::LeftOption, option, NX_DEVICELALTKEYMASK),
            (HotKey::RightOption, option, NX_DEVICERALTKEYMASK),
        ] {
            for flags in [family | side, family] {
                for trigger in [Trigger::Hold, Trigger::Tap] {
                    let (mut shared, admission, rx) = harness();
                    shared.trigger = Box::new(move || trigger);
                    let mut shared = Rc::new(shared);
                    let cell = Rc::new(RefCell::new(None));
                    admission.release();
                    let edge = |shared: &Rc<Shared>, down| {
                        let event =
                            CGEvent::new_keyboard_event(source.clone(), key.keycode() as u16, down)
                                .unwrap();
                        event.set_type(CGEventType::FlagsChanged);
                        event.set_flags(CGEventFlags::from_bits_retain(if down {
                            flags
                        } else {
                            0
                        }));
                        handle_event(shared, &cell, key, CGEventType::FlagsChanged, &event)
                    };
                    assert!(
                        matches!(edge(&shared, true), CallbackResult::Drop),
                        "{key:?} {flags:x}"
                    );
                    assert_eq!(rx.try_recv().unwrap(), Cmd::StartRecording);
                    if trigger == Trigger::Hold {
                        Rc::get_mut(&mut shared).unwrap().anchor -= Duration::from_secs(1);
                    } else {
                        edge(&shared, false);
                        assert!(rx.try_recv().is_err());
                        edge(&shared, true);
                    }
                    edge(&shared, false);
                    assert_eq!(rx.try_recv().unwrap(), Cmd::StopAndInsert);
                    assert!(!shared.machine.borrow().is_active());
                    assert!(rx.try_recv().is_err());
                }
            }
        }
    }

    // A busy Mac switches the tap off when an answer takes too long. Nobody holds
    // the key of a recording that goes on by itself, so no release can be missed.
    #[test]
    fn a_hands_free_recording_goes_on_when_the_system_paused_the_tap() {
        use core_graphics::event::CGEvent;
        use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
        let source = CGEventSource::new(CGEventSourceStateID::Private).unwrap();
        for trigger in [Trigger::Hold, Trigger::Tap] {
            for paused in [
                CGEventType::TapDisabledByTimeout,
                CGEventType::TapDisabledByUserInput,
            ] {
                let (mut shared, admission, rx) = harness();
                shared.trigger = Box::new(move || trigger);
                let shared = Rc::new(shared);
                let cell = Rc::new(RefCell::new(None));
                admission.release();
                shared.gesture(true, 0, HeldModifiers::default());
                shared.gesture(false, 100, HeldModifiers::default());
                assert_eq!(rx.try_recv(), Ok(Cmd::StartRecording));
                let event = CGEvent::new_keyboard_event(source.clone(), 0, true).unwrap();
                handle_event(&shared, &cell, HotKey::RightCmd, paused, &event);
                assert!(rx.try_recv().is_err(), "the words so far were thrown away");
                shared.gesture(true, 60_000, HeldModifiers::default());
                shared.gesture(false, 60_100, HeldModifiers::default());
                assert_eq!(rx.try_recv(), Ok(Cmd::StopAndInsert));
            }
        }
    }

    #[test]
    fn a_held_recording_goes_on_after_a_pause_or_is_inserted_never_dropped() {
        use keebye_core::custom_hotkey::{Chord, KeyCode};
        let chord = Chord {
            code: KeyCode::parse("KeyK").unwrap(),
            modifiers: Modifiers {
                ctrl: true,
                shift: true,
                ..Default::default()
            },
        };
        for custom in [false, true] {
            let (mut tap, admission, rx) = harness();
            tap.anchor -= Duration::from_secs(60);
            admission.release();
            let pressed = tap.now_ms() - 30_000;
            if custom {
                let mut machine = ChordMachine::new(chord, false);
                let press = KeyEvent {
                    down: true,
                    repeat: false,
                    modifiers: chord.modifiers,
                    alt_graph: false,
                    now_ms: pressed,
                };
                assert!(machine.key_event(
                    press,
                    |_| true,
                    |cmd| (tap.on_cmd)(cmd, HeldModifiers::default())
                ));
                tap.custom = Some(RefCell::new(machine));
            } else {
                tap.gesture(true, pressed, HeldModifiers::default());
            }
            assert_eq!(rx.try_recv(), Ok(Cmd::StartRecording));
            tap.catch_up(true, Duration::from_secs(30));
            assert!(rx.try_recv().is_err(), "the key is still down");
            tap.catch_up(false, Duration::from_millis(800));
            assert_eq!(rx.try_recv(), Ok(Cmd::StopAndInsert));
            tap.catch_up(false, Duration::from_millis(900));
            assert!(rx.try_recv().is_err());
        }
    }

    #[test]
    fn a_sibling_held_on_release_never_rearms_the_preset() {
        let command = CGEventFlags::CGEventFlagCommand.bits();
        let option = CGEventFlags::CGEventFlagAlternate.bits();
        for (key, flags) in [
            (HotKey::LeftCmd, command | NX_DEVICERCMDKEYMASK),
            (HotKey::RightCmd, command | NX_DEVICELCMDKEYMASK),
            (HotKey::LeftOption, option | NX_DEVICERALTKEYMASK),
            (HotKey::RightOption, option | NX_DEVICELALTKEYMASK),
        ] {
            assert!(!preset_pressed(key, flags));
        }
        assert!(!held_modifiers(HotKey::RightCmd, command | option).right_option);
    }

    #[test]
    fn rejected_busy_short_tap_does_not_latch_next_gesture() {
        let (tap, admission, rx) = harness();
        assert!(!tap.gesture(true, 0, HeldModifiers::default()));
        assert!(!tap.gesture(false, 100, HeldModifiers::default()));
        assert!(!tap.machine.borrow().is_active());
        assert!(rx.try_recv().is_err());
        admission.release();
        tap.gesture(true, 1000, HeldModifiers::default());
        tap.gesture(false, 1100, HeldModifiers::default());
        assert_eq!(rx.recv().unwrap(), Cmd::StartRecording);
        tap.gesture(true, 2000, HeldModifiers::default());
        tap.gesture(false, 2100, HeldModifiers::default());
        assert_eq!(rx.recv().unwrap(), Cmd::StopAndInsert);
        // STT still running: another short tap must not queue or toggle.
        tap.gesture(true, 3000, HeldModifiers::default());
        tap.gesture(false, 3100, HeldModifiers::default());
        assert!(rx.try_recv().is_err());
        admission.finished(Cmd::StopAndInsert, true);
        tap.gesture(true, 4000, HeldModifiers::default());
        assert_eq!(rx.recv().unwrap(), Cmd::StartRecording);
    }

    #[test]
    fn a_press_that_cannot_start_is_told_unless_another_key_joined_it() {
        let noted = |refuse_start: bool, press: &dyn Fn(&Shared)| {
            let (mut tap, admission, _rx) = harness();
            let (tx, notes) = std::sync::mpsc::channel();
            tap.on_note = Box::new(move |note| tx.send(note).unwrap());
            if refuse_start {
                admission.release();
                tap.on_cmd = Box::new(|_, _| false);
            }
            press(&tap);
            assert!(!tap.gesture(false, 900, HeldModifiers::default()));
            notes.try_iter().collect::<Vec<_>>()
        };
        let down = |tap: &Shared| {
            assert!(!tap.gesture(true, 0, HeldModifiers::default()));
        };
        for refuse_start in [false, true] {
            assert_eq!(noted(refuse_start, &down), [Note::Refused]);
            let copy = |tap: &Shared| {
                down(tap);
                tap.other_key();
            };
            assert_eq!(noted(refuse_start, &copy), []);
        }
    }

    #[test]
    fn failed_mic_or_external_cancel_clears_toggle_before_next_press() {
        let (tap, admission, rx) = harness();
        admission.release();
        tap.gesture(true, 0, HeldModifiers::default());
        tap.gesture(false, 100, HeldModifiers::default());
        assert_eq!(rx.recv().unwrap(), Cmd::StartRecording);
        admission.finished(Cmd::StartRecording, true); // mic failed after quick release
        tap.gesture(true, 1000, HeldModifiers::default());
        assert_eq!(rx.recv().unwrap(), Cmd::StartRecording);
    }

    #[test]
    fn reservation_winning_after_arm_check_resets_rejected_start() {
        let shared = Shared {
            machine: RefCell::new(HotkeyMachine::new()),
            custom: None,
            anchor: Instant::now(),
            trigger: Box::new(|| Trigger::Hold),
            on_note: Box::new(|_| {}),
            armed: Box::new(|_| true),
            on_cmd: Box::new(|_, _| false),
        };
        assert!(!shared.gesture(true, 0, HeldModifiers::default()));
        assert!(!shared.machine.borrow().is_active());
        assert!(!shared.gesture(false, 100, HeldModifiers::default()));
        assert!(!shared.machine.borrow().is_active());
    }

    #[test]
    fn a_keyboard_shortcut_on_a_modified_hold_cancels_before_release() {
        let (tap, admission, rx) = harness();
        admission.release();
        let held = held_modifiers(
            HotKey::RightCmd,
            NX_DEVICERCMDKEYMASK | NX_DEVICERALTKEYMASK | CGEventFlags::CGEventFlagAlternate.bits(),
        );
        assert!(tap.gesture(true, 0, held));
        tap.other_key();
        assert_eq!(rx.try_recv(), Ok(Cmd::StartRecording));
        assert_eq!(rx.try_recv(), Ok(Cmd::Cancel));
        admission.finished(Cmd::Cancel, true);
        assert!(!tap.gesture(false, 900, HeldModifiers::default()));
        assert!(rx.try_recv().is_err());
    }

    // Command-C with Left Command as the hotkey, as the system reports it. The
    // events are fed to the callback in-process and never posted.
    #[test]
    fn a_quick_copy_with_the_hotkey_stops_the_recording_and_still_copies() {
        use core_graphics::event::CGEvent;
        use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
        const KEY_C: u16 = 8; // kVK_ANSI_C
        let source = CGEventSource::new(CGEventSourceStateID::Private).unwrap();
        let (shared, admission, rx) = harness();
        admission.release();
        let shared = Rc::new(shared);
        let cell = Rc::new(RefCell::new(None));
        let send = |etype: CGEventType, code: u16, down: bool, flags: u64| {
            let event = CGEvent::new_keyboard_event(source.clone(), code, down).unwrap();
            event.set_type(etype);
            event.set_flags(CGEventFlags::from_bits_retain(flags));
            event.set_integer_value_field(EventField::EVENT_SOURCE_UNIX_PROCESS_ID, 0);
            handle_event(&shared, &cell, HotKey::LeftCmd, etype, &event)
        };
        let command = CGEventFlags::CGEventFlagCommand.bits() | NX_DEVICELCMDKEYMASK;
        let hotkey = HotKey::LeftCmd.keycode() as u16;
        let press = || send(CGEventType::FlagsChanged, hotkey, true, command);
        let release = || send(CGEventType::FlagsChanged, hotkey, false, 0);

        assert!(matches!(press(), CallbackResult::Drop));
        assert_eq!(rx.try_recv(), Ok(Cmd::StartRecording));
        // The app in front still gets the key it needs to copy.
        let copy = send(CGEventType::KeyDown, KEY_C, true, command);
        assert!(matches!(copy, CallbackResult::Keep));
        send(CGEventType::KeyUp, KEY_C, false, command);
        assert!(rx.try_recv().is_err());
        assert!(matches!(release(), CallbackResult::Drop));
        assert_eq!(rx.try_recv(), Ok(Cmd::Cancel));
        assert!(!shared.machine.borrow().is_active());

        // A plain short press afterwards keeps recording, as it always has.
        admission.finished(Cmd::Cancel, true);
        press();
        release();
        assert_eq!(rx.try_recv(), Ok(Cmd::StartRecording));
        assert!(rx.try_recv().is_err());
        assert!(shared.machine.borrow().is_active());
    }

    // macOS 27 adds the Globe press right after the Fn release. Here it comes
    // before, the order that could turn a quick tap into a shortcut.
    #[test]
    fn the_globe_press_macos_adds_to_a_quick_fn_tap_is_not_another_key() {
        use core_graphics::event::CGEvent;
        use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
        let source = CGEventSource::new(CGEventSourceStateID::Private).unwrap();
        for (key, keeps_recording) in [(HotKey::Fn, true), (HotKey::LeftCmd, false)] {
            let (shared, admission, _rx) = harness();
            admission.release();
            let shared = Rc::new(shared);
            let cell = Rc::new(RefCell::new(None));
            let globe =
                CGEvent::new_keyboard_event(source.clone(), GLOBE_KEYCODE as u16, true).unwrap();
            globe.set_integer_value_field(EventField::EVENT_SOURCE_UNIX_PROCESS_ID, 0);
            shared.gesture(true, 0, HeldModifiers::default());
            let seen = handle_event(&shared, &cell, key, CGEventType::KeyDown, &globe);
            assert!(matches!(seen, CallbackResult::Keep));
            shared.gesture(false, 100, HeldModifiers::default());
            assert_eq!(shared.machine.borrow().is_active(), keeps_recording);
        }
    }

    #[test]
    fn only_a_near_deadline_shortens_the_shutdown_slice() {
        let (tap, admission, rx) = harness();
        admission.release();
        assert_eq!(tap.next_slice(0), RUNLOOP_SLICE);
        assert!(tap.gesture(true, 400, HeldModifiers::default()));
        assert_eq!(tap.next_slice(1_000), RUNLOOP_SLICE);
        assert_eq!(tap.next_slice(300_375), Duration::from_millis(26));
        assert_eq!(rx.try_recv(), Ok(Cmd::StartRecording));
        assert!(rx.try_recv().is_err());
        assert_eq!(tap.next_slice(300_401), RUNLOOP_SLICE);
        assert_eq!(rx.try_recv(), Ok(Cmd::StopAndInsert));
        assert!(!tap.gesture(false, 300_450, HeldModifiers::default()));
        assert_eq!(tap.next_slice(300_500), RUNLOOP_SLICE);
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn custom_tap_released_before_deadline_still_times_out_once() {
        use keebye_core::custom_hotkey::{Chord, KeyCode};
        let (mut tap, admission, rx) = harness();
        admission.release();
        let chord = Chord {
            code: KeyCode::parse("KeyK").unwrap(),
            modifiers: Modifiers {
                ctrl: true,
                shift: true,
                ..Default::default()
            },
        };
        let mut custom = ChordMachine::new(chord, false);
        custom.set_trigger(Trigger::Tap);
        for (down, now_ms) in [(true, 20), (false, 90)] {
            assert!(custom.key_event(
                KeyEvent {
                    down,
                    now_ms,
                    repeat: false,
                    alt_graph: false,
                    modifiers: chord.modifiers
                },
                |_| true,
                |cmd| (tap.on_cmd)(cmd, HeldModifiers::default()),
            ));
        }
        tap.custom = Some(RefCell::new(custom));
        assert_eq!(tap.next_slice(300_020), Duration::from_millis(1));
        assert_eq!(tap.next_slice(300_050), RUNLOOP_SLICE);
        assert_eq!(tap.next_slice(300_100), RUNLOOP_SLICE);
        assert_eq!(rx.try_recv(), Ok(Cmd::StartRecording));
        assert_eq!(rx.try_recv(), Ok(Cmd::StopAndInsert));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn interrupted_preset_never_submits_on_a_late_release_or_timer() {
        let (tap, admission, rx) = harness();
        admission.release();
        assert!(tap.gesture(true, 0, HeldModifiers::default()));
        assert!(tap.cancel());
        assert!(!tap.cancel());
        assert_eq!(rx.try_recv(), Ok(Cmd::StartRecording));
        assert_eq!(rx.try_recv(), Ok(Cmd::Cancel));
        admission.finished(Cmd::Cancel, true);
        assert_eq!(tap.next_slice(300_001), RUNLOOP_SLICE);
        assert!(!tap.gesture(false, 300_002, HeldModifiers::default()));
        assert!(tap.gesture(true, 300_003, HeldModifiers::default()));
        assert_eq!(rx.try_recv(), Ok(Cmd::StartRecording));
    }

    /// A tap on a hotkey worked by tapping, recording every command sent on.
    fn tapping() -> (Shared, std::sync::mpsc::Receiver<Cmd>) {
        let (shared, rx, _notes) = tapping_with_notes();
        (shared, rx)
    }

    /// The same, also recording every note.
    fn tapping_with_notes() -> (
        Shared,
        std::sync::mpsc::Receiver<Cmd>,
        std::sync::mpsc::Receiver<Note>,
    ) {
        let (tx, rx) = std::sync::mpsc::channel();
        let (note_tx, note_rx) = std::sync::mpsc::channel();
        let shared = Shared {
            machine: RefCell::new(HotkeyMachine::new()),
            custom: None,
            anchor: Instant::now(),
            trigger: Box::new(|| Trigger::Tap),
            on_note: Box::new(move |note| {
                let _ = note_tx.send(note);
            }),
            armed: Box::new(|_| true),
            on_cmd: Box::new(move |cmd, _held| tx.send(cmd).is_ok()),
        };
        (shared, rx, note_rx)
    }

    #[test]
    fn a_click_with_the_hotkey_held_cancels_the_tap_recording_it_started() {
        // Command-click with Command as the hotkey, worked by tapping. The
        // listen-only mouse tap reports the button like any other key.
        let (tap, rx, notes) = tapping_with_notes();
        tap.gesture(true, 0, HeldModifiers::default());
        assert_eq!(rx.try_recv(), Ok(Cmd::StartRecording));
        assert!(is_chording_mouse_event(CGEventType::LeftMouseDown, 0, 0));
        tap.other_key();
        assert_eq!(rx.try_recv(), Ok(Cmd::Cancel));
        assert_eq!(notes.try_recv(), Ok(Note::Chord));
        tap.gesture(false, 150, HeldModifiers::default());
        assert!(rx.try_recv().is_err());
        assert!(!tap.machine.borrow().is_active(), "nothing is left running");
    }

    #[test]
    fn a_modifier_held_for_something_the_tap_never_saw_is_cancelled_on_release() {
        let (tap, rx) = tapping();
        tap.gesture(true, 0, HeldModifiers::default());
        assert_eq!(rx.try_recv(), Ok(Cmd::StartRecording));
        tap.gesture(false, 900, HeldModifiers::default());
        assert_eq!(rx.try_recv(), Ok(Cmd::Cancel));
        assert!(!tap.machine.borrow().is_active());
    }

    #[test]
    fn the_stopping_press_is_noted_before_its_stop_command() {
        let (tap, rx, notes) = tapping_with_notes();
        tap.gesture(true, 0, HeldModifiers::default());
        tap.gesture(false, 100, HeldModifiers::default());
        assert!(notes.try_recv().is_err());
        tap.gesture(true, 3_000, HeldModifiers::default());
        assert_eq!(notes.try_recv(), Ok(Note::StopPress));
        assert_eq!(rx.try_recv(), Ok(Cmd::StartRecording));
        assert!(rx.try_recv().is_err(), "no stop yet");
        tap.gesture(false, 3_100, HeldModifiers::default());
        assert_eq!(rx.try_recv(), Ok(Cmd::StopAndInsert));
    }

    #[test]
    fn a_key_with_the_hotkey_held_is_noted_under_the_hold_trigger_too() {
        let (note_tx, notes) = std::sync::mpsc::channel();
        let shared = Shared {
            machine: RefCell::new(HotkeyMachine::new()),
            custom: None,
            anchor: Instant::now(),
            trigger: Box::new(|| Trigger::Hold),
            on_note: Box::new(move |note| {
                let _ = note_tx.send(note);
            }),
            armed: Box::new(|_| true),
            on_cmd: Box::new(|_, _| true),
        };
        shared.other_key(); // typing, hotkey up
        assert!(notes.try_recv().is_err());
        shared.gesture(true, 0, HeldModifiers::default());
        shared.other_key(); // Command-Tab
        assert_eq!(notes.try_recv(), Ok(Note::Chord));
        assert!(
            shared.machine.borrow().is_active(),
            "hold goes on recording"
        );
    }

    #[test]
    fn only_the_users_own_buttons_and_scrolling_count_as_a_chord() {
        for button in [
            CGEventType::LeftMouseDown,
            CGEventType::RightMouseDown,
            CGEventType::OtherMouseDown,
        ] {
            assert!(is_chording_mouse_event(button, 0, 0));
            // Posted by a process (an automation tool, Keebye itself).
            assert!(!is_chording_mouse_event(button, 412, 0));
        }
        assert!(is_chording_mouse_event(CGEventType::ScrollWheel, 0, 0));
        // Still coasting from a flick made before the hotkey went down.
        assert!(!is_chording_mouse_event(CGEventType::ScrollWheel, 0, 2));
        // Nothing else the tap could be handed.
        assert!(!is_chording_mouse_event(CGEventType::LeftMouseUp, 0, 0));
        assert!(!is_chording_mouse_event(CGEventType::MouseMoved, 0, 0));
    }

    #[test]
    fn under_the_tap_trigger_the_first_release_sends_nothing() {
        // The caller closes the microphone on a stop or cancel command. The
        // key coming up after the first tap must not look like either.
        let (tap, rx) = tapping();
        assert!(tap.gesture(true, 0, HeldModifiers::default()));
        assert_eq!(rx.try_recv(), Ok(Cmd::StartRecording));
        assert!(tap.gesture(false, 150, HeldModifiers::default()));
        assert!(rx.try_recv().is_err());
        assert!(tap.machine.borrow().is_active());

        // Typing while it records sends nothing either.
        tap.other_key();
        assert!(rx.try_recv().is_err());

        assert!(tap.gesture(true, 4_000, HeldModifiers::default()));
        assert!(rx.try_recv().is_err());
        assert!(tap.gesture(false, 4_100, HeldModifiers::default()));
        assert_eq!(rx.try_recv(), Ok(Cmd::StopAndInsert));
    }

    #[test]
    fn under_the_tap_trigger_a_shortcut_on_the_hotkey_never_stops_a_recording() {
        let (tap, rx) = tapping();
        tap.gesture(true, 0, HeldModifiers::default());
        tap.gesture(false, 100, HeldModifiers::default());
        assert_eq!(rx.try_recv(), Ok(Cmd::StartRecording));
        // Command-C during the recording.
        tap.gesture(true, 2_000, HeldModifiers::default());
        tap.other_key();
        tap.gesture(false, 2_200, HeldModifiers::default());
        assert!(rx.try_recv().is_err());
        assert!(tap.machine.borrow().is_active());
    }

    #[test]
    fn under_the_tap_trigger_a_shortcut_that_starts_with_the_hotkey_is_cancelled() {
        let (tap, rx) = tapping();
        tap.gesture(true, 0, HeldModifiers::default());
        tap.other_key();
        assert_eq!(rx.try_recv(), Ok(Cmd::StartRecording));
        assert_eq!(rx.try_recv(), Ok(Cmd::Cancel));
        assert!(!tap.machine.borrow().is_active());
    }

    #[test]
    fn the_trigger_is_read_for_each_gesture() {
        let tapping = std::rc::Rc::new(std::cell::Cell::new(false));
        let setting = std::rc::Rc::clone(&tapping);
        let (tx, rx) = std::sync::mpsc::channel();
        let shared = Shared {
            machine: RefCell::new(HotkeyMachine::new()),
            custom: None,
            anchor: Instant::now(),
            trigger: Box::new(move || {
                if setting.get() {
                    Trigger::Tap
                } else {
                    Trigger::Hold
                }
            }),
            on_note: Box::new(|_| {}),
            armed: Box::new(|_| true),
            on_cmd: Box::new(move |cmd, _held| tx.send(cmd).is_ok()),
        };
        // Hold: a long press starts and inserts.
        shared.gesture(true, 0, HeldModifiers::default());
        shared.gesture(false, 1_000, HeldModifiers::default());
        assert_eq!(rx.try_recv(), Ok(Cmd::StartRecording));
        assert_eq!(rx.try_recv(), Ok(Cmd::StopAndInsert));
        // The setting changes; the same press now only starts.
        tapping.set(true);
        shared.gesture(true, 2_000, HeldModifiers::default());
        shared.gesture(false, 2_300, HeldModifiers::default());
        assert_eq!(rx.try_recv(), Ok(Cmd::StartRecording));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn held_modifiers_reach_the_start_command() {
        let (tx, rx) = std::sync::mpsc::channel();
        let shared = Shared {
            machine: RefCell::new(HotkeyMachine::new()),
            custom: None,
            anchor: Instant::now(),
            trigger: Box::new(|| Trigger::Hold),
            on_note: Box::new(|_| {}),
            armed: Box::new(|_| true),
            on_cmd: Box::new(move |cmd, held| tx.send((cmd, held)).is_ok()),
        };
        let option = HeldModifiers {
            option: true,
            ..HeldModifiers::default()
        };
        assert!(shared.gesture(true, 0, option));
        assert_eq!(rx.recv().unwrap(), (Cmd::StartRecording, option));
    }

    #[test]
    fn disarmed_hotkey_is_passed_through_between_gestures() {
        // Dictation off / signed out / trial over, nothing in flight: the key
        // belongs to the focused app, not to us.
        assert!(should_pass_through(false, false));
        // Armed and idle: capture it.
        assert!(!should_pass_through(false, true));
    }

    #[test]
    fn a_gesture_in_flight_is_never_passed_through() {
        // A gate that flips mid-hold must not abandon the gesture — the release
        // still has to reach the machine or the recorder never stops.
        assert!(!should_pass_through(true, false));
        assert!(!should_pass_through(true, true));
    }

    #[test]
    fn keycodes_match_the_macos_virtual_key_table() {
        // <HIToolbox/Events.h>: kVK_Command = 0x37, kVK_RightCommand = 0x36,
        // kVK_Option = 0x3A, kVK_RightOption = 0x3D, kVK_Function = 0x3F.
        assert_eq!(HotKey::Fn.keycode(), 63);
        assert_eq!(HotKey::LeftCmd.keycode(), 55);
        assert_eq!(HotKey::RightCmd.keycode(), 54);
        assert_eq!(HotKey::LeftOption.keycode(), 58);
        assert_eq!(HotKey::RightOption.keycode(), 61);
    }

    #[test]
    fn left_cmd_down_when_left_device_bit_set() {
        let flags = CGEventFlags::CGEventFlagCommand.bits() | NX_DEVICELCMDKEYMASK;
        assert!(is_key_down(HotKey::LeftCmd, flags));
    }

    #[test]
    fn left_cmd_release_under_held_right_cmd_is_up() {
        // Left-Cmd released while right-Cmd is still held: the generic Command
        // flag stays set but the left device bit is gone.
        let flags = CGEventFlags::CGEventFlagCommand.bits() | NX_DEVICERCMDKEYMASK;
        assert!(!is_key_down(HotKey::LeftCmd, flags));
    }

    #[test]
    fn left_cmd_up_when_everything_released() {
        assert!(!is_key_down(HotKey::LeftCmd, 0));
    }

    #[test]
    fn left_option_down_bit_and_right_chord_release() {
        let down = CGEventFlags::CGEventFlagAlternate.bits() | NX_DEVICELALTKEYMASK;
        assert!(is_key_down(HotKey::LeftOption, down));
        let right_only = CGEventFlags::CGEventFlagAlternate.bits() | NX_DEVICERALTKEYMASK;
        assert!(!is_key_down(HotKey::LeftOption, right_only));
    }

    #[test]
    fn siblings_are_independent_and_do_not_cross_modifiers() {
        // Both Command keys held: each side reads down on its own device bit.
        let both_cmd =
            CGEventFlags::CGEventFlagCommand.bits() | NX_DEVICELCMDKEYMASK | NX_DEVICERCMDKEYMASK;
        assert!(is_key_down(HotKey::LeftCmd, both_cmd));
        assert!(is_key_down(HotKey::RightCmd, both_cmd));
        // Option bits must never leak into a Command decision, or vice versa.
        let left_alt = CGEventFlags::CGEventFlagAlternate.bits() | NX_DEVICELALTKEYMASK;
        assert!(!is_key_down(HotKey::LeftCmd, left_alt));
        assert!(is_key_down(HotKey::LeftOption, left_alt));
        assert!(!is_key_down(HotKey::LeftOption, both_cmd));
    }

    #[test]
    fn right_cmd_down_when_right_device_bit_set() {
        let flags = CGEventFlags::CGEventFlagCommand.bits() | NX_DEVICERCMDKEYMASK;
        assert!(is_key_down(HotKey::RightCmd, flags));
    }

    #[test]
    fn right_cmd_release_under_held_left_cmd_is_up() {
        // Right-Cmd released while left-Cmd is still held: the generic
        // Command flag stays set but the right device bit is gone.
        let flags = CGEventFlags::CGEventFlagCommand.bits() | NX_DEVICELCMDKEYMASK;
        assert!(!is_key_down(HotKey::RightCmd, flags));
    }

    #[test]
    fn right_cmd_up_when_everything_released() {
        assert!(!is_key_down(HotKey::RightCmd, 0));
    }

    #[test]
    fn right_option_down_bit_and_left_chord_release() {
        let down = CGEventFlags::CGEventFlagAlternate.bits() | NX_DEVICERALTKEYMASK;
        assert!(is_key_down(HotKey::RightOption, down));
        let left_only = CGEventFlags::CGEventFlagAlternate.bits() | NX_DEVICELALTKEYMASK;
        assert!(!is_key_down(HotKey::RightOption, left_only));
    }

    #[test]
    fn option_with_a_command_hotkey_reads_the_generic_flag() {
        let flags = NX_DEVICERCMDKEYMASK
            | CGEventFlags::CGEventFlagCommand.bits()
            | CGEventFlags::CGEventFlagAlternate.bits()
            | NX_DEVICELALTKEYMASK;
        let held = held_modifiers(HotKey::RightCmd, flags);
        assert!(held.option);
        assert!(!held.control && !held.shift);
        assert_eq!(
            held_modifiers(HotKey::RightCmd, NX_DEVICERCMDKEYMASK),
            HeldModifiers::default()
        );
    }

    #[test]
    fn right_option_before_right_command_requires_a_clean_right_pair() {
        use keebye_core::gesture::{select, Gesture, Modifier};
        let command = CGEventFlags::CGEventFlagCommand.bits() | NX_DEVICERCMDKEYMASK;
        let alternate = CGEventFlags::CGEventFlagAlternate.bits();
        let right = command | alternate | NX_DEVICERALTKEYMASK;
        let pick = |flags| {
            select(
                held_modifiers(HotKey::RightCmd, flags),
                Some(Modifier::RightOption),
            )
        };
        assert_eq!(pick(right), Gesture::SendToFactory);
        for flags in [
            command,
            command | alternate,
            command | alternate | NX_DEVICELALTKEYMASK,
            right | NX_DEVICELALTKEYMASK,
            right | NX_DEVICELCMDKEYMASK,
            right | CGEventFlags::CGEventFlagShift.bits(),
            right | CGEventFlags::CGEventFlagSecondaryFn.bits(),
        ] {
            assert_eq!(pick(flags), Gesture::Dictate);
        }
        assert!(
            !held_modifiers(HotKey::RightOption, alternate | NX_DEVICERALTKEYMASK).right_option
        );
        // The second modifier being released first must not simulate releasing Command.
        assert!(is_key_down(HotKey::RightCmd, command));
        assert!(!is_key_down(
            HotKey::RightCmd,
            alternate | NX_DEVICERALTKEYMASK
        ));
    }

    #[test]
    fn right_shift_ignores_a_generic_shift_or_a_held_left_sibling() {
        let shift = CGEventFlags::CGEventFlagShift.bits() | NX_DEVICERCMDKEYMASK;
        let held = |extra| held_modifiers(HotKey::RightCmd, shift | extra);
        assert!(held(NX_DEVICERSHIFTKEYMASK).right_shift);
        assert!(!held(NX_DEVICELSHIFTKEYMASK | NX_DEVICERSHIFTKEYMASK).right_shift);
        assert!(!held(0).right_shift);
        assert!(held(0).shift);
    }

    #[test]
    fn an_option_hotkey_never_counts_as_its_own_modifier() {
        let alt = CGEventFlags::CGEventFlagAlternate.bits();
        // Right ⌥ pressed alone: only its own bit is down.
        assert!(!held_modifiers(HotKey::RightOption, alt | NX_DEVICERALTKEYMASK).option);
        // Left ⌥ held as the modifier, Right ⌥ as the hotkey.
        assert!(
            held_modifiers(
                HotKey::RightOption,
                alt | NX_DEVICERALTKEYMASK | NX_DEVICELALTKEYMASK
            )
            .option
        );
        assert!(!held_modifiers(HotKey::LeftOption, alt | NX_DEVICELALTKEYMASK).option);
        assert!(
            held_modifiers(
                HotKey::LeftOption,
                alt | NX_DEVICELALTKEYMASK | NX_DEVICERALTKEYMASK
            )
            .option
        );
    }

    #[test]
    fn control_and_shift_read_their_generic_flags() {
        let held = held_modifiers(
            HotKey::Fn,
            CGEventFlags::CGEventFlagSecondaryFn.bits()
                | CGEventFlags::CGEventFlagControl.bits()
                | CGEventFlags::CGEventFlagShift.bits(),
        );
        assert!(held.control && held.shift && !held.option);
    }

    #[test]
    fn fn_uses_secondary_fn_presence() {
        let down = CGEventFlags::CGEventFlagSecondaryFn.bits();
        assert!(is_key_down(HotKey::Fn, down));
        assert!(!is_key_down(HotKey::Fn, 0));
        // Fn state is independent of unrelated modifier noise.
        assert!(is_key_down(
            HotKey::Fn,
            down | CGEventFlags::CGEventFlagCommand.bits() | NX_DEVICELCMDKEYMASK
        ));
    }
}
