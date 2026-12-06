//! Wire models, deterministic magic card constants, and response envelopes for `pop-simulator`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Magic card: instant authorization / capture (`APPR01`).
pub const MAGIC_CARD_APPROVE: &str = "4242424242424242";

/// Magic card: soft decline on `pop_sim_primary` (`IssuerUnavailable`), approve on `pop_sim_backup` (`APPR02`).
pub const MAGIC_CARD_SOFT_DECLINE_PRIMARY: &str = "4000000000000119";

/// Magic card: hard decline (`InsufficientFunds`).
pub const MAGIC_CARD_INSUFFICIENT_FUNDS: &str = "4000000000000002";

/// Magic card: hard decline (`SuspectedFraud`).
pub const MAGIC_CARD_FRAUD: &str = "4000000000000341";

/// Magic card: 3DS2 challenge required (`ADR-006`, Luhn-valid); approves with OTP `"123456"`.
pub const MAGIC_CARD_3DS: &str = "4000000000003188";

/// Magic card: returns HTTP 504 on authorize while recording `AUTHORIZED` (`APPR95`) for inquiry recovery.
pub const MAGIC_CARD_TIMEOUT: &str = "4000000000009995";

/// Canonical provider ID for the primary simulator PoP.
pub const PROVIDER_PRIMARY: &str = "pop_sim_primary";

/// Canonical provider ID for the backup simulator PoP.
pub const PROVIDER_BACKUP: &str = "pop_sim_backup";

fn default_provider_id() -> String {
    PROVIDER_PRIMARY.to_owned()
}

fn default_capture_method() -> String {
    "MANUAL".to_owned()
}

/// Request body accepted by `POST /sim/v1/authorize`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimAuthorizeRequest {
    /// Upstream idempotency attempt reference.
    pub attempt_id: String,
    /// Target PoP identifier (`pop_sim_primary` or `pop_sim_backup`).
    #[serde(default = "default_provider_id")]
    pub provider_id: String,
    /// Strictly positive minor-unit amount.
    pub amount_minor: i64,
    /// ISO 4217 currency code.
    pub currency: String,
    /// `"AUTOMATIC"` or `"MANUAL"`.
    #[serde(default = "default_capture_method")]
    pub capture_method: String,
    /// Raw PAN (detokenized on the wire by `vault-proxy`).
    pub pan: String,
    /// Optional CVV.
    #[serde(default)]
    pub cvv: Option<String>,
    /// Optional 3DS2 OTP challenge response.
    #[serde(default)]
    pub three_ds_otp: Option<String>,
    /// Optional explicit idempotency key.
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

/// Response body returned by `POST /sim/v1/authorize`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SimAuthorizeResponse {
    /// `"AUTHORIZED"`, `"CAPTURED"`, `"REQUIRES_3DS"`, `"SOFT_DECLINED"`, or `"HARD_DECLINED"`.
    pub status: String,
    /// Upstream simulator transaction reference.
    #[serde(default)]
    pub pop_reference: Option<String>,
    /// Optional issuer authorization code.
    #[serde(default)]
    pub auth_code: Option<String>,
    /// Optional 3DS2 challenge URL.
    #[serde(default)]
    pub challenge_url: Option<String>,
    /// Optional 3DS2 PaReq/CReq payload.
    #[serde(default)]
    pub pareq: Option<String>,
    /// Canonical decline code string (when declined).
    #[serde(default)]
    pub decline_code: Option<String>,
    /// Raw simulator decline code (when declined).
    #[serde(default)]
    pub raw_code: Option<String>,
    /// Human-readable decline message (never contains PAN/CVV).
    #[serde(default)]
    pub message: Option<String>,
    /// Whether a soft decline may fail over to another PoP.
    #[serde(default)]
    pub retryable_on_other_pop: bool,
    /// Captured amount in minor units (when auto-captured).
    #[serde(default)]
    pub captured_amount: Option<i64>,
}

/// Request body accepted by `POST /sim/v1/capture`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimCaptureRequest {
    /// Capture attempt ID (idempotency reference).
    pub attempt_id: String,
    /// Upstream PoP reference from authorization.
    pub pop_reference: String,
    /// Capture amount in minor units.
    pub amount_minor: i64,
    /// ISO 4217 currency code.
    pub currency: String,
    /// Optional explicit idempotency key.
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

/// Response body returned by `POST /sim/v1/capture`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SimCaptureResponse {
    /// `"CAPTURED"` or `"HARD_DECLINED"`.
    pub status: String,
    /// Upstream PoP reference.
    pub pop_reference: String,
    /// Issuer auth code.
    #[serde(default)]
    pub auth_code: Option<String>,
    /// Cumulative captured minor units.
    #[serde(default)]
    pub captured_amount: Option<i64>,
    /// Decline code when rejected.
    #[serde(default)]
    pub decline_code: Option<String>,
    /// Raw decline code when rejected.
    #[serde(default)]
    pub raw_code: Option<String>,
    /// Diagnostic message when rejected.
    #[serde(default)]
    pub message: Option<String>,
}

