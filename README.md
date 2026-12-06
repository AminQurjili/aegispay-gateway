# AegisPay — International Payment Gateway Foundation

**AegisPay** is a PCI-isolated, double-entry international payment gateway and processor-of-processors (PoP) orchestration core built in **Rust (Axum 0.8 + SQLx 0.9)**, **PostgreSQL 19**, **Valkey 9.2**, and **Next.js 16 (React 19 + Tailwind CSS 4 + shadcn/ui)**.

It ships as a runnable, Dockerized V1 gateway with an isolated cardholder-data vault boundary, strict integer minor-unit double-entry accounting, deterministic failover routing, autonomous timeout reconciliation, HMAC-signed webhook delivery, and full customer checkout, merchant, and back-office admin interfaces.

---

## Built-In Capabilities

### 1. PCI Scope Isolation & Card Data Protection
- **Isolated `vault-proxy` Service (`cde-net` network):** Raw PAN and CVV data are posted directly from the Hosted Checkout browser form to `vault-proxy` (`:8081`) and never enter the Core API (`:8080`), core PostgreSQL tables, or structured logs.
- **Authenticated Encryption & Ephemeral SAD Handling:** PANs are encrypted with **AES-256-GCM** using random 96-bit nonces and indexed solely via keyed **HMAC-SHA256** fingerprints. CVV values live strictly in volatile RAM wrapped in `zeroize::Zeroizing` with short TTL expiry and automatic wiping.
- **Detokenizing SSRF-Allowlisted Forwarding:** Upstream PoP authorization calls are forwarded exclusively by `vault-proxy` against an explicit egress allowlist (`VAULT_ALLOWED_EGRESS_HOSTS`) with redirect following disabled.
- **Checkout Script Integrity (PCI DSS v4.0.1 Req 6.4.3 / 11.6.1):** `/pay/[intentId]` enforces strict Content Security Policy (`script-src 'self'`, `object-src 'none'`, `frame-ancestors 'none'`) backed by [`security/checkout-script-inventory.json`](security/checkout-script-inventory.json).

### 2. Financial Core & Double-Entry Ledger
- **Integer Minor Units Only:** All monetary amounts use checked `i64` (`BIGINT`) minor units paired with ISO 4217 currency precision (`USD`/`EUR`/`GBP`/`AED` 2-decimal, `KWD` 3-decimal, `JPY` 0-decimal). Floating-point arithmetic is forbidden at compile time (`clippy::float_arithmetic = "deny"`).
- **Database-Enforced Zero-Sum Ledger:** Deferred PostgreSQL constraint triggers verify $\sum \text{DEBIT} = \sum \text{CREDIT}$ per currency on every journal. Posted `ledger_entries` are strictly append-only; voids, refunds, and adjustments post compensating reversal journals.
- **Deadlock-Free Deterministic Lock Ordering:** Both single-journal (`ledger::post_journal`) and multi-journal (`ledger::post_journals`) commits sort all participating `account_id`s ascending and acquire row locks upfront before updating `ledger_balances`, alongside sharded `SYS:*` revenue/cost/acquirer buckets (`00..03`).
- **Atomic State + Ledger + Outbox:** Payment intent transitions, ledger postings, and webhook outbox rows commit in one PostgreSQL transaction, while **zero database transactions are held open during outbound PoP HTTP calls**.

