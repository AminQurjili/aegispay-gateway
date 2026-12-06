//! Ephemeral Postgres proptest ledger fuzzing, concurrency race, and PCI DLP test suite.

use std::fmt::{self, Write as _};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use api::metrics::install_metrics_recorder;
use api::middleware::{RateLimitConfig, RateLimitRule};
use api::{ApiConfig, AppState, DEFAULT_DEMO_MERCHANT_ID, build_router};
use axum::Router;
use connector_kit::VaultForwardClient;
use domain::ids::{ApiKeyId, MerchantId};
use domain::money::Currency;
use domain::secrets::{Redacted, validate_luhn};
use routing::{CircuitBreakerConfig, CircuitBreakerRegistry, PoPRouter, PopRegistry};
use sqlx::{PgPool, Postgres, QueryBuilder};
use storage::auth::{NewApiKey, create_api_key, sha256_bytes};
use storage::merchants::{MerchantStatus, NewMerchant, create_merchant};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Id, Record};
use tracing_subscriber::layer::{Context, Layer};
use url::Url;
use uuid::Uuid;
use vault_proxy::crypto::SecretBuffer;
use vault_proxy::routes::{
    AppState as VaultAppState, VaultConfig, build_router as build_vault_router,
};

pub const TEST_VAULT_SERVICE_TOKEN: &str = "DEV_ONLY_invariants_vault_service_token_2026";
pub const TEST_SESSION_SECRET: &str = "DEV_ONLY_invariants_session_signing_secret_32_bytes_plus";

/// Returns the canonical crate identifier.
#[must_use]
pub const fn crate_name() -> &'static str {
    "invariants-test"
}

/// Isolated ephemeral PostgreSQL database created per test binary and dropped cleanly afterwards.
#[derive(Debug)]
pub struct EphemeralPostgresDb {
    admin_url: String,
    db_name: String,
    pool: PgPool,
}

impl EphemeralPostgresDb {
    /// Creates a unique ephemeral database on the configured PostgreSQL server, runs all
    /// workspace migrations, and seeds standard `pop_configs` rows.
    pub async fn create_and_migrate() -> Result<Self, Box<dyn std::error::Error>> {
        let base_url = std::env::var("DATABASE_URL").unwrap_or_else(|_| {
            "postgres://aegis:DEV_ONLY_aegis_pg_password_2026@localhost:5432/aegispay".to_owned()
        });
        let mut parsed_admin = Url::parse(&base_url)?;
        parsed_admin.set_path("/postgres");
        let admin_url = parsed_admin.to_string();

        let db_name = format!("aegis_inv_{}", Uuid::now_v7().simple());
        if !db_name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        {
            return Err("invalid generated ephemeral database name".into());
        }

        let admin_pool = storage::create_pg_pool(&admin_url, 2).await?;
        let mut create_qb = QueryBuilder::<Postgres>::new("CREATE DATABASE \"");
        create_qb.push(&db_name);
        create_qb.push("\"");
        create_qb.build().execute(&admin_pool).await?;
        admin_pool.close().await;

        let mut parsed_ephemeral = Url::parse(&base_url)?;
        parsed_ephemeral.set_path(&format!("/{db_name}"));
        let ephemeral_url = parsed_ephemeral.to_string();

        let pool = storage::create_pg_pool(&ephemeral_url, 32).await?;
        sqlx::migrate!("../../migrations").run(&pool).await?;
        seed_standard_pops(&pool).await?;

        Ok(Self {
            admin_url,
            db_name,
            pool,
        })
    }

    /// Borrows the [`PgPool`] connected to the ephemeral database.
    #[must_use]
    pub const fn pool(&self) -> &PgPool {
        &self.pool
    }

    /// Closes all pool connections and drops the ephemeral database with `FORCE`.
    pub async fn drop_db(self) -> Result<(), Box<dyn std::error::Error>> {
        self.pool.close().await;
        let admin_pool = storage::create_pg_pool(&self.admin_url, 2).await?;
        let mut drop_qb = QueryBuilder::<Postgres>::new("DROP DATABASE IF EXISTS \"");
        drop_qb.push(&self.db_name);
        drop_qb.push("\" WITH (FORCE)");
        drop_qb.build().execute(&admin_pool).await?;
        admin_pool.close().await;
        Ok(())
    }
}

/// Seeds `pop_sim_primary` and `pop_sim_backup` routing configurations.
pub async fn seed_standard_pops(pool: &PgPool) -> Result<(), Box<dyn std::error::Error>> {
    sqlx::query(
        r#"
        INSERT INTO pop_configs (
            id, provider_id, display_name, priority, supported_currencies, enabled, cost_bps, cost_fixed_minor
        ) VALUES
            (
                md5('seed:pop:pop_sim_primary')::uuid,
                'pop_sim_primary',
                'AegisPay Mock PoP Primary',
                1,
                ARRAY['USD', 'EUR', 'GBP', 'AED', 'KWD', 'JPY']::TEXT[],
                TRUE,
                180,
                10
            ),
            (
                md5('seed:pop:pop_sim_backup')::uuid,
                'pop_sim_backup',
                'AegisPay Mock PoP Backup',
                2,
                ARRAY['USD', 'EUR', 'GBP', 'AED', 'KWD', 'JPY']::TEXT[],
                TRUE,
                195,
                15
            )
        ON CONFLICT (provider_id) DO NOTHING
        "#,
    )
    .execute(pool)
    .await?;

    Ok(())
}

