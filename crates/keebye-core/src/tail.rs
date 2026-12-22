//! The microphone gate, and the short tail it keeps after the key comes up.
//!
//! The capture runs all the time; the gate decides which of it belongs to a
//! recording. It used to close the instant the key came up. People release
//! the key as they finish speaking, a little early as often as not, and the
//! audio reaching the capture is some tens of milliseconds behind the room,
//! so the end of the last word was regularly cut off.
//!
//! The gate now stays open for [`TAIL_MS`] after release *if the speaker was
//! still talking when the key came up*. Three things keep that from undoing
//! what closing at release was for (speech said after release, to someone
//! else, getting into the dictation while the worker is busy):
//!
//! - The tail is bounded by the clock, not by the worker. The capture itself
//!   stops accepting audio [`TAIL_MS`] after release, however long the worker
//!   takes to get to the stop command.
//! - A speaker who had already stopped gets no tail. If nothing voiced was
//!   heard in the [`QUIET_BEFORE_MS`] before release, the capture is cut back
//!   to where it stood at release ([`Plan::Now`]), so nothing said afterwards
//!   is in it. This is also the case where the last look ahead is already
//!   the answer, and it stays free: no wait, and no later sound to make that
//!   look stale.
//! - A cancel closes the gate at once.
//!
//! So release-to-text grows by at most [`TAIL_MS`], and only when the key
//! came up mid-word; time the worker was busy anyway counts towards it.
//!
//! Why 200 ms: a final syllable runs roughly 150 to 250 ms and the capture
//! lags the room by a few tens of milliseconds, so less than that leaves
//! word endings clipped; more is felt as lag on every dictation that ends
//! mid-word. [`QUIET_BEFORE_MS`] is 160 ms because the silent closure of a
//! "p", "t" or "k" lasts up to about 120 ms: a key released inside one must
//! still count as mid-word.
//!
//! "Voiced" is judged per capture chunk against the loudest chunk of the
//! recording so far, by [`segment::voiced`]: the same definition the look
//! ahead uses for "quiet after the look" ([`segment::quiet_after`]). The
//! gate's reference level (the loudest chunk) is never below the look's (the
//! 95th percentile frame), so a level the gate calls voiced is not one the
//! look calls quiet: a release cannot earn a tail on audio that also lets
//! the last look stand as the answer.
//!
//! **Tapping to stop.** Under the tap trigger the recording ends with a key
//! press, and a key press makes a sound. Judged like speech, that click
//! "voiced" the moment before release: a tail was kept, and the click sat
//! in the audio after the last look, which then had to be thrown away and
//! the whole recording transcribed again. So the tap tells the gate when
//! the stopping press went down ([`MicGate::stop_pressed`]). The question
//! then is whether the speaker was talking before that press, leaving out
//! the last [`CLICK_LEAD_MS`] (the finger landing on the key is heard a
//! little before the key reports it); and a speaker who had stopped gets the
//! capture cut back to that point ([`Plan::Back`]), so the click is not in
//! it. A press that turns into a shortcut is withdrawn ([`MicGate::chord`]),
//! and one held longer than [`STOP_TAP_MAX_MS`] is judged by its release
//! like a hold.
//!
//! The gate also carries one fact for the session that has nothing to do
//! with audio: whether the hotkey was used as a modifier for another key or
//! a mouse button during this recording ([`MicGate::chorded`]). The tap sets
//! it and the recorder reads it, and the gate is what those two share.
//!
//! [`MicGate`] is shared by three threads: the session worker opens and
//! closes it, the hotkey tap marks the release, and the capture callback
//! asks it whether to keep each chunk and tells it what it heard. Every
//! method is a few atomic operations, and time is passed in, so the whole
//! thing is tested here without a microphone or a clock. The voiced history
//! is two atomics written only by the capture; a reader that catches it
//! between the two is off by one 10 ms step at most.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering};

use crate::segment;

