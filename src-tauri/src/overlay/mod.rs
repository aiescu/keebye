//! Non-activating floating pill overlay.
//!
//! A small transparent, borderless window (560x108) for the status pill, near
//! the bottom-center of the primary screen. It is empty until there is
//! something to say. Then the pill rises into the middle of it from below, and
//! it can grow to show the last words heard. Its one non-negotiable property is
//! that it **never** steals focus from the app the user is dictating into:
//!
//! - **macOS** ([`macos`]): an `NSPanel` (via `tauri-nspanel`) with a
//!   `nonactivating` style mask.
//! - **Windows** ([`windows`]): a plain Tauri `WebviewWindow` created
//!   `focusable(false)` (tao maps this to `WS_EX_NOACTIVATE`) + always-on-top +
//!   transparent + skip-taskbar + click-through.
//!
//! Both create the window at launch, empty and out of the way of every click.
//! The pill's own JS brings the pill and takes it away, reacting to `pill-state`
//! and the other events (see `src/pill.ts`), so there is no launch flash and no
//! per-state Rust IPC.

use tauri::AppHandle;

pub(crate) const PILL_WIDTH: f64 = 560.0;
/// The place of the pill, with the notices above it. Its window is taller.
pub(crate) const PILL_HEIGHT: f64 = 44.0;
/// What the window has below that place, for the way up. As much above it
/// keeps the pill in the middle.
const ROOM: f64 = 32.0;
const WINDOW_HEIGHT: f64 = PILL_HEIGHT + 2.0 * ROOM;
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

/// Create the window during setup and leave it empty. Its JS takes over from
/// there.
pub fn create(app: &AppHandle) -> tauri::Result<()> {
    float(
        app,
        &Floating {
            label: "pill",
            url: "pill.html",
            position: bottom_center(app),
            size: (PILL_WIDTH, WINDOW_HEIGHT),
        },
    )
}

/// The place on the primary monitor, or a sensible fixed spot if no monitor is
/// found. Shared by both platform arms.
fn bottom_center(app: &AppHandle) -> (f64, f64) {
    let Ok(Some(monitor)) = app.primary_monitor() else {
        return (600.0, 700.0);
    };
    let scale = monitor.scale_factor();
    let (at, size) = (monitor.position(), monitor.size());
    place(
        (f64::from(at.x) / scale, f64::from(at.y) / scale),
        (
            f64::from(size.width) / scale,
            f64::from(size.height) / scale,
        ),
        reserved(&monitor),
    )
}

/// The top left corner of the window on this screen, in logical points.
fn place(origin: (f64, f64), screen: (f64, f64), reserved: f64) -> (f64, f64) {
    (
        origin.0 + (screen.0 - PILL_WIDTH) / 2.0,
        origin.1 + screen.1 - above_bottom(reserved) - PILL_HEIGHT - ROOM,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const PILL: &str = include_str!("../../../src/pill.css");

    /// The number after `before` in the rule of the pill itself.
    fn css(before: &str) -> f64 {
        let (_, rule) = PILL.split_once("\n.pill {").expect("its rule");
        let (_, rest) = rule.split_once(before).expect(before);
        let end = rest.find("px").expect("a length");
        rest[..end].parse().expect("a number")
    }

    #[test]
    fn the_pill_stands_in_the_middle_of_its_window() {
        // Where `notices::place` expects it: 982 - 96 - 22 = 864.
        let (x, y) = place((0.0, 0.0), (1512.0, 982.0), 74.0);
        assert_eq!((x, y + WINDOW_HEIGHT / 2.0), (476.0, 864.0));
        // On another display, over a taskbar taller than the usual gap.
        let (x, y) = place((-1920.0, -200.0), (1920.0, 1080.0), 120.0);
        assert_eq!((x, y + WINDOW_HEIGHT / 2.0), (-1240.0, 730.0));
    }

    #[test]
    fn the_window_has_room_for_the_way_up() {
        assert!(PILL.contains(&format!("window of {PILL_WIDTH} × {WINDOW_HEIGHT}")));
        // From the middle to the lowest pixel of the pill and its shadow.
        let lowest = css("calc(-50% + ") + css("\n  height: ") / 2.0 + 7.0;
        assert!(lowest <= WINDOW_HEIGHT / 2.0, "{lowest}");
    }
}
