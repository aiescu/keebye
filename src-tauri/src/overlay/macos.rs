//! Non-activating floating pill overlay.
//!
//! A tiny (~220x44) transparent, borderless panel pinned near the bottom-center
//! of the primary screen. It is an [`NSPanel`] (via `tauri-nspanel`) configured
//! `nonactivating` + `no_activate` + `can_become_key_window: false`, so it
//! **never** steals focus from whatever app the user is dictating into — the one
//! non-negotiable property of this overlay.
//!
//! ## Visibility model
//!
//! The panel is ordered in **once** at launch and then left alone. It shows
//! nothing because its background is transparent and the pill DOM starts at
//! `opacity: 0` (see `src/pill.css`), so there is no launch flash. All actual
//! show/hide is driven by the pill's own JS reacting to the `pill-state` /
//! `audio-level` / error events (see `src/pill.ts`) via CSS fades. All it asks of
//! Rust is the place, before the pill rises (`super::pill_rises`). The panel is
//! also click-through (`set_ignore_cursor_events`) so it can float over other
//! apps without swallowing clicks.
//!
//! ## Non-activation gotcha
//!
//! The nonactivating style is set **at creation** (style mask + `no_activate`),
//! never toggled afterward — toggling it on a live panel does not reliably take
//! effect. We also do **not** use `tauri-plugin-window-state` here; it is known
//! to panic when combined with nspanel.

// `Manager` is required in scope for the `tauri_panel!` macro expansion
// (it calls `app_handle()` on the window).
use tauri::{AppHandle, LogicalPosition, LogicalSize, Manager, Position, Size, WebviewUrl};
use tauri_nspanel::{tauri_panel, CollectionBehavior, PanelBuilder, PanelLevel, StyleMask};

use super::Floating;
use crate::windows::links::stay_home;

// Panel subclass: a floating panel that can never become the key/main window,
// so it cannot take keyboard focus from the dictation target.
tauri_panel! {
    panel!(PillPanel {
        config: {
            can_become_key_window: false,
            can_become_main_window: false,
            is_floating_panel: true
        }
    })
}

/// Create a panel and leave it ordered-in but visually empty. Returns once the
/// panel exists; its JS takes over from there.
pub(crate) fn float(app: &AppHandle, floating: &Floating) -> tauri::Result<()> {
    let ((x, y), (width, height)) = (floating.position, floating.size);
    let handle = app.clone();
    let panel = PanelBuilder::<_, PillPanel>::new(app, floating.label)
        .url(WebviewUrl::App(floating.url.into()))
        .position(Position::Logical(LogicalPosition { x, y }))
        .size(Size::Logical(LogicalSize { width, height }))
        .level(PanelLevel::Floating)
        .has_shadow(false)
        .collection_behavior(CollectionBehavior::new().can_join_all_spaces().stationary())
        .hides_on_deactivate(false)
        .with_window(move |w| {
            stay_home(&handle, w)
                .title("Keebye")
                .decorations(false)
                .transparent(true)
                .background_color(tauri::window::Color(0, 0, 0, 0))
        })
        // Borderless + nonactivating, set at creation (see module docs).
        .style_mask(StyleMask::empty().borderless().nonactivating_panel())
        // Belt-and-suspenders against focus theft on creation.
        .no_activate(true)
        .build()?;

    // Passive status indicator: never intercept mouse events meant for the app
    // underneath.
    if let Some(window) = panel.to_window() {
        let _ = window.set_ignore_cursor_events(true);
    }

    // Order in without making key/activating. Invisible (transparent bg + the
    // page starts empty), so no flash and no focus change.
    panel.order_front_regardless();

    Ok(())
}
