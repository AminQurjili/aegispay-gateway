-- 0001_core_identities.sql
-- Core identities: merchants, RBAC users, SHA-256 hashed API keys, and PoP routing configs.

CREATE TYPE merchant_status AS ENUM ('ACTIVE', 'SUSPENDED', 'ONBOARDING');

CREATE TYPE user_role AS ENUM (
    'MERCHANT_OWNER',
    'MERCHANT_FINANCE',
    'MERCHANT_DEV',
    'OPS_VIEWER',
    'OPS_RISK',
    'SUPER_ADMIN'
);

CREATE TABLE merchants (
    id                    UUID PRIMARY KEY,
    name                  TEXT NOT NULL,
    slug                  TEXT NOT NULL UNIQUE,
    status                merchant_status NOT NULL DEFAULT 'ACTIVE',
    default_currency      CHAR(3) NOT NULL DEFAULT 'USD',
    fee_bps               INT NOT NULL DEFAULT 250 CHECK (fee_bps >= 0),
    fee_fixed_minor       BIGINT NOT NULL DEFAULT 30 CHECK (fee_fixed_minor >= 0),
    auto_failover_enabled BOOLEAN NOT NULL DEFAULT TRUE,
    created_at            TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at            TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_merchants_status ON merchants(status);

CREATE TABLE users (
    id            UUID PRIMARY KEY,
    merchant_id   UUID REFERENCES merchants(id) ON DELETE SET NULL,
    email         TEXT NOT NULL UNIQUE,
    password_hash TEXT NOT NULL,
    role          user_role NOT NULL,
    is_active     BOOLEAN NOT NULL DEFAULT TRUE,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at    TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_users_merchant_id ON users(merchant_id) WHERE merchant_id IS NOT NULL;
CREATE INDEX idx_users_role ON users(role);

CREATE TABLE api_keys (
    id           UUID PRIMARY KEY,
    merchant_id  UUID NOT NULL REFERENCES merchants(id) ON DELETE CASCADE,
    name         TEXT NOT NULL,
    key_prefix   TEXT NOT NULL,
    key_hash     BYTEA NOT NULL UNIQUE,
    scopes       TEXT[] NOT NULL DEFAULT ARRAY['payments:read', 'payments:write']::TEXT[],
    revoked_at   TIMESTAMPTZ,
    last_used_at TIMESTAMPTZ,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_api_keys_merchant_id ON api_keys(merchant_id, created_at DESC);
CREATE INDEX idx_api_keys_active_hash ON api_keys(key_hash) WHERE revoked_at IS NULL;

CREATE TABLE pop_configs (
    id                   UUID PRIMARY KEY,
    provider_id          TEXT NOT NULL UNIQUE,
    display_name         TEXT NOT NULL,
    priority             INT NOT NULL CHECK (priority > 0),
    supported_currencies TEXT[] NOT NULL,
    enabled              BOOLEAN NOT NULL DEFAULT TRUE,
    cost_bps             INT NOT NULL DEFAULT 0 CHECK (cost_bps >= 0),
    cost_fixed_minor     BIGINT NOT NULL DEFAULT 0 CHECK (cost_fixed_minor >= 0),
    updated_at           TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_pop_configs_enabled_priority ON pop_configs(enabled, priority ASC);