/// Creates a fresh active merchant and active API key in `pool`.
pub async fn create_merchant_with_api_key(
    pool: &PgPool,
    name: &str,
    default_currency: Currency,
    fee_bps: i32,
    fee_fixed_minor: i64,
) -> Result<(MerchantId, String), Box<dyn std::error::Error>> {
    let suffix = Uuid::now_v7();
    let merchant = create_merchant(
        pool,
        &NewMerchant {
            id: None,
            name: name.to_owned(),
            slug: format!("inv-{suffix}"),
            status: MerchantStatus::Active,
            default_currency,
            fee_bps,
            fee_fixed_minor,
            auto_failover_enabled: true,
        },
    )
    .await?;

    let raw_key = format!("sk_test_{}", suffix.simple());
    let prefix: String = raw_key.chars().take(16).collect();
    let hash = sha256_bytes(raw_key.as_bytes());
    let _ = create_api_key(
        pool,
        &NewApiKey {
            id: Some(ApiKeyId::new()),
            merchant_id: merchant.id,
            name: "Invariant Test Key".to_owned(),
            key_prefix: prefix,
            key_hash: Redacted::new(hash.to_vec()),
            scopes: vec!["payments:read".to_owned(), "payments:write".to_owned()],
        },
    )
    .await?;

    Ok((merchant.id, raw_key))
}

/// Spawns an isolated `vault-proxy` server on an ephemeral loopback port.
pub async fn spawn_vault_proxy(
    allowed_egress_hosts: String,
) -> Result<(Url, JoinHandle<()>), Box<dyn std::error::Error>> {
    let vault_cfg = VaultConfig {
        master_key: SecretBuffer::new(
            "DEV_ONLY_0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".to_owned(),
        ),
        fingerprint_key: SecretBuffer::new(
            "DEV_ONLY_fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210".to_owned(),
        ),
        service_token: SecretBuffer::new(TEST_VAULT_SERVICE_TOKEN.to_owned()),
        allowed_egress_hosts,
        web_origin: Some("http://localhost:3000".to_owned()),
        cvv_ttl: Duration::from_secs(300),
    };
    let vault_state = VaultAppState::from_config(&vault_cfg)?;
    let vault_app = build_vault_router(vault_state, Some("http://localhost:3000"))?;
    let vault_listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0))).await?;
    let vault_addr = vault_listener.local_addr()?;
    let vault_url = Url::parse(&format!("http://{vault_addr}"))?;
    let vault_handle = tokio::spawn(async move {
        let _ = axum::serve(vault_listener, vault_app).await;
    });

    Ok((vault_url, vault_handle))
}

/// Builds an in-process Axum `api` router wired to `pool`, `vault_url`, and `pop_sim_url`.
pub fn build_test_api_router(
    pool: PgPool,
    vault_url: Url,
    pop_sim_url: Url,
) -> Result<Router, Box<dyn std::error::Error>> {
    let test_prefix = format!("aegis:inv:{}", Uuid::now_v7());
    let circuit_breakers = Arc::new(
        CircuitBreakerRegistry::new(None, CircuitBreakerConfig::default())
            .with_key_prefix(format!("{test_prefix}:cb")),
    );

    let vault_client = VaultForwardClient::new(vault_url.clone(), TEST_VAULT_SERVICE_TOKEN)?;
    let pop_registry = Arc::new(PopRegistry::from_standard_pops(
        vault_client,
        pop_sim_url.clone(),
        None,
    )?);
    let pop_router = PoPRouter::new(pool.clone(), pop_registry, Arc::clone(&circuit_breakers));

    let config = ApiConfig {
        port: 0,
        web_origin: "http://localhost:3000".to_owned(),
        session_signing_secret: Redacted::new(TEST_SESSION_SECRET.to_owned()),
        cookie_secure: false,
        vault_proxy_url: vault_url,
        pop_sim_url,
        demo_merchant_id: DEFAULT_DEMO_MERCHANT_ID,
        rate_limits: RateLimitConfig {
            key_prefix: format!("{test_prefix}:rl"),
            auth_login: RateLimitRule {
                max_requests: 100,
                window: Duration::from_secs(60),
            },
            sandbox_checkout: RateLimitRule {
                max_requests: 100,
                window: Duration::from_secs(60),
            },
            checkout_confirm: RateLimitRule {
                max_requests: 200,
                window: Duration::from_secs(60),
            },
            merchant_m2m: RateLimitRule {
                max_requests: 500,
                window: Duration::from_secs(1),
            },
        },
    };

    let metrics_handle = install_metrics_recorder();
    let state = AppState::new(
        pool,
        pop_router,
        circuit_breakers,
        None,
        &config,
        metrics_handle,
    )?;
    Ok(build_router(state))
}

