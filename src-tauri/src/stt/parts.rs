//! Final decoding for long recordings. The cut is model-specific. Never let
//! one missing voiced part turn the rest into a valid instruction.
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
    for (_, part) in voiced(samples, cut) {
        let text = decode(part)?;
        anyhow::ensure!(
            !text.trim().is_empty(),
            "{engine} missed part of the recording. Try shorter sections."
        );
        parts.push(text);
    }
    Ok(segment::stitch(&parts))
}
