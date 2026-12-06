//! Sealed typestate finite-state machine for [`PaymentIntent`] lifecycle management.
//!
//! Invalid transitions (such as capturing a [`Voided`] intent or leaving [`UnknownPendingRecon`]
//! without a [`ReconciliationProof`]) are rejected at **compile time**.
//!
//! # Compile-Time Typestate Guards
//!
//! A [`Voided`] intent cannot be captured:
//!
//! ```compile_fail
//! use time::OffsetDateTime;
//! use domain::ids::{MerchantId, PaymentIntentId};
//! use domain::intent::{CaptureMethod, NewPaymentIntent, PaymentIntent, Voided};
//! use domain::money::{Currency, PositiveMinorUnits};
//!
//! fn main() -> Result<(), Box<dyn std::error::Error>> {
//!     let now = OffsetDateTime::now_utc();
//!     let intent = PaymentIntent::new(NewPaymentIntent {
//!         id: PaymentIntentId::new(),
//!         merchant_id: MerchantId::new(),
//!         amount: PositiveMinorUnits::new(1000)?,
//!         currency: Currency::USD,
//!         capture_method: CaptureMethod::Manual,
//!         customer_email: None,
//!         description: None,
//!         metadata: serde_json::json!({}),
//!         expires_at: now,
//!         created_at: now,
//!     });
//!     let voided: PaymentIntent<Voided> = intent.cancel_before_auth(now);
//!     let _ = voided.capture(PositiveMinorUnits::new(1000)?, now);
//!     Ok(())
//! }
//! ```
//!
//! An [`UnknownPendingRecon`] intent cannot transition to [`Authorized`] without `&ReconciliationProof`:
//!
//! ```compile_fail
//! use time::OffsetDateTime;
//! use domain::intent::{PaymentIntent, UnknownPendingRecon};
//!
//! fn try_resolve(intent: PaymentIntent<UnknownPendingRecon>) {
//!     let _ = intent.resolve_as_authorized(OffsetDateTime::now_utc());
//! }
//! ```

use std::fmt;
use std::marker::PhantomData;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use time::OffsetDateTime;

use crate::connector::CanonicalDeclineCode;
use crate::ids::{MerchantId, PaymentAttemptId, PaymentIntentId, UserId, VaultTokenId};
use crate::money::{Currency, NonNegativeMinorUnits, PositiveMinorUnits, PositiveMoney};

mod private {
    pub trait Sealed {}
}

/// Marker trait implemented strictly by sealed [`PaymentIntent`] state types.
pub trait IntentState: private::Sealed {
    /// Runtime status enum corresponding to this compile-time typestate.
    const STATUS: PaymentIntentStatus;
}

/// Marker trait for states that permit capturing funds (`Authorized`, `PartiallyCaptured`).
pub trait Capturable: IntentState {}

/// Marker trait for states that permit refunding captured funds
/// (`Captured`, `PartiallyCaptured`, `PartiallyRefunded`).
pub trait Refundable: IntentState {}

/// Payment intent has been created and awaits customer payment method confirmation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Created;
/// Payment intent requires customer 3DS2 / Strong Customer Authentication action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RequiresAction;
/// Payment intent is actively in-flight with an upstream PoP connector.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Authorizing;
/// Payment intent has an active uncaptured authorization hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Authorized;
/// Upstream outcome was ambiguous (timeout/5xx); awaits reconciliation with `&ReconciliationProof`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnknownPendingRecon;
/// Full authorized amount (or confirmed amount) has been captured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Captured;
/// A portion of the authorized amount has been captured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PartiallyCaptured;
/// Authorization or unconfirmed intent has been cleanly voided.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Voided;
/// A portion of the captured amount has been refunded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PartiallyRefunded;
/// The entire captured amount has been refunded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Refunded;
/// Payment intent reached a terminal declined or expired failure state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Failed;

macro_rules! impl_intent_state {
    ($state:ty, $status:expr) => {
        impl private::Sealed for $state {}
        impl IntentState for $state {
            const STATUS: PaymentIntentStatus = $status;
        }
    };
}

impl_intent_state!(Created, PaymentIntentStatus::Created);
impl_intent_state!(RequiresAction, PaymentIntentStatus::RequiresAction);
impl_intent_state!(Authorizing, PaymentIntentStatus::Authorizing);
impl_intent_state!(Authorized, PaymentIntentStatus::Authorized);
impl_intent_state!(
    UnknownPendingRecon,
    PaymentIntentStatus::UnknownPendingRecon
);
impl_intent_state!(Captured, PaymentIntentStatus::Captured);
impl_intent_state!(PartiallyCaptured, PaymentIntentStatus::PartiallyCaptured);
impl_intent_state!(Voided, PaymentIntentStatus::Voided);
impl_intent_state!(PartiallyRefunded, PaymentIntentStatus::PartiallyRefunded);
impl_intent_state!(Refunded, PaymentIntentStatus::Refunded);
impl_intent_state!(Failed, PaymentIntentStatus::Failed);

impl Capturable for Authorized {}
impl Capturable for PartiallyCaptured {}

impl Refundable for Captured {}
impl Refundable for PartiallyCaptured {}
impl Refundable for PartiallyRefunded {}

/// Runtime representation of the 11 [`PaymentIntent`] states (for persistence and APIs).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PaymentIntentStatus {
    /// Initial state awaiting confirmation.
    Created,
    /// Awaiting customer 3DS2 challenge completion.
    RequiresAction,
    /// Outbound PoP authorization in progress.
    Authorizing,
    /// Funds authorized (uncaptured).
    Authorized,
    /// Ambiguous upstream timeout/error pending reconciliation.
    UnknownPendingRecon,
    /// Full capture completed.
    Captured,
    /// Partial capture completed.
    PartiallyCaptured,
    /// Voided before full capture.
    Voided,
    /// Partially refunded.
    PartiallyRefunded,
    /// Fully refunded.
    Refunded,
    /// Terminal failure.
    Failed,
}

impl PaymentIntentStatus {
    /// Returns the canonical `SCREAMING_SNAKE_CASE` status string.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Created => "CREATED",
            Self::RequiresAction => "REQUIRES_ACTION",
            Self::Authorizing => "AUTHORIZING",
            Self::Authorized => "AUTHORIZED",
            Self::UnknownPendingRecon => "UNKNOWN_PENDING_RECON",
            Self::Captured => "CAPTURED",
            Self::PartiallyCaptured => "PARTIALLY_CAPTURED",
            Self::Voided => "VOIDED",
            Self::PartiallyRefunded => "PARTIALLY_REFUNDED",
            Self::Refunded => "REFUNDED",
            Self::Failed => "FAILED",
        }
    }
}

