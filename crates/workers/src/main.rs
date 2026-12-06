//! Independent AegisPay background workers binary serving `/healthz` on port `8082`.

use std::io::IsTerminal;
use std::net::SocketAddr;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::get;
use axum::{Json, Router};
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::time::MissedTickBehavior;
use tracing_subscriber::{EnvFilter, fmt, layer::SubscriberExt, util::SubscriberInitExt};
use url::Url;

use connector_kit::VaultForwardClient;
use routing::{
    CircuitBreakerConfig, CircuitBreakerRegistry, PaymentService, PoPRouter, PopRegistry,
};
use workers::{
    WorkerError, build_webhook_http_client, run_ledger_integrity_check, run_reconciler_tick,
    run_webhook_tick,
};

const DEFAULT_WORKERS_PORT: u16 = 8082;
const WEBHOOK_POLL_INTERVAL: Duration = Duration::from_millis(500);
const RECONCILER_POLL_INTERVAL: Duration = Duration::from_secs(2);
const LEDGER_MONITOR_INTERVAL: Duration = Duration::from_secs(60);
const DEFAULT_RECON_MIN_AGE_SECONDS: i64 = 5;

#[derive(Debug, Clone)]
struct HealthState {
    ledger_healthy: Arc<AtomicBool>,
}

#[tokio::main]
async fn main() -> ExitCode {
    let port = parse_workers_port();

    if std::env::args().any(|arg| arg == "--healthcheck") {
        return run_healthcheck(port).await;
    }

    init_tracing();

    if let Err(err) = run_worker_service(port).await {
        tracing::error!(error = %err, "workers service exited with error");
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}

async fn run_worker_service(port: u16) -> Result<(), WorkerError> {
    let database_url = std::env::var("DATABASE_URL")
        .map_err(|_| WorkerError::Config("DATABASE_URL must be set".to_owned()))?;
    let valkey_url =
        std::env::var("VALKEY_URL").unwrap_or_else(|_| "redis://localhost:6379".to_owned());
    let vault_proxy_url_raw =
        std::env::var("VAULT_PROXY_URL").unwrap_or_else(|_| "http://localhost:8081".to_owned());
    let vault_service_token = std::env::var("VAULT_SERVICE_TOKEN")
        .map_err(|_| WorkerError::Config("VAULT_SERVICE_TOKEN must be set".to_owned()))?;
    let pop_sim_url_raw =
        std::env::var("POP_SIM_URL").unwrap_or_else(|_| "http://localhost:8090".to_owned());
    let allow_local_webhooks = parse_bool_env("ALLOW_LOCAL_WEBHOOKS", false);
    let recon_min_age_seconds =
        parse_i64_env("RECON_MIN_AGE_SECONDS", DEFAULT_RECON_MIN_AGE_SECONDS);

    let vault_proxy_url = Url::parse(&vault_proxy_url_raw)
        .map_err(|err| WorkerError::Config(format!("invalid VAULT_PROXY_URL: {err}")))?;
    let pop_sim_url = Url::parse(&pop_sim_url_raw)
        .map_err(|err| WorkerError::Config(format!("invalid POP_SIM_URL: {err}")))?;

    let pool = storage::create_pg_pool(&database_url, 16).await?;
    let vault_client = VaultForwardClient::new(vault_proxy_url, vault_service_token)?;
    let pop_registry = Arc::new(PopRegistry::from_standard_pops(
        vault_client,
        pop_sim_url,
        None,
    )?);

    let circuit_breakers = match CircuitBreakerRegistry::from_valkey_url(&valkey_url).await {
        Ok(reg) => Arc::new(reg),
        Err(err) => {
            tracing::warn!(
                error = %err,
                "Valkey circuit breaker unavailable at startup; using in-memory fallback"
            );
            Arc::new(CircuitBreakerRegistry::new(
                None,
                CircuitBreakerConfig::default(),
            ))
        }
    };

    let router = PoPRouter::new(pool.clone(), pop_registry, circuit_breakers);
    let payment_service = Arc::new(PaymentService::new(pool.clone(), router));
    let webhook_http = build_webhook_http_client()?;

    let ledger_healthy = Arc::new(AtomicBool::new(true));
    if let Err(err) = run_ledger_integrity_check(&pool, &ledger_healthy).await {
        tracing::error!(error = %err, "initial ledger integrity check failed");
    }

    let (shutdown_tx, shutdown_rx) = watch::channel(false);

    let addr = SocketAddr::from(([0, 0, 0, 0], port));
    let listener = TcpListener::bind(addr)
        .await
        .map_err(|err| WorkerError::Config(format!("failed to bind {addr}: {err}")))?;

    let health_app = Router::new()
        .route("/healthz", get(healthz_handler))
        .with_state(HealthState {
            ledger_healthy: Arc::clone(&ledger_healthy),
        });

    tracing::info!(
        addr = %addr,
        allow_local_webhooks = allow_local_webhooks,
        recon_min_age_seconds = recon_min_age_seconds,
        "AegisPay workers service started"
    );

    let webhook_handle = {
        let pool = pool.clone();
        let http = webhook_http.clone();
        let mut rx = shutdown_rx.clone();
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(WEBHOOK_POLL_INTERVAL);
            ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    biased;
                    _ = wait_for_shutdown(&mut rx) => break,
                    _ = ticker.tick() => {
                        if let Err(err) = run_webhook_tick(&pool, &http, allow_local_webhooks).await {
                            tracing::error!(error = %err, "webhook dispatcher tick failed");
                        }
                    }
                }
            }
            tracing::info!("webhook dispatcher loop stopped");
        })
    };

    let recon_handle = {
        let service = Arc::clone(&payment_service);
        let mut rx = shutdown_rx.clone();
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(RECONCILER_POLL_INTERVAL);
            ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    biased;
                    _ = wait_for_shutdown(&mut rx) => break,
                    _ = ticker.tick() => {
                        if let Err(err) = run_reconciler_tick(&service, recon_min_age_seconds).await {
                            tracing::error!(error = %err, "reconciler tick failed");
                        }
                    }
                }
            }
            tracing::info!("timeout reconciler loop stopped");
        })
    };

    let ledger_handle = {
        let pool = pool.clone();
        let flag = Arc::clone(&ledger_healthy);
        let mut rx = shutdown_rx.clone();
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(LEDGER_MONITOR_INTERVAL);
            ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
            // Skip immediate first tick since we already ran the initial check before spawning.
            ticker.tick().await;
            loop {
                tokio::select! {
                    biased;
                    _ = wait_for_shutdown(&mut rx) => break,
                    _ = ticker.tick() => {
                        if let Err(err) = run_ledger_integrity_check(&pool, &flag).await {
                            tracing::error!(error = %err, "ledger integrity monitor tick failed");
                        }
                    }
                }
            }
            tracing::info!("ledger integrity monitor loop stopped");
        })
    };

    let server_result = axum::serve(listener, health_app)
        .with_graceful_shutdown(async move {
            shutdown_signal().await;
            let _ = shutdown_tx.send(true);
        })
        .await;

    let _ = tokio::join!(webhook_handle, recon_handle, ledger_handle);

    if let Err(err) = server_result {
        return Err(WorkerError::Config(format!(
            "health server exited with error: {err}"
        )));
    }

    tracing::info!("AegisPay workers service shut down cleanly");
    Ok(())
}

