//! RMS-based gain normalization for a captured utterance.
//!
//! The capture pipeline delivers whatever level the microphone happens to pick
//! up. Quiet rooms, distant mics, and whispered speech routinely land far below
//! the level ASR models are trained on (a probe measured RMS ~0.007, ≈ -43 dBFS),
//! which is a prime cause of mishears and total collapse on quiet input.
//!
//! [`normalize`] scales each utterance toward a healthy dictation loudness
//! ([`TARGET_RMS`]) before it reaches the STT engine, with two guards that keep
//! it safe: a hard [`MAX_GAIN`] ceiling so a near-silent noisy room is not blown
//! up into a roar, and a [`SILENCE_FLOOR`] below which the input is passed
//! through untouched (amplifying pure silence/noise only manufactures garbage).

use crate::vad;

/// Target loudness in normalized RMS (~ -22 dBFS): a healthy dictation level
/// that keeps well clear of clipping while giving the model plenty of signal.
const TARGET_RMS: f32 = 0.08;

/// Below this RMS (~ -61 dBFS) the buffer is treated as silence/room noise and
/// returned unchanged — there is no speech worth boosting, and amplifying it
/// only raises the noise floor into the model's input.
pub const SILENCE_FLOOR: f32 = 0.0009;

/// Samples per frame when judging silence: 20 ms at 16 kHz.
const FRAME: usize = 320;

/// Whether the microphone delivered nothing: every 20 ms of `samples` is
/// below [`SILENCE_FLOOR`] (digital zero included). Judged frame by frame
/// and not over the whole buffer, so a few whispered words in a long quiet
/// recording are not averaged away into "silence".
pub fn is_silent(samples: &[i16]) -> bool {
    samples
        .chunks(FRAME)
        .all(|frame| vad::rms(frame) < SILENCE_FLOOR)
}

/// Maximum gain (~ +21 dB). Caps how far a very quiet capture is amplified so a
/// quiet-but-noisy room is not multiplied into a wall of noise.
const MAX_GAIN: f32 = 12.0;

/// Full-scale magnitude of an `i16` sample, matching [`vad`]'s normalization.
const I16_SCALE: f32 = 32_767.0;

