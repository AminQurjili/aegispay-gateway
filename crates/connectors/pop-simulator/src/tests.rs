//! Integration and contract tests for `pop-simulator` and `PopSimulatorConnector`.

use std::collections::{BTreeMap, HashMap};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use axum::{Json, Router};
use tokio::net::TcpListener;
use tokio::sync::RwLock;
use url::Url;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use connector_kit::{DirectHttpClient, VaultForwardClient, VaultForwardRequest};
use domain::connector::{
    AuthRequest, CanonicalDeclineCode, CaptureRequest, ConnectorOutcome, InquiryOutcome,
    InquiryRequest, ProcessorConnector, RefundRequest, VoidRequest,
};
use domain::ids::{MerchantId, PaymentAttemptId, PaymentIntentId, RefundId, VaultTokenId};
use domain::intent::{CaptureMethod, CardBrand, CardSummary};
use domain::money::{Currency, PositiveMinorUnits, PositiveMoney};
use domain::secrets::validate_luhn;

use crate::{
    FaultInjectionState, FaultInjectionUpdate, MAGIC_CARD_3DS, MAGIC_CARD_APPROVE,
    MAGIC_CARD_FRAUD, MAGIC_CARD_INSUFFICIENT_FUNDS, MAGIC_CARD_SOFT_DECLINE_PRIMARY,
    MAGIC_CARD_TIMEOUT, PopSimulatorConnector, SimulatorState, WebhookSinkListResponse, router,
};

#[derive(Clone)]
struct TestVaultProxy {
    tokens: Arc<RwLock<HashMap<String, String>>>,
    http: DirectHttpClient,
}

async fn spawn_simulator() -> Result<(Url, tokio::task::JoinHandle<()>), Box<dyn std::error::Error>>
{
    let state = SimulatorState::new(
        Duration::from_millis(25),
        vec!["http://localhost:3000".to_owned()],
    );
    let app = router(state);
    let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0))).await?;
    let addr = listener.local_addr()?;
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let url = Url::parse(&format!("http://{addr}"))?;
    Ok((url, handle))
}

async fn spawn_test_vault_proxy(
    token_map: Vec<(&str, &str)>,
) -> Result<(Url, tokio::task::JoinHandle<()>), Box<dyn std::error::Error>> {
    let mut map = HashMap::new();
    for (tok, pan) in token_map {
        map.insert(tok.to_owned(), pan.to_owned());
    }
    let state = TestVaultProxy {
        tokens: Arc::new(RwLock::new(map)),
        http: DirectHttpClient::new()?,
    };

    async fn forward_handler(
        State(state): State<TestVaultProxy>,
        headers: HeaderMap,
        Json(mut req): Json<VaultForwardRequest>,
    ) -> (StatusCode, Json<serde_json::Value>) {
        let token_hdr = headers
            .get("x-vault-service-token")
            .and_then(|v| v.to_str().ok());
        if token_hdr != Some("test_vault_token") {
            return (
                StatusCode::UNAUTHORIZED,
                Json(serde_json::json!({ "error": "unauthorized" })),
            );
        }

        let tokens = state.tokens.read().await;
        if let Some(obj) = req.body.as_object_mut() {
            if let Some(pan_val) = obj.get("pan").and_then(|v| v.as_str()).map(str::to_owned)
                && let Some(stripped) = pan_val
                    .strip_prefix("{{token:")
                    .and_then(|s| s.strip_suffix("}}"))
                && let Some(real_pan) = tokens.get(stripped)
            {
                obj.insert(
                    "pan".to_owned(),
                    serde_json::Value::String(real_pan.clone()),
                );
            }
            if let Some(cvv_val) = obj.get("cvv").and_then(|v| v.as_str()).map(str::to_owned)
                && let Some(_stripped) = cvv_val
                    .strip_prefix("{{cvv:")
                    .and_then(|s| s.strip_suffix("}}"))
            {
                obj.insert(
                    "cvv".to_owned(),
                    serde_json::Value::String("123".to_owned()),
                );
            }
        }
        drop(tokens);

        let Ok(target_url) = Url::parse(&req.target_url) else {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": "bad_url" })),
            );
        };
        let Ok(upstream_resp) = state
            .http
            .post_json(&target_url, req.headers, &req.body)
            .await
        else {
            return (
                StatusCode::BAD_GATEWAY,
                Json(serde_json::json!({ "error": "upstream_transport" })),
            );
        };

        let parsed_body = serde_json::from_slice::<serde_json::Value>(&upstream_resp.body)
            .unwrap_or_else(|_| {
                serde_json::Value::String(String::from_utf8_lossy(&upstream_resp.body).into_owned())
            });

        (
            StatusCode::OK,
            Json(serde_json::json!({
                "status": upstream_resp.status,
                "body": parsed_body,
            })),
        )
    }

    let app = Router::new()
        .route("/vault/v1/proxy/forward", post(forward_handler))
        .with_state(state);
    let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0))).await?;
    let addr = listener.local_addr()?;
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let url = Url::parse(&format!("http://{addr}"))?;
    Ok((url, handle))
}

