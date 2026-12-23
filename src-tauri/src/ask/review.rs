//! Translation can change a number, a name or even the intent of a reply. So
//! can a start that had to wait for its microphone: what was said meanwhile is
//! missing, and that is not always noticed. Keep a draft with its original
//! question until the user approves the text.
//! A review holds its question like a recording does, also after the user
//! discards the draft to record again. The existing timeout, account and
//! disconnect paths own the draft's lifetime.

use super::{Desk, Ending, Outcome, QuestionId};
use crate::app_state::{AppState, Recognition};
use keebye_core::session::Start;
use serde::{Deserialize, Serialize};

pub(super) const EVENT: &str = "ask-review-changed";
const SETTINGS_ONLY: &str = "Only the Keebye dashboard can review a reply";

pub struct Review {
    draft: Draft,
    history: Option<Recognition>,
}

impl Review {
    /// The question ended before the draft was approved, so nothing was sent.
    /// `save` keeps the words in history, if it was on for the recording and
    /// still is. Returns what the user is told.
    pub(crate) fn orphaned(
        self,
        history_now: bool,
        save: impl FnOnce(Recognition, &str) -> bool,
    ) -> &'static str {
        let Self { draft, history } = self;
        keebye_core::ask::orphaned(history.is_some(), history_now, || {
            history.is_some_and(|source| save(source, &draft.text))
        })
    }
}

#[derive(Clone, Serialize)]
pub(crate) struct Draft {
    id: String,
    text: String,
    /// Why it waits, so the editor can say what to check. If neither is set,
    /// the start had to wait and nothing seems to be missing.
    translated: bool,
    start_in_doubt: bool,
}

impl Draft {
    /// The draft of a reply the user has to approve first, or `None` if the
    /// reply is whole and in their own words and can go out as it is.
    pub(crate) fn needed(text: &str, translated: bool, start: Start) -> Option<Self> {
        (translated || start != Start::Whole).then(|| Self {
            id: uuid::Uuid::new_v4().to_string(),
            text: text.to_owned(),
            translated,
            start_in_doubt: start == Start::InDoubt,
        })
    }

    /// What the pill says once it waits.
    pub(crate) fn confirmation(&self) -> &'static str {
        match (self.translated, self.start_in_doubt) {
            (true, _) => "Review your English reply in Keebye",
            (false, true) => "Review your reply in Keebye",
            (false, false) => "Check your reply in Keebye before it is sent",
        }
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
    /// Keep `draft` with its question. If that has ended, both come back.
    pub(crate) fn stage_review(
        &self,
        id: QuestionId,
        draft: Draft,
        history: Option<Recognition>,
        active: impl FnOnce() -> bool,
    ) -> Result<(), Review> {
        let review = Review { draft, history };
        let mut state = self.current();
        let Some(waiting) = state.slot.get_mut(id) else {
            return Err(review);
        };
        if waiting.review.is_some() || waiting.reply.is_closed() || !active() {
            return Err(review);
        }
        waiting.review = Some(review);
        state.slot.review(id);
        // Further dictation (including edits in the editor) goes to the cursor.
        state.slot.set_visible(id, false, self.now_ms());
        self.host.takes_dictation(false);
        self.host.review_changed(true);
        Ok(())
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

    /// Keebye is about to quit. The user did not decide against the reply, so
    /// its words are kept as after any question that ends first.
    pub(crate) fn keep_review(&self) {
        let mut state = self.current();
        let Some(id) = state.slot.pending() else {
            return;
        };
        let Some(review) = state.slot.get_mut(id).and_then(|q| q.review.take()) else {
            return;
        };
        self.finish_locked(&mut state, Some(Outcome::TurnedOff), Ending::Withdrawn);
        drop(state);
        self.host.unsent(review);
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
