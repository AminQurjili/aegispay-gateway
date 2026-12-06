//! Integration tests for `vault-proxy` covering TC-01 through TC-05.

use std::collections::HashMap;
use std::io::{self, Write};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::{
    Router,
    body::Body,
    http::{Method, Request, StatusCode, header},
};
use domain::intent::CardBrand;
use serde_json::{Value, json};
use tower::ServiceExt;
use tracing_subscriber::fmt::MakeWriter;
use vault_proxy::crypto::{SecretBuffer, VaultCrypto};
use vault_proxy::routes::{
    AppState, ProxyForwardResponse, TokenizeResponse, VaultConfig, build_router,
};
use wiremock::matchers::{body_partial_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const TEST_SERVICE_TOKEN: &str = "svc_tok_test_vault_secret_2026";
const TEST_MASTER_KEY: &str =
    "DEV_ONLY_0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const TEST_FINGERPRINT_KEY: &str =
    "DEV_ONLY_fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";

fn build_test_app(
    allowed_egress_hosts: &str,
    cvv_ttl: Duration,
) -> Result<(Router, AppState), Box<dyn std::error::Error>> {
    let config = VaultConfig {
        master_key: SecretBuffer::new(TEST_MASTER_KEY.to_owned()),
        fingerprint_key: SecretBuffer::new(TEST_FINGERPRINT_KEY.to_owned()),
        service_token: SecretBuffer::new(TEST_SERVICE_TOKEN.to_owned()),
        allowed_egress_hosts: allowed_egress_hosts.to_owned(),
        web_origin: Some("http://localhost:3000".to_owned()),
        cvv_ttl,
    };
    let state = AppState::from_config(&config)?;
    let router = build_router(state.clone(), config.web_origin.as_deref())?;
    Ok((router, state))
}

async fn send_json(
    app: &Router,
    method_val: Method,
    uri: &str,
    extra_headers: &[(&str, &str)],
    payload: &str,
) -> Result<(StatusCode, axum::http::HeaderMap, String), Box<dyn std::error::Error>> {
    let mut builder = Request::builder()
        .method(method_val)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json");
    for (k, v) in extra_headers {
        builder = builder.header(*k, *v);
    }
    let req = builder.body(Body::from(payload.to_owned()))?;
    let resp = app.clone().oneshot(req).await?;
    let status = resp.status();
    let headers = resp.headers().clone();
    let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 1024).await?;
    let body_text = String::from_utf8(bytes.to_vec())?;
    Ok((status, headers, body_text))
}

#[derive(Clone)]
struct SharedLogBuffer(Arc<Mutex<Vec<u8>>>);

struct BufferWriter(Arc<Mutex<Vec<u8>>>);

