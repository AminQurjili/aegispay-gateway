-- scripts/seed-dev.sql
-- Deterministic, 100% idempotent development seed for AegisPay Phase 1.

BEGIN;

-- =============================================================================
-- 1. PoP Connector Configs
-- =============================================================================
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
    ),
    (
        md5('seed:pop:pop_stripe')::uuid,
        'pop_stripe',
        'Stripe PoP Adapter (Sandbox)',
        3,
        ARRAY['USD', 'EUR', 'GBP']::TEXT[],
        FALSE,
        290,
        30
    )
ON CONFLICT (provider_id) DO NOTHING;

-- =============================================================================
-- 2. Demo Merchant: Acme Global Commerce
-- =============================================================================
INSERT INTO merchants (
    id, name, slug, status, default_currency, fee_bps, fee_fixed_minor, auto_failover_enabled
) VALUES (
    '11111111-1111-7111-8111-111111111111'::uuid,
    'Acme Global Commerce',
    'acme-global',
    'ACTIVE',
    'USD',
    250,
    30,
    TRUE
)
ON CONFLICT (slug) DO NOTHING;

-- =============================================================================
-- 3. Seeded RBAC Users (Argon2id hashes)
-- =============================================================================
INSERT INTO users (id, merchant_id, email, password_hash, role, is_active) VALUES
    (
        md5('seed:user:admin@aegispay.local')::uuid,
        NULL,
        'admin@aegispay.local',
        '$argon2id$v=19$m=19456,t=2,p=1$YWVnaXNfYWRtaW5fMjAyNg$FvWF+qEYIUrFkLkaoZhff1F2k70emk/BzfSnb+qfyxI',
        'SUPER_ADMIN',
        TRUE
    ),
    (
        md5('seed:user:merchant@acme.local')::uuid,
        '11111111-1111-7111-8111-111111111111'::uuid,
        'merchant@acme.local',
        '$argon2id$v=19$m=19456,t=2,p=1$YWVnaXNfbWVyY2hfMjAyNg$r19Pwq6KSWk6uP6BnBhCJScxlrs/r7QC8qdWGwuhra4',
        'MERCHANT_OWNER',
        TRUE
    )
ON CONFLICT (email) DO NOTHING;

-- =============================================================================
-- 4. Demo Merchant API Key (sk_test_acme_dev_000000000000000000000001)
-- =============================================================================
INSERT INTO api_keys (id, merchant_id, name, key_prefix, key_hash, scopes) VALUES (
    md5('seed:apikey:acme_dev_0001')::uuid,
    '11111111-1111-7111-8111-111111111111'::uuid,
    'Acme Default Dev Key',
    'sk_test_acme_dev_',
    decode('d02ea941cf4098413185dbdd366f6470e1f3b1cce625a41883bfbf5cc04dea70', 'hex'),
    ARRAY['payments:read', 'payments:write', 'refunds:write', 'webhooks:write']::TEXT[]
)
ON CONFLICT (key_hash) DO NOTHING;

-- =============================================================================
-- 5. Demo Merchant Webhook Endpoint
-- =============================================================================
INSERT INTO webhook_endpoints (
    id, merchant_id, url, signing_secret_encrypted, enabled_events, is_active
) VALUES (
    md5('seed:webhook:acme_pop_sim_sink')::uuid,
    '11111111-1111-7111-8111-111111111111'::uuid,
    'http://pop-simulator:8090/sim/webhook-sink',
    'whsec_dev_acme_webhook_secret_0001',
    ARRAY[
        'payment_intent.succeeded',
        'payment_intent.authorized',
        'payment_intent.failed',
        'payment_intent.voided',
        'payment_intent.pending_reconciliation',
        'refund.succeeded'
    ]::TEXT[],
    TRUE
)
ON CONFLICT (id) DO NOTHING;

-- =============================================================================
-- 6. System & Merchant Ledger Accounts + Initial Zero Balances
-- =============================================================================
DO $$
DECLARE
    v_ccy        TEXT;
    v_bucket     TEXT;
    v_pop        TEXT;
    v_code       TEXT;
    v_group      TEXT;
    v_acct_id    UUID;
    v_merch_id   UUID := '11111111-1111-7111-8111-111111111111'::uuid;
