//! Cloud transcription: the one path where audio leaves the machine.
//!
//! Off by default and Pro-only. When the account picks the `cloud` engine, an
//! utterance is sent as a WAV to Keebye's backend, which relays it to a speech
//! provider and answers with the text. Nothing here stores audio or text.
//!
//! This module is the HTTP client only. Choosing the engine and the Pro gate
//! live in `app_state`. A user who picks the cloud engine has chosen not to
//! run a model on the device, so a failure here is an error, not a fallback.
use std::time::Duration;

use serde::Deserialize;

/// The `code` the backend puts on the 429 that means the month's minutes are
/// gone. Its other 429s (rate limit, too many requests in flight) pass.
const LIMIT_CODE: &str = "KEEBYE_CLOUD_STT_LIMIT_EXCEEDED";

/// Path of the transcription route, under the backend base URL.
pub const TRANSCRIBE_PATH: &str = "/api/keebye/stt/transcribe";

/// Why a cloud transcription did not return text. There is no on-device
/// fallback: the session shows this to the user as "Couldn't transcribe: …".
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloudError {
    /// HTTP 402: the account has no active Keebye Pro plan.
    NeedsPro,
    /// HTTP 429 with the monthly-limit code: this month's cloud minutes are
    /// used up.
    LimitReached,
    /// Anything else: offline, timeout, the service is off or failing, or the
    /// session is no longer valid.
    Unavailable(String),
}

impl std::fmt::Display for CloudError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CloudError::NeedsPro => write!(f, "cloud transcription needs Keebye Pro"),
            CloudError::LimitReached => write!(
                f,
                "your cloud minutes for this month are used up. Pick an on-device engine in Settings to keep dictating"
            ),
            CloudError::Unavailable(why) => {
                write!(f, "the cloud did not answer ({why}). Check your connection and try again")
            }
        }
    }
}

impl std::error::Error for CloudError {}

/// 16 kHz mono 16-bit PCM WAV bytes for `samples`.
pub fn wav_16k_mono(samples: &[i16]) -> Vec<u8> {
    const SR: u32 = 16_000;
    let data_len = (samples.len() * 2) as u32;
    let mut buf = Vec::with_capacity(44 + data_len as usize);
    buf.extend_from_slice(b"RIFF");
    buf.extend_from_slice(&(36 + data_len).to_le_bytes());
    buf.extend_from_slice(b"WAVE");
    buf.extend_from_slice(b"fmt ");
    buf.extend_from_slice(&16u32.to_le_bytes()); // PCM fmt chunk size
    buf.extend_from_slice(&1u16.to_le_bytes()); // audio format = PCM
    buf.extend_from_slice(&1u16.to_le_bytes()); // channels = mono
    buf.extend_from_slice(&SR.to_le_bytes()); // sample rate
    buf.extend_from_slice(&(SR * 2).to_le_bytes()); // byte rate = SR * block align
    buf.extend_from_slice(&2u16.to_le_bytes()); // block align = channels * 2
    buf.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    buf.extend_from_slice(b"data");
    buf.extend_from_slice(&data_len.to_le_bytes());
    for &s in samples {
        buf.extend_from_slice(&s.to_le_bytes());
    }
    buf
}

/// How long to wait for the answer: a floor for the round trip plus a share of
/// the clip's length, capped so a held key never leaves the pill waiting for
/// minutes. Past this the dictation fails with a message.
pub fn timeout_for(samples: usize) -> Duration {
    let clip_secs = samples as u64 / 16_000;
    Duration::from_secs((12 + clip_secs / 3).min(75))
}

/// The language to ask for, or `None` to let the service detect it. Only a
/// plain code such as `en` or `pt-BR` is ever sent.
pub fn language_param(setting: &str) -> Option<&str> {
    let code = setting.trim();
    let plain = !code.is_empty()
        && code.len() <= 8
        && code != "auto"
        && code.chars().all(|c| c.is_ascii_alphabetic() || c == '-');
    plain.then_some(code)
}

