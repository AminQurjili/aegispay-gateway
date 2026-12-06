//! Standalone `pop-simulator` HTTP server binary with `--healthcheck` support.

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::process::ExitCode;
use std::time::Duration;

use tokio::net::TcpListener;
use tracing_subscriber::EnvFilter;
use url::Url;

use connector_kit::DirectHttpClient;
use pop_simulator::{SimulatorState, router};

#[tokio::main]
async fn main() -> ExitCode {
    let port: u16 = std::env::var("POP_SIM_PORT")
        .ok()
        .and_then(|raw| raw.parse::<u16>().ok())
        .unwrap_or(8090);

    if std::env::args().any(|arg| arg == "--healthcheck") {
        return run_healthcheck(port).await;
    }

    init_tracing();

    let state = SimulatorState::from_env();
    let app = router(state);
    let addr = SocketAddr::from(([0, 0, 0, 0], port));

    let listener = match TcpListener::bind(addr).await {
        Ok(listener) => listener,
        Err(err) => {
            tracing::error!(error = %err, addr = %addr, "failed to bind pop-simulator listener");
            return ExitCode::FAILURE;
        }
    };

    tracing::info!(addr = %addr, "pop-simulator listening");

    if let Err(err) = axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
    {
        tracing::error!(error = %err, "pop-simulator server exited with error");
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}

async fn run_healthcheck(port: u16) -> ExitCode {
    let Ok(client) = DirectHttpClient::with_timeout(Duration::from_secs(2)) else {
        return ExitCode::FAILURE;
    };
    let Ok(url) = Url::parse(&format!("http://127.0.0.1:{port}/healthz")) else {
        return ExitCode::FAILURE;
    };
    match client.get(&url, BTreeMap::new()).await {
        Ok(resp) if (200..300).contains(&resp.status) => ExitCode::SUCCESS,
        _ => ExitCode::FAILURE,
    }
}

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .try_init();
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
            let _ = sigterm.recv().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
}
