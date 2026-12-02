//! Windows arm of the pill overlay: a non-activating, always-on-top,
//! transparent, click-through `WebviewWindow`.
//!
//! `focusable(false)` makes tao set `WS_EX_NOACTIVATE`, so the pill never takes
//! keyboard focus from the dictation target (the Windows analogue of the macOS
//! `nonactivating` NSPanel). Created hidden-but-present at launch; the pill JS
//! drives visibility from `opacity: 0` via CSS fades.

use tauri::{AppHandle, WebviewUrl, WebviewWindowBuilder};

use super::{bottom_center, PILL_HEIGHT, PILL_WIDTH};

/// Create the pill window during setup and leave it present but visually empty.
pub fn create(app: &AppHandle) -> tauri::Result<()> {
    let (x, y) = bottom_center(app);

    let window = WebviewWindowBuilder::new(app, "pill", WebviewUrl::App("pill.html".into()))
        .title("Keebye")
        .inner_size(PILL_WIDTH, PILL_HEIGHT)
        .position(x, y)
        .decorations(false)
        .transparent(true)
        .always_on_top(true)
        .skip_taskbar(true)
        // WS_EX_NOACTIVATE: the pill can never take focus from the dictation target.
        .focusable(false)
        .shadow(false)
        .resizable(false)
        .build()?;

    // Passive status indicator: never intercept clicks meant for the app beneath.
    // TODO(windows): verify click-through + transparency compositing on the VM.
    let _ = window.set_ignore_cursor_events(true);

    Ok(())
}
