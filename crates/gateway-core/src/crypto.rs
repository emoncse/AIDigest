//! Secrets handling.
//!
//! * Provider API keys are sealed with AES-256-GCM under a process-wide master
//!   key before they reach the database.
//! * Channel keys are high-entropy random tokens. Only their SHA-256 digest is
//!   stored; because the key itself carries ~238 bits of entropy, a fast hash
//!   is the right tool (a password KDF would add latency to every request and
//!   buy nothing).

use std::fmt;

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use zeroize::{Zeroize, Zeroizing};

/// Length of the AES-256 master key in bytes.
pub const MASTER_KEY_LEN: usize = 32;
const NONCE_LEN: usize = 12;
const TAG_LEN: usize = 16;
/// Leading byte of every sealed blob. Lets a future key-rotation scheme change
/// the envelope without guessing at what old rows contain.
const ENVELOPE_V1: u8 = 0x01;

/// Prefix of every channel key; makes leaked keys greppable.
pub const CHANNEL_KEY_PREFIX: &str = "aid_";
const CHANNEL_KEY_BODY_LEN: usize = 40;
/// How many leading characters of a channel key are stored for display.
pub const CHANNEL_KEY_VISIBLE_LEN: usize = 12;
const BASE62: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

/// SHA-256 digest of a channel key.
pub type KeyHash = [u8; 32];

#[derive(Debug, thiserror::Error)]
pub enum CryptoError {
    #[error("master key must be {MASTER_KEY_LEN} bytes encoded as base64 or hex (got {0} bytes)")]
    InvalidMasterKeyLength(usize),
    #[error("master key is neither valid base64 nor valid hex")]
    InvalidMasterKeyEncoding,
    #[error("operating system random number generator failed: {0}")]
    Rng(String),
    #[error("encryption failed")]
    Encrypt,
    #[error("sealed value is truncated or has an unknown envelope version")]
    MalformedEnvelope,
    #[error("decryption failed: wrong master key, or the stored value was modified")]
    Decrypt,
    #[error("decrypted value is not valid UTF-8")]
    NotUtf8,
}

/// A string that is wiped from memory when dropped and never printed.
#[derive(Clone)]
pub struct Secret(Zeroizing<String>);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(Zeroizing::new(value.into()))
    }

    /// The plaintext. Named so that call sites are easy to audit.
    pub fn expose(&self) -> &str {
        self.0.as_str()
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(<redacted>)")
    }
}

/// Seals and opens provider credentials with AES-256-GCM.
#[derive(Clone)]
pub struct KeyVault {
    cipher: Aes256Gcm,
}

impl fmt::Debug for KeyVault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("KeyVault(<redacted>)")
    }
}

impl KeyVault {
    pub fn from_key_bytes(key: &[u8]) -> Result<Self, CryptoError> {
        if key.len() != MASTER_KEY_LEN {
            return Err(CryptoError::InvalidMasterKeyLength(key.len()));
        }
        let cipher = Aes256Gcm::new_from_slice(key).map_err(|_| CryptoError::InvalidMasterKeyLength(key.len()))?;
        Ok(Self { cipher })
    }

    /// Accepts the key as base64 (standard or URL-safe, padded or not) or as
    /// 64 hex characters, which covers `openssl rand -base64 32` and
    /// `openssl rand -hex 32`.
    pub fn from_encoded(encoded: &str) -> Result<Self, CryptoError> {
        let encoded = encoded.trim();
        let mut key = Zeroizing::new(Vec::new());

        if encoded.len() == MASTER_KEY_LEN * 2 && encoded.bytes().all(|b| b.is_ascii_hexdigit()) {
            *key = hex::decode(encoded).map_err(|_| CryptoError::InvalidMasterKeyEncoding)?;
        } else {
            let decoded = STANDARD
                .decode(encoded)
                .or_else(|_| STANDARD_NO_PAD.decode(encoded))
                .or_else(|_| URL_SAFE.decode(encoded))
                .or_else(|_| URL_SAFE_NO_PAD.decode(encoded))
                .map_err(|_| CryptoError::InvalidMasterKeyEncoding)?;
            *key = decoded;
        }
        Self::from_key_bytes(&key)
    }

    /// Encrypts `plaintext`. `aad` is authenticated but not stored: opening
    /// the blob requires presenting the same bytes again, which ties a
    /// ciphertext to the row it was written for.
    pub fn seal(&self, plaintext: &str, aad: &[u8]) -> Result<Vec<u8>, CryptoError> {
        let mut nonce_bytes = [0u8; NONCE_LEN];
        getrandom::fill(&mut nonce_bytes).map_err(|e| CryptoError::Rng(e.to_string()))?;
        let nonce = Nonce::from(nonce_bytes);

        let ciphertext = self
            .cipher
            .encrypt(&nonce, Payload { msg: plaintext.as_bytes(), aad })
            .map_err(|_| CryptoError::Encrypt)?;

        let mut blob = Vec::with_capacity(1 + NONCE_LEN + ciphertext.len());
        blob.push(ENVELOPE_V1);
        blob.extend_from_slice(&nonce_bytes);
        blob.extend_from_slice(&ciphertext);
        Ok(blob)
    }

