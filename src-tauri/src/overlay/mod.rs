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
//! and the other events (see `src/pill.ts`), so there is no launch flash. Before
//! the pill rises the page has the window put in its place, since the displays
//! can have changed ([`pill_rises`]).

use tauri::{AppHandle, Manager};

use crate::windows::{only_from, PILL};

pub(crate) const PILL_WIDTH: f64 = 560.0;
/// The place of the pill, with the notices above it. Its window is taller.
pub(crate) const PILL_HEIGHT: f64 = 44.0;
/// What the window has below that place, for the way up. As much above it
/// keeps the pill in the middle.
const ROOM: f64 = 32.0;
pub(crate) const WINDOW_HEIGHT: f64 = PILL_HEIGHT + 2.0 * ROOM;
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
    let (Place { position, height }, _) = bottom_center(app, WINDOW_HEIGHT);
    float(
        app,
        &Floating {
            label: PILL,
            url: "pill.html",
            position,
            size: (PILL_WIDTH, height),
        },
    )
}

/// The pill comes up from nothing. Its window goes where it belongs on the
/// displays there are now. One that a question has made larger stays: the
/// question put it there and puts it back (`ask::set_pill_asking`).
#[tauri::command]
pub fn pill_rises(app: AppHandle, webview: tauri::Webview) -> Result<(), String> {
    only_from(webview.label(), PILL, "Only the pill can do this")?;
    if crate::ask::pill_is_enlarged() {
        return Ok(());
    }
    settle(&app, WINDOW_HEIGHT).map_err(|e| e.to_string())
}

/// Puts the pill's window in its place, `height` tall. Only on the main thread.
pub(crate) fn settle(app: &AppHandle, height: f64) -> tauri::Result<()> {
    let Some(window) = app.get_webview_window(PILL) else {
        return Ok(());
    };
    let (place, scale) = bottom_center(app, height);
    let ((x, y), width, height) = (place.position, PILL_WIDTH, place.height);
    // A Mac counts in points on all of its displays together.
    if cfg!(target_os = "macos") {
        window.set_size(tauri::LogicalSize::new(width, height))?;
        return window.set_position(tauri::LogicalPosition::new(x, y));
    }
    // Windows gives a window another size when it comes to a display with
    // another scale, so the second turn puts that right.
    for _ in 0..2 {
        window.set_position(tauri::PhysicalPosition::new(x * scale, y * scale))?;
        window.set_size(tauri::PhysicalSize::new(width * scale, height * scale))?;
    }
    Ok(())
}

/// Where the window stands on a screen, in logical points.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Place {
    /// Its top left corner.
    position: (f64, f64),
    height: f64,
}

/// The place on the primary monitor, with its scale, or a sensible fixed spot if
/// no monitor is found. Shared by both platform arms.
fn bottom_center(app: &AppHandle, height: f64) -> (Place, f64) {
    let Ok(Some(monitor)) = app.primary_monitor() else {
        let position = (600.0, 700.0);
        return (Place { position, height }, 1.0);
    };
    let scale = monitor.scale_factor();
    let (at, size) = (monitor.position(), monitor.size());
    let place = place(
        (f64::from(at.x) / scale, f64::from(at.y) / scale),
        (
            f64::from(size.width) / scale,
            f64::from(size.height) / scale,
        ),
        reserved(&monitor),
        height,
    );
    (place, scale)
}

/// The window on this screen, `height` tall with the pill in its middle. On a
/// short screen it ends at the top edge.
fn place(origin: (f64, f64), screen: (f64, f64), reserved: f64, height: f64) -> Place {
    let middle = screen.1 - above_bottom(reserved) - PILL_HEIGHT / 2.0;
    let height = height.min(2.0 * middle).max(WINDOW_HEIGHT);
    Place {
        position: (
            origin.0 + (screen.0 - PILL_WIDTH) / 2.0,
            origin.1 + middle - height / 2.0,
        ),
        height,
    }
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
        let middle = |at: Place| (at.position.0, at.position.1 + at.height / 2.0);
        // A question makes the window taller and leaves the pill where it is.
        for height in [WINDOW_HEIGHT, 640.0] {
            let at = place((0.0, 0.0), (1512.0, 982.0), 74.0, height);
            assert_eq!((middle(at), at.height), ((476.0, 864.0), height));
            // On another display, over a taskbar taller than the usual gap.
            let at = place((-1920.0, -200.0), (1920.0, 1080.0), 120.0, height);
            assert_eq!((middle(at), at.height), ((-1240.0, 730.0), height));
        }
    }

    #[test]
    fn a_taller_window_never_passes_the_top_of_a_short_screen() {
        // 1080 pixels at 300 %: the pill's middle is 242 points from the top.
        let at = place((0.0, 0.0), (640.0, 360.0), 0.0, 640.0);
        assert_eq!((at.position.1, at.height), (0.0, 484.0));
        // Nor does it get smaller than the pill needs.
        let at = place((0.0, 0.0), (640.0, 160.0), 0.0, 640.0);
        assert_eq!(at.height, WINDOW_HEIGHT);
    }

    #[test]
    fn the_window_has_room_for_the_way_up() {
        assert!(PILL.contains(&format!("window of {PILL_WIDTH} × {WINDOW_HEIGHT}")));
        // From the middle to the lowest pixel of the pill and its shadow.
        let lowest = css("calc(-50% + ") + css("\n  height: ") / 2.0 + 7.0;
        assert!(lowest <= WINDOW_HEIGHT / 2.0, "{lowest}");
    }
}
