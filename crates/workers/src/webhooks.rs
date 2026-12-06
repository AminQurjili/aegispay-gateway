//! Outbound HMAC-SHA256 signed webhook dispatcher with SSRF guard and exponential backoff.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::{Duration, Instant};

use hmac::{Hmac, KeyInit, Mac};
use serde::Serialize;
use sha2::Sha256;
use sqlx::PgPool;
use storage::outbox::{
    OutboxEventRow, claim_pending_events, mark_dead_letter, mark_delivered, schedule_retry,
};
use storage::webhooks::{
    NewWebhookDelivery, WebhookEndpointRow, list_active_endpoints_for_merchant_event,
    record_delivery,
};
use subtle::ConstantTimeEq;
use time::OffsetDateTime;
use url::{Host, Url};

use crate::WorkerError;

type HmacSha256 = Hmac<Sha256>;

/// Default replay-protection window (`300s`) for `X-Aegis-Signature` timestamp checks.
pub const DEFAULT_MAX_SIGNATURE_SKEW_SECS: i64 = 300;

const OUTBOX_CLAIM_BATCH_SIZE: i64 = 25;
const MAX_WEBHOOK_ATTEMPTS: i32 = 5;
const BACKOFF_SECONDS: [i64; 5] = [5, 30, 120, 600, 3_600];
const MAX_RESPONSE_EXCERPT_BYTES: usize = 1_024;
const WEBHOOK_CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const WEBHOOK_REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Serialize)]
struct WebhookEventEnvelope<'a> {
    id: String,
    #[serde(rename = "type")]
    event_type: &'a str,
    #[serde(with = "time::serde::rfc3339")]
    created_at: OffsetDateTime,
    data: &'a serde_json::Value,
}

