//! Isolated PCI tokenization boundary and detokenization proxy.
//!
//! This crate forms the CDE boundary for Phase 1: raw PAN and CVV values are
//! accepted exclusively by `vault-proxy`, encrypted with AES-256-GCM (PAN) or
//! held in ephemeral `ZeroizeOnDrop` memory (CVV), and detokenized only on the
//! wire to allowlisted upstream PoPs.

pub mod crypto;
pub mod routes;
pub mod store;

/// Returns the canonical crate identifier.
#[must_use]
pub const fn crate_name() -> &'static str {
    "vault-proxy"
}