/// The client for cloud transcription. It has no default timeout: each request
/// sets its own from the clip's length.
pub fn client() -> &'static reqwest::Client {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    CLIENT.get_or_init(reqwest::Client::new)
}

#[derive(Deserialize)]
struct Envelope {
    data: Option<Transcript>,
}

#[derive(Deserialize)]
struct Refusal {
    code: Option<String>,
}

#[derive(Deserialize)]
struct Transcript {
    text: String,
}

/// Send one utterance and return its transcript (possibly empty).
pub async fn transcribe(
    client: &reqwest::Client,
    base_url: &str,
    token: &str,
    wav: Vec<u8>,
    language: Option<&str>,
    timeout: Duration,
) -> Result<String, CloudError> {
    let mut request = client
        .post(format!(
            "{}{TRANSCRIBE_PATH}",
            base_url.trim_end_matches('/')
        ))
        .bearer_auth(token)
        .header(reqwest::header::CONTENT_TYPE, "audio/wav")
        .timeout(timeout)
        .body(wav);
    if let Some(language) = language {
        request = request.query(&[("language", language)]);
    }
    let response = request
        .send()
        .await
        .map_err(|e| CloudError::Unavailable(describe(&e)))?;
    match response.status().as_u16() {
        200 => response
            .json::<Envelope>()
            .await
            .ok()
            .and_then(|body| body.data)
            .map(|data| data.text.trim().to_string())
            .ok_or_else(|| CloudError::Unavailable("unreadable answer".into())),
        402 => Err(CloudError::NeedsPro),
        429 => {
            let code = response.json::<Refusal>().await.ok().and_then(|r| r.code);
            if code.as_deref() == Some(LIMIT_CODE) {
                Err(CloudError::LimitReached)
            } else {
                Err(CloudError::Unavailable("busy".into()))
            }
        }
        status => Err(CloudError::Unavailable(format!("HTTP {status}"))),
    }
}