/// Builds a hardened `reqwest::Client` for outbound webhook delivery with a strict 10s timeout
/// and redirects disabled to prevent SSRF redirect bounces.
pub fn build_webhook_http_client() -> Result<reqwest::Client, WorkerError> {
    reqwest::Client::builder()
        .connect_timeout(WEBHOOK_CONNECT_TIMEOUT)
        .timeout(WEBHOOK_REQUEST_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .pool_max_idle_per_host(16)
        .user_agent("AegisPay-Webhook-Dispatcher/1.0")
        .build()
        .map_err(WorkerError::Http)
}

/// Computes `HMAC-SHA256(secret, "{timestamp}.{raw_body}")` and formats `"t={timestamp},v1={hex}"`.
pub fn sign_webhook_payload(
    secret: &str,
    timestamp: i64,
    raw_body: &str,
) -> Result<String, WorkerError> {
    if secret.is_empty() {
        return Err(WorkerError::Crypto(
            "webhook signing secret must not be empty".to_owned(),
        ));
    }

    let mut mac = <HmacSha256 as KeyInit>::new_from_slice(secret.as_bytes())
        .map_err(|err| WorkerError::Crypto(format!("hmac initialization failed: {err}")))?;
    let signed_payload = format!("{timestamp}.{raw_body}");
    mac.update(signed_payload.as_bytes());
    let digest = mac.finalize().into_bytes();

    Ok(format!("t={timestamp},v1={}", hex::encode(digest)))
}

/// Verifies an `X-Aegis-Signature` header (`t=<unix>,v1=<hex>`) against `raw_body`
/// using constant-time digest comparison (`subtle::ConstantTimeEq`) and replay skew enforcement.
#[must_use]
pub fn verify_webhook_signature(
    secret: &str,
    signature_header: &str,
    raw_body: &str,
    now_unix: i64,
    max_skew_secs: i64,
) -> bool {
    if secret.is_empty() || max_skew_secs < 0 {
        return false;
    }

    let mut parsed_timestamp: Option<i64> = None;
    let mut v1_signatures: Vec<&str> = Vec::new();

    for part in signature_header.split(',') {
        let trimmed = part.trim();
        let Some((key, value)) = trimmed.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        if key == "t" {
            let Ok(ts) = value.parse::<i64>() else {
                return false;
            };
            parsed_timestamp = Some(ts);
        } else if key == "v1" && !value.is_empty() {
            v1_signatures.push(value);
        }
    }

    let Some(timestamp) = parsed_timestamp else {
        return false;
    };
    if v1_signatures.is_empty() {
        return false;
    }

    let Some(skew) = now_unix.checked_sub(timestamp).and_then(i64::checked_abs) else {
        return false;
    };
    if skew > max_skew_secs {
        return false;
    }

    let Ok(mut mac) = <HmacSha256 as KeyInit>::new_from_slice(secret.as_bytes()) else {
        return false;
    };
    let signed_payload = format!("{timestamp}.{raw_body}");
    mac.update(signed_payload.as_bytes());
    let expected = mac.finalize().into_bytes();

    let mut matched = false;
    for candidate_hex in v1_signatures {
        let Ok(candidate_bytes) = hex::decode(candidate_hex) else {
            continue;
        };
        if candidate_bytes.len() == expected.len()
            && bool::from(candidate_bytes.as_slice().ct_eq(expected.as_slice()))
        {
            matched = true;
        }
    }
    matched
}

/// Validates an outbound webhook URL and blocks loopback, link-local, RFC1918 private,
/// unspecified, and internal/local hostnames when `allow_local_webhooks` is `false`.
pub fn validate_webhook_target_url(
    raw_url: &str,
    allow_local_webhooks: bool,
) -> Result<Url, WorkerError> {
    let parsed = Url::parse(raw_url.trim())
        .map_err(|err| WorkerError::InvalidWebhookUrl(format!("failed to parse URL: {err}")))?;

    match parsed.scheme() {
        "http" | "https" => {}
        other => {
            return Err(WorkerError::InvalidWebhookUrl(format!(
                "unsupported webhook URL scheme '{other}'; only http/https allowed"
            )));
        }
    }

    let Some(host) = parsed.host() else {
        return Err(WorkerError::InvalidWebhookUrl(
            "webhook URL is missing host".to_owned(),
        ));
    };

    if allow_local_webhooks {
        return Ok(parsed);
    }

    match host {
        Host::Ipv4(ipv4) => {
            if is_forbidden_ipv4(ipv4) {
                return Err(WorkerError::SsrfBlocked(format!(
                    "forbidden IPv4 webhook target {ipv4}"
                )));
            }
        }
        Host::Ipv6(ipv6) => {
            if is_forbidden_ipv6(ipv6) {
                return Err(WorkerError::SsrfBlocked(format!(
                    "forbidden IPv6 webhook target {ipv6}"
                )));
            }
        }
        Host::Domain(domain) => {
            validate_domain_name(domain)?;
        }
    }

    Ok(parsed)
}

fn validate_domain_name(domain: &str) -> Result<(), WorkerError> {
    let normalized = domain.trim_end_matches('.').to_ascii_lowercase();
    if normalized.is_empty()
        || normalized == "localhost"
        || normalized.ends_with(".localhost")
        || normalized.ends_with(".local")
        || normalized.ends_with(".internal")
    {
        return Err(WorkerError::SsrfBlocked(format!(
            "forbidden local or internal hostname '{domain}'"
        )));
    }

    if let Ok(ip) = normalized.parse::<IpAddr>()
        && is_forbidden_ip(ip)
    {
        return Err(WorkerError::SsrfBlocked(format!(
            "forbidden IP webhook target {ip}"
        )));
    }

    Ok(())
}

async fn validate_resolved_ips(url: &Url) -> Result<(), WorkerError> {
    if let Some(Host::Domain(domain)) = url.host() {
        let Some(port) = url.port_or_known_default() else {
            return Err(WorkerError::InvalidWebhookUrl(
                "unable to determine target port".to_owned(),
            ));
        };
        let addrs = tokio::net::lookup_host((domain, port))
            .await
            .map_err(|err| {
                WorkerError::InvalidWebhookUrl(format!(
                    "DNS resolution failed for '{domain}': {err}"
                ))
            })?;

        let mut saw_any = false;
        for addr in addrs {
            saw_any = true;
            if is_forbidden_ip(addr.ip()) {
                return Err(WorkerError::SsrfBlocked(format!(
                    "hostname '{domain}' resolved to forbidden IP {}",
                    addr.ip()
                )));
            }
        }

        if !saw_any {
            return Err(WorkerError::InvalidWebhookUrl(format!(
                "DNS resolution returned no addresses for '{domain}'"
            )));
        }
    }
    Ok(())
}

fn is_forbidden_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_forbidden_ipv4(v4),
        IpAddr::V6(v6) => is_forbidden_ipv6(v6),
    }
}