    pub fn open(&self, blob: &[u8], aad: &[u8]) -> Result<Secret, CryptoError> {
        let (&version, rest) = blob.split_first().ok_or(CryptoError::MalformedEnvelope)?;
        if version != ENVELOPE_V1 || rest.len() < NONCE_LEN + TAG_LEN {
            return Err(CryptoError::MalformedEnvelope);
        }
        let (nonce_bytes, ciphertext) = rest.split_at(NONCE_LEN);
        let nonce_bytes: [u8; NONCE_LEN] = nonce_bytes.try_into().map_err(|_| CryptoError::MalformedEnvelope)?;
        let nonce = Nonce::from(nonce_bytes);

        let mut plaintext =
            self.cipher.decrypt(&nonce, Payload { msg: ciphertext, aad }).map_err(|_| CryptoError::Decrypt)?;

        match String::from_utf8(std::mem::take(&mut plaintext)) {
            Ok(text) => Ok(Secret::new(text)),
            Err(err) => {
                let mut bytes = err.into_bytes();
                bytes.zeroize();
                Err(CryptoError::NotUtf8)
            }
        }
    }
}

/// A freshly minted channel key. `plaintext` is shown to the operator once and
/// then discarded; `hash` and `prefix` are what gets stored.
#[derive(Debug, Clone)]
pub struct ChannelKey {
    pub plaintext: Secret,
    pub prefix: String,
    pub hash: KeyHash,
}

/// Generates `aid_` followed by 40 base62 characters (~238 bits of entropy).
pub fn generate_channel_key() -> Result<ChannelKey, CryptoError> {
    let mut key = String::with_capacity(CHANNEL_KEY_PREFIX.len() + CHANNEL_KEY_BODY_LEN);
    key.push_str(CHANNEL_KEY_PREFIX);

    let mut pool = [0u8; 64];
    let mut produced = 0;
    while produced < CHANNEL_KEY_BODY_LEN {
        getrandom::fill(&mut pool).map_err(|e| CryptoError::Rng(e.to_string()))?;
        for &byte in &pool {
            // Rejection sampling: 248 is the largest multiple of 62 that fits
            // in a byte, so every symbol is equally likely.
            if byte >= 248 {
                continue;
            }
            if let Some(&symbol) = BASE62.get(usize::from(byte % 62)) {
                key.push(char::from(symbol));
                produced += 1;
                if produced == CHANNEL_KEY_BODY_LEN {
                    break;
                }
            }
        }
    }
    pool.zeroize();

    let hash = hash_api_key(&key);
    let prefix = key.chars().take(CHANNEL_KEY_VISIBLE_LEN).collect();
    Ok(ChannelKey { plaintext: Secret::new(key), prefix, hash })
}

/// SHA-256 of a presented channel key; the lookup key into the state cache.
pub fn hash_api_key(key: &str) -> KeyHash {
    Sha256::digest(key.as_bytes()).into()
}

/// Compares two secrets without leaking where, or whether, their lengths differ.
pub fn secrets_match(a: &str, b: &str) -> bool {
    let a: [u8; 32] = Sha256::digest(a.as_bytes()).into();
    let b: [u8; 32] = Sha256::digest(b.as_bytes()).into();
    a.ct_eq(&b).into()
}

