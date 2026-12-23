//! Local-LLM "polish" stage: an optional, on-device transcript cleanup pass
//! backed by llama.cpp (Qwen3-1.7B, Metal). Selected via the `polish_mode`
//! setting (`"local_llm"`). Any failure — model not loaded yet, inference
//! error, over-deadline, or an output the validation rejects — falls back to
//! the rule-based [`keebye_core::cleanup`] pass, so polish never blocks, drops,
//! or corrupts the paste. See `docs/local-cleanup.md`.

use std::sync::atomic::{AtomicU8, Ordering};

pub mod llm;

pub use llm::LocalLlmPolisher;

/// Where the resident polish model is in its lifecycle, for the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolishState {
    /// Not loaded (local AI cleanup off, not Pro, or no model on disk).
    Off,
    /// Loading the weights and warming up; dictations use rule-based cleanup.
    Loading,
    /// Loaded and warm; dictations are cleaned by the model.
    Ready,
    /// The load failed; dictations use rule-based cleanup until retry.
    Failed,
    /// This processor cannot run the model; dictations use rule-based cleanup.
    Unsupported,
}

impl PolishState {
    /// Stable string for the frontend (`"off" | "loading" | "ready" | "failed" |
    /// "unsupported"`).
    pub fn as_str(self) -> &'static str {
        match self {
            PolishState::Off => "off",
            PolishState::Loading => "loading",
            PolishState::Ready => "ready",
            PolishState::Failed => "failed",
            PolishState::Unsupported => "unsupported",
        }
    }
}

static STATE: AtomicU8 = AtomicU8::new(0);

pub(crate) fn set_state(state: PolishState) {
    STATE.store(state as u8, Ordering::Release);
}

/// The current polish-model state (one resident model per process).
pub fn state() -> PolishState {
    if !llm::processor_supported() {
        return PolishState::Unsupported;
    }
    match STATE.load(Ordering::Acquire) {
        1 => PolishState::Loading,
        2 => PolishState::Ready,
        3 => PolishState::Failed,
        _ => PolishState::Off,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_round_trips() {
        for s in [
            PolishState::Loading,
            PolishState::Ready,
            PolishState::Failed,
            PolishState::Off,
        ] {
            set_state(s);
            assert_eq!(state(), s);
        }
        assert_eq!(PolishState::Ready.as_str(), "ready");
    }
}
