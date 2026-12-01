//! Decisions for the Factory transcriber endpoint (`POST /transcribe`).
//!
//! Factory forwards a phone recording to Keebye, which transcribes it on this
//! Mac and answers with text. The shell owns the socket; every yes/no about a
//! request lives here so it can be tested without one:
//!
//! - [`authorized`]: the `Authorization: Bearer <token>` header, compared in
//!   constant time.
//! - [`is_wav`]: the `Content-Type` must be WAV.
//! - [`MAX_BODY_BYTES`]: bodies over 2 MB are refused.
//! - [`decode_wav`]: mono PCM16 at 16 kHz, or 44.1 / 48 kHz resampled to 16 kHz.
//!   Anything else is unsupported media.
//!
//! Each refusal is a [`Rejection`] carrying its HTTP status and one plain
//! sentence for the `{"error": …}` body.

/// Largest request body accepted, in bytes (2 MB).
pub const MAX_BODY_BYTES: usize = 2 * 1024 * 1024;

/// Sample rate the speech engines take.
pub const TARGET_RATE: u32 = 16_000;

/// Input rates accepted besides [`TARGET_RATE`]; they are resampled.
const RESAMPLED_RATES: [u32; 2] = [44_100, 48_000];

/// Why a request was not transcribed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rejection {
    /// Missing or wrong bearer token.
    Unauthorized,
    /// Body larger than [`MAX_BODY_BYTES`].
    TooLarge,
    /// Not a WAV, or a WAV that is not mono PCM16 at a supported rate.
    UnsupportedMedia,
    /// Another request is being transcribed.
    Busy,
    /// The speech model is not ready yet.
    ModelLoading,
    /// This build cannot transcribe for Factory (the Windows stub).
    Unavailable,
    /// The engine failed on this audio.
    Failed,
}

impl Rejection {
    /// HTTP status for the response.
    pub fn status(self) -> u16 {
        match self {
            Rejection::Unauthorized => 401,
            Rejection::TooLarge => 413,
            Rejection::UnsupportedMedia => 415,
            Rejection::Busy | Rejection::ModelLoading | Rejection::Unavailable => 503,
            Rejection::Failed => 500,
        }
    }

    /// The one plain sentence for the `{"error": …}` body.
    pub fn message(self) -> &'static str {
        match self {
            Rejection::Unauthorized => "Keebye did not recognise this token.",
            Rejection::TooLarge => "The recording is larger than 2 MB.",
            Rejection::UnsupportedMedia => "Send a mono 16-bit WAV recorded at 16, 44.1 or 48 kHz.",
            Rejection::Busy => "Keebye is busy, try again.",
            Rejection::ModelLoading => "Keebye's speech model is loading, try again in a moment.",
            Rejection::Unavailable => "Keebye can't transcribe for Factory on this computer yet.",
            Rejection::Failed => "Keebye could not transcribe this recording.",
        }
    }
}

/// Byte-wise equality that takes the same time wherever the inputs differ.
/// Only the length can leak, and tokens have a fixed length.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Whether an `Authorization` header value carries exactly `token`.
pub fn authorized(header: Option<&str>, token: &str) -> bool {
    let Some(value) = header else {
        return false;
    };
    let Some((scheme, presented)) = value.trim().split_once(' ') else {
        return false;
    };
    !token.is_empty()
        && scheme.eq_ignore_ascii_case("bearer")
        && constant_time_eq(presented.trim().as_bytes(), token.as_bytes())
}

/// Whether a `Content-Type` header names WAV (parameters are ignored).
pub fn is_wav(content_type: Option<&str>) -> bool {
    let Some(value) = content_type else {
        return false;
    };
    let mime = value.split(';').next().unwrap_or("").trim();
    ["audio/wav", "audio/x-wav", "audio/wave", "audio/vnd.wave"]
        .iter()
        .any(|m| mime.eq_ignore_ascii_case(m))
}

/// Length of 16 kHz audio in milliseconds.
pub fn duration_ms(samples_16k: usize) -> u64 {
    samples_16k as u64 * 1_000 / u64::from(TARGET_RATE)
}

fn u16_at(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?))
}

/// Decode a RIFF/WAVE body into 16 kHz mono i16 samples.
pub fn decode_wav(bytes: &[u8]) -> Result<Vec<i16>, Rejection> {
    const BAD: Rejection = Rejection::UnsupportedMedia;
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(BAD);
    }
    let mut format: Option<(u16, u16, u32, u16)> = None;
    let mut pos = 12;
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = u32_at(bytes, pos + 4).ok_or(BAD)? as usize;
        let body = pos + 8;
        match id {
            b"fmt " => {
                let tag = u16_at(bytes, body).ok_or(BAD)?;
                let channels = u16_at(bytes, body + 2).ok_or(BAD)?;
                let rate = u32_at(bytes, body + 4).ok_or(BAD)?;
                let bits = u16_at(bytes, body + 14).ok_or(BAD)?;
                // WAVE_FORMAT_EXTENSIBLE carries the real tag in its sub-format.
                let tag = if tag == 0xFFFE {
                    u16_at(bytes, body + 24).ok_or(BAD)?
                } else {
                    tag
                };
                format = Some((tag, channels, rate, bits));
            }
            b"data" => {
                let (tag, channels, rate, bits) = format.ok_or(BAD)?;
                if tag != 1 || channels != 1 || bits != 16 {
                    return Err(BAD);
                }
                // Streaming writers leave the size at 0 or u32::MAX; take what
                // arrived.
                let end = body.saturating_add(size).min(bytes.len());
                let samples: Vec<i16> = bytes[body..end]
                    .chunks_exact(2)
                    .map(|p| i16::from_le_bytes([p[0], p[1]]))
                    .collect();
                return match rate {
                    TARGET_RATE => Ok(samples),
                    r if RESAMPLED_RATES.contains(&r) => Ok(resample_to_16k(&samples, r)),
                    _ => Err(BAD),
                };
            }
            _ => {}
        }
        // Chunks are padded to an even length.
        pos = body.saturating_add(size).saturating_add(size & 1);
    }
    Err(BAD)
}

