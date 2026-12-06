//! Strongly typed semantic identifiers across the AegisPay domain.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

/// Errors produced when parsing or validating domain identifiers.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum IdError {
    /// Vault token identifier did not match the required `tok_<suffix>` format.
    #[error("vault token id must start with 'tok_' and have a valid non-empty suffix")]
    InvalidVaultTokenId,
    /// Invalid UUID representation.
    #[error("invalid UUID: {0}")]
    InvalidUuid(#[from] uuid::Error),
}

macro_rules! define_uuid_id {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(
            Debug,
            Clone,
            Copy,
            PartialEq,
            Eq,
            PartialOrd,
            Ord,
            Hash,
            Serialize,
            Deserialize,
        )]
        #[serde(transparent)]
        pub struct $name(Uuid);

        impl $name {
            /// Generates a new time-ordered UUIDv7 identifier.
            #[must_use]
            pub fn new() -> Self {
                Self(Uuid::now_v7())
            }

            /// Wraps an existing [`Uuid`].
            #[must_use]
            pub const fn from_uuid(id: Uuid) -> Self {
                Self(id)
            }

            /// Borrows the underlying [`Uuid`].
            #[must_use]
            pub const fn as_uuid(&self) -> &Uuid {
                &self.0
            }

            /// Unwraps the underlying [`Uuid`].
            #[must_use]
            pub const fn into_uuid(self) -> Uuid {
                self.0
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }

        impl From<Uuid> for $name {
            fn from(value: Uuid) -> Self {
                Self(value)
            }
        }

        impl From<$name> for Uuid {
            fn from(value: $name) -> Self {
                value.0
            }
        }

        impl AsRef<Uuid> for $name {
            fn as_ref(&self) -> &Uuid {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}", self.0)
            }
        }

        impl FromStr for $name {
            type Err = IdError;

            fn from_str(s: &str) -> Result<Self, Self::Err> {
                Ok(Self(Uuid::parse_str(s)?))
            }
        }
    };
}

define_uuid_id!(
    /// Unique identifier for a merchant tenant.
    MerchantId
);
define_uuid_id!(
    /// Unique identifier for a payment intent.
    PaymentIntentId
);
define_uuid_id!(
    /// Unique identifier for an individual upstream processor attempt.
    PaymentAttemptId
);
define_uuid_id!(
    /// Unique identifier for a refund record.
    RefundId
);
define_uuid_id!(
    /// Unique identifier for a double-entry ledger account.
    LedgerAccountId
);
define_uuid_id!(
    /// Unique identifier for a double-entry ledger journal.
    LedgerJournalId
);
define_uuid_id!(
    /// Unique identifier for a portal or back-office user.
    UserId
);
define_uuid_id!(
    /// Unique identifier for a merchant API key.
    ApiKeyId
);
define_uuid_id!(
    /// Unique identifier for a merchant webhook endpoint.
    WebhookEndpointId
);
define_uuid_id!(
    /// Unique identifier for a transactional outbox event.
    OutboxEventId
);

/// Opaque PCI vault token identifier (`tok_...`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct VaultTokenId(String);

impl VaultTokenId {
    /// Parses and validates an opaque vault token identifier (`tok_...`).
    pub fn parse(raw: impl Into<String>) -> Result<Self, IdError> {
        let s = raw.into();
        if !s.starts_with("tok_")
            || s.len() <= 4
            || s.len() > 128
            || s.chars().any(|c| c.is_whitespace() || c.is_control())
        {
            return Err(IdError::InvalidVaultTokenId);
        }
        Ok(Self(s))
    }

    /// Returns the token identifier as a string slice.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Consumes the wrapper and returns the inner string.
    #[must_use]
    pub fn into_string(self) -> String {
        self.0
    }
}

impl AsRef<str> for VaultTokenId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for VaultTokenId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl FromStr for VaultTokenId {
    type Err = IdError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

impl TryFrom<String> for VaultTokenId {
    type Error = IdError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(value)
    }
}

impl TryFrom<&str> for VaultTokenId {
    type Error = IdError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        Self::parse(value)
    }
}

impl<'de> Deserialize<'de> for VaultTokenId {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Self::parse(raw).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uuid_ids_roundtrip() -> Result<(), Box<dyn std::error::Error>> {
        let merchant_id = MerchantId::new();
        let json = serde_json::to_string(&merchant_id)?;
        let parsed: MerchantId = serde_json::from_str(&json)?;
        assert_eq!(merchant_id, parsed);

        let from_str: MerchantId = merchant_id.to_string().parse()?;
        assert_eq!(merchant_id, from_str);
        Ok(())
    }

    #[test]
    fn vault_token_id_validation() -> Result<(), Box<dyn std::error::Error>> {
        let valid = VaultTokenId::parse("tok_0193a8f2b1c470008000000000000001")?;
        assert_eq!(valid.as_str(), "tok_0193a8f2b1c470008000000000000001");

        let json = serde_json::to_string(&valid)?;
        let decoded: VaultTokenId = serde_json::from_str(&json)?;
        assert_eq!(valid, decoded);

        assert_eq!(
            VaultTokenId::parse("tok_"),
            Err(IdError::InvalidVaultTokenId)
        );
        assert_eq!(
            VaultTokenId::parse("4242424242424242"),
            Err(IdError::InvalidVaultTokenId)
        );
        assert_eq!(
            VaultTokenId::parse("tok_with space"),
            Err(IdError::InvalidVaultTokenId)
        );
        assert!(serde_json::from_str::<VaultTokenId>("\"pan_1234\"").is_err());

        Ok(())
    }
}
