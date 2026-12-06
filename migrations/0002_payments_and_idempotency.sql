-- 0002_payments_and_idempotency.sql
-- Payment intents (ZERO raw PAN/CVV columns), attempts, refunds, and Stripe-grade idempotency keys.

CREATE TYPE payment_intent_status AS ENUM (
    'CREATED',
    'REQUIRES_ACTION',
    'AUTHORIZING',
    'AUTHORIZED',
    'UNKNOWN_PENDING_RECON',
    'CAPTURED',
    'PARTIALLY_CAPTURED',
    'VOIDED',
    'PARTIALLY_REFUNDED',
    'REFUNDED',
    'FAILED'
);

CREATE TYPE capture_method AS ENUM ('AUTOMATIC', 'MANUAL');

CREATE TYPE payment_attempt_status AS ENUM (
    'PENDING',
    'AUTHORIZED',
    'CAPTURED',
    'SOFT_DECLINED',
    'HARD_DECLINED',
    'TIMEOUT_AMBIGUOUS',
    'REQUIRES_3DS',
    'VOIDED'
);

CREATE TYPE refund_status AS ENUM ('PENDING', 'SUCCEEDED', 'FAILED');

CREATE TYPE idempotency_status AS ENUM ('IN_PROGRESS', 'COMPLETED', 'FAILED_RETRYABLE');

CREATE TABLE payment_intents (
    id                 UUID PRIMARY KEY,
    merchant_id        UUID NOT NULL REFERENCES merchants(id),
    amount_minor       BIGINT NOT NULL CHECK (amount_minor > 0),
    authorized_minor   BIGINT NOT NULL DEFAULT 0 CHECK (authorized_minor >= 0 AND authorized_minor <= amount_minor),
    captured_minor     BIGINT NOT NULL DEFAULT 0 CHECK (captured_minor >= 0 AND captured_minor <= amount_minor),
    refunded_minor     BIGINT NOT NULL DEFAULT 0 CHECK (refunded_minor >= 0 AND refunded_minor <= captured_minor),
    currency           CHAR(3) NOT NULL,
    capture_method     capture_method NOT NULL DEFAULT 'AUTOMATIC',
    status             payment_intent_status NOT NULL DEFAULT 'CREATED',
    client_secret_hash BYTEA,
    vault_token_id     TEXT,
    card_bin           TEXT,
    card_last4         CHAR(4),
    card_brand         TEXT,
    card_exp_month     SMALLINT CHECK (card_exp_month IS NULL OR (card_exp_month BETWEEN 1 AND 12)),
    card_exp_year      SMALLINT CHECK (card_exp_year IS NULL OR (card_exp_year BETWEEN 2000 AND 2199)),
    customer_email     TEXT,
    description        TEXT,
    metadata           JSONB NOT NULL DEFAULT '{}'::jsonb,
    next_action        JSONB,
    failure_code       TEXT,
    failure_message    TEXT,
    version            BIGINT NOT NULL DEFAULT 1 CHECK (version >= 1),
    expires_at         TIMESTAMPTZ NOT NULL,
    created_at         TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at         TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_payment_intents_merchant_created ON payment_intents(merchant_id, created_at DESC);
CREATE INDEX idx_payment_intents_merchant_status ON payment_intents(merchant_id, status, created_at DESC);
CREATE INDEX idx_payment_intents_recon_status ON payment_intents(status, updated_at ASC) WHERE status = 'UNKNOWN_PENDING_RECON';
CREATE INDEX idx_payment_intents_card_last4 ON payment_intents(merchant_id, card_last4) WHERE card_last4 IS NOT NULL;
CREATE INDEX idx_payment_intents_customer_email ON payment_intents(merchant_id, customer_email) WHERE customer_email IS NOT NULL;

CREATE TABLE payment_attempts (
    id                     UUID PRIMARY KEY,
    payment_intent_id      UUID NOT NULL REFERENCES payment_intents(id) ON DELETE CASCADE,
    attempt_number         INT NOT NULL CHECK (attempt_number > 0),
    provider_id            TEXT NOT NULL,
    status                 payment_attempt_status NOT NULL DEFAULT 'PENDING',
    pop_reference          TEXT,
    auth_code              TEXT,
    canonical_decline_code TEXT,
    raw_provider_code      TEXT,
    latency_ms             INT CHECK (latency_ms IS NULL OR latency_ms >= 0),
    created_at             TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at             TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (payment_intent_id, attempt_number)
);

CREATE INDEX idx_payment_attempts_intent ON payment_attempts(payment_intent_id, attempt_number ASC);
CREATE INDEX idx_payment_attempts_provider_status ON payment_attempts(provider_id, status, created_at DESC);

CREATE TABLE refunds (
    id                UUID PRIMARY KEY,
    payment_intent_id UUID NOT NULL REFERENCES payment_intents(id),
    merchant_id       UUID NOT NULL REFERENCES merchants(id),
    amount_minor      BIGINT NOT NULL CHECK (amount_minor > 0),
    currency          CHAR(3) NOT NULL,
    status            refund_status NOT NULL DEFAULT 'PENDING',
    reason            TEXT,
    pop_reference     TEXT,
    created_at        TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at        TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_refunds_intent ON refunds(payment_intent_id, created_at DESC);
CREATE INDEX idx_refunds_merchant_created ON refunds(merchant_id, created_at DESC);

CREATE TABLE idempotency_keys (
    merchant_id     UUID NOT NULL REFERENCES merchants(id),
    endpoint        TEXT NOT NULL,
    idempotency_key TEXT NOT NULL,
    request_hash    BYTEA NOT NULL,
    status          idempotency_status NOT NULL DEFAULT 'IN_PROGRESS',
    recovery_point  TEXT,
    response_code   SMALLINT,
    response_body   JSONB,
    locked_until    TIMESTAMPTZ NOT NULL,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (merchant_id, endpoint, idempotency_key)
);

CREATE INDEX idx_idempotency_keys_created_at ON idempotency_keys(created_at ASC);
