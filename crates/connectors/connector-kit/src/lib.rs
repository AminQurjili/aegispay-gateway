//! Hardened shared HTTP transport, PCI vault-proxy forwarding client, timing, and PII redaction helpers.

use std::collections::BTreeMap;
use std::future::Future;
use std::time::{Duration, Instant};

use reqwest::redirect::Policy;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use url::Url;

use domain::connector::{ConnectorError, ConnectorOutcome};
use domain::ids::VaultTokenId;
use domain::secrets::Redacted;

/// Strict TCP/TLS connection timeout applied to all outbound PoP and vault HTTP clients.
pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

/// Strict total request timeout applied to all outbound PoP HTTP calls.
pub const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(12);

/// Internal authentication header sent to `vault-proxy`'s `/vault/v1/proxy/forward` endpoint.
pub const VAULT_SERVICE_TOKEN_HEADER: &str = "X-Vault-Service-Token";

/// Builds a hardened `reqwest::Client` using rustls, strict timeouts, connection pooling, and zero redirects.
///
/// Redirects are explicitly disabled (`Policy::none()`) to prevent SSRF redirect-bounce attacks.
pub fn build_hardened_http_client(timeout: Duration) -> Result<reqwest::Client, ConnectorError> {
    reqwest::Client::builder()
        .connect_timeout(DEFAULT_CONNECT_TIMEOUT)
        .timeout(timeout)
        .redirect(Policy::none())
        .pool_max_idle_per_host(16)
        .user_agent("AegisPay-Connector/1.0")
        .build()
        .map_err(|err| ConnectorError::Configuration(format!("failed to build HTTP client: {err}")))
}

/// Builds a hardened `reqwest::Client` using [`DEFAULT_REQUEST_TIMEOUT`] (`12s`).
pub fn build_default_hardened_http_client() -> Result<reqwest::Client, ConnectorError> {
    build_hardened_http_client(DEFAULT_REQUEST_TIMEOUT)
}

