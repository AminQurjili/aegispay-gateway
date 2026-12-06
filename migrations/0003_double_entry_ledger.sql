-- 0003_double_entry_ledger.sql
-- Double-entry accounting ledger with strict append-only immutability and deferred zero-sum triggers.

CREATE TYPE account_type AS ENUM ('ASSET', 'LIABILITY', 'EQUITY', 'REVENUE', 'EXPENSE');
CREATE TYPE entry_direction AS ENUM ('DEBIT', 'CREDIT');
CREATE TYPE journal_status AS ENUM ('PENDING', 'POSTED', 'VOIDED');

CREATE TABLE ledger_accounts (
    id             UUID PRIMARY KEY,
    merchant_id    UUID REFERENCES merchants(id),
    account_group  TEXT NOT NULL,
    code           TEXT NOT NULL UNIQUE,
    account_type   account_type NOT NULL,
    currency       CHAR(3) NOT NULL,
    allow_negative BOOLEAN NOT NULL DEFAULT FALSE,
    created_at     TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_ledger_accounts_merchant ON ledger_accounts(merchant_id) WHERE merchant_id IS NOT NULL;
CREATE INDEX idx_ledger_accounts_group ON ledger_accounts(account_group);

CREATE TABLE ledger_journals (
    id                  UUID PRIMARY KEY,
    idempotency_key     TEXT NOT NULL UNIQUE,
    payment_intent_id   UUID REFERENCES payment_intents(id),
    reverses_journal_id UUID REFERENCES ledger_journals(id),
    event_type          TEXT NOT NULL,
    status              journal_status NOT NULL,
    description         TEXT NOT NULL DEFAULT '',
    created_at          TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_ledger_journals_intent ON ledger_journals(payment_intent_id) WHERE payment_intent_id IS NOT NULL;
CREATE INDEX idx_ledger_journals_created ON ledger_journals(created_at DESC);

CREATE TABLE ledger_entries (
    id           UUID PRIMARY KEY,
    journal_id   UUID NOT NULL REFERENCES ledger_journals(id),
    account_id   UUID NOT NULL REFERENCES ledger_accounts(id),
    direction    entry_direction NOT NULL,
    amount_minor BIGINT NOT NULL CHECK (amount_minor > 0),
    currency     CHAR(3) NOT NULL,
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX idx_ledger_entries_journal ON ledger_entries(journal_id);
CREATE INDEX idx_ledger_entries_account_time ON ledger_entries(account_id, created_at DESC);

CREATE TABLE ledger_balances (
    account_id    UUID PRIMARY KEY REFERENCES ledger_accounts(id),
    pending_minor BIGINT NOT NULL DEFAULT 0,
    posted_minor  BIGINT NOT NULL DEFAULT 0,
    version       BIGINT NOT NULL DEFAULT 0,
    updated_at    TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- Immutability Guard 1: forbid UPDATE/DELETE on ledger_entries
CREATE OR REPLACE FUNCTION forbid_ledger_entry_mutation() RETURNS TRIGGER AS $$
BEGIN
    RAISE EXCEPTION 'ledger_entries is strictly append-only; use a reversal journal';
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER trg_forbid_ledger_entry_mutation
BEFORE UPDATE OR DELETE ON ledger_entries
FOR EACH ROW EXECUTE FUNCTION forbid_ledger_entry_mutation();

-- Immutability Guard 2: forbid UPDATE/DELETE on POSTED ledger_journals
CREATE OR REPLACE FUNCTION forbid_posted_journal_mutation() RETURNS TRIGGER AS $$
BEGIN
    IF OLD.status = 'POSTED' THEN
        RAISE EXCEPTION 'POSTED ledger_journals row % is immutable; use a reversal journal', OLD.id;
    END IF;
    IF TG_OP = 'DELETE' THEN
        RETURN OLD;
    END IF;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

CREATE TRIGGER trg_forbid_posted_journal_mutation
BEFORE UPDATE OR DELETE ON ledger_journals
FOR EACH ROW EXECUTE FUNCTION forbid_posted_journal_mutation();

-- Shared Zero-Sum Verification Helper
CREATE OR REPLACE FUNCTION verify_journal_zero_sum(p_journal_id UUID) RETURNS VOID AS $$
DECLARE
    v_entry_count INT;
BEGIN
    SELECT COUNT(*) INTO v_entry_count FROM ledger_entries WHERE journal_id = p_journal_id;
    IF v_entry_count < 2 THEN
        RAISE EXCEPTION 'Ledger journal % must contain at least 2 entries', p_journal_id;
    END IF;

    IF EXISTS (
        SELECT currency
        FROM ledger_entries
        WHERE journal_id = p_journal_id
        GROUP BY currency
        HAVING SUM(CASE WHEN direction = 'DEBIT' THEN amount_minor ELSE -amount_minor END) <> 0
    ) THEN
        RAISE EXCEPTION 'Unbalanced ledger journal %: debits do not equal credits per currency', p_journal_id;
    END IF;
END;
$$ LANGUAGE plpgsql;

-- Zero-Sum Deferred Constraint Trigger on ledger_journals
CREATE OR REPLACE FUNCTION enforce_journal_zero_sum() RETURNS TRIGGER AS $$
BEGIN
    PERFORM verify_journal_zero_sum(NEW.id);
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

CREATE CONSTRAINT TRIGGER trg_enforce_journal_zero_sum
AFTER INSERT ON ledger_journals
DEFERRABLE INITIALLY DEFERRED
FOR EACH ROW EXECUTE FUNCTION enforce_journal_zero_sum();

-- Companion deferred trigger on ledger_entries so late-appended entries in a separate tx cannot unbalance a journal
CREATE OR REPLACE FUNCTION enforce_entry_journal_zero_sum() RETURNS TRIGGER AS $$
BEGIN
    PERFORM verify_journal_zero_sum(NEW.journal_id);
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

CREATE CONSTRAINT TRIGGER trg_enforce_entry_journal_zero_sum
AFTER INSERT ON ledger_entries
DEFERRABLE INITIALLY DEFERRED
FOR EACH ROW EXECUTE FUNCTION enforce_entry_journal_zero_sum();
