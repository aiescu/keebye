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
//! the point — so the store is the single source of truth. A missing key is
//! replaced only when no encrypted DB is waiting for it: the old one may still
//! come back, with a restored keychain for example.

use anyhow::{Context, Result};

/// Secret-store account holding the DB key, distinct from `auth.rs`'s `"auth"`.
const KEYCHAIN_ACCOUNT: &str = "db-key";

fn keychain_entry() -> Result<keyring::Entry> {
    keyring::Entry::new(&crate::settings::keychain_service(), KEYCHAIN_ACCOUNT)
        .context("db-key keychain unavailable")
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

/// The stored DB key, or `None` when the secret store has none. An error means
/// the store could not be read, which says nothing about whether a key exists.
pub fn load() -> Result<Option<String>> {
    match keychain_entry()?.get_password() {
        Ok(key) if !key.is_empty() => Ok(Some(key)),
        Ok(_) | Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(e).context("db-key keychain read failed"),
    }
}

/// Generate a DB key and persist it. The caller MUST NOT do this while an
/// encrypted DB exists, nor create one when it fails: only a key the store
/// accepted is returned, so nothing is encrypted with a key that would not
/// survive a restart.
pub fn create() -> Result<String> {
    let key = generate_key_hex().context("no random bytes for a db key")?;
    keychain_entry()?
        .set_password(&key)
        .context("failed to persist db key")?;
    Ok(key)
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
