//! Send to Factory: hand a finished transcript to the owner's local Aiescu
//! Factory as an idea.
//!
//! Factory advertises itself with a discovery file it writes on `factory keebye
//! on` (and rewrites on every start, so the port stays current):
//! `<state>/integrations/keebye.json`, where `<state>` is `$FACTORY_STATE_DIR`
//! or `~/.local/share/aiescu-factory`. It names a loopback intake URL and a
//! scoped bearer token:
//!
//! ```json
//! {"version": 1, "url": "http://127.0.0.1:<port>/api/intake", "token": "…", "name": "Aiescu Factory"}
//! ```
//!
//! The file is re-read on every send. The URL must be exactly
//! `http://127.0.0.1:<port>/api/intake`; anything else is refused before a
//! socket opens, so the transcript can only ever reach this Mac. The client
//! ignores proxies and never follows redirects for the same reason.
//!
//! The file may also carry a `tasks` object (`docs/voice-tasks.md`): a second
//! loopback base and its own token, for the voice-tasks routes. It is read
//! here and handed on as a [`TasksOffer`]; `factory_tasks` validates and uses
//! it. A file without one, or with one that is not two strings, is a
//! version-1 file and sends ideas exactly as before.
//!
//! Privacy: audio never gets here — only the polished text. Neither the token
//! nor the text is ever logged; [`Endpoint`]'s `Debug` redacts the token.
//!
//! Factory runs on macOS and Linux only, so the Windows arm is a stub that
//! reports exactly that.

use serde::Serialize;

/// Name shown when the discovery file does not carry one.
pub const DEFAULT_NAME: &str = "Aiescu Factory";

/// What the Settings window shows about Factory. Never carries the token.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct FactoryStatus {
    pub found: bool,
    pub name: Option<String>,
}

/// The discovery file's optional `tasks` object, as written: the base is not
/// yet checked. Only [`crate::factory_tasks`] turns it into something that
/// can be contacted, after the same loopback check the intake URL gets.
#[derive(Clone, PartialEq)]
pub struct TasksOffer {
    pub base: String,
    pub token: String,
    /// The Factory's display name, from the same file.
    pub name: String,
}

impl std::fmt::Debug for TasksOffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TasksOffer")
            .field("base", &self.base)
            .field("token", &"<redacted>")
            .field("name", &self.name)
            .finish()
    }
}

/// True only for `http://127.0.0.1:<port><path>` with a real port and
/// nothing after `path`: no other host, scheme, userinfo, query or suffix.
pub fn is_loopback_route(url: &str, path: &str) -> bool {
    let Some(rest) = url.strip_prefix("http://127.0.0.1:") else {
        return false;
    };
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let (port, rest) = rest.split_at(digits);
    (1..=5).contains(&port.len())
        && port.parse::<u32>().is_ok_and(|p| (1..=65_535).contains(&p))
        && rest == path
}

/// Factory's state folder: `$FACTORY_STATE_DIR` when set and non-empty, else
/// `~/.local/share/aiescu-factory`. Shared with [`crate::transcriber`].
pub fn factory_state_dir_from(
    state_dir: Option<std::ffi::OsString>,
    home: Option<std::path::PathBuf>,
) -> Option<std::path::PathBuf> {
    match state_dir.filter(|d| !d.is_empty()) {
        Some(dir) => Some(dir.into()),
        None => Some(home?.join(".local/share/aiescu-factory")),
    }
}

#[cfg(not(target_os = "windows"))]
pub use imp::{detect, now_iso8601, parse_tasks_offer, send_idea, tasks_offer};

/// The discovery file's `tasks` object. Factory does not run on Windows.
#[cfg(target_os = "windows")]
pub fn tasks_offer() -> Result<Option<TasksOffer>, String> {
    Err("Factory works on macOS and Linux".to_string())
}

#[cfg(target_os = "windows")]
pub fn parse_tasks_offer(_bytes: &[u8]) -> Result<Option<TasksOffer>, String> {
    Err("Factory works on macOS and Linux".to_string())
}

/// Never reached on Windows: no tasks endpoint can exist to send it to.
#[cfg(target_os = "windows")]
pub fn now_iso8601() -> String {
    String::new()
}

#[cfg(target_os = "windows")]
pub fn send_idea(_text: &str) -> Result<String, String> {
    Err("Factory works on macOS and Linux".to_string())
}

