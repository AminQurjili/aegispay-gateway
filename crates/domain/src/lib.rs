//! Pure domain primitives, sealed typestate FSM, and processor connector traits for AegisPay.
//!
//! This crate is strictly zero-I/O: it has no database, HTTP, or async runtime dependencies.

pub mod connector;
pub mod ids;
pub mod intent;
pub mod money;
pub mod secrets;

/// Returns the canonical crate identifier.
#[must_use]
pub const fn crate_name() -> &'static str {
    "domain"
}
