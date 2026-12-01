//! Pure decision layer for text insertion.
//!
//! Given the frontmost app and the secure-input state (gathered natively in
//! `src-tauri`), decide *how* to insert a transcript without touching any
//! system state here. The native orchestrator (`injector.rs`) executes the
//! returned [`InjectPlan`]. Keeping the decision pure makes every rule
//! unit-testable and free of platform glue.

/// Snapshot of the insertion target: what app is frontmost and whether the
/// context is secure (password field / secure keyboard entry).
#[derive(Debug, Clone, PartialEq)]
pub struct FocusInfo {
    /// Bundle id of the frontmost application, when known.
    pub bundle_id: Option<String>,
    /// `IsSecureEventInputEnabled()` — some app has locked the event stream.
    pub secure_input_active: bool,
    /// The focused UI element is an `AXSecureTextField` (password field).
    pub secure_field_focused: bool,
    /// App holding secure input (from the window-server session dict), when
    /// resolvable. A hint used only to name the culprit in the refusal reason.
    pub culprit: Option<String>,
}

/// How the orchestrator should insert the transcript.
#[derive(Debug, Clone, PartialEq)]
pub enum InjectPlan {
    /// Empty/whitespace text: silent no-op. No clipboard write.
    Skip,
    /// Secure context: refuse. No clipboard write. `reason` names the culprit
    /// app when known.
    Refuse { reason: String },
    /// Paste the whole transcript in one shot.
    PasteWhole,
    /// CLI-safe chunked paste for terminals (some drop large single pastes).
    PasteChunked { max_chunk: usize },
}

/// A terminal emulator Keebye recognises: its id and the name people know.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalApp {
    /// macOS bundle id, or Windows process exe name (see
    /// `focus::frontmost_bundle_id`, which returns an exe name like
    /// `"WindowsTerminal.exe"` on Windows).
    pub id: &'static str,
    pub name: &'static str,
    /// Whether `id` is a Windows exe name rather than a macOS bundle id.
    pub windows: bool,
}

/// Terminal emulators: they get chunked pasting, and terminal mode reads what
/// runs in them. The one list both decisions, and the "Works with" panel,
/// are made from.
pub const TERMINAL_APPS: &[TerminalApp] = &[
    // macOS bundle ids.
    TerminalApp {
        id: "com.apple.Terminal",
        name: "Terminal",
        windows: false,
    },
    TerminalApp {
        id: "com.googlecode.iterm2",
        name: "iTerm2",
        windows: false,
    },
    TerminalApp {
        id: "dev.warp.Warp",
        name: "Warp",
        windows: false,
    },
    TerminalApp {
        id: "com.github.wez.wezterm",
        name: "WezTerm",
        windows: false,
    },
    TerminalApp {
        id: "net.kovidgoyal.kitty",
        name: "kitty",
        windows: false,
    },
    TerminalApp {
        id: "com.mitchellh.ghostty",
        name: "Ghostty",
        windows: false,
    },
    TerminalApp {
        id: "org.alacritty",
        name: "Alacritty",
        windows: false,
    },
    // Windows process exe names.
    TerminalApp {
        id: "WindowsTerminal.exe",
        name: "Windows Terminal",
        windows: true,
    },
    TerminalApp {
        id: "cmd.exe",
        name: "Command Prompt",
        windows: true,
    },
    TerminalApp {
        id: "powershell.exe",
        name: "Windows PowerShell",
        windows: true,
    },
    TerminalApp {
        id: "pwsh.exe",
        name: "PowerShell",
        windows: true,
    },
];

/// Whether `bundle_id` (macOS bundle id / Windows exe name) is a terminal
/// emulator.
pub fn is_terminal(bundle_id: &str) -> bool {
    TERMINAL_APPS.iter().any(|t| t.id == bundle_id)
}

/// The names of the terminal apps recognised on one platform, in list order.
pub fn terminal_names(windows: bool) -> Vec<&'static str> {
    TERMINAL_APPS
        .iter()
        .filter(|t| t.windows == windows)
        .map(|t| t.name)
        .collect()
}

/// Max bytes per paste chunk for terminals.
const TERMINAL_MAX_CHUNK: usize = 2000;

/// Decide how to insert `text` into `target`. Pure; see module docs.
pub fn plan_injection(target: &FocusInfo, text: &str) -> InjectPlan {
    if text.trim().is_empty() {
        return InjectPlan::Skip;
    }

    if target.secure_input_active || target.secure_field_focused {
        let reason = match &target.culprit {
            Some(app) => format!("Secure input is active ({app}) — dictation is blocked"),
            None => "A password field is focused — dictation is blocked".to_string(),
        };
        return InjectPlan::Refuse { reason };
    }

    let is_terminal = target.bundle_id.as_deref().is_some_and(is_terminal);
    if is_terminal {
        return InjectPlan::PasteChunked {
            max_chunk: TERMINAL_MAX_CHUNK,
        };
    }

    InjectPlan::PasteWhole
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_listed_terminal_is_recognised_and_named_per_platform() {
        for t in TERMINAL_APPS {
            assert!(is_terminal(t.id), "{}", t.id);
            assert!(!t.name.is_empty());
        }
        let mac = terminal_names(false);
        assert!(mac.contains(&"iTerm2") && mac.contains(&"Ghostty"));
        assert!(!mac.contains(&"Windows Terminal"));
        assert!(terminal_names(true).contains(&"Windows Terminal"));
        assert!(!is_terminal("com.apple.TextEdit"));
    }

    fn focus(bundle_id: &str) -> FocusInfo {
        FocusInfo {
            bundle_id: Some(bundle_id.to_string()),
            secure_input_active: false,
            secure_field_focused: false,
            culprit: None,
        }
    }

    #[test]
    fn empty_or_whitespace_text_skips() {
        assert_eq!(
            plan_injection(&focus("com.apple.TextEdit"), ""),
            InjectPlan::Skip
        );
        assert_eq!(
            plan_injection(&focus("com.apple.TextEdit"), "   \n\t "),
            InjectPlan::Skip
        );
    }

    #[test]
    fn secure_input_refuses_and_names_culprit() {
        let target = FocusInfo {
            bundle_id: Some("com.apple.TextEdit".to_string()),
            secure_input_active: true,
            secure_field_focused: false,
            culprit: Some("Terminal".to_string()),
        };
        match plan_injection(&target, "hello") {
            InjectPlan::Refuse { reason } => assert!(
                reason.contains("Terminal"),
                "reason should name culprit, got: {reason}"
            ),
            other => panic!("expected Refuse, got {other:?}"),
        }
    }

    #[test]
    fn secure_field_refuses_without_culprit() {
        let target = FocusInfo {
            bundle_id: Some("com.apple.Safari".to_string()),
            secure_input_active: false,
            secure_field_focused: true,
            culprit: None,
        };
        match plan_injection(&target, "hunter2") {
            InjectPlan::Refuse { reason } => {
                assert!(reason.contains("password field"), "got: {reason}")
            }
            other => panic!("expected Refuse, got {other:?}"),
        }
    }

    #[test]
    fn terminal_bundle_pastes_chunked() {
        assert_eq!(
            plan_injection(&focus("com.googlecode.iterm2"), "ls -la"),
            InjectPlan::PasteChunked { max_chunk: 2000 }
        );
    }

    #[test]
    fn normal_app_pastes_whole() {
        assert_eq!(
            plan_injection(&focus("com.apple.TextEdit"), "the quick brown fox"),
            InjectPlan::PasteWhole
        );
    }
}
