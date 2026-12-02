//! Feature policy for verified Keebye entitlements.
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

pub(crate) const PREMIUM_GRACE_MS: i64 = 7 * 24 * 60 * 60 * 1000;

/// Created only after a successful product-scoped profile response. Token
/// renewal must preserve this proof rather than reset its verification time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PremiumVerification {
    pub verified_at_ms: i64,
    pub expires_at_ms: Option<i64>,
}

impl PremiumVerification {
    fn valid_until_ms(self) -> Option<i64> {
        let grace_end = self.verified_at_ms.checked_add(PREMIUM_GRACE_MS)?;
        Some(
            self.expires_at_ms
                .map_or(grace_end, |end| end.min(grace_end)),
        )
    }
}

/// The running process never grants the same cached proof a fresh seven days.
/// Expiry is latched until a different, freshly verified proof is installed.
#[derive(Default)]
pub(crate) struct PremiumLease {
    proof: Option<PremiumVerification>,
    deadline: Option<Instant>,
}

impl PremiumLease {
    pub fn update(&mut self, proof: Option<PremiumVerification>, wall_ms: i64, now: Instant) {
        let deadline = proof.and_then(|proof| {
            if proof.verified_at_ms <= 0 || proof.verified_at_ms > wall_ms {
                return None;
            }
            let remaining = proof.valid_until_ms()?.checked_sub(wall_ms)?;
            if remaining <= 0 {
                return None;
            }
            now.checked_add(Duration::from_millis(remaining as u64))
        });
        self.deadline = if self.proof == proof {
            self.deadline.zip(deadline).map(|(old, new)| old.min(new))
        } else {
            deadline
        };
        self.proof = proof;
    }

    pub fn valid(&mut self, wall_ms: i64, now: Instant) -> bool {
        self.update(self.proof, wall_ms, now);
        let valid = self.deadline.is_some_and(|deadline| now < deadline);
        if !valid {
            self.deadline = None;
        }
        valid
    }

    pub fn valid_until_ms(&self) -> Option<i64> {
        self.proof.and_then(PremiumVerification::valid_until_ms)
    }
}

/// What the account may use. Every flag is true only for the Keebye `"pro"`
/// entitlement. The UI reads these from `auth_get_state().capabilities`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capabilities {
    pub canary: bool,
    #[serde(rename = "localLlm")]
    pub local_llm: bool,
    /// The Send to Factory gesture and the `tasks_*` commands that start or
    /// answer work.
    #[serde(rename = "aiFactory", default)]
    pub ai_factory: bool,
    /// Terminal-mode shaping; without it a terminal gets plain dictation.
    #[serde(rename = "terminalMode", default)]
    pub terminal_mode: bool,
    /// Voice commands and the MCP `ask_user_by_voice` tool.
    #[serde(rename = "agentTools", default)]
    pub agent_tools: bool,
    /// The cloud speech engine, the one feature that sends audio off the
    /// machine. Pro only, still off until the user picks it, and not offered
    /// at all until [`CLOUD_STT_RELEASED`].
    #[serde(rename = "cloudStt", default)]
    pub cloud_stt: bool,
}

/// Whether the cloud speech engine is offered. The server side is not live
/// yet, so the app does not show an engine that cannot answer. Turn this on
/// together with the server route, and restore the cloud sentence in the
/// onboarding permissions step.
pub const CLOUD_STT_RELEASED: bool = false;

/// Environment variable that offers the cloud engine in a debug build, for
/// testing it against a development server.
pub const DEV_CLOUD_STT_ENV: &str = "KEEBYE_DEV_CLOUD_STT";

/// Whether the cloud engine is offered to a Pro account in this build.
pub fn cloud_stt_offered(env: Option<&str>, debug_build: bool) -> bool {
    CLOUD_STT_RELEASED || (debug_build && env == Some("1"))
}

impl Capabilities {
    pub fn for_status(status: Option<&str>) -> Self {
        Self::for_status_with_cloud(
            status,
            cloud_stt_offered(
                std::env::var(DEV_CLOUD_STT_ENV).ok().as_deref(),
                cfg!(debug_assertions),
            ),
        )
    }

    /// [`Self::for_status`] with the cloud engine's availability given.
    pub fn for_status_with_cloud(status: Option<&str>, cloud_offered: bool) -> Self {
        let pro = status == Some("pro");
        Self {
            canary: pro,
            local_llm: pro,
            ai_factory: pro,
            terminal_mode: pro,
            agent_tools: pro,
            cloud_stt: pro && cloud_offered,
        }
    }
}

/// The sentence a gated feature answers with when the account is not Pro.
pub const NEEDS_PRO: &str = "This needs Keebye Pro.";

/// Environment variable for the owner's local Pro testing.
pub const DEV_PRO_ENV: &str = "KEEBYE_DEV_PRO";

/// Whether `KEEBYE_DEV_PRO` asks for the owner's local Pro override: only the
/// exact value `"1"` and only in a debug build (`npm run build:local-app` and
/// `tauri dev` both are). It applies only while signed in (see
/// `AuthState`), lives in memory, is never sent to the server and is never
/// written to the stored session.
pub fn dev_pro_requested(env: Option<&str>, debug_build: bool) -> bool {
    debug_build && env == Some("1")
}

