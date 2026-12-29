//! Sign-in and plan state, using a browser-delegated auth flow.
//!
//! The app never handles credentials. "Continue with Google / Email" opens the
//! hosted login page (`{frontend}/auth/desktop`) in the system browser with a
//! single-use CSRF `state` nonce; the website authenticates and redirects to
//! `keebye://auth/callback?token=<jwt>&email=…&state=…`. We validate the nonce,
//! verify the JWT with the backend, keep the token in the macOS Keychain
//! (Credential Manager on Windows), and proactively refresh it. The token never
//! crosses into a webview — all authed HTTP happens here in Rust.
//!
//! Core dictation is available to every signed-in account. Only a verified
//! Keebye Pro entitlement unlocks premium models. Cached identity and
//! entitlement survive offline launches; only a definitive 401 ends the session.

use crate::entitlements::{
    dev_pro_requested, effective_status, plan_label, Capabilities, PremiumLease,
    PremiumVerification, DEV_PRO_ENV,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use keebye_core::account::{account_plan, read_billing, refusal, AccountPlan, Billing, Facts};
use keebye_core::due::due;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, Url};

/// Hosted login + pricing site. `KEEBYE_FRONTEND_URL` overrides in dev.
const DEFAULT_FRONTEND_URL: &str = "https://keebye.com";
/// Auth/plan backend. `KEEBYE_BACKEND_URL`
/// overrides in dev.
const DEFAULT_BACKEND_URL: &str = "https://app.geekbye.com";
/// Keychain account the session token is stored under; the service is
/// `settings::keychain_service()`.
const KEYCHAIN_ACCOUNT: &str = "auth";
/// A login `state` nonce is valid for one browser round-trip within this window.
const STATE_TTL: Duration = Duration::from_secs(300);
/// Consider the stored token unusable this close to its expiry.
const EXPIRY_SLACK_MS: i64 = 60_000;
/// Renew the token after a day, so the days a computer spends asleep, off or
/// offline cannot run the session out.
const RENEW_AFTER_MS: i64 = 86_400_000;
/// This close to expiring, a renewal no longer waits for the next plan check.
const REFRESH_AHEAD_MS: i64 = 3_600_000;
/// Background tick; the profile (plan) re-fetch runs every tenth tick (~10 min).
const TICK: Duration = Duration::from_secs(60);
const PROFILE_REFRESH_TICKS: u32 = 10;
/// How often old words leave the history file while Keebye runs. A computer that
/// is never switched off would otherwise keep them until the next start.
const PRUNE_EVERY: Duration = Duration::from_secs(24 * 60 * 60);

pub fn frontend_url() -> String {
    configured_url("KEEBYE_FRONTEND_URL", DEFAULT_FRONTEND_URL)
}

fn backend_url() -> String {
    configured_url("KEEBYE_BACKEND_URL", DEFAULT_BACKEND_URL)
}

fn configured_url(name: &str, default: &str) -> String {
    if cfg!(debug_assertions) {
        std::env::var(name).unwrap_or_else(|_| default.into())
    } else {
        default.into()
    }
}

/// Debug-only escape hatch for local work without the browser round-trip.
fn dev_bypass() -> bool {
    cfg!(debug_assertions) && std::env::var("KEEBYE_DEV_AUTH_BYPASS").as_deref() == Ok("1")
}

// ---------------------------------------------------------------------------
// Data shapes
// ---------------------------------------------------------------------------

/// Verified identity for the UI. The shared user `plan` never grants premium
/// capabilities; only the app entitlement does.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UserProfile {
    pub email: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default = "default_plan")]
    pub plan: String,
}

fn default_plan() -> String {
    "free".into()
}

/// Server-computed entitlement for Keebye. Legacy trial fields remain readable.
/// Field names
/// mirror the backend JSON (camelCase); unknown fields are ignored so the
/// backend can grow the object without breaking older builds.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entitlement {
    /// Product provenance survives secure-storage round trips. Legacy cache is unscoped.
    #[serde(default)]
    pub app: Option<String>,
    /// Explicit server entitlement expiry (epoch milliseconds), not token expiry.
    #[serde(default, rename = "expiresAtMs", alias = "expiresAt")]
    pub expires_at_ms: Option<i64>,
    pub status: String,
    #[serde(default, rename = "trialEndsAtMs")]
    pub trial_ends_at_ms: Option<i64>,
    #[serde(default, rename = "trialDays")]
    pub trial_days: Option<u32>,
}

/// Free core never expires, including legacy trial accounts.
fn compute_entitled(_entitlement: Option<&Entitlement>, _now_ms: i64) -> bool {
    true
}

/// What lives in the Keychain: the backend JWT, its expiry (epoch ms, the
/// backend's unit, `payload.exp * 1000`), and the
/// last known entitlement so an offline relaunch keeps the right gate state.
/// `entitlement` is `#[serde(default)]` so sessions stored by older builds
/// still deserialize (as None ⇒ fail-open).
#[derive(Clone, Serialize, Deserialize)]
struct StoredSession {
    /// Updated only by a successful Keebye-scoped profile response.
    #[serde(default)]
    premium_verified_at_ms: Option<i64>,
    token: String,
    expires_at_ms: i64,
    /// When the token arrived, by this computer's clock. Only sessions stored
    /// by older builds lack it.
    #[serde(default)]
    received_at_ms: Option<i64>,
    #[serde(default)]
    entitlement: Option<Entitlement>,
    #[serde(default)]
    user: Option<UserProfile>,
    /// The last usable billing answer, for the Account page only.
    #[serde(default)]
    billing: Option<Billing>,
}

impl StoredSession {
    fn premium_proof(&self) -> Option<PremiumVerification> {
        let entitlement = self.entitlement.as_ref()?;
        if entitlement.app.as_deref() != Some("keebye") || entitlement.status != "pro" {
            return None;
        }
        Some(PremiumVerification {
            verified_at_ms: self.premium_verified_at_ms?,
            expires_at_ms: entitlement.expires_at_ms,
        })
    }

    fn set_verified_profile(&mut self, user: UserProfile, entitlement: Option<Entitlement>) {
        self.premium_verified_at_ms = entitlement
            .as_ref()
            .filter(|e| e.app.as_deref() == Some("keebye"))
            .map(|_| now_ms());
        self.user = Some(user);
        self.entitlement = entitlement;
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn session_usable(s: &StoredSession) -> bool {
    s.expires_at_ms > now_ms() + EXPIRY_SLACK_MS
}

fn needs_refresh(expires_at_ms: i64, now_ms: i64) -> bool {
    expires_at_ms <= now_ms + REFRESH_AHEAD_MS
}

/// Whether the token has used up a day of its lifetime, or half of a lifetime
/// shorter than two days.
///
/// The lifetime is the difference between two server times. The age is measured
/// on this computer's clock alone, so a clock that is set wrong neither hides a
/// renewal nor repeats it. A session from an older build counts from its issue
/// time until the first renewal. With neither time, only the last hour counts.
fn renewal_due(session: &StoredSession, now_ms: i64) -> bool {
    let issued_at_ms = issued_at_ms(&session.token);
    let Some(since) = session.received_at_ms.or(issued_at_ms) else {
        return needs_refresh(session.expires_at_ms, now_ms);
    };
    let half_life = session
        .expires_at_ms
        .saturating_sub(issued_at_ms.unwrap_or(since))
        / 2;
    let wait = if half_life > 0 {
        half_life.min(RENEW_AFTER_MS)
    } else {
        RENEW_AFTER_MS
    };
    // A clock that has since been set back counts like one that moved on.
    now_ms.abs_diff(since) >= wait.unsigned_abs()
}

/// A due renewal that cannot wait for the next plan check.
fn renewal_urgent(session: &StoredSession, now_ms: i64) -> bool {
    needs_refresh(session.expires_at_ms, now_ms) && renewal_due(session, now_ms)
}

/// When the server issued a token: `iat`, in epoch seconds, from the JWT
/// payload. Read only to time the renewal. The server judges the signature.
fn issued_at_ms(token: &str) -> Option<i64> {
    let payload = base64url(token.split('.').nth(1)?)?;
    let claims: serde_json::Value = serde_json::from_slice(&payload).ok()?;
    claims.get("iat")?.as_i64()?.checked_mul(1000)
}

fn base64url(text: &str) -> Option<Vec<u8>> {
    let (mut bits, mut held) = (0u32, 0u32);
    let mut bytes = Vec::with_capacity(text.len() * 3 / 4);
    for digit in text.bytes() {
        let value = match digit {
            b'A'..=b'Z' => digit - b'A',
            b'a'..=b'z' => digit - b'a' + 26,
            b'0'..=b'9' => digit - b'0' + 52,
            b'-' => 62,
            b'_' => 63,
            _ => return None,
        };
        bits = (bits << 6) | u32::from(value);
        held += 6;
        if held >= 8 {
            held -= 8;
            bytes.push((bits >> held) as u8);
        }
    }
    Some(bytes)
}

/// Payload of `auth-state-changed` and return of `auth_get_state`.
#[derive(Clone, Serialize)]
pub struct AuthStateDto {
    /// Local monotonic counter, not a credential or account identifier.
    pub session_revision: u64,
    pub authenticated: bool,
    pub user: Option<UserProfile>,
    /// Last known server entitlement (None ⇒ unknown, treated as entitled).
    pub entitlement: Option<Entitlement>,
    /// Whether dictation is allowed entitlement-wise right now.
    pub entitled: bool,
    pub capabilities: Capabilities,
    /// The plan name to show: "Free", "Pro", "Pro, check needed" or,
    /// under `KEEBYE_DEV_PRO`, "Pro (dev)".
    pub plan_label: &'static str,
    pub storage_error: Option<String>,
    pub premium_valid_until_ms: Option<i64>,
    pub premium_verification_required: bool,
}

/// Answer of `account_plan_now` and `account_plan_refresh`: what the Account page says
/// about the plan. No account id, card or invoice.
#[derive(Clone, Serialize)]
pub struct AccountPlanDto {
    pub session_revision: u64,
    #[serde(flatten)]
    pub plan: AccountPlan,
    /// The sign-in's own end, not the plan's. Online it is renewed every day.
    pub signed_in_until_ms: Option<i64>,
    /// When the billing service last answered.
    pub details_from_ms: Option<i64>,
    /// Whether it answered this request. `None` if it was not asked.
    pub answered: Option<bool>,
}

/// A background sync owns the token/profile pipeline until its result commits.
/// Dropping a canceled future also releases admission.
struct BackgroundFlight<'a>(&'a AtomicBool);
impl Drop for BackgroundFlight<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

#[derive(Clone, Serialize)]
struct ErrorPayload {
    message: String,
}

// ---------------------------------------------------------------------------
// Managed state
// ---------------------------------------------------------------------------

// Read by the hotkey callback. Never put credentials or storage I/O
// behind this lock. The session worker checks the generation again under
// the account lock before opening the microphone and publishing a result.
#[derive(Default)]
struct LoginEpoch {
    generation: u64,
    started: Option<Instant>,
}

impl LoginEpoch {
    fn pending(&self) -> bool {
        self.started.is_some_and(|at| at.elapsed() < STATE_TTL)
    }
}

/// Tauri-managed auth state. `dictation_gate` (signed-in AND entitled) is
/// shared (as an `Arc` clone) with the hotkey-tap closure so dictation is
/// inert while signed out.
pub struct AuthState {
    authenticated: Arc<AtomicBool>,
    /// Composed `signed-in && entitled` flag the hotkey tap reads.
    dictation_gate: Arc<AtomicBool>,
    session: Mutex<Option<StoredSession>>,
    user: Mutex<Option<UserProfile>>,
    entitlement: Mutex<Option<Entitlement>>,
    premium: Mutex<PremiumLease>,
    published_capabilities: Mutex<Option<Capabilities>>,
    /// Serializes memory and persistence; every accepted replacement advances it.
    generation: Mutex<u64>,
    storage_error: Mutex<Option<String>>,
    login: RwLock<LoginEpoch>,
    background_busy: AtomicBool,
    /// Outstanding login `state` nonces: single-use, TTL-bounded.
    pending_states: Mutex<Vec<(String, Instant)>>,
    /// `KEEBYE_DEV_PRO=1` at launch (debug builds only). Memory only.
    dev_pro: AtomicBool,
}

impl AuthState {
    /// Build the state from the Keychain (synchronous, no network). Background
    /// validation/refresh starts in [`start`].
    pub fn new() -> Self {
        let state = AuthState {
            premium: Mutex::new(PremiumLease::default()),
            published_capabilities: Mutex::new(None),
            authenticated: Arc::new(AtomicBool::new(false)),
            dictation_gate: Arc::new(AtomicBool::new(false)),
            session: Mutex::new(None),
            user: Mutex::new(None),
            entitlement: Mutex::new(None),
            generation: Mutex::new(0),
            storage_error: Mutex::new(None),
            login: RwLock::new(LoginEpoch::default()),
            background_busy: AtomicBool::new(false),
            pending_states: Mutex::new(Vec::new()),
            dev_pro: AtomicBool::new(false),
        };
        if dev_pro_requested(
            std::env::var(DEV_PRO_ENV).ok().as_deref(),
            cfg!(debug_assertions),
        ) {
            eprintln!(
                "keebye: KEEBYE_DEV_PRO active — the signed-in account is treated as Pro (dev); not sent to the server, not saved"
            );
            state.dev_pro.store(true, Ordering::Relaxed);
        }
        if dev_bypass() {
            eprintln!("keebye: KEEBYE_DEV_AUTH_BYPASS active — signed in as dev@keebye.local");
            *lock(&state.user) = Some(UserProfile {
                email: "dev@keebye.local".into(),
                name: Some("Dev Bypass".into()),
                plan: "pro".into(),
            });
            state.authenticated.store(true, Ordering::Relaxed);
            state.sync_gate();
            return state;
        }
        let stored = match keychain_load() {
            Ok(stored) => stored,
            Err(error) => {
                state.record_storage_result(Err(error));
                None
            }
        };
        if let Some(session) = stored {
            // Trust an unexpired token immediately (offline grace); it is
            // verified against the backend right after launch in `start`. The
            // cached entitlement decides premium access until the server answers.
            if session_usable(&session) {
                state.authenticated.store(true, Ordering::Relaxed);
            }
            lock(&state.premium).update(session.premium_proof(), now_ms(), Instant::now());
            *lock(&state.user) = session.user.clone();
            *lock(&state.entitlement) = session.entitlement.clone();
            *lock(&state.session) = Some(session);
            state.sync_gate();
        }
        state
    }

    /// The gate shared with the hotkey tap: `true` while signed in AND
    /// core-enabled. Maintained by [`AuthState::sync_gate`].
    pub fn gate(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.dictation_gate)
    }

    pub fn is_authenticated(&self) -> bool {
        self.authenticated.load(Ordering::Relaxed)
    }

    /// Tells one signed-in person from another. Work that waits in a terminal
    /// asks it before it goes on; the page never gets it.
    pub(crate) fn account_key(&self) -> Option<String> {
        if !self.is_authenticated() {
            return None;
        }
        lock(&self.user).as_ref().map(|user| user.email.clone())
    }

    /// Identifies a sign-in flight without exposing credentials. Refreshes stay
    /// in the same epoch. Signing out or beginning a fresh login invalidates it.
    pub(crate) fn session_epoch(&self) -> Option<u64> {
        let generation = lock(&self.generation);
        (self.is_authenticated() && !self.login_in_progress()).then_some(*generation)
    }

    /// A profile read or same-user refresh can hold the account lock.
    /// Pin the last published identity without delaying or losing the press.
    pub(crate) fn try_capture_epoch(&self) -> Option<u64> {
        let login = self.login.try_read().ok()?;
        (self.is_authenticated() && !login.pending()).then_some(login.generation)
    }

    /// All changes of identity are serialized by the caller's generation
    /// lock. A press that raced this change can only carry the old revision,
    /// which the session worker rejects. A refresh never changes identity.
    fn change_login(&self, generation: &mut u64, started: Option<Instant>) {
        let mut login = self.login.write().unwrap_or_else(|e| e.into_inner());
        *generation += 1;
        *login = LoginEpoch {
            generation: *generation,
            started,
        };
    }

