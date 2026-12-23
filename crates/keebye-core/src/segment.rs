//! When a recording that is still in progress is worth transcribing, and how
//! much of the result can be kept.
//!
//! Dictation used to transcribe the whole utterance after key release, so the
//! wait grew with how long the user spoke. Looking at the audio at each pause
//! instead leaves little or nothing for release.
//!
//! Three decisions live here.
//!
//! [`pause_start`] says *when to look*: the speaker has been quiet for 500 ms
//! with at least 2 s of audio in front.
//!
//! [`closed_sentences`] says *what to keep for good*. A pause is not a
//! sentence end: people stop mid-sentence to think, and a model handed audio
//! that stops there writes "day one and." with a full stop it would not
//! otherwise write. So the look is transcribed with word timings, and only
//! the sentences the model closed *and then kept going past* are kept. The
//! recording is cut between such a sentence and the next word; what follows
//! starts at a sentence start.
//!
//! [`quiet_after`] says whether a look is *already the answer*: if nothing
//! but room noise was recorded after it, the speaker had finished, and the
//! look's text is what a pass at release would produce.
//!
//! [`preview_tail`] cuts what has been heard so far down to the last few
//! words, for showing in the pill while the recording goes on.
//!
//! Loudness is judged against the level of the speech itself (the 95th
//! percentile frame of the audio in question), so a quiet microphone and a
//! loud one behave the same and one cough or desk thump does not turn
//! ordinary speech into "quiet".
//!
//! [`voiced`] is the one definition of "speech is going on at this level".
//! The microphone gate uses it too ([`crate::tail`]), to decide whether the
//! key came up mid-word. The two used to draw the line in different places,
//! so a level between them earned a tail after release while the same audio
//! still counted as quiet after the look.

use std::time::Duration;

use crate::vad::rms;

/// Samples per analysis frame: 20 ms at 16 kHz.
const FRAME: usize = 320;
/// Audio required in front of a pause before it is worth a look: 2 s.
const MIN_AUDIO: usize = 16_000 * 2;
/// How long the speaker must have been quiet: 500 ms.
const MIN_PAUSE_FRAMES: usize = 25;
/// Room-level reference and activity window: 400 ms.
const QUIET_WINDOW: usize = 20;
/// At least 140 ms of activity in that window.
const MIN_FRAMES: usize = 7;
/// A frame is quiet below this fraction of the speech level.
const PAUSE_RATIO: f32 = 0.08;
/// Below this speech level the audio is room noise: nothing to decide.
const SPEECH_FLOOR: f32 = 0.003;
/// A microphone that is already running answers well within this time.
pub(crate) const RUNNING: Duration = Duration::from_millis(100);

/// Whether a stretch of audio at loudness `level` is speech, given the level
/// `speech` sits at in the same recording. Nothing is voiced when `speech`
/// itself is room noise. Both arguments are RMS on the 0..1 scale.
pub fn voiced(level: f32, speech: f32) -> bool {
    speech >= SPEECH_FLOOR && level >= speech * PAUSE_RATIO
}

/// The 95th percentile frame, or `None` if there is no speech to measure against.
fn speech_level(mut levels: Vec<f32>) -> Option<f32> {
    if levels.is_empty() {
        return None;
    }
    let rank = levels.len() * 95 / 100;
    let speech = *levels.select_nth_unstable_by(rank, f32::total_cmp).1;
    (speech >= SPEECH_FLOOR).then_some(speech)
}

/// Where the latest pause in `pending` begins, in samples, when it has lasted
/// at least 500 ms and has at least 2 s of audio in front of it. A pause still
/// in progress at the end of `pending` counts.
pub fn pause_start(pending: &[i16]) -> Option<usize> {
    pause_start_cached(pending, &mut Vec::new())
}

/// Reuse complete frames across ticks of the same growing buffer. Clear
/// `levels` when cutting a sentence, since the frame boundaries change.
pub(crate) fn pause_start_cached(pending: &[i16], levels: &mut Vec<f32>) -> Option<usize> {
    if pending.len() < MIN_AUDIO + MIN_PAUSE_FRAMES * FRAME {
        return None;
    }
    let fresh = &pending[levels.len() * FRAME..];
    levels.extend(fresh.chunks_exact(FRAME).map(rms));
    // Keep measuring against the full part. A quiet microphone or a change
    // in loudness can move the speech threshold between looks.
    let speech = speech_level(levels.clone())?;
    // Walk backwards so the latest qualifying pause wins.
    let mut end = levels.len();
    while end > 0 {
        if voiced(levels[end - 1], speech) {
            end -= 1;
            continue;
        }
        let mut start = end - 1;
        while start > 0 && !voiced(levels[start - 1], speech) {
            start -= 1;
        }
        if end - start >= MIN_PAUSE_FRAMES && start * FRAME >= MIN_AUDIO {
            return Some(start * FRAME);
        }
        end = start;
    }
    None
}