impl fmt::Display for PaymentIntentStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for PaymentIntentStatus {
    type Err = IntentError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "CREATED" => Ok(Self::Created),
            "REQUIRES_ACTION" => Ok(Self::RequiresAction),
            "AUTHORIZING" => Ok(Self::Authorizing),
            "AUTHORIZED" => Ok(Self::Authorized),
            "UNKNOWN_PENDING_RECON" => Ok(Self::UnknownPendingRecon),
            "CAPTURED" => Ok(Self::Captured),
            "PARTIALLY_CAPTURED" => Ok(Self::PartiallyCaptured),
            "VOIDED" => Ok(Self::Voided),
            "PARTIALLY_REFUNDED" => Ok(Self::PartiallyRefunded),
            "REFUNDED" => Ok(Self::Refunded),
            "FAILED" => Ok(Self::Failed),
            _ => Err(IntentError::UnsupportedStatus(s.to_owned())),
        }
    }
}

/// Capture behavior configured for a payment intent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum CaptureMethod {
    /// Authorize and capture in a single flow.
    Automatic,
    /// Place an authorization hold and require explicit capture later.
    Manual,
}

impl CaptureMethod {
    /// Returns the canonical `SCREAMING_SNAKE_CASE` string representation.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Automatic => "AUTOMATIC",
            Self::Manual => "MANUAL",
        }
    }
}

impl fmt::Display for CaptureMethod {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for CaptureMethod {
    type Err = IntentError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "AUTOMATIC" => Ok(Self::Automatic),
            "MANUAL" => Ok(Self::Manual),
            _ => Err(IntentError::InvalidSnapshot(format!(
                "unsupported capture method: {s}"
            ))),
        }
    }
}

/// Supported card network brands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum CardBrand {
    /// Visa.
    Visa,
    /// Mastercard.
    Mastercard,
    /// American Express.
    Amex,
    /// Discover.
    Discover,
    /// Unrecognized or other network.
    Unknown,
}

impl CardBrand {
    /// Returns the canonical uppercase brand name.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Visa => "VISA",
            Self::Mastercard => "MASTERCARD",
            Self::Amex => "AMEX",
            Self::Discover => "DISCOVER",
            Self::Unknown => "UNKNOWN",
        }
    }
}

impl fmt::Display for CardBrand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for CardBrand {
    type Err = IntentError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "VISA" => Ok(Self::Visa),
            "MASTERCARD" => Ok(Self::Mastercard),
            "AMEX" => Ok(Self::Amex),
            "DISCOVER" => Ok(Self::Discover),
            "UNKNOWN" => Ok(Self::Unknown),
            _ => Err(IntentError::InvalidCardSummary(format!(
                "unsupported card brand: {s}"
            ))),
        }
    }
}

/// Non-sensitive card metadata permitted in the core domain and PostgreSQL database.
///
/// Strictly contains NO raw PAN or CVV fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CardSummary {
    /// Opaque token minted by `crates/vault-proxy`.
    pub token_id: VaultTokenId,
    /// Bank Identification Number (first 6 to 8 digits).
    pub bin: String,
    /// Last 4 digits for merchant/customer display.
    pub last4: String,
    /// Card scheme/network brand.
    pub brand: CardBrand,
    /// Expiration month (`1..=12`).
    pub exp_month: u8,
    /// 4-digit expiration year.
    pub exp_year: u16,
}

impl CardSummary {
    /// Constructs and validates non-sensitive [`CardSummary`] metadata.
    pub fn new(
        token_id: VaultTokenId,
        bin: impl Into<String>,
        last4: impl Into<String>,
        brand: CardBrand,
        exp_month: u8,
        exp_year: u16,
    ) -> Result<Self, IntentError> {
        let bin = bin.into();
        let last4 = last4.into();

        if !(6..=8).contains(&bin.len()) || !bin.bytes().all(|b| b.is_ascii_digit()) {
            return Err(IntentError::InvalidCardSummary(
                "BIN must be 6 to 8 ASCII digits".to_owned(),
            ));
        }
        if last4.len() != 4 || !last4.bytes().all(|b| b.is_ascii_digit()) {
            return Err(IntentError::InvalidCardSummary(
                "last4 must be exactly 4 ASCII digits".to_owned(),
            ));
        }
        if !(1..=12).contains(&exp_month) {
            return Err(IntentError::InvalidCardSummary(
                "exp_month must be between 1 and 12".to_owned(),
            ));
        }
        if exp_year < 2000 {
            return Err(IntentError::InvalidCardSummary(
                "exp_year must be a 4-digit year >= 2000".to_owned(),
            ));
        }

        Ok(Self {
            token_id,
            bin,
            last4,
            brand,
            exp_month,
            exp_year,
        })
    }
}

/// Errors produced by invalid runtime transition quantities, proof mismatches, or hydration checks.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum IntentError {
    /// Requested capture exceeds the remaining capturable authorized amount.
    #[error(
        "capture amount {requested} exceeds remaining capturable {remaining_capturable} (authorized {authorized})"
    )]
    CaptureExceedsAuthorized {
        /// Amount requested to capture.
        requested: PositiveMinorUnits,
        /// Remaining uncaptured authorized minor units.
        remaining_capturable: NonNegativeMinorUnits,
        /// Original authorized amount.
        authorized: PositiveMinorUnits,
    },
    /// Requested refund exceeds the captured minus already-refunded amount.
    #[error(
        "refund amount {requested} plus already refunded {already_refunded} exceeds captured amount {captured}"
    )]
    RefundExceedsCapturedAmount {
        /// Requested refund amount.
        requested: PositiveMinorUnits,
        /// Cumulative already-refunded amount.
        already_refunded: NonNegativeMinorUnits,
        /// Total captured amount.
        captured: NonNegativeMinorUnits,
    },
    /// Supplied [`ReconciliationProof`] resolution variant did not match the typed resolver call.
    #[error("reconciliation proof mismatch: expected {expected}, got {actual}")]
    InvalidReconciliationResolution {
        /// Expected resolution variant.
        expected: &'static str,
        /// Actual resolution variant inside the proof.
        actual: &'static str,
    },
    /// Card summary failed structural validation.
    #[error("invalid card summary: {0}")]
    InvalidCardSummary(String),
    /// Persisted database snapshot violated domain invariants.
    #[error("invalid payment intent snapshot: {0}")]
    InvalidSnapshot(String),
    /// Arithmetic overflow when accumulating captured or refunded amounts.
    #[error("payment intent amount overflow")]
    AmountOverflow,
    /// Unrecognized runtime status string.
    #[error("unsupported payment intent status: {0}")]
    UnsupportedStatus(String),
}

/// Origin of an authoritative [`ReconciliationProof`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReconProofSource {
    /// Verified via an automated upstream PoP inquiry API call.
    PopInquiry {
        /// Provider identifier that answered the inquiry.
        provider_id: String,
        /// Attempt ID queried upstream.
        attempt_id: PaymentAttemptId,
        /// Optional upstream processor reference.
        pop_reference: Option<String>,
    },
    /// Verified and resolved manually by an authorized Back Office operator.
    ManualOperator {
        /// Operator user ID recorded in `audit_logs`.
        operator_id: UserId,
        /// Support/incident ticket reference.
        ticket_ref: String,
        /// Operator reconciliation notes.
        notes: String,
    },
}