const fn is_forbidden_ipv4(v4: Ipv4Addr) -> bool {
    let [first, second, _, _] = v4.octets();
    v4.is_loopback()
        || v4.is_private()
        || v4.is_link_local()
        || v4.is_unspecified()
        || first == 0
        || v4.is_broadcast()
        || v4.is_multicast()
        || (first == 100 && (second & 0b1100_0000) == 64)
}

const fn is_forbidden_ipv6(v6: Ipv6Addr) -> bool {
    if v6.is_loopback()
        || v6.is_unspecified()
        || v6.is_multicast()
        || v6.is_unique_local()
        || v6.is_unicast_link_local()
    {
        return true;
    }

    if let Some(mapped) = v6.to_ipv4_mapped() {
        return is_forbidden_ipv4(mapped);
    }
    if let Some(compat) = v6.to_ipv4() {
        return is_forbidden_ipv4(compat);
    }
    false
}

/// Polls up to 25 due `outbox_events` (`FOR UPDATE SKIP LOCKED`) and dispatches signed webhooks
/// with SSRF enforcement, delivery logging, and exponential backoff up to 5 attempts.
pub async fn run_webhook_tick(
    pool: &PgPool,
    http_client: &reqwest::Client,
    allow_local_webhooks: bool,
) -> Result<usize, WorkerError> {
    let events = claim_pending_events(pool, OUTBOX_CLAIM_BATCH_SIZE).await?;
    let mut processed_count = 0_usize;

    for event in events {
        if let Err(err) =
            dispatch_single_event(pool, http_client, allow_local_webhooks, &event).await
        {
            tracing::error!(
                outbox_event_id = %event.id,
                merchant_id = %event.merchant_id,
                error = %err,
                "failed processing outbox event; scheduling retry"
            );
            let attempt_number = event.attempts.saturating_add(1);
            let err_msg = truncate_utf8_bytes(&err.to_string(), MAX_RESPONSE_EXCERPT_BYTES);
            finalize_failed_event(pool, &event, attempt_number, &err_msg).await?;
        }
        processed_count += 1;
    }

    Ok(processed_count)
}