/// Check a proposed discard for a quiet phrase that a louder section of
/// the recording might have masked. Treat the lower quartile of its 20 ms
/// RMS frames as a local noise estimate. Require at least 140 ms of
/// activity in a 400 ms window so a single click or steady fan won't
/// invalidate a preview. This never changes the microphone gate.
pub fn quiet_speech(levels: &[f32]) -> bool {
    quiet_speech_with_reference(levels, None)
}

fn lower_quartile(levels: &mut [f32]) -> f32 {
    *levels
        .select_nth_unstable_by(levels.len() / 4, f32::total_cmp)
        .1
}

fn quiet_speech_with_reference(levels: &[f32], prior: Option<f32>) -> bool {
    use crate::gain::SILENCE_FLOOR;
    if levels.len() < MIN_FRAMES || levels.iter().all(|level| *level < SILENCE_FLOOR) {
        return false;
    }
    // A resumed word may fill the entire tail and mask its own onset.
    // A prior reference can only lower the threshold for a fresh pass.
    let floor = if levels.len() >= QUIET_WINDOW {
        let local = lower_quartile(&mut levels.to_vec());
        prior.map_or(local, |before| before.min(local))
    } else if let Some(before) = prior {
        before
    } else {
        return false;
    };
    let threshold = quiet_threshold(floor);
    sustained(levels.iter().map(|&level| level >= threshold))
}

fn quiet_threshold(room: f32) -> f32 {
    (3.5 * room).max(crate::gain::SILENCE_FLOOR)
}

// One bit per recent frame, whether the levels were cached or measured now.
fn push_frame(window: &mut u32, active: bool) {
    *window = ((*window << 1) | u32::from(active)) & ((1 << QUIET_WINDOW) - 1);
}

fn sustained(mut frames: impl Iterator<Item = bool>) -> bool {
    let mut recent = 0u32;
    frames.any(|active| {
        push_frame(&mut recent, active);
        recent.count_ones() >= MIN_FRAMES as u32
    })
}

/// How much of an unvoiced edge may be discarded, in samples from its
/// outside end, when another phrase is found across a pause. The input
/// includes the entire pause. The caller also keeps its normal margin.
pub fn speech_beyond_pause(edge: &[i16], leading: bool) -> Option<usize> {
    const PAUSE: usize = MIN_PAUSE_FRAMES * FRAME;
    const ROOM: usize = QUIET_WINDOW / 2;
    if edge.len() < PAUSE + MIN_FRAMES * FRAME {
        return None;
    }
    // A resumed word can fill the proposed discard. Sample the 200 ms
    // of the pause next to that word so it cannot set its own threshold.
    let (room, speech) = if leading {
        let (speech, pause) = edge.split_at(edge.len() - PAUSE);
        (&pause[..ROOM * FRAME], speech)
    } else {
        let (pause, speech) = edge.split_at(PAUSE);
        (&pause[PAUSE - ROOM * FRAME..], speech)
    };
    let mut levels: [f32; ROOM] = std::array::from_fn(|i| rms(&room[i * FRAME..][..FRAME]));
    let threshold = quiet_threshold(lower_quartile(&mut levels));
    let strong = speech_offset(speech, leading, threshold)?;
    if strong <= PAUSE {
        return Some(0);
    }

    // Keep softer voiced endings too, plus a pause for final consonants.
    // If even one frame rises above the remaining background, preserve
    // that side conservatively. Only shorten a steady remainder.
    let skip = speech_offset(speech, leading, crate::gain::SILENCE_FLOOR)?.saturating_sub(PAUSE);
    if skip < QUIET_WINDOW * FRAME {
        return Some(0);
    }
    let rest = if leading {
        &speech[..skip]
    } else {
        &speech[speech.len() - skip..]
    };
    let mut residual: Vec<_> = rest.chunks(FRAME).map(rms).collect();
    let threshold = quiet_threshold(lower_quartile(&mut residual));
    Some(if residual.iter().any(|&v| v >= threshold) {
        0
    } else {
        skip
    })
}

fn speech_offset(speech: &[i16], leading: bool, threshold: f32) -> Option<usize> {
    // A 250 ms preview tick can land halfway through a 20 ms frame.
    [0, FRAME / 2]
        .into_iter()
        .filter_map(|offset| {
            let mut frames = speech[offset..].chunks(FRAME).enumerate();
            let mut active = 0;
            let mut periodic = 0;
            // Start at the outside and keep the outermost supported frame.
            while let Some((i, frame)) = if leading {
                frames.next()
            } else {
                frames.next_back()
            } {
                let loud = rms(frame) >= threshold;
                push_frame(&mut active, loud);
                push_frame(&mut periodic, loud && repeats(frame));
                // Noise can also rise for 140 ms. Look for a recurring
                // waveform in a majority of the seven required frames.
                if active.count_ones() >= MIN_FRAMES as u32
                    && periodic.count_ones() >= MIN_FRAMES.div_ceil(2) as u32
                {
                    let age = periodic.ilog2() as usize;
                    return Some(if leading {
                        offset + (i - age) * FRAME
                    } else {
                        speech.len().saturating_sub(offset + (i + age + 1) * FRAME)
                    });
                }
            }
            None
        })
        .min()
}