/// Measures elapsed wall-clock latency in milliseconds since `started_at`.
#[must_use]
pub fn measure_latency_ms(started_at: Instant) -> u64 {
    u64::try_from(started_at.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// Executes an async operation and returns `(output, latency_ms)`.
pub async fn timed<F, T>(future: F) -> (T, u64)
where
    F: Future<Output = T>,
{
    let started_at = Instant::now();
    let output = future.await;
    (output, measure_latency_ms(started_at))
}

/// Formats the `vault-proxy` PAN detokenization placeholder (`{{token:tok_...}}`).
#[must_use]
pub fn pan_placeholder(token_id: &VaultTokenId) -> String {
    format!("{{{{token:{}}}}}", token_id.as_str())
}

/// Formats the `vault-proxy` CVV detokenization placeholder (`{{cvv:tok_...}}`).
#[must_use]
pub fn cvv_placeholder(token_id: &VaultTokenId) -> String {
    format!("{{{{cvv:{}}}}}", token_id.as_str())
}

/// Redacts any contiguous digit runs of 12 or more digits so PAN-like numbers never appear in logs or errors.
#[must_use]
pub fn redact_pan_tokens(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut digit_buf = String::new();

    for ch in input.chars() {
        if ch.is_ascii_digit() {
            digit_buf.push(ch);
        } else {
            if digit_buf.len() >= 12 {
                out.push_str("[PAN_REDACTED]");
            } else {
                out.push_str(&digit_buf);
            }
            digit_buf.clear();
            out.push(ch);
        }
    }

    if digit_buf.len() >= 12 {
        out.push_str("[PAN_REDACTED]");
    } else {
        out.push_str(&digit_buf);
    }

    out
}

/// Sanitizes an upstream diagnostic message by redacting long digit runs and bounding length to 256 chars.
#[must_use]
pub fn sanitize_upstream_message(message: &str) -> String {
    let redacted = redact_pan_tokens(message);
    redacted.chars().take(256).collect()
}

/// Emits a structured, PII-safe tracing event for a connector attempt.
pub fn log_connector_attempt(
    provider_id: &str,
    operation: &str,
    attempt_id: &str,
    outcome: &str,
    latency_ms: u64,
) {
    tracing::info!(
        provider_id = %provider_id,
        operation = %operation,
        attempt_id = %attempt_id,
        outcome = %outcome,
        latency_ms = latency_ms,
        "upstream connector call completed"
    );
}

/// Maps transient connector errors (`Timeout`, `Transport`, `InvalidResponse`) to [`ConnectorOutcome::TimeoutAmbiguous`].
///
/// Configuration, unsupported-operation, and vault-proxy boundary errors remain `Err(ConnectorError)`.
pub fn outcome_from_error(
    err: ConnectorError,
    latency_ms: u64,
) -> Result<ConnectorOutcome, ConnectorError> {
    match err {
        ConnectorError::Timeout => Ok(ConnectorOutcome::TimeoutAmbiguous {
            reason: "upstream request timed out".to_owned(),
            latency_ms,
        }),
        ConnectorError::Transport(msg) => Ok(ConnectorOutcome::TimeoutAmbiguous {
            reason: sanitize_upstream_message(&msg),
            latency_ms,
        }),
        ConnectorError::InvalidResponse(msg) => Ok(ConnectorOutcome::TimeoutAmbiguous {
            reason: sanitize_upstream_message(&msg),
            latency_ms,
        }),
        other @ (ConnectorError::VaultProxy(_)
        | ConnectorError::UnsupportedOperation(_)
        | ConnectorError::Configuration(_)) => Err(other),
    }
}

/// Raw HTTP response returned by [`DirectHttpClient`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawHttpResponse {
    /// HTTP status code returned by the upstream server.
    pub status: u16,
    /// Raw UTF-8/byte response body.
    pub body: Vec<u8>,
}

impl RawHttpResponse {
    /// Deserializes the response body as JSON, mapping parse failures to [`ConnectorError::InvalidResponse`].
    pub fn json<T: DeserializeOwned>(&self) -> Result<T, ConnectorError> {
        serde_json::from_slice(&self.body).map_err(|err| {
            ConnectorError::InvalidResponse(format!(
                "malformed upstream JSON (status {}): {err}",
                self.status
            ))
        })
    }

    /// Returns a sanitized UTF-8 excerpt of the response body for diagnostics.
    #[must_use]
    pub fn lossy_sanitized_excerpt(&self) -> String {
        let text = String::from_utf8_lossy(&self.body);
        sanitize_upstream_message(&text)
    }
}

/// Hardened direct HTTP client for non-PAN upstream PoP calls (`capture`, `void`, `refund`, `inquiry`).
#[derive(Debug, Clone)]
pub struct DirectHttpClient {
    http: reqwest::Client,
}

impl DirectHttpClient {
    /// Creates a [`DirectHttpClient`] with the default hardened `3s` connect / `12s` total timeout client.
    pub fn new() -> Result<Self, ConnectorError> {
        Ok(Self {
            http: build_default_hardened_http_client()?,
        })
    }

    /// Creates a [`DirectHttpClient`] with a custom total request timeout (retaining `3s` connect and no redirects).
    pub fn with_timeout(timeout: Duration) -> Result<Self, ConnectorError> {
        Ok(Self {
            http: build_hardened_http_client(timeout)?,
        })
    }

    /// Sends an HTTP `POST` with a JSON body and returns the raw status + body bytes.
    pub async fn post_json(
        &self,
        url: &Url,
        headers: BTreeMap<String, String>,
        body: &serde_json::Value,
    ) -> Result<RawHttpResponse, ConnectorError> {
        let mut req = self.http.post(url.clone()).json(body);
        for (name, value) in headers {
            req = req.header(&name, &value);
        }
        send_and_collect(req).await
    }

    /// Sends an HTTP `GET` request and returns the raw status + body bytes.
    pub async fn get(
        &self,
        url: &Url,
        headers: BTreeMap<String, String>,
    ) -> Result<RawHttpResponse, ConnectorError> {
        let mut req = self.http.get(url.clone());
        for (name, value) in headers {
            req = req.header(&name, &value);
        }
        send_and_collect(req).await
    }
}

async fn send_and_collect(req: reqwest::RequestBuilder) -> Result<RawHttpResponse, ConnectorError> {
    let response = req.send().await.map_err(map_reqwest_error)?;
    let status = response.status().as_u16();
    let bytes = response.bytes().await.map_err(map_reqwest_error)?.to_vec();
    Ok(RawHttpResponse {
        status,
        body: bytes,
    })
}

fn map_reqwest_error(err: reqwest::Error) -> ConnectorError {
    if err.is_timeout() {
        ConnectorError::Timeout
    } else {
        ConnectorError::Transport(sanitize_upstream_message(&err.to_string()))
    }
}

/// Request envelope sent to `vault-proxy`'s `POST /vault/v1/proxy/forward` endpoint.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VaultForwardRequest {
    /// Allowlisted upstream PoP URL.
    pub target_url: String,
    /// HTTP method (`"POST"`, etc.).
    pub method: String,
    /// Additional HTTP headers forwarded upstream by `vault-proxy`.
    pub headers: BTreeMap<String, String>,
    /// JSON body containing `{{token:tok_...}}` and `{{cvv:tok_...}}` placeholders.
    pub body: serde_json::Value,
}

