//! PostgreSQL repositories, Stripe-grade idempotency store, and transactional outbox.

use std::time::Duration;

use sqlx::postgres::PgPoolOptions;

pub use sqlx::PgPool;

pub mod audit;
pub mod auth;
pub mod error;
pub mod idempotency;
pub mod merchants;
pub mod outbox;
pub mod payments;
pub mod pops;
pub mod webhooks;

pub use error::StorageError;

/// Creates a bounded PostgreSQL connection pool with strict acquisition and idle timeouts.
pub async fn create_pg_pool(
    database_url: &str,
    max_connections: u32,
) -> Result<PgPool, StorageError> {
    let pool = PgPoolOptions::new()
        .max_connections(max_connections.max(1))
        .acquire_timeout(Duration::from_secs(5))
        .idle_timeout(Duration::from_secs(300))
        .connect(database_url)
        .await?;
    Ok(pool)
}