// After removing the mean, require negative correlation followed by a
// repeat whose difference energy is below the average signal energy.
// Compare at least half a frame, pooling four samples to bound the work.
fn repeats(frame: &[i16]) -> bool {
    let mut x = [0i64; FRAME / 4];
    if frame.len() != FRAME {
        return false;
    }
    let mean = frame.iter().map(|&s| i64::from(s)).sum::<i64>() / x.len() as i64;
    for (n, p) in frame.chunks_exact(4).enumerate() {
        x[n] = p.iter().map(|&s| i64::from(s)).sum::<i64>() - mean;
    }
    let mut crossed = false;
    for lag in 1..=x.len() / 2 {
        let mut power = 0;
        let mut cross = 0;
        for i in lag..x.len() {
            let a = x[i];
            let b = x[i - lag];
            power += a * a + b * b;
            cross += a * b;
        }
        crossed |= cross < 0;
        if crossed && 4 * cross > power {
            return true;
        }
    }
    false
}

/// Whether `audio` holds nothing but quiet from sample `from` to its end,
/// judged against the speech in the whole of `audio`.
pub fn quiet_after(audio: &[i16], from: usize) -> bool {
    if from >= audio.len() {
        return true;
    }
    let mut levels: Vec<_> = audio.chunks_exact(FRAME).map(rms).collect();
    // Estimate room noise just before the look. Reorder only whole frames
    // already heard, before the whole-recording percentile discards order.
    let end = from / FRAME;
    let reference = end
        .checked_sub(QUIET_WINDOW)
        .map(|start| lower_quartile(&mut levels[start..end]));
    let Some(speech) = speech_level(levels) else {
        return false;
    };
    // Neither a look nor release needs to fall on a frame boundary.
    // Measure exactly the new audio, including any fractional last frame.
    let frames = audio[from..].chunks(FRAME);
    let mut levels = Vec::with_capacity(frames.len());
    for frame in frames {
        let level = rms(frame);
        if voiced(level, speech) {
            return false;
        }
        levels.push(level);
    }
    !quiet_speech_with_reference(&levels, reference)
}

/// Whether a `part` that an engine found no words in was spoken, judged
/// against the whole `recording`: sound at the level of the speech in it for
/// at least 140 ms within 400 ms. A pause that only holds the room does not.
///
/// The speech level is the one the loudest second reaches. A percentile sinks
/// into the room noise when someone speaks briefly and leaves a long recording
/// running, and the noise would then be compared with itself. The same goes
/// for a single word, so when less than a second stands out from the room,
/// the middle level of what does is used.
pub fn holds_speech(part: &[i16], recording: &[i16]) -> bool {
    const SECOND: usize = 16_000 / FRAME;
    let mut levels: Vec<_> = recording.chunks(FRAME).map(rms).collect();
    if levels.is_empty() {
        return false;
    }
    let room = quiet_threshold(lower_quartile(&mut levels));
    levels.sort_unstable_by(|a, b| b.total_cmp(a));
    let heard = levels.partition_point(|level| *level >= room);
    let speech = if (MIN_FRAMES..SECOND).contains(&heard) {
        levels[heard / 2]
    } else {
        levels[SECOND.min(levels.len()) - 1]
    };
    sustained(part.chunks(FRAME).map(|frame| voiced(rms(frame), speech)))
}

/// Whether a voice stands out from the room noise anywhere in `audio`. A
/// steady fan never does, and typing does not repeat itself like a voice.
pub fn has_voice(audio: &[i16]) -> bool {
    let mut levels: Vec<_> = audio.chunks(FRAME).map(rms).collect();
    !levels.is_empty()
        && speech_offset(audio, true, quiet_threshold(lower_quartile(&mut levels))).is_some()
}

/// Whether a short `clip` may hold a word: 160 ms or more at five times its
/// own quiet level, or a voice that a noisy room nearly covers. Room noise
/// seldom gets there, even with a click from the key.
pub fn may_hold_a_word(clip: &[i16]) -> bool {
    let mut levels: Vec<_> = clip.chunks_exact(FRAME).map(rms).collect();
    if levels.is_empty() {
        return false;
    }
    let fifth = (levels.len() - 1) / 5;
    let quiet = *levels.select_nth_unstable_by(fifth, f32::total_cmp).1;
    let above = levels.iter().filter(|level| **level > 5.0 * quiet).count();
    above >= 8 || has_voice(clip)
}

