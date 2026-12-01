//! Factory transcriber: a loopback-only `POST /transcribe` endpoint so the
//! owner's local Aiescu Factory can turn a phone recording into text with
//! Keebye's on-device speech engine.
//!
//! While Send to Factory is on, Keebye listens on `127.0.0.1` at a random free
//! port and advertises it in `<state>/integrations/keebye-transcriber.json`
//! (`<state>` resolved exactly as [`crate::dispatch`] resolves it), written 0600
//! inside a 0700 folder:
//!
//! ```json
//! {"version": 1, "url": "http://127.0.0.1:<port>/transcribe", "token": "…"}
//! ```
//!
//! The token is 32 random bytes, new for every listener. Turning the setting
//! off, or quitting, stops the listener and removes the file.
//!
//! Requests: `Authorization: Bearer <token>`, `Content-Type: audio/wav`, at most
//! 2 MB; answered `200 {"text", "duration_ms"}` (`duration_ms` is the audio's
//! length) or `{"error": "<plain sentence>"}` with 401 / 413 / 415 / 503. Every
//! check is a decision in [`keebye_core::transcribe_request`]; this module only
//! moves bytes. One request runs at a time: a second one while the first is
//! transcribing gets 503 "Keebye is busy, try again".
//!
//! The actual speech work is behind [`Transcriber`], so the endpoint is tested
//! with a fake (see `tests/transcriber_endpoint.rs`) and the app plugs in the
//! session worker's engine.
//!
//! Privacy: neither the token, the audio nor the text is ever logged.

use std::ffi::OsString;
use std::io;
use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use keebye_core::transcribe_request::{self as request, Rejection};
use serde::Serialize;
use tokio::sync::oneshot;

/// Discovery file name inside `<state>/integrations/`.
pub const DISCOVERY_FILE: &str = "keebye-transcriber.json";

/// Turns 16 kHz mono PCM16 into text. Called on a blocking thread, one request
/// at a time.
pub trait Transcriber: Send + Sync + 'static {
    fn transcribe(&self, samples_16k_mono: Vec<i16>) -> Result<String, Rejection>;
}

/// A running listener. Dropping it stops the listener.
pub struct Server {
    port: u16,
    token: String,
    shutdown: Option<oneshot::Sender<()>>,
}

impl std::fmt::Debug for Server {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Server")
            .field("port", &self.port)
            .field("token", &"<redacted>")
            .finish()
    }
}

impl Server {
    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/transcribe", self.port)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
    }
}

struct Shared {
    token: String,
    busy: AtomicBool,
    transcriber: Arc<dyn Transcriber>,
}

/// Releases the one-at-a-time slot however the request ends.
struct BusyGuard<'a>(&'a AtomicBool);

impl Drop for BusyGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

#[derive(Serialize)]
struct Transcript {
    text: String,
    duration_ms: u64,
}

#[derive(Serialize)]
struct ErrorBody {
    error: &'static str,
}