/// A display hint that is safe to store and show: `sk-…9f2c`.
pub fn mask_secret(secret: &str) -> String {
    let chars: Vec<char> = secret.trim().chars().collect();
    match chars.len() {
        0..=7 => "••••".to_owned(),
        8..=15 => {
            let tail: String = chars.iter().skip(chars.len() - 2).collect();
            format!("…{tail}")
        }
        len => {
            let head: String = chars.iter().take(3).collect();
            let tail: String = chars.iter().skip(len - 4).collect();
            format!("{head}…{tail}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vault() -> KeyVault {
        KeyVault::from_key_bytes(&[7u8; MASTER_KEY_LEN]).unwrap()
    }

    #[test]
    fn seal_then_open_round_trips() {
        let vault = vault();
        let blob = vault.seal("sk-live-abc123", b"provider-1").unwrap();
        assert_eq!(vault.open(&blob, b"provider-1").unwrap().expose(), "sk-live-abc123");
    }

    #[test]
    fn sealing_twice_never_reuses_a_nonce() {
        let vault = vault();
        let a = vault.seal("same", b"aad").unwrap();
        let b = vault.seal("same", b"aad").unwrap();
        assert_ne!(a, b, "a fresh nonce must make ciphertexts differ");
    }

    #[test]
    fn ciphertext_does_not_contain_the_plaintext() {
        let blob = vault().seal("sk-very-secret-value", b"aad").unwrap();
        let needle = b"sk-very-secret-value";
        assert!(!blob.windows(needle.len()).any(|w| w == needle));
    }

    #[test]
    fn tampering_is_detected() {
        let vault = vault();
        let mut blob = vault.seal("sk-live-abc123", b"aad").unwrap();
        let last = blob.len() - 1;
        blob[last] ^= 0x01;
        assert!(matches!(vault.open(&blob, b"aad"), Err(CryptoError::Decrypt)));
    }

    #[test]
    fn a_blob_moved_to_another_row_does_not_open() {
        let vault = vault();
        let blob = vault.seal("sk-live-abc123", b"provider-1").unwrap();
        assert!(matches!(vault.open(&blob, b"provider-2"), Err(CryptoError::Decrypt)));
    }

    #[test]
    fn the_wrong_master_key_does_not_open() {
        let blob = vault().seal("sk-live-abc123", b"aad").unwrap();
        let other = KeyVault::from_key_bytes(&[8u8; MASTER_KEY_LEN]).unwrap();
        assert!(matches!(other.open(&blob, b"aad"), Err(CryptoError::Decrypt)));
    }

    #[test]
    fn malformed_envelopes_are_rejected_without_panicking() {
        let vault = vault();
        assert!(matches!(vault.open(&[], b""), Err(CryptoError::MalformedEnvelope)));
        assert!(matches!(vault.open(&[ENVELOPE_V1; 8], b""), Err(CryptoError::MalformedEnvelope)));
        assert!(matches!(vault.open(&[0x7f; 64], b""), Err(CryptoError::MalformedEnvelope)));
    }

    #[test]
    fn master_key_accepts_base64_and_hex() {
        let raw = [0xABu8; MASTER_KEY_LEN];
        let reference = KeyVault::from_key_bytes(&raw).unwrap();
        let blob = reference.seal("x", b"").unwrap();

        for encoded in [
            STANDARD.encode(raw),
            STANDARD_NO_PAD.encode(raw),
            URL_SAFE_NO_PAD.encode(raw),
            hex::encode(raw),
            format!("  {}\n", STANDARD.encode(raw)),
        ] {
            let vault = KeyVault::from_encoded(&encoded).unwrap();
            assert_eq!(vault.open(&blob, b"").unwrap().expose(), "x");
        }
    }

    #[test]
    fn master_key_of_the_wrong_size_is_rejected() {
        assert!(matches!(
            KeyVault::from_encoded(&STANDARD.encode([1u8; 16])),
            Err(CryptoError::InvalidMasterKeyLength(16))
        ));
        assert!(matches!(KeyVault::from_encoded("not a key !!!"), Err(CryptoError::InvalidMasterKeyEncoding)));
    }

    #[test]
    fn channel_keys_have_the_documented_shape() {
        let key = generate_channel_key().unwrap();
        let text = key.plaintext.expose();
        assert!(text.starts_with(CHANNEL_KEY_PREFIX));
        assert_eq!(text.len(), CHANNEL_KEY_PREFIX.len() + CHANNEL_KEY_BODY_LEN);
        assert!(text[CHANNEL_KEY_PREFIX.len()..].bytes().all(|b| b.is_ascii_alphanumeric()));
        assert_eq!(key.prefix, &text[..CHANNEL_KEY_VISIBLE_LEN]);
        assert_eq!(key.hash, hash_api_key(text));
    }

    #[test]
    fn channel_keys_are_unique() {
        let a = generate_channel_key().unwrap();
        let b = generate_channel_key().unwrap();
        assert_ne!(a.plaintext.expose(), b.plaintext.expose());
        assert_ne!(a.hash, b.hash);
    }

    #[test]
    fn secrets_match_is_exact() {
        assert!(secrets_match("correct horse", "correct horse"));
        assert!(!secrets_match("correct horse", "correct hors"));
        assert!(!secrets_match("", "x"));
    }

    #[test]
    fn mask_never_reveals_short_secrets() {
        assert_eq!(mask_secret("abc"), "••••");
        assert_eq!(mask_secret("abcdefghij"), "…ij");
        assert_eq!(mask_secret("sk-proj-0123456789abcdef"), "sk-…cdef");
    }

    #[test]
    fn secrets_do_not_leak_through_debug() {
        let rendered = format!("{:?}", Secret::new("sk-live-abc123"));
        assert!(!rendered.contains("abc123"));
    }
}