/// Whether the first words may be missing from a `recording` that `waited` for
/// its microphone: what was said while the device was opening is lost, and a
/// voice is under way as the recording begins, for at least 140 ms of the
/// first 400 ms. So it is in a whole sentence that began at once. A sentence
/// that pauses right there is not noticed.
///
/// Digital zeros are left out, because no room is that quiet. A headset can
/// send them while it is still connecting, and a noise gate while nobody
/// speaks. The two look the same, so a gate leaves the start in doubt even
/// after a pause.
///
/// A voice rises a fifth of the way or more from the quietest tenth of the
/// recording to its loudest 100 ms. A share of the speech level alone, as in
/// [`voiced`], is a level that many rooms reach. Everyone who waits for the
/// microphone and then speaks would seem to have lost something.
pub fn missed_the_start(waited: Duration, recording: &[i16]) -> bool {
    if waited <= RUNNING {
        return false;
    }
    let levels: Vec<_> = recording
        .chunks(FRAME)
        .map(rms)
        .filter(|&level| level > 0.0)
        .collect();
    if levels.len() < MIN_FRAMES {
        return false;
    }
    let mut sorted = levels.clone();
    sorted.sort_unstable_by(f32::total_cmp);
    let (quiet, loud) = (sorted[sorted.len() / 10], sorted[sorted.len() - 5]);
    let voice = quiet + (loud - quiet) / 5.0;
    let begins = levels
        .iter()
        .take(QUIET_WINDOW)
        .map(|&level| level >= voice);
    loud >= SPEECH_FLOOR && sustained(begins)
}

/// The longest audio worth transcribing ahead in one go: 30 s. Speech that
/// runs longer without a closed sentence is left to the pass at release.
pub const MAX_PART: usize = 16_000 * 30;

/// One transcribed word and where it sits in the audio, in samples.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Word {
    pub text: String,
    pub start: usize,
    pub end: usize,
}

/// How many words at the front of `words` belong to sentences that are
/// finished for good, and the sample position to cut the recording at.
///
/// A sentence counts when its last word ends in `.`, `?` or `!` and the word
/// after it starts with a capital, i.e. the model, having heard what came
/// next, still ended the sentence there and began a new one. The final
/// sentence in `words` never counts: with nothing after it, its full stop may
/// only mean the audio ended.
pub fn closed_sentences(words: &[Word]) -> Option<(usize, usize)> {
    let closes = |w: &Word| w.text.ends_with(['.', '?', '!']);
    let opens = |w: &Word| {
        w.text
            .chars()
            .find(|c| c.is_alphanumeric())
            .is_some_and(char::is_uppercase)
    };
    let keep = (1..words.len())
        .rev()
        .find(|&n| closes(&words[n - 1]) && opens(&words[n]))?;
    let (last, next) = (&words[keep - 1], &words[keep]);
    (next.start >= last.end).then_some((keep, (last.end + next.start) / 2))
}

