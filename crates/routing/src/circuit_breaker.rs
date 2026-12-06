//! Valkey-backed (with in-memory fallback) circuit breaker registry for upstream PoP connectors.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use connector_kit::sanitize_upstream_message;
use redis::AsyncCommands;
use redis::aio::ConnectionManager;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use tokio::sync::Mutex as AsyncMutex;

use crate::error::PaymentServiceError;

/// Default number of consecutive ambiguous/transport failures before tripping the circuit open.
pub const DEFAULT_FAILURE_THRESHOLD: u32 = 5;

/// Default sliding window for counting consecutive failures (`60s`).
pub const DEFAULT_FAILURE_WINDOW: Duration = Duration::from_secs(60);

/// Default open-circuit cooldown before allowing a single half-open probe (`30s`).
pub const DEFAULT_OPEN_DURATION: Duration = Duration::from_secs(30);

const VALKEY_KEY_TTL_SECS: u64 = 86_400;

/// Lifecycle state of an upstream PoP circuit breaker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum CircuitState {
    /// Healthy; all requests are permitted.
    #[default]
    Closed,
    /// Tripped due to repeated transport/timeout failures; requests are skipped.
    Open,
    /// Cooldown elapsed; 1 probe request is permitted to test upstream recovery.
    HalfOpen,
}

/// Public snapshot of a PoP circuit breaker exposed for `/status` and `/admin/connectors`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CircuitBreakerStatus {
    /// Upstream PoP provider identifier.
    pub provider_id: String,
    /// Current effective circuit state.
    pub state: CircuitState,
    /// Number of consecutive transport/timeout failures recorded.
    pub consecutive_failures: u32,
    /// UTC timestamp when the circuit last tripped `OPEN`, if any.
    #[serde(with = "time::serde::rfc3339::option")]
    pub opened_at: Option<OffsetDateTime>,
    /// Sanitized diagnostic message from the latest failure, if any.
    pub last_error: Option<String>,
}

/// Tunable thresholds for [`CircuitBreakerRegistry`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CircuitBreakerConfig {
    /// Consecutive failures required to trip from `CLOSED` to `OPEN`.
    pub failure_threshold: u32,
    /// Maximum window in which consecutive failures accumulate before resetting the streak.
    pub failure_window: Duration,
    /// Duration a tripped circuit stays `OPEN` before transitioning to `HALF_OPEN`.
    pub open_duration: Duration,
}

