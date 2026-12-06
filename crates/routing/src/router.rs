//! Rules-based PoP connector registry and circuit-breaker-aware router.

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;

use connector_kit::VaultForwardClient;
use domain::connector::ProcessorConnector;
use domain::money::Currency;
use domain::secrets::Redacted;
use pop_simulator::PopSimulatorConnector;
use pop_stripe_adapter::StripeAdapterConnector;
use sqlx::PgPool;
use storage::pops::PopConfigRow;
use url::Url;

use crate::circuit_breaker::CircuitBreakerRegistry;
use crate::error::PaymentServiceError;

/// Optional configuration for registering the external Stripe PoP adapter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StripeConnectorConfig {
    /// Stripe API base URL (e.g. `https://api.stripe.com` or WireMock URL).
    pub base_url: Url,
    /// Stripe secret API key (`sk_test_...`).
    pub api_key: Redacted<String>,
}

/// Registry mapping stable `provider_id` strings to live [`ProcessorConnector`] instances.
#[derive(Clone, Default)]
pub struct PopRegistry {
    connectors: HashMap<String, Arc<dyn ProcessorConnector>>,
}

impl fmt::Debug for PopRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut ids: Vec<&str> = self.connectors.keys().map(String::as_str).collect();
        ids.sort_unstable();
        f.debug_struct("PopRegistry")
            .field("provider_ids", &ids)
            .finish()
    }
}

impl PopRegistry {
    /// Creates an empty [`PopRegistry`].
    #[must_use]
    pub fn new() -> Self {
        Self {
            connectors: HashMap::new(),
        }
    }

    /// Registers or replaces a [`ProcessorConnector`] keyed by its `provider_id()`.
    pub fn register(&mut self, connector: Arc<dyn ProcessorConnector>) {
        self.connectors
            .insert(connector.provider_id().to_owned(), connector);
    }

    /// Builds the standard Phase 1 registry with `pop_sim_primary`, `pop_sim_backup`, and optional `pop_stripe`.
    pub fn from_standard_pops(
        vault_client: VaultForwardClient,
        pop_sim_url: Url,
        stripe: Option<StripeConnectorConfig>,
    ) -> Result<Self, PaymentServiceError> {
        let mut registry = Self::new();

        let primary = PopSimulatorConnector::primary(pop_sim_url.clone(), vault_client.clone())?;
        let backup = PopSimulatorConnector::backup(pop_sim_url, vault_client.clone())?;
        registry.register(Arc::new(primary));
        registry.register(Arc::new(backup));

        if let Some(stripe_cfg) = stripe {
            let stripe_connector = StripeAdapterConnector::new(
                stripe_cfg.base_url,
                stripe_cfg.api_key.into_inner(),
                vault_client,
            )?;
            registry.register(Arc::new(stripe_connector));
        }

        Ok(registry)
    }

    /// Looks up a connector by `provider_id`.
    #[must_use]
    pub fn get(&self, provider_id: &str) -> Option<Arc<dyn ProcessorConnector>> {
        self.connectors.get(provider_id).cloned()
    }

    /// Returns all registered provider identifiers sorted alphabetically.
    #[must_use]
    pub fn provider_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.connectors.keys().cloned().collect();
        ids.sort_unstable();
        ids
    }
}

/// Candidate PoP selected by [`PoPRouter`] pairing database routing/cost config with its connector.
#[derive(Clone)]
pub struct SelectedPop {
    /// Persisted PoP configuration and cost schedule.
    pub config: PopConfigRow,
    /// Executable processor connector implementation.
    pub connector: Arc<dyn ProcessorConnector>,
}

impl fmt::Debug for SelectedPop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SelectedPop")
            .field("provider_id", &self.config.provider_id)
            .field("priority", &self.config.priority)
            .field("enabled", &self.config.enabled)
            .finish()
    }
}

/// Rules-based PoP router combining PostgreSQL `pop_configs` with Valkey circuit breakers.
#[derive(Debug, Clone)]
pub struct PoPRouter {
    pool: PgPool,
    registry: Arc<PopRegistry>,
    circuit_breakers: Arc<CircuitBreakerRegistry>,
}

impl PoPRouter {
    /// Constructs a new [`PoPRouter`].
    #[must_use]
    pub const fn new(
        pool: PgPool,
        registry: Arc<PopRegistry>,
        circuit_breakers: Arc<CircuitBreakerRegistry>,
    ) -> Self {
        Self {
            pool,
            registry,
            circuit_breakers,
        }
    }

    /// Borrows the underlying [`PopRegistry`].
    #[must_use]
    pub const fn registry(&self) -> &Arc<PopRegistry> {
        &self.registry
    }

    /// Borrows the underlying [`CircuitBreakerRegistry`].
    #[must_use]
    pub const fn circuit_breakers(&self) -> &Arc<CircuitBreakerRegistry> {
        &self.circuit_breakers
    }

    /// Looks up a registered connector by `provider_id`, returning `ConnectorUnavailable` if missing.
    pub fn connector_for(
        &self,
        provider_id: &str,
    ) -> Result<Arc<dyn ProcessorConnector>, PaymentServiceError> {
        self.registry
            .get(provider_id)
            .ok_or_else(|| PaymentServiceError::ConnectorUnavailable {
                provider_id: provider_id.to_owned(),
                reason: "connector is not registered in PopRegistry".to_owned(),
            })
    }

    /// Loads enabled `pop_configs` for `currency` ordered by ascending `priority`,
    /// filtering out any PoP whose circuit breaker is currently `OPEN` or unready.
    pub async fn select_pops_for_currency(
        &self,
        currency: Currency,
    ) -> Result<Vec<SelectedPop>, PaymentServiceError> {
        let configs = storage::pops::list_enabled_pops_for_currency(&self.pool, currency).await?;
        let mut selected = Vec::with_capacity(configs.len());

        for config in configs {
            let Some(connector) = self.registry.get(&config.provider_id) else {
                tracing::warn!(
                    provider_id = %config.provider_id,
                    currency = %currency,
                    "skipping enabled PoP config with no registered connector"
                );
                continue;
            };

            if !self
                .circuit_breakers
                .is_candidate_available(&config.provider_id)
                .await
            {
                tracing::info!(
                    provider_id = %config.provider_id,
                    currency = %currency,
                    "skipping PoP due to open circuit breaker"
                );
                continue;
            }

            selected.push(SelectedPop { config, connector });
        }

        Ok(selected)
    }

    /// Acquires an execution permit for `provider_id` immediately prior to network dispatch.
    pub async fn acquire_permit(&self, provider_id: &str) -> bool {
        self.circuit_breakers.allow_request(provider_id).await
    }
}
