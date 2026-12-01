//! The Factory transcriber endpoint over a real loopback socket, with a fake
//! [`Transcriber`] in place of the speech model.

use std::path::PathBuf;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use keebye_core::transcribe_request::Rejection;
use keebye_lib::transcriber::{self, Server, Transcriber};

const TOKEN: &str = "test-token-0123456789abcdef0123456789abcdef";

fn fixture() -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/harvard_16k.wav");
    std::fs::read(path).expect("fixture WAV")
}

/// A mono PCM16 WAV of `samples` at `rate`.
fn wav(rate: u32, channels: u16, samples: &[i16]) -> Vec<u8> {
    let data: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
    let mut b = Vec::new();
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&channels.to_le_bytes());
    b.extend_from_slice(&rate.to_le_bytes());
    b.extend_from_slice(&(rate * u32::from(channels) * 2).to_le_bytes());
    b.extend_from_slice(&(channels * 2).to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&(data.len() as u32).to_le_bytes());
    b.extend_from_slice(&data);
    b
}

/// Records how many samples it was given and answers with `reply`.
struct Fake {
    reply: Result<String, Rejection>,
    seen: Mutex<Vec<usize>>,
    /// When set, each call waits for one message before answering.
    gate: Option<Mutex<mpsc::Receiver<()>>>,
}

impl Fake {
    fn answering(reply: Result<&str, Rejection>) -> Arc<Fake> {
        Arc::new(Fake {
            reply: reply.map(str::to_string),
            seen: Mutex::new(Vec::new()),
            gate: None,
        })
    }
}

impl Transcriber for Fake {
    fn transcribe(&self, samples: Vec<i16>) -> Result<String, Rejection> {
        self.seen.lock().unwrap().push(samples.len());
        if let Some(gate) = &self.gate {
            let _ = gate.lock().unwrap().recv_timeout(Duration::from_secs(10));
        }
        self.reply.clone()
    }
}

fn serve(fake: Arc<Fake>) -> Server {
    transcriber::start(TOKEN.to_string(), fake).expect("listener starts")
}

async fn post(
    server: &Server,
    auth: Option<&str>,
    content_type: &str,
    body: Vec<u8>,
) -> (u16, serde_json::Value) {
    let mut req = reqwest::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .post(server.url())
        .header("content-type", content_type)
        .body(body);
    if let Some(auth) = auth {
        req = req.header("authorization", auth);
    }
    let res = req.send().await.expect("request");
    let status = res.status().as_u16();
    (status, res.json().await.unwrap_or(serde_json::Value::Null))
}

fn bearer() -> String {
    format!("Bearer {TOKEN}")
}

#[tokio::test]
async fn transcribes_the_fixture_wav() {
    let fake = Fake::answering(Ok("the birch canoe slid on the smooth planks"));
    let server = serve(Arc::clone(&fake));
    assert!(server.url().starts_with("http://127.0.0.1:"));
    assert!(server.url().ends_with("/transcribe"));

    let wav = fixture();
    let (status, body) = post(&server, Some(&bearer()), "audio/wav", wav.clone()).await;

    assert_eq!(status, 200, "{body}");
    assert_eq!(body["text"], "the birch canoe slid on the smooth planks");
    let samples = fake.seen.lock().unwrap()[0];
    assert!(samples > 16_000, "fixture is longer than a second");
    assert_eq!(body["duration_ms"], (samples as u64 * 1000 / 16_000));
}

#[tokio::test]
async fn resamples_48k_to_16k() {
    let fake = Fake::answering(Ok("hi"));
    let server = serve(Arc::clone(&fake));
    let (status, body) = post(
        &server,
        Some(&bearer()),
        "audio/wav",
        wav(48_000, 1, &[0; 48_000]),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body["duration_ms"], 1000);
    assert_eq!(fake.seen.lock().unwrap()[0], 16_000);
}

#[tokio::test]
async fn a_missing_or_wrong_token_is_401() {
    let fake = Fake::answering(Ok("never"));
    let server = serve(Arc::clone(&fake));
    for auth in [None, Some("Bearer nope"), Some(TOKEN)] {
        let (status, body) = post(&server, auth, "audio/wav", fixture()).await;
        assert_eq!(status, 401, "{auth:?}");
        assert!(body["error"].as_str().is_some_and(|e| !e.is_empty()));
    }
    assert!(
        fake.seen.lock().unwrap().is_empty(),
        "nothing was transcribed"
    );
}