### 3. Payment Orchestration, Reliability & Idempotency
- **Typestate Payment Lifecycle FSM:** Compile-time enforced transitions across `CREATED` -> `REQUIRES_ACTION` (3DS2 OTP) / `AUTHORIZED` -> `PARTIALLY_CAPTURED` / `CAPTURED` -> `PARTIALLY_REFUNDED` / `REFUNDED`, plus `VOIDED`, `FAILED`, and `UNKNOWN_PENDING_RECON`.
- **Stripe-Grade PostgreSQL Idempotency:** Mutating endpoints require `Idempotency-Key`, store request payload SHA-256 hashes per `(merchant_id, endpoint, key)`, return `422 Unprocessable Entity` on payload mismatch, `409 Conflict` on concurrent in-flight duplicates, and replay cached responses deterministically.
- **Smart PoP Routing & Circuit Breakers:** Priority/currency-aware router with Valkey-backed sliding circuit breakers (automatic in-memory fallback) and cascading failover to backup PoPs on soft declines.
- **Timeout Safety & Autonomous Workers (`crates/workers`):** Upstream timeouts and HTTP `5xx` responses transition payments safely to `UNKNOWN_PENDING_RECON` rather than falsely failing. Background workers dispatch HMAC-SHA256 signed webhooks (`X-Aegis-Signature: t=<ts>,v1=<hex>`) from the transactional outbox with SSRF blocking and exponential retry/DLQ, resolve `UNKNOWN_PENDING_RECON` intents via upstream inquiry proofs, and continuously verify global trial-balance integrity.
- **Deterministic Mock PoP Simulator & Stripe Adapter:** Built-in `pop-simulator` (`:8090`) supports 6 Luhn-valid test cards covering approval, soft-decline failover, insufficient funds, suspected fraud, 3DS2 challenge (`OTP 123456`), and timeout recovery, alongside a reference Stripe PoP adapter (`crates/connectors/pop-stripe-adapter`).

### 4. API, Security & Web Applications
- **REST API (`crates/api`):** Axum 0.8 + OpenAPI 3.1 / Scalar UI (`/docs`), RFC 9457 Problem Details errors, Prometheus telemetry (`/metrics`), Valkey sliding-window rate limiting, Argon2id user passwords + signed `HttpOnly` cookie sessions, SHA-256 prefix-indexed merchant API keys (`sk_test_...`), multi-tenant RBAC, and append-only audit logs.
- **Unified Web Suite (`apps/web`):**
  - **Public & Developer Surfaces:** Landing page (`/`), Live Sandbox (`/sandbox`), API Reference (`/docs`), Live Status (`/status`), PCI Trust Center (`/security`), and Portal Login (`/login`).
  - **Hosted Checkout (`/pay/[intentId]`):** Direct browser-to-vault tokenization, 3DS2 challenge modal, timeout reconciliation polling, and receipt view.
  - **Merchant Portal (`/dashboard/*`):** Multi-currency balances, transaction inspector, one-click capture/void/refund, API key management, webhook endpoint & delivery replay console, and CSV export.
  - **Back Office Admin Console (`/admin/*`):** Cross-tenant merchant onboarding & fee configuration, PoP priority & fault-injection routing controls, `UNKNOWN_PENDING_RECON` manual resolution workbench, global trial-balance ledger explorer, and append-only audit viewer.

---

## Foundation for Building a Regulated Payment Gateway

AegisPay provides the core transaction-processing, ledger accounting, PCI segmentation, and reconciliation engine needed when building a payment gateway, payment orchestration platform, or Payment Facilitator (PayFac). Its architecture maps to technical and operational requirements across major jurisdictions:

| Jurisdiction / Region | Regulatory Regimes & Models | Built-In Foundation & Production Extensions Required |
| :--- | :--- | :--- |
| **United States** | Payment Gateway / ISO / PayFac under **Sponsor Bank + Card Network Rules**; **FinCEN MSB** & state **Money Transmitter Licenses (MTLs)** where holding/settling funds | **Ready:** Zero-PAN CDE isolation, SHA-256 idempotency, double-entry `MERCH:*:PAYABLE` liability separation, audit logs.<br>**Add for production:** Sponsor bank clearing integration, OFAC sanctions & TIN/EIN KYB verification, ACH/FedNow payout rails. |
| **European Union & EEA** | **PSD2 / PSD3** Payment Institution (**PI**) or Electronic Money Institution (**EMI**); **RTS on Strong Customer Authentication (SCA)** | **Ready:** Native `EUR` integer accounting, `REQUIRES_ACTION` 3DS2 SCA challenge/callback flow, immutable double-entry safeguarding records.<br>**Add for production:** Certified EMV 3DS Server/ACS provider, EU passporting/NCA licensing, SEPA (SCT/SCT Inst) settlement rails. |
| **United Kingdom** | **FCA Payment Services Regulations 2017 (PSRs)** / Electronic Money Regulations (**API / SPI / EMI**); **FCA Safeguarding** rules | **Ready:** Native `GBP` minor-unit ledger isolation (`MERCH:*:PENDING` / `PAYABLE`), append-only audit trail, daily trial-balance verification.<br>**Add for production:** FCA authorization, segregated safeguarding bank reconciliation, Faster Payments / CHAPS payout adapters. |
| **UAE & MENA (GCC)** | **CBUAE** Retail Payment Services and Card Schemes (**RPSCS**), **DIFC DFSA**, **ADGM FSRA** | **Ready:** Native **`AED`** (2-decimal) and **`KWD`** (3-decimal / 1,000 fils per dinar) integer minor-unit ledger support, strict internal network segmentation (`core-net` vs `cde-net`).<br>**Add for production:** Regional sponsor acquirer / Mada / UAEFTS / Aani connectors, local data-residency deployment & CBUAE licensing. |
| **Singapore & APAC** | **MAS Payment Services Act (PSA)** — Standard / Major Payment Institution (**SPI / MPI** — merchant acquisition & money transfer) | **Ready:** Zero-decimal **`JPY`** + multi-currency double-entry ledger, real-time circuit breakers, webhook & reconciliation primitives.<br>**Add for production:** MAS SPI/MPI licensing, PayNow / FAST settlement connectors, MAS TRM encryption/HSM key management. |

> **Compliance Notice:** AegisPay implements core software architecture and PCI DSS v4.0.1 technical design controls (network segmentation, zero-PAN storage, memory zeroization, CSP script inventory, RBAC, and immutable audit logging). Operating as a live payment gateway or acquirer in any jurisdiction additionally requires local regulatory licensing or sponsor-bank registration, KYC/KYB/AML/sanctions screening, cloud KMS/HSM key custody, and formal PCI DSS QSA certification.

---

## One-Command Docker Quickstart

Start the entire 7-service stack (**PostgreSQL 19**, **Valkey 9.2.1**, **Vault Proxy**, **Mock PoP Simulator**, **Core Rust API**, **Background Workers**, and **Next.js 16 Web App**) with a **single command**:

```bash
docker compose up --build
```

Prefer detached mode with wait-for-healthy and printed credentials:

```bash
docker compose up -d --build --wait && docker compose logs --no-log-prefix ready-banner
```

Or using Make:

```bash
make up
```

No host Rust or Node toolchain is required for `docker compose up --build`: the `db-init` and `db-seed` containers automatically execute all SQL migrations and load idempotent sandbox seed data (`SEED_DEV_DATA=true` by default) before `api` and `workers` start.

### Seeded Credentials & Endpoints (Printed Automatically When Healthy)

Once all containers pass their healthchecks, `ready-banner` prints:

| Resource / Credential | Value |
| :--- | :--- |
| **Web App & Landing** | `http://localhost:3000` |
| **Interactive Sandbox** | `http://localhost:3000/sandbox` |
| **Core REST API & OpenAPI 3.1 Docs** | `http://localhost:8080/docs` |
| **PCI Vault Proxy Health** | `http://localhost:8081/healthz` |
| **Mock PoP Simulator** | `http://localhost:8090` |
| **Merchant Owner Login** | `merchant@acme.local` / `MerchantDev!2026` (`/dashboard`) |
| **Seeded Merchant Tenant ID** | `11111111-1111-7111-8111-111111111111` |
| **Merchant API Key (`Bearer`)** | `sk_test_acme_dev_000000000000000000000001` |
| **Super Admin Login** | `admin@aegispay.local` / `AdminDev!2026` (`/admin`) |

> **Note:** Need to override any host port (e.g., if `:8090` is busy on your host)? Copy `.env.example` to `.env` and adjust `*_HOST_PORT` (e.g., `POP_SIM_HOST_PORT=8095`). Internal Docker container DNS stays canonical.

### Sandbox Test Cards (Luhn-Valid)