/// Response envelope returned by `vault-proxy`'s `POST /vault/v1/proxy/forward` endpoint.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VaultForwardResponse {
    /// Upstream PoP HTTP status code.
    pub status: u16,
    /// Upstream PoP JSON response body.
    pub body: serde_json::Value,
}

impl VaultForwardResponse {
    /// Deserializes the forwarded `body` JSON into `T`, mapping parse errors to [`ConnectorError::InvalidResponse`].
    pub fn deserialize_body<T: DeserializeOwned>(&self) -> Result<T, ConnectorError> {
        serde_json::from_value(self.body.clone()).map_err(|err| {
            ConnectorError::InvalidResponse(format!(
                "malformed forwarded upstream JSON (status {}): {err}",
                self.status
            ))
        })
    }
}

/// Client for `vault-proxy`'s detokenizing HTTP forwarder (`POST /vault/v1/proxy/forward`).
#[derive(Debug, Clone)]
pub struct VaultForwardClient {
    vault_base_url: Url,
    service_token: Redacted<String>,
    http: reqwest::Client,
}

impl VaultForwardClient {
    /// Constructs a [`VaultForwardClient`] using the default `12s` request timeout.
    pub fn new(
        vault_base_url: Url,
        service_token: impl Into<String>,
    ) -> Result<Self, ConnectorError> {
        Self::with_timeout(vault_base_url, service_token, DEFAULT_REQUEST_TIMEOUT)
    }

    /// Constructs a [`VaultForwardClient`] with a custom total request timeout.
    pub fn with_timeout(
        vault_base_url: Url,
        service_token: impl Into<String>,
        timeout: Duration,
    ) -> Result<Self, ConnectorError> {
        let token = service_token.into();
        if token.trim().is_empty() {
            return Err(ConnectorError::Configuration(
                "vault service token must not be empty".to_owned(),
            ));
        }
        Ok(Self {
            vault_base_url,
            service_token: Redacted::new(token),
            http: build_hardened_http_client(timeout)?,
        })
    }

    /// Returns the configured vault proxy base URL.
    #[must_use]
    pub const fn vault_base_url(&self) -> &Url {
        &self.vault_base_url
    }