/// The text of a run of words, as the model would have written it.
pub fn text(words: &[Word]) -> String {
    words
        .iter()
        .map(|w| w.text.trim())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Join the transcripts of consecutive parts into one, skipping empty ones.
pub fn stitch(parts: &[String]) -> String {
    parts
        .iter()
        .map(|p| p.trim())
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The end of `text`, at most `max_chars` characters, for a one-line preview
/// of what has been heard so far. A cut never lands inside a word: the first,
/// partial word is dropped and an ellipsis marks that more came before.
pub fn preview_tail(text: &str, max_chars: usize) -> String {
    let text = text.trim();
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_string();
    }
    // One character of the budget goes to the ellipsis.
    let keep = max_chars.saturating_sub(1);
    let start = text
        .char_indices()
        .nth(count - keep)
        .map_or(text.len(), |(at, _)| at);
    let tail = &text[start..];
    // Mid-word unless the character before the cut is a space.
    let whole = text[..start].ends_with(char::is_whitespace);
    let tail = match tail.find(char::is_whitespace) {
        Some(space) if !whole => tail[space..].trim_start(),
        _ => tail.trim_start(),
    };
    format!("…{tail}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn speech(seconds: f32) -> Vec<i16> {
        // A square wave is loud in every frame, which is all the detector reads.
        (0..(16_000.0 * seconds) as usize)
            .map(|n| if n % 40 < 20 { 6_000 } else { -6_000 })
            .collect()
    }

    fn pause(ms: usize) -> Vec<i16> {
        // Faint noise, not digital zero: a real room is never silent.
        (0..16 * ms)
            .map(|n| if n % 2 == 0 { 40 } else { -40 })
            .collect()
    }

    fn audio(parts: &[Vec<i16>]) -> Vec<i16> {
        parts.concat()
    }

    // -- when to look -------------------------------------------------------

    #[test]
    fn a_pause_after_enough_audio_is_reported_where_it_begins() {
        let a = audio(&[speech(3.0), pause(800), speech(1.0)]);
        assert_eq!(pause_start(&a), Some(16_000 * 3));
    }

    #[test]
    fn a_pause_still_in_progress_counts_once_it_is_long_enough() {
        assert_eq!(pause_start(&audio(&[speech(3.0), pause(400)])), None);
        assert_eq!(
            pause_start(&audio(&[speech(3.0), pause(600)])),
            Some(16_000 * 3)
        );
    }

    #[test]
    fn a_brief_gap_between_words_is_not_a_pause() {
        let a = audio(&[speech(3.0), pause(200), speech(3.0)]);
        assert_eq!(pause_start(&a), None);
    }

    #[test]
    fn a_pause_in_the_first_two_seconds_is_not_worth_a_look() {
        let a = audio(&[speech(1.0), pause(800), speech(1.0)]);
        assert_eq!(pause_start(&a), None);
    }

    #[test]
    fn the_latest_pause_wins() {
        let a = audio(&[
            speech(3.0),
            pause(600),
            speech(4.0),
            pause(600),
            speech(1.0),
        ]);
        assert_eq!(pause_start(&a), Some(16_000 * 76 / 10));
    }

    #[test]
    fn incremental_looks_agree_with_a_fresh_scan_even_between_frames() {
        let quieter: Vec<i16> = speech(2.7).into_iter().map(|s| s / 20).collect();
        let audio = audio(&[
            quieter,
            pause(700),
            speech(2.6),
            pause(520),
            speech(0.6),
            pause(1_000),
        ]);
        for step in [4_000, 3_713] {
            let mut levels = Vec::new();
            for end in (step..audio.len()).step_by(step) {
                let part = &audio[..end];
                assert_eq!(pause_start_cached(part, &mut levels), pause_start(part));
                if end >= MIN_AUDIO + MIN_PAUSE_FRAMES * FRAME {
                    assert_eq!(
                        levels,
                        part.chunks_exact(FRAME).map(rms).collect::<Vec<_>>()
                    );
                }
            }
        }
    }

    #[test]
    fn pauses_do_not_depend_on_microphone_level() {
        let loud = audio(&[speech(3.0), pause(800), speech(1.0)]);
        let quiet: Vec<i16> = loud.iter().map(|&s| s / 20).collect();
        assert_eq!(pause_start(&quiet), pause_start(&loud));
    }

    #[test]
    fn one_loud_thump_does_not_turn_speech_into_a_pause() {
        let mut a = audio(&[speech(3.0), speech(1.0)]);
        // 100 ms at full scale, far above the speech around it.
        for s in &mut a[16_000..17_600] {
            *s = if *s > 0 { 32_000 } else { -32_000 };
        }
        assert_eq!(pause_start(&a), None);
    }

    #[test]
    fn room_noise_alone_is_never_a_pause_in_speech() {
        assert_eq!(pause_start(&pause(9_000)), None);
    }

    // -- is the look already the answer -------------------------------------

    #[test]
    fn quiet_after_is_true_only_when_nothing_was_said_since() {
        let done = audio(&[speech(3.0), pause(1_500)]);
        assert!(quiet_after(&done, 16_000 * 3 + 9_600));
        assert!(quiet_after(&done, done.len()));

        let resumed = audio(&[speech(3.0), pause(800), speech(1.0)]);
        assert!(!quiet_after(&resumed, 16_000 * 3 + 9_600));
    }

    #[test]
    fn quiet_resumed_words_invalidate_a_preview_but_a_fan_or_click_does_not() {
        let start = audio(&[speech(2.5), pause(700)]);
        let from = start.len();
        let mut continued = audio(&[start.clone(), pause(350)]);
        // Below 8% of the earlier speech. A sustained rise above the room
        // still needs another pass, even if a preview looked complete.
        continued.extend(vec![300; 3_200]);
        continued.extend(pause(300));
        assert!(!quiet_after(&continued, from));
        let click = audio(&[start, pause(350), vec![300; 640], pause(400)]);
        assert!(quiet_after(&click, from));
        let fan: Vec<_> = (0..100)
            .flat_map(|i| std::iter::repeat_n(60 + (i % 3) * 55, FRAME))
            .collect();
        let recording = audio(&[speech(2.0), fan]);
        assert!(quiet_after(&recording, 32_000));
        assert!(quiet_after(&recording, recording.len() - 15 * FRAME));
    }

    #[test]
    fn a_quiet_word_can_fill_the_entire_tail_after_a_pause() {
        for pause_ms in [500, 650, 800] {
            let heard = audio(&[speech(2.5), pause(pause_ms)]);
            assert!(pause_start(&heard).is_some());
            for frames in [7, 10, 19, 20, 32] {
                let mut recording = heard.clone();
                // 5% of the earlier speech, well above the intervening room.
                recording.extend(vec![300; frames * FRAME]);
                assert!(
                    !quiet_after(&recording, heard.len()),
                    "{pause_ms}ms, {frames} frames"
                );
            }
        }
    }

    #[test]
    fn speech_beyond_a_pause_requires_a_sustained_rise_above_room_noise() {
        let pause = vec![40; MIN_PAUSE_FRAMES * FRAME];
        let beyond = |tail: &[i16]| {
            let mut input = [pause.as_slice(), tail].concat();
            let found = speech_beyond_pause(&input, false).is_some();
            input.reverse();
            assert_eq!(found, speech_beyond_pause(&input, true).is_some());
            found
        };
        assert!(!beyond(&[]));
        assert!(!beyond(&vec![40; 3 * QUIET_WINDOW * FRAME]));
        let mut click = vec![40; QUIET_WINDOW * FRAME];
        click[..2 * FRAME].fill(300);
        assert!(!beyond(&click));
        let noise: Vec<_> = (0..6400)
            .map(|i| if i % 2 == 0 { 300 } else { -300 })
            .collect();
        assert!(!beyond(&noise));
        assert!(!beyond(&[300; 6400]));
        let voice: Vec<_> = (0..7 * FRAME)
            .map(|i| if i % 40 < 20 { 300 } else { -300 })
            .collect();
        assert!(beyond(&voice));
    }

    #[test]
    fn a_quiet_word_inside_the_preview_does_not_count_as_new_speech() {
        let mut heard = audio(&[speech(2.5), pause(600)]);
        heard.extend(vec![300; 8 * FRAME]);
        let from = heard.len();
        heard.extend(pause(80));
        heard.extend(vec![300; 2 * FRAME]); // a single click
        assert!(quiet_after(&heard, from));
    }

    #[test]
    fn quiet_after_only_checks_new_samples_including_partial_frames() {
        // The worker ticks every 250 ms, halfway through a 20 ms frame.
        // Speech before the look must not invalidate a quiet release.
        let heard = speech(3.25);
        assert!(quiet_after(
            &audio(&[heard.clone(), pause(100)]),
            heard.len()
        ));

        // Conversely the last 10 ms can be the only sign of a resumed word.
        let mut recording = audio(&[speech(3.0), pause(600)]);
        let examined = recording.len();
        recording.extend(speech(0.01));
        assert!(!quiet_after(&recording, examined));
    }

    #[test]
    fn voiced_is_a_fraction_of_the_speech_level_and_never_room_noise() {
        assert!(voiced(0.08, 0.08));
        assert!(voiced(0.08 * PAUSE_RATIO, 0.08));
        assert!(!voiced(0.08 * PAUSE_RATIO * 0.99, 0.08));
        // No speech to compare with: nothing is voiced, however it compares.
        assert!(!voiced(0.002, 0.002));
        assert!(!voiced(1.0, SPEECH_FLOOR * 0.99));
    }

    #[test]
    fn quiet_after_refuses_to_judge_audio_without_speech() {
        assert!(!quiet_after(&pause(3_000), 16_000));
    }

    // -- a part without words ----------------------------------------------

    /// Steady noise that is loud enough to pass for speech on its own.
    fn fan(seconds: f32) -> Vec<i16> {
        (0..(16_000.0 * seconds) as usize)
            .map(|n| if n % 2 == 0 { 240 } else { -240 })
            .collect()
    }

    #[test]
    fn a_pause_holds_no_speech_however_briefly_someone_spoke() {
        for seconds in [0.2, 0.9, 5.0, 60.0] {
            let recording = audio(&[speech(seconds), fan(100.0)]);
            assert!(!holds_speech(&fan(20.0), &recording), "{seconds}");
            assert!(holds_speech(&recording[..30 * 16_000], &recording));
        }
    }

    #[test]
    fn a_quieter_voice_is_never_taken_for_the_room() {
        for divisor in [1, 3, 7, 12] {
            let quieter: Vec<i16> = speech(20.0).iter().map(|s| s / divisor).collect();
            for loud in [0.2, 5.0] {
                let recording = audio(&[speech(loud), fan(30.0), quieter.clone()]);
                assert!(holds_speech(&quieter, &recording), "{divisor} {loud}");
            }
        }
    }

    #[test]
    fn a_knock_in_a_pause_is_not_speech_but_a_short_word_is() {
        let recording = audio(&[speech(5.0), fan(60.0)]);
        let with = |seconds| audio(&[fan(10.0), speech(seconds), fan(10.0)]);
        assert!(!holds_speech(&with(0.1), &recording));
        assert!(holds_speech(&with(0.2), &recording));
        // One loud knock does not make the speech look like the room either.
        let knock: Vec<i16> = speech(0.3).iter().map(|s| s * 5).collect();
        let recording = audio(&[knock, speech(5.0), fan(60.0)]);
        assert!(holds_speech(&speech(20.0), &recording));
    }

    #[test]
    fn a_recording_at_one_level_gives_no_reason_to_skip_any_of_it() {
        assert!(holds_speech(&speech(20.0), &speech(70.0)));
        assert!(holds_speech(&fan(20.0), &fan(70.0)));
        // Below the level any speech has, there is nothing to miss.
        assert!(!holds_speech(&pause(20_000), &pause(70_000)));
        assert!(!holds_speech(&[], &[]));
    }

    #[test]
    fn a_voice_is_told_from_a_steady_or_clattering_room() {
        let mut typing = fan(60.0);
        let mut seed = 9u64;
        for key in 0..200 {
            for sample in &mut typing[key * 4_000..][..1_600] {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                *sample = ((seed >> 33) % 8_001) as i16 - 4_000;
            }
        }
        for silent in [vec![], vec![0; 160_000], fan(60.0), typing] {
            assert!(!has_voice(&silent));
        }
        assert!(has_voice(&audio(&[fan(60.0), speech(0.4), fan(10.0)])));
    }

    #[test]
    fn a_short_word_is_told_from_a_press_without_speech() {
        let mut clicks = fan(1.0);
        for at in [8_000, 11_000] {
            clicks[at..at + 400].iter_mut().for_each(|s| *s *= 40);
        }
        for silent in [vec![], vec![0; 16_000], fan(0.1), fan(1.0), clicks] {
            assert!(!may_hold_a_word(&silent));
        }
        // From a quiet room to one that nearly covers the voice.
        for divisor in [1, 4, 6] {
            let word: Vec<i16> = speech(0.3).iter().map(|s| s / divisor).collect();
            let clip = audio(&[fan(0.5), word, fan(0.1)]);
            assert!(may_hold_a_word(&clip), "{divisor}");
        }
    }

    // -- a microphone that opened late --------------------------------------

    const OPENED: Duration = Duration::from_millis(600);

    #[test]
    fn speech_that_is_under_way_when_the_microphone_opens_has_lost_its_start() {
        let after = |ms| audio(&[pause(ms), speech(0.6), pause(300)]);
        for ms in [0, 100, 250] {
            assert!(missed_the_start(OPENED, &after(ms)), "{ms} ms");
            // A running microphone also has what came before the press.
            let running = Duration::from_millis(2);
            assert!(!missed_the_start(running, &after(ms)), "{ms} ms");
        }
        for ms in [300, 600] {
            assert!(!missed_the_start(OPENED, &after(ms)), "{ms} ms");
        }
        let click = audio(&[speech(0.05), pause(550), speech(0.6)]);
        for nothing in [vec![], speech(0.05), pause(900), click] {
            assert!(!missed_the_start(OPENED, &nothing));
        }
    }

    #[test]
    fn digital_zeros_are_not_a_quiet_room() {
        for ms in [30, 100, 310, 900] {
            let zeros = vec![0; ms * 16];
            // From a headset that is still connecting, with a pop or without.
            for pop in [0.0, 0.02] {
                let cut = audio(&[speech(pop), zeros.clone(), speech(0.6), pause(300)]);
                assert!(missed_the_start(OPENED, &cut), "{ms} ms, {pop}");
            }
            // The room is heard before the first word.
            let whole = audio(&[zeros.clone(), pause(400), speech(0.6), pause(300)]);
            assert!(!missed_the_start(OPENED, &whole), "{ms} ms");
            assert!(!missed_the_start(OPENED, &zeros), "{ms} ms");
        }
    }

    /// The samples of a recording in the app's test folder.
    fn recorded(wav: &[u8]) -> Vec<i16> {
        let header = wav.windows(4).position(|name| name == b"data").unwrap() + 8;
        wav[header..]
            .chunks_exact(2)
            .map(|sample| i16::from_le_bytes([sample[0], sample[1]]))
            .collect()
    }

    /// The same with a hiss of this loudness (RMS, 0..1) over it.
    fn with_hiss(clip: &[i16], level: f32) -> Vec<i16> {
        let mut seed = 9u64;
        clip.iter()
            .map(|&sample| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                let hiss = (seed >> 40) as f32 / (1u64 << 23) as f32 - 1.0;
                // Evenly spread values have an RMS of their peak over √3.
                let hiss = hiss * level * 3f32.sqrt() * 32_768.0;
                (f32::from(sample) + hiss) as i16
            })
            .collect()
    }

    #[test]
    fn a_recorded_sentence_shows_whether_its_start_is_missing() {
        // One is close and clear. The other is from a room that is a tenth as
        // loud as the voice, and starts 740 ms before the first word.
        let clear = recorded(include_bytes!(
            "../../../src-tauri/tests/fixtures/harvard_16k.wav"
        ));
        let room = recorded(include_bytes!(
            "../../../src-tauri/tests/fixtures/fleurs-ro-satellite.wav"
        ));
        let missed = |clip: &[i16]| missed_the_start(OPENED, clip);
        // As recorded, and with a hiss at 5 and 10 % of the voice.
        for part in [0.0, 0.05, 0.1] {
            let (clear, room) = (with_hiss(&clear, 0.2 * part), with_hiss(&room, 0.04 * part));
            // Someone who waits for the microphone is quiet for a moment.
            for ms in (300..=700).step_by(100) {
                let from = (740 - ms) * 16;
                assert!(!missed(&room[from..]), "room after {ms} ms, {part}");
                // No room is as quiet as digital zeros.
                let before = with_hiss(&vec![0; ms * 16], 0.2 * part.max(0.01));
                let clear = audio(&[before, clear.clone()]);
                assert!(!missed(&clear), "clear after {ms} ms, {part}");
            }
            for ms in [950, 1_200, 2_000, 2_500, 3_800, 4_500, 5_300, 6_000] {
                assert!(missed(&room[ms * 16..]), "room from {ms} ms, {part}");
            }
            for ms in (0..2_000).step_by(100) {
                let clear = &clear[ms * 16..];
                assert!(missed(clear), "clear from {ms} ms, {part}");
                // A headset can send zeros while it is still connecting.
                let late = audio(&[vec![0; 900 * 16], clear.to_vec()]);
                assert!(missed(&late), "clear from {ms} ms after zeros, {part}");
            }
        }
    }

    // -- what to keep -------------------------------------------------------

    fn words(spec: &[(&str, usize, usize)]) -> Vec<Word> {
        spec.iter()
            .map(|&(text, start, end)| Word {
                text: text.to_string(),
                start,
                end,
            })
            .collect()
    }

    #[test]
    fn sentences_the_model_closed_and_went_past_are_kept() {
        let w = words(&[
            ("First", 0, 100),
            ("one.", 100, 200),
            ("Second", 400, 500),
            ("one.", 500, 600),
            ("Third", 900, 1000),
            ("one.", 1000, 1100),
        ]);
        // The third sentence is last: its full stop may only be the audio ending.
        assert_eq!(closed_sentences(&w), Some((4, 750)));
        assert_eq!(text(&w[..4]), "First one. Second one.");
        assert_eq!(text(&w[4..]), "Third one.");
    }

    #[test]
    fn a_pause_in_the_middle_of_a_sentence_keeps_nothing() {
        // What the model writes when audio stops after "and": a full stop that
        // is not a sentence end. Nothing follows it, so nothing is kept.
        let w = words(&[("day", 0, 100), ("one", 100, 200), ("and.", 200, 300)]);
        assert_eq!(closed_sentences(&w), None);
    }

    #[test]
    fn a_full_stop_followed_by_a_lowercase_word_is_not_a_sentence_end() {
        let w = words(&[
            ("see", 0, 100),
            ("e.g.", 100, 200),
            ("the", 200, 300),
            ("docs.", 300, 400),
        ]);
        assert_eq!(closed_sentences(&w), None);
    }

    #[test]
    fn questions_and_exclamations_close_sentences_too() {
        let w = words(&[("Ready?", 0, 100), ("Go!", 300, 400), ("Now", 600, 700)]);
        assert_eq!(closed_sentences(&w), Some((2, 500)));
    }

    #[test]
    fn overlapping_word_timings_are_not_trusted() {
        let w = words(&[("Done.", 0, 300), ("Next", 200, 400)]);
        assert_eq!(closed_sentences(&w), None);
        assert_eq!(closed_sentences(&[]), None);
    }

    #[test]
    fn a_short_preview_is_shown_whole() {
        assert_eq!(preview_tail("  Hello there. ", 80), "Hello there.");
        assert_eq!(preview_tail("", 80), "");
    }

    #[test]
    fn a_long_preview_keeps_its_last_whole_words() {
        let tail = preview_tail("the release build has to go out on Monday morning", 20);
        assert_eq!(tail, "…on Monday morning");
        assert!(tail.chars().count() <= 20);
        // A cut that lands exactly between two words drops nothing more.
        assert_eq!(preview_tail("one two three", 10), "…two three");
    }

    #[test]
    fn a_preview_is_cut_on_characters_not_bytes() {
        let tail = preview_tail("în fiecare dimineață bem cafea și ceai", 12);
        assert_eq!(tail, "…și ceai");
        // One word longer than the budget is still shown, cut at its start.
        assert_eq!(preview_tail("aaaaaaaaaaaaaaaaaaaa", 5), "…aaaa");
    }

    #[test]
    fn stitch_joins_parts_and_drops_empty_ones() {
        let parts = ["First part.".to_string(), "  ".into(), " Second.".into()];
        assert_eq!(stitch(&parts), "First part. Second.");
        assert_eq!(stitch(&[]), "");
    }
}