/// How long the capture goes on after the key comes up, when the speaker was
/// still talking.
pub const TAIL_MS: u64 = 200;
/// How recently before release something voiced must have been heard for the
/// speaker to count as still talking.
pub const QUIET_BEFORE_MS: u64 = 160;
/// How much of the audio just before a stopping tap is left out when asking
/// whether the speaker was still talking: the finger reaching the key.
pub const CLICK_LEAD_MS: u64 = 60;
/// The longest a stopping press may be held and still be judged at its
/// press. Longer, and the voiced history (640 ms) no longer reaches back to
/// it; the release is then judged like a hold's.
pub const STOP_TAP_MAX_MS: u64 = 400;
/// One step of the voiced history.
const BUCKET_MS: u64 = 10;
/// The capture's rate: 16 kHz.
const SAMPLES_PER_MS: usize = 16;

/// No release yet / no voiced chunk yet. Times are stored plus one so zero
/// can mean "none".
const NONE: u64 = 0;
/// The capture has not run since the release.
const NO_MARK: usize = usize::MAX;

/// What to do with the capture when the stop command is handled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plan {
    /// Take the capture now. `Some(n)` keeps only its first `n` samples: the
    /// speaker had stopped before release, and what came after is dropped.
    Now(Option<usize>),
    /// Take the whole capture after this many milliseconds: the rest of the
    /// tail. Zero when the tail has already gone by.
    After(u64),
    /// Take the capture now and drop the end of it: the speaker had stopped
    /// before the tap that ended the recording. `end` is where the capture
    /// stood at release (`None`: where it stands now) and `ms` how much
    /// audio before that to drop, back to just before the stopping press.
    Back { end: Option<usize>, ms: u64 },
}

impl Plan {
    /// How many of the `captured` samples taken under this plan to keep.
    pub fn keep(self, captured: usize) -> usize {
        match self {
            Plan::After(_) | Plan::Now(None) => captured,
            Plan::Now(Some(end)) => end.min(captured),
            Plan::Back { end, ms } => end
                .unwrap_or(captured)
                .min(captured)
                .saturating_sub(ms as usize * SAMPLES_PER_MS),
        }
    }
}

// The tap can end an armed gesture while the worker is checking the device.
// A missed gesture must not contribute pre-roll to the next recording.
const ARMED: u8 = 0;
const OPEN: u8 = 1;
const CLOSED: u8 = 2;
const MISSED: u8 = 3;
// No capture (even idle pre-roll) until an authorized keypress.
const SUSPENDED: u8 = 4;

/// The gate between the always-running capture and a recording.
#[derive(Debug)]
pub struct MicGate {
    phase: AtomicU8,
    /// The callback may only reuse input from this generation.
    input_epoch: AtomicU64,
    /// When the key came up, plus one; [`NONE`] while it is down.
    released: AtomicU64,
    /// Samples in the recording when the capture first ran after release.
    mark: AtomicUsize,
    /// Level of the loudest chunk of this recording, as `f32` bits.
    peak: AtomicU32,
    /// When a voiced chunk was last heard before release, plus one.
    voiced: AtomicU64,
    /// Which of the 64 steps of [`BUCKET_MS`] up to the last voiced chunk
    /// were voiced; bit 0 is the step in `voiced_step`.
    voiced_bits: AtomicU64,
    /// The step of the last voiced chunk, plus one.
    voiced_step: AtomicU64,
    /// When the press that may end a tap recording went down, plus one.
    stop_press: AtomicU64,
    /// The hotkey was used as a modifier during this recording.
    chorded: AtomicBool,
}

impl Default for MicGate {
    fn default() -> Self {
        Self::new()
    }
}

impl MicGate {
    /// A gate ready for its first open. Subsequent gestures call [`Self::begin`].
    pub fn new() -> Self {
        MicGate {
            phase: AtomicU8::new(ARMED),
            input_epoch: AtomicU64::new(0),
            released: AtomicU64::new(NONE),
            mark: AtomicUsize::new(NO_MARK),
            peak: AtomicU32::new(0f32.to_bits()),
            voiced: AtomicU64::new(NONE),
            voiced_bits: AtomicU64::new(0),
            voiced_step: AtomicU64::new(NONE),
            stop_press: AtomicU64::new(NONE),
            chorded: AtomicBool::new(false),
        }
    }