/// Scans `text` for any contiguous 13..=19 ASCII digit sequence passing Luhn checksum validation.
#[must_use]
pub fn find_luhn_pans(text: &str) -> Vec<String> {
    let mut matches = Vec::new();
    let mut current = String::new();

    for ch in text.chars() {
        if ch.is_ascii_digit() {
            current.push(ch);
        } else {
            if (13..=19).contains(&current.len()) && validate_luhn(&current) {
                matches.push(current.clone());
            }
            current.clear();
        }
    }
    if (13..=19).contains(&current.len()) && validate_luhn(&current) {
        matches.push(current);
    }

    matches
}

/// Scans `text` for raw PANs, Luhn-valid 13..=19 digit PANs, and raw CVV leak patterns.
#[must_use]
pub fn scan_sensitive_card_leaks(
    text: &str,
    forbidden_pans: &[&str],
    forbidden_cvvs: &[&str],
) -> Vec<String> {
    let mut findings = Vec::new();
    let lower = text.to_ascii_lowercase();

    for pan in forbidden_pans {
        if text.contains(pan) {
            findings.push(format!("exact raw PAN match: {pan}"));
        }
    }

    for luhn_pan in find_luhn_pans(text) {
        findings.push(format!("Luhn-valid 13..=19 digit PAN match: {luhn_pan}"));
    }

    for cvv in forbidden_cvvs {
        let patterns = [
            format!("\"cvv\":\"{cvv}\""),
            format!("\"cvv\": \"{cvv}\""),
            format!("cvv={cvv}"),
            format!("cvv: {cvv}"),
            format!("cvv:{cvv}"),
            format!("\"cvc\":\"{cvv}\""),
            format!("\"cvc\": \"{cvv}\""),
            format!("cvc={cvv}"),
            format!("cvc: {cvv}"),
            format!("cvc:{cvv}"),
        ];
        for pat in patterns {
            if lower.contains(&pat.to_ascii_lowercase()) {
                findings.push(format!("raw CVV pattern match: {pat}"));
            }
        }
    }

    findings
}

#[derive(Default)]
struct FieldVisitor {
    fields: Vec<String>,
}

impl Visit for FieldVisitor {
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        let mut buf = String::new();
        let _ = write!(&mut buf, "{}={value:?}", field.name());
        self.fields.push(buf);
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        self.fields.push(format!("{}={value}", field.name()));
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        self.fields.push(format!("{}={value}", field.name()));
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        self.fields.push(format!("{}={value}", field.name()));
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        self.fields.push(format!("{}={value}", field.name()));
    }
}

/// In-memory `tracing_subscriber` capture layer using `std::sync::Mutex` (never held across `.await`).
#[derive(Clone, Default)]
pub struct LogCaptureLayer {
    lines: Arc<Mutex<Vec<String>>>,
}

impl fmt::Debug for LogCaptureLayer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let count = self.lines.lock().map(|g| g.len()).unwrap_or(0);
        f.debug_struct("LogCaptureLayer")
            .field("captured_lines", &count)
            .finish()
    }
}

impl LogCaptureLayer {
    /// Creates an empty [`LogCaptureLayer`].
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns a cloned snapshot of all captured tracing lines without holding the lock across `.await`.
    pub fn snapshot(&self) -> Result<Vec<String>, Box<dyn std::error::Error>> {
        let guard = self
            .lines
            .lock()
            .map_err(|_| "log capture mutex poisoned")?;
        Ok(guard.clone())
    }

    fn push_line(&self, line: String) {
        if let Ok(mut guard) = self.lines.lock() {
            guard.push(line);
        }
    }
}

impl<S> Layer<S> for LogCaptureLayer
where
    S: tracing::Subscriber + for<'a> tracing_subscriber::registry::LookupSpan<'a>,
{
    fn on_new_span(&self, attrs: &Attributes<'_>, _id: &Id, _ctx: Context<'_, S>) {
        let mut visitor = FieldVisitor::default();
        attrs.record(&mut visitor);
        let meta = attrs.metadata();
        self.push_line(format!(
            "SPAN_NEW target={} name={} {}",
            meta.target(),
            meta.name(),
            visitor.fields.join(" ")
        ));
    }

    fn on_record(&self, _id: &Id, values: &Record<'_>, _ctx: Context<'_, S>) {
        let mut visitor = FieldVisitor::default();
        values.record(&mut visitor);
        if !visitor.fields.is_empty() {
            self.push_line(format!("SPAN_RECORD {}", visitor.fields.join(" ")));
        }
    }

    fn on_event(&self, event: &tracing::Event<'_>, ctx: Context<'_, S>) {
        let mut visitor = FieldVisitor::default();
        event.record(&mut visitor);

        let meta = event.metadata();
        let span_name = ctx
            .lookup_current()
            .map_or_else(String::new, |span| span.name().to_owned());

        self.push_line(format!(
            "EVENT level={} target={} span={} {}",
            meta.level(),
            meta.target(),
            span_name,
            visitor.fields.join(" ")
        ));
    }
}