impl Write for BufferWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if let Ok(mut guard) = self.0.lock() {
            guard.extend_from_slice(buf);
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for SharedLogBuffer {
    type Writer = BufferWriter;

    fn make_writer(&'a self) -> Self::Writer {
        BufferWriter(Arc::clone(&self.0))
    }
}

#[tokio::test]
async fn healthz_returns_ok_with_zero_vault_data() -> Result<(), Box<dyn std::error::Error>> {
    let (app, _) = build_test_app("", Duration::from_secs(900))?;
    let req = Request::builder()
        .method(Method::GET)
        .uri("/healthz")
        .body(Body::empty())?;
    let resp = app.oneshot(req).await?;
    assert_eq!(resp.status(), StatusCode::OK);

    let bytes = axum::body::to_bytes(resp.into_body(), 64 * 1024).await?;
    let parsed: Value = serde_json::from_slice(&bytes)?;
    assert_eq!(parsed.get("status").and_then(Value::as_str), Some("ok"));
    assert_eq!(
        parsed.get("service").and_then(Value::as_str),
        Some("vault-proxy")
    );
    Ok(())
}

#[tokio::test]
async fn tc01_valid_tokenization_and_cors() -> Result<(), Box<dyn std::error::Error>> {
    let (app, state) = build_test_app("", Duration::from_secs(900))?;

    let cases = [
        (
            "4242 4242-4242-4242",
            "123",
            CardBrand::Visa,
            "424242",
            "4242",
        ),
        (
            "5555555555554444",
            "456",
            CardBrand::Mastercard,
            "555555",
            "4444",
        ),
        (
            "2223000048400011",
            "999",
            CardBrand::Mastercard,
            "222300",
            "0011",
        ),
        ("378282246310005", "1234", CardBrand::Amex, "378282", "0005"),
        (
            "6011111111111117",
            "321",
            CardBrand::Discover,
            "601111",
            "1117",
        ),
    ];

    let mut visa_fingerprint = String::new();
    for (pan, cvv, expected_brand, expected_bin, expected_last4) in cases {
        let payload = json!({
            "pan": pan,
            "cvv": cvv,
            "exp_month": 12,
            "exp_year": 2030,
            "cardholder_name": "Jane Doe"
        })
        .to_string();

        let (status, headers, body_text) = send_json(
            &app,
            Method::POST,
            "/vault/v1/tokens",
            &[("origin", "http://localhost:3000")],
            &payload,
        )
        .await?;

        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(
            headers
                .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
                .and_then(|v| v.to_str().ok()),
            Some("http://localhost:3000")
        );

        let tokenized: TokenizeResponse = serde_json::from_str(&body_text)?;
        assert!(tokenized.token_id.as_str().starts_with("tok_"));
        assert_eq!(tokenized.brand, expected_brand);
        assert_eq!(tokenized.bin, expected_bin);
        assert_eq!(tokenized.last4, expected_last4);
        assert_eq!(tokenized.exp_month, 12);
        assert_eq!(tokenized.exp_year, 2030);
        assert_eq!(tokenized.fingerprint.len(), 64);

        let clean_pan: String = pan.chars().filter(|c| *c != ' ' && *c != '-').collect();
        assert!(!body_text.contains(&clean_pan));
        assert!(!body_text.contains(cvv));

        if expected_brand == CardBrand::Visa {
            visa_fingerprint = tokenized.fingerprint.clone();
        }

        let stored = state
            .store()
            .get_token(tokenized.token_id.as_str())?
            .ok_or("expected stored token in VaultStore")?;
        assert_ne!(stored.encrypted_pan.ciphertext, clean_pan.as_bytes());
    }

    // Re-tokenizing the same Visa PAN must produce the same HMAC fingerprint but a fresh random nonce.
    let second_visa = json!({
        "pan": "4242424242424242",
        "cvv": "123",
        "exp_month": 12,
        "exp_year": 2030
    })
    .to_string();
    let (status2, _, body2) =
        send_json(&app, Method::POST, "/vault/v1/tokens", &[], &second_visa).await?;
    assert_eq!(status2, StatusCode::CREATED);
    let resp2: TokenizeResponse = serde_json::from_str(&body2)?;
    assert_eq!(resp2.fingerprint, visa_fingerprint);

    Ok(())
}

#[tokio::test]
async fn tc02_invalid_luhn_expired_and_bad_cvv_never_echo_pan()
-> Result<(), Box<dyn std::error::Error>> {
    let (app, _) = build_test_app("", Duration::from_secs(900))?;

    let bad_pan = "4242424242424243";
    let bad_cvv = "888";

    let invalid_cases = [
        // Invalid Luhn
        json!({ "pan": bad_pan, "cvv": bad_cvv, "exp_month": 12, "exp_year": 2030 }).to_string(),
        // Expired card
        json!({ "pan": "4242424242424242", "cvv": bad_cvv, "exp_month": 1, "exp_year": 2020 })
            .to_string(),
        // Invalid month
        json!({ "pan": "4242424242424242", "cvv": bad_cvv, "exp_month": 13, "exp_year": 2030 })
            .to_string(),
        // Amex with 3-digit CVV
        json!({ "pan": "378282246310005", "cvv": bad_cvv, "exp_month": 12, "exp_year": 2030 })
            .to_string(),
        // Too-short PAN
        json!({ "pan": "424242", "cvv": bad_cvv, "exp_month": 12, "exp_year": 2030 }).to_string(),
        // Malformed JSON containing raw PAN
        format!("{{\"pan\":\"{bad_pan}\",\"exp_month\":\"bad\"}}"),
    ];

    for payload in invalid_cases {
        let (status, _, body_text) =
            send_json(&app, Method::POST, "/vault/v1/tokens", &[], &payload).await?;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

        let parsed: Value = serde_json::from_str(&body_text)?;
        assert_eq!(
            parsed.get("error").and_then(Value::as_str),
            Some("invalid_card_data")
        );
        assert!(!body_text.contains(bad_pan));
        assert!(!body_text.contains("4242424242424242"));
        assert!(!body_text.contains("378282246310005"));
        assert!(!body_text.contains(bad_cvv));
    }

    Ok(())
}

#[tokio::test]
async fn tc03_ssrf_and_auth_blocks_non_allowlisted_hosts() -> Result<(), Box<dyn std::error::Error>>
{
    let blocked_mock = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/steal"))
        .respond_with(ResponseTemplate::new(200))
        .expect(0)
        .mount(&blocked_mock)
        .await;

    let (app, _) = build_test_app(
        "pop-simulator:8090,api.stripe.com",
        Duration::from_secs(900),
    )?;

    // Missing service token -> 401
    let (status_unauth, _, _) = send_json(
        &app,
        Method::POST,
        "/vault/v1/proxy/forward",
        &[],
        &json!({ "target_url": "https://api.stripe.com/v1/charges" }).to_string(),
    )
    .await?;
    assert_eq!(status_unauth, StatusCode::UNAUTHORIZED);

    // Wrong service token -> 401
    let (status_wrong_auth, _, _) = send_json(
        &app,
        Method::POST,
        "/vault/v1/proxy/forward",
        &[("x-vault-service-token", "wrong-token")],
        &json!({ "target_url": "https://api.stripe.com/v1/charges" }).to_string(),
    )
    .await?;
    assert_eq!(status_wrong_auth, StatusCode::UNAUTHORIZED);

    // SSRF targets -> 403 Forbidden with zero outbound calls
    let blocked_targets = [
        "http://evil.example.com/steal".to_owned(),
        format!("{}/steal", blocked_mock.uri()),
        "http://169.254.169.254/latest/meta-data/".to_owned(),
        "http://user@api.stripe.com/v1/charges".to_owned(),
        "file:///etc/passwd".to_owned(),
        "http://pop-simulator:9999/steal".to_owned(),
    ];

    for target in blocked_targets {
        let (status, _, body_text) = send_json(
            &app,
            Method::POST,
            "/vault/v1/proxy/forward",
            &[("x-vault-service-token", TEST_SERVICE_TOKEN)],
            &json!({
                "target_url": target,
                "method": "POST",
                "body": { "probe": true }
            })
            .to_string(),
        )
        .await?;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let parsed: Value = serde_json::from_str(&body_text)?;
        assert_eq!(
            parsed.get("error").and_then(Value::as_str),
            Some("egress_forbidden")
        );
    }

    blocked_mock.verify().await;
    Ok(())
}

#[tokio::test]
async fn tc04_detokenize_round_trip_with_wiremock() -> Result<(), Box<dyn std::error::Error>> {
    let mock_server = MockServer::start().await;
    let mock_addr = mock_server.address();
    let allowlist = format!("127.0.0.1:{}", mock_addr.port());

    let raw_pan = "4000000000000119";
    let raw_cvv = "789";

    Mock::given(method("POST"))
        .and(path("/v1/authorize"))
        .and(body_partial_json(json!({
            "card": {
                "number": raw_pan,
                "cvc": raw_cvv,
                "exp_month": 11,
                "exp_year": 2029
            },
            "amount": 2500
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "approved": true,
            "pop_reference": "pop_ref_001",
            "echo_guard": raw_pan
        })))
        .expect(1)
        .mount(&mock_server)
        .await;

    let (app, _) = build_test_app(&allowlist, Duration::from_secs(900))?;

    let tok_payload = json!({
        "pan": raw_pan,
        "cvv": raw_cvv,
        "exp_month": 11,
        "exp_year": 2029
    })
    .to_string();
    let (tok_status, _, tok_body) =
        send_json(&app, Method::POST, "/vault/v1/tokens", &[], &tok_payload).await?;
    assert_eq!(tok_status, StatusCode::CREATED);
    let tokenized: TokenizeResponse = serde_json::from_str(&tok_body)?;

    let mut headers_map = HashMap::new();
    headers_map.insert("x-pop-trace".to_owned(), "trace_123".to_owned());

    let forward_payload = json!({
        "target_url": format!("{}/v1/authorize", mock_server.uri()),
        "method": "POST",
        "headers": headers_map,
        "body": {
            "card": {
                "number": format!("{{{{token:{}}}}}", tokenized.token_id),
                "cvc": format!("{{{{cvv:{}}}}}", tokenized.token_id),
                "exp_month": 11,
                "exp_year": 2029
            },
            "amount": 2500
        }
    })
    .to_string();

    let (fwd_status, _, fwd_body) = send_json(
        &app,
        Method::POST,
        "/vault/v1/proxy/forward",
        &[("x-vault-service-token", TEST_SERVICE_TOKEN)],
        &forward_payload,
    )
    .await?;
    assert_eq!(fwd_status, StatusCode::OK);
    assert!(!fwd_body.contains(raw_pan));
    assert!(!fwd_body.contains(raw_cvv));

    let fwd_resp: ProxyForwardResponse = serde_json::from_str(&fwd_body)?;
    assert_eq!(fwd_resp.status, 200);
    assert_eq!(
        fwd_resp.body.get("approved").and_then(Value::as_bool),
        Some(true)
    );
    assert_eq!(
        fwd_resp.body.get("echo_guard").and_then(Value::as_str),
        Some("[REDACTED]")
    );

    // Unknown token -> 404 Not Found
    let (missing_status, _, _) = send_json(
        &app,
        Method::POST,
        "/vault/v1/proxy/forward",
        &[("x-vault-service-token", TEST_SERVICE_TOKEN)],
        &json!({
            "target_url": format!("{}/v1/authorize", mock_server.uri()),
            "body": { "number": "{{token:tok_does_not_exist}}" }
        })
        .to_string(),
    )
    .await?;
    assert_eq!(missing_status, StatusCode::NOT_FOUND);

    mock_server.verify().await;
    Ok(())
}

#[tokio::test]
async fn tc05_tracing_logs_contain_zero_pan_or_cvv() -> Result<(), Box<dyn std::error::Error>> {
    let log_buf = Arc::new(Mutex::new(Vec::new()));
    let writer = SharedLogBuffer(Arc::clone(&log_buf));

    let subscriber = tracing_subscriber::fmt()
        .with_writer(writer)
        .without_time()
        .with_ansi(false)
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);

