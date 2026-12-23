//! Non-activating floating pill overlay.
//!
//! A small transparent, borderless window (560x44) holding the status pill,
//! pinned near the bottom-center of the primary screen. The window is wider
//! than the pill usually is: while recording the pill grows to show the last
//! words heard, and the click-through window around it is invisible. Its one non-negotiable property is that
//! it **never** steals focus from the app the user is dictating into:
//!
//! - **macOS** ([`macos`]): an `NSPanel` (via `tauri-nspanel`) with a
//!   `nonactivating` style mask.
//! - **Windows** ([`windows`]): a plain Tauri `WebviewWindow` created
//!   `focusable(false)` (tao maps this to `WS_EX_NOACTIVATE`) + always-on-top +
//!   transparent + skip-taskbar + click-through.
//!
//! Both create the pill hidden-but-present at launch; the pill's own JS drives
//! show/hide via CSS fades reacting to `pill-state` / `audio-level` events (see
//! `src/pill.ts`), so there is no launch flash and no per-state Rust IPC.

use tauri::AppHandle;

pub(crate) const PILL_WIDTH: f64 = 560.0;
pub(crate) const PILL_HEIGHT: f64 = 44.0;
/// Gap between the pill and the bottom edge of the screen (logical points).
const BOTTOM_MARGIN: f64 = 96.0;
/// Gap between the pill and a Dock or a taskbar that is taller than that.
const DOCK_GAP: f64 = 8.0;

/// From the bottom edge of a screen to the pill. `reserved`: what the Dock or
/// the taskbar takes there.
pub(crate) fn above_bottom(reserved: f64) -> f64 {
    BOTTOM_MARGIN.max(reserved + DOCK_GAP)
}

/// What the Dock or the taskbar takes at the bottom of this screen, in logical
/// points.
pub(crate) fn reserved(monitor: &tauri::Monitor) -> f64 {
    let work = monitor.work_area();
    let screen = f64::from(monitor.position().y) + f64::from(monitor.size().height);
    let free = f64::from(work.position.y) + f64::from(work.size.height);
    ((screen - free) / monitor.scale_factor()).max(0.0)
}

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub(crate) use macos::float;

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
pub(crate) use windows::float;

/// A small window that floats over the other apps and never takes the focus.
pub(crate) struct Floating {
    pub label: &'static str,
    pub url: &'static str,
    /// Top left, in logical points like the size.
    pub position: (f64, f64),
    pub size: (f64, f64),
}

/// Create the pill during setup and leave it present but visually empty. Its
/// JS takes over from there.
pub fn create(app: &AppHandle) -> tauri::Result<()> {
    float(
        app,
        &Floating {
            label: "pill",
            url: "pill.html",
            position: bottom_center(app),
            size: (PILL_WIDTH, PILL_HEIGHT),
        },
    )
}

/// Bottom-center of the primary monitor, in logical points, for the pill's
/// top-left origin. Falls back to a sensible fixed spot if no monitor is found.
/// Shared by both platform arms.
fn bottom_center(app: &AppHandle) -> (f64, f64) {
    if let Ok(Some(monitor)) = app.primary_monitor() {
        let scale = monitor.scale_factor();
        let size = monitor.size();
        let pos = monitor.position();
        let screen_w = size.width as f64 / scale;
        let screen_h = size.height as f64 / scale;
        let origin_x = pos.x as f64 / scale;
        let origin_y = pos.y as f64 / scale;
        let x = origin_x + (screen_w - PILL_WIDTH) / 2.0;
        let y = origin_y + screen_h - PILL_HEIGHT - above_bottom(reserved(&monitor));
        (x, y)
    } else {
        (600.0, 700.0)
    }
}