/// Authoritative resolution outcome contained inside a [`ReconciliationProof`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReconResolution {
    /// Upstream confirmed the payment was authorized.
    Authorized {
        /// Upstream processor reference.
        pop_reference: String,
        /// Optional issuer authorization code.
        auth_code: Option<String>,
    },
    /// Upstream confirmed the payment was captured.
    Captured {
        /// Upstream processor reference.
        pop_reference: String,
        /// Optional issuer authorization code.
        auth_code: Option<String>,
        /// Total captured amount confirmed upstream.
        captured_amount: PositiveMinorUnits,
    },
    /// Upstream confirmed the authorization was voided.
    Voided {
        /// Upstream processor reference.
        pop_reference: String,
    },
    /// Upstream confirmed the attempt failed / was never authorized.
    Failed {
        /// Canonical decline code.
        code: CanonicalDeclineCode,
        /// Failure diagnostic message.
        reason: String,
    },
}

impl ReconResolution {
    const fn kind_name(&self) -> &'static str {
        match self {
            Self::Authorized { .. } => "Authorized",
            Self::Captured { .. } => "Captured",
            Self::Voided { .. } => "Voided",
            Self::Failed { .. } => "Failed",
        }
    }
}

/// Cryptographic/audit proof required to exit [`UnknownPendingRecon`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReconciliationProof {
    /// How the true state was observed (automated inquiry or audited manual operator action).
    pub source: ReconProofSource,
    /// Authoritative upstream outcome.
    pub resolution: ReconResolution,
    /// UTC timestamp when the proof was verified.
    #[serde(with = "time::serde::rfc3339")]
    pub verified_at: OffsetDateTime,
}

impl ReconciliationProof {
    /// Constructs a [`ReconciliationProof`].
    #[must_use]
    pub const fn new(
        source: ReconProofSource,
        resolution: ReconResolution,
        verified_at: OffsetDateTime,
    ) -> Self {
        Self {
            source,
            resolution,
            verified_at,
        }
    }
}

/// Parameters required to create a new [`PaymentIntent<Created>`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewPaymentIntent {
    /// Payment intent ID.
    pub id: PaymentIntentId,
    /// Tenant merchant ID.
    pub merchant_id: MerchantId,
    /// Strictly positive requested amount in minor units.
    pub amount: PositiveMinorUnits,
    /// ISO 4217 currency.
    pub currency: Currency,
    /// Capture behavior (`Automatic` or `Manual`).
    pub capture_method: CaptureMethod,
    /// Optional customer email.
    pub customer_email: Option<String>,
    /// Optional payment description.
    pub description: Option<String>,
    /// Arbitrary merchant metadata JSON.
    pub metadata: serde_json::Value,
    /// Intent expiration timestamp.
    pub expires_at: OffsetDateTime,
    /// Creation timestamp.
    pub created_at: OffsetDateTime,
}

/// Persistence snapshot used to hydrate a [`HydratedIntent`] from PostgreSQL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaymentIntentSnapshot {
    /// Payment intent ID.
    pub id: PaymentIntentId,
    /// Tenant merchant ID.
    pub merchant_id: MerchantId,
    /// Requested amount in minor units.
    pub amount: PositiveMinorUnits,
    /// Cumulative captured minor units.
    pub captured_amount: NonNegativeMinorUnits,
    /// Cumulative refunded minor units.
    pub refunded_amount: NonNegativeMinorUnits,
    /// ISO 4217 currency.
    pub currency: Currency,
    /// Capture behavior (`Automatic` or `Manual`).
    pub capture_method: CaptureMethod,
    /// Optional non-sensitive card summary.
    pub card: Option<CardSummary>,
    /// Optional customer email.
    pub customer_email: Option<String>,
    /// Optional description.
    pub description: Option<String>,
    /// Merchant metadata JSON.
    pub metadata: serde_json::Value,
    /// Optimistic concurrency version (`>= 1`).
    pub version: u64,
    /// Expiration timestamp.
    pub expires_at: OffsetDateTime,
    /// Creation timestamp.
    pub created_at: OffsetDateTime,
    /// Last update timestamp.
    pub updated_at: OffsetDateTime,
    /// Optional canonical decline code if failed.
    pub last_decline_code: Option<CanonicalDeclineCode>,
    /// Optional failure reason if failed.
    pub failure_reason: Option<String>,
}

/// Strongly typed payment intent parameterized by its sealed compile-time state `S`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaymentIntent<S: IntentState> {
    id: PaymentIntentId,
    merchant_id: MerchantId,
    amount: PositiveMinorUnits,
    captured_amount: NonNegativeMinorUnits,
    refunded_amount: NonNegativeMinorUnits,
    currency: Currency,
    capture_method: CaptureMethod,
    card: Option<CardSummary>,
    customer_email: Option<String>,
    description: Option<String>,
    metadata: serde_json::Value,
    version: u64,
    expires_at: OffsetDateTime,
    created_at: OffsetDateTime,
    updated_at: OffsetDateTime,
    last_decline_code: Option<CanonicalDeclineCode>,
    failure_reason: Option<String>,
    _state: PhantomData<S>,
}

/// Outcome of a capture operation distinguishing full vs. partial capture at the type level.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureOutcome {
    /// The full authorized amount has been captured.
    Full(PaymentIntent<Captured>),
    /// Only a subset of the authorized amount has been captured so far.
    Partial(PaymentIntent<PartiallyCaptured>),
}

/// Outcome of a refund operation distinguishing full vs. partial refund at the type level.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefundOutcome {
    /// The entire captured amount has now been refunded.
    Full(PaymentIntent<Refunded>),
    /// A subset of the captured amount has been refunded; further refunds remain possible.
    Partial(PaymentIntent<PartiallyRefunded>),
}

/// Outcome of resolving an [`UnknownPendingRecon`] intent with a [`ReconciliationProof`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReconResolvedIntent {
    /// Resolved to [`Authorized`].
    Authorized(PaymentIntent<Authorized>),
    /// Resolved to [`Captured`].
    Captured(PaymentIntent<Captured>),
    /// Resolved to [`PartiallyCaptured`].
    PartiallyCaptured(PaymentIntent<PartiallyCaptured>),
    /// Resolved to [`Voided`].
    Voided(PaymentIntent<Voided>),
    /// Resolved to [`Failed`].
    Failed(PaymentIntent<Failed>),
}