impl Default for CircuitBreakerConfig {
    fn default() -> Self {
        Self {
            failure_threshold: DEFAULT_FAILURE_THRESHOLD,
            failure_window: DEFAULT_FAILURE_WINDOW,
            open_duration: DEFAULT_OPEN_DURATION,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct CircuitRecord {
    state: CircuitState,
    consecutive_failures: u32,
    window_started_ms: Option<i64>,
    opened_at_ms: Option<i64>,
    probe_in_flight: bool,
    last_error: Option<String>,
}

impl CircuitRecord {
    fn effective_state(&self, now_ms: i64, cfg: CircuitBreakerConfig) -> CircuitState {
        match self.state {
            CircuitState::Closed => CircuitState::Closed,
            CircuitState::HalfOpen => CircuitState::HalfOpen,
            CircuitState::Open => {
                let open_ms = duration_to_ms(cfg.open_duration);
                match self.opened_at_ms {
                    Some(opened) if now_ms.saturating_sub(opened) >= open_ms => {
                        CircuitState::HalfOpen
                    }
                    _ => CircuitState::Open,
                }
            }
        }
    }

    fn try_acquire_permit(&mut self, now_ms: i64, cfg: CircuitBreakerConfig) -> bool {
        match self.effective_state(now_ms, cfg) {
            CircuitState::Closed => true,
            CircuitState::Open => false,
            CircuitState::HalfOpen => {
                if self.probe_in_flight {
                    false
                } else {
                    self.state = CircuitState::HalfOpen;
                    self.probe_in_flight = true;
                    true
                }
            }
        }
    }

    fn on_success(&mut self) {
        self.state = CircuitState::Closed;
        self.consecutive_failures = 0;
        self.window_started_ms = None;
        self.opened_at_ms = None;
        self.probe_in_flight = false;
        self.last_error = None;
    }

    fn on_timeout_failure(&mut self, reason: &str, now_ms: i64, cfg: CircuitBreakerConfig) {
        let eff = self.effective_state(now_ms, cfg);
        let sanitized = sanitize_upstream_message(reason);
        self.last_error = Some(sanitized);

        match eff {
            CircuitState::HalfOpen | CircuitState::Open => {
                self.state = CircuitState::Open;
                self.consecutive_failures = self
                    .consecutive_failures
                    .saturating_add(1)
                    .max(cfg.failure_threshold);
                self.opened_at_ms = Some(now_ms);
                self.probe_in_flight = false;
            }
            CircuitState::Closed => {
                let window_ms = duration_to_ms(cfg.failure_window);
                let window_expired = self
                    .window_started_ms
                    .is_none_or(|start| now_ms.saturating_sub(start) > window_ms);
                if window_expired {
                    self.window_started_ms = Some(now_ms);
                    self.consecutive_failures = 1;
                } else {
                    self.consecutive_failures = self.consecutive_failures.saturating_add(1);
                }

                if self.consecutive_failures >= cfg.failure_threshold {
                    self.state = CircuitState::Open;
                    self.opened_at_ms = Some(now_ms);
                    self.probe_in_flight = false;
                }
            }
        }
    }

    fn on_force_open(&mut self, now_ms: i64, cfg: CircuitBreakerConfig) {
        self.state = CircuitState::Open;
        self.consecutive_failures = self.consecutive_failures.max(cfg.failure_threshold);
        self.opened_at_ms = Some(now_ms);
        self.probe_in_flight = false;
        self.last_error = Some("forced open by admin".to_owned());
    }

    fn to_status(
        &self,
        provider_id: &str,
        now_ms: i64,
        cfg: CircuitBreakerConfig,
    ) -> CircuitBreakerStatus {
        let opened_at = self.opened_at_ms.and_then(|ms| {
            OffsetDateTime::from_unix_timestamp_nanos(i128::from(ms) * 1_000_000).ok()
        });
        CircuitBreakerStatus {
            provider_id: provider_id.to_owned(),
            state: self.effective_state(now_ms, cfg),
            consecutive_failures: self.consecutive_failures,
            opened_at,
            last_error: self.last_error.clone(),
        }
    }
}

/// Registry tracking per-PoP circuit breakers using Valkey with an in-memory fallback.
#[derive(Clone)]
pub struct CircuitBreakerRegistry {
    config: CircuitBreakerConfig,
    key_prefix: String,
    valkey: Option<ConnectionManager>,
    valkey_lock: Arc<AsyncMutex<()>>,
    memory: Arc<Mutex<HashMap<String, CircuitRecord>>>,
}

impl fmt::Debug for CircuitBreakerRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CircuitBreakerRegistry")
            .field("config", &self.config)
            .field("key_prefix", &self.key_prefix)
            .field("valkey_enabled", &self.valkey.is_some())
            .finish()
    }
}

impl CircuitBreakerRegistry {
    /// Creates an in-memory circuit breaker registry using default thresholds.
    #[must_use]
    pub fn in_memory() -> Self {
        Self::new(None, CircuitBreakerConfig::default())
    }

