//! Long silence cut off both ends of an utterance before Parakeet sees it.
//!
//! A dictation buffer holds the 500 ms pre-roll, the speech, and whatever
//! silence followed until the key came up: in tap mode or a slow release,
//! seconds of room noise. Parakeet decodes every frame of it, which costs
//! time and, with gain normalisation lifting the room tone, produces stray
//! words. On the evaluation set (`docs/stt-accuracy.md`) three seconds of
//! trailing room tone raised Romanian WER from 12 % to 17 %; trimming
//! brought it to 13 % and cut the time by a quarter (Romanian) to a half
//! (English).
//!
//! "Voiced" is the definition the look-ahead and the microphone gate use
//! ([`keebye_core::segment::voiced`]): a 20 ms frame at 8 % of the
//! recording's speech level or more, the speech level being its 95th
//! percentile frame. A [`MARGIN`] of the original audio is kept on each side,
//! so soft onsets and word endings stay; audio without measurable speech is
//! left whole. If a proposed cut contains another, much quieter phrase,
//! keep the audible frames on that side too.

use std::ops::Range;

use keebye_core::{gain, segment, vad};

/// Audio kept before the first and after the last voiced frame: 300 ms.
pub const MARGIN: usize = 16_000 * 300 / 1000;

/// Samples per analysis frame: 20 ms at 16 kHz.
const FRAME: usize = 320;

/// The part of `pcm` to transcribe: from [`MARGIN`] before its first voiced
/// frame to [`MARGIN`] after its last, or all of it when nothing in it can
/// be told apart from room noise.
pub fn speech_range(pcm: &[i16]) -> Range<usize> {
    range_with_guard(pcm, false)
}

/// Keep quiet speakers at either edge of a louder recording. Even when
/// the relative threshold misses them, preserve every frame the microphone
/// gate considers audible, with the same margin and silence fallback.
pub fn conservative_range(pcm: &[i16]) -> Range<usize> {
    range_with_guard(pcm, true)
}