/// The entitlement status capabilities are derived from, after the override.
pub fn effective_status(status: Option<&str>, dev_pro: bool) -> Option<&str> {
    if dev_pro {
        Some("pro")
    } else {
        status
    }
}

/// The plan name the UI shows.
pub fn plan_label(
    status: Option<&str>,
    verification_required: bool,
    dev_pro: bool,
) -> &'static str {
    match status {
        _ if dev_pro => "Pro (dev)",
        _ if verification_required => "Pro · verification needed",
        Some("pro") => "Pro",
        _ => "Free",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_explicit_pro_grants_premium() {
        for status in [
            None,
            Some("free"),
            Some("trialing"),
            Some("trial_expired"),
            Some("trial_not_started"),
            Some("enterprise"),
            Some("unknown"),
        ] {
            assert_eq!(Capabilities::for_status(status), Capabilities::default());
        }
        assert_eq!(
            serde_json::to_value(Capabilities::for_status_with_cloud(Some("pro"), true)).unwrap(),
            serde_json::json!({
                "canary": true,
                "localLlm": true,
                "aiFactory": true,
                "terminalMode": true,
                "agentTools": true,
                "cloudStt": true
            })
        );
    }

    #[test]
    fn the_cloud_engine_is_offered_only_once_released_or_asked_for_in_a_debug_build() {
        assert_eq!(cloud_stt_offered(None, true), CLOUD_STT_RELEASED);
        assert_eq!(cloud_stt_offered(Some("1"), false), CLOUD_STT_RELEASED);
        assert!(cloud_stt_offered(Some("1"), true));
        assert!(!Capabilities::for_status_with_cloud(Some("pro"), false).cloud_stt);
        assert!(!Capabilities::for_status_with_cloud(Some("free"), true).cloud_stt);
    }

    #[test]
    fn free_capabilities_serialize_every_flag_as_false() {
        assert_eq!(
            serde_json::to_value(Capabilities::for_status(Some("free"))).unwrap(),
            serde_json::json!({
                "canary": false,
                "localLlm": false,
                "aiFactory": false,
                "terminalMode": false,
                "agentTools": false,
                "cloudStt": false
            })
        );
    }

    #[test]
    fn dev_pro_override_needs_exactly_one_in_a_debug_build() {
        assert!(dev_pro_requested(Some("1"), true));
        assert!(!dev_pro_requested(Some("1"), false), "release build");
        for value in [
            None,
            Some(""),
            Some("0"),
            Some("true"),
            Some("yes"),
            Some(" 1"),
        ] {
            assert!(!dev_pro_requested(value, true), "{value:?}");
        }
    }

    #[test]
    fn dev_pro_override_reads_as_pro_with_its_own_label() {
        assert_eq!(effective_status(Some("free"), true), Some("pro"));
        assert_eq!(effective_status(None, true), Some("pro"));
        assert_eq!(effective_status(Some("free"), false), Some("free"));
        assert_eq!(effective_status(None, false), None);
        assert_eq!(plan_label(Some("pro"), false, true), "Pro (dev)");
        assert_eq!(plan_label(Some("pro"), false, false), "Pro");
        assert_eq!(
            plan_label(Some("pro"), true, false),
            "Pro · verification needed"
        );
        assert_eq!(plan_label(Some("free"), false, false), "Free");
        assert_eq!(plan_label(None, false, false), "Free");
    }
}

#[cfg(test)]
mod premium_lease_tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn seven_days_and_server_expiry_are_hard_boundaries() {
        let wall = 1_000_000;
        let instant = Instant::now();
        let proof = PremiumVerification {
            verified_at_ms: wall,
            expires_at_ms: None,
        };
        let mut lease = PremiumLease::default();
        lease.update(Some(proof), wall, instant);
        assert!(lease.valid(wall + PREMIUM_GRACE_MS - 1, instant));
        assert!(!lease.valid(wall + PREMIUM_GRACE_MS, instant));
        lease.update(
            Some(PremiumVerification {
                verified_at_ms: wall + 1,
                expires_at_ms: Some(wall + 100),
            }),
            wall + 1,
            instant,
        );
        assert!(lease.valid(wall + 99, instant));
        assert!(!lease.valid(wall + 100, instant));
    }

    #[test]
    fn cached_proof_cannot_reset_monotonic_deadline_or_revive_after_expiry() {
        let wall = 1_000_000;
        let instant = Instant::now();
        let proof = PremiumVerification {
            verified_at_ms: wall,
            expires_at_ms: None,
        };
        let mut lease = PremiumLease::default();
        lease.update(Some(proof), wall, instant);
        let later = instant + Duration::from_millis(PREMIUM_GRACE_MS as u64);
        lease.update(Some(proof), wall, later);
        assert!(!lease.valid(wall, later));
        lease.update(Some(proof), wall, later);
        assert!(!lease.valid(wall, later));
    }

    #[test]
    fn future_missing_and_overflowed_verification_fail_closed() {
        let instant = Instant::now();
        for proof in [
            None,
            Some(PremiumVerification {
                verified_at_ms: 101,
                expires_at_ms: None,
            }),
            Some(PremiumVerification {
                verified_at_ms: i64::MAX,
                expires_at_ms: None,
            }),
        ] {
            let mut lease = PremiumLease::default();
            lease.update(proof, 100, instant);
            assert!(!lease.valid(100, instant));
        }
    }
}
