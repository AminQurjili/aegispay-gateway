#!/usr/bin/env node
import { randomUUID } from "node:crypto";
import { performance } from "node:perf_hooks";

const API_URL = (process.env.API_URL ?? "http://localhost:8080").replace(/\/+$/, "");
const VAULT_URL = (process.env.VAULT_URL ?? "http://localhost:8081").replace(/\/+$/, "");
const API_KEY = process.env.API_KEY ?? "sk_test_acme_dev_000000000000000000000001";
const ADMIN_EMAIL = process.env.ADMIN_EMAIL ?? "admin@aegispay.local";
const ADMIN_PASSWORD = process.env.ADMIN_PASSWORD ?? "AdminDev!2026";

const WARMUP_SECS = Number(process.env.WARMUP_SECS ?? 5);
const CREATE_SECS = Number(process.env.CREATE_SECS ?? 15);
const CREATE_CONCURRENCY = Number(process.env.CREATE_CONCURRENCY ?? 32);
const E2E_SECS = Number(process.env.E2E_SECS ?? 20);
const E2E_CONCURRENCY = Number(process.env.E2E_CONCURRENCY ?? 24);
const READ_SECS = Number(process.env.READ_SECS ?? 10);
const READ_CONCURRENCY = Number(process.env.READ_CONCURRENCY ?? 32);

function percentile(sorted, p) {
  if (sorted.length === 0) return 0;
  const idx = Math.min(sorted.length - 1, Math.floor((sorted.length - 1) * p));
  return sorted[idx];
}

function summarize(name, durationMs, latenciesMs, errors, unitLabel = "req/s") {
  const sorted = [...latenciesMs].sort((a, b) => a - b);
  const total = latenciesMs.length + errors;
  const ok = latenciesMs.length;
  const rps = durationMs > 0 ? (ok / (durationMs / 1000)) : 0;
  const errorRate = total > 0 ? (errors / total) * 100 : 0;
  return {
    name,
    unitLabel,
    durationSec: Number((durationMs / 1000).toFixed(2)),
    total,
    ok,
    errors,
    errorRatePct: Number(errorRate.toFixed(3)),
    throughput: Number(rps.toFixed(1)),
    p50Ms: Number(percentile(sorted, 0.5).toFixed(2)),
    p95Ms: Number(percentile(sorted, 0.95).toFixed(2)),
    p99Ms: Number(percentile(sorted, 0.99).toFixed(2)),
    maxMs: Number((sorted.at(-1) ?? 0).toFixed(2)),
  };
}

async function createIntent(amountMinor = 4200, currency = "USD") {
  const res = await fetch(`${API_URL}/v1/payment_intents`, {
    method: "POST",
    headers: {
      "content-type": "application/json",
      authorization: `Bearer ${API_KEY}`,
      "idempotency-key": `bench-create-${randomUUID()}`,
    },
    body: JSON.stringify({
      amount_minor: amountMinor,
      currency,
      capture_method: "AUTOMATIC",
      customer_email: "bench@acme.local",
      description: "AegisPay Benchmark Order",
    }),
  });
  if (!res.ok) {
    const body = await res.text();
    throw new Error(`createIntent HTTP ${res.status}: ${body.slice(0, 200)}`);
  }
  return res.json();
}

async function tokenizeApproveCard() {
  const res = await fetch(`${VAULT_URL}/vault/v1/tokens`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({
      pan: "4242424242424242",
      cvv: "123",
      exp_month: 12,
      exp_year: 2029,
      cardholder_name: "BENCHMARK RUNNER",
    }),
  });
  if (!res.ok) {
    const body = await res.text();
    throw new Error(`tokenize HTTP ${res.status}: ${body.slice(0, 200)}`);
  }
  return res.json();
}