fn range_with_guard(pcm: &[i16], conservative: bool) -> Range<usize> {
    let all = 0..pcm.len();
    let levels: Vec<f32> = pcm.chunks(FRAME).map(vad::rms).collect();
    if levels.is_empty() {
        return all;
    }
    let mut sorted = levels.clone();
    let speech = *sorted
        .select_nth_unstable_by(levels.len() * 95 / 100, f32::total_cmp)
        .1;
    let voiced = |l: &f32| segment::voiced(*l, speech);
    let audible = |l: &f32| voiced(l) || *l >= gain::SILENCE_FLOOR;
    let start = |i: usize| (i * FRAME).saturating_sub(MARGIN);
    let end = |i: usize| ((i + 1) * FRAME + MARGIN).min(pcm.len());
    if !segment::voiced(speech, speech) {
        // A short answer after a long pause can occupy less than 5% of
        // this part. Only trim around sustained activity, and retain every
        // audible frame when there is no reliable speech percentile.
        if segment::quiet_speech(&levels) {
            if let (Some(first), Some(last)) = (
                levels.iter().position(audible),
                levels.iter().rposition(audible),
            ) {
                return start(first)..end(last);
            }
        }
        return all;
    }
    let first = levels.iter().position(voiced).unwrap_or_default();
    let last = levels.iter().rposition(voiced).unwrap_or(levels.len() - 1);
    let mut range = start(first)..end(last);

    // Check each side separately. Soft final words should not resurrect
    // compressor hiss at the start, or vice versa.
    // A short correction can dominate the proposed discard. Check the
    // preceding pause as well, but never extend an inaudible edge.
    let preserve = |dropped: &[f32], edge: &[i16], leading: bool| {
        if conservative || segment::quiet_speech(dropped) {
            Some(0)
        } else if dropped.iter().any(audible) {
            segment::speech_beyond_pause(edge, leading).map(|from| from.saturating_sub(MARGIN))
        } else {
            None
        }
    };
    if let Some(skip) = preserve(&levels[..range.start / FRAME], &pcm[..first * FRAME], true) {
        let outer = start(levels.iter().position(audible).unwrap_or(first));
        range.start = skip.clamp(outer, range.start);
    }
    let tail = ((last + 1) * FRAME).min(pcm.len());
    if let Some(skip) = preserve(&levels[range.end.div_ceil(FRAME)..], &pcm[tail..], false) {
        let outer = end(levels.iter().rposition(audible).unwrap_or(last));
        range.end = (pcm.len() - skip).clamp(range.end, outer);
    }
    range
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: usize = 16;

    fn tone(ms: usize, amp: f32) -> Vec<i16> {
        (0..ms * MS)
            .map(|i| ((i as f32 * 0.05).sin() * amp * 32767.0) as i16)
            .collect()
    }

    #[test]
    fn long_silence_is_cut_to_the_margin_on_both_sides() {
        let mut pcm = tone(2_000, 0.0005); // room tone
        pcm.extend(tone(1_000, 0.3)); // speech
        pcm.extend(tone(3_000, 0.0005));
        let r = speech_range(&pcm);
        assert_eq!(r.start, 2_000 * MS - MARGIN);
        assert_eq!(r.end, 3_000 * MS + MARGIN);
    }

    #[test]
    fn audio_shorter_than_the_margin_is_kept_whole() {
        let mut pcm = tone(100, 0.0);
        pcm.extend(tone(800, 0.3));
        pcm.extend(tone(100, 0.0));
        assert_eq!(speech_range(&pcm), 0..pcm.len());
    }

    #[test]
    fn short_speech_in_a_long_pause_retains_all_audible_words() {
        let mut pcm = tone(18_000, 0.);
        pcm.extend(tone(320, 0.3));
        pcm.extend(tone(2_000, 0.));
        pcm.extend(tone(100, 0.002));
        pcm.extend(tone(19_000, 0.));
        for extract in [speech_range, conservative_range] {
            assert_eq!(extract(&pcm), (17_700 * MS)..(20_720 * MS));
        }
        let mut noise = tone(40_000, 0.);
        noise[20_000 * MS] = i16::MAX;
        assert_eq!(speech_range(&noise), 0..noise.len());
    }

    #[test]
    fn audio_without_speech_is_left_alone() {
        let pcm = tone(2_000, 0.0005);
        assert_eq!(speech_range(&pcm), 0..pcm.len());
        assert_eq!(speech_range(&[]), 0..0);
    }

    #[test]
    fn conservative_trim_preserves_quiet_first_and_last_speakers_and_their_margins() {
        let mut pcm = tone(2_000, 0.0005);
        pcm.extend(tone(1_000, 0.003));
        pcm.extend(tone(2_000, 0.4));
        pcm.extend(tone(4_500, 0.012));
        pcm.extend(tone(2_000, 0.0005));
        let range = conservative_range(&pcm);
        assert_eq!(range, 2_000 * MS - MARGIN..9_500 * MS + MARGIN);
    }

    #[test]
    fn conservative_trim_keeps_the_last_partial_frame_and_the_no_speech_fallback() {
        let mut pcm = tone(1_000, 0.4);
        pcm.extend(tone(2_000, 0.0));
        pcm.extend([30; 13]); // just above the microphone's RMS floor
        assert_eq!(conservative_range(&pcm), 0..pcm.len());
        let silence = tone(2_000, 0.0005);
        assert_eq!(conservative_range(&silence), 0..silence.len());
        assert_eq!(conservative_range(&[]), 0..0);
    }

    #[test]
    fn quiet_speakers_survive_delayed_release_without_retaining_steady_noise() {
        let pcm = [
            tone(1200, 0.0004),
            tone(660, 0.009),
            tone(860, 0.0004),
            tone(2100, 0.4),
            tone(600, 0.0004),
            tone(420, 0.007),
            tone(1800, 0.0004),
        ]
        .concat();
        assert_eq!(speech_range(&pcm), 1200 * MS - MARGIN..5840 * MS + MARGIN);
        let steady = [
            tone(1000, 0.4),
            tone(1_500, 0.003),
            tone(40, 0.015),
            tone(900, 0.003),
        ]
        .concat();
        assert_eq!(speech_range(&steady), 0..1000 * MS + MARGIN);
        assert_eq!(conservative_range(&steady), 0..steady.len());
    }

    #[test]
    fn quiet_corrections_that_invalidate_a_preview_survive_the_final_trim() {
        for (pause, spoken) in [(500, 140), (540, 760), (650, 140), (800, 1700)] {
            let mut pcm: Vec<_> = (0..7000 * MS)
                .map(|i| if i % 40 < 20 { 6000 } else { -6000 })
                .collect();
            pcm.extend((0..pause * MS).map(|i| if i % 2 == 0 { 40 } else { -40 }));
            let heard = pcm.len();
            assert!(segment::pause_start(&pcm).is_some());
            // Only 5% of the earlier level. A 650 ms gap puts the onset
            // halfway through a frame, with soft edges at both ends.
            pcm.extend((0..spoken * MS).map(|i| {
                let v = if i < FRAME || i >= spoken * MS - FRAME {
                    150
                } else {
                    300
                };
                if i % 40 < 20 {
                    v
                } else {
                    -v
                }
            }));
            assert!(!segment::quiet_after(&pcm, heard));
            for mut input in [gain::normalize(&pcm), pcm] {
                assert_eq!(speech_range(&input).end, input.len(), "{pause} ms");
                input.reverse();
                assert_eq!(speech_range(&input).start, 0, "{pause} ms");
            }
        }
    }

    #[test]
    fn soft_endings_survive_without_extending_through_a_new_steady_hum() {
        let hum: Vec<_> = (0..3000 * MS)
            .map(|i| (150.0 * (std::f32::consts::TAU * 60.0 * i as f32 / 16000.0).sin()) as i16)
            .collect();
        let mut pcm = tone(7000, 0.3);
        pcm.extend(vec![40; 500 * MS]);
        let alone = [pcm.as_slice(), &hum].concat();
        assert_eq!(speech_range(&alone).end, 7000 * MS + MARGIN);
        pcm.extend(tone(400, 0.010));
        pcm.extend(tone(1500, 0.004));
        let end = pcm.len();
        pcm.extend(hum);
        let covered = end..=end + MARGIN + 600 * MS;
        assert!(covered.contains(&speech_range(&pcm).end));
        pcm.reverse();
        assert!(covered.contains(&(pcm.len() - speech_range(&pcm).start)));
    }

    #[test]
    fn a_quiet_word_between_loud_ones_does_not_split_the_range() {
        let mut pcm = tone(1_000, 0.0);
        pcm.extend(tone(500, 0.3));
        pcm.extend(tone(1_000, 0.0));
        pcm.extend(tone(300, 0.05)); // soft, but above 8 % of the speech level
        pcm.extend(tone(1_000, 0.0));
        let r = speech_range(&pcm);
        assert_eq!(r.start, 1_000 * MS - MARGIN);
        assert_eq!(r.end, 2_800 * MS + MARGIN);
    }
}
