//! Safe storage error mapping that never exposes raw SQL or database constraint details.

use thiserror::Error;

use domain::connector::ParseDeclineCodeError;
use domain::ids::IdError;
use domain::intent::IntentError;
use domain::money::MoneyError;

/// Typed repository error returned by `crates/storage`.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum StorageError {
    /// Requested record does not exist or is not accessible to the caller's tenant.
    #[error("requested resource was not found")]
    NotFound,
    /// Optimistic concurrency version check failed due to a concurrent update.
    #[error("resource was modified concurrently; please retry")]
    ConcurrencyConflict,
    /// Insert or update violated a uniqueness constraint.
    #[error("resource already exists")]
    UniqueViolation,
    /// Referenced parent record does not exist.
    #[error("referenced resource does not exist")]
    ForeignKeyViolation,
    /// Input or persisted data violated a domain or check constraint.
    #[error("invalid storage data: {0}")]
    InvalidData(String),
    /// Database connectivity or query execution failure with a safe message.
    #[error("database operation failed: {0}")]
    DatabaseError(String),
}

impl From<sqlx::Error> for StorageError {
    fn from(err: sqlx::Error) -> Self {
        match &err {
            sqlx::Error::RowNotFound => Self::NotFound,
            sqlx::Error::PoolTimedOut => {
                tracing::error!(error = %err, "postgres connection pool timed out");
                Self::DatabaseError("connection pool timed out".to_owned())
            }
            sqlx::Error::PoolClosed => {
                tracing::error!(error = %err, "postgres connection pool closed");
                Self::DatabaseError("connection pool closed".to_owned())
            }
            sqlx::Error::Database(db_err) => {
                let code = db_err.code();
                match code.as_deref() {
                    Some("23505") => {
                        tracing::warn!(
                            sqlstate = "23505",
                            constraint = db_err.constraint().unwrap_or("unknown"),
                            "postgres unique violation"
                        );
                        Self::UniqueViolation
                    }
                    Some("23503") => {
                        tracing::warn!(
                            sqlstate = "23503",
                            constraint = db_err.constraint().unwrap_or("unknown"),
                            "postgres foreign key violation"
                        );
                        Self::ForeignKeyViolation
                    }
                    Some("23514") => {
                        tracing::warn!(
                            sqlstate = "23514",
                            constraint = db_err.constraint().unwrap_or("unknown"),
                            "postgres check constraint violation"
                        );
                        Self::InvalidData("value violated storage check constraint".to_owned())
                    }
                    Some("40001") | Some("40P01") => {
                        tracing::warn!(
                            sqlstate = code.as_deref().unwrap_or("unknown"),
                            "postgres serialization or deadlock conflict"
                        );
                        Self::ConcurrencyConflict
                    }
                    _ => {
                        tracing::error!(
                            sqlstate = code.as_deref().unwrap_or("unknown"),
                            error = %err,
                            "postgres query failed"
                        );
                        Self::DatabaseError("database query failed".to_owned())
                    }
                }
            }
            _ => {
                tracing::error!(error = %err, "unexpected sqlx error");
                Self::DatabaseError("database operation failed".to_owned())
            }
        }
    }
}

impl From<IntentError> for StorageError {
    fn from(err: IntentError) -> Self {
        Self::InvalidData(err.to_string())
    }
}

impl From<MoneyError> for StorageError {
    fn from(err: MoneyError) -> Self {
        Self::InvalidData(err.to_string())
    }
}

impl From<IdError> for StorageError {
    fn from(err: IdError) -> Self {
        Self::InvalidData(err.to_string())
    }
}

impl From<ParseDeclineCodeError> for StorageError {
    fn from(err: ParseDeclineCodeError) -> Self {
        Self::InvalidData(err.to_string())
    }
}