fn make_auth_req(
    token: &str,
    last4: &str,
    capture_method: CaptureMethod,
    three_ds_otp: Option<&str>,
) -> Result<AuthRequest, Box<dyn std::error::Error>> {
    let token_id = VaultTokenId::parse(token)?;
    let card = CardSummary::new(token_id, "400000", last4, CardBrand::Visa, 12, 2030)?;
    Ok(AuthRequest {
        payment_intent_id: PaymentIntentId::new(),
        attempt_id: PaymentAttemptId::new(),
        merchant_id: MerchantId::new(),
        amount: PositiveMoney::new(PositiveMinorUnits::new(10_000)?, Currency::USD),
        capture_method,
        card,
        idempotency_key: "idem_test_1".to_owned(),
        customer_email: Some("buyer@example.com".to_owned()),
        three_ds_otp: three_ds_otp.map(str::to_owned),
    })
}

#[test]
fn all_six_magic_cards_are_strictly_luhn_valid() {
    let cards = [
        MAGIC_CARD_APPROVE,
        MAGIC_CARD_SOFT_DECLINE_PRIMARY,
        MAGIC_CARD_INSUFFICIENT_FUNDS,
        MAGIC_CARD_FRAUD,
        MAGIC_CARD_3DS,
        MAGIC_CARD_TIMEOUT,
    ];
    for pan in cards {
        assert!(validate_luhn(pan), "magic card must be Luhn-valid: {pan}");
    }
}