#[cfg(target_os = "windows")]
pub fn detect() -> FactoryStatus {
    FactoryStatus {
        found: false,
        name: None,
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    use std::ffi::OsString;
    use std::path::PathBuf;
    use std::sync::OnceLock;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use serde::{Deserialize, Serialize};

    use super::{FactoryStatus, TasksOffer, DEFAULT_NAME};

    /// How long a send may take before the toast says Factory did not answer.
    pub(super) const SEND_TIMEOUT: Duration = Duration::from_secs(3);
    /// Only this exact path on `127.0.0.1` is ever contacted.
    const URL_PATH: &str = "/api/intake";
    const SUPPORTED_VERSION: u64 = 1;

    /// A validated intake endpoint. Constructed only by [`parse_discovery`].
    #[derive(PartialEq)]
    pub(super) struct Endpoint {
        pub(super) url: String,
        pub(super) token: String,
        pub(super) name: String,
        /// The voice-tasks scope, when the file offers one.
        pub(super) tasks: Option<TasksOffer>,
    }

    impl std::fmt::Debug for Endpoint {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("Endpoint")
                .field("url", &self.url)
                .field("token", &"<redacted>")
                .field("name", &self.name)
                .field("tasks", &self.tasks)
                .finish()
        }
    }

    /// Why the discovery file could not be used.
    #[derive(Debug, PartialEq)]
    pub(super) enum DiscoveryError {
        /// No file: Factory was never connected (or `factory keebye off`).
        Missing,
        /// Unreadable, wrong version, or missing fields.
        Invalid,
        /// The URL points anywhere but `127.0.0.1`'s intake route.
        ForeignHost,
    }

    /// Why a send failed, before it is turned into a toast.
    #[derive(Debug, PartialEq)]
    pub(super) enum SendError {
        NotRunning,
        Unauthorized,
        Timeout,
        /// Factory answered with an error; carries its one plain sentence.
        Server(String),
        /// Factory answered with an error but no readable sentence.
        Status(u16),
    }

    #[derive(Deserialize)]
    struct Discovery {
        version: u64,
        url: String,
        token: String,
        #[serde(default)]
        name: Option<String>,
        /// Kept loose on purpose: a `tasks` entry this build cannot read must
        /// not stop ideas from being sent.
        #[serde(default)]
        tasks: Option<serde_json::Value>,
    }

    #[derive(Deserialize)]
    struct TasksEntry {
        base: String,
        token: String,
    }

    #[derive(Serialize)]
    struct Intake<'a> {
        text: &'a str,
        source: &'static str,
        spoken_at: &'a str,
    }

    #[derive(Deserialize)]
    struct Accepted {
        #[serde(default)]
        suggestion: Option<Suggestion>,
    }

    #[derive(Deserialize)]
    struct Suggestion {
        #[serde(default)]
        label: Option<String>,
    }

    #[derive(Deserialize)]
    struct ErrorBody {
        error: String,
    }

    /// `$FACTORY_STATE_DIR/integrations/keebye.json`, else the default state
    /// directory under the home folder.
    pub(super) fn discovery_path_from(
        state_dir: Option<OsString>,
        home: Option<PathBuf>,
    ) -> Option<PathBuf> {
        Some(
            super::factory_state_dir_from(state_dir, home)?
                .join("integrations")
                .join("keebye.json"),
        )
    }

    fn discovery_path() -> Option<PathBuf> {
        discovery_path_from(std::env::var_os("FACTORY_STATE_DIR"), dirs::home_dir())
    }

    /// True only for `http://127.0.0.1:<port>/api/intake` with a real port.
    pub(super) fn is_loopback_intake(url: &str) -> bool {
        super::is_loopback_route(url, URL_PATH)
    }

    pub(super) fn parse_discovery(bytes: &[u8]) -> Result<Endpoint, DiscoveryError> {
        let d: Discovery = serde_json::from_slice(bytes).map_err(|_| DiscoveryError::Invalid)?;
        if d.version != SUPPORTED_VERSION || d.token.trim().is_empty() {
            return Err(DiscoveryError::Invalid);
        }
        if !is_loopback_intake(&d.url) {
            return Err(DiscoveryError::ForeignHost);
        }
        let name = d
            .name
            .map(|n| n.trim().to_string())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| DEFAULT_NAME.to_string());
        let tasks = d
            .tasks
            .and_then(|v| serde_json::from_value::<TasksEntry>(v).ok())
            .filter(|t| !t.token.trim().is_empty())
            .map(|t| TasksOffer {
                base: t.base,
                token: t.token,
                name: name.clone(),
            });
        Ok(Endpoint {
            url: d.url,
            token: d.token,
            name,
            tasks,
        })
    }

    /// The `tasks` object of a discovery file's bytes: `Ok(None)` for a usable
    /// file that offers no tasks scope, `Err` (a sentence for the user) for a
    /// file that cannot be used at all.
    pub fn parse_tasks_offer(bytes: &[u8]) -> Result<Option<TasksOffer>, String> {
        parse_discovery(bytes)
            .map(|endpoint| endpoint.tasks)
            .map_err(|e| discovery_message(&e))
    }

    /// [`parse_tasks_offer`] over the discovery file as it is right now.
    pub fn tasks_offer() -> Result<Option<TasksOffer>, String> {
        load()
            .map(|endpoint| endpoint.tasks)
            .map_err(|e| discovery_message(&e))
    }

    /// The current time as the contract's `spoken_at`.
    pub fn now_iso8601() -> String {
        iso8601_utc(SystemTime::now())
    }

    fn load() -> Result<Endpoint, DiscoveryError> {
        let path = discovery_path().ok_or(DiscoveryError::Missing)?;
        match std::fs::read(&path) {
            Ok(bytes) => parse_discovery(&bytes),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(DiscoveryError::Missing),
            Err(_) => Err(DiscoveryError::Invalid),
        }
    }

    /// Loopback-only client: no proxy (a system or env proxy would otherwise
    /// see the bearer token) and no redirects (which could carry it elsewhere).
    fn client() -> &'static reqwest::Client {
        static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
        CLIENT.get_or_init(|| {
            reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .expect("reqwest client")
        })
    }

    /// POST one idea. `Ok` carries Factory's suggestion label, if any.
    pub(super) async fn send(
        endpoint: &Endpoint,
        text: &str,
        spoken_at: &str,
        timeout: Duration,
    ) -> Result<Option<String>, SendError> {
        // Defense in depth: an `Endpoint` only comes from `parse_discovery`,
        // but the host check is the privacy boundary, so check it again here.
        if !is_loopback_intake(&endpoint.url) {
            return Err(SendError::NotRunning);
        }
        let response = client()
            .post(&endpoint.url)
            .bearer_auth(&endpoint.token)
            .timeout(timeout)
            .json(&Intake {
                text,
                source: "keebye",
                spoken_at,
            })
            .send()
            .await
            .map_err(|e| {
                if e.is_timeout() {
                    SendError::Timeout
                } else {
                    SendError::NotRunning
                }
            })?;
        let status = response.status().as_u16();
        let body = match response.bytes().await {
            Ok(b) => b,
            Err(e) if e.is_timeout() => return Err(SendError::Timeout),
            Err(_) => Default::default(),
        };
        match status {
            202 => Ok(serde_json::from_slice::<Accepted>(&body)
                .ok()
                .and_then(|a| a.suggestion)
                .and_then(|s| s.label)
                .map(|l| l.trim().to_string())
                .filter(|l| !l.is_empty())),
            401 => Err(SendError::Unauthorized),
            _ => Err(serde_json::from_slice::<ErrorBody>(&body)
                .ok()
                .map(|b| b.error.trim().to_string())
                .filter(|e| !e.is_empty())
                .map_or(SendError::Status(status), SendError::Server)),
        }
    }

    /// The toast for a failed send or an unusable discovery file.
    pub(super) fn discovery_message(e: &DiscoveryError) -> String {
        match e {
            DiscoveryError::Missing => "Factory not found — run factory keebye on".to_string(),
            DiscoveryError::Invalid => {
                "Factory's connection file is unreadable — run factory keebye on".to_string()
            }
            DiscoveryError::ForeignHost => {
                "Refused: Factory must run on this Mac (127.0.0.1)".to_string()
            }
        }
    }

    pub(super) fn send_message(e: &SendError) -> String {
        match e {
            SendError::NotRunning => {
                "Factory isn't running. Start it with: factory start".to_string()
            }
            SendError::Unauthorized => "Reconnect: run factory keebye on".to_string(),
            SendError::Timeout => "Factory didn't answer in time — try again".to_string(),
            SendError::Server(sentence) => sentence.clone(),
            SendError::Status(code) => format!("Factory couldn't take that idea (HTTP {code})"),
        }
    }

    pub(super) fn success_message(label: Option<&str>) -> String {
        match label {
            Some(label) => format!("Sent to Factory ✓ · {label}"),
            None => "Sent to Factory ✓".to_string(),
        }
    }

    /// Unix time → `YYYY-MM-DDTHH:MM:SSZ` (UTC).
    pub(super) fn iso8601_utc(t: SystemTime) -> String {
        let secs = t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()) as i64;
        let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
        // Howard Hinnant's civil-from-days.
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = doy - (153 * mp + 2) / 5 + 1;
        let month = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = yoe + era * 400 + i64::from(month <= 2);
        format!(
            "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
            rem / 3_600,
            rem % 3_600 / 60,
            rem % 60
        )
    }

    /// Send `text` to Factory, blocking the calling (session worker) thread
    /// for at most [`SEND_TIMEOUT`]. `Ok` / `Err` are the toast to show.
    pub fn send_idea(text: &str) -> Result<String, String> {
        let endpoint = load().map_err(|e| discovery_message(&e))?;
        let spoken_at = iso8601_utc(SystemTime::now());
        tauri::async_runtime::block_on(send(&endpoint, text, &spoken_at, SEND_TIMEOUT))
            .map(|label| success_message(label.as_deref()))
            .map_err(|e| send_message(&e))
    }

    /// Whether a usable discovery file exists. No network, no token returned.
    pub fn detect() -> FactoryStatus {
        match load() {
            Ok(endpoint) => FactoryStatus {
                found: true,
                name: Some(endpoint.name),
            },
            Err(_) => FactoryStatus {
                found: false,
                name: None,
            },
        }
    }
}