/// Normalize a mono `i16` utterance toward [`TARGET_RMS`] so quiet/whispered
/// speech reaches the level ASR models expect, without clipping or amplifying
/// near-silence.
///
/// - Empty input → empty output.
/// - RMS below [`SILENCE_FLOOR`] → returned unchanged (do not boost silence).
/// - Otherwise gain = `(TARGET_RMS / rms).min(MAX_GAIN)`, applied per sample in
///   f32 and clamped to `[-1, 1]` before converting back to `i16`, so a boosted
///   signal never wraps past the `i16` range.
pub fn normalize(samples: &[i16]) -> Vec<i16> {
    if samples.is_empty() {
        return Vec::new();
    }

    let rms = vad::rms(samples);
    // Below the floor there is nothing worth boosting; leave the buffer as-is.
    if rms < SILENCE_FLOOR {
        return samples.to_vec();
    }

    let gain = (TARGET_RMS / rms).min(MAX_GAIN);
    samples
        .iter()
        .map(|&s| {
            let x = (f32::from(s) / I16_SCALE) * gain;
            (x.clamp(-1.0, 1.0) * I16_SCALE) as i16
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::PI;

    /// Build a `len`-sample 16 kHz sine at the given normalized amplitude.
    fn sine(amplitude: f32, len: usize) -> Vec<i16> {
        let freq = 440.0;
        let sample_rate = 16_000.0;
        (0..len)
            .map(|n| {
                let t = n as f32 / sample_rate;
                (amplitude * I16_SCALE * (2.0 * PI * freq * t).sin()).round() as i16
            })
            .collect()
    }

    fn assert_no_wrap(samples: &[i16]) {
        // Every sample must be a valid i16; the clamp guarantees no wrap past
        // full scale. (Trivially true for the type, but asserts the intent: the
        // boost path never overflows into a sign flip.)
        for &s in samples {
            assert!((i16::MIN..=i16::MAX).contains(&s));
        }
    }

    #[test]
    fn silence_is_nothing_above_the_floor_in_any_frame() {
        assert!(is_silent(&[]));
        assert!(is_silent(&vec![0; 48_000]));
        // A dead input with a little electrical noise: amplitude 10 of 32767.
        assert!(is_silent(&sine(10.0 / I16_SCALE, 48_000)));
        // Ordinary room noise is not silence.
        assert!(!is_silent(&sine(0.004, 48_000)));
    }

    #[test]
    fn a_whisper_in_a_long_quiet_recording_is_not_silence() {
        // Ten seconds of nothing with 300 ms of very quiet speech in it. Over
        // the whole buffer the level is below the floor; in its own frames
        // the speech is not.
        let mut samples = vec![0i16; 160_000];
        samples[80_000..84_800].copy_from_slice(&sine(0.006, 4_800));
        assert!(vad::rms(&samples) < SILENCE_FLOOR);
        assert!(!is_silent(&samples));
    }

    #[test]
    fn quiet_sine_is_boosted_to_target() {
        // Amplitude 0.014 → RMS ≈ 0.01 (well above the floor, gain < MAX_GAIN).
        let input = sine(0.014, 16_000);
        let in_rms = vad::rms(&input);
        assert!(in_rms < TARGET_RMS, "test fixture must start quiet");
        assert!(
            (TARGET_RMS / in_rms) < MAX_GAIN,
            "gain must be uncapped here"
        );

        let out = normalize(&input);
        let out_rms = vad::rms(&out);
        assert!(
            (out_rms - TARGET_RMS).abs() < 0.01,
            "output RMS {out_rms} should reach target {TARGET_RMS}"
        );
        assert_no_wrap(&out);
    }

    #[test]
    fn loud_sine_is_not_boosted_above_target() {
        // Amplitude 0.28 → RMS ≈ 0.2, already louder than target: gain < 1.
        let input = sine(0.28, 16_000);
        let in_rms = vad::rms(&input);
        assert!(in_rms > TARGET_RMS, "test fixture must start loud");

        let out = normalize(&input);
        let out_rms = vad::rms(&out);
        // Brought down toward target, never amplified past it.
        assert!(
            out_rms <= in_rms + 1e-4,
            "loud input {in_rms} must not be amplified (got {out_rms})"
        );
        assert!(
            (out_rms - TARGET_RMS).abs() < 0.01,
            "output RMS {out_rms} should sit at target {TARGET_RMS}"
        );
        assert_no_wrap(&out);
    }

    #[test]
    fn pure_silence_is_unchanged() {
        let zeros = vec![0i16; 1600];
        let out = normalize(&zeros);
        assert_eq!(out, zeros, "silence must pass through untouched");
        assert!(out.iter().all(|&s| s == 0));
    }

    #[test]
    fn very_quiet_above_floor_is_capped_at_max_gain() {
        // Choose an amplitude so TARGET_RMS / rms > MAX_GAIN but rms >= floor.
        // Amplitude 0.004 → RMS ≈ 0.00283 → target/rms ≈ 28 > 12 (capped).
        let input = sine(0.004, 16_000);
        let in_rms = vad::rms(&input);
        assert!(in_rms >= SILENCE_FLOOR, "must stay above the silence floor");
        assert!(
            (TARGET_RMS / in_rms) > MAX_GAIN,
            "test fixture must demand more than MAX_GAIN"
        );

        let out = normalize(&input);
        let out_rms = vad::rms(&out);
        // Gain was capped, so output sits at rms * MAX_GAIN, below target.
        let expected = in_rms * MAX_GAIN;
        assert!(
            out_rms < TARGET_RMS,
            "capped output must fall short of target"
        );
        assert!(
            (out_rms - expected).abs() < 0.01,
            "output RMS {out_rms} should equal input*MAX_GAIN {expected}"
        );
        assert_no_wrap(&out);
    }

    #[test]
    fn empty_input_is_empty() {
        assert!(normalize(&[]).is_empty());
    }
}
