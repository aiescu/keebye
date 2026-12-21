//! A single directory sheet attached to the invoking settings window.
use super::{Selection, INVALID, UNAVAILABLE};
use block2::RcBlock;
use objc2::MainThreadMarker;
use objc2_app_kit::{NSModalResponseCancel, NSModalResponseOK, NSOpenPanel, NSWindow};
use objc2_foundation::NSString;
use std::cell::RefCell;

/// # Safety
/// The caller must pass the live NSWindow from the initiating Tauri
/// window on the main thread. The raw pointer is borrowed only here.
pub(crate) unsafe fn begin(owner: *mut std::ffi::c_void, finish: impl FnOnce(Selection) + 'static) {
    let Some(mtm) = MainThreadMarker::new() else {
        return finish(Err(UNAVAILABLE.into()));
    };
    // SAFETY: the owner is borrowed from the current settings window.
    let Some(window) = (unsafe { owner.cast::<NSWindow>().as_ref() }) else {
        return finish(Err(UNAVAILABLE.into()));
    };
    if window.attachedSheet().is_some() {
        return finish(Err(
            "Close the current sheet before choosing a project.".into()
        ));
    }
    let panel = NSOpenPanel::openPanel(mtm);
    panel.setPrompt(Some(&NSString::from_str("Choose project")));
    panel.setMessage(Some(&NSString::from_str(
        "Choose the root folder of a local Git repository or worktree.",
    )));
    panel.setCanChooseDirectories(true);
    panel.setCanChooseFiles(false);
    panel.setCanCreateDirectories(false);
    panel.setAllowsMultipleSelection(false);
    panel.setResolvesAliases(false);
    let completion = RefCell::new(Some((panel.clone(), finish)));
    let handler = RcBlock::new(move |response: isize| {
        let Some((panel, finish)) = completion.take() else {
            return;
        };
        if response == NSModalResponseCancel {
            return finish(Ok(None));
        }
        if response != NSModalResponseOK {
            return finish(Err(UNAVAILABLE.into()));
        }
        let selected = panel
            .URL()
            .filter(|url| url.isFileURL())
            .filter(|url| {
                url.host().is_none_or(|host| {
                    host.is_empty() || host.to_string().eq_ignore_ascii_case("localhost")
                })
            })
            .and_then(|url| url.to_file_path());
        finish(selected.map(Some).ok_or_else(|| INVALID.into()));
    });
    panel.beginSheetModalForWindow_completionHandler(window, &handler);
}