BEGIN
    FOREACH v_ccy IN ARRAY ARRAY['USD', 'EUR', 'GBP', 'AED', 'KWD', 'JPY'] LOOP
        -- Sharded system revenue & PoP cost accounts (buckets 00..03)
        FOREACH v_bucket IN ARRAY ARRAY['00', '01', '02', '03'] LOOP
            v_group := 'SYS:FEE_REVENUE:' || v_ccy;
            v_code  := v_group || ':' || v_bucket;
            v_acct_id := md5('seed:acct:' || v_code)::uuid;
            INSERT INTO ledger_accounts (id, merchant_id, account_group, code, account_type, currency, allow_negative)
            VALUES (v_acct_id, NULL, v_group, v_code, 'REVENUE', v_ccy, FALSE)
            ON CONFLICT (code) DO NOTHING;
            INSERT INTO ledger_balances (account_id, pending_minor, posted_minor, version)
            VALUES (v_acct_id, 0, 0, 0)
            ON CONFLICT (account_id) DO NOTHING;

            v_group := 'SYS:POP_COST:' || v_ccy;
            v_code  := v_group || ':' || v_bucket;
            v_acct_id := md5('seed:acct:' || v_code)::uuid;
            INSERT INTO ledger_accounts (id, merchant_id, account_group, code, account_type, currency, allow_negative)
            VALUES (v_acct_id, NULL, v_group, v_code, 'EXPENSE', v_ccy, FALSE)
            ON CONFLICT (code) DO NOTHING;
            INSERT INTO ledger_balances (account_id, pending_minor, posted_minor, version)
            VALUES (v_acct_id, 0, 0, 0)
            ON CONFLICT (account_id) DO NOTHING;

            FOREACH v_pop IN ARRAY ARRAY['pop_sim_primary', 'pop_sim_backup', 'pop_stripe'] LOOP
                v_group := 'ACQ:' || v_pop || ':RECEIVABLE:' || v_ccy;
                v_code  := v_group || ':' || v_bucket;
                v_acct_id := md5('seed:acct:' || v_code)::uuid;
                INSERT INTO ledger_accounts (id, merchant_id, account_group, code, account_type, currency, allow_negative)
                VALUES (v_acct_id, NULL, v_group, v_code, 'ASSET', v_ccy, FALSE)
                ON CONFLICT (code) DO NOTHING;
                INSERT INTO ledger_balances (account_id, pending_minor, posted_minor, version)
                VALUES (v_acct_id, 0, 0, 0)
                ON CONFLICT (account_id) DO NOTHING;
            END LOOP;
        END LOOP;

        -- System Suspense Account
        v_group := 'SYS:SUSPENSE:' || v_ccy;
        v_code  := v_group;
        v_acct_id := md5('seed:acct:' || v_code)::uuid;
        INSERT INTO ledger_accounts (id, merchant_id, account_group, code, account_type, currency, allow_negative)
        VALUES (v_acct_id, NULL, v_group, v_code, 'ASSET', v_ccy, TRUE)
        ON CONFLICT (code) DO NOTHING;
        INSERT INTO ledger_balances (account_id, pending_minor, posted_minor, version)
        VALUES (v_acct_id, 0, 0, 0)
        ON CONFLICT (account_id) DO NOTHING;
    END LOOP;

    -- Merchant PENDING & PAYABLE accounts for USD, EUR, GBP
    FOREACH v_ccy IN ARRAY ARRAY['USD', 'EUR', 'GBP'] LOOP
        v_group := 'MERCH:' || v_merch_id::text || ':PENDING:' || v_ccy;
        v_acct_id := md5('seed:acct:' || v_group)::uuid;
        INSERT INTO ledger_accounts (id, merchant_id, account_group, code, account_type, currency, allow_negative)
        VALUES (v_acct_id, v_merch_id, v_group, v_group, 'LIABILITY', v_ccy, FALSE)
        ON CONFLICT (code) DO NOTHING;
        INSERT INTO ledger_balances (account_id, pending_minor, posted_minor, version)
        VALUES (v_acct_id, 0, 0, 0)
        ON CONFLICT (account_id) DO NOTHING;

        v_group := 'MERCH:' || v_merch_id::text || ':PAYABLE:' || v_ccy;
        v_acct_id := md5('seed:acct:' || v_group)::uuid;
        INSERT INTO ledger_accounts (id, merchant_id, account_group, code, account_type, currency, allow_negative)
        VALUES (v_acct_id, v_merch_id, v_group, v_group, 'LIABILITY', v_ccy, FALSE)
        ON CONFLICT (code) DO NOTHING;
        INSERT INTO ledger_balances (account_id, pending_minor, posted_minor, version)
        VALUES (v_acct_id, 0, 0, 0)
        ON CONFLICT (account_id) DO NOTHING;
    END LOOP;
END $$;

-- =============================================================================
-- 7. 12 Balanced Sample Transactions + Attempts + Refunds + Ledger Journals
-- =============================================================================
DO $$
DECLARE
    v_merch_id UUID := '11111111-1111-7111-8111-111111111111'::uuid;

    -- Helper procedure-like inline posting via a temporary function isn't needed;
    -- we define a small helper block using pg_temp function for clean DRY seeding!