    /// The hotkey went down to start a recording. Called by the tap, which
    /// is also what reports a chord, so the two cannot arrive out of order
    /// however long the worker takes to open the gate.
    pub fn begin(&self) {
        self.arm(false);
    }

    /// Start a gesture whose audio must exclude everything buffered before
    /// the key press. The capture can still retain speech during mic setup.
    pub fn begin_fresh(&self) {
        self.arm(true);
    }

    fn arm(&self, fresh: bool) {
        if fresh || matches!(self.phase.load(Ordering::SeqCst), MISSED | SUSPENDED) {
            self.input_epoch.fetch_add(1, Ordering::SeqCst);
        }
        self.chorded.store(false, Ordering::SeqCst);
        self.released.store(NONE, Ordering::SeqCst);
        self.phase.store(ARMED, Ordering::SeqCst);
    }

    /// Whether this gesture is still waiting for the worker to open the mic.
    pub fn is_armed(&self) -> bool {
        self.phase.load(Ordering::SeqCst) == ARMED
    }

    /// Changes after each recording and on a fresh gesture, even if the
    /// callback never observed the gate closed between two presses.
    pub fn input_epoch(&self) -> u64 {
        self.input_epoch.load(Ordering::SeqCst)
    }

    /// Another key or a mouse button went down with the hotkey held: the
    /// hotkey is being used as a modifier. A stopping press this belongs to
    /// was a shortcut and is withdrawn.
    pub fn chord(&self) {
        self.chorded.store(true, Ordering::SeqCst);
        self.stop_press.store(NONE, Ordering::SeqCst);
    }

    /// Whether the hotkey was used as a modifier since [`MicGate::begin`].
    pub fn chorded(&self) -> bool {
        self.chorded.load(Ordering::SeqCst)
    }

    /// Under the tap trigger, the hotkey went down at `now_ms` during a
    /// recording: the press that ends it, unless it turns into a shortcut.
    pub fn stop_pressed(&self, now_ms: u64) {
        if self.is_open() && self.released_at().is_none() {
            self.stop_press.store(now_ms + 1, Ordering::SeqCst);
        }
    }