#[cfg(all(test, not(target_os = "windows")))]
mod tests {
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, UNIX_EPOCH};

    use axum::http::{HeaderMap, StatusCode};
    use axum::routing::post;
    use axum::{Json, Router};

    use super::imp::*;

    fn endpoint_json(url: &str) -> String {
        format!(r#"{{"version":1,"url":"{url}","token":"tok-123","name":"Aiescu Factory"}}"#)
    }

    fn endpoint(port: u16) -> Endpoint {
        parse_discovery(endpoint_json(&format!("http://127.0.0.1:{port}/api/intake")).as_bytes())
            .expect("valid discovery")
    }

    /// One request as the fake Factory saw it.
    #[derive(Clone, Debug, Default)]
    struct Seen {
        auth: Option<String>,
        body: Option<serde_json::Value>,
    }

    /// Serve `status` + `body` on an ephemeral loopback port, optionally after
    /// `delay`; returns the port and what the server received.
    async fn fake_factory(
        status: u16,
        body: serde_json::Value,
        delay: Duration,
    ) -> (u16, Arc<Mutex<Seen>>) {
        let seen = Arc::new(Mutex::new(Seen::default()));
        let seen_handler = Arc::clone(&seen);
        let app = Router::new().route(
            "/api/intake",
            post(
                move |headers: HeaderMap, Json(req): Json<serde_json::Value>| {
                    let seen = Arc::clone(&seen_handler);
                    let body = body.clone();
                    async move {
                        *seen.lock().unwrap() = Seen {
                            auth: headers
                                .get("authorization")
                                .and_then(|v| v.to_str().ok())
                                .map(str::to_string),
                            body: Some(req),
                        };
                        tokio::time::sleep(delay).await;
                        (StatusCode::from_u16(status).unwrap(), Json(body))
                    }
                },
            ),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (port, seen)
    }

    #[tokio::test]
    async fn accepted_returns_the_suggestion_label_and_sends_the_contract_body() {
        let reply = serde_json::json!({
            "id": "idea-1",
            "suggestion": {"project": null, "specialist": "seo", "task": null,
                           "label": "SEO · Homepage title check"},
            "message": "Sent to Factory"
        });
        let (port, seen) = fake_factory(202, reply, Duration::ZERO).await;
        let label = send(
            &endpoint(port),
            "check our homepage title",
            "2026-10-13T09:00:00Z",
            Duration::from_secs(3),
        )
        .await
        .expect("accepted");

        assert_eq!(label.as_deref(), Some("SEO · Homepage title check"));
        assert_eq!(
            success_message(label.as_deref()),
            "Sent to Factory ✓ · SEO · Homepage title check"
        );
        let seen = seen.lock().unwrap().clone();
        assert_eq!(seen.auth.as_deref(), Some("Bearer tok-123"));
        assert_eq!(
            seen.body.unwrap(),
            serde_json::json!({"text": "check our homepage title", "source": "keebye",
                               "spoken_at": "2026-10-13T09:00:00Z"})
        );
    }

    #[tokio::test]
    async fn unauthorized_asks_to_reconnect() {
        let (port, _) = fake_factory(
            401,
            serde_json::json!({"error": "Bad token."}),
            Duration::ZERO,
        )
        .await;
        let err = send(&endpoint(port), "idea", "t", Duration::from_secs(3))
            .await
            .unwrap_err();
        assert_eq!(err, SendError::Unauthorized);
        assert_eq!(send_message(&err), "Reconnect: run factory keebye on");
    }

    #[tokio::test]
    async fn other_errors_show_the_servers_sentence() {
        let (port, _) = fake_factory(
            503,
            serde_json::json!({"error": "Factory is starting."}),
            Duration::ZERO,
        )
        .await;
        let err = send(&endpoint(port), "idea", "t", Duration::from_secs(3))
            .await
            .unwrap_err();
        assert_eq!(send_message(&err), "Factory is starting.");
    }

    #[tokio::test]
    async fn an_error_without_a_sentence_names_the_status() {
        let (port, _) = fake_factory(500, serde_json::json!({}), Duration::ZERO).await;
        let err = send(&endpoint(port), "idea", "t", Duration::from_secs(3))
            .await
            .unwrap_err();
        assert_eq!(
            send_message(&err),
            "Factory couldn't take that idea (HTTP 500)"
        );
    }

    #[tokio::test]
    async fn a_slow_factory_times_out() {
        let (port, _) = fake_factory(202, serde_json::json!({}), Duration::from_secs(2)).await;
        let err = send(&endpoint(port), "idea", "t", Duration::from_millis(200))
            .await
            .unwrap_err();
        assert_eq!(err, SendError::Timeout);
    }

    #[tokio::test]
    async fn nothing_listening_means_not_running() {
        // Bind then drop to get a port nobody is listening on.
        let port = {
            let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            l.local_addr().unwrap().port()
        };
        let err = send(&endpoint(port), "idea", "t", Duration::from_secs(3))
            .await
            .unwrap_err();
        assert_eq!(err, SendError::NotRunning);
        assert_eq!(
            send_message(&err),
            "Factory isn't running. Start it with: factory start"
        );
    }

    #[test]
    fn only_the_loopback_intake_url_is_accepted() {
        assert!(is_loopback_intake("http://127.0.0.1:8765/api/intake"));
        for url in [
            "http://evil.example:8765/api/intake",
            "http://localhost:8765/api/intake",
            "https://127.0.0.1:8765/api/intake",
            "http://127.0.0.1/api/intake",
            "http://127.0.0.1:0/api/intake",
            "http://127.0.0.1:70000/api/intake",
            "http://127.0.0.1:8765@evil.example/api/intake",
            "http://127.0.0.1:8765/api/intake/../admin",
            "http://127.0.0.1:8765/api/other",
            "http://127.0.0.1:8765/api/intake?x=1",
            "http://127.0.0.1.evil.example:8765/api/intake",
            "http://0.0.0.0:8765/api/intake",
        ] {
            assert!(!is_loopback_intake(url), "{url} must be refused");
        }
    }

    #[test]
    fn a_foreign_host_in_the_discovery_file_is_refused() {
        let err = parse_discovery(endpoint_json("http://evil.example:80/api/intake").as_bytes())
            .unwrap_err();
        assert_eq!(err, DiscoveryError::ForeignHost);
        assert_eq!(
            discovery_message(&err),
            "Refused: Factory must run on this Mac (127.0.0.1)"
        );
    }

    #[test]
    fn invalid_discovery_files_are_rejected() {
        for bad in [
            "",
            "{}",
            r#"{"version":2,"url":"http://127.0.0.1:1/api/intake","token":"t"}"#,
            r#"{"version":1,"url":"http://127.0.0.1:1/api/intake","token":"  "}"#,
            r#"{"version":1,"url":"http://127.0.0.1:1/api/intake"}"#,
        ] {
            assert_eq!(
                parse_discovery(bad.as_bytes()).unwrap_err(),
                DiscoveryError::Invalid,
                "{bad}"
            );
        }
    }

    #[test]
    fn a_missing_name_falls_back_and_debug_redacts_the_token() {
        let e = parse_discovery(
            br#"{"version":1,"url":"http://127.0.0.1:9/api/intake","token":"secret-tok"}"#,
        )
        .unwrap();
        assert_eq!(e.name, "Aiescu Factory");
        assert!(!format!("{e:?}").contains("secret-tok"));
    }

    #[test]
    fn a_file_without_tasks_is_a_version_1_file() {
        let e = parse_discovery(endpoint_json("http://127.0.0.1:9/api/intake").as_bytes()).unwrap();
        assert_eq!(e.tasks, None);
        assert_eq!(
            parse_tasks_offer(endpoint_json("http://127.0.0.1:9/api/intake").as_bytes()),
            Ok(None)
        );
    }

    #[test]
    fn the_tasks_object_is_read_and_its_token_is_redacted() {
        let file = br#"{"version":1,"url":"http://127.0.0.1:9/api/intake","token":"intake-tok",
            "name":"My Factory",
            "tasks":{"base":"http://127.0.0.1:9/api/keebye","token":"tasks-tok"}}"#;
        let e = parse_discovery(file).unwrap();
        assert_eq!(e.url, "http://127.0.0.1:9/api/intake");
        assert_eq!(e.token, "intake-tok");
        let offer = e.tasks.clone().expect("tasks offered");
        assert_eq!(offer.base, "http://127.0.0.1:9/api/keebye");
        assert_eq!(offer.token, "tasks-tok");
        assert_eq!(offer.name, "My Factory");
        let debug = format!("{e:?} {offer:?}");
        assert!(!debug.contains("tasks-tok") && !debug.contains("intake-tok"));
    }

    #[test]
    fn an_unreadable_tasks_object_never_breaks_the_idea_path() {
        for tasks in [
            "null",
            "true",
            "[]",
            "{}",
            r#"{"base":"http://127.0.0.1:9/api/keebye"}"#,
            r#"{"base":"http://127.0.0.1:9/api/keebye","token":"  "}"#,
            r#"{"base":7,"token":"t"}"#,
        ] {
            let file = format!(
                r#"{{"version":1,"url":"http://127.0.0.1:9/api/intake","token":"t","tasks":{tasks}}}"#
            );
            let e = parse_discovery(file.as_bytes()).expect(tasks);
            assert_eq!(e.url, "http://127.0.0.1:9/api/intake", "{tasks}");
            assert_eq!(e.tasks, None, "{tasks}");
        }
        // A base that points elsewhere is kept as written and refused by
        // `factory_tasks`; ideas still go to the loopback intake.
        let file = br#"{"version":1,"url":"http://127.0.0.1:9/api/intake","token":"t",
            "tasks":{"base":"http://evil.example/api/keebye","token":"x"}}"#;
        assert!(is_loopback_intake(&parse_discovery(file).unwrap().url));
    }

    #[test]
    fn a_file_that_cannot_send_ideas_offers_no_tasks_either() {
        assert_eq!(
            parse_tasks_offer(b"{}"),
            Err(
                "Factory's connection file is unreadable \u{2014} run factory keebye on"
                    .to_string()
            )
        );
    }

    #[test]
    fn discovery_path_honours_factory_state_dir() {
        assert_eq!(
            discovery_path_from(Some("/tmp/fs".into()), Some(PathBuf::from("/Users/me"))),
            Some(PathBuf::from("/tmp/fs/integrations/keebye.json"))
        );
        assert_eq!(
            discovery_path_from(None, Some(PathBuf::from("/Users/me"))),
            Some(PathBuf::from(
                "/Users/me/.local/share/aiescu-factory/integrations/keebye.json"
            ))
        );
        assert_eq!(
            discovery_path_from(Some("".into()), Some(PathBuf::from("/h"))),
            Some(PathBuf::from(
                "/h/.local/share/aiescu-factory/integrations/keebye.json"
            ))
        );
    }

    #[test]
    fn spoken_at_is_iso8601_utc() {
        assert_eq!(iso8601_utc(UNIX_EPOCH), "1970-01-01T00:00:00Z");
        assert_eq!(
            iso8601_utc(UNIX_EPOCH + Duration::from_secs(1_791_882_000)),
            "2026-10-13T09:00:00Z"
        );
        assert_eq!(
            iso8601_utc(UNIX_EPOCH + Duration::from_secs(951_782_400)),
            "2000-02-29T00:00:00Z"
        );
    }

    #[test]
    fn missing_file_points_at_the_connect_command() {
        assert_eq!(
            discovery_message(&DiscoveryError::Missing),
            "Factory not found — run factory keebye on"
        );
        assert_eq!(success_message(None), "Sent to Factory ✓");
    }
}
