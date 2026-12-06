//! Standalone binary entrypoint for the `vault-proxy` service.

use std::io::IsTerminal;
use std::process::ExitCode;
use std::time::Duration;

use tracing_subscriber::{EnvFilter, fmt, layer::SubscriberExt, util::SubscriberInitExt};
use vault_proxy::routes::{AppState, VaultConfig, build_router};

#[tokio::main]
async fn main() -> ExitCode {
    let port = parse_port();

    if std::env::args().any(|arg| arg == "--healthcheck") {
        return run_healthcheck(port).await;
    }

    init_tracing();

    let config = match VaultConfig::from_env() {
        Ok(cfg) => cfg,
        Err(err) => {
            tracing::error!(error = %err, "vault-proxy configuration error");
            return ExitCode::FAILURE;
        }
    };

    let web_origin = config.web_origin.clone();
    let state = match AppState::from_config(&config) {
        Ok(state) => state,
        Err(err) => {
            tracing::error!(error = %err, "vault-proxy state initialization failed");
            return ExitCode::FAILURE;
        }
    };

    let router = match build_router(state, web_origin.as_deref()) {
        Ok(router) => router,
        Err(err) => {
            tracing::error!(error = %err, "vault-proxy router initialization failed");
            return ExitCode::FAILURE;
        }
    };

    let bind_addr = format!("0.0.0.0:{port}");
    let listener = match tokio::net::TcpListener::bind(&bind_addr).await {
        Ok(listener) => listener,
        Err(err) => {
            tracing::error!(bind_addr = %bind_addr, error = %err, "failed to bind TCP listener");
            return ExitCode::FAILURE;
        }
    };

    tracing::info!(bind_addr = %bind_addr, "vault-proxy listening");

    if let Err(err) = axum::serve(listener, router)
        .with_graceful_shutdown(shutdown_signal())
        .await
    {
        tracing::error!(error = %err, "vault-proxy server exited with error");
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}

fn parse_port() -> u16 {
    std::env::var("VAULT_PROXY_PORT")
        .ok()
        .and_then(|raw| raw.trim().parse::<u16>().ok())
        .unwrap_or(8081)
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
        .unwrap_or_else(|_| EnvFilter::new("vault_proxy=info,tower_http=info"));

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
