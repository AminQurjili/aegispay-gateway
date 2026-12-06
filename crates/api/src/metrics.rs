//! Prometheus metrics recorder initialization and HTTP telemetry helpers.

use std::sync::OnceLock;
use std::time::Duration;

use axum::{
    extract::State,
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use metrics_exporter_prometheus::{PrometheusBuilder, PrometheusHandle};

use crate::AppState;

static GLOBAL_PROMETHEUS_HANDLE: OnceLock<PrometheusHandle> = OnceLock::new();

/// Installs (or returns the already-installed) process-wide Prometheus metrics recorder.
#[must_use]
pub fn install_metrics_recorder() -> PrometheusHandle {
    GLOBAL_PROMETHEUS_HANDLE
        .get_or_init(|| {
            if let Ok(handle) = PrometheusBuilder::new().install_recorder() {
                return handle;
            }
            PrometheusBuilder::new().build_recorder().handle()
        })
        .clone()
}

/// Records an observed HTTP request count and duration in Prometheus metrics.
pub fn record_http_request(method: &str, path_group: &str, status: u16, elapsed: Duration) {
    let status_label = status.to_string();
    metrics::counter!(
        "aegis_http_requests_total",
        "method" => method.to_owned(),
        "route" => path_group.to_owned(),
        "status" => status_label.clone()
    )
    .increment(1);

    metrics::histogram!(
        "aegis_http_request_duration_seconds",
        "method" => method.to_owned(),
        "route" => path_group.to_owned(),
        "status" => status_label
    )
    .record(elapsed.as_secs_f64());
}

/// Normalizes dynamic UUID path segments into stable Prometheus route labels to prevent cardinality explosion.
#[must_use]
pub fn normalize_route_label(path: &str) -> String {
    let mut segments = Vec::new();
    for seg in path.split('/') {
        if seg.is_empty() {
            continue;
        }
        if uuid::Uuid::try_parse(seg).is_ok() {
            segments.push("{id}");
        } else {
            segments.push(seg);
        }
    }
    if segments.is_empty() {
        "/".to_owned()
    } else {
        format!("/{}", segments.join("/"))
    }
}

/// `GET /metrics` — renders Prometheus exposition format metrics.
#[utoipa::path(
    get,
    path = "/metrics",
    tag = "Ops",
    responses(
        (status = 200, description = "Prometheus metrics exposition text", content_type = "text/plain")
    )
)]
pub async fn metrics_handler(State(state): State<AppState>) -> Response {
    let body = state.metrics_handle.render();
    let mut resp = (StatusCode::OK, body).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; version=0.0.4; charset=utf-8"),
    );
    resp
}