async fn dispatch_single_event(
    pool: &PgPool,
    http_client: &reqwest::Client,
    allow_local_webhooks: bool,
    event: &OutboxEventRow,
) -> Result<(), WorkerError> {
    let endpoints =
        list_active_endpoints_for_merchant_event(pool, event.merchant_id, &event.event_type)
            .await?;

    if endpoints.is_empty() {
        mark_delivered(pool, event.id).await?;
        tracing::debug!(
            outbox_event_id = %event.id,
            merchant_id = %event.merchant_id,
            event_type = %event.event_type,
            "no active subscribed webhook endpoints; marked outbox event DELIVERED"
        );
        return Ok(());
    }

    let event_id_header = format!("evt_{}", event.id.into_uuid().simple());
    let envelope = WebhookEventEnvelope {
        id: event_id_header.clone(),
        event_type: &event.event_type,
        created_at: event.created_at,
        data: &event.payload,
    };
    let raw_body = serde_json::to_string(&envelope)?;
    let attempt_number = event.attempts.saturating_add(1);

    let mut all_succeeded = true;
    let mut last_failure: Option<String> = None;

    let ctx = DeliveryContext {
        pool,
        http_client,
        allow_local_webhooks,
        event,
        event_id_header: &event_id_header,
        raw_body: &raw_body,
        attempt_number,
    };

    for endpoint in &endpoints {
        let result = deliver_to_endpoint(&ctx, endpoint).await?;

        if let Some(err_summary) = result {
            all_succeeded = false;
            last_failure = Some(err_summary);
        }
    }

    if all_succeeded {
        mark_delivered(pool, event.id).await?;
        tracing::info!(
            outbox_event_id = %event.id,
            event_id = %event_id_header,
            merchant_id = %event.merchant_id,
            endpoint_count = endpoints.len(),
            attempt_number = attempt_number,
            "delivered webhook event to all matched endpoints"
        );
    } else {
        let error_summary = last_failure.unwrap_or_else(|| "webhook delivery failed".to_owned());
        finalize_failed_event(pool, event, attempt_number, &error_summary).await?;
    }

    Ok(())
}

struct DeliveryContext<'a> {
    pool: &'a PgPool,
    http_client: &'a reqwest::Client,
    allow_local_webhooks: bool,
    event: &'a OutboxEventRow,
    event_id_header: &'a str,
    raw_body: &'a str,
    attempt_number: i32,
}

async fn deliver_to_endpoint(
    ctx: &DeliveryContext<'_>,
    endpoint: &WebhookEndpointRow,
) -> Result<Option<String>, WorkerError> {
    let DeliveryContext {
        pool,
        http_client,
        allow_local_webhooks,
        event,
        event_id_header,
        raw_body,
        attempt_number,
    } = *ctx;

    let target_url = match validate_webhook_target_url(&endpoint.url, allow_local_webhooks) {
        Ok(url) => url,
        Err(err) => {
            tracing::warn!(
                outbox_event_id = %event.id,
                endpoint_id = %endpoint.id,
                target_url = %endpoint.url,
                error = %err,
                "blocked outbound webhook before socket connection"
            );
            let msg = truncate_utf8_bytes(&err.to_string(), MAX_RESPONSE_EXCERPT_BYTES);
            record_delivery(
                pool,
                &NewWebhookDelivery {
                    id: None,
                    outbox_event_id: event.id,
                    webhook_endpoint_id: endpoint.id,
                    attempt_number,
                    http_status: None,
                    response_body_excerpt: None,
                    latency_ms: Some(0),
                    succeeded: false,
                    error_message: Some(msg.clone()),
                },
            )
            .await?;
            return Ok(Some(msg));
        }
    };

    if !allow_local_webhooks && let Err(err) = validate_resolved_ips(&target_url).await {
        tracing::warn!(
            outbox_event_id = %event.id,
            endpoint_id = %endpoint.id,
            target_url = %endpoint.url,
            error = %err,
            "blocked outbound webhook after DNS inspection before socket connection"
        );
        let msg = truncate_utf8_bytes(&err.to_string(), MAX_RESPONSE_EXCERPT_BYTES);
        record_delivery(
            pool,
            &NewWebhookDelivery {
                id: None,
                outbox_event_id: event.id,
                webhook_endpoint_id: endpoint.id,
                attempt_number,
                http_status: None,
                response_body_excerpt: None,
                latency_ms: Some(0),
                succeeded: false,
                error_message: Some(msg.clone()),
            },
        )
        .await?;
        return Ok(Some(msg));
    }

    let timestamp = OffsetDateTime::now_utc().unix_timestamp();
    let signature = sign_webhook_payload(
        endpoint.signing_secret_encrypted.expose(),
        timestamp,
        raw_body,
    )?;

    let started_at = Instant::now();
    let send_result = http_client
        .post(target_url)
        .header("Content-Type", "application/json")
        .header("X-Aegis-Event-Id", event_id_header)
        .header("X-Aegis-Signature", signature)
        .body(raw_body.to_owned())
        .send()
        .await;

    let latency_ms = i32::try_from(started_at.elapsed().as_millis()).unwrap_or(i32::MAX);

    match send_result {
        Ok(response) => {
            let status_code = response.status();
            let http_status = i16::try_from(status_code.as_u16()).ok();
            let succeeded = status_code.is_success();
            let body_excerpt = match response.text().await {
                Ok(text) if !text.is_empty() => {
                    Some(truncate_utf8_bytes(&text, MAX_RESPONSE_EXCERPT_BYTES))
                }
                Ok(_) => None,
                Err(err) => Some(truncate_utf8_bytes(
                    &format!("failed reading response body: {err}"),
                    MAX_RESPONSE_EXCERPT_BYTES,
                )),
            };

            let error_message = if succeeded {
                None
            } else {
                Some(format!("endpoint returned HTTP {}", status_code.as_u16()))
            };

            record_delivery(
                pool,
                &NewWebhookDelivery {
                    id: None,
                    outbox_event_id: event.id,
                    webhook_endpoint_id: endpoint.id,
                    attempt_number,
                    http_status,
                    response_body_excerpt: body_excerpt,
                    latency_ms: Some(latency_ms),
                    succeeded,
                    error_message: error_message.clone(),
                },
            )
            .await?;

            Ok(error_message)
        }
        Err(err) => {
            let msg = truncate_utf8_bytes(&format!("HTTP transport error: {err}"), 512);
            record_delivery(
                pool,
                &NewWebhookDelivery {
                    id: None,
                    outbox_event_id: event.id,
                    webhook_endpoint_id: endpoint.id,
                    attempt_number,
                    http_status: None,
                    response_body_excerpt: None,
                    latency_ms: Some(latency_ms),
                    succeeded: false,
                    error_message: Some(msg.clone()),
                },
            )
            .await?;
            Ok(Some(msg))
        }
    }
}