    /// Starting a coding task requires a usable session, even if ordinary
    /// offline dictation is still available. Keep the token inside auth and
    /// check it under the same generation lock as account replacement.
    pub(crate) fn task_session_epoch(&self) -> Option<u64> {
        let generation = lock(&self.generation);
        if !self.is_authenticated() || self.login_in_progress() {
            return None;
        }
        let usable = lock(&self.session).as_ref().is_some_and(session_usable);
        usable.then_some(*generation)
    }

    /// Recompute core access; legacy trial deadlines never close this gate.
    fn sync_gate(&self) -> bool {
        let entitled = compute_entitled(lock(&self.entitlement).as_ref(), now_ms());
        self.dictation_gate
            .store(self.is_authenticated() && entitled, Ordering::Relaxed);
        entitled
    }

    // Account and capability must describe one sign-in, even while a
    // profile refresh or a replacement login is completing.
    fn authorized_epoch(&self, allowed: fn(Capabilities) -> bool) -> Option<u64> {
        let generation = lock(&self.generation);
        (self.is_authenticated()
            && !self.login_in_progress()
            && allowed(self.current_capabilities()))
        .then_some(*generation)
    }

    pub(crate) fn question_epoch(&self) -> Option<u64> {
        self.authorized_epoch(|caps| caps.agent_tools)
    }

    pub(crate) fn translation_epoch(&self) -> Option<u64> {
        self.authorized_epoch(|caps| caps.canary)
    }

    pub(crate) fn cleanup_epoch(&self) -> Option<u64> {
        self.authorized_epoch(|caps| caps.local_llm)
    }

    pub fn capabilities(&self) -> Capabilities {
        let _guard = lock(&self.generation);
        self.current_capabilities()
    }

    /// The backend address and bearer token for a request made on the user's
    /// behalf (cloud transcription), or `None` while signed out or when the
    /// stored token is about to expire. The token is returned, never logged.
    pub(crate) fn backend_session(&self) -> Option<(String, String)> {
        if !self.is_authenticated() {
            return None;
        }
        let (_, session) = self.snapshot()?;
        session_usable(&session).then(|| (backend_url(), session.token))
    }

    /// The owner's `KEEBYE_DEV_PRO` override, while signed in.
    fn dev_pro_active(&self) -> bool {
        self.dev_pro.load(Ordering::Relaxed) && self.is_authenticated()
    }

    fn current_capabilities(&self) -> Capabilities {
        let entitlement = lock(&self.entitlement);
        let verified =
            if self.is_authenticated() && lock(&self.premium).valid(now_ms(), Instant::now()) {
                entitlement.as_ref().map(|e| e.status.as_str())
            } else {
                None
            };
        Capabilities::for_status(effective_status(verified, self.dev_pro_active()))
    }

    fn dto(&self) -> AuthStateDto {
        let generation = lock(&self.generation);
        self.dto_locked(*generation)
    }

    /// Why a Pro feature does not run for this account, see [`refusal`].
    pub fn pro_refusal(&self, needs: &'static str) -> &'static str {
        refusal(needs, self.dto().premium_verification_required)
    }

    /// Call under generation so an expiry notification cannot race a fresh login.
    fn event_dto(&self, only_changed: bool) -> Option<AuthStateDto> {
        let generation = lock(&self.generation);
        let dto = self.dto_locked(*generation);
        let mut published = lock(&self.published_capabilities);
        if only_changed && *published == Some(dto.capabilities) {
            return None;
        }
        *published = Some(dto.capabilities);
        Some(dto)
    }

    fn dto_locked(&self, session_revision: u64) -> AuthStateDto {
        // Release each mutex guard into a local *before* building the
        // struct. Reading `self.entitlement` in two fields of one struct
        // literal takes the lock twice in a single expression: the first
        // guard is a temporary that lives to the end of this block, and
        // `std::sync::Mutex` is not reentrant, so the second read blocks this
        // thread forever and strands the mutex for the upkeep loop and every
        // later `auth_get_state`.
        let user = lock(&self.user).clone();
        let mut entitlement = lock(&self.entitlement).clone();
        let authenticated = self.is_authenticated();
        let capabilities = self.current_capabilities();
        let premium_valid_until_ms = lock(&self.premium).valid_until_ms();
        let dev_pro = self.dev_pro_active();
        let premium_verification_required = !dev_pro
            && authenticated
            && entitlement.as_ref().is_some_and(|e| e.status == "pro")
            && !capabilities.canary;
        let plan_label = plan_label(
            entitlement.as_ref().map(|e| e.status.as_str()),
            premium_verification_required,
            dev_pro,
        );
        if dev_pro {
            // Display copy only: the stored entitlement is untouched.
            entitlement = Some(Entitlement {
                app: Some("keebye".into()),
                expires_at_ms: None,
                status: "pro".into(),
                trial_ends_at_ms: None,
                trial_days: None,
            });
        }
        AuthStateDto {
            session_revision,
            authenticated,
            user,
            capabilities,
            plan_label,
            premium_valid_until_ms,
            premium_verification_required,
            storage_error: lock(&self.storage_error).clone(),
            entitled: compute_entitled(entitlement.as_ref(), now_ms()),
            entitlement,
        }
    }

    /// What the Account page says, from what is known right now.
    fn account_plan(&self, answered: Option<bool>) -> AccountPlanDto {
        let generation = lock(&self.generation);
        let session = lock(&self.session).clone();
        let billing = session.as_ref().and_then(|s| s.billing.as_ref());
        let pro = lock(&self.entitlement)
            .as_ref()
            .is_some_and(|e| e.status == "pro");
        AccountPlanDto {
            session_revision: *generation,
            plan: account_plan(Facts {
                signed_in: self.is_authenticated(),
                pro: pro || self.dev_pro_active(),
                usable: self.current_capabilities().canary,
                verified_at_ms: session.as_ref().and_then(|s| s.premium_verified_at_ms),
                proof_until_ms: lock(&self.premium).valid_until_ms(),
                billing,
                now_ms: now_ms(),
            }),
            signed_in_until_ms: session.as_ref().map(|s| s.expires_at_ms),
            details_from_ms: billing.map(|b| b.answered_at_ms),
            answered,
        }
    }

    /// Ask the billing service for the plan's price and dates. Returns whether
    /// a usable answer for the same sign-in arrived. No refusal of this service
    /// ends the session: only the profile and token requests may do that.
    async fn refresh_billing(
        &self,
        base: &str,
        save: impl FnOnce(&StoredSession) -> Result<(), String>,
    ) -> bool {
        let Some((expected, session)) = self
            .snapshot()
            .filter(|(_, session)| self.is_authenticated() && session_usable(session))
        else {
            return false;
        };
        let answer = match fetch_billing_at(base, &session.token).await {
            Ok(answer) => read_billing(&answer, now_ms()),
            Err(e) => {
                eprintln!("keebye: billing details deferred: {e:?}");
                None
            }
        };
        let Some(billing) = answer else {
            return false;
        };
        let generation = lock(&self.generation);
        if *generation != expected {
            return false;
        }
        // Not the session of the request: a plan check may have renewed it.
        let mut session = lock(&self.session);
        let Some(session) = session.as_mut() else {
            return false;
        };
        session.billing = Some(billing);
        self.record_storage_result(save(session));
        true
    }

    fn issue_login(&self) -> (String, u64) {
        let nonce = uuid::Uuid::new_v4().simple().to_string();
        let mut generation = lock(&self.generation);
        let now = Instant::now();
        self.change_login(&mut generation, Some(now));
        *lock(&self.pending_states) = vec![(nonce.clone(), now)];
        (nonce, *generation)
    }

    #[cfg(test)]
    fn issue_state_nonce(&self) -> String {
        self.issue_login().0
    }

    fn open_login(
        &self,
        method: Option<&str>,
        open: impl FnOnce(String) -> bool,
    ) -> Result<(), String> {
        let suffix = match method {
            Some("otp") => "&method=otp",
            Some("google") => "&method=google",
            None => "",
            Some(_) => return Err("Choose Google or email to sign in.".into()),
        };
        let (nonce, generation) = self.issue_login();
        let url = format!(
            "{}/auth/desktop?source=desktop&state={nonce}{suffix}",
            frontend_url()
        );
        // Opening a browser may block. Do not hold the auth lock or leak a URL
        // in an OS error. Only invalidate the attempt that actually failed.
        if !open(url) {
            self.cancel_login_generation(Some(generation));
            return Err("Could not open your browser. Try signing in again.".into());
        }
        Ok(())
    }

    fn cancel_login(&self) {
        self.cancel_login_generation(None);
    }

    fn cancel_login_generation(&self, expected: Option<u64>) -> bool {
        let mut generation = lock(&self.generation);
        if expected.is_some_and(|expected| expected != *generation) {
            return false;
        }
        self.change_login(&mut generation, None);
        lock(&self.pending_states).clear();
        true
    }

    fn begin_login(&self, nonce: &str) -> Option<u64> {
        let generation = lock(&self.generation);
        if !self.consume_state_nonce(nonce) {
            return None;
        }
        // A nonce accepted near its deadline still owns its verification flight.
        self.login
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .started = Some(Instant::now());
        Some(*generation)
    }

    fn snapshot(&self) -> Option<(u64, StoredSession)> {
        let generation = lock(&self.generation);
        lock(&self.session)
            .clone()
            .map(|session| (*generation, session))
    }

    fn login_in_progress(&self) -> bool {
        self.login
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .pending()
    }

    fn background_snapshot(&self) -> Option<(BackgroundFlight<'_>, u64, StoredSession)> {
        let generation = lock(&self.generation);
        if self.login_in_progress() {
            return None;
        }
        let session = lock(&self.session).clone()?;
        self.background_busy
            .compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed)
            .ok()?;
        Some((
            BackgroundFlight(&self.background_busy),
            *generation,
            session,
        ))
    }

    async fn sync_background(
        &self,
        base: &str,
        persist: impl FnOnce(Option<&StoredSession>) -> Result<(), String>,
    ) -> bool {
        let Some((_flight, generation, session)) = self.background_snapshot() else {
            return false;
        };
        let result = if !self.is_authenticated() || renewal_urgent(&session, now_ms()) {
            recovered_session(base, session).await
        } else {
            checked_session(base, session).await
        };
        self.finish_request(generation, result, persist)
    }

    fn record_storage_result(&self, result: Result<(), String>) {
        *lock(&self.storage_error) = result.err();
    }

    /// Called under the generation lock, which serializes persistence and memory.
    fn write_session(
        &self,
        session: StoredSession,
        authenticated: bool,
        save: impl FnOnce(&StoredSession) -> Result<(), String>,
    ) {
        self.record_storage_result(save(&session));
        lock(&self.premium).update(session.premium_proof(), now_ms(), Instant::now());
        *lock(&self.user) = session.user.clone();
        *lock(&self.entitlement) = session.entitlement.clone();
        *lock(&self.session) = Some(session);
        self.authenticated.store(authenticated, Ordering::Relaxed);
        self.sync_gate();
    }

    /// Guard the whole write, including slow keychain I/O, against logout and
    /// account replacement. The injected writer keeps lifecycle tests isolated.
    fn install(
        &self,
        expected: u64,
        session: StoredSession,
        authenticated: bool,
        save: impl FnOnce(&StoredSession) -> Result<(), String>,
    ) -> bool {
        let mut generation = lock(&self.generation);
        if *generation != expected {
            return false;
        }
        self.write_session(session, authenticated, save);
        self.change_login(&mut generation, None);
        lock(&self.pending_states).clear();
        true
    }

    fn finish_request(
        &self,
        expected: u64,
        result: Result<StoredSession, AuthError>,
        persist: impl FnOnce(Option<&StoredSession>) -> Result<(), String>,
    ) -> bool {
        match result {
            Ok(mut session) => {
                let generation = lock(&self.generation);
                if *generation != expected || self.login_in_progress() {
                    return false;
                }
                // This request knows nothing of a billing answer that came meanwhile.
                session.billing = lock(&self.session).as_ref().and_then(|s| s.billing.clone());
                // Routine success keeps the session identity and browser nonces.
                // The single-flight guard prevents stale token/profile overwrites.
                self.write_session(session, true, |session| persist(Some(session)));
                true
            }
            Err(AuthError::Unauthorized) => self.clear(Some(expected), || persist(None)),
            Err(AuthError::Transient(e)) => {
                eprintln!("keebye: auth request deferred: {e}");
                false
            }
        }
    }

    fn clear(&self, expected: Option<u64>, clear: impl FnOnce() -> Result<(), String>) -> bool {
        let mut generation = lock(&self.generation);
        if expected.is_some_and(|expected| expected != *generation || self.login_in_progress()) {
            return false;
        }
        self.authenticated.store(false, Ordering::Release);
        self.change_login(&mut generation, None);
        lock(&self.pending_states).clear();
        *lock(&self.session) = None;
        *lock(&self.user) = None;
        *lock(&self.entitlement) = None;
        *lock(&self.premium) = PremiumLease::default();
        self.sync_gate();
        self.record_storage_result(clear());
        true
    }

    /// Consume a callback `state` nonce: true only for a known, unexpired one,
    /// and never twice.
    fn consume_state_nonce(&self, nonce: &str) -> bool {
        let mut pending = lock(&self.pending_states);
        let before = pending.len();
        pending.retain(|(n, at)| n != nonce || at.elapsed() >= STATE_TTL);
        // Removed exactly the fresh entry ⇒ it existed and was unexpired.
        let consumed = pending.len() < before;
        pending.retain(|(_, at)| at.elapsed() < STATE_TTL);
        consumed
    }
}

/// Poisoning-tolerant lock, matching the app_state convention.
fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    match m.lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    }
}

// ---------------------------------------------------------------------------
// Keychain
// ---------------------------------------------------------------------------

fn keychain_entry() -> Option<keyring::Entry> {
    match keyring::Entry::new(&crate::settings::keychain_service(), KEYCHAIN_ACCOUNT) {
        Ok(e) => Some(e),
        Err(e) => {
            eprintln!("keebye: keychain unavailable: {e}");
            None
        }
    }
}

/// This override is compiled out of release builds and never falls back to
/// real credentials if a debug store operation fails.
#[cfg(debug_assertions)]
fn debug_storage_path() -> Option<std::path::PathBuf> {
    std::env::var_os("KEEBYE_AUTH_STORAGE_PATH").map(std::path::PathBuf::from)
}

#[cfg(debug_assertions)]
fn debug_store_load(path: &std::path::Path) -> Result<Option<StoredSession>, String> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|_| "Debug auth store is unreadable. Clear it and retry sign-in.".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err("Could not read debug auth store. Check its path and retry.".into()),
    }
}

#[cfg(debug_assertions)]
fn debug_store_save(path: &std::path::Path, session: &StoredSession) -> Result<(), String> {
    use std::io::Write;
    let temporary = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    let result = (|| -> std::io::Result<()> {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&temporary)?;
        let bytes = serde_json::to_vec(session)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        std::fs::rename(&temporary, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result.map_err(|_| "Could not save debug auth store. Check its path and retry sign-in.".into())
}

#[cfg(debug_assertions)]
fn debug_store_clear(path: &std::path::Path) -> Result<(), String> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => {
            Err("Could not remove debug auth store. Check its path and retry sign-out.".into())
        }
    }
}

fn keychain_load() -> Result<Option<StoredSession>, String> {
    #[cfg(debug_assertions)]
    if let Some(path) = debug_storage_path() {
        return debug_store_load(&path);
    }
    let entry = keychain_entry().ok_or("Secure storage unavailable. Retry sign-in.")?;
    match entry.get_password() {
        Ok(raw) => serde_json::from_str(&raw)
            .map(Some)
            .map_err(|_| "Stored session is unreadable. Retry sign-in.".into()),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(_) => Err("Could not read secure session storage. Retry sign-in.".into()),
    }
}

fn keychain_save(session: &StoredSession) -> Result<(), String> {
    #[cfg(debug_assertions)]
    if let Some(path) = debug_storage_path() {
        return debug_store_save(&path, session);
    }
    let entry = keychain_entry()
        .ok_or("Secure storage unavailable. Retry sign-in to save this session.")?;
    let json =
        serde_json::to_string(session).map_err(|_| "Could not encode session.".to_string())?;
    entry.set_password(&json).map_err(|_| {
        "Session is active but could not be saved securely. Retry sign-in.".to_string()
    })
}

