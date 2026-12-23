//! Integration tests for the resumable, checksum-verified model downloader.
//!
//! These never touch the network: a local `axum` server on an ephemeral port
//! serves a fixed 1 MiB blob (with `Range` support and request recording).

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::get;
use axum::Router;
use sha2::{Digest, Sha256};
use tokio::net::TcpListener;

use keebye_lib::model_fetch::{download_model, ModelFile, ModelManifest};

/// Deterministic 1 MiB blob (LCG-generated so tests are reproducible).
fn make_blob() -> Vec<u8> {
    let mut v = vec![0u8; 1 << 20];
    let mut x: u32 = 0x1234_5678;
    for b in v.iter_mut() {
        x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        *b = (x >> 24) as u8;
    }
    v
}

fn sha256_hex(data: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(data);
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

#[derive(Clone)]
struct AppState {
    blob: Arc<Vec<u8>>,
    /// Records the `Range` header (if any) of each request.
    records: Arc<Mutex<Vec<Option<String>>>>,
}

async fn serve_blob(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let range = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .map(std::string::ToString::to_string);
    state.records.lock().unwrap().push(range.clone());

    let blob = state.blob.as_ref();
    let total = blob.len();

    if let Some(r) = range {
        if let Some(start) = r
            .strip_prefix("bytes=")
            .map(|s| s.trim_end_matches('-'))
            .and_then(|s| s.parse::<usize>().ok())
        {
            let body = blob[start..].to_vec();
            let len = body.len();
            return Response::builder()
                .status(StatusCode::PARTIAL_CONTENT)
                .header(header::CONTENT_LENGTH, len)
                .header(
                    header::CONTENT_RANGE,
                    format!("bytes {start}-{}/{total}", total - 1),
                )
                .header(header::ACCEPT_RANGES, "bytes")
                .body(Body::from(body))
                .unwrap();
        }
    }

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_LENGTH, total)
        .header(header::ACCEPT_RANGES, "bytes")
        .body(Body::from(blob.clone()))
        .unwrap()
}

/// Spawn the test server on an ephemeral port; returns its address and the
/// shared request recorder.
async fn spawn_server(blob: Arc<Vec<u8>>) -> (SocketAddr, Arc<Mutex<Vec<Option<String>>>>) {
    let records = Arc::new(Mutex::new(Vec::new()));
    let state = AppState {
        blob,
        records: records.clone(),
    };
    let app = Router::new()
        .route("/blob", get(serve_blob))
        .with_state(state);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app.into_make_service())
            .await
            .unwrap();
    });
    (addr, records)
}

static DIR_SEQ: AtomicU64 = AtomicU64::new(0);

fn unique_dir() -> PathBuf {
    let n = DIR_SEQ.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "keebye_mf_{}_{}_{n}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn cleanup(dir: &PathBuf) {
    std::fs::remove_dir_all(dir).ok();
}

#[tokio::test]
async fn full_download_verifies_checksum() {
    let blob = Arc::new(make_blob());
    let (addr, _records) = spawn_server(blob.clone()).await;
    let dir = unique_dir();

    let manifest = ModelManifest {
        name: "test".to_string(),
        files: vec![ModelFile {
            url: format!("http://{addr}/blob"),
            sha256: sha256_hex(&blob),
            size: blob.len() as u64,
            rel_path: "sub/blob.bin".to_string(),
        }],
    };

    download_model(&manifest, &dir, |_, _, _| {})
        .await
        .expect("download should succeed");

    let out = dir.join("sub/blob.bin");
    assert!(out.exists(), "final file must exist");
    assert_eq!(std::fs::read(&out).unwrap(), *blob, "bytes must match");
    assert!(
        !dir.join("sub/blob.bin.partial").exists(),
        "partial must be gone after success"
    );

    cleanup(&dir);
}

#[tokio::test]
async fn repair_fetches_only_the_damaged_file_and_keeps_good_neighbors() {
    let blob = Arc::new(make_blob());
    let (addr, requests) = spawn_server(blob.clone()).await;
    let dir = unique_dir();
    let bundle = ModelManifest {
        name: "repair".into(),
        files: ["encoder", "decoder", "vocabulary"]
            .iter()
            .map(|name| ModelFile {
                // A request for either intact neighbor will fail.
                url: format!(
                    "http://{addr}/{}",
                    if *name == "decoder" { "blob" } else { "wrong" }
                ),
                sha256: sha256_hex(&blob),
                size: blob.len() as u64,
                rel_path: name.to_string(),
            })
            .collect(),
    };
    for file in &bundle.files {
        std::fs::write(dir.join(&file.rel_path), &*blob).unwrap();
    }
    let mut damaged = (*blob).clone();
    damaged[1234] ^= 1;
    std::fs::write(dir.join("decoder"), &damaged).unwrap();
    assert!(keebye_lib::model_fetch::manifest_present(&dir, &bundle));
    assert!(!keebye_lib::model_fetch::verify_installed_files(&dir, &bundle).unwrap());
    assert!(requests.lock().unwrap().is_empty());
    assert_eq!(std::fs::read(dir.join("decoder")).unwrap(), damaged);
    download_model(&bundle, &dir, |_, _, _| {}).await.unwrap();
    assert!(keebye_lib::model_fetch::verify_installed_files(&dir, &bundle).unwrap());
    assert_eq!(*requests.lock().unwrap(), vec![None]);
    cleanup(&dir);
}