async function confirmIntent(intentId, clientSecret, tokenRes) {
  const res = await fetch(`${API_URL}/v1/payment_intents/${intentId}/confirm`, {
    method: "POST",
    headers: {
      "content-type": "application/json",
      "x-checkout-secret": clientSecret,
      "idempotency-key": `bench-confirm-${randomUUID()}`,
    },
    body: JSON.stringify({
      token_id: tokenRes.token_id,
      bin: tokenRes.bin,
      last4: tokenRes.last4,
      brand: tokenRes.brand,
      exp_month: tokenRes.exp_month,
      exp_year: tokenRes.exp_year,
    }),
  });
  if (!res.ok) {
    const body = await res.text();
    throw new Error(`confirmIntent HTTP ${res.status}: ${body.slice(0, 200)}`);
  }
  const payload = await res.json();
  if (payload?.intent?.status !== "CAPTURED") {
    throw new Error(`unexpected intent status: ${payload?.intent?.status}`);
  }
  return payload;
}

async function runPool(concurrency, durationSecs, fn) {
  const latencies = [];
  let errors = 0;
  let firstError = null;
  const started = performance.now();
  const stopAt = started + durationSecs * 1000;

  async function worker() {
    while (performance.now() < stopAt) {
      const t0 = performance.now();
      try {
        await fn();
        latencies.push(performance.now() - t0);
      } catch (err) {
        errors += 1;
        if (!firstError) {
          firstError = err instanceof Error ? err.message : String(err);
        }
      }
    }
  }

  await Promise.all(Array.from({ length: concurrency }, () => worker()));
  const elapsedMs = performance.now() - started;
  return { elapsedMs, latencies, errors, firstError };
}

async function runE2EPool(concurrency, durationSecs) {
  const e2eLatencies = [];
  const confirmLatencies = [];
  let errors = 0;
  let firstError = null;
  let sampleIntentId = null;
  const started = performance.now();
  const stopAt = started + durationSecs * 1000;

  async function worker() {
    while (performance.now() < stopAt) {
      const t0 = performance.now();
      try {
        const created = await createIntent(2500, "USD");
        const intentId = created.intent.id;
        if (!sampleIntentId) sampleIntentId = intentId;
        const tok = await tokenizeApproveCard();
        const tc0 = performance.now();
        await confirmIntent(intentId, created.client_secret, tok);
        confirmLatencies.push(performance.now() - tc0);
        e2eLatencies.push(performance.now() - t0);
      } catch (err) {
        errors += 1;
        if (!firstError) {
          firstError = err instanceof Error ? err.message : String(err);
        }
      }
    }
  }

  await Promise.all(Array.from({ length: concurrency }, () => worker()));
  const elapsedMs = performance.now() - started;
  return { elapsedMs, e2eLatencies, confirmLatencies, errors, firstError, sampleIntentId };
}

async function verifyTrialBalance() {
  const loginRes = await fetch(`${API_URL}/v1/auth/login`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ email: ADMIN_EMAIL, password: ADMIN_PASSWORD }),
  });
  if (!loginRes.ok) {
    throw new Error(`Admin login failed: HTTP ${loginRes.status} ${await loginRes.text()}`);
  }
  const setCookie = loginRes.headers.get("set-cookie");
  if (!setCookie) {
    throw new Error("Admin login did not return Set-Cookie header");
  }
  const cookiePair = setCookie.split(";")[0];

  const tbRes = await fetch(`${API_URL}/v1/admin/ledger/trial-balance`, {
    headers: { cookie: cookiePair },
  });
  if (!tbRes.ok) {
    throw new Error(`Trial balance check failed: HTTP ${tbRes.status} ${await tbRes.text()}`);
  }
  const tb = await tbRes.json();
  if (!tb.is_balanced) {
    throw new Error(`Trial balance is NOT balanced: ${JSON.stringify(tb.currencies)}`);
  }
  for (const row of tb.currencies ?? []) {
    if (row.variance_minor !== 0 || !row.is_balanced) {
      throw new Error(`Currency ${row.currency} out of balance: variance_minor=${row.variance_minor}`);
    }
  }
  return tb;
}

