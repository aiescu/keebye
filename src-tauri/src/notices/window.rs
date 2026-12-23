//! The window of the notice. It is of the pill's kind: over the other apps, on
//! every Space, and never with the focus. It is made with the first notice and
//! stays, empty and out of the way of every click.

use tauri::{AppHandle, Manager, WebviewWindow};

use super::place::{Display, SIZE};
use crate::overlay::{float, Floating};
use crate::windows::NOTICE;

/// Puts the window where the next card belongs. Only on the main thread.
pub(super) fn make_ready(app: &AppHandle) -> tauri::Result<()> {
    let display = front_display(app).or_else(|| primary(app));
    if let Some(window) = app.get_webview_window(NOTICE) {
        return match display {
            Some(display) => put(&window, &display),
            None => Ok(()),
        };
    }
    let position = display.map_or((0.0, 0.0), |display| {
        let (x, y) = display.place();
        (x / display.scale, y / display.scale)
    });
    float(
        app,
        &Floating {
            label: NOTICE,
            url: "notice.html",
            position,
            size: SIZE,
        },
    )?;
    // Only a Mac places a new window exactly.
    #[cfg(windows)]
    if let (Some(window), Some(display)) = (app.get_webview_window(NOTICE), display) {
        put(&window, &display)?;
    }
    Ok(())
}

/// Whether the pointer is over this part of the window. `None` if nobody can
/// tell.
pub(super) fn pointed(app: &AppHandle, area: crate::ask::Area) -> Option<bool> {
    let window = app.get_webview_window(NOTICE)?;
    let cursor = app.cursor_position().ok()?;
    let (at, size) = (window.outer_position().ok()?, window.outer_size().ok()?);
    let frame = (
        (f64::from(at.x), f64::from(at.y)),
        (f64::from(size.width), f64::from(size.height)),
    );
    Some(crate::ask::over_card((cursor.x, cursor.y), frame, area))
}

pub(super) fn take_clicks(app: &AppHandle, on: bool) {
    if let Some(window) = app.get_webview_window(NOTICE) {
        let _ = window.set_ignore_cursor_events(!on);
    }
}

#[cfg(target_os = "macos")]
fn put(window: &WebviewWindow, display: &Display) -> tauri::Result<()> {
    let (x, y) = display.place();
    window.set_position(tauri::LogicalPosition { x, y })
}

/// Windows gives a window another size when it comes to a display with another
/// scale, so the second turn puts that right.
#[cfg(not(target_os = "macos"))]
fn put(window: &WebviewWindow, display: &Display) -> tauri::Result<()> {
    let ((x, y), (width, height)) = (display.place(), SIZE);
    for _ in 0..2 {
        window.set_position(tauri::PhysicalPosition { x, y })?;
        window.set_size(tauri::PhysicalSize {
            width: width * display.scale,
            height: height * display.scale,
        })?;
    }
    Ok(())
}

/// The screen with the window that has the keyboard, in any app.
#[cfg(target_os = "macos")]
fn front_display(_app: &AppHandle) -> Option<Display> {
    use objc2_app_kit::NSScreen;

    let main = objc2::MainThreadMarker::new()?;
    let screen = NSScreen::mainScreen(main)?;
    let (front, free) = (screen.frame(), screen.visibleFrame());
    // A Mac counts from the bottom of the first screen, windows are placed from
    // its top.
    let first = NSScreen::screens(main).firstObject()?.frame();
    let top = first.size.height - (front.origin.y + front.size.height);
    Some(Display {
        origin: (front.origin.x, top),
        size: (front.size.width, front.size.height),
        scale: 1.0,
        reserved: free.origin.y - front.origin.y,
    })
}

/// The display with the middle of the window in front.
#[cfg(windows)]
fn front_display(app: &AppHandle) -> Option<Display> {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowRect};

    let mut frame = RECT::default();
    // SAFETY: user32 checks the handle. The out pointer lives throughout the call.
    unsafe { GetWindowRect(GetForegroundWindow(), &mut frame) }.ok()?;
    let middle = |from: i32, to: i32| (f64::from(from) + f64::from(to)) / 2.0;
    let (x, y) = (
        middle(frame.left, frame.right),
        middle(frame.top, frame.bottom),
    );
    let monitor = app.monitor_from_point(x, y).ok()??;
    Some(whole(&monitor, monitor.scale_factor()))
}

#[cfg(not(any(target_os = "macos", windows)))]
fn front_display(_app: &AppHandle) -> Option<Display> {
    None
}

fn primary(app: &AppHandle) -> Option<Display> {
    let monitor = app.primary_monitor().ok()??;
    let points = if cfg!(target_os = "macos") {
        1.0
    } else {
        monitor.scale_factor()
    };
    Some(whole(&monitor, points))
}

/// `monitor` with `scale` units for each logical point.
fn whole(monitor: &tauri::Monitor, scale: f64) -> Display {
    let unit = monitor.scale_factor() / scale;
    let (at, size) = (monitor.position(), monitor.size());
    Display {
        origin: (f64::from(at.x) / unit, f64::from(at.y) / unit),
        size: (f64::from(size.width) / unit, f64::from(size.height) / unit),
        scale,
        reserved: crate::overlay::reserved(monitor),
    }
}