/// Exhaustive enum returned when hydrating a [`PaymentIntent`] from storage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HydratedIntent {
    /// Intent in `CREATED` state.
    Created(PaymentIntent<Created>),
    /// Intent in `REQUIRES_ACTION` state.
    RequiresAction(PaymentIntent<RequiresAction>),
    /// Intent in `AUTHORIZING` state.
    Authorizing(PaymentIntent<Authorizing>),
    /// Intent in `AUTHORIZED` state.
    Authorized(PaymentIntent<Authorized>),
    /// Intent in `UNKNOWN_PENDING_RECON` state.
    UnknownPendingRecon(PaymentIntent<UnknownPendingRecon>),
    /// Intent in `CAPTURED` state.
    Captured(PaymentIntent<Captured>),
    /// Intent in `PARTIALLY_CAPTURED` state.
    PartiallyCaptured(PaymentIntent<PartiallyCaptured>),
    /// Intent in `VOIDED` state.
    Voided(PaymentIntent<Voided>),
    /// Intent in `PARTIALLY_REFUNDED` state.
    PartiallyRefunded(PaymentIntent<PartiallyRefunded>),
    /// Intent in `REFUNDED` state.
    Refunded(PaymentIntent<Refunded>),
    /// Intent in `FAILED` state.
    Failed(PaymentIntent<Failed>),
}

impl<S: IntentState> PaymentIntent<S> {
    /// Returns the runtime [`PaymentIntentStatus`] for this typestate.
    #[must_use]
    pub const fn status(&self) -> PaymentIntentStatus {
        S::STATUS
    }

    /// Returns the unique payment intent ID.
    #[must_use]
    pub const fn id(&self) -> PaymentIntentId {
        self.id
    }

    /// Returns the tenant merchant ID.
    #[must_use]
    pub const fn merchant_id(&self) -> MerchantId {
        self.merchant_id
    }

    /// Returns the requested payment amount in minor units.
    #[must_use]
    pub const fn amount(&self) -> PositiveMinorUnits {
        self.amount
    }

    /// Returns the requested payment amount paired with its [`Currency`].
    #[must_use]
    pub const fn money(&self) -> PositiveMoney {
        PositiveMoney::new(self.amount, self.currency)
    }

    /// Returns the cumulative captured minor units.
    #[must_use]
    pub const fn captured_amount(&self) -> NonNegativeMinorUnits {
        self.captured_amount
    }

    /// Returns the cumulative refunded minor units.
    #[must_use]
    pub const fn refunded_amount(&self) -> NonNegativeMinorUnits {
        self.refunded_amount
    }

    /// Returns the remaining uncaptured minor units (`amount - captured_amount`).
    #[must_use]
    pub fn remaining_capturable(&self) -> NonNegativeMinorUnits {
        self.amount
            .as_non_negative()
            .checked_sub(self.captured_amount)
            .unwrap_or(NonNegativeMinorUnits::ZERO)
    }

    /// Returns the remaining refundable minor units (`captured_amount - refunded_amount`).
    #[must_use]
    pub fn remaining_refundable(&self) -> NonNegativeMinorUnits {
        self.captured_amount
            .checked_sub(self.refunded_amount)
            .unwrap_or(NonNegativeMinorUnits::ZERO)
    }

    /// Returns the ISO 4217 currency.
    #[must_use]
    pub const fn currency(&self) -> Currency {
        self.currency
    }

    /// Returns the capture method (`Automatic` or `Manual`).
    #[must_use]
    pub const fn capture_method(&self) -> CaptureMethod {
        self.capture_method
    }

    /// Returns the non-sensitive card summary if a card has been attached.
    #[must_use]
    pub const fn card(&self) -> Option<&CardSummary> {
        self.card.as_ref()
    }

    /// Returns the optional customer email.
    #[must_use]
    pub fn customer_email(&self) -> Option<&str> {
        self.customer_email.as_deref()
    }

    /// Returns the optional payment description.
    #[must_use]
    pub fn description(&self) -> Option<&str> {
        self.description.as_deref()
    }

    /// Returns the merchant metadata JSON value.
    #[must_use]
    pub const fn metadata(&self) -> &serde_json::Value {
        &self.metadata
    }

    /// Returns the optimistic concurrency version (incremented on every transition).
    #[must_use]
    pub const fn version(&self) -> u64 {
        self.version
    }

    /// Returns the expiration timestamp.
    #[must_use]
    pub const fn expires_at(&self) -> OffsetDateTime {
        self.expires_at
    }

    /// Returns the creation timestamp.
    #[must_use]
    pub const fn created_at(&self) -> OffsetDateTime {
        self.created_at
    }

    /// Returns the last-updated timestamp.
    #[must_use]
    pub const fn updated_at(&self) -> OffsetDateTime {
        self.updated_at
    }

    /// Returns the last recorded canonical decline code, if any.
    #[must_use]
    pub const fn last_decline_code(&self) -> Option<CanonicalDeclineCode> {
        self.last_decline_code
    }

    /// Returns the diagnostic failure reason, if any.
    #[must_use]
    pub fn failure_reason(&self) -> Option<&str> {
        self.failure_reason.as_deref()
    }

    /// Converts this intent into a [`PaymentIntentSnapshot`] for persistence.
    #[must_use]
    pub fn to_snapshot(&self) -> PaymentIntentSnapshot {
        PaymentIntentSnapshot {
            id: self.id,
            merchant_id: self.merchant_id,
            amount: self.amount,
            captured_amount: self.captured_amount,
            refunded_amount: self.refunded_amount,
            currency: self.currency,
            capture_method: self.capture_method,
            card: self.card.clone(),
            customer_email: self.customer_email.clone(),
            description: self.description.clone(),
            metadata: self.metadata.clone(),
            version: self.version,
            expires_at: self.expires_at,
            created_at: self.created_at,
            updated_at: self.updated_at,
            last_decline_code: self.last_decline_code,
            failure_reason: self.failure_reason.clone(),
        }
    }

    fn transition<Next: IntentState>(self, now: OffsetDateTime) -> PaymentIntent<Next> {
        PaymentIntent {
            id: self.id,
            merchant_id: self.merchant_id,
            amount: self.amount,
            captured_amount: self.captured_amount,
            refunded_amount: self.refunded_amount,
            currency: self.currency,
            capture_method: self.capture_method,
            card: self.card,
            customer_email: self.customer_email,
            description: self.description,
            metadata: self.metadata,
            version: self.version.saturating_add(1),
            expires_at: self.expires_at,
            created_at: self.created_at,
            updated_at: now,
            last_decline_code: self.last_decline_code,
            failure_reason: self.failure_reason,
            _state: PhantomData,
        }
    }

    fn transition_failed(
        mut self,
        code: CanonicalDeclineCode,
        reason: String,
        now: OffsetDateTime,
    ) -> PaymentIntent<Failed> {
        self.last_decline_code = Some(code);
        self.failure_reason = Some(reason);
        self.transition(now)
    }