fn keychain_clear() -> Result<(), String> {
    #[cfg(debug_assertions)]
    if let Some(path) = debug_storage_path() {
        return debug_store_clear(&path);
    }
    let entry = keychain_entry()
        .ok_or("Secure storage unavailable. Retry sign-out to remove the saved session.")?;
    match entry.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(_) => Err(
            "Signed out here, but the saved session could not be removed. Retry sign-out.".into(),
        ),
    }
}

// ---------------------------------------------------------------------------
// Backend HTTP
// ---------------------------------------------------------------------------

/// Only `Unauthorized` (HTTP 401) ends a session; everything else — rate
/// limits, server errors, no network, the 403 of a web filter in between — is
/// `Transient` and keeps it.
#[derive(Debug)]
enum AuthError {
    Unauthorized,
    Transient(String),
}

fn classify_status(status: u16) -> Option<AuthError> {
    match status {
        200..=299 => None,
        401 => Some(AuthError::Unauthorized),
        other => Some(AuthError::Transient(format!(
            "backend returned HTTP {other}"
        ))),
    }
}

const AUTH_TIMEOUT: Duration = Duration::from_secs(15);

fn http() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(AUTH_TIMEOUT)
            // Reuse a connection during sign-in, but retire it before a short
            // server keep-alive expires while the user is dictating. In
            // particular, a refresh POST must never be replayed on failure.
            .pool_idle_timeout(Duration::from_secs(2))
            .build()
            .expect("reqwest client")
    })
}

/// The backend wraps responses in `{ success, data }`; unwrap `data` when
/// present (callers unwrap `result.data || result`).
fn unwrap_envelope(mut v: serde_json::Value) -> serde_json::Value {
    match v.get_mut("data") {
        Some(data) if data.is_object() => data.take(),
        _ => v,
    }
}

async fn request_json(req: reqwest::RequestBuilder) -> Result<serde_json::Value, AuthError> {
    read_response(req.send().await).await
}

async fn read_response(
    response: reqwest::Result<reqwest::Response>,
) -> Result<serde_json::Value, AuthError> {
    let resp = response.map_err(|e| AuthError::Transient(format!("network error: {e}")))?;
    if let Some(err) = classify_status(resp.status().as_u16()) {
        return Err(err);
    }
    let v: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| AuthError::Transient(format!("bad response body: {e}")))?;
    Ok(unwrap_envelope(v))
}

/// `POST /api/auth/verify` — confirm a freshly received JWT and get the user
/// plus (for desktop tokens) the server-computed entitlement.
async fn verify_token(token: &str) -> Result<(UserProfile, i64, Option<Entitlement>), AuthError> {
    verify_token_at(&backend_url(), token).await
}

async fn verify_token_at(
    base: &str,
    token: &str,
) -> Result<(UserProfile, i64, Option<Entitlement>), AuthError> {
    let data = request_json(
        http()
            .post(format!("{base}/api/auth/verify"))
            .bearer_auth(token),
    )
    .await?;
    parse_verify(data)
}

fn parse_verify(
    data: serde_json::Value,
) -> Result<(UserProfile, i64, Option<Entitlement>), AuthError> {
    let expires_at_ms = data
        .get("expiresAt")
        .and_then(|v| v.as_i64())
        .ok_or_else(|| AuthError::Transient("verify response missing expiresAt".into()))?;
    let user: UserProfile = serde_json::from_value(data["user"].clone())
        .map_err(|e| AuthError::Transient(format!("verify response missing user: {e}")))?;
    Ok((user, expires_at_ms, parse_entitlement(&data)))
}

/// Optional by design: older backends (and non-trial apps) omit it, and a
/// malformed or unscoped object keeps Free access but never grants premium.
fn parse_entitlement(data: &serde_json::Value) -> Option<Entitlement> {
    let value = data.get("entitlement")?;
    if value.get("app").and_then(|app| app.as_str()) != Some("keebye") {
        return None;
    }
    serde_json::from_value(value.clone()).ok()
}

/// `POST /api/geekbye/auth/refresh` — the backend re-issues from the current
/// access token (no separate refresh token in this scheme).
async fn refresh_token_at(base: &str, token: &str) -> Result<StoredSession, AuthError> {
    let data = request_json(
        http()
            .post(format!("{base}/api/geekbye/auth/refresh"))
            .json(&serde_json::json!({ "token": token })),
    )
    .await?;
    let token = data
        .get("token")
        .and_then(|v| v.as_str())
        .ok_or_else(|| AuthError::Transient("refresh response missing token".into()))?;
    let expires_at_ms = data
        .get("expiresAt")
        .and_then(|v| v.as_i64())
        .ok_or_else(|| AuthError::Transient("refresh response missing expiresAt".into()))?;
    Ok(StoredSession {
        premium_verified_at_ms: None,
        token: token.into(),
        expires_at_ms,
        received_at_ms: Some(now_ms()),
        entitlement: None,
        user: None,
        billing: None,
    })
}

/// `GET /api/user/me` — profile incl. the current `plan`, plus (for desktop
/// tokens) the entitlement.
async fn fetch_profile_at(
    base: &str,
    token: &str,
) -> Result<(UserProfile, Option<Entitlement>), AuthError> {
    // Mobile hotspots and local servers can drop idle keep-alive sockets.
    // Retry just a failed transport on this idempotent read, once, inside the
    // existing timeout. HTTP statuses, refresh POSTs and timeouts never replay.
    let get = || http().get(format!("{base}/api/user/me")).bearer_auth(token);
    let start = Instant::now();
    let mut response = get().send().await;
    if response
        .as_ref()
        .is_err_and(|e| e.is_request() && !e.is_timeout() && !e.is_connect())
    {
        let remaining = AUTH_TIMEOUT.saturating_sub(start.elapsed());
        if !remaining.is_zero() {
            response = get().timeout(remaining).send().await;
        }
    }
    let data = read_response(response).await?;
    let user: UserProfile = serde_json::from_value(data["user"].clone())
        .map_err(|e| AuthError::Transient(format!("profile response missing user: {e}")))?;
    Ok((user, parse_entitlement(&data)))
}

/// `GET /api/billing/subscription` — the paid plan behind the account: its
/// price, its next date and whether a payment is due.
async fn fetch_billing_at(base: &str, token: &str) -> Result<serde_json::Value, AuthError> {
    request_json(
        http()
            .get(format!("{base}/api/billing/subscription"))
            .bearer_auth(token),
    )
    .await
}

// ---------------------------------------------------------------------------
// Deep-link callback
// ---------------------------------------------------------------------------

/// Validated params of `keebye://auth/callback?…`.
#[derive(Debug, PartialEq)]
struct AuthCallback {
    token: String,
    email: String,
    name: Option<String>,
    state: String,
}

fn callback_url(raw: &str) -> Result<Url, String> {
    let url = Url::parse(raw).map_err(|e| format!("unparseable callback URL: {e}"))?;
    if url.scheme() != "keebye" || url.host_str() != Some("auth") || url.path() != "/callback" {
        return Err("not an auth callback URL".into());
    }
    Ok(url)
}

/// Parse and shape-check a hosted sign-in response.
fn parse_callback(raw: &str) -> Result<AuthCallback, String> {
    let url = callback_url(raw)?;
    let mut token = None;
    let mut email = None;
    let mut name = None;
    let mut state = None;
    for (k, v) in url.query_pairs() {
        let v = v.into_owned();
        match k.as_ref() {
            "token" => token = Some(v),
            "email" => email = Some(v),
            "name" => name = Some(v),
            "state" => state = Some(v),
            _ => {}
        }
    }
    let token = token
        .filter(|t| jwt_shaped(t))
        .ok_or("missing or malformed token")?;
    let email = email
        .filter(|e| e.contains('@') && e.len() >= 3)
        .ok_or("missing or malformed email")?;
    let state = state.filter(|s| !s.is_empty()).ok_or("missing state")?;
    Ok(AuthCallback {
        token,
        email,
        name: name.filter(|n| !n.is_empty()),
        state,
    })
}

fn jwt_shaped(token: &str) -> bool {
    let segments: Vec<&str> = token.split('.').collect();
    segments.len() == 3 && segments.iter().all(|s| !s.is_empty())
}

/// A malformed response can only end the login that issued its state.
/// A replay after verification began has no pending nonce to consume.
fn reject_invalid_callback(state: &AuthState, raw: &str) {
    let Ok(url) = callback_url(raw) else { return };
    let mut values = url.query_pairs().filter(|(key, _)| key == "state");
    if let (Some((_, nonce)), None) = (values.next(), values.next()) {
        if let Some(generation) = state.begin_login(&nonce) {
            state.cancel_login_generation(Some(generation));
        }
    }
}

/// Handle a `keebye://` URL delivered by the deep-link plugin. Validates the
/// CSRF nonce, verifies the token with the backend, then flips the app to the
/// signed-in state.
pub fn handle_deep_link(app: &AppHandle, raw: &str) {
    let state = app.state::<AuthState>();
    let callback = match parse_callback(raw) {
        Ok(cb) => cb,
        Err(e) => {
            eprintln!("keebye: rejected auth callback: {e}");
            reject_invalid_callback(&state, raw);
            notify_login_error(app, "Sign-in link was invalid. Please try again.");
            return;
        }
    };
    let Some(generation) = state.begin_login(&callback.state) else {
        eprintln!("keebye: rejected auth callback: unknown or expired state nonce");
        notify_login_error(app, "Sign-in expired. Please try again.");
        return;
    };
    // The old session's microphone and question must not stay warm while
    // a different account is being verified.
    if let Some(state) = app.try_state::<crate::app_state::AppState>() {
        state.suspend_capture();
        state.ask_desk().refresh_access();
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        match verify_token(&callback.token).await {
            Ok((user, expires_at_ms, entitlement)) => {
                let session = StoredSession {
                    premium_verified_at_ms: None,
                    token: callback.token,
                    expires_at_ms,
                    received_at_ms: Some(now_ms()),
                    entitlement,
                    user: Some(user),
                    billing: None,
                };
                // Token verification authenticates the identity; premium needs the
                // current product-scoped profile, not entitlement claims in a token.
                let session = match profiled_session(&backend_url(), session.clone()).await {
                    Ok(verified) => verified,
                    Err(AuthError::Unauthorized) => {
                        if app
                            .state::<AuthState>()
                            .cancel_login_generation(Some(generation))
                        {
                            notify_login_error(&app, "Sign-in was rejected. Please try again.");
                        }
                        return;
                    }
                    Err(AuthError::Transient(_)) => session,
                };
                apply_session(&app, generation, session);
            }
            Err(AuthError::Unauthorized) => {
                if !app
                    .state::<AuthState>()
                    .cancel_login_generation(Some(generation))
                {
                    return;
                }
                notify_login_error(&app, "Sign-in was rejected. Please try again.");
            }
            Err(AuthError::Transient(e)) => {
                if !app
                    .state::<AuthState>()
                    .cancel_login_generation(Some(generation))
                {
                    return;
                }
                eprintln!("keebye: sign-in verify failed: {e}");
                notify_login_error(
                    &app,
                    "Could not reach the sign-in server. Check your connection and try again.",
                );
            }
        }
    });
}

#[derive(Debug, PartialEq)]
enum AuthDestination {
    Settings,
    Login,
    SignedIn,
}

fn auth_destination(dto: &AuthStateDto) -> AuthDestination {
    if dto.storage_error.is_some() {
        AuthDestination::Settings
    } else if dto.authenticated {
        AuthDestination::SignedIn
    } else {
        AuthDestination::Login
    }
}

/// The window to bring forward after a background sync, if any. A storage
/// problem that was there before must not take the keyboard again.
fn window_after_sync(before: &AuthStateDto, now: &AuthStateDto) -> Option<AuthDestination> {
    let same_sign_in = before.authenticated == now.authenticated;
    match auth_destination(now) {
        AuthDestination::SignedIn if same_sign_in => None,
        AuthDestination::Settings if same_sign_in && before.storage_error.is_some() => None,
        destination => Some(destination),
    }
}

/// Whether a second start only delivers a sign-in link, as on Windows. The
/// deep-link plugin has passed the link on by then.
pub(crate) fn delivers_link(args: &[String]) -> bool {
    matches!(args, [_, link] if link.starts_with("keebye:"))
}

fn reopen_target(dto: &AuthStateDto, setup_done: bool, setup_open: bool) -> &'static str {
    match auth_destination(dto) {
        AuthDestination::Login => crate::windows::LOGIN,
        AuthDestination::SignedIn if !setup_done || setup_open => crate::windows::ONBOARDING,
        _ => crate::windows::SETTINGS,
    }
}

/// Finder and the Dock can reopen the existing process without starting a
/// second instance. Windows starts one, which hands over to this process.
/// Resume setup in place, including a permissions repair.
pub(crate) fn reopen(app: &AppHandle) {
    use crate::windows;
    let (Some(auth), Some(state)) = (
        app.try_state::<AuthState>(),
        app.try_state::<crate::app_state::AppState>(),
    ) else {
        return;
    };
    match reopen_target(
        &auth.dto(),
        state.onboarding_done(),
        app.get_webview_window(windows::ONBOARDING).is_some(),
    ) {
        windows::LOGIN => show_login(app),
        windows::ONBOARDING => windows::show_onboarding_deferred(app),
        _ => windows::show_again_deferred(app),
    }
}

/// Commit a verified login only while its originating generation is current.
fn apply_session(app: &AppHandle, generation: u64, session: StoredSession) {
    if app
        .state::<AuthState>()
        .install(generation, session, true, keychain_save)
    {
        crate::assistant::reset(app);
        emit_auth_state(app);
        on_signed_in(app);
    }
}

/// Close the login window and continue to onboarding (first run) or normal
/// tray operation. Window work must happen on the main thread.
fn on_signed_in(app: &AppHandle) {
    // Safe to hop straight to the main thread without the `spawn`-first guard
    // its siblings use (`show_login`, `windows::show_deferred`): every caller
    // path reaches here from `apply_session`, which only ever runs on a tokio
    // thread, so `run_on_main_thread` queues rather than running inline. If
    // this ever becomes reachable from an event listener, add the guard —
    // creating a webview inside an emit deadlocks.
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if !handle.state::<AuthState>().is_authenticated() {
            return;
        }
        if let Some(win) = handle.get_webview_window(crate::windows::LOGIN) {
            let _ = win.close();
        }
        if auth_destination(&handle.state::<AuthState>().dto()) == AuthDestination::Settings {
            crate::windows::show_settings_deferred(&handle);
            return;
        }
        if !handle
            .state::<crate::app_state::AppState>()
            .onboarding_done()
        {
            if let Err(e) = crate::windows::show_onboarding(&handle) {
                eprintln!("keebye: failed to open onboarding after sign-in: {e}");
            }
        } else {
            repair_permissions_if_needed(&handle);
        }
    });
}

/// Reopen the onboarding window as a permissions-repair surface when a grant
/// is missing after onboarding was already completed — e.g. a reinstall or an
/// app update whose changed code signature invalidated the TCC rows, which
/// otherwise leaves the hotkey silently dead (macOS won't re-prompt on its
/// own when a stale grant entry exists).
///
/// No-op while signed out (the login window owns the screen; the post-sign-in
/// path re-runs this) or before onboarding has ever completed (the first-run
/// wizard already handles the grants). Safe to call from event listeners: the
/// window hop mirrors `show_login` (async-runtime turn, then main thread).
pub(crate) fn repair_permissions_if_needed(app: &AppHandle) {
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        if !handle.state::<AuthState>().is_authenticated() {
            return;
        }
        if !handle
            .state::<crate::app_state::AppState>()
            .onboarding_done()
        {
            return;
        }
        if crate::app_state::permissions_status().await.all_granted() {
            return;
        }
        let h = handle.clone();
        let _ = handle.run_on_main_thread(move || {
            // The permission check above awaited; if the session expired in
            // that gap (sign-out, background 401), don't pop the repair
            // window over the login window that expire_session just showed.
            if !h.state::<AuthState>().is_authenticated() {
                return;
            }
            if let Err(e) = crate::windows::show_onboarding(&h) {
                eprintln!("keebye: failed to open permissions-repair window: {e}");
            }
        });
    });
}

/// End the session (sign-out or definitive 401): clear everything and put
/// the login window back up — sign-in is required to use the app.
fn expire_session(app: &AppHandle) {
    expire_generation(app, None);
}

fn expire_generation(app: &AppHandle, expected: Option<u64>) {
    if app.state::<AuthState>().clear(expected, keychain_clear) {
        emit_auth_state(app);
        show_login(app);
    }
}