#[tokio::test]
async fn unexpected_byte_counts_never_promote_the_file_or_overrun_progress() {
    let blob = Arc::new(make_blob());
    let (addr, _) = spawn_server(blob.clone()).await;
    for size in [blob.len() - 1, blob.len() + 1] {
        let dir = unique_dir();
        let manifest = ModelManifest {
            name: "test".to_string(),
            files: vec![ModelFile {
                url: format!("http://{addr}/blob"),
                sha256: sha256_hex(&blob),
                size: size as u64,
                rel_path: "blob.bin".to_string(),
            }],
        };
        let res = download_model(&manifest, &dir, |_, received, expected| {
            assert!(received <= expected);
        })
        .await;
        assert!(res.is_err());
        assert!(!dir.join("blob.bin").exists());
        cleanup(&dir);
    }
}

#[tokio::test]
async fn resumes_from_partial() {
    let blob = Arc::new(make_blob());
    let (addr, records) = spawn_server(blob.clone()).await;
    let dir = unique_dir();

    // Pre-seed the first 300 KiB into the .partial.
    let prefix = 300 * 1024; // 307200
    std::fs::write(dir.join("blob.bin.partial"), &blob[..prefix]).unwrap();

    let manifest = ModelManifest {
        name: "test".to_string(),
        files: vec![ModelFile {
            url: format!("http://{addr}/blob"),
            sha256: sha256_hex(&blob),
            size: blob.len() as u64,
            rel_path: "blob.bin".to_string(),
        }],
    };

    download_model(&manifest, &dir, |_, _, _| {})
        .await
        .expect("resume should succeed");

    let recs = records.lock().unwrap();
    assert!(
        recs.iter().any(|r| r.as_deref() == Some("bytes=307200-")),
        "expected a Range request from byte 307200, got {recs:?}"
    );

    let out = dir.join("blob.bin");
    assert_eq!(
        std::fs::read(&out).unwrap(),
        *blob,
        "resumed bytes must match"
    );
    assert!(!dir.join("blob.bin.partial").exists());

    cleanup(&dir);
}

#[tokio::test]
async fn checksum_mismatch_deletes_partial() {
    let blob = Arc::new(make_blob());
    let (addr, _records) = spawn_server(blob.clone()).await;
    let dir = unique_dir();

    let manifest = ModelManifest {
        name: "test".to_string(),
        files: vec![ModelFile {
            url: format!("http://{addr}/blob"),
            // Deliberately wrong.
            sha256: "0".repeat(64),
            size: blob.len() as u64,
            rel_path: "blob.bin".to_string(),
        }],
    };

    let err = download_model(&manifest, &dir, |_, _, _| {})
        .await
        .expect_err("mismatch must error");
    assert!(
        err.to_string().contains("checksum mismatch"),
        "unexpected error: {err}"
    );

    assert!(!dir.join("blob.bin").exists(), "target must be deleted");
    assert!(
        !dir.join("blob.bin.partial").exists(),
        "partial must be deleted"
    );

    cleanup(&dir);
}

#[tokio::test]
async fn stalled_body_keeps_partial_then_resumes_with_range() {
    use futures_util::StreamExt;
    use keebye_lib::model_fetch::download_model_with_read_timeout;
    use std::time::Duration;

    let blob = Arc::new(make_blob());
    let prefix = 16 * 1024;
    let records = Arc::new(Mutex::new(Vec::new()));
    let state = AppState {
        blob: blob.clone(),
        records: records.clone(),
    };
    let app = Router::new()
        .route(
            "/blob",
            get(
                move |State(state): State<AppState>, headers: HeaderMap| async move {
                    if headers.contains_key(header::RANGE) {
                        return serve_blob(State(state), headers).await;
                    }
                    state.records.lock().unwrap().push(None);
                    let partial = state.blob[..prefix].to_vec();
                    let stream =
                        futures_util::stream::once(async move { Ok::<_, std::io::Error>(partial) })
                            .chain(futures_util::stream::pending());
                    Response::builder()
                        .header(header::CONTENT_LENGTH, state.blob.len())
                        .body(Body::from_stream(stream))
                        .unwrap()
                },
            ),
        )
        .with_state(state);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let dir = unique_dir();
    let manifest = ModelManifest {
        name: "stall".into(),
        files: vec![ModelFile {
            url: format!("http://{addr}/blob"),
            sha256: sha256_hex(&blob),
            size: blob.len() as u64,
            rel_path: "blob.bin".into(),
        }],
    };
    // Outer deadline is a test watchdog, never the downloader's total timeout.
    let err = tokio::time::timeout(
        Duration::from_secs(5),
        download_model_with_read_timeout(&manifest, &dir, |_, _, _| {}, Duration::from_millis(400)),
    )
    .await
    .expect("read inactivity must end the stalled download")
    .unwrap_err();
    assert!(
        err.chain().any(|cause| cause
            .downcast_ref::<reqwest::Error>()
            .is_some_and(|e| e.is_timeout())),
        "{err:#}"
    );
    assert!(!dir.join("blob.bin").exists());
    assert_eq!(
        std::fs::read(dir.join("blob.bin.partial")).unwrap(),
        blob[..prefix]
    );
    download_model_with_read_timeout(&manifest, &dir, |_, _, _| {}, Duration::from_secs(3))
        .await
        .expect("retry should resume and verify checksum");
    assert_eq!(
        *records.lock().unwrap(),
        vec![None, Some(format!("bytes={prefix}-"))]
    );
    assert_eq!(std::fs::read(dir.join("blob.bin")).unwrap(), *blob);
    assert!(!dir.join("blob.bin.partial").exists());
    server.abort();
    cleanup(&dir);
}