async fn finalize_failed_event(
    pool: &PgPool,
    event: &OutboxEventRow,
    attempt_number: i32,
    error_summary: &str,
) -> Result<(), WorkerError> {
    if attempt_number >= MAX_WEBHOOK_ATTEMPTS {
        mark_dead_letter(pool, event.id, error_summary).await?;
        tracing::error!(
            outbox_event_id = %event.id,
            merchant_id = %event.merchant_id,
            attempt_number = attempt_number,
            error = %error_summary,
            "webhook event exhausted retries and moved to DEAD_LETTER"
        );
    } else {
        let backoff_secs = backoff_seconds_for_attempt(attempt_number);
        let next_attempt_at = OffsetDateTime::now_utc() + time::Duration::seconds(backoff_secs);
        schedule_retry(
            pool,
            event.id,
            attempt_number,
            next_attempt_at,
            error_summary,
        )
        .await?;
        tracing::warn!(
            outbox_event_id = %event.id,
            merchant_id = %event.merchant_id,
            attempt_number = attempt_number,
            backoff_secs = backoff_secs,
            error = %error_summary,
            "scheduled webhook retry"
        );
    }
    Ok(())
}

fn backoff_seconds_for_attempt(attempt_number: i32) -> i64 {
    let idx = usize::try_from(attempt_number.saturating_sub(1)).unwrap_or(0);
    BACKOFF_SECONDS.get(idx).copied().unwrap_or(3_600)
}

fn truncate_utf8_bytes(input: &str, max_bytes: usize) -> String {
    if input.len() <= max_bytes {
        return input.to_owned();
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    input.get(..end).unwrap_or("").to_owned()
}
