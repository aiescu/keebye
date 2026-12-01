//! Database encryption key custody.
//!
//! The local history DB ([`crate::db`]) is encrypted with SQLCipher when the
//! `history_encrypted` setting is on (the default). The 256-bit key lives in the
//! OS secret store — the **macOS Keychain**, or the **Windows Credential
//! Manager** on the Windows layer — via the same [`keyring`] crate that guards
//! the auth token (see `auth.rs`). The key is generated once, on first
//! encrypted launch, and never leaves the secret store; the webview never sees
//! it, and it is never written to disk in plaintext.
//!
//! The key is stored and returned as **64 lowercase hex chars** (32 bytes of
//! CSPRNG entropy). `db::apply_key` hands it to `PRAGMA key` as a passphrase
//! (SQLCipher runs its KDF over it — a few ms per open, and no raw-SQL
//! quoting). Losing this key makes the encrypted DB unrecoverable — which is
//! the point — so the store is the single source of truth and we never
//! regenerate over an existing key.

/// Secret-store service (matches the app's bundle id, as `auth.rs` uses).
const KEYCHAIN_SERVICE: &str = "com.keebye.app";
/// Secret-store account holding the DB key, distinct from `auth.rs`'s `"auth"`.
const KEYCHAIN_ACCOUNT: &str = "db-key";

fn keychain_entry() -> Option<keyring::Entry> {
    match keyring::Entry::new(KEYCHAIN_SERVICE, KEYCHAIN_ACCOUNT) {
        Ok(e) => Some(e),
        Err(e) => {
            eprintln!("keebye: db-key keychain unavailable: {e}");
            None
        }
    }
}

/// Lowercase-hex encode (bytes → 2 chars each). Small local helper to avoid a
/// `hex` dependency; only encoding is ever needed (the stored string is passed
/// verbatim to `PRAGMA key`).
fn to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0f) as usize] as char);
    }
    s
}

/// Generate a fresh random 256-bit key as 64 hex chars, or `None` if the OS
/// CSPRNG is unavailable (never expected on macOS/Windows). No keychain access —
/// kept separate so it is unit-testable without touching the secret store.
fn generate_key_hex() -> Option<String> {
    let mut bytes = [0u8; 32];
    match getrandom::getrandom(&mut bytes) {
        Ok(()) => Some(to_hex(&bytes)),
        Err(e) => {
            eprintln!("keebye: failed to generate db key: {e}");
            None
        }
    }
}

/// Load the DB key from the secret store, generating and persisting one on first
/// use. Returns `None` if the secret store is unavailable or a freshly generated
/// key cannot be persisted — in which case the caller MUST NOT create an
/// encrypted DB (a key we cannot recover next launch would orphan the data).
/// Fail-closed: `None` disables history rather than risking a lost or plaintext DB.
pub fn load_or_create() -> Option<String> {
    let entry = keychain_entry()?;
    match entry.get_password() {
        Ok(key) if !key.is_empty() => Some(key),
        // No key yet (first encrypted launch) — mint one and persist it. Only
        // hand it back if the store accepted it, so we never encrypt with a key
        // that won't survive a restart.
        Ok(_) | Err(keyring::Error::NoEntry) => {
            let key = generate_key_hex()?;
            match entry.set_password(&key) {
                Ok(()) => Some(key),
                Err(e) => {
                    eprintln!("keebye: failed to persist db key ({e}); history stays off");
                    None
                }
            }
        }
        Err(e) => {
            eprintln!("keebye: db-key keychain read failed: {e}");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn to_hex_encodes_lowercase_two_chars_per_byte() {
        assert_eq!(to_hex(&[0x00, 0x0f, 0xff, 0xa5]), "000fffa5");
        assert_eq!(to_hex(&[]), "");
    }

    #[test]
    fn generated_key_is_64_lowercase_hex_chars() {
        let k = generate_key_hex().expect("os csprng available in tests");
        assert_eq!(k.len(), 64, "32 bytes → 64 hex chars");
        assert!(
            k.bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)),
            "only lowercase hex: {k}"
        );
    }

    #[test]
    fn generated_keys_are_distinct() {
        // Two draws colliding would mean the CSPRNG is broken.
        assert_ne!(generate_key_hex(), generate_key_hex());
    }
}