BEGIN
    CREATE OR REPLACE FUNCTION pg_temp.seed_post_entry(
        p_journal_id UUID,
        p_acct_code  TEXT,
        p_direction  entry_direction,
        p_amount     BIGINT,
        p_currency   CHAR(3),
        p_j_status   journal_status,
        p_seq        INT
    ) RETURNS VOID AS $fn$
    DECLARE
        v_acct_id   UUID;
        v_acct_type account_type;
        v_delta     BIGINT;
    BEGIN
        SELECT id, account_type INTO v_acct_id, v_acct_type
        FROM ledger_accounts
        WHERE code = p_acct_code;

        IF v_acct_id IS NULL THEN
            RAISE EXCEPTION 'Seed missing ledger account %', p_acct_code;
        END IF;

        INSERT INTO ledger_entries (id, journal_id, account_id, direction, amount_minor, currency)
        VALUES (
            md5('seed:entry:' || p_journal_id::text || ':' || p_seq::text)::uuid,
            p_journal_id,
            v_acct_id,
            p_direction,
            p_amount,
            p_currency
        );

        -- Normal balance sign convention:
        -- ASSET & EXPENSE increase on DEBIT, decrease on CREDIT
        -- LIABILITY, EQUITY & REVENUE increase on CREDIT, decrease on DEBIT
        IF v_acct_type IN ('ASSET', 'EXPENSE') THEN
            v_delta := CASE WHEN p_direction = 'DEBIT' THEN p_amount ELSE -p_amount END;
        ELSE
            v_delta := CASE WHEN p_direction = 'CREDIT' THEN p_amount ELSE -p_amount END;
        END IF;

        IF p_j_status = 'PENDING' THEN
            UPDATE ledger_balances
            SET pending_minor = pending_minor + v_delta,
                version       = version + 1,
                updated_at    = now()
            WHERE account_id = v_acct_id;
        ELSIF p_j_status = 'POSTED' THEN
            UPDATE ledger_balances
            SET posted_minor = posted_minor + v_delta,
                version      = version + 1,
                updated_at   = now()
            WHERE account_id = v_acct_id;
        END IF;
    END;
    $fn$ LANGUAGE plpgsql;

    CREATE OR REPLACE FUNCTION pg_temp.seed_post_capture_flow(
        p_intent_id    UUID,
        p_pop_id       TEXT,
        p_bucket       TEXT,
        p_currency     CHAR(3),
        p_gross        BIGINT,
        p_fee          BIGINT,
        p_pop_cost     BIGINT,
        p_tag          TEXT
    ) RETURNS VOID AS $fn$
    DECLARE
        v_merch_id     UUID := '11111111-1111-7111-8111-111111111111'::uuid;
        v_acq_acct     TEXT := 'ACQ:' || p_pop_id || ':RECEIVABLE:' || p_currency || ':' || p_bucket;
        v_pend_acct    TEXT := 'MERCH:' || v_merch_id::text || ':PENDING:' || p_currency;
        v_pay_acct     TEXT := 'MERCH:' || v_merch_id::text || ':PAYABLE:' || p_currency;
        v_fee_acct     TEXT := 'SYS:FEE_REVENUE:' || p_currency || ':' || p_bucket;
        v_cost_acct    TEXT := 'SYS:POP_COST:' || p_currency || ':' || p_bucket;
        v_j_auth       UUID := md5('seed:journal:' || p_tag || ':auth')::uuid;
        v_j_rel        UUID := md5('seed:journal:' || p_tag || ':rel')::uuid;
        v_j_cap        UUID := md5('seed:journal:' || p_tag || ':cap')::uuid;
    BEGIN
        IF NOT EXISTS (SELECT 1 FROM ledger_journals WHERE idempotency_key = 'seed:' || p_tag || ':auth') THEN
            INSERT INTO ledger_journals (id, idempotency_key, payment_intent_id, event_type, status, description)
            VALUES (v_j_auth, 'seed:' || p_tag || ':auth', p_intent_id, 'AUTH_HOLD', 'PENDING', 'Seed auth hold');
            PERFORM pg_temp.seed_post_entry(v_j_auth, v_acq_acct, 'DEBIT', p_gross, p_currency, 'PENDING', 1);
            PERFORM pg_temp.seed_post_entry(v_j_auth, v_pend_acct, 'CREDIT', p_gross, p_currency, 'PENDING', 2);
        END IF;

        IF NOT EXISTS (SELECT 1 FROM ledger_journals WHERE idempotency_key = 'seed:' || p_tag || ':rel') THEN
            INSERT INTO ledger_journals (id, idempotency_key, payment_intent_id, reverses_journal_id, event_type, status, description)
            VALUES (v_j_rel, 'seed:' || p_tag || ':rel', p_intent_id, v_j_auth, 'AUTH_RELEASE', 'PENDING', 'Release auth hold on capture');
            PERFORM pg_temp.seed_post_entry(v_j_rel, v_pend_acct, 'DEBIT', p_gross, p_currency, 'PENDING', 1);
            PERFORM pg_temp.seed_post_entry(v_j_rel, v_acq_acct, 'CREDIT', p_gross, p_currency, 'PENDING', 2);
        END IF;

        IF NOT EXISTS (SELECT 1 FROM ledger_journals WHERE idempotency_key = 'seed:' || p_tag || ':cap') THEN
            INSERT INTO ledger_journals (id, idempotency_key, payment_intent_id, event_type, status, description)
            VALUES (v_j_cap, 'seed:' || p_tag || ':cap', p_intent_id, 'CAPTURE', 'POSTED', 'Seed capture settlement');
            PERFORM pg_temp.seed_post_entry(v_j_cap, v_acq_acct, 'DEBIT', p_gross, p_currency, 'POSTED', 1);
            PERFORM pg_temp.seed_post_entry(v_j_cap, v_pay_acct, 'CREDIT', p_gross - p_fee, p_currency, 'POSTED', 2);
            PERFORM pg_temp.seed_post_entry(v_j_cap, v_fee_acct, 'CREDIT', p_fee, p_currency, 'POSTED', 3);
            PERFORM pg_temp.seed_post_entry(v_j_cap, v_cost_acct, 'DEBIT', p_pop_cost, p_currency, 'POSTED', 4);
            PERFORM pg_temp.seed_post_entry(v_j_cap, v_acq_acct, 'CREDIT', p_pop_cost, p_currency, 'POSTED', 5);
        END IF;
    END;
    $fn$ LANGUAGE plpgsql;

    -- Insert all 12 sample payment_intents idempotently
    INSERT INTO payment_intents (
        id, merchant_id, amount_minor, authorized_minor, captured_minor, refunded_minor,
        currency, capture_method, status, client_secret_hash, vault_token_id,
        card_bin, card_last4, card_brand, card_exp_month, card_exp_year,
        customer_email, description, metadata, failure_code, failure_message,
        version, expires_at, created_at, updated_at
    ) VALUES
        -- TX-01: CAPTURED USD ($100.00)
        (
            md5('seed:pi:01')::uuid, v_merch_id, 10000, 10000, 10000, 0,
            'USD', 'AUTOMATIC', 'CAPTURED', decode(md5('seed:cs:01'), 'hex'), 'tok_seed_visa_4242',
            '424242', '4242', 'VISA', 12, 2029,
            'alice@example.com', 'Enterprise API Plan - Monthly', '{"order_id":"ORD-1001"}'::jsonb, NULL, NULL,
            2, now() + interval '7 days', now() - interval '6 hours', now() - interval '6 hours'
        ),
        -- TX-02: CAPTURED USD ($250.00)
        (
            md5('seed:pi:02')::uuid, v_merch_id, 25000, 25000, 25000, 0,
            'USD', 'AUTOMATIC', 'CAPTURED', decode(md5('seed:cs:02'), 'hex'), 'tok_seed_mc_5555',
            '555555', '4444', 'MASTERCARD', 10, 2028,
            'bob@example.com', 'Annual Pro License', '{"order_id":"ORD-1002"}'::jsonb, NULL, NULL,
            2, now() + interval '7 days', now() - interval '5 hours', now() - interval '5 hours'
        ),
        -- TX-03: CAPTURED EUR (€80.00) via soft-decline failover to pop_sim_backup
        (
            md5('seed:pi:03')::uuid, v_merch_id, 8000, 8000, 8000, 0,
            'EUR', 'AUTOMATIC', 'CAPTURED', decode(md5('seed:cs:03'), 'hex'), 'tok_seed_visa_0119',
            '400000', '0119', 'VISA', 8, 2028,
            'claire@example.eu', 'EU Cloud Add-on', '{"order_id":"ORD-1003","failover":true}'::jsonb, NULL, NULL,
            2, now() + interval '7 days', now() - interval '4 hours', now() - interval '4 hours'
        ),
        -- TX-04: CAPTURED GBP (£150.00) manual auth then capture
        (
            md5('seed:pi:04')::uuid, v_merch_id, 15000, 15000, 15000, 0,
            'GBP', 'MANUAL', 'CAPTURED', decode(md5('seed:cs:04'), 'hex'), 'tok_seed_visa_4242',
            '424242', '4242', 'VISA', 5, 2030,
            'david@example.co.uk', 'UK Hardware Kit', '{"order_id":"ORD-1004"}'::jsonb, NULL, NULL,
            3, now() + interval '7 days', now() - interval '3 hours', now() - interval '2 hours 50 minutes'
        ),
        -- TX-05: AUTHORIZED USD ($120.00)
        (
            md5('seed:pi:05')::uuid, v_merch_id, 12000, 12000, 0, 0,
            'USD', 'MANUAL', 'AUTHORIZED', decode(md5('seed:cs:05'), 'hex'), 'tok_seed_amex_0005',
            '378282', '0005', 'AMEX', 11, 2028,
            'elena@example.com', 'Hotel Deposit Hold', '{"order_id":"ORD-1005"}'::jsonb, NULL, NULL,
            2, now() + interval '7 days', now() - interval '2 hours', now() - interval '2 hours'
        ),
        -- TX-06: AUTHORIZED EUR (€65.00)
        (
            md5('seed:pi:06')::uuid, v_merch_id, 6500, 6500, 0, 0,
            'EUR', 'MANUAL', 'AUTHORIZED', decode(md5('seed:cs:06'), 'hex'), 'tok_seed_mc_4444',
            '555555', '4444', 'MASTERCARD', 7, 2029,
            'franck@example.fr', 'Car Rental Pre-Auth', '{"order_id":"ORD-1006"}'::jsonb, NULL, NULL,
            2, now() + interval '7 days', now() - interval '90 minutes', now() - interval '90 minutes'
        ),
        -- TX-07: FAILED USD ($75.00)
        (
            md5('seed:pi:07')::uuid, v_merch_id, 7500, 0, 0, 0,
            'USD', 'AUTOMATIC', 'FAILED', decode(md5('seed:cs:07'), 'hex'), 'tok_seed_visa_0069',
            '400000', '0069', 'VISA', 1, 2025,
            'grace@example.com', 'Expired Card Checkout', '{"order_id":"ORD-1007"}'::jsonb, 'EXPIRED_CARD', 'The card has expired.',
            2, now() + interval '7 days', now() - interval '80 minutes', now() - interval '80 minutes'
        ),
        -- TX-08: FAILED GBP (£42.00)
        (
            md5('seed:pi:08')::uuid, v_merch_id, 4200, 0, 0, 0,
            'GBP', 'AUTOMATIC', 'FAILED', decode(md5('seed:cs:08'), 'hex'), 'tok_seed_visa_0019',
            '400000', '0019', 'VISA', 9, 2028,
            'henry@example.co.uk', 'High-Risk Declined Order', '{"order_id":"ORD-1008"}'::jsonb, 'SUSPECTED_FRAUD', 'Transaction declined due to suspected fraud.',
            2, now() + interval '7 days', now() - interval '70 minutes', now() - interval '70 minutes'
        ),
        -- TX-09: REFUNDED USD ($100.00 -> $100.00 refunded)
        (
            md5('seed:pi:09')::uuid, v_merch_id, 10000, 10000, 10000, 10000,
            'USD', 'AUTOMATIC', 'REFUNDED', decode(md5('seed:cs:09'), 'hex'), 'tok_seed_visa_4242',
            '424242', '4242', 'VISA', 4, 2029,
            'ivan@example.com', 'Cancelled SaaS Seat', '{"order_id":"ORD-1009"}'::jsonb, NULL, NULL,
            3, now() + interval '7 days', now() - interval '60 minutes', now() - interval '45 minutes'
        ),
        -- TX-10: PARTIALLY_REFUNDED USD ($200.00 -> $50.00 refunded)
        (
            md5('seed:pi:10')::uuid, v_merch_id, 20000, 20000, 20000, 5000,
            'USD', 'AUTOMATIC', 'PARTIALLY_REFUNDED', decode(md5('seed:cs:10'), 'hex'), 'tok_seed_mc_4444',
            '555555', '4444', 'MASTERCARD', 6, 2029,
            'julia@example.com', 'Partial Item Return', '{"order_id":"ORD-1010"}'::jsonb, NULL, NULL,
            3, now() + interval '7 days', now() - interval '50 minutes', now() - interval '35 minutes'
        ),
        -- TX-11: VOIDED USD ($90.00)
        (
            md5('seed:pi:11')::uuid, v_merch_id, 9000, 9000, 0, 0,
            'USD', 'MANUAL', 'VOIDED', decode(md5('seed:cs:11'), 'hex'), 'tok_seed_visa_4242',
            '424242', '4242', 'VISA', 3, 2029,
            'kevin@example.com', 'Released Pre-Authorization', '{"order_id":"ORD-1011"}'::jsonb, NULL, NULL,
            3, now() + interval '7 days', now() - interval '40 minutes', now() - interval '25 minutes'
        ),
        -- TX-12: UNKNOWN_PENDING_RECON USD ($175.00)
        (
            md5('seed:pi:12')::uuid, v_merch_id, 17500, 0, 0, 0,
            'USD', 'AUTOMATIC', 'UNKNOWN_PENDING_RECON', decode(md5('seed:cs:12'), 'hex'), 'tok_seed_visa_9995',
            '400000', '9995', 'VISA', 12, 2029,
            'liam@example.com', 'Ambiguous Upstream Timeout Order', '{"order_id":"ORD-1012"}'::jsonb, NULL, NULL,
            2, now() + interval '7 days', now() - interval '2 minutes', now() - interval '2 minutes'
        )
    ON CONFLICT (id) DO NOTHING;

    -- Matching payment_attempts
    INSERT INTO payment_attempts (
        id, payment_intent_id, attempt_number, provider_id, status,
        pop_reference, auth_code, canonical_decline_code, raw_provider_code, latency_ms
    ) VALUES
        (md5('seed:pa:01:1')::uuid, md5('seed:pi:01')::uuid, 1, 'pop_sim_primary', 'CAPTURED', 'sim_ref_01', 'AUTH01', NULL, '00', 42),
        (md5('seed:pa:02:1')::uuid, md5('seed:pi:02')::uuid, 1, 'pop_sim_primary', 'CAPTURED', 'sim_ref_02', 'AUTH02', NULL, '00', 38),
        (md5('seed:pa:03:1')::uuid, md5('seed:pi:03')::uuid, 1, 'pop_sim_primary', 'SOFT_DECLINED', 'sim_ref_03a', NULL, 'ISSUER_UNAVAILABLE', '51', 55),
        (md5('seed:pa:03:2')::uuid, md5('seed:pi:03')::uuid, 2, 'pop_sim_backup', 'CAPTURED', 'sim_ref_03b', 'AUTH03', NULL, '00', 61),
        (md5('seed:pa:04:1')::uuid, md5('seed:pi:04')::uuid, 1, 'pop_sim_primary', 'CAPTURED', 'sim_ref_04', 'AUTH04', NULL, '00', 49),
        (md5('seed:pa:05:1')::uuid, md5('seed:pi:05')::uuid, 1, 'pop_sim_primary', 'AUTHORIZED', 'sim_ref_05', 'AUTH05', NULL, '00', 37),
        (md5('seed:pa:06:1')::uuid, md5('seed:pi:06')::uuid, 1, 'pop_sim_primary', 'AUTHORIZED', 'sim_ref_06', 'AUTH06', NULL, '00', 44),
        (md5('seed:pa:07:1')::uuid, md5('seed:pi:07')::uuid, 1, 'pop_sim_primary', 'HARD_DECLINED', 'sim_ref_07', NULL, 'EXPIRED_CARD', '54', 33),
        (md5('seed:pa:08:1')::uuid, md5('seed:pi:08')::uuid, 1, 'pop_sim_primary', 'HARD_DECLINED', 'sim_ref_08', NULL, 'SUSPECTED_FRAUD', '59', 41),
        (md5('seed:pa:09:1')::uuid, md5('seed:pi:09')::uuid, 1, 'pop_sim_primary', 'CAPTURED', 'sim_ref_09', 'AUTH09', NULL, '00', 40),
        (md5('seed:pa:10:1')::uuid, md5('seed:pi:10')::uuid, 1, 'pop_sim_primary', 'CAPTURED', 'sim_ref_10', 'AUTH10', NULL, '00', 45),
        (md5('seed:pa:11:1')::uuid, md5('seed:pi:11')::uuid, 1, 'pop_sim_primary', 'VOIDED', 'sim_ref_11', 'AUTH11', NULL, '00', 36),
        (md5('seed:pa:12:1')::uuid, md5('seed:pi:12')::uuid, 1, 'pop_sim_primary', 'TIMEOUT_AMBIGUOUS', NULL, NULL, NULL, '504', 12000)
    ON CONFLICT (id) DO NOTHING;

    -- Matching refunds for TX-09 (full) and TX-10 (partial)
    INSERT INTO refunds (
        id, payment_intent_id, merchant_id, amount_minor, currency, status, reason, pop_reference
    ) VALUES
        (md5('seed:ref:09')::uuid, md5('seed:pi:09')::uuid, v_merch_id, 10000, 'USD', 'SUCCEEDED', 'requested_by_customer', 'sim_refund_09'),
        (md5('seed:ref:10')::uuid, md5('seed:pi:10')::uuid, v_merch_id, 5000, 'USD', 'SUCCEEDED', 'partial_return', 'sim_refund_10')
    ON CONFLICT (id) DO NOTHING;

    -- Balanced Ledger Journals & Entries
    -- TX-01 CAPTURED USD 10000 (fee 280, pop_cost 190)
    PERFORM pg_temp.seed_post_capture_flow(md5('seed:pi:01')::uuid, 'pop_sim_primary', '00', 'USD', 10000, 280, 190, 'tx01');
    -- TX-02 CAPTURED USD 25000 (fee 655, pop_cost 460)
    PERFORM pg_temp.seed_post_capture_flow(md5('seed:pi:02')::uuid, 'pop_sim_primary', '01', 'USD', 25000, 655, 460, 'tx02');
    -- TX-03 CAPTURED EUR 8000 via pop_sim_backup (fee 230, pop_cost 171)
    PERFORM pg_temp.seed_post_capture_flow(md5('seed:pi:03')::uuid, 'pop_sim_backup', '02', 'EUR', 8000, 230, 171, 'tx03');
    -- TX-04 CAPTURED GBP 15000 (fee 405, pop_cost 280)
    PERFORM pg_temp.seed_post_capture_flow(md5('seed:pi:04')::uuid, 'pop_sim_primary', '03', 'GBP', 15000, 405, 280, 'tx04');

    -- TX-05 AUTHORIZED USD 12000 (pending hold)
    IF NOT EXISTS (SELECT 1 FROM ledger_journals WHERE idempotency_key = 'seed:tx05:auth') THEN
        INSERT INTO ledger_journals (id, idempotency_key, payment_intent_id, event_type, status, description)
        VALUES (md5('seed:journal:tx05:auth')::uuid, 'seed:tx05:auth', md5('seed:pi:05')::uuid, 'AUTH_HOLD', 'PENDING', 'Seed auth hold USD');
        PERFORM pg_temp.seed_post_entry(md5('seed:journal:tx05:auth')::uuid, 'ACQ:pop_sim_primary:RECEIVABLE:USD:00', 'DEBIT', 12000, 'USD', 'PENDING', 1);
        PERFORM pg_temp.seed_post_entry(md5('seed:journal:tx05:auth')::uuid, 'MERCH:' || v_merch_id::text || ':PENDING:USD', 'CREDIT', 12000, 'USD', 'PENDING', 2);
    END IF;

    -- TX-06 AUTHORIZED EUR 6500 (pending hold)
    IF NOT EXISTS (SELECT 1 FROM ledger_journals WHERE idempotency_key = 'seed:tx06:auth') THEN
        INSERT INTO ledger_journals (id, idempotency_key, payment_intent_id, event_type, status, description)
        VALUES (md5('seed:journal:tx06:auth')::uuid, 'seed:tx06:auth', md5('seed:pi:06')::uuid, 'AUTH_HOLD', 'PENDING', 'Seed auth hold EUR');
        PERFORM pg_temp.seed_post_entry(md5('seed:journal:tx06:auth')::uuid, 'ACQ:pop_sim_primary:RECEIVABLE:EUR:01', 'DEBIT', 6500, 'EUR', 'PENDING', 1);
        PERFORM pg_temp.seed_post_entry(md5('seed:journal:tx06:auth')::uuid, 'MERCH:' || v_merch_id::text || ':PENDING:EUR', 'CREDIT', 6500, 'EUR', 'PENDING', 2);
    END IF;

    -- TX-09 REFUNDED USD 10000 (capture + full refund)
    PERFORM pg_temp.seed_post_capture_flow(md5('seed:pi:09')::uuid, 'pop_sim_primary', '02', 'USD', 10000, 280, 190, 'tx09');
    IF NOT EXISTS (SELECT 1 FROM ledger_journals WHERE idempotency_key = 'seed:tx09:refund') THEN
        INSERT INTO ledger_journals (id, idempotency_key, payment_intent_id, event_type, status, description)
        VALUES (md5('seed:journal:tx09:refund')::uuid, 'seed:tx09:refund', md5('seed:pi:09')::uuid, 'REFUND', 'POSTED', 'Seed full refund');
        PERFORM pg_temp.seed_post_entry(md5('seed:journal:tx09:refund')::uuid, 'MERCH:' || v_merch_id::text || ':PAYABLE:USD', 'DEBIT', 10000, 'USD', 'POSTED', 1);
        PERFORM pg_temp.seed_post_entry(md5('seed:journal:tx09:refund')::uuid, 'ACQ:pop_sim_primary:RECEIVABLE:USD:02', 'CREDIT', 10000, 'USD', 'POSTED', 2);
    END IF;

    -- TX-10 PARTIALLY_REFUNDED USD 20000 (fee 530, pop_cost 370) + partial refund 5000
    PERFORM pg_temp.seed_post_capture_flow(md5('seed:pi:10')::uuid, 'pop_sim_primary', '03', 'USD', 20000, 530, 370, 'tx10');
    IF NOT EXISTS (SELECT 1 FROM ledger_journals WHERE idempotency_key = 'seed:tx10:refund') THEN
        INSERT INTO ledger_journals (id, idempotency_key, payment_intent_id, event_type, status, description)
        VALUES (md5('seed:journal:tx10:refund')::uuid, 'seed:tx10:refund', md5('seed:pi:10')::uuid, 'REFUND', 'POSTED', 'Seed partial refund');
        PERFORM pg_temp.seed_post_entry(md5('seed:journal:tx10:refund')::uuid, 'MERCH:' || v_merch_id::text || ':PAYABLE:USD', 'DEBIT', 5000, 'USD', 'POSTED', 1);
        PERFORM pg_temp.seed_post_entry(md5('seed:journal:tx10:refund')::uuid, 'ACQ:pop_sim_primary:RECEIVABLE:USD:03', 'CREDIT', 5000, 'USD', 'POSTED', 2);
    END IF;

    -- TX-11 VOIDED USD 9000 (auth hold + void reversal)
    IF NOT EXISTS (SELECT 1 FROM ledger_journals WHERE idempotency_key = 'seed:tx11:auth') THEN
        INSERT INTO ledger_journals (id, idempotency_key, payment_intent_id, event_type, status, description)
        VALUES (md5('seed:journal:tx11:auth')::uuid, 'seed:tx11:auth', md5('seed:pi:11')::uuid, 'AUTH_HOLD', 'PENDING', 'Seed auth hold before void');
        PERFORM pg_temp.seed_post_entry(md5('seed:journal:tx11:auth')::uuid, 'ACQ:pop_sim_primary:RECEIVABLE:USD:00', 'DEBIT', 9000, 'USD', 'PENDING', 1);
        PERFORM pg_temp.seed_post_entry(md5('seed:journal:tx11:auth')::uuid, 'MERCH:' || v_merch_id::text || ':PENDING:USD', 'CREDIT', 9000, 'USD', 'PENDING', 2);
    END IF;
    IF NOT EXISTS (SELECT 1 FROM ledger_journals WHERE idempotency_key = 'seed:tx11:void') THEN
        INSERT INTO ledger_journals (id, idempotency_key, payment_intent_id, reverses_journal_id, event_type, status, description)
        VALUES (
            md5('seed:journal:tx11:void')::uuid, 'seed:tx11:void', md5('seed:pi:11')::uuid,
            md5('seed:journal:tx11:auth')::uuid, 'AUTH_VOID', 'PENDING', 'Seed auth void'
        );
        PERFORM pg_temp.seed_post_entry(md5('seed:journal:tx11:void')::uuid, 'MERCH:' || v_merch_id::text || ':PENDING:USD', 'DEBIT', 9000, 'USD', 'PENDING', 1);
        PERFORM pg_temp.seed_post_entry(md5('seed:journal:tx11:void')::uuid, 'ACQ:pop_sim_primary:RECEIVABLE:USD:00', 'CREDIT', 9000, 'USD', 'PENDING', 2);
    END IF;
