//! Standalone binary entrypoint for the AegisPay Core REST API server.

use std::io::IsTerminal;
use std::net::SocketAddr;
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use api::metrics::install_metrics_recorder;
use api::{ApiConfig, AppState, build_router};
use connector_kit::VaultForwardClient;
use domain::secrets::Redacted;
use redis::aio::ConnectionManager;
use routing::{
    CircuitBreakerConfig, CircuitBreakerRegistry, PoPRouter, PopRegistry, StripeConnectorConfig,
};
use tracing_subscriber::{EnvFilter, fmt, layer::SubscriberExt, util::SubscriberInitExt};
use url::Url;

#[tokio::main]
async fn main() -> ExitCode {
    let port = parse_port();

    if std::env::args().any(|arg| arg == "--healthcheck") {
        return run_healthcheck(port).await;
    }

    init_tracing();

    if std::env::args().any(|arg| arg == "--migrate") {
        return run_migrations().await;
    }

    let config = match ApiConfig::from_env() {
        Ok(cfg) => cfg,
        Err(err) => {
            tracing::error!(error = %err, "api configuration error");
            return ExitCode::FAILURE;
        }
    };

    let database_url = match std::env::var("DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => url,
        _ => {
            tracing::error!("DATABASE_URL environment variable is required");
            return ExitCode::FAILURE;
        }
    };

    let max_connections = parse_db_max_connections();
    let pool = match storage::create_pg_pool(&database_url, max_connections).await {
        Ok(pool) => pool,
        Err(err) => {
            tracing::error!(error = %err, "failed to connect to PostgreSQL");
            return ExitCode::FAILURE;
        }
    };

    let valkey_manager = connect_valkey().await;
    let circuit_breakers = Arc::new(CircuitBreakerRegistry::new(
        valkey_manager.clone(),
        CircuitBreakerConfig::default(),
    ));

    let vault_service_token = match std::env::var("VAULT_SERVICE_TOKEN") {
        Ok(tok) if !tok.trim().is_empty() => tok,
        _ => {
            tracing::error!("VAULT_SERVICE_TOKEN environment variable is required");
            return ExitCode::FAILURE;
        }
    };

    let vault_client =
        match VaultForwardClient::new(config.vault_proxy_url.clone(), vault_service_token) {
            Ok(client) => client,
            Err(err) => {
                tracing::error!(error = %err, "failed to initialize VaultForwardClient");
                return ExitCode::FAILURE;
            }
        };

    let stripe_cfg = load_optional_stripe_config();
    let pop_registry =
        match PopRegistry::from_standard_pops(vault_client, config.pop_sim_url.clone(), stripe_cfg)
        {
            Ok(reg) => Arc::new(reg),
            Err(err) => {
                tracing::error!(error = %err, "failed to initialize PopRegistry");
                return ExitCode::FAILURE;
            }
        };

    let router = PoPRouter::new(pool.clone(), pop_registry, Arc::clone(&circuit_breakers));
    let metrics_handle = install_metrics_recorder();

    let state = match AppState::new(
        pool,
        router,
        circuit_breakers,
        valkey_manager,
        &config,
        metrics_handle,
    ) {
        Ok(state) => state,
        Err(err) => {
            tracing::error!(error = %err, "failed to initialize AppState");
            return ExitCode::FAILURE;
        }
    };

    let app = build_router(state);
    let bind_addr = format!("0.0.0.0:{}", config.port);
    let listener = match tokio::net::TcpListener::bind(&bind_addr).await {
        Ok(listener) => listener,
        Err(err) => {
            tracing::error!(bind_addr = %bind_addr, error = %err, "failed to bind TCP listener");
            return ExitCode::FAILURE;
        }
    };

    tracing::info!(bind_addr = %bind_addr, "aegispay api listening");

    if let Err(err) = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await
    {
        tracing::error!(error = %err, "api server exited with error");
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}

fn parse_port() -> u16 {
    std::env::var("API_PORT")
        .ok()
        .and_then(|raw| raw.trim().parse::<u16>().ok())
        .unwrap_or(8080)
}

fn parse_db_max_connections() -> u32 {
    std::env::var("API_DB_MAX_CONNECTIONS")
        .ok()
        .and_then(|raw| raw.trim().parse::<u32>().ok())
        .unwrap_or(32)
        .clamp(1, 200)
}

async fn run_migrations() -> ExitCode {
    let database_url = match std::env::var("DATABASE_URL") {
        Ok(url) if !url.trim().is_empty() => url,
        _ => {
            tracing::error!("DATABASE_URL environment variable is required for --migrate");
            return ExitCode::FAILURE;
        }
    };

    let pool = match storage::create_pg_pool(&database_url, 4).await {
        Ok(pool) => pool,
        Err(err) => {
            tracing::error!(error = %err, "failed to connect to PostgreSQL for migrations");
            return ExitCode::FAILURE;
        }
    };

    let migrations_path = if Path::new("/app/migrations").exists() {
        Path::new("/app/migrations")
    } else {
        Path::new("./migrations")
    };

    let migrator = match sqlx::migrate::Migrator::new(migrations_path).await {
        Ok(m) => m,
        Err(err) => {
            tracing::error!(
                path = %migrations_path.display(),
                error = %err,
                "failed to load SQL migrations"
            );
            return ExitCode::FAILURE;
        }
    };

    if let Err(err) = migrator.run(&pool).await {
        tracing::error!(error = %err, "database migration failed");
        return ExitCode::FAILURE;
    }

    tracing::info!(
        path = %migrations_path.display(),
        "database migrations completed successfully"
    );
    ExitCode::SUCCESS
}

async fn connect_valkey() -> Option<ConnectionManager> {
    let Ok(valkey_url) = std::env::var("VALKEY_URL") else {
        tracing::warn!("VALKEY_URL not set; using in-memory circuit breakers and rate limiter");
        return None;
    };
    let trimmed = valkey_url.trim();
    if trimmed.is_empty() {
        return None;
    }
    let client = match redis::Client::open(trimmed) {
        Ok(c) => c,
        Err(err) => {
            tracing::warn!(error = %err, "invalid VALKEY_URL; using in-memory fallback");
            return None;
        }
    };
    match ConnectionManager::new(client).await {
        Ok(mgr) => Some(mgr),
        Err(err) => {
            tracing::warn!(error = %err, "failed to connect to Valkey; using in-memory fallback");
            None
        }
    }
}

fn load_optional_stripe_config() -> Option<StripeConnectorConfig> {
    let api_key = std::env::var("STRIPE_SECRET_KEY")
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())?;
    let base_raw =
        std::env::var("STRIPE_BASE_URL").unwrap_or_else(|_| "https://api.stripe.com".to_owned());
    let base_url = match Url::parse(base_raw.trim()) {
        Ok(u) => u,
        Err(err) => {
            tracing::warn!(error = %err, "invalid STRIPE_BASE_URL; skipping Stripe adapter");
            return None;
        }
    };
    Some(StripeConnectorConfig {
        base_url,
        api_key: Redacted::new(api_key),
    })
}

async fn run_healthcheck(port: u16) -> ExitCode {
    let Ok(client) = reqwest::Client::builder()
        .timeout(Duration::from_secs(2))
        .build()
    else {
        return ExitCode::FAILURE;
    };

    let url = format!("http://127.0.0.1:{port}/healthz");
    match client.get(&url).send().await {
        Ok(resp) if resp.status().is_success() => ExitCode::SUCCESS,
        _ => ExitCode::FAILURE,
    }
}

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("api=info,routing=info,tower_http=info"));

    let registry = tracing_subscriber::registry().with(filter);
    if std::io::stdout().is_terminal() {
        registry.with(fmt::layer().compact()).init();
    } else {
        registry.with(fmt::layer().json()).init();
    }
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sigterm) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sigterm.recv().await;
        } else {
            std::future::pending::<()>().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
}
