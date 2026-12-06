//! Deterministic Mock PoP Simulator HTTP server + [`PopSimulatorConnector`] adapter.

pub mod connector;
pub mod models;
pub mod server;

pub use connector::PopSimulatorConnector;
pub use models::{
    FaultInjectionState, FaultInjectionUpdate, MAGIC_CARD_3DS, MAGIC_CARD_APPROVE,
    MAGIC_CARD_FRAUD, MAGIC_CARD_INSUFFICIENT_FUNDS, MAGIC_CARD_SOFT_DECLINE_PRIMARY,
    MAGIC_CARD_TIMEOUT, PROVIDER_BACKUP, PROVIDER_PRIMARY, SimAuthorizeRequest,
    SimAuthorizeResponse, SimCaptureRequest, SimCaptureResponse, SimInquiryResponse,
    SimRefundRequest, SimRefundResponse, SimVoidRequest, SimVoidResponse, WebhookSinkEvent,
    WebhookSinkListResponse,
};
pub use server::{SimulatorState, router};

#[cfg(test)]
mod tests;
