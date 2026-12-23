//! Final decoding for long recordings. The cut is model-specific. Never let
//! one missing voiced part turn the rest into a valid instruction. A part in
//! which nobody spoke has no words to miss: a pause must not cost the rest.
use keebye_core::{gain, segment};

pub(super) const LIMIT: usize = 45 * 16_000;

/// Return offsets in the original capture. Keep ordinary inputs on the
/// original one-pass path, including any silence the engine handles itself.
pub(super) fn voiced(
    samples: &[i16],
    cut: impl Fn(&[i16]) -> usize,
) -> impl Iterator<Item = (usize, &[i16])> {
    let split = samples.len() > LIMIT;
    let mut at = 0;
    std::iter::from_fn(move || {
        while at < samples.len() {
            let start = at;
            let rest = &samples[at..];
            let length = if rest.len() <= LIMIT {
                rest.len()
            } else {
                cut(rest)
            };
            assert!((1..=LIMIT).contains(&length));
            at += length;
            let part = &rest[..length];
            if !split || !gain::is_silent(part) {
                return Some((start, part));
            }
        }
        None
    })
}

pub(super) fn transcribe(
    engine: &str,
    samples: &[i16],
    cut: impl Fn(&[i16]) -> usize,
    mut decode: impl FnMut(&[i16]) -> anyhow::Result<String>,
) -> anyhow::Result<String> {
    if samples.len() <= LIMIT {
        return decode(samples);
    }
    let mut parts = Vec::new();
    let mut lost = false;
    for (_, part) in voiced(samples, cut) {
        let text = decode(part)?;
        if text.trim().is_empty() {
            lost |= segment::holds_speech(part, samples);
        } else {
            parts.push(text);
        }
        anyhow::ensure!(!lost || parts.is_empty(), missed(engine));
    }
    // Not one word: the session reports that. But it may hold sentences from
    // earlier in the recording, which must not pass for all that was said.
    anyhow::ensure!(!lost || !segment::has_voice(samples), missed(engine));
    Ok(segment::stitch(&parts))
}

pub(super) fn missed(engine: &str) -> String {
    format!("{engine} missed part of the recording. Try shorter sections.")
}

/// Recordings for the tests of both engines that cut long ones.
#[cfg(test)]
pub(super) mod takes {
    const SECOND: usize = 16_000;

    /// A voice, which is loud in every frame. Its level tells who speaks.
    pub fn voice(level: i16, seconds: f32) -> Vec<i16> {
        (0..(seconds * SECOND as f32) as usize)
            .map(|n| if n % 40 < 20 { level } else { -level })
            .collect()
    }

    /// Room noise, as an engine gets it after gain normalisation.
    pub fn room(seconds: f32) -> Vec<i16> {
        let mut seed = 5u64;
        (0..(seconds * SECOND as f32) as usize)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                ((seed >> 33) % 481) as i16 - 240
            })
            .collect()
    }

    pub const CALL: i16 = 6_000;
    pub const ANA: i16 = 5_000;

    /// What an engine writes for `part`: nothing for room noise.
    pub fn heard(part: &[i16]) -> Vec<(&'static str, usize)> {
        [("Call", CALL), ("Ana.", ANA)]
            .into_iter()
            .filter_map(|(word, level)| {
                let at = part.iter().position(|s| *s == level)?;
                Some((word, at))
            })
            .collect()
    }

    /// Dictations with a long stretch in which nobody speaks.
    pub fn with_pauses() -> Vec<(&'static str, Vec<i16>, &'static str)> {
        let both = || [voice(CALL, 5.0), voice(ANA, 5.0)].concat();
        vec![
            (
                "a pause between two sentences",
                [voice(CALL, 5.0), room(110.0), voice(ANA, 5.0)].concat(),
                "Call Ana.",
            ),
            ("thinking first", [room(40.0), both()].concat(), "Call Ana."),
            (
                "left on until the five-minute limit",
                [both(), room(290.0)].concat(),
                "Call Ana.",
            ),
            (
                "one short word, then left on",
                [voice(CALL, 0.3), room(100.0)].concat(),
                "Call",
            ),
        ]
    }

    /// Someone speaks at `level` of the voice before, for longer than any part.
    pub fn with_quieter_speaker(level: f32) -> Vec<i16> {
        let quieter = (f32::from(CALL) * level) as i16;
        [
            voice(CALL, 5.0),
            room(3.0),
            voice(quieter - 1, 70.0),
            room(3.0),
        ]
        .concat()
    }
}
