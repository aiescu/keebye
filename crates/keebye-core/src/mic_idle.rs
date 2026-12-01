//! When the warm microphone is let go.
//!
//! The capture stream normally runs all the time so the first word of a
//! recording is never clipped (the pre-roll). While it runs, macOS shows the
//! microphone as in use. With `mic_idle_release` on, the audio thread drops
//! the stream once no recording has happened for [`IDLE_RELEASE_MS`] and
//! builds it again when the next recording starts; that recording may then
//! lose the first fraction of a second. This module holds the decision; the
//! audio thread only supplies the facts.

/// How long without a recording before the microphone is released: 5 minutes.
pub const IDLE_RELEASE_MS: u64 = 5 * 60 * 1000;

/// What the audio thread does with its stream this slice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Warmth {
    /// Leave things as they are (running, or released and staying so).
    Keep,
    /// Drop the running stream: it has been idle long enough.
    Release,
    /// Build the stream again: it was released and is wanted once more.
    Reopen,
}

/// The decision for one slice.
///
/// - `release_on`: the setting, read live.
/// - `released`: the stream was dropped on purpose by an earlier
///   [`Warmth::Release`] (a stream that is missing because building it
///   failed is not "released"; the hot-swap logic retries that one).
/// - `recording`: the gate is open or a recording is starting.
/// - `idle_ms`: time since the gate was last seen open (or the stream was
///   built, whichever is later).
pub fn warmth(release_on: bool, released: bool, recording: bool, idle_ms: u64) -> Warmth {
    if released {
        // Turning the setting off brings back the always-warm microphone at
        // once; a recording needs a stream whatever the setting says.
        if recording || !release_on {
            Warmth::Reopen
        } else {
            Warmth::Keep
        }
    } else if release_on && !recording && idle_ms >= IDLE_RELEASE_MS {
        Warmth::Release
    } else {
        Warmth::Keep
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_running_stream_is_released_only_after_five_idle_minutes() {
        assert_eq!(warmth(true, false, false, 0), Warmth::Keep);
        assert_eq!(
            warmth(true, false, false, IDLE_RELEASE_MS - 1),
            Warmth::Keep
        );
        assert_eq!(warmth(true, false, false, IDLE_RELEASE_MS), Warmth::Release);
        assert_eq!(
            warmth(true, false, false, IDLE_RELEASE_MS * 10),
            Warmth::Release
        );
    }

    #[test]
    fn a_recording_or_the_setting_off_keeps_the_microphone_warm() {
        assert_eq!(warmth(true, false, true, IDLE_RELEASE_MS * 2), Warmth::Keep);
        assert_eq!(
            warmth(false, false, false, IDLE_RELEASE_MS * 2),
            Warmth::Keep
        );
    }

    #[test]
    fn a_released_stream_comes_back_for_a_recording_or_the_setting_off() {
        assert_eq!(warmth(true, true, false, IDLE_RELEASE_MS), Warmth::Keep);
        assert_eq!(warmth(true, true, false, 0), Warmth::Keep);
        assert_eq!(warmth(true, true, true, 0), Warmth::Reopen);
        assert_eq!(warmth(false, true, false, 0), Warmth::Reopen);
        assert_eq!(warmth(false, true, true, 0), Warmth::Reopen);
    }
}