    fn from_snapshot_unchecked(snapshot: PaymentIntentSnapshot) -> Self {
        Self {
            id: snapshot.id,
            merchant_id: snapshot.merchant_id,
            amount: snapshot.amount,
            captured_amount: snapshot.captured_amount,
            refunded_amount: snapshot.refunded_amount,
            currency: snapshot.currency,
            capture_method: snapshot.capture_method,
            card: snapshot.card,
            customer_email: snapshot.customer_email,
            description: snapshot.description,
            metadata: snapshot.metadata,
            version: snapshot.version,
            expires_at: snapshot.expires_at,
            created_at: snapshot.created_at,
            updated_at: snapshot.updated_at,
            last_decline_code: snapshot.last_decline_code,
            failure_reason: snapshot.failure_reason,
            _state: PhantomData,
        }
    }
}

impl PaymentIntent<Created> {
    /// Creates a new [`PaymentIntent<Created>`] at `version = 1`.
    #[must_use]
    pub fn new(params: NewPaymentIntent) -> Self {
        Self {
            id: params.id,
            merchant_id: params.merchant_id,
            amount: params.amount,
            captured_amount: NonNegativeMinorUnits::ZERO,
            refunded_amount: NonNegativeMinorUnits::ZERO,
            currency: params.currency,
            capture_method: params.capture_method,
            card: None,
            customer_email: params.customer_email,
            description: params.description,
            metadata: params.metadata,
            version: 1,
            expires_at: params.expires_at,
            created_at: params.created_at,
            updated_at: params.created_at,
            last_decline_code: None,
            failure_reason: None,
            _state: PhantomData,
        }
    }

    /// Attaches non-sensitive tokenized card metadata and transitions `Created -> Authorizing`.
    #[must_use]
    pub fn start_authorization(
        mut self,
        card: CardSummary,
        now: OffsetDateTime,
    ) -> PaymentIntent<Authorizing> {
        self.card = Some(card);
        self.transition(now)
    }

    /// Cancels an unconfirmed intent cleanly before any upstream authorization (`Created -> Voided`).
    #[must_use]
    pub fn cancel_before_auth(self, now: OffsetDateTime) -> PaymentIntent<Voided> {
        self.transition(now)
    }

    /// Marks an expired unconfirmed intent as failed (`Created -> Failed`).
    #[must_use]
    pub fn expire(self, now: OffsetDateTime) -> PaymentIntent<Failed> {
        self.transition_failed(
            CanonicalDeclineCode::Unknown,
            "payment intent expired before confirmation".to_owned(),
            now,
        )
    }
}

impl PaymentIntent<Authorizing> {
    /// Transitions `Authorizing -> RequiresAction` when a 3DS2 challenge is required.
    #[must_use]
    pub fn require_action(self, now: OffsetDateTime) -> PaymentIntent<RequiresAction> {
        self.transition(now)
    }

    /// Transitions `Authorizing -> Authorized` after upstream authorization succeeds.
    #[must_use]
    pub fn authorize(self, now: OffsetDateTime) -> PaymentIntent<Authorized> {
        self.transition(now)
    }

    /// Transitions `Authorizing -> Captured` when automatic capture completes upstream.
    #[must_use]
    pub fn capture_immediately(mut self, now: OffsetDateTime) -> PaymentIntent<Captured> {
        self.captured_amount = self.amount.as_non_negative();
        self.transition(now)
    }

    /// Transitions `Authorizing -> UnknownPendingRecon` on any ambiguous timeout, 5xx, or transport error.
    #[must_use]
    pub fn mark_unknown_pending_recon(
        self,
        now: OffsetDateTime,
    ) -> PaymentIntent<UnknownPendingRecon> {
        self.transition(now)
    }

    /// Transitions `Authorizing -> Failed` on a hard decline or exhausted soft decline.
    #[must_use]
    pub fn fail(
        self,
        code: CanonicalDeclineCode,
        reason: impl Into<String>,
        now: OffsetDateTime,
    ) -> PaymentIntent<Failed> {
        self.transition_failed(code, reason.into(), now)
    }
}

impl PaymentIntent<RequiresAction> {
    /// Transitions `RequiresAction -> Authorizing` when resuming after 3DS2 challenge completion.
    #[must_use]
    pub fn resume_authorization(self, now: OffsetDateTime) -> PaymentIntent<Authorizing> {
        self.transition(now)
    }

    /// Transitions `RequiresAction -> Authorized` when 3DS2 verification authorizes directly.
    #[must_use]
    pub fn authorize(self, now: OffsetDateTime) -> PaymentIntent<Authorized> {
        self.transition(now)
    }

    /// Transitions `RequiresAction -> Captured` when 3DS2 verification completes automatic capture.
    #[must_use]
    pub fn capture_immediately(mut self, now: OffsetDateTime) -> PaymentIntent<Captured> {
        self.captured_amount = self.amount.as_non_negative();
        self.transition(now)
    }

    /// Transitions `RequiresAction -> UnknownPendingRecon` if 3DS2 completion times out upstream.
    #[must_use]
    pub fn mark_unknown_pending_recon(
        self,
        now: OffsetDateTime,
    ) -> PaymentIntent<UnknownPendingRecon> {
        self.transition(now)
    }

    /// Transitions `RequiresAction -> Failed` when 3DS2 verification fails or is abandoned.
    #[must_use]
    pub fn fail(
        self,
        code: CanonicalDeclineCode,
        reason: impl Into<String>,
        now: OffsetDateTime,
    ) -> PaymentIntent<Failed> {
        self.transition_failed(code, reason.into(), now)
    }
}

impl PaymentIntent<Authorized> {
    /// Voids an uncaptured authorization (`Authorized -> Voided`).
    #[must_use]
    pub fn void(self, now: OffsetDateTime) -> PaymentIntent<Voided> {
        self.transition(now)
    }

    /// Transitions `Authorized -> UnknownPendingRecon` if a capture or void call times out upstream.
    #[must_use]
    pub fn mark_unknown_pending_recon(
        self,
        now: OffsetDateTime,
    ) -> PaymentIntent<UnknownPendingRecon> {
        self.transition(now)
    }
}

impl<S: Capturable> PaymentIntent<S> {
    /// Captures full or partial funds from an [`Authorized`] or [`PartiallyCaptured`] intent.
    ///
    /// Enforces `captured_amount + capture_amount <= amount`.
    pub fn capture(
        mut self,
        capture_amount: PositiveMinorUnits,
        now: OffsetDateTime,
    ) -> Result<CaptureOutcome, IntentError> {
        let remaining_capturable = self.remaining_capturable();
        let new_captured = self
            .captured_amount
            .checked_add(capture_amount.as_non_negative())
            .map_err(|_| IntentError::AmountOverflow)?;

        if new_captured > self.amount.as_non_negative() {
            return Err(IntentError::CaptureExceedsAuthorized {
                requested: capture_amount,
                remaining_capturable,
                authorized: self.amount,
            });
        }

        self.captured_amount = new_captured;
        if new_captured == self.amount.as_non_negative() {
            Ok(CaptureOutcome::Full(self.transition(now)))
        } else {
            Ok(CaptureOutcome::Partial(self.transition(now)))
        }
    }
}

