//! `invite_open`: the user's invitation, opened in their own mail or messages
//! app. The link is made in `keebye_core::invite`; nothing is sent from here.

use keebye_core::invite::{self, Channel, InviteError};

const DASHBOARD_ONLY: &str = "Invitations open from the Keebye window only.";
/// Windows cuts a link that starts an app after about 2,000 signs, and half an
/// invitation is worse than none. The Mac takes far longer ones.
const LONGEST: usize = if cfg!(windows) { 2_000 } else { 12_000 };

fn link_for(caller: &str, channel: &str, text: &str, mac: bool) -> Result<String, String> {
    crate::windows::only_from(caller, crate::windows::SETTINGS, DASHBOARD_ONLY)?;
    let channel = Channel::parse(channel).ok_or("Keebye does not know this app.")?;
    if channel == Channel::Messages && !mac {
        return Err("Messages opens on a Mac only. Copy the message instead.".into());
    }
    invite::link(channel, text, LONGEST).map_err(|error| {
        match error {
            InviteError::Empty => "Write a message first.",
            InviteError::TooLong => {
                "The message is too long to hand over. Copy it and paste it there."
            }
        }
        .into()
    })
}

#[tauri::command]
pub fn invite_open(
    app: tauri::AppHandle,
    webview: tauri::Webview,
    channel: String,
    text: String,
) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    let link = link_for(webview.label(), &channel, &text, cfg!(target_os = "macos"))?;
    // The system error can hold the link, and the link holds the message.
    app.opener()
        .open_url(link, None::<&str>)
        .map_err(|_| "Could not open the app. Copy the message instead.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_settings_window_opens_an_invitation() {
        assert!(link_for("settings", "mail", "Try it", true)
            .unwrap()
            .starts_with("mailto:?"));
        for caller in ["onboarding", "pill", "history", "login", "terminals", ""] {
            assert_eq!(
                link_for(caller, "mail", "Try it", true),
                Err(DASHBOARD_ONLY.into())
            );
        }
    }

    #[test]
    fn a_refusal_says_what_to_do_instead() {
        let refusal = |channel, text, mac| link_for("settings", channel, text, mac).unwrap_err();
        assert!(refusal("messages", "Try it", false).contains("Copy the message"));
        assert!(refusal("mail", " ", true).contains("Write a message"));
        let long = refusal("mail", &"long ".repeat(9_000), true);
        assert!(long.contains("Copy it") && !long.contains("long long"));
        assert!(link_for("settings", "file", "Try it", true).is_err());
    }
}