    /// Let audio through only if the release or cancel did not arrive first.
    /// Never publish an open gate while checking for a missed gesture.
    pub fn open(&self) -> bool {
        if !self.is_armed() {
            return false;
        }
        self.mark.store(NO_MARK, Ordering::SeqCst);
        self.peak.store(0f32.to_bits(), Ordering::SeqCst);
        self.voiced.store(NONE, Ordering::SeqCst);
        self.voiced_bits.store(0, Ordering::SeqCst);
        self.voiced_step.store(NONE, Ordering::SeqCst);
        self.stop_press.store(NONE, Ordering::SeqCst);
        self.phase
            .compare_exchange(ARMED, OPEN, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }

    /// End the recording now. Advance the input generation once, whether
    /// canceled at the keyboard or finalized by the worker. The next local
    /// press can still use words captured while idle *after* this boundary.
    pub fn close(&self) {
        let previous = self
            .phase
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |phase| match phase {
                ARMED => Some(MISSED),
                OPEN => Some(CLOSED),
                _ => None,
            });
        if previous == Ok(OPEN) {
            self.input_epoch.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// Drop the device on the capture thread and forget pre-roll on both
    /// sides of a disabled period, even if no recording was in flight.
    pub fn suspend(&self) {
        if self.phase.swap(SUSPENDED, Ordering::SeqCst) != SUSPENDED {
            self.input_epoch.fetch_add(1, Ordering::SeqCst);
        }
    }

    pub fn is_suspended(&self) -> bool {
        self.phase.load(Ordering::SeqCst) == SUSPENDED
    }

    /// Whether a recording is in flight (released or not).
    pub fn is_open(&self) -> bool {
        self.phase.load(Ordering::SeqCst) == OPEN
    }

    /// The key came up at `now_ms`. The first release of a recording counts;
    /// the gate stays open for the tail and then stops accepting by itself.
    pub fn release(&self, now_ms: u64) {
        // Either this wins and the worker cannot open, or open won and the
        // release timestamp bounds the capture's tail as usual.
        if let Err(OPEN) =
            self.phase
                .compare_exchange(ARMED, MISSED, Ordering::SeqCst, Ordering::SeqCst)
        {
            let _ = self.released.compare_exchange(
                NONE,
                now_ms + 1,
                Ordering::SeqCst,
                Ordering::SeqCst,
            );
        }
    }

    fn released_at(&self) -> Option<u64> {
        match self.released.load(Ordering::SeqCst) {
            NONE => None,
            at => Some(at - 1),
        }
    }

    /// Whether a chunk arriving at `now_ms` belongs to the recording, which
    /// holds `captured` samples so far. Called by the capture for every
    /// chunk; the first call after a release notes where the recording stood.
    pub fn accepts(&self, now_ms: u64, captured: usize) -> bool {
        if !self.is_open() {
            return false;
        }
        match self.released_at() {
            None => true,
            Some(at) => {
                let _ = self.mark.compare_exchange(
                    NO_MARK,
                    captured,
                    Ordering::SeqCst,
                    Ordering::SeqCst,
                );
                now_ms < at + TAIL_MS
            }
        }
    }

    /// The capture heard a chunk of loudness `level` (RMS, 0..1) at `now_ms`.
    /// Only what is heard while the key is down counts: sound after release
    /// must not be able to earn itself a tail.
    pub fn heard(&self, now_ms: u64, level: f32) {
        if !self.is_open() || self.released_at().is_some() {
            return;
        }
        let peak = f32::from_bits(self.peak.load(Ordering::Relaxed)).max(level);
        self.peak.store(peak.to_bits(), Ordering::Relaxed);
        if segment::voiced(level, peak) {
            self.voiced.store(now_ms + 1, Ordering::SeqCst);
            let step = now_ms / BUCKET_MS;
            let bits = match self.voiced_step.load(Ordering::Relaxed) {
                NONE => 0,
                last => match step.saturating_sub(last - 1) {
                    moved @ 0..=63 => self.voiced_bits.load(Ordering::Relaxed) << moved,
                    _ => 0,
                },
            };
            self.voiced_bits.store(bits | 1, Ordering::Relaxed);
            self.voiced_step.store(step + 1, Ordering::Relaxed);
        }
    }

    /// Whether something voiced was heard in the [`QUIET_BEFORE_MS`] before
    /// `end_ms`, going by the voiced history.
    fn voiced_before(&self, end_ms: u64) -> bool {
        let last = match self.voiced_step.load(Ordering::Relaxed) {
            NONE => return false,
            last => last - 1,
        };
        let bits = self.voiced_bits.load(Ordering::Relaxed);
        (0..64u64)
            .filter(|step| bits & (1 << step) != 0)
            .map(|step| last.saturating_sub(step) * BUCKET_MS)
            .any(|at| at < end_ms && at + QUIET_BEFORE_MS >= end_ms)
    }

    /// When the press that ended this recording went down, if it was a tap:
    /// reported, not withdrawn, and released within [`STOP_TAP_MAX_MS`].
    fn stopping_press(&self, released: u64) -> Option<u64> {
        match self.stop_press.load(Ordering::SeqCst) {
            NONE => None,
            at => Some(at - 1),
        }
        .filter(|&press| press <= released && released - press <= STOP_TAP_MAX_MS)
    }

    /// What the worker should do with the capture, asked at `now_ms` when it
    /// gets to the stop command.
    pub fn plan(&self, now_ms: u64) -> Plan {
        // Not released by the key (a reset, a cancel): take what there is.
        let (true, Some(released)) = (self.is_open(), self.released_at()) else {
            return Plan::Now(None);
        };
        let press = self.stopping_press(released);
        let talking = match press {
            // A tap ended it: was the speaker talking before the key click?
            Some(press) => self.voiced_before(press.saturating_sub(CLICK_LEAD_MS)),
            None => match self.voiced.load(Ordering::SeqCst) {
                NONE => false,
                at => (at - 1) + QUIET_BEFORE_MS >= released,
            },
        };
        if talking {
            let gone = now_ms.saturating_sub(released);
            return Plan::After(TAIL_MS.saturating_sub(gone));
        }
        let end = match self.mark.load(Ordering::SeqCst) {
            NO_MARK => None,
            mark => Some(mark),
        };
        match press {
            Some(press) => Plan::Back {
                end,
                ms: released - press + CLICK_LEAD_MS,
            },
            None => Plan::Now(end),
        }
    }

    /// Finalize under the capture ring lock, after any tail wait. A callback
    /// between the initial plan and the lock may have recorded the cut point.
    pub fn finish(&self, now_ms: u64) -> Plan {
        let plan = self.plan(now_ms);
        self.close();
        plan
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPEECH: f32 = 0.08;
    const ROOM: f32 = 0.001;

    /// A recording opened at 0 with speech in every 20 ms chunk up to
    /// `speech_until` and room noise from then to `until`.
    fn recording(speech_until: u64, until: u64) -> MicGate {
        let gate = MicGate::new();
        gate.open();
        for t in (0..until).step_by(20) {
            assert!(gate.accepts(t, (t * 16) as usize));
            gate.heard(t, if t < speech_until { SPEECH } else { ROOM });
        }
        gate
    }

    #[test]
    fn a_closed_gate_accepts_nothing_and_an_open_one_everything() {
        let gate = MicGate::new();
        assert!(!gate.is_open());
        assert!(!gate.accepts(0, 0));
        gate.open();
        assert!(gate.accepts(0, 0));
        assert!(gate.accepts(600_000, 9_600_000));
        gate.close();
        assert!(!gate.accepts(600_001, 9_600_000));
        assert_eq!(gate.plan(600_001), Plan::Now(None));
    }

    #[test]
    fn a_key_released_mid_word_keeps_the_tail_and_no_more() {
        // Speech right up to the release at 3000 ms.
        let gate = recording(3_000, 3_000);
        gate.release(3_000);
        assert!(gate.accepts(3_010, 48_000));
        assert!(gate.accepts(3_199, 51_000));
        // The capture stops itself when the tail is over, worker or no worker.
        assert!(!gate.accepts(3_200, 51_200));
        assert!(!gate.accepts(9_000, 51_200));
        assert!(gate.is_open());
    }

    #[test]
    fn the_worker_waits_only_for_what_is_left_of_the_tail() {
        let gate = recording(3_000, 3_000);
        gate.release(3_000);
        assert_eq!(gate.plan(3_000), Plan::After(200));
        assert_eq!(gate.plan(3_050), Plan::After(150));
        // Busy with a look ahead for 700 ms: the tail has long gone by.
        assert_eq!(gate.plan(3_700), Plan::After(0));
    }

    #[test]
    fn a_speaker_who_had_stopped_gets_no_tail_and_nothing_said_after_release() {
        // Speech to 2000 ms, then quiet; released at 3000 ms.
        let gate = recording(2_000, 3_000);
        gate.release(3_000);
        // Handled at once, before the capture has run again.
        assert_eq!(gate.plan(3_001), Plan::Now(None));

        // Handled late: someone talks 100 ms after release while the worker
        // is busy. The capture ran, so the recording is cut back to release.
        assert!(gate.accepts(3_015, 48_000));
        gate.heard(3_100, SPEECH);
        gate.heard(3_150, SPEECH);
        assert!(gate.accepts(3_150, 50_400));
        assert_eq!(gate.plan(3_600), Plan::Now(Some(48_000)));
    }

    #[test]
    fn sound_after_release_cannot_earn_itself_a_tail() {
        let gate = recording(2_000, 3_000);
        gate.release(3_000);
        for t in (3_000..3_200).step_by(20) {
            gate.heard(t, SPEECH * 4.0);
        }
        assert!(matches!(gate.plan(3_200), Plan::Now(_)));
    }

    #[test]
    fn a_release_inside_a_short_stop_still_counts_as_mid_word() {
        // 120 ms of closure before the release: a "t" about to be let go.
        let gate = recording(2_880, 3_000);
        gate.release(3_000);
        assert_eq!(gate.plan(3_000), Plan::After(200));

        // 200 ms of quiet is a speaker who has stopped.
        let gate = recording(2_800, 3_000);
        gate.release(3_000);
        assert_eq!(gate.plan(3_000), Plan::Now(None));
    }

    #[test]
    fn voiced_is_judged_against_the_recording_not_an_absolute_level() {
        // A quiet microphone: speech at a tenth of the usual level.
        let gate = MicGate::new();
        gate.open();
        for t in (0..3_000).step_by(20) {
            gate.heard(t, SPEECH / 10.0);
        }
        gate.release(3_000);
        assert_eq!(gate.plan(3_000), Plan::After(200));

        // A noisy room: the hum after the speech is well above the floor but
        // far below the speech, so it is not talking.
        let gate = MicGate::new();
        gate.open();
        for t in (0..3_000).step_by(20) {
            gate.heard(t, if t < 2_000 { 0.2 } else { 0.008 });
        }
        gate.release(3_000);
        assert_eq!(gate.plan(3_000), Plan::Now(None));
    }

    #[test]
    fn the_gate_and_the_look_ahead_agree_on_what_is_voiced() {
        use crate::segment;
        // Speech, then 400 ms at `fraction` of its level up to the release.
        let trailing = |fraction: f32| {
            let gate = MicGate::new();
            gate.open();
            for t in (0..3_000).step_by(20) {
                gate.heard(t, if t < 2_600 { SPEECH } else { SPEECH * fraction });
            }
            gate.release(3_000);
            // The same recording as samples, for the look's side of it.
            let frame = |level: f32| vec![(level * 32_768.0) as i16; 320];
            let audio: Vec<i16> = (0..150)
                .flat_map(|n| frame(if n < 130 { SPEECH } else { SPEECH * fraction }))
                .collect();
            (
                matches!(gate.plan(3_000), Plan::After(_)),
                segment::quiet_after(&audio, 130 * 320),
            )
        };
        // Between the two old thresholds (6% and 8%): this used to be a tail
        // *and* quiet. Now it is quiet, so no tail.
        assert_eq!(trailing(0.07), (false, true));
        assert_eq!(trailing(0.01), (false, true));
        // Above the line it is speech to both.
        assert_eq!(trailing(0.09), (true, false));
        assert_eq!(trailing(0.5), (true, false));
    }

    // -- a tap that ends the recording ---------------------------------------

    /// A tap recording: speech to `speech_until`, quiet until the stopping
    /// press at `press`, whose click is heard as loud as speech for 40 ms,
    /// and the key coming up at `release`.
    fn tapped_off(speech_until: u64, press: u64, release: u64) -> MicGate {
        let gate = MicGate::new();
        gate.open();
        for t in (0..release).step_by(10) {
            if t == press {
                gate.stop_pressed(press);
            }
            assert!(gate.accepts(t, (t * 16) as usize));
            let click = (press..press + 40).contains(&t);
            gate.heard(
                t,
                if t < speech_until || click {
                    SPEECH
                } else {
                    ROOM
                },
            );
        }
        gate.release(release);
        gate
    }

    #[test]
    fn the_click_of_the_stopping_tap_is_not_speech() {
        // Finished speaking at 2000 ms, tapped at 2900, key up at 3000.
        let gate = tapped_off(2_000, 2_900, 3_000);
        // No tail, and the capture is cut back to before the press: the
        // 100 ms the key was down and the 60 ms before it.
        assert_eq!(gate.plan(3_001), Plan::Back { end: None, ms: 160 });
        assert_eq!(gate.plan(3_001).keep(48_000), 48_000 - 160 * 16);
        // Handled late, after the capture ran again: measured from where the
        // recording stood at release, not from what arrived since.
        assert!(gate.accepts(3_010, 48_000));
        assert!(gate.accepts(3_020, 48_160));
        let late = gate.plan(3_400);
        assert_eq!(
            late,
            Plan::Back {
                end: Some(48_000),
                ms: 160
            }
        );
        assert_eq!(late.keep(48_320), 48_000 - 160 * 16);

        // The same recording without the tap's report is what went wrong:
        // the click earns a tail.
        let gate = recording(2_000, 2_900);
        for t in (2_900..3_000).step_by(10) {
            gate.heard(t, if t < 2_940 { SPEECH } else { ROOM });
        }
        gate.release(3_000);
        assert_eq!(gate.plan(3_001), Plan::After(199));
    }

    #[test]
    fn a_tap_in_the_middle_of_a_word_still_keeps_the_tail() {
        // Talking right up to the press.
        let gate = tapped_off(2_900, 2_900, 3_000);
        assert_eq!(gate.plan(3_000), Plan::After(200));
        // Stopped 100 ms before the press: inside a "t", still mid-word.
        let gate = tapped_off(2_800, 2_900, 3_000);
        assert_eq!(gate.plan(3_000), Plan::After(200));
        // Speech only inside the 60 ms before the press does not count...
        let gate = MicGate::new();
        gate.open();
        gate.heard(0, SPEECH);
        for t in (2_850..2_900).step_by(10) {
            gate.heard(t, SPEECH);
        }
        gate.stop_pressed(2_900);
        gate.release(3_000);
        assert!(matches!(gate.plan(3_000), Plan::Back { .. }));
    }

    #[test]
    fn a_stopping_press_that_became_a_shortcut_is_forgotten() {
        // Command went down during the recording, then C: not a stop.
        let gate = recording(2_000, 2_900);
        gate.stop_pressed(2_900);
        gate.chord();
        assert!(gate.chorded());
        // The recording goes on. Its real stop is a tap long after, and the
        // withdrawn press plays no part in judging it.
        for t in (3_000..5_000).step_by(10) {
            gate.heard(t, SPEECH);
        }
        gate.release(5_000);
        assert_eq!(gate.plan(5_000), Plan::After(200));

        // Without the chord the same press, released at once, would have
        // cut the recording back to itself.
        let gate = recording(2_000, 2_900);
        gate.stop_pressed(2_900);
        gate.release(2_950);
        assert!(matches!(gate.plan(2_950), Plan::Back { .. }));
    }

    #[test]
    fn a_stopping_press_held_long_is_judged_by_its_release() {
        // Pressed at 2000 and held for a second while still talking.
        let gate = MicGate::new();
        gate.open();
        for t in (0..3_000).step_by(10) {
            if t == 2_000 {
                gate.stop_pressed(2_000);
            }
            gate.heard(t, SPEECH);
        }
        gate.release(3_000);
        assert_eq!(gate.plan(3_000), Plan::After(200));
    }

    #[test]
    fn a_plan_keeps_what_it_says() {
        assert_eq!(Plan::After(120).keep(1_000), 1_000);
        assert_eq!(Plan::Now(None).keep(1_000), 1_000);
        assert_eq!(Plan::Now(Some(400)).keep(1_000), 400);
        assert_eq!(Plan::Now(Some(4_000)).keep(1_000), 1_000);
        let back = Plan::Back { end: None, ms: 10 };
        assert_eq!(back.keep(1_000), 840);
        assert_eq!(back.keep(100), 0);
    }

    #[test]
    fn a_chord_is_remembered_for_the_recording_it_happened_in() {
        let gate = MicGate::new();
        gate.begin();
        // Reported before the worker has opened the gate: still counted.
        gate.chord();
        gate.open();
        assert!(gate.chorded());
        gate.close();
        gate.begin();
        gate.open();
        assert!(!gate.chorded());
    }

    #[test]
    fn a_recording_with_no_speech_at_all_gets_no_tail() {
        let gate = recording(0, 3_000);
        gate.release(3_000);
        assert_eq!(gate.plan(3_000), Plan::Now(None));
    }

    #[test]
    fn only_the_first_release_counts_and_a_cancel_closes_at_once() {
        let gate = recording(3_000, 3_000);
        gate.release(3_000);
        gate.release(3_150); // the tick's stop after the key's, say
        assert!(!gate.accepts(3_200, 51_200));

        let gate = recording(3_000, 3_000);
        gate.close();
        assert!(!gate.accepts(3_001, 48_000));
        assert_eq!(gate.plan(3_001), Plan::Now(None));
    }

    #[test]
    fn a_callback_before_the_final_lock_is_kept_only_for_a_voiced_tail() {
        for (tap, talking, expected) in [
            (false, false, 16_000),
            (true, false, 14_400), // 40 ms stopping press plus 60 ms click lead
            (false, true, 16_800),
            (true, true, 16_800),
        ] {
            let gate = recording(if talking { 1_000 } else { 500 }, 1_000);
            let mut pcm = vec![6_000i16; 16_000];
            if tap {
                gate.stop_pressed(960);
            }
            gate.release(1_000);
            let initial = gate.plan(1_000);
            assert_eq!(matches!(initial, Plan::After(200)), talking);
            // The first post-release callback wins the ring lock.
            assert!(gate.accepts(1_010, pcm.len()));
            pcm.extend([-18_000; 800]);
            let final_plan = gate.finish(if talking { 1_200 } else { 1_011 });
            pcm.truncate(final_plan.keep(pcm.len()));
            assert_eq!(pcm.len(), expected);
            assert_eq!(pcm.contains(&-18_000), talking);
            assert!(!gate.is_open());
        }
    }

    #[test]
    fn suspension_outlasts_a_delayed_cancel_and_rejects_late_open() {
        for active in [true, false] {
            let gate = MicGate::new();
            if active {
                gate.open();
            }
            let old = gate.input_epoch();
            gate.suspend();
            let disabled = gate.input_epoch();
            assert_ne!(old, disabled);
            gate.finish(100);
            gate.close();
            gate.release(200);
            assert!(gate.is_suspended());
            assert!(!gate.open());
            assert!(!gate.accepts(300, 0));
            gate.begin();
            assert_ne!(gate.input_epoch(), disabled);
            assert!(!gate.is_suspended());
            assert!(gate.open());
        }
    }

    #[test]
    fn closing_an_open_recording_invalidates_only_that_recording() {
        for cancel in [false, true] {
            let gate = MicGate::new();
            assert!(gate.open());
            let recording = gate.input_epoch();
            if cancel {
                gate.close();
            } else {
                gate.release(500);
                assert_eq!(gate.input_epoch(), recording, "keep the release tail");
            }
            gate.finish(800);
            let idle = gate.input_epoch();
            assert_ne!(idle, recording);
            gate.close();
            gate.begin();
            assert_eq!(gate.input_epoch(), idle, "keep idle pre-roll");
            assert!(gate.open());
        }
    }

    #[test]
    fn a_release_or_cancel_before_open_discards_the_gesture() {
        for cancel in [false, true] {
            let gate = MicGate::new();
            gate.begin_fresh();
            gate.chord();
            if cancel {
                gate.close();
            } else {
                gate.release(500);
            }
            gate.open(); // device check completed late
            assert!(!gate.is_open());
            assert!(!gate.accepts(501, 0));
            assert!(!gate.accepts(1_000, 0));
            assert!(gate.chorded());
            gate.close();
            gate.begin();
            gate.open();
            assert!(gate.accepts(1_100, 0));
            assert!(!gate.chorded());
        }
    }

    #[test]
    fn racing_release_and_open_cannot_admit_unbounded_audio() {
        for _ in 0..64 {
            let gate = MicGate::new();
            gate.begin();
            let barrier = std::sync::Barrier::new(2);
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    barrier.wait();
                    gate.release(500);
                });
                barrier.wait();
                gate.open();
            });
            assert!(!gate.accepts(500 + TAIL_MS, 0));
        }
    }

    #[test]
    fn opening_again_forgets_the_last_recording() {
        let gate = recording(3_000, 3_000);
        gate.release(3_000);
        assert!(!gate.accepts(4_000, 51_200));
        gate.close();

        gate.begin();
        gate.open();
        assert!(gate.accepts(10_000, 0));
        // No release, no speech heard yet in this one.
        assert_eq!(gate.plan(10_000), Plan::Now(None));
        gate.heard(10_000, ROOM);
        gate.release(10_020);
        assert_eq!(gate.plan(10_020), Plan::Now(None));
    }

    #[test]
    fn a_release_on_a_closed_gate_is_forgotten_by_the_next_recording() {
        let gate = MicGate::new();
        gate.release(500); // a stop that reached no recording
        gate.begin();
        gate.open();
        assert!(gate.accepts(100_000, 0));
    }
}
