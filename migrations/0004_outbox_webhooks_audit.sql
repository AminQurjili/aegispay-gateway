-- 0004_outbox_webhooks_audit.sql
-- Transactional outbox, merchant webhook endpoints/deliveries, and tamper-evident append-only audit logs.

CREATE TYPE outbox_status AS ENUM ('PENDING', 'PROCESSING', 'DELIVERED', 'DEAD_LETTER');

CREATE TABLE outbox_events (
    id              UUID PRIMARY KEY,
    merchant_id     UUID NOT NULL REFERENCES merchants(id),
    event_type      TEXT NOT NULL,
    aggregate_id    UUID NOT NULL,
    payload         JSONB NOT NULL,
    status          outbox_status NOT NULL DEFAULT 'PENDING',
    attempts        INT NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    next_attempt_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_error      TEXT,
    delivered_at    TIMESTAMPTZ,
    created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_outbox_events_dispatch ON outbox_events(status, next_attempt_at ASC, created_at ASC);
CREATE INDEX idx_outbox_events_merchant ON outbox_events(merchant_id, created_at DESC);

CREATE TABLE webhook_endpoints (
    id                       UUID PRIMARY KEY,
    merchant_id              UUID NOT NULL REFERENCES merchants(id) ON DELETE CASCADE,
    url                      TEXT NOT NULL,
    signing_secret_encrypted TEXT NOT NULL,
    enabled_events           TEXT[] NOT NULL DEFAULT ARRAY['*']::TEXT[],
    is_active                BOOLEAN NOT NULL DEFAULT TRUE,
    created_at               TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at               TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_webhook_endpoints_merchant_active ON webhook_endpoints(merchant_id, is_active);

CREATE TABLE webhook_deliveries (
    id                    UUID PRIMARY KEY,
    outbox_event_id       UUID NOT NULL REFERENCES outbox_events(id) ON DELETE CASCADE,
    webhook_endpoint_id   UUID NOT NULL REFERENCES webhook_endpoints(id) ON DELETE CASCADE,
    attempt_number        INT NOT NULL CHECK (attempt_number > 0),
    http_status           SMALLINT,
    response_body_excerpt TEXT,
    latency_ms            INT CHECK (latency_ms IS NULL OR latency_ms >= 0),
    succeeded             BOOLEAN NOT NULL,
    error_message         TEXT,
    created_at            TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_webhook_deliveries_outbox_event ON webhook_deliveries(outbox_event_id, attempt_number ASC);
CREATE INDEX idx_webhook_deliveries_endpoint_time ON webhook_deliveries(webhook_endpoint_id, created_at DESC);

CREATE TABLE audit_logs (
    id               UUID PRIMARY KEY,
    actor_user_id    UUID REFERENCES users(id),
    actor_role       TEXT NOT NULL,
    actor_ip         TEXT,
    actor_user_agent TEXT,
    action           TEXT NOT NULL,
    resource_type    TEXT NOT NULL,
    resource_id      TEXT,
    diff             JSONB NOT NULL DEFAULT '{}'::jsonb,
    created_at       TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_audit_logs_created_at ON audit_logs(created_at DESC);
CREATE INDEX idx_audit_logs_actor ON audit_logs(actor_user_id, created_at DESC) WHERE actor_user_id IS NOT NULL;
CREATE INDEX idx_audit_logs_resource ON audit_logs(resource_type, resource_id, created_at DESC);

-- Immutability Guard: forbid UPDATE/DELETE on audit_logs
CREATE OR REPLACE FUNCTION forbid_audit_log_mutation() RETURNS TRIGGER AS $$
BEGIN
    RAISE EXCEPTION 'audit_logs is strictly append-only; updates and deletes are forbidden';
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER trg_forbid_audit_log_mutation
BEFORE UPDATE OR DELETE ON audit_logs
FOR EACH ROW EXECUTE FUNCTION forbid_audit_log_mutation();