| PAN | Behavior |
| :--- | :--- |
| `4242424242424242` | Approves immediately (or auto-captures on `AUTOMATIC`) |
| `4000000000000119` | Soft-declines on `pop_sim_primary`, automatically cascades to `pop_sim_backup` |
| `4000000000003188` | Triggers **3DS2 Challenge** (`REQUIRES_ACTION`, OTP `123456`) |
| `4000000000000002` | Hard decline (`INSUFFICIENT_FUNDS`) |
| `4000000000000341` | Hard decline (`SUSPECTED_FRAUD`) |
| `4000000000009995` | Upstream timeout -> transitions to `UNKNOWN_PENDING_RECON` -> recovered automatically by worker |

---

## Performance Benchmark (`2 vCPU / 3 GiB` App + `4 vCPU / 4 GiB` DB)

A reproducible container-constrained benchmark suite lives in [`docker-compose.bench.yml`](docker-compose.bench.yml), [`benchmarks/run-benchmark.sh`](benchmarks/run-benchmark.sh), and [`benchmarks/loadgen.mjs`](benchmarks/loadgen.mjs).

### Run the Benchmark

```bash
./benchmarks/run-benchmark.sh
# or:
make benchmark
```

What it enforces and executes:
1. Boots the stack with [`docker-compose.bench.yml`](docker-compose.bench.yml) resource limits verified via `docker inspect`:
   - **App (`api`):** `2 vCPU` (`NanoCpus=2000000000`), `3 GiB` RAM (`Memory=3221225472`), `API_DB_MAX_CONNECTIONS=64`, benchmark rate-limit ceiling.
   - **DB (`postgres`):** `4 vCPU` (`NanoCpus=4000000000`), `4 GiB` RAM (`Memory=4294967296`), `shared_buffers=1GB`, `effective_cache_size=3GB`, `work_mem=16MB`, `max_connections=200`, `synchronous_commit=on`.
2. Runs warmup + 3 sustained HTTP keep-alive load phases against live containers (with `workers` running):
   - **Create PaymentIntent (32 concurrent):** SHA-256 API-key auth, Valkey sliding-window check, PostgreSQL idempotency insert, intent creation.
   - **Full E2E Payment Lifecycle (24 concurrent):** `POST /v1/payment_intents` -> `POST /vault/v1/tokens` (AES-256-GCM encryption + HMAC-SHA256 fingerprint + CVV zeroization) -> `POST /v1/payment_intents/{id}/confirm` (Valkey circuit-breaker PoP routing, `vault-proxy` detokenizing forward to `pop-simulator`, 3 balanced double-entry journals via `ledger::post_journals`, transactional outbox insert).
   - **Authenticated Read Mix (32 concurrent):** Alternating `GET /v1/payment_intents/{id}` and `GET /v1/balances`.
3. Queries `GET /v1/admin/ledger/trial-balance` after load completes and fails if any currency deviates from `variance_minor = 0`.

### Observed Benchmark Results

Measured on Linux `x86_64` host (4 vCPU, 7.6 GiB RAM, `synchronous_commit=on`, full 7-service Docker topology):

| Workload | Concurrency / Duration | Completed | Errors | Throughput | p50 (ms) | p95 (ms) | p99 (ms) | Max (ms) |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| **Create PaymentIntent** (`POST /v1/payment_intents`) | 32c / 15.03s | 11,147 | 0 (0.000%) | **741.4 req/s** | 29.24 | 125.66 | 193.48 | 512.23 |
| **Full E2E Payment Lifecycle** (Create -> Tokenize -> Confirm/Capture) | 24c / 20.15s | 2,455 | 0 (0.000%) | **121.8 tx/s** | 178.28 | 422.01 | 527.85 | 687.85 |
| **Confirm + Double-Entry Ledger + Outbox Step** | 24c / 20.15s | 2,455 | 0 (0.000%) | **121.8 tx/s** | 171.70 | 412.91 | 518.98 | 682.66 |
| **Authenticated Read Mix** (`GET intent` + `GET balances`) | 32c / 10.02s | 11,420 | 0 (0.000%) | **1,139.5 req/s** | 17.52 | 91.13 | 142.43 | 325.55 |