END $$;

-- =============================================================================
-- 8. Sample Append-Only Audit Logs
-- =============================================================================
INSERT INTO audit_logs (
    id, actor_user_id, actor_role, actor_ip, actor_user_agent, action, resource_type, resource_id, diff
) VALUES
    (
        md5('seed:audit:01')::uuid,
        md5('seed:user:admin@aegispay.local')::uuid,
        'SUPER_ADMIN',
        '127.0.0.1',
        'AegisPay-Bootstrap/1.0',
        'MERCHANT_ONBOARDED',
        'merchant',
        '11111111-1111-7111-8111-111111111111',
        '{"after":{"slug":"acme-global","status":"ACTIVE","fee_bps":250,"fee_fixed_minor":30}}'::jsonb
    ),
    (
        md5('seed:audit:02')::uuid,
        md5('seed:user:merchant@acme.local')::uuid,
        'MERCHANT_OWNER',
        '127.0.0.1',
        'AegisPay-Bootstrap/1.0',
        'API_KEY_CREATED',
        'api_key',
        md5('seed:apikey:acme_dev_0001')::uuid::text,
        '{"after":{"key_prefix":"sk_test_acme_dev_","scopes":["payments:read","payments:write","refunds:write","webhooks:write"]}}'::jsonb
    ),
    (
        md5('seed:audit:03')::uuid,
        md5('seed:user:admin@aegispay.local')::uuid,
        'SUPER_ADMIN',
        '127.0.0.1',
        'AegisPay-Bootstrap/1.0',
        'POP_CONFIG_ENABLED',
        'pop_config',
        'pop_sim_primary',
        '{"after":{"priority":1,"enabled":true,"cost_bps":180,"cost_fixed_minor":10}}'::jsonb
    )
ON CONFLICT (id) DO NOTHING;

COMMIT;