async fn wait_for_shutdown(rx: &mut watch::Receiver<bool>) {
    if *rx.borrow() {
        return;
    }
    while rx.changed().await.is_ok() {
        if *rx.borrow() {
            return;
        }
    }
}

async fn healthz_handler(State(state): State<HealthState>) -> impl IntoResponse {
    if state.ledger_healthy.load(Ordering::SeqCst) {
        (
            StatusCode::OK,
            Json(serde_json::json!({
                "status": "ok",
                "service": "workers",
                "ledger_healthy": true
            })),
        )
    } else {
        (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(serde_json::json!({
                "status": "degraded",
                "service": "workers",
                "ledger_healthy": false
            })),
        )
    }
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

fn parse_workers_port() -> u16 {
    std::env::var("WORKERS_PORT")
        .ok()
        .and_then(|raw| raw.trim().parse::<u16>().ok())
        .unwrap_or(DEFAULT_WORKERS_PORT)
}

fn parse_bool_env(key: &str, default: bool) -> bool {
    std::env::var(key).map_or(default, |raw| {
        matches!(
            raw.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes"
        )
    })
}

fn parse_i64_env(key: &str, default: i64) -> i64 {
    std::env::var(key)
        .ok()
        .and_then(|raw| raw.trim().parse::<i64>().ok())
        .unwrap_or(default)
}

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("workers=info,routing=info,tower_http=info"));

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