- **Post-Load Trial Balance Integrity:** `is_balanced = true` (`EUR` `variance = 0`, `GBP` `variance = 0`, `USD` `variance = 0` across `24,863,554` minor units debit/credit).
- **App Memory Footprint (`api`, post-run snapshot):** `9.102 MiB / 3 GiB` (`0.30%`), **PostgreSQL (`postgres`):** `391.8 MiB / 4 GiB` (`9.57%`).

---

## Repository Structure

```text
.
├── Cargo.toml                        # Rust 1.100+ (Edition 2024) workspace + strict lints
├── deny.toml                         # Supply-chain CVE, license, and dependency policy
├── docker-compose.yml                # One-command stack (auto-migrate, seed, healthy banner)
├── docker-compose.bench.yml          # Constrained benchmark resource overlay (2c/3GB + 4c/4GB)
├── Makefile                          # Developer, verification, and benchmark targets
├── security/
│   └── checkout-script-inventory.json # PCI DSS v4.0.1 Req 6.4.3 Checkout CSP & script manifest
├── migrations/                       # PostgreSQL 19 schema, triggers & double-entry constraints
├── scripts/
│   ├── check-versions.sh             # Toolchain & runtime floor verification
│   ├── security-audit.sh             # Anti-pattern scan, cargo-deny, cargo-audit, pnpm audit
│   └── seed-dev.sql                  # Idempotent sandbox merchant, accounts, and ledger seed
├── benchmarks/
│   ├── loadgen.mjs                   # Zero-dependency Node 26 load generator & ledger check
│   └── run-benchmark.sh              # End-to-end constrained Docker benchmark runner
├── crates/
│   ├── domain/                       # Typestate FSM, Money/Currency, Errors, Redacted, Luhn
│   ├── ledger/                       # Double-entry posting engine, lock ordering, trial balance
│   ├── storage/                      # SQLx repositories, Stripe-grade idempotency, outbox
│   ├── vault-proxy/                  # Isolated PCI tokenization boundary & SSRF egress proxy
│   ├── routing/                      # Rules router, Valkey circuit breakers, 2-phase PaymentService
│   ├── workers/                      # HMAC webhook dispatcher, timeout reconciler, trial balance job
│   ├── api/                          # Axum REST server, Auth/RBAC, OpenAPI 3.1, Prometheus metrics
│   ├── invariants-test/              # 500-case proptest ledger fuzzing, race & PCI DLP tests
│   └── connectors/
│       ├── connector-kit/            # Hardened HTTP client, strict timeouts, PAN redactor
│       ├── pop-simulator/            # Deterministic Mock PoP simulator + webhook sink
│       └── pop-stripe-adapter/       # Reference Stripe PoP connector contract
└── apps/
    └── web/                          # Next.js 16 + React 19 + Tailwind 4 + shadcn/ui web suite
```

---

## Developer & Verification Commands

```bash
make up              # Build & start all containers, auto-migrate/seed, print credentials
make down            # Stop containers cleanly
make lint            # Rust fmt/clippy (-D warnings), policy check, Next.js typecheck/lint
make security-audit  # cargo-deny, cargo-audit, pnpm audit, zero-OpenSSL, script inventory check
make test            # Rust workspace tests + Vitest frontend unit tests
make invariants      # Ephemeral PG proptest (500 cases), 20-way idempotency race, PCI DLP log check
make e2e             # Playwright Chromium E2E across Public, Checkout, Merchant Portal & Admin
make benchmark       # Run constrained 2c/3GB API + 4c/4GB PostgreSQL benchmark
```

---

## License

This repository is source-available under the **PolyForm Noncommercial License 1.0.0** ([`LICENSE`](LICENSE), [`NOTICE`](NOTICE)).

- **Permitted:** Source inspection, modification, forking, redistribution, and patent use strictly for **non-commercial purposes** (personal learning, research, hobby projects, and qualifying non-commercial organizations).
- **Prohibited:** Any **commercial use**, commercial hosting/SaaS operation, or **forking / incorporating this software or its derivative works into any commercial product or service** is strictly prohibited without a separate written commercial license from **Amin Qurjili** (`https://github.com/AminQurjili`).

> Required Notice: Copyright (c) 2026 Amin Qurjili (https://github.com/AminQurjili/aegispay-gateway)