impl<S: Refundable> PaymentIntent<S> {
    /// Refunds full or partial funds from a [`Captured`], [`PartiallyCaptured`], or [`PartiallyRefunded`] intent.
    ///
    /// Enforces `already_refunded + refund_amount <= captured_amount`.
    pub fn refund(
        mut self,
        refund_amount: PositiveMinorUnits,
        now: OffsetDateTime,
    ) -> Result<RefundOutcome, IntentError> {
        let new_refunded = self
            .refunded_amount
            .checked_add(refund_amount.as_non_negative())
            .map_err(|_| IntentError::AmountOverflow)?;

        if new_refunded > self.captured_amount {
            return Err(IntentError::RefundExceedsCapturedAmount {
                requested: refund_amount,
                already_refunded: self.refunded_amount,
                captured: self.captured_amount,
            });
        }

        self.refunded_amount = new_refunded;
        if new_refunded == self.captured_amount {
            Ok(RefundOutcome::Full(self.transition(now)))
        } else {
            Ok(RefundOutcome::Partial(self.transition(now)))
        }
    }
}

impl PaymentIntent<UnknownPendingRecon> {
    /// Exhaustively resolves an [`UnknownPendingRecon`] intent using an authoritative [`ReconciliationProof`].
    pub fn resolve(
        self,
        proof: &ReconciliationProof,
        now: OffsetDateTime,
    ) -> Result<ReconResolvedIntent, IntentError> {
        match &proof.resolution {
            ReconResolution::Authorized { .. } => self
                .resolve_as_authorized(proof, now)
                .map(ReconResolvedIntent::Authorized),
            ReconResolution::Captured { .. } => match self.resolve_as_captured(proof, now)? {
                CaptureOutcome::Full(intent) => Ok(ReconResolvedIntent::Captured(intent)),
                CaptureOutcome::Partial(intent) => {
                    Ok(ReconResolvedIntent::PartiallyCaptured(intent))
                }
            },
            ReconResolution::Voided { .. } => self
                .resolve_as_voided(proof, now)
                .map(ReconResolvedIntent::Voided),
            ReconResolution::Failed { .. } => self
                .resolve_as_failed(proof, now)
                .map(ReconResolvedIntent::Failed),
        }
    }

    /// Resolves `UnknownPendingRecon -> Authorized` when `proof` proves authorization succeeded.
    pub fn resolve_as_authorized(
        self,
        proof: &ReconciliationProof,
        now: OffsetDateTime,
    ) -> Result<PaymentIntent<Authorized>, IntentError> {
        match &proof.resolution {
            ReconResolution::Authorized { .. } => Ok(self.transition(now)),
            other => Err(IntentError::InvalidReconciliationResolution {
                expected: "Authorized",
                actual: other.kind_name(),
            }),
        }
    }

    /// Resolves `UnknownPendingRecon -> Captured | PartiallyCaptured` when `proof` proves capture succeeded.
    pub fn resolve_as_captured(
        mut self,
        proof: &ReconciliationProof,
        now: OffsetDateTime,
    ) -> Result<CaptureOutcome, IntentError> {
        match &proof.resolution {
            ReconResolution::Captured {
                captured_amount, ..
            } => {
                if captured_amount.get() > self.amount.get() {
                    return Err(IntentError::CaptureExceedsAuthorized {
                        requested: *captured_amount,
                        remaining_capturable: self.remaining_capturable(),
                        authorized: self.amount,
                    });
                }
                self.captured_amount = captured_amount.as_non_negative();
                if *captured_amount == self.amount {
                    Ok(CaptureOutcome::Full(self.transition(now)))
                } else {
                    Ok(CaptureOutcome::Partial(self.transition(now)))
                }
            }
            other => Err(IntentError::InvalidReconciliationResolution {
                expected: "Captured",
                actual: other.kind_name(),
            }),
        }
    }

    /// Resolves `UnknownPendingRecon -> Voided` when `proof` proves the authorization was voided.
    pub fn resolve_as_voided(
        self,
        proof: &ReconciliationProof,
        now: OffsetDateTime,
    ) -> Result<PaymentIntent<Voided>, IntentError> {
        match &proof.resolution {
            ReconResolution::Voided { .. } => Ok(self.transition(now)),
            other => Err(IntentError::InvalidReconciliationResolution {
                expected: "Voided",
                actual: other.kind_name(),
            }),
        }
    }

    /// Resolves `UnknownPendingRecon -> Failed` when `proof` proves the attempt failed upstream.
    pub fn resolve_as_failed(
        self,
        proof: &ReconciliationProof,
        now: OffsetDateTime,
    ) -> Result<PaymentIntent<Failed>, IntentError> {
        match &proof.resolution {
            ReconResolution::Failed { code, reason } => {
                Ok(self.transition_failed(*code, reason.clone(), now))
            }
            other => Err(IntentError::InvalidReconciliationResolution {
                expected: "Failed",
                actual: other.kind_name(),
            }),
        }
    }
}

macro_rules! delegate_hydrated {
    ($self:expr, $method:ident) => {
        match $self {
            Self::Created(i) => i.$method(),
            Self::RequiresAction(i) => i.$method(),
            Self::Authorizing(i) => i.$method(),
            Self::Authorized(i) => i.$method(),
            Self::UnknownPendingRecon(i) => i.$method(),
            Self::Captured(i) => i.$method(),
            Self::PartiallyCaptured(i) => i.$method(),
            Self::Voided(i) => i.$method(),
            Self::PartiallyRefunded(i) => i.$method(),
            Self::Refunded(i) => i.$method(),
            Self::Failed(i) => i.$method(),
        }
    };
}

