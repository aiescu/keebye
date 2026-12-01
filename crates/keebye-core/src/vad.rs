//! Voice-activity energy gate.
//!
//! A simple RMS-energy detector over a frame of 16 kHz mono `i16` samples.
//! Used both to trim leading/trailing silence and to drive the level meter.

/// Full-scale magnitude of an `i16` sample, used to normalize to `[-1.0, 1.0)`.
const I16_SCALE: f32 = 32_768.0;

/// Returns the root-mean-square energy of `frame`, normalized to `[0.0, 1.0]`.
///
/// An empty frame has zero energy.
pub fn rms(frame: &[i16]) -> f32 {
    if frame.is_empty() {
        return 0.0;
    }
    let sum_sq: f32 = frame
        .iter()
        .map(|&s| {
            let x = s as f32 / I16_SCALE;
            x * x
        })
        .sum();
    (sum_sq / frame.len() as f32).sqrt()
}

/// Returns `true` when the frame's [`rms`] energy meets or exceeds
/// `threshold_rms`. The comparison is inclusive (`>=`) at the boundary.
pub fn is_voiced(frame: &[i16], threshold_rms: f32) -> bool {
    rms(frame) >= threshold_rms
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::PI;

    #[test]
    fn silence_is_not_voiced() {
        let zeros = [0i16; 1600];
        assert_eq!(rms(&zeros), 0.0);
        assert!(!is_voiced(&zeros, 0.01));
        assert!(!is_voiced(&zeros, 0.5));
    }

    #[test]
    fn sine_at_minus_20_dbfs_is_voiced() {
        // 1 kHz sine, amplitude 0.1 full-scale (~-20 dBFS), 0.1 s at 16 kHz.
        let sample_rate = 16_000.0;
        let freq = 1_000.0;
        let amplitude = 0.1 * I16_SCALE;
        let frame: Vec<i16> = (0..1600)
            .map(|n| {
                let t = n as f32 / sample_rate;
                (amplitude * (2.0 * PI * freq * t).sin()).round() as i16
            })
            .collect();

        // RMS of a sine of amplitude A is A/√2 ≈ 0.0707 normalized > 0.05.
        assert!(is_voiced(&frame, 0.05));
    }

    #[test]
    fn boundary_is_inclusive() {
        let frame = [10_000i16, -10_000, 5_000, -5_000, 0, 7_500];
        let exact = rms(&frame);
        // Passing the frame's own RMS as the threshold must count as voiced.
        assert!(is_voiced(&frame, exact));
    }
}
