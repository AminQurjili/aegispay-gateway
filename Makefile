SHELL := /bin/bash
.SHELLFLAGS := -euo pipefail -c

export PATH := $(HOME)/.cargo/bin:$(PATH)
export COREPACK_ENABLE_DOWNLOAD_PROMPT := 0

-include .env
export

.PHONY: help env check-versions bootstrap up down reset-db migrate dev-infra fmt lint test invariants e2e security-audit benchmark verify-phase-1

help: ## Pretty-print all targets with descriptions
	@echo "AegisPay Gateway — Developer & Verification Harness"
	@echo "===================================================="
	@grep -E '^[a-zA-Z0-9_-]+:.*?## .*$$' Makefile | awk 'BEGIN {FS = ":.*?## "}; {printf "  \033[36m%-18s\033[0m %s\n", $$1, $$2}'

env: ## Create .env from .env.example if absent
	@if [ ! -f .env ]; then cp .env.example .env && echo "Created .env from .env.example"; fi

check-versions: ## Verify installed Rust, Node, pnpm, Docker versions meet late-2026 LTS/stable floors
	@./scripts/check-versions.sh

bootstrap: env ## Install required dev tools and initialize workspace dependencies
	@command -v cargo-nextest >/dev/null || curl -LsSf https://get.nexte.st/latest/linux | tar zxf - -C "$(HOME)/.cargo/bin"
	@command -v cargo-deny >/dev/null || cargo binstall -y cargo-deny
	@command -v cargo-audit >/dev/null || cargo binstall -y cargo-audit
	@command -v sqlx >/dev/null || cargo binstall -y sqlx-cli
	@if [ -f apps/web/package.json ]; then pnpm --dir apps/web install --frozen-lockfile || pnpm --dir apps/web install; fi

up: env ## Build and start full stack via docker compose (auto-migrates, seeds, and prints credentials)
	@docker compose up -d --build --wait
	@docker compose logs --no-log-prefix ready-banner

down: ## Stop containers cleanly
	@docker compose down --remove-orphans

reset-db: env ## Tear down volumes, start Postgres, run migrations, and load deterministic dev seed
	@docker compose down -v --remove-orphans
	@docker compose up -d --wait postgres valkey
	@$(MAKE) migrate

migrate: env ## Apply PostgreSQL migrations and load deterministic dev seed
	@set -a && source .env && set +a && \
	if [ -d migrations ] && ls migrations/*.sql >/dev/null 2>&1; then \
		sqlx migrate run --source migrations; \
	fi && \
	if [ -f scripts/seed-dev.sql ]; then \
		docker compose exec -T -e PGPASSWORD="$${POSTGRES_PASSWORD:-DEV_ONLY_aegis_pg_password_2026}" postgres psql -U "$${POSTGRES_USER:-aegis}" -d "$${POSTGRES_DB:-aegispay}" -v ON_ERROR_STOP=1 < scripts/seed-dev.sql; \
	fi && \
	if [ -d .sqlx ]; then \
		cargo sqlx prepare --check --workspace -- --all-targets; \
	fi

dev-infra: env ## Start postgres and valkey (plus vault-proxy and pop-simulator if built) in Docker
	@docker compose up -d --wait postgres valkey

fmt: ## Format Rust workspace and Next.js frontend
	@cargo fmt --all
	@if [ -f apps/web/package.json ] && grep -q '"format"' apps/web/package.json; then pnpm --dir apps/web format; fi

lint: ## Run strict Rust fmt/clippy checks, policy check, and frontend typecheck/lint
	@cargo fmt --all -- --check
	@cargo clippy --workspace --all-targets -- -D warnings
	@if [ -f scripts/security-audit.sh ]; then ./scripts/security-audit.sh --policy-only; fi
	@if [ -f apps/web/package.json ]; then pnpm --dir apps/web typecheck && pnpm --dir apps/web lint; fi

test: ## Run Rust workspace tests (excluding slow invariants-test) and frontend unit tests
	@docker compose stop workers >/dev/null 2>&1 || true
	@cargo nextest run --workspace --exclude invariants-test
	@if [ -f apps/web/package.json ]; then pnpm --dir apps/web test; fi

invariants: env ## Run ephemeral-DB proptest ledger fuzzing (500 cases), idempotency race, and PCI DLP tests
	@PROPTEST_CASES=500 cargo nextest run -p invariants-test

e2e: env ## Run Playwright E2E suite against live Docker Compose stack
	@pnpm --dir apps/web e2e

security-audit: ## Run cargo audit, cargo deny, pnpm audit, policy check, and checkout CSP/script audit
	@./scripts/security-audit.sh

benchmark: env ## Run performance benchmark (app: 2 vCPU / 3 GB RAM, db: 4 vCPU / 4 GB RAM)
	@./benchmarks/run-benchmark.sh

verify-phase-1: ## Master Acceptance Gate: versions -> lint -> security-audit -> reset-db -> test -> invariants -> up -> e2e
	@$(MAKE) check-versions
	@$(MAKE) lint
	@$(MAKE) security-audit
	@$(MAKE) reset-db
	@$(MAKE) test
	@$(MAKE) invariants
	@$(MAKE) up
	@$(MAKE) e2e
	@echo "✅ Phase 1 Master Acceptance Gate PASSED"
