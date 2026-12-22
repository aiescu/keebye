//! Translation can change a number, a name or even the intent of a reply. So
//! can a start that had to wait for its microphone, if the first words are
//! missing. Keep a draft with its original question until the user approves
//! the text.
//! An open review holds its question like a recording does. The existing
//! timeout, account and disconnect paths own the draft's lifetime.

use super::{Desk, Ending, Outcome, QuestionId};
use crate::app_state::{AppState, Recognition};
use serde::{Deserialize, Serialize};

pub(super) const EVENT: &str = "ask-review-changed";
const SETTINGS_ONLY: &str = "Only the Keebye dashboard can review a reply";

pub(super) struct Review {
    draft: Draft,
    history: Option<Recognition>,
}

#[derive(Clone, Serialize)]
pub(crate) struct Draft {
    id: String,
    text: String,
    /// Why it waits, so the editor can say what to check.
    translated: bool,
    start_in_doubt: bool,
}

impl Draft {
    /// The draft of a reply the user has to approve first, or `None` if the
    /// reply is whole and in their own words and can go out as it is.
    pub(crate) fn needed(text: &str, translated: bool, start_in_doubt: bool) -> Option<Self> {
        (translated || start_in_doubt).then(|| Self {
            id: uuid::Uuid::new_v4().to_string(),
            text: text.to_owned(),
            translated,
            start_in_doubt,
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Action {
    Send,
    Retry,
    Dismiss,
}

impl Desk {
    pub(crate) fn stage_review(
        &self,
        id: QuestionId,
        draft: Draft,
        history: Option<Recognition>,
        active: impl FnOnce() -> bool,
    ) -> bool {
        let mut state = self.current();
        let Some(waiting) = state.slot.get_mut(id) else {
            return false;
        };
        if waiting.review.is_some() || waiting.reply.is_closed() || !active() {
            return false;
        }
        waiting.review = Some(Review { draft, history });
        state.slot.review(id, true);
        // Further dictation (including edits in the editor) goes to the cursor.
        state.slot.set_visible(id, false, self.now_ms());
        self.host.review_changed(true);
        true
    }

    fn review(&self) -> Option<Draft> {
        Some(self.current().slot.peek()?.review.as_ref()?.draft.clone())
    }

    pub(crate) fn cancel_review(&self) {
        let mut state = self.state();
        if state.slot.peek().is_some_and(|q| q.review.is_some()) {
            self.finish_locked(&mut state, Some(Outcome::TurnedOff), Ending::Withdrawn);
        }
    }

    fn resolve_review(
        &self,
        id: &str,
        action: Action,
        text: Option<&str>,
        save: impl FnOnce(Recognition, &str),
    ) -> Result<bool, String> {
        let mut state = self.current();
        let Some(question) = state.slot.pending() else {
            return Ok(false);
        };
        let Some(waiting) = state.slot.get_mut(question) else {
            return Ok(false);
        };
        let Some(review) = waiting.review.as_mut().filter(|r| r.draft.id == id) else {
            return Ok(false);
        };
        match action {
            Action::Retry => {
                waiting.review = None;
                state.slot.review(question, false);
                self.host.review_changed(false);
                Ok(true)
            }
            Action::Dismiss => {
                Ok(self.finish_locked(&mut state, Some(Outcome::Dismissed), Ending::Dismissed))
            }
            Action::Send => {
                let text = text.unwrap_or_default();
                if text.trim().is_empty() || text.contains('\0') {
                    return Err("Enter a reply using plain text.".into());
                }
                if text.len() > keebye_core::ask::MAX_BODY_BYTES {
                    return Err("Shorten the reply to 16 KB or less.".into());
                }
                let text = text.trim();
                let history = review.history.take();
                let sent = self.finish_locked(
                    &mut state,
                    Some(Outcome::Answered(text.to_owned())),
                    Ending::Answered,
                );
                drop(state);
                if sent {
                    if let Some(source) = history {
                        save(source, text);
                    }
                }
                Ok(sent)
            }
        }
    }
}

#[tauri::command]
pub(crate) fn ask_review(
    webview: tauri::Webview,
    state: tauri::State<'_, AppState>,
) -> Result<Option<Draft>, String> {
    crate::windows::only_from(webview.label(), crate::windows::SETTINGS, SETTINGS_ONLY)?;
    Ok(state.ask_desk().review())
}

#[tauri::command]
pub(crate) fn ask_resolve_review(
    webview: tauri::Webview,
    state: tauri::State<'_, AppState>,
    id: String,
    action: Action,
    text: Option<String>,
) -> Result<bool, String> {
    crate::windows::only_from(webview.label(), crate::windows::SETTINGS, SETTINGS_ONLY)?;
    let _guard = state
        .admission
        .reserve_update()
        .ok_or("Finish dictating first.")?;
    state
        .ask_desk()
        .resolve_review(&id, action, text.as_deref(), |source, text| {
            state.save_reviewed_answer(source, text)
        })
}

#[cfg(test)]
mod tests;