/// Downsample to 16 kHz by averaging the input samples that fall in each
/// output sample's window: a box low-pass and decimation in one pass, enough
/// for speech.
fn resample_to_16k(input: &[i16], rate: u32) -> Vec<i16> {
    let (rate, target) = (u64::from(rate), u64::from(TARGET_RATE));
    let out_len = (input.len() as u64 * target / rate) as usize;
    (0..out_len as u64)
        .map(|i| {
            let start = (i * rate / target) as usize;
            let end = (((i + 1) * rate / target) as usize).clamp(start + 1, input.len());
            let window = &input[start..end];
            let sum: i64 = window.iter().map(|&s| i64::from(s)).sum();
            (sum / window.len() as i64) as i16
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav(rate: u32, channels: u16, bits: u16, tag: u16, samples: &[i16]) -> Vec<u8> {
        let data: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut b = Vec::new();
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
        b.extend_from_slice(b"WAVE");
        b.extend_from_slice(b"fmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&tag.to_le_bytes());
        b.extend_from_slice(&channels.to_le_bytes());
        b.extend_from_slice(&rate.to_le_bytes());
        b.extend_from_slice(&(rate * u32::from(channels) * 2).to_le_bytes());
        b.extend_from_slice(&(channels * 2).to_le_bytes());
        b.extend_from_slice(&bits.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&(data.len() as u32).to_le_bytes());
        b.extend_from_slice(&data);
        b
    }

    #[test]
    fn bearer_token_must_match_exactly() {
        assert!(authorized(Some("Bearer s3cret"), "s3cret"));
        assert!(authorized(Some("bearer s3cret"), "s3cret"));
        for bad in [
            None,
            Some(""),
            Some("s3cret"),
            Some("Basic s3cret"),
            Some("Bearer s3cre"),
            Some("Bearer s3cretX"),
            Some("Bearer "),
        ] {
            assert!(!authorized(bad, "s3cret"), "{bad:?}");
        }
        assert!(
            !authorized(Some("Bearer "), ""),
            "an empty token never matches"
        );
    }

    #[test]
    fn constant_time_eq_compares_whole_inputs() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"ab"));
    }

    #[test]
    fn only_wav_content_types_are_accepted() {
        assert!(is_wav(Some("audio/wav")));
        assert!(is_wav(Some("Audio/X-WAV; codecs=1")));
        assert!(is_wav(Some("audio/wave")));
        for bad in [None, Some(""), Some("audio/mpeg"), Some("application/json")] {
            assert!(!is_wav(bad), "{bad:?}");
        }
    }

    #[test]
    fn mono_pcm16_at_16k_decodes_unchanged() {
        let samples = [0i16, 1, -1, i16::MAX, i16::MIN];
        assert_eq!(
            decode_wav(&wav(16_000, 1, 16, 1, &samples)).unwrap(),
            samples.to_vec()
        );
    }

    #[test]
    fn extra_chunks_before_data_are_skipped() {
        let mut b = wav(16_000, 1, 16, 1, &[7, 8]);
        // Insert an odd-sized LIST chunk (padded) between fmt and data.
        let list = [b"LIST".as_slice(), &3u32.to_le_bytes(), b"abc\0"].concat();
        b.splice(36..36, list);
        assert_eq!(decode_wav(&b).unwrap(), vec![7, 8]);
    }

    #[test]
    fn higher_rates_are_resampled_to_16k() {
        let one_second_48k = vec![1000i16; 48_000];
        let out = decode_wav(&wav(48_000, 1, 16, 1, &one_second_48k)).unwrap();
        assert_eq!(out.len(), 16_000);
        assert!(out.iter().all(|&s| s == 1000));

        let one_second_44k = vec![-500i16; 44_100];
        let out = decode_wav(&wav(44_100, 1, 16, 1, &one_second_44k)).unwrap();
        assert_eq!(out.len(), 16_000);
        assert!(out.iter().all(|&s| s == -500));
        assert_eq!(duration_ms(out.len()), 1_000);
    }

    #[test]
    fn unsupported_wavs_are_refused() {
        for bytes in [
            Vec::new(),
            b"not a wav at all".to_vec(),
            wav(16_000, 2, 16, 1, &[0, 0]),            // stereo
            wav(16_000, 1, 8, 1, &[0]),                // 8-bit
            wav(16_000, 1, 32, 3, &[0, 0]),            // float
            wav(22_050, 1, 16, 1, &[0, 0]),            // unsupported rate
            wav(16_000, 1, 16, 1, &[])[..36].to_vec(), // no data chunk
        ] {
            assert_eq!(decode_wav(&bytes), Err(Rejection::UnsupportedMedia));
        }
    }

    #[test]
    fn rejections_map_to_the_contract_statuses() {
        assert_eq!(Rejection::Unauthorized.status(), 401);
        assert_eq!(Rejection::TooLarge.status(), 413);
        assert_eq!(Rejection::UnsupportedMedia.status(), 415);
        assert_eq!(Rejection::Busy.status(), 503);
        assert_eq!(Rejection::Busy.message(), "Keebye is busy, try again.");
        assert_eq!(Rejection::ModelLoading.status(), 503);
        assert!(Rejection::ModelLoading.message().contains("loading"));
        assert_eq!(Rejection::Unavailable.status(), 503);
    }
}