fn publish_auth_state(app: &AppHandle, dto: AuthStateDto) {
    if let Some(state) = app.try_state::<crate::app_state::AppState>() {
        if !dto.authenticated {
            state.suspend_capture();
        }
        state.ask_desk().refresh_access();
    }
    // Includes definitive 401 responses in the background refresh path,
    // which do not go through the explicit sign-out command.
    // Losing Pro leaves desktop drafts available on Free, and a task that waits
    // sees for itself whether that is only for now.
    if !dto.authenticated {
        crate::assistant::reset(app);
    }
    let _ = app.emit("auth-state-changed", dto);
}

fn emit_auth_state(app: &AppHandle) {
    if let Some(dto) = app.state::<AuthState>().event_dto(false) {
        publish_auth_state(app, dto);
    }
}

/// Surface a sign-in failure. The login window may have been closed during the
/// browser round-trip, so re-show it first — without a window the error event
/// has no listener and the failure would be invisible. (If the window is only
/// now being created the message can lose the race with its page load; it then
/// falls back to the default sign-in buttons, which is still visible feedback.)
fn notify_login_error(app: &AppHandle, message: &str) {
    // A rejected callback while a session is already active — a stale link
    // replayed by the browser on restore, or a stray/malicious URL — must not
    // yank a signed-in user to the login window. The rejection is already
    // logged at the call site; there is nothing for the user to fix.
    let state = app.state::<AuthState>();
    // A previous browser tab may return during a fresh attempt. Do not send
    // its unscoped error to a window waiting on the new login.
    if state.is_authenticated() || state.login_in_progress() {
        return;
    }
    show_login(app);
    let _ = app.emit(
        "login-error",
        ErrorPayload {
            message: message.into(),
        },
    );
}

pub(crate) fn show_login(app: &AppHandle) {
    // Never create the window inline. This is reachable from inside an event
    // emit on the main thread (the deep-link callback, the `open-login`
    // listener), where `run_on_main_thread` runs its closure immediately and
    // webview creation can deadlock against a concurrent `emit_auth_state`
    // from a tokio thread taking the same manager locks in the opposite
    // order (observed as a hard main-thread hang). Hopping through the async
    // runtime queues the creation as its own event-loop turn instead.
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        let h = handle.clone();
        let _ = handle.run_on_main_thread(move || {
            if h.state::<AuthState>().is_authenticated() {
                return;
            }
            if let Err(e) = crate::windows::show_login(&h) {
                eprintln!("keebye: failed to open login window: {e}");
            }
        });
    });
}

// ---------------------------------------------------------------------------
// Launch + background upkeep
// ---------------------------------------------------------------------------

/// Decide the launch window (login vs onboarding), validate any stored session
/// against the backend, and start the refresh/profile loop. Call once from
/// `setup` after both `AuthState` and `AppState` are managed.
pub fn start(app: &AppHandle) {
    let state = app.state::<AuthState>();
    let stored = state.snapshot();

    if auth_destination(&state.dto()) == AuthDestination::Settings {
        crate::windows::show_settings_deferred(app);
        spawn_upkeep(app.clone());
        return;
    }

    // Core access depends only on the authenticated session.
    enforce_entitlement(app);

    if state.is_authenticated() {
        // Signed in from the keychain (or dev bypass): normal launch path.
        if !app.state::<crate::app_state::AppState>().onboarding_done() {
            if let Err(e) = crate::windows::show_onboarding(app) {
                eprintln!("keebye: failed to open onboarding: {e}");
            }
        } else {
            // Onboarding done but a permission may have been lost since (fresh
            // reinstall, update that re-signed the app): reopen the wizard as
            // a repair surface instead of leaving the hotkey silently dead.
            repair_permissions_if_needed(app);
        }
        // Confirm the trusted-for-now session in the background; a definitive
        // rejection signs out, anything transient keeps the offline grace.
        if stored.is_some() && !dev_bypass() {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                sync_background(&app).await;
            });
        }
    } else if stored.is_some() {
        // A stored token that has expired by this computer's clock: show login
        // now and still try to renew it, since the clock may be wrong. The
        // server refuses a token that really has expired, and that needs a new
        // sign-in. While it cannot be reached, the upkeep loop keeps asking.
        let task_app = app.clone();
        tauri::async_runtime::spawn(async move {
            sync_background(&task_app).await;
        });
        show_login(app);
    } else {
        show_login(app);
    }

    spawn_upkeep(app.clone());
}

/// Refresh a stored-but-expired session. Success flips the app to signed in;
/// a definitive rejection drops the stored session; a transient failure keeps
/// it for a later retry (offline grace).
async fn recovered_session(base: &str, session: StoredSession) -> Result<StoredSession, AuthError> {
    let mut refreshed = match refreshed_session(base, session.clone()).await {
        // The server also answers 401 here when it cannot look the account up.
        // The profile request tells that apart from a session that is over.
        Err(AuthError::Unauthorized) => return profiled_session(base, session).await,
        refreshed => refreshed?,
    };
    match fetch_profile_at(base, &refreshed.token).await {
        Ok((user, entitlement)) => {
            refreshed.set_verified_profile(user, entitlement);
        }
        Err(AuthError::Unauthorized) => return Err(AuthError::Unauthorized),
        Err(AuthError::Transient(_)) => {}
    }
    Ok(refreshed)
}

/// Re-read the plan, then renew the token if it is due. The server has just
/// accepted the current token, so a renewal that fails for any reason leaves it
/// in place, and the next plan check tries again.
async fn checked_session(base: &str, session: StoredSession) -> Result<StoredSession, AuthError> {
    let session = profiled_session(base, session).await?;
    if !renewal_due(&session, now_ms()) {
        return Ok(session);
    }
    match refreshed_session(base, session.clone()).await {
        Ok(renewed) => Ok(renewed),
        Err(e) => {
            eprintln!("keebye: session renewal deferred: {e:?}");
            Ok(session)
        }
    }
}

async fn refreshed_session(base: &str, session: StoredSession) -> Result<StoredSession, AuthError> {
    let mut refreshed = refresh_token_at(base, &session.token).await?;
    refreshed.user = session.user;
    refreshed.entitlement = session.entitlement;
    refreshed.premium_verified_at_ms = session.premium_verified_at_ms;
    Ok(refreshed)
}

async fn profiled_session(
    base: &str,
    mut session: StoredSession,
) -> Result<StoredSession, AuthError> {
    let (user, entitlement) = fetch_profile_at(base, &session.token).await?;
    // A successful unscoped/Free response removes cached premium immediately.
    session.set_verified_profile(user, entitlement);
    Ok(session)
}

fn persist_session(session: Option<&StoredSession>) -> Result<(), String> {
    match session {
        Some(session) => keychain_save(session),
        None => keychain_clear(),
    }
}

async fn sync_background(app: &AppHandle) {
    let before = app.state::<AuthState>().dto();
    if app
        .state::<AuthState>()
        .sync_background(&backend_url(), persist_session)
        .await
    {
        emit_auth_state(app);
        match window_after_sync(&before, &app.state::<AuthState>().dto()) {
            Some(AuthDestination::Settings) => crate::windows::show_settings_deferred(app),
            Some(AuthDestination::Login) => show_login(app),
            Some(AuthDestination::SignedIn) => on_signed_in(app),
            None => {}
        }
    }
}

fn enforce_entitlement(app: &AppHandle) {
    let state = app.state::<AuthState>();
    {
        let _guard = lock(&state.generation);
        state.sync_gate();
    }
    // Expired premium changes effective engines without closing the Free gate.
    if let Some(dto) = state.event_dto(true) {
        publish_auth_state(app, dto);
    }
}

/// Minute tick: every ~10 minutes re-fetch the profile (plan changes) and renew
/// a token that is due. Close to its expiry, try the renewal every minute. Once
/// a day the history lets go of what is too old, also while nobody is signed in.
fn spawn_upkeep(app: AppHandle) {
    if dev_bypass() {
        return;
    }
    tauri::async_runtime::spawn(async move {
        let mut ticks: u32 = 0;
        // Opening the history has just done it.
        let mut pruned = SystemTime::now();
        loop {
            tokio::time::sleep(TICK).await;
            ticks = ticks.wrapping_add(1);
            if due(pruned, PRUNE_EVERY, SystemTime::now()) {
                pruned = SystemTime::now();
                app.state::<crate::app_state::AppState>().prune_history();
            }
            // Keep the hotkey gate synchronized with authentication.
            enforce_entitlement(&app);
            let Some((_, session)) = app.state::<AuthState>().snapshot() else {
                continue;
            };
            if !app.state::<AuthState>().is_authenticated()
                || renewal_urgent(&session, now_ms())
                || ticks % PROFILE_REFRESH_TICKS == 0
            {
                sync_background(&app).await;
            }
        }
    });
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

/// Current auth snapshot for the UI. Also kicks a background profile refresh
/// (like geek-bye refreshing on settings open) so a plan change shows up.
#[tauri::command]
pub fn auth_get_state(app: AppHandle, state: tauri::State<'_, AuthState>) -> AuthStateDto {
    if state.is_authenticated() && !dev_bypass() {
        if state.snapshot().is_some() {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                sync_background(&app).await;
            });
        }
    }
    state.dto()
}

/// What the Account page says about the plan, without asking anyone.
#[tauri::command]
pub fn account_plan_now(state: tauri::State<'_, AuthState>) -> AccountPlanDto {
    state.account_plan(None)
}

/// Check the plan and its billing details online, then say what is known.
#[tauri::command]
pub async fn account_plan_refresh(app: AppHandle) -> Result<AccountPlanDto, String> {
    let state = app.state::<AuthState>();
    if dev_bypass() {
        return Ok(state.account_plan(None));
    }
    sync_background(&app).await;
    let answered = state.refresh_billing(&backend_url(), keychain_save).await;
    Ok(state.account_plan(Some(answered)))
}

/// [`AuthState::pro_refusal`] for code that holds the app only.
pub(crate) fn pro_refusal(app: &AppHandle, needs: &'static str) -> &'static str {
    app.try_state::<AuthState>()
        .map_or(needs, |auth| auth.pro_refusal(needs))
}

/// Open a page on the hosted site (terms, privacy, pricing) in the system
/// browser. Lives here so the `KEEBYE_FRONTEND_URL` dev override applies to
/// every outbound link, not just the login page.
#[tauri::command]
pub fn auth_open_site(app: AppHandle, path: String) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    app.opener()
        .open_url(format!("{}{path}", frontend_url()), None::<&str>)
        .map_err(|e| format!("could not open browser: {e}"))
}

/// Open the hosted login page in the system browser with a fresh state nonce.
/// `method` preselects the provider (`google` | `otp`).
#[tauri::command]
pub fn auth_open_login(
    app: AppHandle,
    state: tauri::State<'_, AuthState>,
    method: Option<String>,
) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    state.open_login(method.as_deref(), |url| {
        app.opener().open_url(url, None::<&str>).is_ok()
    })
}

/// Cancel browser login and any in-flight completion, preserving an active session.
#[tauri::command]
pub fn auth_cancel_login(app: AppHandle, state: tauri::State<'_, AuthState>) {
    state.cancel_login();
    emit_auth_state(&app);
}

/// Sign out: clear the session and show the login window.
#[tauri::command]
pub fn auth_logout(app: AppHandle) {
    let account = app.state::<AuthState>().account_key();
    expire_session(&app);
    if let Some(account) = account {
        crate::factory_runs::signed_out(&app, account);
    }
}

// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    /// Build an [`AuthState`] directly, bypassing [`AuthState::new`] so the
    /// test never touches the real Keychain.
    fn state_with_entitlement(e: Option<Entitlement>) -> AuthState {
        AuthState {
            premium: Mutex::new(PremiumLease::default()),
            published_capabilities: Mutex::new(None),
            authenticated: Arc::new(AtomicBool::new(true)),
            dictation_gate: Arc::new(AtomicBool::new(true)),
            session: Mutex::new(None),
            user: Mutex::new(Some(UserProfile {
                email: "a@b.c".into(),
                name: None,
                plan: "pro".into(),
            })),
            entitlement: Mutex::new(e),
            generation: Mutex::new(0),
            storage_error: Mutex::new(None),
            login: RwLock::new(LoginEpoch::default()),
            background_busy: AtomicBool::new(false),
            pending_states: Mutex::new(Vec::new()),
            dev_pro: AtomicBool::new(false),
        }
    }

    /// Run `dto` on a detached thread and give up after `DTO_TIMEOUT`.
    ///
    /// A deadlocked `dto` never returns, so calling it inline (or joining the
    /// worker) would hang the whole test binary instead of failing it. The
    /// stranded thread dies with the process when the run ends.
    fn dto_within_timeout(state: AuthState) -> AuthStateDto {
        const DTO_TIMEOUT: Duration = Duration::from_secs(5);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(state.dto());
        });
        rx.recv_timeout(DTO_TIMEOUT)
            .expect("dto() deadlocked: it takes the same mutex twice in one expression")
    }

    /// `dto` is the settings window's first call (via `auth_get_state`) and
    /// also runs on the upkeep thread every minute. Reading one of its `Mutex`
    /// fields twice inside the returned struct literal self-deadlocks — the
    /// guards are temporaries that live to the end of the block, and
    /// `std::sync::Mutex` is not reentrant — which hangs the caller *and*
    /// strands the mutex for every other thread.
    #[test]
    fn dto_takes_each_lock_once_and_never_deadlocks() {
        let dto = dto_within_timeout(state_with_entitlement(Some(Entitlement {
            app: Some("keebye".into()),
            expires_at_ms: None,
            status: "pro".into(),
            trial_ends_at_ms: None,
            trial_days: None,
        })));
        assert!(dto.authenticated);
        assert!(dto.entitled);
        assert!(dto.entitlement.is_some());
        assert_eq!(dto.user.map(|u| u.email).as_deref(), Some("a@b.c"));
    }

    /// The snapshot must still carry the entitlement it derived `entitled`
    /// from — dropping one of the two reads would clear the deadlock but lie
    /// to the Account card.
    #[test]
    fn dto_reports_entitlement_and_derived_flag_together() {
        let dto = dto_within_timeout(state_with_entitlement(Some(Entitlement {
            app: Some("keebye".into()),
            expires_at_ms: None,
            status: "trial_expired".into(),
            trial_ends_at_ms: None,
            trial_days: None,
        })));
        assert!(dto.entitled);
        assert_eq!(
            dto.entitlement.map(|e| e.status).as_deref(),
            Some("trial_expired")
        );
    }

    fn free_entitlement() -> Entitlement {
        Entitlement {
            app: Some("keebye".into()),
            expires_at_ms: None,
            status: "free".into(),
            trial_ends_at_ms: None,
            trial_days: None,
        }
    }

    #[test]
    fn dev_pro_override_reads_as_pro_in_memory_only() {
        let state = state_with_entitlement(Some(free_entitlement()));
        state.dev_pro.store(true, Ordering::Relaxed);
        let caps = state.capabilities();
        assert!(caps.canary && caps.local_llm && caps.ai_factory);
        assert!(caps.terminal_mode && caps.agent_tools);
        let dto = state.dto();
        assert_eq!(dto.plan_label, "Pro (dev)");
        assert!(!dto.premium_verification_required);
        assert_eq!(
            dto.entitlement.as_ref().map(|e| e.status.as_str()),
            Some("pro")
        );
        // Nothing stored changes: the cached entitlement and session stay as the
        // server left them, so nothing can persist or be sent.
        assert_eq!(lock(&state.entitlement).as_ref().unwrap().status, "free");
        assert!(lock(&state.session).is_none());
    }

    #[test]
    fn dev_pro_override_needs_a_signed_in_account() {
        let state = state_with_entitlement(Some(free_entitlement()));
        state.dev_pro.store(true, Ordering::Relaxed);
        state.authenticated.store(false, Ordering::Relaxed);
        assert_eq!(state.capabilities(), Capabilities::default());
        assert_eq!(state.dto().plan_label, "Free");
    }

    #[test]
    fn plan_label_without_override_follows_the_entitlement() {
        let state = state_with_entitlement(Some(free_entitlement()));
        assert_eq!(state.dto().plan_label, "Free");
        assert!(!state.capabilities().ai_factory);
    }

    /// No sentence of the app needs the account id, so it is not kept.
    #[test]
    fn the_account_key_is_the_email_and_ends_with_the_session() {
        let state = state_with_entitlement(None);
        assert_eq!(state.account_key().as_deref(), Some("a@b.c"));
        state.authenticated.store(false, Ordering::Relaxed);
        assert_eq!(state.account_key(), None);
    }

    #[test]
    fn the_account_id_of_an_answer_or_an_older_session_is_dropped() {
        for id in [serde_json::json!("u-42"), serde_json::json!(42)] {
            let (user, _, _) = parse_verify(serde_json::json!({
                "user": { "id": id, "email": "a@b.c" },
                "expiresAt": 1i64
            }))
            .unwrap();
            let json = serde_json::to_value(&user).unwrap();
            assert!(json.get("id").is_none(), "{json}");
            assert_eq!(json["email"], "a@b.c");
        }
    }

    /// No entitlement at all (older backend / offline first run) fails OPEN.
    #[test]
    fn dto_without_entitlement_stays_entitled() {
        let dto = dto_within_timeout(state_with_entitlement(None));
        assert!(dto.entitled);
        assert!(dto.entitlement.is_none());
    }

    #[test]
    fn callback_parses_and_percent_decodes() {
        let cb = parse_callback(
            "keebye://auth/callback?token=aa.bb.cc&userId=u1&email=teo%40example.com&name=Teo%20D&state=n1",
        )
        .unwrap();
        assert_eq!(cb.token, "aa.bb.cc");
        assert_eq!(cb.email, "teo@example.com");
        assert_eq!(cb.name.as_deref(), Some("Teo D"));
        assert_eq!(cb.state, "n1");
    }

    #[test]
    fn callback_rejects_wrong_url() {
        assert!(parse_callback("https://auth/callback?token=a.b.c&email=a@b&state=s").is_err());
        assert!(parse_callback("keebye://other/callback?token=a.b.c&email=a@b&state=s").is_err());
        assert!(parse_callback("not a url").is_err());
    }

    #[test]
    fn callback_rejects_missing_or_malformed_params() {
        // No token.
        assert!(parse_callback("keebye://auth/callback?email=a@b.c&state=s").is_err());
        // Token without three JWT segments.
        assert!(parse_callback("keebye://auth/callback?token=abc&email=a@b.c&state=s").is_err());
        assert!(parse_callback("keebye://auth/callback?token=a..c&email=a@b.c&state=s").is_err());
        // Email without an @.
        assert!(parse_callback("keebye://auth/callback?token=a.b.c&email=nope&state=s").is_err());
        // Empty state.
        assert!(parse_callback("keebye://auth/callback?token=a.b.c&email=a@b.c&state=").is_err());
    }

    fn bare_state() -> AuthState {
        AuthState {
            premium: Mutex::new(PremiumLease::default()),
            published_capabilities: Mutex::new(None),
            authenticated: Arc::new(AtomicBool::new(false)),
            dictation_gate: Arc::new(AtomicBool::new(false)),
            session: Mutex::new(None),
            user: Mutex::new(None),
            entitlement: Mutex::new(None),
            generation: Mutex::new(0),
            storage_error: Mutex::new(None),
            login: RwLock::new(LoginEpoch::default()),
            background_busy: AtomicBool::new(false),
            pending_states: Mutex::new(Vec::new()),
            dev_pro: AtomicBool::new(false),
        }
    }

    #[test]
    fn old_or_malformed_links_cannot_cancel_a_new_login_or_its_verification() {
        let state = bare_state();
        let old = state.issue_state_nonce();
        let new = state.issue_state_nonce();
        for url in [
            format!("keebye://auth/callback?state={old}"),
            format!("https://auth/callback?state={new}"),
            format!("keebye://auth/callback?state={old}&state={new}"),
        ] {
            reject_invalid_callback(&state, &url);
            assert!(state.login_in_progress());
        }
        let generation = state.begin_login(&new).unwrap();
        reject_invalid_callback(&state, &format!("keebye://auth/callback?state={new}"));
        assert!(state.login_in_progress());
        assert_eq!(*lock(&state.generation), generation);

        let next = state.issue_state_nonce();
        reject_invalid_callback(&state, &format!("keebye://auth/callback?state={next}"));
        assert!(!state.login_in_progress());
        assert!(state.begin_login(&next).is_none());
    }

    #[test]
    fn opener_failure_releases_the_login_gate_and_expires_only_that_attempt() {
        let state = bare_state();
        let mut pending = String::new();
        let error = state
            .open_login(Some("otp"), |url| {
                assert!(url.ends_with("&method=otp"));
                pending = lock(&state.pending_states)[0].0.clone();
                assert!(url.contains(&pending));
                false
            })
            .unwrap_err();
        assert!(!error.contains(&pending));
        assert!(state.begin_login(&pending).is_none());
        assert!(!state.login_in_progress());

        let mut replacement = String::new();
        let _ = state.open_login(Some("google"), |url| {
            assert!(url.ends_with("&method=google"));
            replacement = state.issue_state_nonce();
            false
        });
        assert!(state.login_in_progress());
        assert!(state.begin_login(&replacement).is_some());
    }

    #[test]
    fn login_accepts_only_known_provider_choices_before_creating_a_nonce() {
        let state = bare_state();
        assert!(state
            .open_login(Some("other"), |_| panic!("unexpected browser"))
            .is_err());
        assert!(!state.login_in_progress());
        assert!(lock(&state.pending_states).is_empty());
        state
            .open_login(None, |url| !url.contains("&method="))
            .unwrap();
        assert!(state.login_in_progress());
    }

    #[test]
    fn shortcut_survives_refresh_but_cannot_move_to_the_next_login() {
        let state = state_with_entitlement(None);
        let before = state.try_capture_epoch().unwrap();
        assert!(state.finish_request(before, Ok(cached_session()), |_| {
            assert_eq!(state.try_capture_epoch(), Some(before));
            Ok(())
        }));
        assert_eq!(state.try_capture_epoch(), state.session_epoch());
        let (nonce, attempt) = state.issue_login();
        assert_eq!(state.begin_login(&nonce), Some(attempt));
        assert!(state.install(attempt, cached_session(), true, |_| {
            assert!(state.try_capture_epoch().is_none());
            Ok(())
        }));
        assert_ne!(state.try_capture_epoch(), Some(before));
        assert_eq!(state.try_capture_epoch(), state.session_epoch());
        assert!(state.clear(None, || {
            assert!(state.try_capture_epoch().is_none());
            Ok(())
        }));
        assert!(state.try_capture_epoch().is_none());
    }

    #[test]
    fn shortcut_pins_the_signed_in_account_without_waiting_on_an_auth_change() {
        let state = state_with_entitlement(None);
        assert_eq!(state.try_capture_epoch(), Some(0));
        {
            let _reading_profile = lock(&state.generation);
            let _reading_login = state.login.read().unwrap();
            assert_eq!(state.try_capture_epoch(), Some(0));
        }
        {
            let _changing = state.login.write().unwrap();
            assert!(state.try_capture_epoch().is_none());
        }
        let _ = state.issue_state_nonce();
        assert_eq!(state.try_capture_epoch(), None);
        state.cancel_login_generation(None);
        assert_eq!(state.try_capture_epoch(), Some(2));
        state.authenticated.store(false, Ordering::Release);
        assert_eq!(state.try_capture_epoch(), None);
    }

    #[test]
    fn state_nonce_is_single_use() {
        let state = bare_state();
        let nonce = state.issue_state_nonce();
        assert!(state.consume_state_nonce(&nonce));
        assert!(!state.consume_state_nonce(&nonce));
        assert!(!state.consume_state_nonce("never-issued"));
    }

    #[test]
    fn state_nonce_expires() {
        let state = bare_state();
        lock(&state.pending_states).push((
            "old".into(),
            Instant::now() - STATE_TTL - Duration::from_secs(1),
        ));
        assert!(!state.consume_state_nonce("old"));
    }

    #[test]
    fn envelope_unwraps_data_when_present() {
        let wrapped: serde_json::Value =
            serde_json::json!({ "success": true, "data": { "token": "t" } });
        assert_eq!(
            unwrap_envelope(wrapped),
            serde_json::json!({ "token": "t" })
        );
        let bare = serde_json::json!({ "token": "t" });
        assert_eq!(unwrap_envelope(bare.clone()), bare);
    }

    #[test]
    fn verify_response_parses() {
        let (user, exp, entitlement) = parse_verify(serde_json::json!({
            "user": { "id": "u1", "email": "a@b.c", "name": "A", "plan": "pro", "role": "user" },
            "expiresAt": 1_700_000_000_000i64
        }))
        .unwrap();
        assert_eq!(user.email, "a@b.c");
        assert_eq!(user.plan, "pro");
        assert_eq!(exp, 1_700_000_000_000);
        // No entitlement in the response (older backend) ⇒ None, not an error.
        assert!(entitlement.is_none());
        // Plan defaults to free when the backend omits it.
        let (user, _, _) = parse_verify(serde_json::json!({
            "user": { "email": "a@b.c" },
            "expiresAt": 1i64
        }))
        .unwrap();
        assert_eq!(user.plan, "free");
        // Missing expiry is an error, never a silent default.
        assert!(parse_verify(serde_json::json!({ "user": { "email": "a@b.c" } })).is_err());
    }

    #[test]
    fn verify_response_carries_entitlement() {
        let (_, _, entitlement) = parse_verify(serde_json::json!({
            "user": { "email": "a@b.c" },
            "expiresAt": 1i64,
            "entitlement": {
                "app": "keebye",
                "status": "trialing",
                "trialDays": 14,
                "trialStartedAt": "2026-07-18T00:00:00.000Z",
                "trialEndsAt": "2026-08-01T00:00:00.000Z",
                "trialEndsAtMs": 1_785_542_400_000i64
            }
        }))
        .unwrap();
        let e = entitlement.expect("entitlement parsed");
        assert_eq!(e.status, "trialing");
        assert_eq!(e.trial_ends_at_ms, Some(1_785_542_400_000));
        assert_eq!(e.trial_days, Some(14));
        // A malformed entitlement degrades to None (fail-open), never an error.
        let (_, _, entitlement) = parse_verify(serde_json::json!({
            "user": { "email": "a@b.c" },
            "expiresAt": 1i64,
            "entitlement": "garbage"
        }))
        .unwrap();
        assert!(entitlement.is_none());
    }

    #[test]
    fn entitlement_gate_matrix() {
        let now = 1_000_000i64;
        let ent = |status: &str, ends: Option<i64>| Entitlement {
            app: Some("keebye".into()),
            expires_at_ms: None,
            status: status.into(),
            trial_ends_at_ms: ends,
            trial_days: Some(14),
        };
        // Unknown ⇒ open (older backend, dev bypass, pre-update session).
        assert!(compute_entitled(None, now));
        assert!(compute_entitled(Some(&ent("pro", None)), now));
        assert!(compute_entitled(Some(&ent("trialing", Some(now + 1))), now));
        assert!(compute_entitled(Some(&ent("trialing", Some(now))), now));
        assert!(compute_entitled(Some(&ent("trialing", Some(now - 1))), now));
        // trialing without a deadline ⇒ open (server owns the truth).
        assert!(compute_entitled(Some(&ent("trialing", None)), now));
        assert!(compute_entitled(Some(&ent("trial_expired", None)), now));
        // Desktop calls create the trial server-side; seeing this state here
        // is an anomaly ⇒ fail open, next poll corrects it.
        assert!(compute_entitled(Some(&ent("trial_not_started", None)), now));
        // Forward-compat: unknown statuses never brick the app.
        assert!(compute_entitled(
            Some(&ent("some_future_status", None)),
            now
        ));
    }

    #[test]
    fn stored_sessions_from_older_builds_still_deserialize() {
        let legacy: StoredSession =
            serde_json::from_str(r#"{"token":"a.b.c","expires_at_ms":123}"#).unwrap();
        assert!(legacy.entitlement.is_none());
        assert!(legacy.user.is_none());
        // And round-trip with entitlement present.
        let with_ent = StoredSession {
            premium_verified_at_ms: None,
            token: "a.b.c".into(),
            expires_at_ms: 123,
            received_at_ms: None,
            user: None,
            billing: None,
            entitlement: Some(Entitlement {
                app: Some("keebye".into()),
                expires_at_ms: None,
                status: "trialing".into(),
                trial_ends_at_ms: Some(456),
                trial_days: Some(14),
            }),
        };
        let json = serde_json::to_string(&with_ent).unwrap();
        let back: StoredSession = serde_json::from_str(&json).unwrap();
        assert_eq!(back.entitlement, with_ent.entitlement);
    }

    #[test]
    fn only_401_ends_the_session() {
        assert!(classify_status(200).is_none());
        assert!(matches!(
            classify_status(401),
            Some(AuthError::Unauthorized)
        ));
        // The server never answers 403. A web filter in between does.
        assert!(matches!(
            classify_status(403),
            Some(AuthError::Transient(_))
        ));
        assert!(matches!(
            classify_status(429),
            Some(AuthError::Transient(_))
        ));
        assert!(matches!(
            classify_status(500),
            Some(AuthError::Transient(_))
        ));
    }

    #[test]
    fn foreign_app_entitlement_never_grants_pro() {
        assert!(parse_entitlement(&serde_json::json!({
            "entitlement": { "app": "geekbye", "status": "pro" }
        }))
        .is_none());
    }

    #[test]
    fn premium_requires_product_provenance_and_recent_profile() {
        for app in [
            serde_json::Value::Null,
            serde_json::json!("geekbye"),
            serde_json::json!(1),
        ] {
            assert!(parse_entitlement(
                &serde_json::json!({"entitlement":{"app":app,"status":"pro"}})
            )
            .is_none());
        }
        assert!(parse_entitlement(&serde_json::json!({"entitlement":{"status":"pro"}})).is_none());
        for variant in 0..4 {
            let state = bare_state();
            let mut session = cached_session();
            match variant {
                0 => session.entitlement.as_mut().unwrap().app = None,
                1 => session.premium_verified_at_ms = None,
                2 => session.premium_verified_at_ms = Some(now_ms() + 60_000),
                _ => {
                    session.premium_verified_at_ms =
                        Some(now_ms() - crate::entitlements::PREMIUM_GRACE_MS)
                }
            }
            state.install(0, session, true, |_| Ok(()));
            assert_eq!(state.capabilities(), Capabilities::default());
            assert!(state.dto().authenticated);
            assert!(state.gate().load(Ordering::Relaxed));
            assert!(state.dto().premium_verification_required);
            // Paid, so no sentence may ask to buy it.
            assert_eq!(
                state.pro_refusal("Needs Pro."),
                keebye_core::account::PRO_PAUSED
            );
        }
        let free = state_with_entitlement(Some(free_entitlement()));
        assert_eq!(free.pro_refusal("Needs Pro."), "Needs Pro.");
        assert_eq!(bare_state().pro_refusal("Needs Pro."), "Needs Pro.");
    }

    #[test]
    fn verified_profile_renews_legacy_cache_and_server_expiry_caps_dto() {
        let mut session = cached_session();
        session.premium_verified_at_ms = None;
        let end = now_ms() + 60_000;
        let entitlement = parse_entitlement(&serde_json::json!({
            "entitlement": {"app":"keebye", "status":"pro", "expiresAtMs":end}
        }))
        .unwrap();
        session.set_verified_profile(session.user.clone().unwrap(), Some(entitlement));
        let encoded = serde_json::to_string(&session).unwrap();
        let restored: StoredSession = serde_json::from_str(&encoded).unwrap();
        assert_eq!(restored.premium_proof(), session.premium_proof());
        let state = bare_state();
        assert!(state.install(0, restored, true, |_| Ok(())));
        let dto = state.dto();
        assert!(dto.capabilities.canary);
        assert_eq!(dto.premium_valid_until_ms, Some(end));
        assert!(!dto.premium_verification_required);
        let json = serde_json::to_value(dto).unwrap();
        assert_eq!(json["premium_valid_until_ms"], end);
        assert_eq!(json["entitlement"]["app"], "keebye");
        assert_eq!(json["entitlement"]["expiresAtMs"], end);
        assert!(json.get("premium_verified_at_ms").is_none());
    }

    #[test]
    fn expired_server_entitlement_never_grants_premium_even_after_fresh_profile() {
        let mut session = cached_session();
        let mut entitlement = session.entitlement.clone().unwrap();
        entitlement.expires_at_ms = Some(now_ms() - 1);
        session.set_verified_profile(session.user.clone().unwrap(), Some(entitlement));
        let state = bare_state();
        assert!(state.install(0, session, true, |_| Ok(())));
        assert!(!state.capabilities().canary);
        assert!(state.dto().authenticated && state.dto().entitled);
    }

    #[test]
    fn expiry_emits_capability_change_once_and_keeps_free_access() {
        let state = bare_state();
        let session = cached_session();
        let proof = session.premium_proof().unwrap();
        state.install(0, session, true, |_| Ok(()));
        assert!(state.event_dto(false).unwrap().capabilities.canary);
        // Deterministically consume the runtime deadline before the upkeep poll.
        assert!(!lock(&state.premium).valid(
            now_ms(),
            Instant::now() + Duration::from_millis(crate::entitlements::PREMIUM_GRACE_MS as u64)
        ));
        assert!(!state.capabilities().canary);
        let expired = state.event_dto(true).unwrap();
        assert!(!expired.capabilities.canary);
        assert!(expired.authenticated && expired.entitled);
        assert!(state.gate().load(Ordering::Relaxed));
        assert!(state.event_dto(true).is_none());
        // Reinstalling the same proof (token refresh) cannot revive premium.
        let (generation, session) = state.snapshot().unwrap();
        assert_eq!(session.premium_proof(), Some(proof));
        assert!(state.install(generation, session, true, |_| Ok(())));
        assert!(!state.capabilities().canary);
    }

    #[tokio::test]
    async fn token_refresh_never_renews_profile_verification() {
        let (base, _, release, worker) = mock_http_sequence(vec![
            (
                200,
                r#"{"token":"new.jwt.signature","expiresAt":9999999999999}"#,
                "POST /api/geekbye/auth/refresh ",
            ),
            (500, "{}", "GET /api/user/me "),
        ]);
        release.send(()).unwrap();
        let mut session = cached_session();
        session.premium_verified_at_ms = Some(now_ms() - crate::entitlements::PREMIUM_GRACE_MS);
        let original = session.premium_verified_at_ms;
        let refreshed = recovered_session(&base, session).await.unwrap();
        assert_eq!(refreshed.premium_verified_at_ms, original);
        let state = bare_state();
        state.install(0, refreshed, true, |_| Ok(()));
        assert!(!state.capabilities().canary);
        assert!(state.dto().authenticated);
        worker.join().unwrap();
    }

    fn cached_session() -> StoredSession {
        StoredSession {
            premium_verified_at_ms: Some(now_ms()),
            token: "old.jwt.signature".into(),
            expires_at_ms: 1,
            received_at_ms: None,
            billing: None,
            user: Some(UserProfile {
                email: "old@example.test".into(),
                name: Some("Old".into()),
                plan: "pro".into(),
            }),
            entitlement: Some(Entitlement {
                app: Some("keebye".into()),
                expires_at_ms: None,
                status: "pro".into(),
                trial_ends_at_ms: None,
                trial_days: None,
            }),
        }
    }

    /// Real HTTP boundary; bounded socket reads and a release barrier make
    /// stale responses deterministic without sleeping or using real credentials.
    fn mock_http(
        status: u16,
        body: &str,
        expected: &str,
    ) -> (
        String,
        std::sync::mpsc::Receiver<()>,
        std::sync::mpsc::Sender<()>,
        std::thread::JoinHandle<()>,
    ) {
        mock_http_sequence(vec![(status, body, expected)])
    }

    fn mock_http_sequence(
        responses: Vec<(u16, &str, &str)>,
    ) -> (
        String,
        std::sync::mpsc::Receiver<()>,
        std::sync::mpsc::Sender<()>,
        std::thread::JoinHandle<()>,
    ) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let responses: Vec<_> = responses
            .into_iter()
            .map(|(status, body, expected)| (status, body.to_owned(), expected.to_owned()))
            .collect();
        let (seen_tx, seen) = std::sync::mpsc::channel();
        let (release, release_rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            for (index, (status, body, expected)) in responses.into_iter().enumerate() {
                let deadline = Instant::now() + Duration::from_secs(5);
                let mut socket = loop {
                    match listener.accept() {
                        Ok((socket, _)) => break socket,
                        Err(e)
                            if e.kind() == std::io::ErrorKind::WouldBlock
                                && Instant::now() < deadline =>
                        {
                            std::thread::sleep(Duration::from_millis(5))
                        }
                        Err(e) => panic!("HTTP mock accept: {e}"),
                    }
                };
                socket.set_nonblocking(false).unwrap();
                socket
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                socket
                    .set_write_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut request = Vec::new();
                let mut chunk = [0; 1024];
                let header_end = loop {
                    let count = socket.read(&mut chunk).unwrap();
                    assert!(count > 0);
                    request.extend_from_slice(&chunk[..count]);
                    if let Some(at) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                        break at + 4;
                    }
                };
                let headers = String::from_utf8(request[..header_end].to_vec()).unwrap();
                assert!(
                    headers.starts_with(&expected),
                    "unexpected request: {headers}"
                );
                let length: usize = headers
                    .lines()
                    .find_map(|line| {
                        line.to_lowercase()
                            .strip_prefix("content-length:")
                            .map(|s| s.trim().parse().unwrap())
                    })
                    .unwrap_or(0);
                while request.len() < header_end + length {
                    let count = socket.read(&mut chunk).unwrap();
                    assert!(count > 0);
                    request.extend_from_slice(&chunk[..count]);
                }
                if expected.starts_with("GET") || expected.contains("/api/auth/verify") {
                    assert!(headers.to_lowercase().contains("authorization: bearer "));
                } else {
                    let body: serde_json::Value =
                        serde_json::from_slice(&request[header_end..header_end + length]).unwrap();
                    assert_eq!(body["token"], "old.jwt.signature");
                }
                if index == 0 {
                    let _ = seen_tx.send(());
                    release_rx.recv_timeout(Duration::from_secs(5)).unwrap();
                }
                // Simulate an idle connection closed by the peer before headers.
                if status == 0 {
                    continue;
                }
                write!(socket, "HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
            }
        });
        (url, seen, release, worker)
    }

    #[tokio::test]
    async fn recovery_profile_rejection_never_authenticates_but_transient_keeps_cache() {
        for status in [401, 403, 500] {
            let (base, _, release, worker) = mock_http_sequence(vec![
                (
                    200,
                    r#"{"token":"new.jwt.signature","expiresAt":9999999999999}"#,
                    "POST /api/geekbye/auth/refresh ",
                ),
                (status, "{}", "GET /api/user/me "),
            ]);
            release.send(()).unwrap();
            let state = bare_state();
            let kept = status != 401;
            let result = recovered_session(&base, cached_session()).await;
            assert_eq!(result.is_ok(), kept);
            state.finish_request(0, result, |_| Ok(()));
            worker.join().unwrap();
            assert_eq!(state.dto().authenticated, kept);
            if kept {
                assert_eq!(state.dto().user.unwrap().email, "old@example.test");
                assert!(state.dto().capabilities.canary);
            } else {
                assert!(state.snapshot().is_none());
                assert!(!state.dto().capabilities.canary);
            }
        }
    }

    /// The server refuses a renewal with 401 both for a token it no longer
    /// accepts and when it cannot look the account up. The profile request
    /// tells the two apart.
    #[tokio::test]
    async fn a_refused_renewal_ends_the_session_only_when_the_token_is_refused_too() {
        for (status, signed_in) in [(200, true), (403, true), (500, true), (401, false)] {
            let state = bare_state();
            let mut session = cached_session();
            session.expires_at_ms = now_ms() + HOUR_MS / 2;
            state.install(0, session, true, |_| Ok(()));
            let (base, _, release, server) = mock_http_sequence(vec![
                (401, "{}", "POST /api/geekbye/auth/refresh "),
                (
                    status,
                    r#"{"user":{"email":"old@example.test"}}"#,
                    "GET /api/user/me ",
                ),
            ]);
            release.send(()).unwrap();
            state.sync_background(&base, |_| Ok(())).await;
            assert_eq!(state.is_authenticated(), signed_in, "{status}");
            assert_eq!(
                state.snapshot().map(|(_, session)| session.token),
                signed_in.then(|| "old.jwt.signature".to_string())
            );
            server.join().unwrap();
        }
    }

    #[tokio::test]
    async fn a_refused_renewal_never_signs_in_with_an_expired_token() {
        let state = bare_state();
        *lock(&state.session) = Some(cached_session());
        let (base, _, release, server) = mock_http_sequence(vec![
            (401, "{}", "POST /api/geekbye/auth/refresh "),
            (500, "{}", "GET /api/user/me "),
        ]);
        release.send(()).unwrap();
        assert!(
            !state
                .sync_background(&base, |_| panic!("nothing to store"))
                .await
        );
        server.join().unwrap();
        assert!(!state.is_authenticated());
        assert!(state.snapshot().is_some(), "kept for the next attempt");
    }

    #[tokio::test]
    async fn http_verify_then_profile_downgrade_uses_keebye_entitlement_only() {
        let (base, _, release, worker) = mock_http_sequence(vec![
            (
                200,
                r#"{"success":true,"data":{"user":{"email":"verified@example.test","plan":"pro"},"expiresAt":9999999999999,"entitlement":{"app":"keebye","status":"pro"}}}"#,
                "POST /api/auth/verify ",
            ),
            (
                200,
                r#"{"data":{"user":{"email":"verified@example.test","plan":"pro"},"entitlement":{"app":"keebye","status":"pro"}}}"#,
                "GET /api/user/me ",
            ),
            (
                200,
                r#"{"data":{"user":{"email":"verified@example.test","plan":"pro"},"entitlement":{"app":"keebye","status":"free"}}}"#,
                "GET /api/user/me ",
            ),
            (
                200,
                r#"{"user":{"email":"verified@example.test","plan":"pro"}}"#,
                "GET /api/user/me ",
            ),
        ]);
        release.send(()).unwrap();
        let state = bare_state();
        let nonce = state.issue_state_nonce();
        let generation = state.begin_login(&nonce).unwrap();
        let (user, expires_at_ms, entitlement) =
            verify_token_at(&base, "old.jwt.signature").await.unwrap();
        let session = StoredSession {
            premium_verified_at_ms: None,
            token: "old.jwt.signature".into(),
            expires_at_ms,
            received_at_ms: Some(now_ms()),
            user: Some(user),
            entitlement,
            billing: None,
        };
        assert!(state.install(generation, session, true, |_| Ok(())));
        assert!(!state.consume_state_nonce(&nonce));
        assert!(
            !state.capabilities().canary,
            "token verification alone cannot grant Pro"
        );
        let (generation, session) = state.snapshot().unwrap();
        let result = profiled_session(&base, session).await;
        state.finish_request(generation, result, |_| Ok(()));
        assert!(state.capabilities().canary);
        for _ in 0..2 {
            let (generation, session) = state.snapshot().unwrap();
            let result = profiled_session(&base, session).await;
            state.finish_request(generation, result, |_| Ok(()));
            assert!(!state.capabilities().canary);
            assert!(state.gate().load(Ordering::Relaxed));
            assert_eq!(state.dto().user.unwrap().email, "verified@example.test");
        }
        worker.join().unwrap();
        let serialized = serde_json::to_string(&state.dto()).unwrap();
        assert!(!serialized.contains("signature"));
        assert!(!serialized.contains("token"));
    }

    #[tokio::test]
    async fn stale_connection_retries_the_profile_read_once_and_applies_revocation() {
        let path = "GET /api/user/me ";
        let (base, _, release, worker) = mock_http_sequence(vec![
            (0, "", path),
            (
                200,
                r#"{"user":{"email":"old@example.test"},"entitlement":{"app":"keebye","status":"free"}}"#,
                path,
            ),
        ]);
        release.send(()).unwrap();
        let state = bare_state();
        state.install(0, cached_session(), true, |_| Ok(()));
        assert!(state.capabilities().ai_factory);
        let (generation, session) = state.snapshot().unwrap();
        let result = profiled_session(&base, session).await;
        assert!(state.finish_request(generation, result, |_| Ok(())));
        assert!(state.is_authenticated());
        assert!(!state.capabilities().ai_factory);
        worker.join().unwrap();
    }

    #[tokio::test]
    async fn a_retry_that_returns_unauthorized_cannot_reuse_the_cached_plan() {
        let path = "GET /api/user/me ";
        let (base, _, release, worker) = mock_http_sequence(vec![(0, "", path), (401, "{}", path)]);
        release.send(()).unwrap();
        let reply = profiled_session(&base, cached_session()).await;
        assert!(matches!(reply, Err(AuthError::Unauthorized)));
        worker.join().unwrap();
    }

    #[tokio::test]
    async fn http_transient_and_malformed_response_keep_active_session() {
        for (status, body) in [(429, "{}"), (500, "{}"), (200, "bad json"), (200, "{}")] {
            let (base, _, release, worker) = mock_http(status, body, "GET /api/user/me ");
            release.send(()).unwrap();
            let state = bare_state();
            state.install(0, cached_session(), true, |_| Ok(()));
            let (generation, session) = state.snapshot().unwrap();
            let result = profiled_session(&base, session).await;
            assert!(matches!(result, Err(AuthError::Transient(_))));
            assert!(
                !state.finish_request(generation, result, |_| panic!("transient touched storage"))
            );
            assert!(state.dto().authenticated);
            assert!(state.dto().capabilities.canary);
            worker.join().unwrap();
        }
    }

    #[tokio::test]
    async fn refresh_http_preserves_verified_cache() {
        let (base, _, release, worker) = mock_http(
            200,
            r#"{"data":{"token":"new.jwt.signature","expiresAt":9999999999999}}"#,
            "POST /api/geekbye/auth/refresh ",
        );
        release.send(()).unwrap();
        let session = refreshed_session(&base, cached_session()).await.unwrap();
        worker.join().unwrap();
        assert_eq!(session.token, "new.jwt.signature");
        assert_eq!(session.user.as_ref().unwrap().email, "old@example.test");
        assert_eq!(session.entitlement.as_ref().unwrap().status, "pro");
        let state = bare_state();
        let saved = Mutex::new(None);
        assert!(state.finish_request(0, Ok(session), |s| {
            *lock(&saved) = s.cloned();
            Ok(())
        }));
        let persisted = lock(&saved).clone().unwrap();
        let json = serde_json::to_string(&persisted).unwrap();
        let restored: StoredSession = serde_json::from_str(&json).unwrap();
        assert_eq!(restored.user.unwrap().email, "old@example.test");
        assert!(state.dto().capabilities.canary);
    }

    #[tokio::test]
    async fn stale_http_success_and_unauthorized_cannot_replace_logout_or_new_account() {
        for endpoint in ["verify", "profile", "refresh"] {
            for status in [200, 401] {
                for replace in [false, true] {
                    let state = Arc::new(bare_state());
                    state.install(0, cached_session(), true, |_| Ok(()));
                    let nonce = state.issue_state_nonce();
                    let generation = state.begin_login(&nonce).unwrap();
                    let (body, path) = match endpoint {
                        "verify" => (
                            r#"{"user":{"email":"old@example.test"},"expiresAt":9999999999999,"entitlement":{"app":"keebye","status":"pro"}}"#,
                            "POST /api/auth/verify ",
                        ),
                        "profile" => (
                            r#"{"user":{"email":"old@example.test"},"entitlement":{"app":"keebye","status":"pro"}}"#,
                            "GET /api/user/me ",
                        ),
                        _ => (
                            r#"{"token":"new.jwt.signature","expiresAt":9999999999999}"#,
                            "POST /api/geekbye/auth/refresh ",
                        ),
                    };
                    let (base, seen, release, worker) = mock_http(status, body, path);
                    let pending = tokio::spawn(async move {
                        match endpoint {
                            "verify" => verify_token_at(&base, "old.jwt.signature").await.map(
                                |(user, expires_at_ms, entitlement)| StoredSession {
                                    premium_verified_at_ms: None,
                                    token: "old.jwt.signature".into(),
                                    expires_at_ms,
                                    received_at_ms: Some(now_ms()),
                                    user: Some(user),
                                    entitlement,
                                    billing: None,
                                },
                            ),
                            "profile" => profiled_session(&base, cached_session()).await,
                            _ => refreshed_session(&base, cached_session()).await,
                        }
                    });
                    // Blocking wait belongs off this single-thread Tokio runtime.
                    tokio::task::spawn_blocking(move || {
                        seen.recv_timeout(Duration::from_secs(5)).unwrap()
                    })
                    .await
                    .unwrap();
                    if replace {
                        let mut new = cached_session();
                        new.token = "replacement.jwt.signature".into();
                        new.user.as_mut().unwrap().email = "new@example.test".into();
                        new.entitlement = None;
                        let current = *lock(&state.generation);
                        assert!(state.install(current, new, true, |_| Ok(())));
                    } else {
                        state.clear(None, || Ok(()));
                    }
                    release.send(()).unwrap();
                    let result = pending.await.unwrap();
                    let changed = match (endpoint, result) {
                        ("verify", Ok(session)) => state.install(generation, session, true, |_| {
                            panic!("stale login touched storage")
                        }),
                        (_, result) => state.finish_request(generation, result, |_| {
                            panic!("stale response touched storage")
                        }),
                    };
                    assert!(!changed);
                    worker.join().unwrap();
                    let dto = state.dto();
                    assert_eq!(dto.authenticated, replace);
                    assert!(!dto.capabilities.canary);
                    assert_eq!(
                        dto.user.map(|u| u.email),
                        replace.then(|| "new@example.test".to_string())
                    );
                    assert!(!state.consume_state_nonce(&nonce));
                }
            }
        }
    }

    #[test]
    fn premium_actions_survive_refresh_but_not_account_or_plan_changes() {
        let state = bare_state();
        assert_eq!(state.question_epoch(), None);
        let session = cached_session();
        assert!(state.install(0, session.clone(), true, |_| Ok(())));
        let first = state.question_epoch().unwrap();
        assert_eq!(state.cleanup_epoch(), Some(first));
        assert_eq!(state.translation_epoch(), Some(first));
        assert!(state.finish_request(first, Ok(session.clone()), |_| Ok(())));
        assert_eq!(state.question_epoch(), Some(first));
        assert_eq!(state.cleanup_epoch(), Some(first));
        assert_eq!(state.translation_epoch(), Some(first));

        let nonce = state.issue_state_nonce();
        let login = state.begin_login(&nonce).unwrap();
        assert_eq!(state.question_epoch(), None);
        assert_eq!(state.cleanup_epoch(), None);
        assert_eq!(state.translation_epoch(), None);
        assert!(state.install(login, session.clone(), true, |_| Ok(())));
        let second = state.question_epoch().unwrap();
        assert_eq!(state.cleanup_epoch(), Some(second));
        assert_eq!(state.translation_epoch(), Some(second));
        assert_ne!(first, second);

        let mut free = session;
        free.set_verified_profile(free.user.clone().unwrap(), None);
        assert!(state.finish_request(second, Ok(free), |_| Ok(())));
        assert_eq!(state.question_epoch(), None);
        assert_eq!(state.cleanup_epoch(), None);
        assert_eq!(state.translation_epoch(), None);
        assert!(state.is_authenticated());
    }

    #[test]
    fn coding_tasks_require_a_usable_session_in_the_current_login() {
        let state = bare_state();
        assert_eq!(state.task_session_epoch(), None);
        state.install(0, cached_session(), true, |_| Ok(()));
        assert_eq!(state.session_epoch(), Some(1));
        assert_eq!(state.dto().session_revision, 1);
        assert_eq!(state.task_session_epoch(), None);
        let mut valid = cached_session();
        valid.expires_at_ms = now_ms() + EXPIRY_SLACK_MS + 60_000;
        assert!(state.finish_request(1, Ok(valid.clone()), |_| Ok(())));
        assert_eq!(state.task_session_epoch(), Some(1));
        assert_eq!(state.dto().session_revision, 1);
        let nonce = state.issue_state_nonce();
        let next = state.begin_login(&nonce).unwrap();
        assert_eq!(state.task_session_epoch(), None);
        assert!(state.install(next, valid, true, |_| Ok(())));
        assert_ne!(state.task_session_epoch().unwrap(), 1);
        state.clear(None, || Ok(()));
        assert_eq!(state.task_session_epoch(), None);
    }

    #[test]
    fn cancel_login_preserves_account_and_rejects_pending_completion() {
        let state = bare_state();
        state.install(0, cached_session(), true, |_| Ok(()));
        let nonce = state.issue_state_nonce();
        let generation = state.begin_login(&nonce).unwrap();
        state.cancel_login();
        assert!(
            !state.install(generation, cached_session(), true, |_| panic!(
                "canceled write"
            ))
        );
        assert!(state.dto().authenticated);
        assert!(state.dto().capabilities.local_llm);
        let pending = state.issue_state_nonce();
        state.cancel_login();
        assert!(!state.consume_state_nonce(&pending));
    }

    #[test]
    fn logout_serializes_with_an_in_progress_persistence_write() {
        let state = Arc::new(bare_state());
        let stored = Arc::new(Mutex::new(None));
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let writer_state = state.clone();
        let writer_store = stored.clone();
        let writer = std::thread::spawn(move || {
            writer_state.install(0, cached_session(), true, |session| {
                entered_tx.send(()).unwrap();
                release_rx.recv_timeout(Duration::from_secs(5)).unwrap();
                *lock(&writer_store) = Some(session.clone());
                Ok(())
            })
        });
        entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(
            state.generation.try_lock().is_err(),
            "persistence must hold the mutation guard"
        );
        let logout_state = state.clone();
        let logout_store = stored.clone();
        let logout = std::thread::spawn(move || {
            logout_state.clear(None, || {
                *lock(&logout_store) = None;
                Ok(())
            })
        });
        release_tx.send(()).unwrap();
        assert!(writer.join().unwrap());
        assert!(logout.join().unwrap());
        assert!(lock(&stored).is_none());
        assert!(state.snapshot().is_none());
        assert!(!state.gate().load(Ordering::Relaxed));
    }

    #[test]
    fn pending_browser_login_survives_background_profile_success() {
        let state = bare_state();
        state.install(0, cached_session(), true, |_| Ok(()));
        let nonce = state.issue_state_nonce();
        let (generation, mut session) = state.snapshot().unwrap();
        session.entitlement = None;
        state.finish_request(generation, Ok(session), |_| Ok(()));
        assert!(
            state.begin_login(&nonce).is_some(),
            "background profile invalidated browser login"
        );
    }

    #[test]
    fn pending_browser_login_prevents_old_account_recovery() {
        let state = bare_state();
        *lock(&state.session) = Some(cached_session());
        let nonce = state.issue_state_nonce();
        let (generation, session) = state.snapshot().unwrap();
        state.finish_request(generation, Ok(session), |_| Ok(()));
        assert!(
            !state.is_authenticated(),
            "recovery replaced the pending browser attempt"
        );
        assert!(state.begin_login(&nonce).is_some());
    }

    #[tokio::test]
    async fn single_flight_profile_then_refresh_preserves_downgrade_and_new_credentials() {
        let state = Arc::new(bare_state());
        let mut session = cached_session();
        session.expires_at_ms = 9_999_999_999_999;
        state.install(0, session, true, |_| Ok(()));
        let (base, seen, release, server) = mock_http_sequence(vec![
            (
                200,
                r#"{"user":{"email":"old@example.test","plan":"pro"},"entitlement":{"app":"keebye","status":"free"}}"#,
                "GET /api/user/me ",
            ),
            (
                200,
                r#"{"token":"new.jwt.signature","expiresAt":9999999999999}"#,
                "POST /api/geekbye/auth/refresh ",
            ),
            (
                200,
                r#"{"user":{"email":"old@example.test","plan":"pro"},"entitlement":{"app":"keebye","status":"free"}}"#,
                "GET /api/user/me ",
            ),
        ]);
        let first_state = state.clone();
        let first_base = base.clone();
        let first =
            tokio::spawn(async move { first_state.sync_background(&first_base, |_| Ok(())).await });
        tokio::task::spawn_blocking(move || seen.recv_timeout(Duration::from_secs(5)).unwrap())
            .await
            .unwrap();
        // A colliding upkeep/settings request is coalesced before taking a token snapshot.
        assert!(
            !state
                .sync_background(&base, |_| panic!("colliding persistence"))
                .await
        );
        release.send(()).unwrap();
        assert!(first.await.unwrap());
        assert!(!state.capabilities().canary);
        lock(&state.session).as_mut().unwrap().expires_at_ms = 1;
        assert!(state.sync_background(&base, |_| Ok(())).await);
        let (_, saved) = state.snapshot().unwrap();
        assert_eq!(saved.token, "new.jwt.signature");
        assert_eq!(saved.entitlement.unwrap().status, "free");
        assert_eq!(saved.user.unwrap().email, "old@example.test");
        server.join().unwrap();
    }

    fn signed_in_session() -> StoredSession {
        StoredSession {
            received_at_ms: Some(now_ms()),
            expires_at_ms: now_ms() + 7 * DAY_MS,
            ..cached_session()
        }
    }

    const YEARLY: &str = r#"{"success":true,"data":{"subscription":{"appContext":"keebye","status":"active","interval":"year","amount":15999,"currency":"usd","stripeCustomerId":"cus_1","cardLast4":"4242","currentPeriodEnd":"2099-03-14T09:26:53.000Z","cancelAtPeriodEnd":false},"user":{"plan":"pro","isPlanActive":true}}}"#;

    #[tokio::test]
    async fn the_account_page_learns_the_plan_from_the_billing_service() {
        let state = bare_state();
        state.install(0, signed_in_session(), true, |_| Ok(()));
        let before = state.account_plan(None);
        assert_eq!(before.plan.plan, keebye_core::account::Plan::Pro);
        assert_eq!((before.plan.date_ms, before.details_from_ms), (None, None));

        let (base, _, release, server) = mock_http(200, YEARLY, "GET /api/billing/subscription ");
        release.send(()).unwrap();
        let mut saved = None;
        assert!(
            state
                .refresh_billing(&base, |session| {
                    saved = serde_json::to_string(session).ok();
                    Ok(())
                })
                .await
        );
        server.join().unwrap();
        let after = serde_json::to_value(state.account_plan(Some(true))).unwrap();
        assert_eq!(after["plan"], "yearly");
        assert_eq!(after["action"], "manage");
        assert_eq!(after["price"]["amount"], 159.99);
        assert_eq!(after["date_ms"], 4_077_163_613_000_i64);
        assert_eq!(after["answered"], true);
        assert!(after["details_from_ms"].is_i64());
        assert!(after["pro_until_ms"].is_i64() && after["signed_in_until_ms"].is_i64());
        for private in ["old.jwt", "example.test", "cus_1", "4242"] {
            assert!(!after.to_string().contains(private), "{private}");
        }
        // Kept for the next start without internet, without the card.
        let saved = saved.unwrap();
        assert!(!saved.contains("cus_1") && !saved.contains("4242"));
        let stored: StoredSession = serde_json::from_str(&saved).unwrap();
        assert_eq!(stored.billing, state.snapshot().unwrap().1.billing);
    }

    #[tokio::test]
    async fn no_answer_of_the_billing_service_signs_anyone_out() {
        for (status, body) in [
            (401, "{}"),
            (403, "{}"),
            (404, "not found"),
            (500, r#"{"success":false,"error":"no"}"#),
            (503, "{}"),
            (200, "<html>"),
            (200, r#"{"success":true,"data":{}}"#),
        ] {
            let state = bare_state();
            let mut session = signed_in_session();
            session.billing = Some(Billing::default());
            state.install(0, session, true, |_| Ok(()));
            let (base, _, release, server) =
                mock_http(status, body, "GET /api/billing/subscription ");
            release.send(()).unwrap();
            let saved = std::cell::Cell::new(false);
            let answered = state
                .refresh_billing(&base, |_| {
                    saved.set(true);
                    Ok(())
                })
                .await;
            server.join().unwrap();
            assert!(!answered && !saved.get(), "{status} {body}");
            assert!(state.is_authenticated() && state.capabilities().canary);
            // The last good answer stays.
            assert_eq!(
                state.snapshot().unwrap().1.billing,
                Some(Billing::default())
            );
        }
    }

    #[tokio::test]
    async fn a_billing_answer_never_reaches_another_account() {
        let state = Arc::new(bare_state());
        state.install(0, signed_in_session(), true, |_| Ok(()));
        let (base, seen, release, server) =
            mock_http(200, YEARLY, "GET /api/billing/subscription ");
        let asking = Arc::clone(&state);
        let request = tokio::spawn(async move {
            asking
                .refresh_billing(&base, |_| panic!("saved for the wrong account"))
                .await
        });
        tokio::task::spawn_blocking(move || seen.recv_timeout(Duration::from_secs(5)).unwrap())
            .await
            .unwrap();
        assert!(state.clear(None, || Ok(())));
        let generation = *lock(&state.generation);
        assert!(state.install(generation, signed_in_session(), true, |_| Ok(())));
        release.send(()).unwrap();
        assert!(!request.await.unwrap());
        server.join().unwrap();
        assert_eq!(state.snapshot().unwrap().1.billing, None);
    }

    #[tokio::test]
    async fn the_billing_answer_survives_a_plan_check_but_not_a_sign_out() {
        let state = Arc::new(bare_state());
        state.install(0, signed_in_session(), true, |_| Ok(()));
        let profile = r#"{"user":{"email":"old@example.test","plan":"pro"},"entitlement":{"app":"keebye","status":"free"}}"#;
        let (base, seen, release, server) = mock_http(200, profile, "GET /api/user/me ");
        let checking = Arc::clone(&state);
        let check = tokio::spawn(async move { checking.sync_background(&base, |_| Ok(())).await });
        tokio::task::spawn_blocking(move || seen.recv_timeout(Duration::from_secs(5)).unwrap())
            .await
            .unwrap();
        // The answer arrives while the plan check is still under way.
        let billing = Billing {
            answered_at_ms: now_ms(),
            payment_due: true,
            ..Billing::default()
        };
        lock(&state.session).as_mut().unwrap().billing = Some(billing.clone());
        release.send(()).unwrap();
        assert!(check.await.unwrap());
        server.join().unwrap();
        assert_eq!(state.snapshot().unwrap().1.billing, Some(billing));
        assert!(state.clear(None, || Ok(())));
        let gone = state.account_plan(None);
        assert_eq!(gone.plan.plan, keebye_core::account::Plan::SignedOut);
        assert_eq!(
            (gone.details_from_ms, gone.signed_in_until_ms),
            (None, None)
        );
    }

    /// Signed in two days ago with a seven-day token.
    fn two_day_old_session() -> StoredSession {
        StoredSession {
            received_at_ms: Some(now_ms() - 2 * DAY_MS),
            expires_at_ms: now_ms() + 5 * DAY_MS,
            ..cached_session()
        }
    }

    #[tokio::test]
    async fn a_two_day_old_session_is_renewed_once_with_the_plan_check() {
        let state = bare_state();
        state.install(0, two_day_old_session(), true, |_| Ok(()));
        let epoch = state.task_session_epoch();
        assert!(epoch.is_some());
        let profile = r#"{"user":{"email":"old@example.test","plan":"pro"},"entitlement":{"app":"keebye","status":"free"}}"#;
        let (base, _, release, server) = mock_http_sequence(vec![
            (200, profile, "GET /api/user/me "),
            (
                200,
                r#"{"token":"new.jwt.signature","expiresAt":9999999999999}"#,
                "POST /api/geekbye/auth/refresh ",
            ),
            (200, profile, "GET /api/user/me "),
        ]);
        release.send(()).unwrap();
        let mut writes = 0;
        assert!(
            state
                .sync_background(&base, |_| {
                    writes += 1;
                    Ok(())
                })
                .await
        );
        let (_, renewed) = state.snapshot().unwrap();
        assert_eq!(renewed.token, "new.jwt.signature");
        assert_eq!(renewed.expires_at_ms, 9_999_999_999_999);
        // The plan read just before the renewal is the one that is kept.
        assert_eq!(renewed.entitlement.unwrap().status, "free");
        assert_eq!(renewed.user.unwrap().email, "old@example.test");
        assert_eq!(writes, 1);
        assert_eq!(state.task_session_epoch(), epoch);
        // Ten minutes later only the plan is read again.
        assert!(state.sync_background(&base, |_| Ok(())).await);
        assert_eq!(state.snapshot().unwrap().1.token, "new.jwt.signature");
        server.join().unwrap();
    }

    #[tokio::test]
    async fn a_failed_renewal_keeps_the_session_and_the_plan_just_read() {
        for status in [401, 403, 429, 500] {
            let state = bare_state();
            state.install(0, two_day_old_session(), true, |_| Ok(()));
            let (base, _, release, server) = mock_http_sequence(vec![
                (
                    200,
                    r#"{"user":{"email":"old@example.test"},"entitlement":{"app":"keebye","status":"free"}}"#,
                    "GET /api/user/me ",
                ),
                (status, "{}", "POST /api/geekbye/auth/refresh "),
            ]);
            release.send(()).unwrap();
            assert!(
                state
                    .sync_background(&base, |session| {
                        assert_eq!(session.unwrap().token, "old.jwt.signature");
                        Ok(())
                    })
                    .await
            );
            server.join().unwrap();
            assert!(state.is_authenticated());
            let (_, kept) = state.snapshot().unwrap();
            assert_eq!(kept.token, "old.jwt.signature");
            assert_eq!(kept.entitlement.as_ref().unwrap().status, "free");
            assert!(renewal_due(&kept, now_ms()), "the next check tries again");
        }
    }

    #[tokio::test]
    async fn a_renewal_in_flight_cannot_undo_a_sign_out_or_a_new_account() {
        for replace in [false, true] {
            let state = Arc::new(bare_state());
            state.install(0, two_day_old_session(), true, |_| Ok(()));
            let (base, seen, release, server) = mock_http_sequence(vec![
                (
                    200,
                    r#"{"user":{"email":"old@example.test"}}"#,
                    "GET /api/user/me ",
                ),
                (
                    200,
                    r#"{"token":"new.jwt.signature","expiresAt":9999999999999}"#,
                    "POST /api/geekbye/auth/refresh ",
                ),
            ]);
            let flight = state.clone();
            let renewal = tokio::spawn(async move {
                flight
                    .sync_background(&base, |_| panic!("stale renewal touched storage"))
                    .await
            });
            tokio::task::spawn_blocking(move || seen.recv_timeout(Duration::from_secs(5)).unwrap())
                .await
                .unwrap();
            if replace {
                let mut other = two_day_old_session();
                other.token = "replacement.jwt.signature".into();
                let current = *lock(&state.generation);
                assert!(state.install(current, other, true, |_| Ok(())));
            } else {
                state.clear(None, || Ok(()));
            }
            let epoch = state.task_session_epoch();
            release.send(()).unwrap();
            assert!(!renewal.await.unwrap());
            server.join().unwrap();
            assert_eq!(state.task_session_epoch(), epoch);
            assert_eq!(
                state.snapshot().map(|(_, session)| session.token),
                replace.then(|| "replacement.jwt.signature".to_string())
            );
        }
    }

    #[tokio::test]
    async fn single_flight_refresh_then_profile_honors_downgrade_and_unauthorized() {
        for status in [200, 401] {
            let state = Arc::new(bare_state());
            state.install(0, cached_session(), true, |_| Ok(()));
            let (base, seen, release, server) = mock_http_sequence(vec![
                (
                    200,
                    r#"{"token":"new.jwt.signature","expiresAt":9999999999999}"#,
                    "POST /api/geekbye/auth/refresh ",
                ),
                (
                    status,
                    r#"{"user":{"email":"old@example.test"},"entitlement":{"status":"free"}}"#,
                    "GET /api/user/me ",
                ),
            ]);
            let first_state = state.clone();
            let first_base = base.clone();
            let first =
                tokio::spawn(
                    async move { first_state.sync_background(&first_base, |_| Ok(())).await },
                );
            tokio::task::spawn_blocking(move || seen.recv_timeout(Duration::from_secs(5)).unwrap())
                .await
                .unwrap();
            assert!(
                !state
                    .sync_background(&base, |_| panic!("colliding profile write"))
                    .await
            );
            release.send(()).unwrap();
            assert!(first.await.unwrap());
            assert_eq!(state.is_authenticated(), status == 200);
            assert!(!state.capabilities().canary);
            if status == 200 {
                assert_eq!(state.snapshot().unwrap().1.token, "new.jwt.signature");
            } else {
                assert!(state.snapshot().is_none());
            }
            server.join().unwrap();
        }
    }

    #[test]
    fn background_admission_preserves_pending_and_inflight_browser_login() {
        let state = bare_state();
        state.install(0, cached_session(), true, |_| Ok(()));
        let nonce = state.issue_state_nonce();
        assert!(state.background_snapshot().is_none());
        let generation = state.begin_login(&nonce).unwrap();
        assert!(state.background_snapshot().is_none());
        state.cancel_login();
        assert!(!state.cancel_login_generation(Some(generation)));
        let flight = state.background_snapshot().unwrap();
        assert!(state.background_snapshot().is_none());
        drop(flight);
        assert!(state.background_snapshot().is_some());
    }

    #[test]
    fn a_second_start_with_a_link_opens_no_window() {
        let start = |args: &[&str]| args.iter().map(ToString::to_string).collect::<Vec<_>>();
        let link = "keebye://auth/callback?code=x";
        assert!(delivers_link(&start(&["keebye.exe", link])));
        assert!(!delivers_link(&start(&["keebye.exe"])));
        assert!(!delivers_link(&start(&["keebye.exe", "--hidden"])));
        // The deep-link plugin takes a link only as the single argument.
        assert!(!delivers_link(&start(&["keebye.exe", link, "--hidden"])));
    }

    #[test]
    fn finder_reopen_respects_login_setup_and_permissions_repair() {
        use crate::windows::{LOGIN, ONBOARDING, SETTINGS};
        let state = bare_state();
        assert_eq!(reopen_target(&state.dto(), true, false), LOGIN);
        assert!(state.install(0, cached_session(), true, |_| Ok(())));
        assert_eq!(reopen_target(&state.dto(), false, false), ONBOARDING);
        assert_eq!(reopen_target(&state.dto(), true, true), ONBOARDING);
        assert_eq!(reopen_target(&state.dto(), true, false), SETTINGS);
        state.record_storage_result(Err("storage error".into()));
        assert_eq!(reopen_target(&state.dto(), false, true), SETTINGS);
    }

    #[test]
    fn storage_failures_route_to_settings_on_load_and_first_login_save() {
        let state = bare_state();
        state.record_storage_result(Err("Could not read stored session".into()));
        assert_eq!(auth_destination(&state.dto()), AuthDestination::Settings);
        assert!(!state.is_authenticated());
        assert!(state.install(0, cached_session(), true, |_| Err(
            "Could not save session".into()
        )));
        assert_eq!(auth_destination(&state.dto()), AuthDestination::Settings);
        assert!(state.is_authenticated());
        let generation = *lock(&state.generation);
        assert!(state.install(generation, cached_session(), true, |_| Ok(())));
        assert_eq!(auth_destination(&state.dto()), AuthDestination::SignedIn);
        state.clear(None, || Ok(()));
        assert_eq!(auth_destination(&state.dto()), AuthDestination::Login);
    }

    #[test]
    fn a_storage_problem_brings_the_window_forward_only_when_it_is_new() {
        let state = bare_state();
        state.install(0, cached_session(), true, |_| Ok(()));
        // What a background sync does once the server has answered.
        let sync = |answer: Result<(), AuthError>, stored: Result<(), &str>| {
            let before = state.dto();
            let (generation, session) = state.snapshot().unwrap();
            let answer = answer.map(|()| session);
            assert!(state.finish_request(generation, answer, |_| stored.map_err(Into::into)));
            window_after_sync(&before, &state.dto())
        };
        assert_eq!(sync(Ok(()), Ok(())), None);
        assert_eq!(sync(Ok(()), Err("locked")), Some(AuthDestination::Settings));
        // While it lasts, every plan check fails to save again.
        for error in ["locked", "locked", "still locked"] {
            assert_eq!(sync(Ok(()), Err(error)), None, "{error}");
            assert_eq!(state.dto().storage_error.as_deref(), Some(error));
        }
        // It works again without a word, and a later failure is a new problem.
        assert_eq!(sync(Ok(()), Ok(())), None);
        assert_eq!(sync(Ok(()), Err("locked")), Some(AuthDestination::Settings));
        // The end of the session is news even then.
        assert_eq!(
            sync(Err(AuthError::Unauthorized), Err("locked")),
            Some(AuthDestination::Settings)
        );
    }

    #[test]
    fn a_background_sync_opens_login_or_setup_only_when_the_sign_in_changed() {
        let state = bare_state();
        let signed_out = state.dto();
        state.install(0, cached_session(), true, |_| Ok(()));
        let signed_in = state.dto();
        assert_eq!(window_after_sync(&signed_in, &signed_in), None);
        assert_eq!(
            window_after_sync(&signed_out, &signed_in),
            Some(AuthDestination::SignedIn)
        );
        for before in [&signed_in, &signed_out] {
            assert_eq!(
                window_after_sync(before, &signed_out),
                Some(AuthDestination::Login)
            );
        }
    }

    #[test]
    fn persistence_failure_is_truthful_and_retryable() {
        let state = bare_state();
        assert!(state.install(0, cached_session(), true, |_| Err("retry storage".into())));
        assert!(state.dto().authenticated);
        assert_eq!(state.dto().storage_error.as_deref(), Some("retry storage"));
        let (generation, session) = state.snapshot().unwrap();
        state.install(generation, session, true, |_| Ok(()));
        assert!(state.dto().storage_error.is_none());
        state.clear(None, || Err("retry sign-out".into()));
        assert!(!state.dto().authenticated);
        assert_eq!(state.dto().storage_error.as_deref(), Some("retry sign-out"));
        state.clear(None, || Ok(()));
        assert!(state.dto().storage_error.is_none());
    }

    #[cfg(all(debug_assertions, unix))]
    #[test]
    fn debug_store_is_private_roundtrips_and_clears_without_keychain() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("keebye-auth-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("session.json");
        assert!(debug_store_load(&path).unwrap().is_none());
        debug_store_save(&path, &cached_session()).unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            debug_store_load(&path)
                .unwrap()
                .unwrap()
                .user
                .unwrap()
                .email,
            "old@example.test"
        );
        debug_store_save(&path, &cached_session()).unwrap();
        debug_store_clear(&path).unwrap();
        debug_store_clear(&path).unwrap();
        assert!(debug_store_load(&path).unwrap().is_none());
        assert!(debug_store_save(&dir.join("absent/session.json"), &cached_session()).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    const MINUTE_MS: i64 = 60_000;
    const HOUR_MS: i64 = 60 * MINUTE_MS;
    const DAY_MS: i64 = 24 * HOUR_MS;

    /// The issue time written in [`token_session`]'s token.
    const ISSUED_AT_MS: i64 = 1_516_239_022_000;

    fn token_session(lifetime_ms: i64, received_at_ms: Option<i64>) -> StoredSession {
        StoredSession {
            // {"sub":"1234567890","name":"John Doe","iat":1516239022}
            token: "header.eyJzdWIiOiIxMjM0NTY3ODkwIiwibmFtZSI6IkpvaG4gRG9lIiwiaWF0IjoxNTE2MjM5MDIyfQ.signature".into(),
            expires_at_ms: ISSUED_AT_MS + lifetime_ms,
            received_at_ms,
            ..cached_session()
        }
    }

    #[test]
    fn a_week_long_session_is_renewed_after_a_day() {
        // With the arrival time, and from the token alone as in older builds.
        for received in [Some(ISSUED_AT_MS), None] {
            let session = token_session(7 * DAY_MS, received);
            let due_after = |age| renewal_due(&session, ISSUED_AT_MS + age);
            assert!(due_after(2 * DAY_MS), "five days left");
            assert!(due_after(DAY_MS));
            assert!(!due_after(DAY_MS - 1));
            assert!(!due_after(HOUR_MS), "renewed an hour ago");
            // Only the last hour is worth a request every minute.
            assert!(!renewal_urgent(&session, ISSUED_AT_MS + 2 * DAY_MS));
            assert!(renewal_urgent(&session, session.expires_at_ms - HOUR_MS));
        }
    }

    #[test]
    fn renewal_follows_the_lifetime_the_server_chose() {
        for (lifetime, wait) in [
            (10 * MINUTE_MS, 5 * MINUTE_MS),
            (HOUR_MS, 30 * MINUTE_MS),
            (36 * HOUR_MS, 18 * HOUR_MS),
            (30 * DAY_MS, DAY_MS),
            // Times that make no sense must not renew on every check.
            (0, DAY_MS),
            (-DAY_MS, DAY_MS),
        ] {
            let session = token_session(lifetime, Some(ISSUED_AT_MS));
            assert!(renewal_due(&session, ISSUED_AT_MS + wait), "{lifetime}");
            assert!(
                !renewal_due(&session, ISSUED_AT_MS + wait - 1),
                "{lifetime}"
            );
            assert!(
                !renewal_urgent(&session, ISSUED_AT_MS + wait - 1),
                "{lifetime}"
            );
        }
    }

    #[test]
    fn a_wrong_clock_neither_hides_nor_repeats_a_renewal() {
        for skew in [-400 * DAY_MS, -3 * HOUR_MS, 3 * HOUR_MS, 400 * DAY_MS] {
            let received = ISSUED_AT_MS + skew;
            let session = token_session(7 * DAY_MS, Some(received));
            assert!(!renewal_due(&session, received + HOUR_MS), "{skew}");
            assert!(!renewal_urgent(&session, received + HOUR_MS), "{skew}");
            assert!(renewal_due(&session, received + DAY_MS), "{skew}");
        }
        // Set back by a month after the token arrived.
        let session = token_session(7 * DAY_MS, Some(ISSUED_AT_MS));
        assert!(renewal_due(&session, ISSUED_AT_MS - 30 * DAY_MS));
        // Neither time is known: wait for the last hour, as before.
        let session = StoredSession {
            expires_at_ms: ISSUED_AT_MS + 7 * DAY_MS,
            ..cached_session()
        };
        assert!(!renewal_due(&session, ISSUED_AT_MS + 6 * DAY_MS));
        assert!(renewal_due(&session, session.expires_at_ms - HOUR_MS));
    }

    #[test]
    fn issue_time_is_read_from_the_token_or_left_unknown() {
        let session = token_session(DAY_MS, None);
        assert_eq!(issued_at_ms(&session.token), Some(ISSUED_AT_MS));
        // "e30" is {}, "bm90IGpzb24" is not JSON.
        for token in ["", "one", "a..c", "a.!!.c", "a.e30.c", "a.bm90IGpzb24.c"] {
            assert_eq!(issued_at_ms(token), None, "{token}");
        }
        assert_eq!(base64url("-_8").unwrap(), [0xfb, 0xff]);
    }

    /// Plan checks every ten minutes for a year, on a computer that is on only
    /// during the given hours.
    #[test]
    fn a_year_of_ordinary_use_stays_signed_in_with_one_renewal_a_day() {
        let weekdays_nine_to_six = |day: i64, hour: i64| day < 5 && (9..18).contains(&hour);
        let every_day_until_late = |_: i64, hour: i64| (8..23).contains(&hour);
        let in_use: [&dyn Fn(i64, i64) -> bool; 2] = [&weekdays_nine_to_six, &every_day_until_late];
        for in_use in in_use {
            for minute in (9 * 60..18 * 60).step_by(97) {
                let mut now = minute * MINUTE_MS;
                let signed_in = |now| StoredSession {
                    received_at_ms: Some(now),
                    expires_at_ms: now + 7 * DAY_MS,
                    ..cached_session()
                };
                let mut session = signed_in(now);
                while now < 365 * DAY_MS {
                    now += 10 * MINUTE_MS;
                    if !in_use((now / DAY_MS) % 7, (now % DAY_MS) / HOUR_MS) {
                        continue;
                    }
                    assert!(now < session.expires_at_ms, "signed out");
                    if renewal_due(&session, now) {
                        let since = now - session.received_at_ms.unwrap();
                        assert!(since >= DAY_MS, "renewed twice in a day");
                        session = signed_in(now);
                    }
                }
            }
        }
    }

    #[test]
    fn refresh_window_math() {
        let now = 1_000_000_000_000i64;
        assert!(needs_refresh(now + REFRESH_AHEAD_MS - 1, now));
        assert!(needs_refresh(now - 1, now)); // already expired ⇒ refresh
        assert!(!needs_refresh(now + REFRESH_AHEAD_MS + 1, now));
    }
}