async function main() {
  console.log(`Target API:   ${API_URL}`);
  console.log(`Target Vault: ${VAULT_URL}`);

  console.log(`\n[1/5] Warmup (${WARMUP_SECS}s, concurrency=8)...`);
  const warmup = await runE2EPool(8, WARMUP_SECS);
  if (warmup.errors > 0) {
    console.warn(`Warmup warning (${warmup.errors} errors): ${warmup.firstError}`);
  }

  console.log(`[2/5] Scenario 1: Create PaymentIntent (${CREATE_SECS}s, concurrency=${CREATE_CONCURRENCY})...`);
  let createdIntentId = warmup.sampleIntentId;
  const s1Raw = await runPool(CREATE_CONCURRENCY, CREATE_SECS, async () => {
    const res = await createIntent(1999, "USD");
    if (!createdIntentId) createdIntentId = res.intent.id;
  });
  const s1 = summarize(`Create PaymentIntent (${CREATE_CONCURRENCY}c)`, s1Raw.elapsedMs, s1Raw.latencies, s1Raw.errors, "req/s");
  if (s1Raw.firstError) console.error(`  Scenario 1 sample error: ${s1Raw.firstError}`);

  console.log(`[3/5] Scenario 2: Full E2E Payment Lifecycle Create -> Tokenize -> Confirm/Capture (${E2E_SECS}s, concurrency=${E2E_CONCURRENCY})...`);
  const s2Raw = await runE2EPool(E2E_CONCURRENCY, E2E_SECS);
  const s2E2E = summarize(`Full E2E Lifecycle (${E2E_CONCURRENCY}c)`, s2Raw.elapsedMs, s2Raw.e2eLatencies, s2Raw.errors, "tx/s");
  const s2Confirm = summarize(`Confirm + Ledger + Outbox (${E2E_CONCURRENCY}c)`, s2Raw.elapsedMs, s2Raw.confirmLatencies, s2Raw.errors, "tx/s");
  if (s2Raw.firstError) console.error(`  Scenario 2 sample error: ${s2Raw.firstError}`);

  const readTargetId = s2Raw.sampleIntentId ?? createdIntentId;
  if (!readTargetId) {
    throw new Error("No PaymentIntent ID captured for read benchmark");
  }

  console.log(`[4/5] Scenario 3: Authenticated Read Mix GET intent + balances (${READ_SECS}s, concurrency=${READ_CONCURRENCY})...`);
  let toggle = 0;
  const s3Raw = await runPool(READ_CONCURRENCY, READ_SECS, async () => {
    toggle += 1;
    const path = toggle % 2 === 0 ? `/v1/payment_intents/${readTargetId}` : `/v1/balances`;
    const res = await fetch(`${API_URL}${path}`, {
      headers: { authorization: `Bearer ${API_KEY}` },
    });
    if (!res.ok) {
      throw new Error(`Read ${path} HTTP ${res.status}`);
    }
    await res.arrayBuffer();
  });
  const s3 = summarize(`Authenticated Read Mix (${READ_CONCURRENCY}c)`, s3Raw.elapsedMs, s3Raw.latencies, s3Raw.errors, "req/s");
  if (s3Raw.firstError) console.error(`  Scenario 3 sample error: ${s3Raw.firstError}`);

  console.log(`[5/5] Verifying Global Double-Entry Trial Balance == 0...`);
  const tb = await verifyTrialBalance();

  const rows = [s1, s2E2E, s2Confirm, s3];
  console.log("\n=== Benchmark Results ===");
  console.log("| Workload | Concurrency / Duration | Completed | Errors | Throughput | p50 (ms) | p95 (ms) | p99 (ms) | Max (ms) |");
  console.log("|---|---:|---:|---:|---:|---:|---:|---:|---:|");
  for (const r of rows) {
    console.log(
      `| ${r.name} | ${r.durationSec}s | ${r.ok} | ${r.errors} (${r.errorRatePct}%) | **${r.throughput} ${r.unitLabel}** | ${r.p50Ms} | ${r.p95Ms} | ${r.p99Ms} | ${r.maxMs} |`
    );
  }
  console.log("\n=== Trial Balance Verification ===");
  console.log(`is_balanced=${tb.is_balanced}`);
  for (const c of tb.currencies) {
    console.log(`  ${c.currency}: debits=${c.total_debits_minor} credits=${c.total_credits_minor} variance=${c.variance_minor}`);
  }

  const totalErrors = rows.reduce((acc, r) => acc + r.errors, 0);
  if (totalErrors > 0) {
    console.error(`\nFAILED: ${totalErrors} request errors occurred during benchmark.`);
    process.exit(1);
  }
}

main().catch((err) => {
  console.error(err);
  process.exit(1);
});
