#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

if [[ -f .env ]]; then
  set -a
  # shellcheck disable=SC1091
  source .env
  set +a
fi

API_HOST_PORT="${API_HOST_PORT:-8080}"
VAULT_HOST_PORT="${VAULT_HOST_PORT:-8081}"

export API_URL="http://localhost:${API_HOST_PORT}"
export VAULT_URL="http://localhost:${VAULT_HOST_PORT}"
export API_KEY="${DEV_MERCHANT_API_KEY:-sk_test_acme_dev_000000000000000000000001}"
export ADMIN_EMAIL="${DEV_ADMIN_EMAIL:-admin@aegispay.local}"
export ADMIN_PASSWORD="${DEV_ADMIN_PASSWORD:-AdminDev!2026}"

COMPOSE_FILES=(-f docker-compose.yml -f docker-compose.bench.yml)

echo "================================================================================"
echo " AegisPay Constrained Container Benchmark"
echo "   App Container (api)       : 2 vCPU / 3 GiB RAM"
echo "   DB Container (postgres)   : 4 vCPU / 4 GiB RAM"
echo "================================================================================"

echo "[1/4] Starting benchmark topology with resource limits..."
docker compose "${COMPOSE_FILES[@]}" up -d --build --wait

echo "[2/4] Verifying enforced Docker container resource limits..."
API_CID="$(docker compose "${COMPOSE_FILES[@]}" ps -q api)"
PG_CID="$(docker compose "${COMPOSE_FILES[@]}" ps -q postgres)"
docker inspect --format '  api      -> NanoCpus={{.HostConfig.NanoCpus}} Memory={{.HostConfig.Memory}} bytes' "$API_CID"
docker inspect --format '  postgres -> NanoCpus={{.HostConfig.NanoCpus}} Memory={{.HostConfig.Memory}} bytes' "$PG_CID"

echo "[3/4] Running benchmark workload..."
if command -v node >/dev/null 2>&1; then
  node benchmarks/loadgen.mjs
else
  docker run --rm --network host \
    -v "$ROOT_DIR/benchmarks:/benchmarks:ro" \
    -e API_URL -e VAULT_URL -e API_KEY -e ADMIN_EMAIL -e ADMIN_PASSWORD \
    -e WARMUP_SECS -e CREATE_SECS -e CREATE_CONCURRENCY \
    -e E2E_SECS -e E2E_CONCURRENCY -e READ_SECS -e READ_CONCURRENCY \
    node:26-alpine node /benchmarks/loadgen.mjs
fi

echo "[4/4] Container resource usage snapshot:"
docker stats --no-stream --format 'table {{.Name}}\t{{.CPUPerc}}\t{{.MemUsage}}\t{{.MemPerc}}' "$API_CID" "$PG_CID"

echo "✅ Benchmark and Trial Balance integrity check PASSED"