#[tokio::test]
async fn tc01_all_six_magic_cards_plus_capture_void_refund_and_fault_injection()
-> Result<(), Box<dyn std::error::Error>> {
    let (sim_url, sim_handle) = spawn_simulator().await?;
    let (vault_url, vault_handle) = spawn_test_vault_proxy(vec![
        ("tok_approve", MAGIC_CARD_APPROVE),
        ("tok_soft", MAGIC_CARD_SOFT_DECLINE_PRIMARY),
        ("tok_funds", MAGIC_CARD_INSUFFICIENT_FUNDS),
        ("tok_fraud", MAGIC_CARD_FRAUD),
        ("tok_3ds", MAGIC_CARD_3DS),
        ("tok_timeout", MAGIC_CARD_TIMEOUT),
    ])
    .await?;

    let vault_client = VaultForwardClient::new(vault_url, "test_vault_token")?;
    let primary = PopSimulatorConnector::primary(sim_url.clone(), vault_client.clone())?;
    let backup = PopSimulatorConnector::backup(sim_url.clone(), vault_client)?;
    let direct = DirectHttpClient::new()?;

    // Healthz check
    let health = direct
        .get(&sim_url.join("/healthz")?, BTreeMap::new())
        .await?;
    assert_eq!(health.status, 200);

    // 1. 4242... Instant Approve (Manual -> Authorized, then Capture, then Partial Refund)
    let auth_req = make_auth_req("tok_approve", "4242", CaptureMethod::Manual, None)?;
    let outcome = primary.authorize(&auth_req).await?;
    let ConnectorOutcome::Authorized {
        pop_reference,
        auth_code,
        ..
    } = outcome
    else {
        return Err(format!("expected Authorized, got {outcome:?}").into());
    };
    assert_eq!(auth_code.as_deref(), Some("APPR01"));

    let cap_req = CaptureRequest {
        payment_intent_id: auth_req.payment_intent_id,
        attempt_id: PaymentAttemptId::new(),
        pop_reference: pop_reference.clone(),
        amount: PositiveMoney::new(PositiveMinorUnits::new(8_000)?, Currency::USD),
        idempotency_key: "cap_1".to_owned(),
    };
    let cap_outcome = primary.capture(&cap_req).await?;
    assert!(matches!(cap_outcome, ConnectorOutcome::Captured { .. }));

    let ref_req = RefundRequest {
        payment_intent_id: auth_req.payment_intent_id,
        refund_id: RefundId::new(),
        pop_reference: pop_reference.clone(),
        amount: PositiveMoney::new(PositiveMinorUnits::new(3_000)?, Currency::USD),
        reason: Some("partial refund".to_owned()),
        idempotency_key: "ref_1".to_owned(),
    };
    let ref_outcome = primary.refund(&ref_req).await?;
    assert!(matches!(ref_outcome, ConnectorOutcome::Refunded { .. }));

    // Also test Automatic capture + Void on another Manual auth
    let auto_req = make_auth_req("tok_approve", "4242", CaptureMethod::Automatic, None)?;
    let auto_outcome = primary.authorize(&auto_req).await?;
    assert!(matches!(
        auto_outcome,
        ConnectorOutcome::Captured {
            auth_code: Some(ref code),
            ..
        } if code == "APPR01"
    ));

    let void_auth_req = make_auth_req("tok_approve", "4242", CaptureMethod::Manual, None)?;
    let ConnectorOutcome::Authorized {
        pop_reference: void_pop_ref,
        ..
    } = primary.authorize(&void_auth_req).await?
    else {
        return Err("expected Authorized before void".into());
    };
    let void_outcome = primary
        .void(&VoidRequest {
            payment_intent_id: void_auth_req.payment_intent_id,
            attempt_id: PaymentAttemptId::new(),
            pop_reference: void_pop_ref,
            idempotency_key: "void_1".to_owned(),
        })
        .await?;
    assert!(matches!(void_outcome, ConnectorOutcome::Voided { .. }));

    // 2. 4000...0119 Soft decline on primary -> Approve on backup
    let soft_req_1 = make_auth_req("tok_soft", "0119", CaptureMethod::Automatic, None)?;
    let soft_outcome = primary.authorize(&soft_req_1).await?;
    assert!(matches!(
        soft_outcome,
        ConnectorOutcome::SoftDeclined {
            code: CanonicalDeclineCode::IssuerUnavailable,
            retryable_on_other_pop: true,
            ..
        }
    ));
    let soft_req_2 = make_auth_req("tok_soft", "0119", CaptureMethod::Automatic, None)?;
    let backup_outcome = backup.authorize(&soft_req_2).await?;
    assert!(matches!(
        backup_outcome,
        ConnectorOutcome::Captured {
            auth_code: Some(ref code),
            ..
        } if code == "APPR02"
    ));

    // 3. 4000...0002 InsufficientFunds
    let funds_req = make_auth_req("tok_funds", "0002", CaptureMethod::Automatic, None)?;
    let funds_outcome = primary.authorize(&funds_req).await?;
    assert!(matches!(
        funds_outcome,
        ConnectorOutcome::HardDeclined {
            code: CanonicalDeclineCode::InsufficientFunds,
            ..
        }
    ));

    // 4. 4000...0341 SuspectedFraud
    let fraud_req = make_auth_req("tok_fraud", "0341", CaptureMethod::Automatic, None)?;
    let fraud_outcome = primary.authorize(&fraud_req).await?;
    assert!(matches!(
        fraud_outcome,
        ConnectorOutcome::HardDeclined {
            code: CanonicalDeclineCode::SuspectedFraud,
            ..
        }
    ));

    // 5. 4000...3188 3DS2 Challenge -> OTP 123456 approves, wrong OTP declines
    let mut tds_req = make_auth_req("tok_3ds", "3188", CaptureMethod::Automatic, None)?;
    let tds_challenge = primary.authorize(&tds_req).await?;
    assert!(matches!(
        tds_challenge,
        ConnectorOutcome::Requires3ds { .. }
    ));

    tds_req.three_ds_otp = Some("000000".to_owned());
    let tds_wrong_req = make_auth_req("tok_3ds", "3188", CaptureMethod::Automatic, Some("000000"))?;
    let tds_wrong = primary.authorize(&tds_wrong_req).await?;
    assert!(matches!(
        tds_wrong,
        ConnectorOutcome::HardDeclined {
            code: CanonicalDeclineCode::AuthenticationRequired,
            ..
        }
    ));

    tds_req.three_ds_otp = Some("123456".to_owned());
    let tds_ok = primary.authorize(&tds_req).await?;
    assert!(matches!(
        tds_ok,
        ConnectorOutcome::Captured {
            auth_code: Some(ref code),
            ..
        } if code == "APPR3D"
    ));

    // 6. 4000...9995 Timeout (504 -> TimeoutAmbiguous) + Inquiry recovery (AUTHORIZED, APPR95)
    let timeout_req = make_auth_req("tok_timeout", "9995", CaptureMethod::Manual, None)?;
    let timeout_outcome = primary.authorize(&timeout_req).await?;
    assert!(matches!(
        timeout_outcome,
        ConnectorOutcome::TimeoutAmbiguous { .. }
    ));

    let inq_outcome = primary
        .inquiry(&InquiryRequest {
            payment_intent_id: timeout_req.payment_intent_id,
            attempt_id: timeout_req.attempt_id,
            pop_reference: None,
        })
        .await?;
    assert!(matches!(
        inq_outcome,
        InquiryOutcome::Authorized {
            auth_code: Some(ref code),
            ..
        } if code == "APPR95"
    ));

    // Fault injection toggle: force_503 on pop_sim_primary
    let fi_url = sim_url.join("/sim/v1/admin/fault-injection")?;
    let fi_resp = direct
        .post_json(
            &fi_url,
            BTreeMap::new(),
            &serde_json::to_value(FaultInjectionUpdate {
                provider_id: "pop_sim_primary".to_owned(),
                force_503: true,
            })?,
        )
        .await?;
    assert_eq!(fi_resp.status, 200);

    let fi_state: FaultInjectionState = direct.get(&fi_url, BTreeMap::new()).await?.json()?;
    assert_eq!(fi_state.providers.get("pop_sim_primary"), Some(&true));

    let injected_req = make_auth_req("tok_approve", "4242", CaptureMethod::Automatic, None)?;
    let injected_outcome = primary.authorize(&injected_req).await?;
    assert!(matches!(
        injected_outcome,
        ConnectorOutcome::TimeoutAmbiguous { .. }
    ));

    // Reset fault injection
    let _ = direct
        .post_json(
            &fi_url,
            BTreeMap::new(),
            &serde_json::to_value(FaultInjectionUpdate {
                provider_id: "pop_sim_primary".to_owned(),
                force_503: false,
            })?,
        )
        .await?;

    sim_handle.abort();
    vault_handle.abort();
    Ok(())
}

