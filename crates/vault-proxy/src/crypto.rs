//! Cryptographic primitives and zeroizing secret buffers for the isolated PCI vault.

use std::fmt;

use aes_gcm::{
    Aes256Gcm, Key, Nonce,
    aead::{Aead, KeyInit},
};
use hmac::{Hmac, Mac};
use rand::{TryRng, rngs::SysRng};
use serde::{Deserialize, Deserializer};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use thiserror::Error;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

type HmacSha256 = Hmac<Sha256>;
type Aes256NonceSize = aes_gcm::aes::cipher::consts::U12;

/// Cryptographic failures inside the vault boundary.
#[derive(Debug, Error)]
pub enum CryptoError {
    /// Vault key configuration was missing or empty.
    #[error("vault key must not be empty")]
    EmptyKey,
    /// Random number generator failure when generating an AES-GCM nonce.
    #[error("csprng failure")]
    RngFailure,
    /// AES-256-GCM encryption failed.
    #[error("encryption failed")]
    EncryptionFailed,
    /// AES-256-GCM decryption or authentication tag verification failed.
    #[error("decryption failed")]
    DecryptionFailed,
    /// Decrypted plaintext was not valid UTF-8.
    #[error("decrypted payload was not valid UTF-8")]
    InvalidUtf8,
    /// HMAC initialization failed.
    #[error("hmac initialization failed")]
    HmacFailure,
}

/// Heap string buffer that zeroizes its contents on drop and redacts itself in `Debug`/`Display`.
///
/// Intentionally does NOT implement `serde::Serialize`.
#[derive(Clone, PartialEq, Eq, Zeroize, ZeroizeOnDrop)]
pub struct SecretBuffer(String);

impl SecretBuffer {
    /// Wraps a sensitive string value so it is zeroized on drop.
    #[must_use]
    pub const fn new(value: String) -> Self {
        Self(value)
    }

    /// Borrows the inner sensitive string slice for authorized vault operations.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// Returns `true` if the secret string is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl From<String> for SecretBuffer {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl fmt::Debug for SecretBuffer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

impl fmt::Display for SecretBuffer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

impl<'de> Deserialize<'de> for SecretBuffer {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Ok(Self(raw))
    }
}

/// Fixed-size 32-byte cryptographic key material zeroized on drop.
#[derive(Zeroize, ZeroizeOnDrop)]
struct KeyMaterial([u8; 32]);

impl fmt::Debug for KeyMaterial {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

/// Encrypted PAN payload with a 96-bit AES-256-GCM nonce and ciphertext+tag.
#[derive(Clone, PartialEq, Eq)]
pub struct EncryptedPan {
    /// Random 96-bit nonce generated per encryption.
    pub nonce: [u8; 12],
    /// AES-256-GCM ciphertext with appended 16-byte authentication tag.
    pub ciphertext: Vec<u8>,
}

impl fmt::Debug for EncryptedPan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EncryptedPan")
            .field("nonce_len", &self.nonce.len())
            .field("ciphertext_len", &self.ciphertext.len())
            .finish()
    }
}

/// AES-256-GCM and HMAC-SHA256 engine for PAN encryption and keyed fingerprinting.
pub struct VaultCrypto {
    master_key: KeyMaterial,
    fingerprint_key: KeyMaterial,
}

impl fmt::Debug for VaultCrypto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VaultCrypto")
            .field("master_key", &"[REDACTED]")
            .field("fingerprint_key", &"[REDACTED]")
            .finish()
    }
}

impl VaultCrypto {
    /// Builds a [`VaultCrypto`] instance from raw environment strings.
    ///
    /// If a key string is 64 hex characters, it is decoded directly as 32 bytes;
    /// otherwise a 32-byte key is derived deterministically via SHA-256.
    pub fn from_env_strings(
        master_key_raw: &str,
        fingerprint_key_raw: &str,
    ) -> Result<Self, CryptoError> {
        let master_key = derive_32_byte_key(master_key_raw)?;
        let fingerprint_key = derive_32_byte_key(fingerprint_key_raw)?;
        Ok(Self {
            master_key,
            fingerprint_key,
        })
    }

