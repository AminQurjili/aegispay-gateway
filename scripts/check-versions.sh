#!/usr/bin/env bash
set -euo pipefail

export PATH="$HOME/.cargo/bin:$PATH"
export COREPACK_ENABLE_DOWNLOAD_PROMPT=0

MIN_RUST="1.100.1"
MIN_NODE="26.13.1"
MIN_PNPM="10.0.0"

semver_ge() {
  local actual="$1"
  local minimum="$2"
  python3 - "$actual" "$minimum" <<'PY'
import sys
def parse(v):
    return tuple(int(x) for x in v.lstrip('v').split('-')[0].split('.')[:3])
actual = parse(sys.argv[1])
minimum = parse(sys.argv[2])
sys.exit(0 if actual >= minimum else 1)
PY
}

if [[ "${1:-}" == "--test-semver" ]]; then
  semver_ge "$2" "$3"
  exit $?
fi

RUST_VER="$(rustc --version | awk '{print $2}')"
NODE_VER="$(node --version | sed 's/^v//')"
PNPM_VER="$(pnpm --version)"
DOCKER_VER="$(docker version --format '{{.Client.Version}}' 2>/dev/null || docker --version | awk '{print $3}' | tr -d ',')"
COMPOSE_VER="$(docker compose version --short 2>/dev/null || echo '0.0.0')"

status=0

printf "%-18s %-14s %-16s %-8s\n" "COMPONENT" "MIN FLOOR" "INSTALLED" "STATUS"
printf "%-18s %-14s %-16s %-8s\n" "---------" "---------" "---------" "------"

check_item() {
  local name="$1"
  local floor="$2"
  local actual="$3"
  if semver_ge "$actual" "$floor"; then
    printf "%-18s %-14s %-16s %-8s\n" "$name" ">= $floor" "$actual" "OK"
  else
    printf "%-18s %-14s %-16s %-8s\n" "$name" ">= $floor" "$actual" "FAIL"
    status=1
  fi
}

check_item "rustc" "$MIN_RUST" "$RUST_VER"
check_item "node" "$MIN_NODE" "$NODE_VER"
check_item "pnpm" "$MIN_PNPM" "$PNPM_VER"
check_item "docker-compose" "2.20.0" "$COMPOSE_VER"
printf "%-18s %-14s %-16s %-8s\n" "docker" "installed" "$DOCKER_VER" "OK"

exit "$status"