#[tokio::test]
async fn tc02_malformed_upstream_json_maps_to_timeout_ambiguous()
-> Result<(), Box<dyn std::error::Error>> {
    let mock_server = MockServer::start().await;

    Mock::given(method("POST"))
        .and(path("/vault/v1/proxy/forward"))
        .respond_with(ResponseTemplate::new(200).set_body_string("{broken"))
        .mount(&mock_server)
        .await;

    Mock::given(method("POST"))
        .and(path("/sim/v1/capture"))
        .respond_with(ResponseTemplate::new(200).set_body_string("{broken"))
        .mount(&mock_server)
        .await;

    let base_url = Url::parse(&mock_server.uri())?;
    let vault_client = VaultForwardClient::new(base_url.clone(), "svc_tok")?;
    let connector = PopSimulatorConnector::primary(base_url, vault_client)?;

    let auth_req = make_auth_req("tok_approve", "4242", CaptureMethod::Manual, None)?;
    let auth_outcome = connector.authorize(&auth_req).await?;
    assert!(matches!(
        auth_outcome,
        ConnectorOutcome::TimeoutAmbiguous { .. }
    ));

    let cap_outcome = connector
        .capture(&CaptureRequest {
            payment_intent_id: auth_req.payment_intent_id,
            attempt_id: PaymentAttemptId::new(),
            pop_reference: "sim_tx_123".to_owned(),
            amount: PositiveMoney::new(PositiveMinorUnits::new(500)?, Currency::USD),
            idempotency_key: "cap_broken".to_owned(),
        })
        .await?;
    assert!(matches!(
        cap_outcome,
        ConnectorOutcome::TimeoutAmbiguous { .. }
    ));

    Ok(())
}