    /// Encrypts a PAN using AES-256-GCM with a fresh random 96-bit nonce.
    pub fn encrypt_pan(&self, pan: &SecretBuffer) -> Result<EncryptedPan, CryptoError> {
        let mut nonce_bytes = [0_u8; 12];
        SysRng
            .try_fill_bytes(&mut nonce_bytes)
            .map_err(|_| CryptoError::RngFailure)?;

        let key = Key::<Aes256Gcm>::from(self.master_key.0);
        let cipher = Aes256Gcm::new(&key);
        let nonce = Nonce::<Aes256NonceSize>::from(nonce_bytes);
        let ciphertext = cipher
            .encrypt(&nonce, pan.expose().as_bytes())
            .map_err(|_| CryptoError::EncryptionFailed)?;

        Ok(EncryptedPan {
            nonce: nonce_bytes,
            ciphertext,
        })
    }

    /// Decrypts a stored [`EncryptedPan`] into a [`SecretBuffer`] zeroized on drop.
    pub fn decrypt_pan(&self, encrypted: &EncryptedPan) -> Result<SecretBuffer, CryptoError> {
        let key = Key::<Aes256Gcm>::from(self.master_key.0);
        let cipher = Aes256Gcm::new(&key);
        let nonce = Nonce::<Aes256NonceSize>::from(encrypted.nonce);

        let plaintext = Zeroizing::new(
            cipher
                .decrypt(&nonce, encrypted.ciphertext.as_slice())
                .map_err(|_| CryptoError::DecryptionFailed)?,
        );

        let utf8 = std::str::from_utf8(plaintext.as_slice())
            .map_err(|_| CryptoError::InvalidUtf8)?
            .to_owned();

        Ok(SecretBuffer::new(utf8))
    }

    /// Computes a keyed HMAC-SHA256 fingerprint hex digest per PCI DSS v4.0.1 Req 3.5.1.1.
    pub fn fingerprint_pan(&self, pan: &SecretBuffer) -> Result<String, CryptoError> {
        let mut mac = <HmacSha256 as KeyInit>::new_from_slice(&self.fingerprint_key.0)
            .map_err(|_| CryptoError::HmacFailure)?;
        mac.update(pan.expose().as_bytes());
        let digest = mac.finalize().into_bytes();
        Ok(hex::encode(digest))
    }
}

/// Compares a presented service token against the expected token in constant time.
///
/// Both values are hashed with SHA-256 before `subtle::ConstantTimeEq` so
/// differing input lengths cannot leak timing information.
#[must_use]
pub fn constant_time_token_eq(provided: &str, expected: &str) -> bool {
    if expected.is_empty() || provided.is_empty() {
        return false;
    }
    let provided_hash = Sha256::digest(provided.as_bytes());
    let expected_hash = Sha256::digest(expected.as_bytes());
    bool::from(provided_hash.ct_eq(&expected_hash))
}

/// Recursively zeroizes every string inside a [`serde_json::Value`] tree.
pub fn zeroize_json_value(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::String(s) => s.zeroize(),
        serde_json::Value::Array(items) => {
            for item in items {
                zeroize_json_value(item);
            }
        }
        serde_json::Value::Object(map) => {
            for entry in map.values_mut() {
                zeroize_json_value(entry);
            }
        }
        serde_json::Value::Null | serde_json::Value::Bool(_) | serde_json::Value::Number(_) => {}
    }
}

fn derive_32_byte_key(raw: &str) -> Result<KeyMaterial, CryptoError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(CryptoError::EmptyKey);
    }

    if trimmed.len() == 64
        && trimmed.bytes().all(|b| b.is_ascii_hexdigit())
        && let Ok(decoded) = hex::decode(trimmed)
        && let Ok(exact) = <[u8; 32]>::try_from(decoded)
    {
        return Ok(KeyMaterial(exact));
    }

    let digest = Sha256::digest(trimmed.as_bytes());
    let exact: [u8; 32] = digest.into();
    Ok(KeyMaterial(exact))
}