#[tokio::test]
async fn a_body_over_2_mb_is_413() {
    let fake = Fake::answering(Ok("never"));
    let server = serve(Arc::clone(&fake));
    let big = wav(16_000, 1, &vec![0i16; 1_100_000]);
    assert!(big.len() > 2 * 1024 * 1024);
    let (status, body) = post(&server, Some(&bearer()), "audio/wav", big).await;
    assert_eq!(status, 413);
    assert_eq!(body["error"], "The recording is larger than 2 MB.");
    assert!(fake.seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn non_wav_or_unsupported_audio_is_415() {
    let fake = Fake::answering(Ok("never"));
    let server = serve(Arc::clone(&fake));
    let (status, _) = post(&server, Some(&bearer()), "audio/mpeg", fixture()).await;
    assert_eq!(status, 415);
    let (status, _) = post(
        &server,
        Some(&bearer()),
        "audio/wav",
        wav(16_000, 2, &[0; 64]),
    )
    .await;
    assert_eq!(status, 415, "stereo");
    let (status, body) = post(
        &server,
        Some(&bearer()),
        "audio/wav",
        wav(22_050, 1, &[0; 64]),
    )
    .await;
    assert_eq!(status, 415, "22.05 kHz");
    assert!(body["error"].as_str().unwrap().contains("WAV"));
    assert!(fake.seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_second_request_while_one_runs_is_503_busy() {
    let (release, gate) = mpsc::channel();
    let fake = Arc::new(Fake {
        reply: Ok("first".to_string()),
        seen: Mutex::new(Vec::new()),
        gate: Some(Mutex::new(gate)),
    });
    let server = Arc::new(serve(Arc::clone(&fake)));

    let first = {
        let server = Arc::clone(&server);
        tokio::spawn(async move { post(&server, Some(&bearer()), "audio/wav", fixture()).await })
    };
    // Wait until the first request is inside the transcriber.
    for _ in 0..200 {
        if !fake.seen.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(fake.seen.lock().unwrap().len(), 1);

    let (status, body) = post(&server, Some(&bearer()), "audio/wav", fixture()).await;
    assert_eq!(status, 503);
    assert_eq!(body["error"], "Keebye is busy, try again.");

    release.send(()).unwrap();
    let (status, body) = first.await.unwrap();
    assert_eq!((status, body["text"].as_str()), (200, Some("first")));

    // The slot is free again.
    release.send(()).unwrap();
    let (status, _) = post(&server, Some(&bearer()), "audio/wav", fixture()).await;
    assert_eq!(status, 200);
}

#[tokio::test]
async fn a_model_still_loading_is_503() {
    let server = serve(Fake::answering(Err(Rejection::ModelLoading)));
    let (status, body) = post(&server, Some(&bearer()), "audio/wav", fixture()).await;
    assert_eq!(status, 503);
    assert!(body["error"].as_str().unwrap().contains("loading"));
}

#[tokio::test]
async fn dropping_the_server_stops_listening() {
    let server = serve(Fake::answering(Ok("x")));
    let url = server.url();
    drop(server);
    tokio::time::sleep(Duration::from_millis(100)).await;
    let res = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_secs(2))
        .build()
        .unwrap()
        .post(url)
        .send()
        .await;
    assert!(res.is_err(), "nothing listens after drop");
}

#[test]
fn discovery_file_is_private_and_removable() {
    let root = std::env::temp_dir().join(format!("keebye-transcriber-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let path = transcriber::discovery_path_from(Some(root.clone().into()), None).unwrap();

    transcriber::write_discovery(&path, "http://127.0.0.1:4321/transcribe", TOKEN).unwrap();
    let written: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(
        written,
        serde_json::json!({"version": 1, "url": "http://127.0.0.1:4321/transcribe", "token": TOKEN})
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(path.parent().unwrap()), 0o700);
    }

    // Rewriting (a new port on the next start) replaces it in place.
    transcriber::write_discovery(&path, "http://127.0.0.1:9999/transcribe", "other").unwrap();
    assert!(std::fs::read_to_string(&path).unwrap().contains("9999"));

    transcriber::remove_discovery(&path).unwrap();
    assert!(!path.exists());
    transcriber::remove_discovery(&path).expect("removing twice is fine");
    let _ = std::fs::remove_dir_all(&root);
}