impl HydratedIntent {
    /// Reconstructs a validated [`HydratedIntent`] from a persisted status and [`PaymentIntentSnapshot`].
    pub fn from_snapshot(
        status: PaymentIntentStatus,
        snapshot: PaymentIntentSnapshot,
    ) -> Result<Self, IntentError> {
        if snapshot.version == 0 {
            return Err(IntentError::InvalidSnapshot(
                "version must be >= 1".to_owned(),
            ));
        }
        if snapshot.captured_amount > snapshot.amount.as_non_negative() {
            return Err(IntentError::InvalidSnapshot(
                "captured_amount exceeds intent amount".to_owned(),
            ));
        }
        if snapshot.refunded_amount > snapshot.captured_amount {
            return Err(IntentError::InvalidSnapshot(
                "refunded_amount exceeds captured_amount".to_owned(),
            ));
        }

        let captured = snapshot.captured_amount.get();
        let refunded = snapshot.refunded_amount.get();
        let total = snapshot.amount.get();

        match status {
            PaymentIntentStatus::Created
            | PaymentIntentStatus::RequiresAction
            | PaymentIntentStatus::Authorizing
            | PaymentIntentStatus::Authorized
            | PaymentIntentStatus::Voided => {
                if captured != 0 || refunded != 0 {
                    return Err(IntentError::InvalidSnapshot(format!(
                        "status {status} requires captured_amount == 0 and refunded_amount == 0"
                    )));
                }
            }
            PaymentIntentStatus::PartiallyCaptured => {
                if captured <= 0 || captured >= total || refunded != 0 {
                    return Err(IntentError::InvalidSnapshot(
                        "PARTIALLY_CAPTURED requires 0 < captured_amount < amount and refunded_amount == 0"
                            .to_owned(),
                    ));
                }
            }
            PaymentIntentStatus::Captured => {
                if captured <= 0 || refunded != 0 {
                    return Err(IntentError::InvalidSnapshot(
                        "CAPTURED requires captured_amount > 0 and refunded_amount == 0".to_owned(),
                    ));
                }
            }
            PaymentIntentStatus::PartiallyRefunded => {
                if captured <= 0 || refunded <= 0 || refunded >= captured {
                    return Err(IntentError::InvalidSnapshot(
                        "PARTIALLY_REFUNDED requires 0 < refunded_amount < captured_amount"
                            .to_owned(),
                    ));
                }
            }
            PaymentIntentStatus::Refunded => {
                if captured <= 0 || refunded != captured {
                    return Err(IntentError::InvalidSnapshot(
                        "REFUNDED requires captured_amount > 0 and refunded_amount == captured_amount"
                            .to_owned(),
                    ));
                }
            }
            PaymentIntentStatus::UnknownPendingRecon | PaymentIntentStatus::Failed => {}
        }

        Ok(match status {
            PaymentIntentStatus::Created => {
                Self::Created(PaymentIntent::from_snapshot_unchecked(snapshot))
            }
            PaymentIntentStatus::RequiresAction => {
                Self::RequiresAction(PaymentIntent::from_snapshot_unchecked(snapshot))
            }
            PaymentIntentStatus::Authorizing => {
                Self::Authorizing(PaymentIntent::from_snapshot_unchecked(snapshot))
            }
            PaymentIntentStatus::Authorized => {
                Self::Authorized(PaymentIntent::from_snapshot_unchecked(snapshot))
            }
            PaymentIntentStatus::UnknownPendingRecon => {
                Self::UnknownPendingRecon(PaymentIntent::from_snapshot_unchecked(snapshot))
            }
            PaymentIntentStatus::Captured => {
                Self::Captured(PaymentIntent::from_snapshot_unchecked(snapshot))
            }
            PaymentIntentStatus::PartiallyCaptured => {
                Self::PartiallyCaptured(PaymentIntent::from_snapshot_unchecked(snapshot))
            }
            PaymentIntentStatus::Voided => {
                Self::Voided(PaymentIntent::from_snapshot_unchecked(snapshot))
            }
            PaymentIntentStatus::PartiallyRefunded => {
                Self::PartiallyRefunded(PaymentIntent::from_snapshot_unchecked(snapshot))
            }
            PaymentIntentStatus::Refunded => {
                Self::Refunded(PaymentIntent::from_snapshot_unchecked(snapshot))
            }
            PaymentIntentStatus::Failed => {
                Self::Failed(PaymentIntent::from_snapshot_unchecked(snapshot))
            }
        })
    }

    /// Returns the runtime [`PaymentIntentStatus`].
    #[must_use]
    pub const fn status(&self) -> PaymentIntentStatus {
        delegate_hydrated!(self, status)
    }

    /// Returns the payment intent ID.
    #[must_use]
    pub const fn id(&self) -> PaymentIntentId {
        delegate_hydrated!(self, id)
    }

    /// Returns the tenant merchant ID.
    #[must_use]
    pub const fn merchant_id(&self) -> MerchantId {
        delegate_hydrated!(self, merchant_id)
    }

    /// Returns the optimistic concurrency version.
    #[must_use]
    pub const fn version(&self) -> u64 {
        delegate_hydrated!(self, version)
    }

    /// Returns the requested payment amount.
    #[must_use]
    pub const fn amount(&self) -> PositiveMinorUnits {
        delegate_hydrated!(self, amount)
    }

    /// Returns the cumulative captured minor units.
    #[must_use]
    pub const fn captured_amount(&self) -> NonNegativeMinorUnits {
        delegate_hydrated!(self, captured_amount)
    }

    /// Returns the cumulative refunded minor units.
    #[must_use]
    pub const fn refunded_amount(&self) -> NonNegativeMinorUnits {
        delegate_hydrated!(self, refunded_amount)
    }

    /// Returns the ISO 4217 currency.
    #[must_use]
    pub const fn currency(&self) -> Currency {
        delegate_hydrated!(self, currency)
    }

    /// Exports a persistence snapshot from any hydrated state.
    #[must_use]
    pub fn to_snapshot(&self) -> PaymentIntentSnapshot {
        delegate_hydrated!(self, to_snapshot)
    }
}

#[cfg(test)]
mod tests {
    use time::Duration;

    use super::*;

    fn sample_card() -> Result<CardSummary, IntentError> {
        let token_id = VaultTokenId::parse("tok_0193a8f2b1c470008000000000000001")
            .map_err(|e| IntentError::InvalidCardSummary(e.to_string()))?;
        CardSummary::new(token_id, "424242", "4242", CardBrand::Visa, 12, 2030)
    }

    fn sample_intent(
        amount: i64,
        capture_method: CaptureMethod,
    ) -> Result<PaymentIntent<Created>, Box<dyn std::error::Error>> {
        let now = OffsetDateTime::now_utc();
        Ok(PaymentIntent::new(NewPaymentIntent {
            id: PaymentIntentId::new(),
            merchant_id: MerchantId::new(),
            amount: PositiveMinorUnits::new(amount)?,
            currency: Currency::USD,
            capture_method,
            customer_email: Some("buyer@acme.local".to_owned()),
            description: Some("Order #1001".to_owned()),
            metadata: serde_json::json!({"order_id": "ord_1001"}),
            expires_at: now + Duration::minutes(30),
            created_at: now,
        }))
    }