    let mock_server = MockServer::start().await;
    let allowlist = format!("127.0.0.1:{}", mock_server.address().port());
    Mock::given(method("POST"))
        .and(path("/charge"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "ok": true })))
        .mount(&mock_server)
        .await;

    let (app, state) = build_test_app(&allowlist, Duration::from_secs(900))?;

    let unique_pan = "4000002760003184";
    let unique_cvv = "847";

    let (tok_status, _, tok_body) = send_json(
        &app,
        Method::POST,
        "/vault/v1/tokens",
        &[],
        &json!({
            "pan": unique_pan,
            "cvv": unique_cvv,
            "exp_month": 10,
            "exp_year": 2030
        })
        .to_string(),
    )
    .await?;
    assert_eq!(tok_status, StatusCode::CREATED);
    let tokenized: TokenizeResponse = serde_json::from_str(&tok_body)?;

    // Also exercise invalid card & SSRF error paths and Debug formatting under tracing
    let _ = send_json(
        &app,
        Method::POST,
        "/vault/v1/tokens",
        &[],
        &json!({
            "pan": "4000002760003185",
            "cvv": unique_cvv,
            "exp_month": 10,
            "exp_year": 2030
        })
        .to_string(),
    )
    .await?;

    let (fwd_status, _, _) = send_json(
        &app,
        Method::POST,
        "/vault/v1/proxy/forward",
        &[("x-vault-service-token", TEST_SERVICE_TOKEN)],
        &json!({
            "target_url": format!("{}/charge", mock_server.uri()),
            "body": {
                "pan": format!("{{{{token:{}}}}}", tokenized.token_id),
                "cvv": format!("{{{{cvv:{}}}}}", tokenized.token_id)
            }
        })
        .to_string(),
    )
    .await?;
    assert_eq!(fwd_status, StatusCode::OK);

    tracing::info!(?state, "state debug check");

    let captured_bytes = log_buf
        .lock()
        .map_err(|_| "failed to lock log buffer")?
        .clone();
    let captured_logs = String::from_utf8(captured_bytes)?;

    assert!(
        !captured_logs.is_empty(),
        "expected tracing subscriber to capture log output"
    );
    assert!(!captured_logs.contains(unique_pan));
    assert!(!captured_logs.contains("4000002760003185"));
    assert!(!captured_logs.contains(&format!("\"{unique_cvv}\"")));
    assert!(!captured_logs.contains(&format!("cvv={unique_cvv}")));
    assert!(!captured_logs.contains(&format!("cvc={unique_cvv}")));
    assert!(!captured_logs.contains(TEST_SERVICE_TOKEN));
    assert!(!captured_logs.contains(TEST_MASTER_KEY));

    Ok(())
}

