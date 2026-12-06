//! In-memory Phase 1 dev vault store for encrypted PAN records and ephemeral CVVs.
//!
//! Note: In Phase 1 local dev, encrypted PANs live in-memory inside this isolated
//! `vault-proxy` process while CVVs remain strictly ephemeral (15-minute TTL,
//! `ZeroizeOnDrop`). Phase 2 replaces encrypted PAN storage with a dedicated
//! `prod-cde` RDS + FIPS HSM boundary while keeping CVVs strictly ephemeral.

use std::collections::HashMap;
use std::fmt;
use std::sync::RwLock;
use std::time::{Duration, Instant};

use domain::ids::VaultTokenId;
use domain::intent::CardBrand;
use thiserror::Error;

use crate::crypto::{EncryptedPan, SecretBuffer};

/// Default maximum lifetime for ephemeral CVV entries (15 minutes per PCI boundary design).
pub const DEFAULT_CVV_TTL: Duration = Duration::from_secs(15 * 60);

/// Errors returned by [`VaultStore`] operations.
#[derive(Debug, Error)]
pub enum StoreError {
    /// Internal synchronization lock was poisoned.
    #[error("vault store lock poisoned")]
    LockPoisoned,
}

/// Stored encrypted PAN record and non-sensitive card summary metadata.
#[derive(Debug, Clone)]
pub struct StoredToken {
    /// AES-256-GCM encrypted PAN ciphertext and random 96-bit nonce.
    pub encrypted_pan: EncryptedPan,
    /// Keyed HMAC-SHA256 PAN fingerprint.
    pub fingerprint: String,
    /// Card BIN (first 6 digits).
    pub bin: String,
    /// Card last 4 digits.
    pub last4: String,
    /// Detected card scheme/network brand.
    pub brand: CardBrand,
    /// Expiration month (`1..=12`).
    pub exp_month: u8,
    /// Expiration 4-digit year.
    pub exp_year: u16,
}

struct EphemeralCvv {
    cvv: SecretBuffer,
    expires_at: Instant,
}

#[derive(Default)]
struct VaultInner {
    tokens: HashMap<String, StoredToken>,
    ephemeral_cvvs: HashMap<String, EphemeralCvv>,
}

/// Thread-safe vault store holding encrypted PANs and TTL-bounded ephemeral CVVs.
pub struct VaultStore {
    inner: RwLock<VaultInner>,
    cvv_ttl: Duration,
}

impl fmt::Debug for VaultStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let count = self
            .inner
            .read()
            .map(|guard| guard.tokens.len())
            .unwrap_or(0);
        f.debug_struct("VaultStore")
            .field("token_count", &count)
            .field("cvv_ttl_secs", &self.cvv_ttl.as_secs())
            .finish()
    }
}

impl Default for VaultStore {
    fn default() -> Self {
        Self::new()
    }
}

impl VaultStore {
    /// Creates a new vault store with the default 15-minute ephemeral CVV TTL.
    #[must_use]
    pub fn new() -> Self {
        Self::with_cvv_ttl(DEFAULT_CVV_TTL)
    }

    /// Creates a new vault store with an explicit ephemeral CVV TTL.
    #[must_use]
    pub fn with_cvv_ttl(cvv_ttl: Duration) -> Self {
        Self {
            inner: RwLock::new(VaultInner::default()),
            cvv_ttl,
        }
    }

    /// Stores an encrypted PAN token record and its ephemeral CVV in memory.
    pub fn insert(
        &self,
        token_id: &VaultTokenId,
        record: StoredToken,
        cvv: SecretBuffer,
    ) -> Result<(), StoreError> {
        let now = Instant::now();
        let expires_at = now.checked_add(self.cvv_ttl).unwrap_or(now);

        let mut guard = self.inner.write().map_err(|_| StoreError::LockPoisoned)?;
        guard
            .ephemeral_cvvs
            .retain(|_, entry| entry.expires_at > now);
        guard.tokens.insert(token_id.as_str().to_owned(), record);
        guard.ephemeral_cvvs.insert(
            token_id.as_str().to_owned(),
            EphemeralCvv { cvv, expires_at },
        );
        Ok(())
    }

    /// Retrieves a stored encrypted PAN record by `token_id`.
    pub fn get_token(&self, token_id: &str) -> Result<Option<StoredToken>, StoreError> {
        let guard = self.inner.read().map_err(|_| StoreError::LockPoisoned)?;
        Ok(guard.tokens.get(token_id).cloned())
    }

    /// Retrieves a non-expired ephemeral CVV for `token_id`, purging expired entries on access.
    pub fn get_ephemeral_cvv(&self, token_id: &str) -> Result<Option<SecretBuffer>, StoreError> {
        let now = Instant::now();
        let mut guard = self.inner.write().map_err(|_| StoreError::LockPoisoned)?;
        guard
            .ephemeral_cvvs
            .retain(|_, entry| entry.expires_at > now);
        Ok(guard
            .ephemeral_cvvs
            .get(token_id)
            .map(|entry| entry.cvv.clone()))
    }
}