    #[test]
    fn tc03_valid_lifecycle_paths_and_version_increments() -> Result<(), Box<dyn std::error::Error>>
    {
        let t0 = OffsetDateTime::now_utc();
        let card = sample_card()?;

        // Path 1: Created -> Authorizing -> Authorized -> Captured -> PartiallyRefunded -> Refunded
        let created = sample_intent(10_000, CaptureMethod::Manual)?;
        assert_eq!(created.version(), 1);
        assert_eq!(created.status(), PaymentIntentStatus::Created);

        let authorizing = created.start_authorization(card.clone(), t0 + Duration::seconds(1));
        assert_eq!(authorizing.version(), 2);

        let authorized = authorizing.authorize(t0 + Duration::seconds(2));
        assert_eq!(authorized.version(), 3);

        let captured = match authorized
            .capture(PositiveMinorUnits::new(10_000)?, t0 + Duration::seconds(3))?
        {
            CaptureOutcome::Full(c) => c,
            CaptureOutcome::Partial(_) => {
                return Err("expected full capture".into());
            }
        };
        assert_eq!(captured.version(), 4);
        assert_eq!(captured.captured_amount().get(), 10_000);

        let part_refunded =
            match captured.refund(PositiveMinorUnits::new(4_000)?, t0 + Duration::seconds(4))? {
                RefundOutcome::Partial(pr) => pr,
                RefundOutcome::Full(_) => {
                    return Err("expected partial refund".into());
                }
            };
        assert_eq!(part_refunded.version(), 5);
        assert_eq!(part_refunded.refunded_amount().get(), 4_000);

        let fully_refunded = match part_refunded
            .refund(PositiveMinorUnits::new(6_000)?, t0 + Duration::seconds(5))?
        {
            RefundOutcome::Full(r) => r,
            RefundOutcome::Partial(_) => {
                return Err("expected full refund".into());
            }
        };
        assert_eq!(fully_refunded.version(), 6);
        assert_eq!(fully_refunded.status(), PaymentIntentStatus::Refunded);
        assert_eq!(fully_refunded.remaining_refundable().get(), 0);

        // Path 2: Authorizing -> UnknownPendingRecon -> Authorized (via ReconciliationProof)
        let created2 = sample_intent(5_000, CaptureMethod::Manual)?;
        let authorizing2 = created2.start_authorization(card, t0);
        let unknown = authorizing2.mark_unknown_pending_recon(t0 + Duration::seconds(12));
        assert_eq!(unknown.version(), 3);
        assert_eq!(unknown.status(), PaymentIntentStatus::UnknownPendingRecon);

        let proof = ReconciliationProof::new(
            ReconProofSource::PopInquiry {
                provider_id: "pop_sim_primary".to_owned(),
                attempt_id: PaymentAttemptId::new(),
                pop_reference: Some("sim_ref_999".to_owned()),
            },
            ReconResolution::Authorized {
                pop_reference: "sim_ref_999".to_owned(),
                auth_code: Some("APPR01".to_owned()),
            },
            t0 + Duration::seconds(20),
        );
        let proof_json = serde_json::to_string(&proof)?;
        assert!(proof_json.contains("\"verified_at\":\"20"));
        let decoded_proof: ReconciliationProof = serde_json::from_str(&proof_json)?;
        assert_eq!(decoded_proof.verified_at, proof.verified_at);

        let recovered = unknown.resolve_as_authorized(&proof, t0 + Duration::seconds(20))?;
        assert_eq!(recovered.version(), 4);
        assert_eq!(recovered.status(), PaymentIntentStatus::Authorized);

        // Mismatched proof variant is rejected cleanly
        let unknown_again = recovered.mark_unknown_pending_recon(t0 + Duration::seconds(25));
        let wrong_res = unknown_again.resolve_as_voided(&proof, t0 + Duration::seconds(26));
        assert!(matches!(
            wrong_res,
            Err(IntentError::InvalidReconciliationResolution {
                expected: "Voided",
                actual: "Authorized"
            })
        ));

        Ok(())
    }

    #[test]
    fn tc03_over_capture_and_over_refund_rejected() -> Result<(), Box<dyn std::error::Error>> {
        let now = OffsetDateTime::now_utc();
        let card = sample_card()?;

        // Over-capture check
        let authorized = sample_intent(10_000, CaptureMethod::Manual)?
            .start_authorization(card, now)
            .authorize(now);

        let over_cap = authorized
            .clone()
            .capture(PositiveMinorUnits::new(10_001)?, now);
        assert!(matches!(
            over_cap,
            Err(IntentError::CaptureExceedsAuthorized { .. })
        ));

        // Partial capture ($80 of $100), refund $30, refund $50 -> Refunded, then reject $1
        let partial_cap = match authorized.capture(PositiveMinorUnits::new(8_000)?, now)? {
            CaptureOutcome::Partial(pc) => pc,
            CaptureOutcome::Full(_) => return Err("expected partial capture".into()),
        };
        assert_eq!(partial_cap.remaining_capturable().get(), 2_000);

        // Trying to refund $80.01 against $80.00 captured must fail even though original auth was $100
        let over_ref_from_partial_cap = partial_cap
            .clone()
            .refund(PositiveMinorUnits::new(8_001)?, now);
        assert!(matches!(
            over_ref_from_partial_cap,
            Err(IntentError::RefundExceedsCapturedAmount { .. })
        ));

        let partial_ref = match partial_cap.refund(PositiveMinorUnits::new(3_000)?, now)? {
            RefundOutcome::Partial(pr) => pr,
            RefundOutcome::Full(_) => return Err("expected partial refund".into()),
        };

        // Attempting $50.01 when $30 of $80 is already refunded must fail
        let over_ref_2 = partial_ref
            .clone()
            .refund(PositiveMinorUnits::new(5_001)?, now);
        assert!(matches!(
            over_ref_2,
            Err(IntentError::RefundExceedsCapturedAmount { .. })
        ));

        let full_ref = match partial_ref.refund(PositiveMinorUnits::new(5_000)?, now)? {
            RefundOutcome::Full(r) => r,
            RefundOutcome::Partial(_) => return Err("expected full refund".into()),
        };
        assert_eq!(full_ref.status(), PaymentIntentStatus::Refunded);
        assert_eq!(full_ref.refunded_amount().get(), 8_000);

        Ok(())
    }

    #[test]
    fn hydrated_intent_roundtrip_and_invariant_validation() -> Result<(), Box<dyn std::error::Error>>
    {
        let now = OffsetDateTime::now_utc();
        let card = sample_card()?;
        let captured = sample_intent(4_000, CaptureMethod::Automatic)?
            .start_authorization(card, now)
            .capture_immediately(now);

        let snapshot = captured.to_snapshot();
        let hydrated =
            HydratedIntent::from_snapshot(PaymentIntentStatus::Captured, snapshot.clone())?;
        assert_eq!(hydrated.status(), PaymentIntentStatus::Captured);
        assert_eq!(hydrated.id(), captured.id());
        assert_eq!(hydrated.version(), 3);

        // Corrupt snapshot (status=CREATED with non-zero captured_amount) must fail hydration
        let invalid = HydratedIntent::from_snapshot(PaymentIntentStatus::Created, snapshot);
        assert!(matches!(invalid, Err(IntentError::InvalidSnapshot(_))));

        Ok(())
    }
}