/// Request body accepted by `POST /sim/v1/void`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimVoidRequest {
    /// Void attempt ID (idempotency reference).
    pub attempt_id: String,
    /// Upstream PoP reference from authorization.
    pub pop_reference: String,
    /// Optional explicit idempotency key.
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

/// Response body returned by `POST /sim/v1/void`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SimVoidResponse {
    /// `"VOIDED"` or `"HARD_DECLINED"`.
    pub status: String,
    /// Upstream PoP reference.
    pub pop_reference: String,
    /// Decline code when rejected.
    #[serde(default)]
    pub decline_code: Option<String>,
    /// Raw decline code when rejected.
    #[serde(default)]
    pub raw_code: Option<String>,
    /// Diagnostic message when rejected.
    #[serde(default)]
    pub message: Option<String>,
}

/// Request body accepted by `POST /sim/v1/refund`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SimRefundRequest {
    /// Domain refund ID (idempotency reference).
    pub refund_id: String,
    /// Upstream PoP reference of the captured payment.
    pub pop_reference: String,
    /// Refund amount in minor units.
    pub amount_minor: i64,
    /// ISO 4217 currency code.
    pub currency: String,
    /// Optional refund reason.
    #[serde(default)]
    pub reason: Option<String>,
    /// Optional explicit idempotency key.
    #[serde(default)]
    pub idempotency_key: Option<String>,
}

/// Response body returned by `POST /sim/v1/refund`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SimRefundResponse {
    /// `"REFUNDED"` or `"HARD_DECLINED"`.
    pub status: String,
    /// Upstream refund reference.
    pub pop_reference: String,
    /// Cumulative refunded minor units on the parent transaction.
    #[serde(default)]
    pub refunded_amount: Option<i64>,
    /// Decline code when rejected.
    #[serde(default)]
    pub decline_code: Option<String>,
    /// Raw decline code when rejected.
    #[serde(default)]
    pub raw_code: Option<String>,
    /// Diagnostic message when rejected.
    #[serde(default)]
    pub message: Option<String>,
}

/// Response body returned by `GET /sim/v1/inquiry/{attempt_id}`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SimInquiryResponse {
    /// `"AUTHORIZED"`, `"CAPTURED"`, `"VOIDED"`, `"FAILED"`, `"REQUIRES_3DS"`, `"PENDING"`, or `"NOT_FOUND"`.
    pub status: String,
    /// Upstream PoP reference.
    #[serde(default)]
    pub pop_reference: Option<String>,
    /// Issuer auth code.
    #[serde(default)]
    pub auth_code: Option<String>,
    /// Captured amount in minor units (if captured).
    #[serde(default)]
    pub captured_amount: Option<i64>,
    /// Canonical decline code if failed.
    #[serde(default)]
    pub decline_code: Option<String>,
    /// Raw decline code if failed.
    #[serde(default)]
    pub raw_code: Option<String>,
    /// Diagnostic message if failed.
    #[serde(default)]
    pub message: Option<String>,
}

/// Request body for `POST /sim/v1/admin/fault-injection`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FaultInjectionUpdate {
    /// Target PoP provider identifier (e.g. `"pop_sim_primary"`).
    pub provider_id: String,
    /// Whether all requests for this provider should immediately return HTTP `503`.
    pub force_503: bool,
}

/// Response body for `GET /sim/v1/admin/fault-injection`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FaultInjectionState {
    /// Map of `provider_id -> force_503`.
    pub providers: BTreeMap<String, bool>,
}

/// Captured incoming webhook event stored by `POST /sim/webhook-sink`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WebhookSinkEvent {
    /// Synthetic sink receipt identifier.
    pub id: String,
    /// UTC timestamp when the webhook was received.
    pub received_at: String,
    /// Extracted `X-Aegis-Event-Id` header, if present.
    pub event_id: Option<String>,
    /// Extracted `X-Aegis-Signature` header, if present.
    pub signature: Option<String>,
    /// Normalized lowercase HTTP headers.
    pub headers: BTreeMap<String, String>,
    /// Exact raw UTF-8 payload string (preserved for HMAC verification).
    pub raw_body: String,
    /// Parsed JSON payload if `raw_body` is valid JSON.
    pub parsed_json: Option<serde_json::Value>,
}

/// Response body for `GET /sim/webhook-sink`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WebhookSinkListResponse {
    /// Number of captured events.
    pub count: usize,
    /// Captured webhook events in arrival order.
    pub events: Vec<WebhookSinkEvent>,
}