#[tokio::test]
async fn tc03_external_idempotency_key_and_no_double_charge()
-> Result<(), Box<dyn std::error::Error>> {
    let (sim_url, sim_handle) = spawn_simulator().await?;
    let (vault_url, vault_handle) =
        spawn_test_vault_proxy(vec![("tok_approve", MAGIC_CARD_APPROVE)]).await?;

    let vault_client = VaultForwardClient::new(vault_url, "test_vault_token")?;
    let connector = PopSimulatorConnector::primary(sim_url, vault_client)?;

    let req = make_auth_req("tok_approve", "4242", CaptureMethod::Manual, None)?;
    let first = connector.authorize(&req).await?;
    let second = connector.authorize(&req).await?;

    let ConnectorOutcome::Authorized {
        pop_reference: ref1,
        ..
    } = first
    else {
        return Err("expected first call to authorize".into());
    };
    let ConnectorOutcome::Authorized {
        pop_reference: ref2,
        ..
    } = second
    else {
        return Err("expected second call to authorize idempotently".into());
    };
    assert_eq!(ref1, ref2);

    // Also verify WireMock observes Idempotency-Key header / attempt_id forwarding
    let mock_server = MockServer::start().await;
    let expected_attempt = req.attempt_id.to_string();
    Mock::given(method("POST"))
        .and(path("/sim/v1/capture"))
        .and(header("Idempotency-Key", expected_attempt.as_str()))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "status": "CAPTURED",
            "pop_reference": ref1,
            "auth_code": "APPR01",
            "captured_amount": 10000
        })))
        .expect(1)
        .mount(&mock_server)
        .await;

    let mock_url = Url::parse(&mock_server.uri())?;
    let mock_connector = PopSimulatorConnector::primary(
        mock_url.clone(),
        VaultForwardClient::new(mock_url, "svc_tok")?,
    )?;
    let cap_out = mock_connector
        .capture(&CaptureRequest {
            payment_intent_id: req.payment_intent_id,
            attempt_id: req.attempt_id,
            pop_reference: ref1,
            amount: PositiveMoney::new(PositiveMinorUnits::new(10_000)?, Currency::USD),
            idempotency_key: "ignored_in_favor_of_attempt_id".to_owned(),
        })
        .await?;
    assert!(matches!(cap_out, ConnectorOutcome::Captured { .. }));

    sim_handle.abort();
    vault_handle.abort();
    Ok(())
}

#[tokio::test]
async fn tc04_webhook_sink_captures_headers_and_raw_body() -> Result<(), Box<dyn std::error::Error>>
{
    let (sim_url, sim_handle) = spawn_simulator().await?;
    let client = DirectHttpClient::new()?;
    let sink_url = sim_url.join("/sim/webhook-sink")?;

    let mut headers = BTreeMap::new();
    headers.insert(
        "X-Aegis-Signature".to_owned(),
        "t=1765000000,v1=deadbeefcafebabe".to_owned(),
    );
    headers.insert("X-Aegis-Event-Id".to_owned(), "evt_0193a8f2".to_owned());

    let payload = serde_json::json!({
        "id": "evt_0193a8f2",
        "type": "payment_intent.succeeded",
        "data": { "amount": 10000, "currency": "USD" }
    });

    let post_resp = client.post_json(&sink_url, headers, &payload).await?;
    assert_eq!(post_resp.status, 200);

    let list_resp: WebhookSinkListResponse =
        client.get(&sink_url, BTreeMap::new()).await?.json()?;
    assert_eq!(list_resp.count, 1);

    let Some(first_evt) = list_resp.events.first() else {
        return Err("expected 1 webhook sink event".into());
    };
    assert_eq!(first_evt.event_id.as_deref(), Some("evt_0193a8f2"));
    assert_eq!(
        first_evt.signature.as_deref(),
        Some("t=1765000000,v1=deadbeefcafebabe")
    );
    assert!(first_evt.raw_body.contains("payment_intent.succeeded"));
    assert_eq!(first_evt.parsed_json, Some(payload));

    sim_handle.abort();
    Ok(())
}