fn reject(r: Rejection) -> Response {
    let status = StatusCode::from_u16(r.status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    (status, Json(ErrorBody { error: r.message() })).into_response()
}

fn header_str(headers: &HeaderMap, name: header::HeaderName) -> Option<&str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

async fn transcribe(State(shared): State<Arc<Shared>>, headers: HeaderMap, body: Body) -> Response {
    match handle(&shared, &headers, body).await {
        Ok(t) => (StatusCode::OK, Json(t)).into_response(),
        Err(r) => reject(r),
    }
}

/// How much of a body that is too large is still read (and thrown away)
/// before it is refused: 16 MB.
const DRAIN_LIMIT: usize = 8 * request::MAX_BODY_BYTES;

/// Read a body of at most `max` bytes. `refused` says the request already
/// declared more than that.
///
/// A body that is too large is not kept, but it is read to its end (up to
/// [`DRAIN_LIMIT`]) before the 413 goes out. Answering while the client is
/// still sending closes the socket under it: the client then sees a reset
/// connection instead of the refusal, or sees the refusal only sometimes.
async fn read_body(body: Body, max: usize, refused: bool) -> Result<Vec<u8>, Rejection> {
    use futures_util::StreamExt;
    let mut stream = body.into_data_stream();
    let mut bytes = Vec::new();
    let mut seen = 0usize;
    while let Some(chunk) = stream.next().await {
        let Ok(chunk) = chunk else {
            return Err(Rejection::TooLarge);
        };
        seen += chunk.len();
        if seen > DRAIN_LIMIT {
            break;
        }
        if refused || seen > max {
            bytes = Vec::new();
        } else {
            bytes.extend_from_slice(&chunk);
        }
    }
    if refused || seen > max {
        return Err(Rejection::TooLarge);
    }
    Ok(bytes)
}

async fn handle(shared: &Shared, headers: &HeaderMap, body: Body) -> Result<Transcript, Rejection> {
    if !request::authorized(header_str(headers, header::AUTHORIZATION), &shared.token) {
        return Err(Rejection::Unauthorized);
    }
    if !request::is_wav(header_str(headers, header::CONTENT_TYPE)) {
        return Err(Rejection::UnsupportedMedia);
    }
    let declared = header_str(headers, header::CONTENT_LENGTH).and_then(|v| v.parse::<u64>().ok());
    let too_large = declared.is_some_and(|n| n > request::MAX_BODY_BYTES as u64);
    let bytes = read_body(body, request::MAX_BODY_BYTES, too_large).await?;
    let samples = request::decode_wav(&bytes)?;
    if shared
        .busy
        .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
        .is_err()
    {
        return Err(Rejection::Busy);
    }
    let _slot = BusyGuard(&shared.busy);
    let duration_ms = request::duration_ms(samples.len());
    let transcriber = Arc::clone(&shared.transcriber);
    let text = tokio::task::spawn_blocking(move || transcriber.transcribe(samples))
        .await
        .map_err(|_| Rejection::Failed)??;
    Ok(Transcript { text, duration_ms })
}

/// Bind `127.0.0.1:<random free port>` and serve until the [`Server`] drops.
pub fn start(token: String, transcriber: Arc<dyn Transcriber>) -> io::Result<Server> {
    let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    let shared = Arc::new(Shared {
        token: token.clone(),
        busy: AtomicBool::new(false),
        transcriber,
    });
    let app = Router::new()
        .route("/transcribe", post(transcribe))
        .with_state(shared);
    let (tx, rx) = oneshot::channel::<()>();
    tauri::async_runtime::spawn(async move {
        let listener = match tokio::net::TcpListener::from_std(listener) {
            Ok(l) => l,
            Err(e) => {
                eprintln!("keebye: Factory transcriber could not listen: {e}");
                return;
            }
        };
        let shutdown = async {
            let _ = rx.await;
        };
        if let Err(e) = axum::serve(listener, app)
            .with_graceful_shutdown(shutdown)
            .await
        {
            eprintln!("keebye: Factory transcriber stopped: {e}");
        }
    });
    Ok(Server {
        port,
        token,
        shutdown: Some(tx),
    })
}

/// 32 random bytes, hex-encoded.
pub fn new_token() -> io::Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes).map_err(|e| io::Error::other(e.to_string()))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// `<state>/integrations/keebye-transcriber.json`, `<state>` being
/// `$FACTORY_STATE_DIR` or `~/.local/share/aiescu-factory`.
pub fn discovery_path_from(state_dir: Option<OsString>, home: Option<PathBuf>) -> Option<PathBuf> {
    Some(
        crate::dispatch::factory_state_dir_from(state_dir, home)?
            .join("integrations")
            .join(DISCOVERY_FILE),
    )
}

pub fn discovery_path() -> Option<PathBuf> {
    discovery_path_from(std::env::var_os("FACTORY_STATE_DIR"), dirs::home_dir())
}

#[derive(Serialize)]
struct Discovery<'a> {
    version: u32,
    url: &'a str,
    token: &'a str,
}

/// Write the discovery file: 0600, in a 0700 folder, replaced atomically.
pub fn write_discovery(path: &Path, url: &str, token: &str) -> io::Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| io::Error::other("discovery path has no folder"))?;
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    let body = serde_json::to_vec(&Discovery {
        version: 1,
        url,
        token,
    })
    .map_err(io::Error::other)?;
    let tmp = path.with_extension("json.tmp");
    let _ = std::fs::remove_file(&tmp);
    {
        use std::io::Write;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp)?;
        file.write_all(&body)?;
        file.sync_all()?;
    }
    std::fs::rename(&tmp, path)
}

/// Remove the discovery file; a missing file is fine.
pub fn remove_discovery(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_32_random_bytes() {
        let (a, b) = (new_token().unwrap(), new_token().unwrap());
        assert_eq!(a.len(), 64);
        assert!(a.bytes().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    #[test]
    fn discovery_lives_next_to_factorys_own_file() {
        assert_eq!(
            discovery_path_from(Some("/tmp/fs".into()), Some(PathBuf::from("/Users/me"))),
            Some(PathBuf::from(
                "/tmp/fs/integrations/keebye-transcriber.json"
            ))
        );
        assert_eq!(
            discovery_path_from(None, Some(PathBuf::from("/Users/me"))),
            Some(PathBuf::from(
                "/Users/me/.local/share/aiescu-factory/integrations/keebye-transcriber.json"
            ))
        );
    }

    #[test]
    fn debug_redacts_the_token() {
        struct Never;
        impl Transcriber for Never {
            fn transcribe(&self, _: Vec<i16>) -> Result<String, Rejection> {
                Err(Rejection::Failed)
            }
        }
        let server = start("secret-token".into(), Arc::new(Never)).unwrap();
        assert!(!format!("{server:?}").contains("secret-token"));
    }
}