    /// Forwards an outbound PoP JSON request through `vault-proxy` so raw PAN/CVV never enter core memory.
    pub async fn forward_json(
        &self,
        target_url: &Url,
        method: &str,
        headers: BTreeMap<String, String>,
        body: serde_json::Value,
    ) -> Result<VaultForwardResponse, ConnectorError> {
        let forward_url = self
            .vault_base_url
            .join("/vault/v1/proxy/forward")
            .map_err(|err| {
                ConnectorError::Configuration(format!("invalid vault forward URL: {err}"))
            })?;

        let payload = VaultForwardRequest {
            target_url: target_url.to_string(),
            method: method.to_owned(),
            headers,
            body,
        };

        let response = self
            .http
            .post(forward_url)
            .header(VAULT_SERVICE_TOKEN_HEADER, self.service_token.expose())
            .json(&payload)
            .send()
            .await
            .map_err(map_reqwest_error)?;

        let proxy_status = response.status().as_u16();
        let bytes = response.bytes().await.map_err(map_reqwest_error)?;

        if proxy_status == 401 || proxy_status == 403 {
            return Err(ConnectorError::VaultProxy(format!(
                "vault-proxy rejected forward request with HTTP {proxy_status}"
            )));
        }
        if proxy_status == 429 || proxy_status >= 500 {
            return Err(ConnectorError::Transport(format!(
                "vault-proxy returned transient HTTP {proxy_status}"
            )));
        }
        if !(200..300).contains(&proxy_status) {
            return Err(ConnectorError::VaultProxy(format!(
                "vault-proxy returned unexpected HTTP {proxy_status}"
            )));
        }

        serde_json::from_slice::<VaultForwardResponse>(&bytes).map_err(|err| {
            ConnectorError::InvalidResponse(format!(
                "malformed JSON from vault-proxy forwarder: {err}"
            ))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[test]
    fn redacted_vault_client_debug_and_pan_redaction() -> Result<(), Box<dyn std::error::Error>> {
        let url = Url::parse("http://127.0.0.1:8081")?;
        let client = VaultForwardClient::new(url, "super_secret_vault_token_123")?;
        let dbg_str = format!("{client:?}");
        assert!(!dbg_str.contains("super_secret_vault_token_123"));
        assert!(dbg_str.contains("[REDACTED]"));

        let cleaned = redact_pan_tokens("card 4242424242424242 failed with ref 12345");
        assert!(!cleaned.contains("4242424242424242"));
        assert!(cleaned.contains("[PAN_REDACTED]"));
        assert!(cleaned.contains("12345"));

        let token = VaultTokenId::parse("tok_abc123")?;
        assert_eq!(pan_placeholder(&token), "{{token:tok_abc123}}");
        assert_eq!(cvv_placeholder(&token), "{{cvv:tok_abc123}}");
        Ok(())
    }

    #[tokio::test]
    async fn vault_forward_client_sends_exact_contract_and_handles_malformed_json()
    -> Result<(), Box<dyn std::error::Error>> {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/vault/v1/proxy/forward"))
            .and(header(VAULT_SERVICE_TOKEN_HEADER, "svc_tok_test"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "status": 200,
                "body": { "status": "AUTHORIZED", "pop_reference": "pop_1" }
            })))
            .mount(&server)
            .await;

        let vault_url = Url::parse(&server.uri())?;
        let target_url = Url::parse("http://pop-simulator:8090/sim/v1/authorize")?;
        let client = VaultForwardClient::new(vault_url, "svc_tok_test")?;

        let token = VaultTokenId::parse("tok_0193a8f2b1c470008000000000000001")?;
        let resp = client
            .forward_json(
                &target_url,
                "POST",
                BTreeMap::new(),
                serde_json::json!({
                    "pan": pan_placeholder(&token),
                    "cvv": cvv_placeholder(&token)
                }),
            )
            .await?;

        assert_eq!(resp.status, 200);
        assert_eq!(
            resp.body.get("pop_reference").and_then(|v| v.as_str()),
            Some("pop_1")
        );

        // Now simulate broken JSON from proxy -> InvalidResponse -> TimeoutAmbiguous
        let broken_server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/vault/v1/proxy/forward"))
            .respond_with(ResponseTemplate::new(200).set_body_string("{broken"))
            .mount(&broken_server)
            .await;

        let broken_client =
            VaultForwardClient::new(Url::parse(&broken_server.uri())?, "svc_tok_test")?;
        let err = broken_client
            .forward_json(&target_url, "POST", BTreeMap::new(), serde_json::json!({}))
            .await;
        let Err(err) = err else {
            return Err("expected InvalidResponse error for truncated JSON".into());
        };
        let outcome = outcome_from_error(err, 12)?;
        assert!(matches!(outcome, ConnectorOutcome::TimeoutAmbiguous { .. }));
        Ok(())
    }

    #[tokio::test]
    async fn direct_http_client_maps_timeout_to_timeout_ambiguous()
    -> Result<(), Box<dyn std::error::Error>> {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/slow"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_delay(Duration::from_millis(300))
                    .set_body_json(serde_json::json!({"ok": true})),
            )
            .mount(&server)
            .await;

        let client = DirectHttpClient::with_timeout(Duration::from_millis(50))?;
        let url = Url::parse(&format!("{}/slow", server.uri()))?;
        let (res, latency_ms) =
            timed(client.post_json(&url, BTreeMap::new(), &serde_json::json!({}))).await;

        let Err(err) = res else {
            return Err("expected timeout error".into());
        };
        assert_eq!(err, ConnectorError::Timeout);
        let outcome = outcome_from_error(err, latency_ms)?;
        assert!(matches!(outcome, ConnectorOutcome::TimeoutAmbiguous { .. }));
        Ok(())
    }
}