/// A short reason with no URL in it, so nothing about the request is logged.
fn describe(error: &reqwest::Error) -> String {
    if error.is_timeout() {
        "timed out".into()
    } else if error.is_connect() {
        "could not connect".into()
    } else {
        "network error".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        body::Bytes,
        http::{HeaderMap, StatusCode, Uri},
        routing::post,
        Json, Router,
    };
    use std::sync::{Arc, Mutex};

    #[derive(Default, Clone)]
    struct Seen {
        auth: Option<String>,
        content_type: Option<String>,
        language: Option<String>,
        body: Vec<u8>,
    }

    /// A one-route backend answering `status` with `body`, recording what it got.
    async fn backend(status: u16, body: serde_json::Value) -> (String, Arc<Mutex<Seen>>) {
        let seen = Arc::new(Mutex::new(Seen::default()));
        let record = Arc::clone(&seen);
        let app = Router::new().route(
            TRANSCRIBE_PATH,
            post(move |headers: HeaderMap, uri: Uri, bytes: Bytes| {
                let record = Arc::clone(&record);
                let body = body.clone();
                async move {
                    let header = |name: &str| {
                        headers
                            .get(name)
                            .and_then(|v| v.to_str().ok())
                            .map(str::to_string)
                    };
                    *record.lock().unwrap() = Seen {
                        auth: header("authorization"),
                        content_type: header("content-type"),
                        language: uri
                            .query()
                            .and_then(|q| q.strip_prefix("language="))
                            .map(str::to_string),
                        body: bytes.to_vec(),
                    };
                    (StatusCode::from_u16(status).unwrap(), Json(body))
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (url, seen)
    }

    async fn call(url: &str, language: Option<&str>) -> Result<String, CloudError> {
        transcribe(
            client(),
            url,
            "tok",
            wav_16k_mono(&[1, -2, 3]),
            language,
            Duration::from_secs(5),
        )
        .await
    }

    #[test]
    fn wav_has_a_pcm_header_and_the_samples() {
        let wav = wav_16k_mono(&[1, -2]);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..16], b"WAVEfmt ");
        assert_eq!(u32::from_le_bytes(wav[24..28].try_into().unwrap()), 16_000);
        assert_eq!(u16::from_le_bytes(wav[22..24].try_into().unwrap()), 1);
        assert_eq!(u32::from_le_bytes(wav[40..44].try_into().unwrap()), 4);
        assert_eq!(&wav[44..], &[1, 0, 0xfe, 0xff]);
        assert_eq!(wav_16k_mono(&[]).len(), 44);
    }

    #[test]
    fn the_wait_grows_with_the_clip_and_is_capped() {
        assert_eq!(timeout_for(0), Duration::from_secs(12));
        assert_eq!(timeout_for(16_000 * 30), Duration::from_secs(22));
        assert_eq!(timeout_for(16_000 * 300), Duration::from_secs(75));
    }

    #[test]
    fn only_a_plain_language_code_is_sent() {
        assert_eq!(language_param("en"), Some("en"));
        assert_eq!(language_param(" pt-BR "), Some("pt-BR"));
        assert_eq!(language_param("auto"), None);
        assert_eq!(language_param(""), None);
        assert_eq!(language_param("en&x=1"), None);
        assert_eq!(language_param("averyverylongvalue"), None);
    }

    #[tokio::test]
    async fn sends_the_wav_with_the_token_and_returns_the_text() {
        let (url, seen) = backend(200, serde_json::json!({"success": true, "data": {"text": " git status ", "durationMs": 900}})).await;
        assert_eq!(call(&url, Some("en")).await, Ok("git status".to_string()));
        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen.auth.as_deref(), Some("Bearer tok"));
        assert_eq!(seen.content_type.as_deref(), Some("audio/wav"));
        assert_eq!(seen.language.as_deref(), Some("en"));
        assert_eq!(seen.body, wav_16k_mono(&[1, -2, 3]));
    }

    #[tokio::test]
    async fn leaves_the_language_out_when_there_is_none() {
        let (url, seen) = backend(
            200,
            serde_json::json!({"success": true, "data": {"text": "", "durationMs": 0}}),
        )
        .await;
        assert_eq!(call(&url, None).await, Ok(String::new()));
        assert_eq!(seen.lock().unwrap().language, None);
    }

    #[tokio::test]
    async fn maps_plan_and_limit_answers() {
        let (url, _) = backend(402, serde_json::json!({"success": false})).await;
        assert_eq!(call(&url, None).await, Err(CloudError::NeedsPro));
        let (url, _) = backend(429, serde_json::json!({"success": false, "error": "Monthly cloud transcription limit of 600 minutes reached", "code": "KEEBYE_CLOUD_STT_LIMIT_EXCEEDED"})).await;
        assert_eq!(call(&url, None).await, Err(CloudError::LimitReached));
        // Rate limiting and the in-flight cap are not the monthly limit.
        for code in ["KEEBYE_CLOUD_STT_BUSY", "KEEBYE_CLOUD_STT_RATE_LIMITED"] {
            let (url, _) = backend(429, serde_json::json!({"success": false, "code": code})).await;
            assert_eq!(
                call(&url, None).await,
                Err(CloudError::Unavailable("busy".into()))
            );
        }
    }

    #[tokio::test]
    async fn everything_else_is_unavailable() {
        for status in [401, 403, 500, 502, 503] {
            let (url, _) = backend(status, serde_json::json!({"success": false})).await;
            assert_eq!(
                call(&url, None).await,
                Err(CloudError::Unavailable(format!("HTTP {status}")))
            );
        }
        let (url, _) = backend(200, serde_json::json!({"success": true})).await;
        assert_eq!(
            call(&url, None).await,
            Err(CloudError::Unavailable("unreadable answer".into()))
        );
        // Nothing listening.
        assert!(matches!(
            call("http://127.0.0.1:9", None).await,
            Err(CloudError::Unavailable(_))
        ));
    }
}
