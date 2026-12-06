#!/usr/bin/env bash
set -euo pipefail

export PATH="$HOME/.cargo/bin:$PATH"
export COREPACK_ENABLE_DOWNLOAD_PROMPT=0

POLICY_ONLY=false
if [[ "${1:-}" == "--policy-only" ]]; then
  POLICY_ONLY=true
fi

echo "[1/5] Checking forbidden coding anti-patterns in crates/..."
python3 - <<'PY'
import pathlib, re, sys

patterns = [
    (re.compile(r'^\s*#!?\[allow\((?:clippy::|unused_must_use)'), "forbidden lint allow attribute"),
    (re.compile(r'\bunsafe\s*\{|\bunsafe\s+fn\b'), "forbidden unsafe block/fn"),
]
violations = []
for path in sorted(pathlib.Path("crates").rglob("*.rs")):
    text = path.read_text(encoding="utf-8")
    for idx, line in enumerate(text.splitlines(), 1):
        stripped = line.lstrip()
        if stripped.startswith("//") or stripped.startswith("/*") or stripped.startswith("*"):
            continue
        for regex, label in patterns:
            if regex.search(line):
                violations.append(f"{path}:{idx}: {label}: {line.strip()}")
if violations:
    print("\n".join(violations), file=sys.stderr)
    sys.exit(1)
print("OK: zero lint-bypass attributes or unsafe code in crates/")
PY

echo "[2/5] Checking checkout-script-inventory.json (PCI DSS v4.0.1 Req 6.4.3)..."
python3 - <<'PY'
import json, pathlib, sys

inv_path = pathlib.Path("security/checkout-script-inventory.json")
if not inv_path.exists():
    print("Missing security/checkout-script-inventory.json", file=sys.stderr)
    sys.exit(1)
data = json.loads(inv_path.read_text(encoding="utf-8"))
assert isinstance(data.get("pci_requirement"), str) and "6.4.3" in data["pci_requirement"]
assert isinstance(data.get("route"), str) and data["route"] == "/pay/[intentId]"
assert data.get("third_party_scripts_allowed") is False
scripts = data.get("scripts")
assert isinstance(scripts, list) and len(scripts) >= 1
for item in scripts:
    for key in ("id", "origin", "purpose", "business_justification", "integrity_control"):
        assert isinstance(item.get(key), str) and len(item[key].strip()) > 0, f"missing {key}"
print(f"OK: checkout-script-inventory.json valid ({len(scripts)} first-party script entries)")
PY

if [[ "$POLICY_ONLY" == "true" ]]; then
  exit 0
fi

echo "[3/5] Checking zero OpenSSL dependencies in Cargo tree..."
if cargo tree 2>/dev/null | grep -qE '├── openssl v|└── openssl v|├── openssl-sys v|└── openssl-sys v'; then
  echo "ERROR: OpenSSL dependency detected in cargo tree!" >&2
  exit 1
fi
echo "OK: zero openssl / openssl-sys crates in dependency tree"

echo "[4/5] Running cargo deny & cargo audit..."
cargo deny check advisories bans licenses sources
cargo audit

echo "[5/5] Checking Node/pnpm supply chain..."
if [[ -f apps/web/package.json ]]; then
  if [[ -f apps/web/pnpm-lock.yaml ]]; then
    pnpm --dir apps/web audit --audit-level=high
  else
    echo "WARN: apps/web/pnpm-lock.yaml missing" >&2
    exit 1
  fi
else
  echo "OK: apps/web not yet scaffolded (will be enforced in P1-T12+)"
fi

echo "✅ Security audit PASSED"