#[tokio::test]
async fn ephemeral_cvv_expires_after_ttl_while_token_persists()
-> Result<(), Box<dyn std::error::Error>> {
    let mock_server = MockServer::start().await;
    let allowlist = format!("127.0.0.1:{}", mock_server.address().port());

    Mock::given(method("POST"))
        .and(path("/recurring"))
        .and(body_partial_json(json!({
            "pan": "4242424242424242",
            "cvv": ""
        })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "ok": true })))
        .expect(1)
        .mount(&mock_server)
        .await;

    let (app, _) = build_test_app(&allowlist, Duration::from_millis(20))?;

    let (status, _, body) = send_json(
        &app,
        Method::POST,
        "/vault/v1/tokens",
        &[],
        &json!({
            "pan": "4242424242424242",
            "cvv": "912",
            "exp_month": 12,
            "exp_year": 2030
        })
        .to_string(),
    )
    .await?;
    assert_eq!(status, StatusCode::CREATED);
    let tokenized: TokenizeResponse = serde_json::from_str(&body)?;

    tokio::time::sleep(Duration::from_millis(50)).await;

    let (fwd_status, _, _) = send_json(
        &app,
        Method::POST,
        "/vault/v1/proxy/forward",
        &[("x-vault-service-token", TEST_SERVICE_TOKEN)],
        &json!({
            "target_url": format!("{}/recurring", mock_server.uri()),
            "body": {
                "pan": format!("{{{{token:{}}}}}", tokenized.token_id),
                "cvv": format!("{{{{cvv:{}}}}}", tokenized.token_id)
            }
        })
        .to_string(),
    )
    .await?;
    assert_eq!(fwd_status, StatusCode::OK);

    mock_server.verify().await;
    Ok(())
}

#[test]
fn crypto_encrypt_decrypt_roundtrip_and_redaction() -> Result<(), Box<dyn std::error::Error>> {
    let crypto = VaultCrypto::from_env_strings(
        "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210",
    )?;
    let pan = SecretBuffer::new("4242424242424242".to_owned());
    let encrypted_a = crypto.encrypt_pan(&pan)?;
    let encrypted_b = crypto.encrypt_pan(&pan)?;

    assert_ne!(encrypted_a.nonce, encrypted_b.nonce);
    assert_ne!(encrypted_a.ciphertext, encrypted_b.ciphertext);

    let decrypted = crypto.decrypt_pan(&encrypted_a)?;
    assert_eq!(decrypted.expose(), "4242424242424242");
    assert_eq!(format!("{decrypted:?}"), "[REDACTED]");
    assert_eq!(
        format!("{crypto:?}"),
        "VaultCrypto { master_key: \"[REDACTED]\", fingerprint_key: \"[REDACTED]\" }"
    );
    Ok(())
}