    /// Creates a circuit breaker registry with an optional Valkey [`ConnectionManager`] and custom config.
    #[must_use]
    pub fn new(valkey: Option<ConnectionManager>, config: CircuitBreakerConfig) -> Self {
        Self {
            config,
            key_prefix: "aegis:cb".to_owned(),
            valkey,
            valkey_lock: Arc::new(AsyncMutex::new(())),
            memory: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Connects to Valkey at `valkey_url` and creates a Valkey-backed registry.
    pub async fn from_valkey_url(valkey_url: &str) -> Result<Self, PaymentServiceError> {
        Self::from_valkey_url_with_config(valkey_url, CircuitBreakerConfig::default()).await
    }

    /// Connects to Valkey at `valkey_url` using a custom [`CircuitBreakerConfig`].
    pub async fn from_valkey_url_with_config(
        valkey_url: &str,
        config: CircuitBreakerConfig,
    ) -> Result<Self, PaymentServiceError> {
        let client = redis::Client::open(valkey_url).map_err(|err| {
            PaymentServiceError::Configuration(format!("invalid Valkey URL: {err}"))
        })?;
        let manager = ConnectionManager::new(client).await.map_err(|err| {
            PaymentServiceError::Configuration(format!("failed to connect to Valkey: {err}"))
        })?;
        Ok(Self::new(Some(manager), config))
    }

    /// Overrides the Valkey key prefix (useful for isolating parallel integration tests).
    #[must_use]
    pub fn with_key_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.key_prefix = prefix.into();
        self
    }

    /// Returns `true` if `provider_id` appears eligible to receive a request without consuming a `HALF_OPEN` probe slot.
    pub async fn is_candidate_available(&self, provider_id: &str) -> bool {
        let now_ms = current_time_ms();
        let record = self.read_record(provider_id).await;
        match record.effective_state(now_ms, self.config) {
            CircuitState::Closed => true,
            CircuitState::Open => false,
            CircuitState::HalfOpen => !record.probe_in_flight,
        }
    }

    /// Checks whether a request to `provider_id` should be permitted right now.
    ///
    /// Transitions `OPEN` -> `HALF_OPEN` when `open_duration` has elapsed and admits 1 probe.
    pub async fn allow_request(&self, provider_id: &str) -> bool {
        let now_ms = current_time_ms();
        let cfg = self.config;
        self.mutate_record(provider_id, |record| record.try_acquire_permit(now_ms, cfg))
            .await
    }

    /// Records a definitive non-transport outcome (authorized, captured, declined, 3DS) and closes the circuit.
    pub async fn record_success(&self, provider_id: &str) {
        self.mutate_record(provider_id, |record| {
            record.on_success();
        })
        .await;
    }

    /// Records an ambiguous timeout or transport failure (`5xx`, TCP reset, read timeout).
    pub async fn record_timeout_failure(&self, provider_id: &str, reason: &str) {
        let now_ms = current_time_ms();
        let cfg = self.config;
        let previous_and_next = self
            .mutate_record(provider_id, |record| {
                let prev = record.effective_state(now_ms, cfg);
                record.on_timeout_failure(reason, now_ms, cfg);
                (prev, record.state, record.consecutive_failures)
            })
            .await;

        if previous_and_next.0 != CircuitState::Open && previous_and_next.1 == CircuitState::Open {
            tracing::warn!(
                provider_id = %provider_id,
                consecutive_failures = previous_and_next.2,
                "circuit breaker tripped OPEN for upstream PoP"
            );
        }
    }

    /// Returns the current circuit breaker status for a single `provider_id`.
    pub async fn status(&self, provider_id: &str) -> CircuitBreakerStatus {
        let now_ms = current_time_ms();
        let record = self.read_record(provider_id).await;
        record.to_status(provider_id, now_ms, self.config)
    }

    /// Returns the current circuit breaker status for all specified `provider_ids`.
    pub async fn status_all(&self, provider_ids: &[String]) -> Vec<CircuitBreakerStatus> {
        let mut out = Vec::with_capacity(provider_ids.len());
        for provider_id in provider_ids {
            out.push(self.status(provider_id).await);
        }
        out
    }

    /// Manually resets `provider_id` back to `CLOSED` with zero consecutive failures (Admin action).
    pub async fn reset(&self, provider_id: &str) -> CircuitBreakerStatus {
        let now_ms = current_time_ms();
        let cfg = self.config;
        self.mutate_record(provider_id, |record| {
            record.on_success();
            record.to_status(provider_id, now_ms, cfg)
        })
        .await
    }

    /// Manually forces `provider_id` into `OPEN` state (Admin action).
    pub async fn force_open(&self, provider_id: &str) -> CircuitBreakerStatus {
        let now_ms = current_time_ms();
        let cfg = self.config;
        self.mutate_record(provider_id, |record| {
            record.on_force_open(now_ms, cfg);
            record.to_status(provider_id, now_ms, cfg)
        })
        .await
    }

    fn valkey_key(&self, provider_id: &str) -> String {
        format!("{}:{provider_id}", self.key_prefix)
    }

    async fn read_record(&self, provider_id: &str) -> CircuitRecord {
        if let Some(conn) = &self.valkey {
            let mut conn = conn.clone();
            let key = self.valkey_key(provider_id);
            match conn.get::<_, Option<String>>(&key).await {
                Ok(Some(raw)) => match serde_json::from_str::<CircuitRecord>(&raw) {
                    Ok(record) => return record,
                    Err(err) => {
                        tracing::warn!(
                            provider_id = %provider_id,
                            error = %err,
                            "corrupt circuit breaker state in Valkey; falling back to memory"
                        );
                    }
                },
                Ok(None) => return CircuitRecord::default(),
                Err(err) => {
                    tracing::warn!(
                        provider_id = %provider_id,
                        error = %err,
                        "Valkey read failed for circuit breaker; falling back to memory"
                    );
                }
            }
        }

        match self.memory.lock() {
            Ok(guard) => guard.get(provider_id).cloned().unwrap_or_default(),
            Err(poisoned) => poisoned
                .into_inner()
                .get(provider_id)
                .cloned()
                .unwrap_or_default(),
        }
    }

    async fn mutate_record<F, R>(&self, provider_id: &str, mutator: F) -> R
    where
        F: FnOnce(&mut CircuitRecord) -> R,
    {
        if let Some(conn) = &self.valkey {
            let _guard = self.valkey_lock.lock().await;
            let mut conn = conn.clone();
            let key = self.valkey_key(provider_id);

            let mut record = match conn.get::<_, Option<String>>(&key).await {
                Ok(Some(raw)) => serde_json::from_str::<CircuitRecord>(&raw)
                    .unwrap_or_else(|_| self.read_memory_record(provider_id)),
                Ok(None) => CircuitRecord::default(),
                Err(err) => {
                    tracing::warn!(
                        provider_id = %provider_id,
                        error = %err,
                        "Valkey read failed during circuit breaker mutation; using memory fallback"
                    );
                    let mut mem = self.read_memory_record(provider_id);
                    let result = mutator(&mut mem);
                    self.write_memory_record(provider_id, mem);
                    return result;
                }
            };

            let result = mutator(&mut record);
            self.write_memory_record(provider_id, record.clone());

            if let Ok(serialized) = serde_json::to_string(&record)
                && let Err(err) = conn
                    .set_ex::<_, _, ()>(&key, serialized, VALKEY_KEY_TTL_SECS)
                    .await
            {
                tracing::warn!(
                    provider_id = %provider_id,
                    error = %err,
                    "Valkey write failed during circuit breaker mutation"
                );
            }
            return result;
        }

        match self.memory.lock() {
            Ok(mut guard) => {
                let record = guard.entry(provider_id.to_owned()).or_default();
                mutator(record)
            }
            Err(poisoned) => {
                let mut guard = poisoned.into_inner();
                let record = guard.entry(provider_id.to_owned()).or_default();
                mutator(record)
            }
        }
    }

    fn read_memory_record(&self, provider_id: &str) -> CircuitRecord {
        match self.memory.lock() {
            Ok(guard) => guard.get(provider_id).cloned().unwrap_or_default(),
            Err(poisoned) => poisoned
                .into_inner()
                .get(provider_id)
                .cloned()
                .unwrap_or_default(),
        }
    }

    fn write_memory_record(&self, provider_id: &str, record: CircuitRecord) {
        match self.memory.lock() {
            Ok(mut guard) => {
                guard.insert(provider_id.to_owned(), record);
            }
            Err(poisoned) => {
                poisoned.into_inner().insert(provider_id.to_owned(), record);
            }
        }
    }
}

fn current_time_ms() -> i64 {
    i64::try_from(OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000).unwrap_or(0)
}

fn duration_to_ms(d: Duration) -> i64 {
    i64::try_from(d.as_millis()).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn circuit_breaker_trips_cools_down_and_resets() -> Result<(), Box<dyn std::error::Error>>
    {
        let cfg = CircuitBreakerConfig {
            failure_threshold: 5,
            failure_window: Duration::from_secs(60),
            open_duration: Duration::from_millis(60),
        };
        let registry = CircuitBreakerRegistry::new(None, cfg);

        for idx in 0..4 {
            assert!(registry.allow_request("pop_sim_primary").await);
            registry
                .record_timeout_failure("pop_sim_primary", &format!("timeout {idx}"))
                .await;
            let st = registry.status("pop_sim_primary").await;
            assert_eq!(st.state, CircuitState::Closed);
            assert_eq!(st.consecutive_failures, idx + 1);
        }

        // 5th failure trips OPEN
        registry
            .record_timeout_failure("pop_sim_primary", "timeout 5")
            .await;
        let open_st = registry.status("pop_sim_primary").await;
        assert_eq!(open_st.state, CircuitState::Open);
        assert!(!registry.allow_request("pop_sim_primary").await);

        // Wait for cooldown -> HALF_OPEN allowing exactly 1 probe
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert_eq!(
            registry.status("pop_sim_primary").await.state,
            CircuitState::HalfOpen
        );
        assert!(registry.allow_request("pop_sim_primary").await);
        assert!(!registry.allow_request("pop_sim_primary").await);

        // Failed probe re-opens immediately
        registry
            .record_timeout_failure("pop_sim_primary", "probe failed")
            .await;
        assert_eq!(
            registry.status("pop_sim_primary").await.state,
            CircuitState::Open
        );

        // Admin reset closes cleanly
        let reset_st = registry.reset("pop_sim_primary").await;
        assert_eq!(reset_st.state, CircuitState::Closed);
        assert_eq!(reset_st.consecutive_failures, 0);
        assert!(registry.allow_request("pop_sim_primary").await);

        // Admin force_open opens immediately
        let forced = registry.force_open("pop_sim_primary").await;
        assert_eq!(forced.state, CircuitState::Open);
        assert!(!registry.allow_request("pop_sim_primary").await);

        let all = registry
            .status_all(&["pop_sim_primary".to_owned(), "pop_sim_backup".to_owned()])
            .await;
        assert_eq!(all.len(), 2);
        let _ = all.first().ok_or("missing first status")?;
        Ok(())
    }
}
