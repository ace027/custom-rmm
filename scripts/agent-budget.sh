#!/usr/bin/env bash
# Agent resource-budget check against the dev stack. Runs the release rmm-agent
# (test platform, fake DMI, long telemetry intervals; same harness as
# scripts/e2e-scan.sh) and measures idle VmRSS, idle CPU time and inventory-scan
# CPU time, then compares them with ci/agent-budget.json (override: RMM_BUDGET_FILE).
# Measurements go to target/agent-budget.json (override: RMM_BUDGET_OUT).
# Exits 1 when any metric exceeds its limit. Needs root or passwordless sudo,
# docker, cargo, curl and python3.
set -euo pipefail
cd "$(dirname "$0")/.."
ROOT=$PWD
PORT=${RMM_HTTPS_PORT:-443}
export RMM_HTTPS_PORT=$PORT
COMPOSE=(docker compose -f deploy/compose.yaml)
CA=$ROOT/deploy/dev/certs/ca.pem
SERVER=https://localhost:$PORT
SUDO=()
[[ $(id -u) -eq 0 ]] || SUDO=(sudo)
SCAN_BUDGET=30
FIRST_BUDGET=90
BASELINE=${RMM_BUDGET_FILE:-ci/agent-budget.json}
OUT=${RMM_BUDGET_OUT:-target/agent-budget.json}
CLK_TCK=$(getconf CLK_TCK)

fail() { echo "FAIL $*" >&2; exit 1; }
[[ -r $BASELINE ]] || fail "baseline file $BASELINE missing or unreadable"
python3 -I -c '
import json, sys
b = json.load(open(sys.argv[1]))
for k in ("idle_rss_kb", "idle_cpu_ms", "scan_cpu_ms", "margin_pct", "cpu_margin_pct"):
    assert isinstance(b[k], (int, float)) and b[k] >= 0, k' "$BASELINE" 2>/dev/null \
  || fail "baseline file $BASELINE malformed (need idle_rss_kb, idle_cpu_ms, scan_cpu_ms, margin_pct, cpu_margin_pct)"

WORK=$(mktemp -d "${TMPDIR:-/tmp}/rmm-agent-budget.XXXXXX")
BG_PID=
cleanup() {
  local rc=$?
  if [[ -n $BG_PID ]]; then
    "${SUDO[@]}" kill "$BG_PID" 2>/dev/null || true
    for _ in $(seq 1 50); do
      kill -0 "$BG_PID" 2>/dev/null || break
      sleep 0.1
    done
    "${SUDO[@]}" kill -9 "$BG_PID" 2>/dev/null || true
    wait "$BG_PID" 2>/dev/null || true
  fi
  "${SUDO[@]}" rm -rf "$WORK"
  exit "$rc"
}
trap cleanup EXIT



scripts/dev-up.sh

RMM_ROOT_PUBKEYS=$(sed -n 's/^RMM_ROOT_PUBKEYS=//p' deploy/.env) cargo build -q --release --locked -p rmm-agent
AGENT=$ROOT/target/release/rmm-agent

q() {
  "${COMPOSE[@]}" exec -T timescale psql -U rmm -d rmm -v ON_ERROR_STOP=1 -tAq \
    -c "SET rmm.service = 'on'; $1"
}
curl_api() { curl -sS --noproxy '*' --max-time 20 --cacert "$CA" "$@"; }
jget() { python3 -I -c 'import json,sys; v=json.load(sys.stdin)
for k in sys.argv[1:]: v=v[k]
print(v if v is not None else "")' "$@"; }

ADMIN=$("${COMPOSE[@]}" exec -T api rmm-server dev-token --role RMM.Admin --sub agent-budget)
[[ -n $ADMIN ]] || fail "dev-token"

tag=$RANDOM$RANDOM
C1=$(q "insert into tenant.client (name) values ('agent-budget-$tag') returning id")
S1=$(q "insert into tenant.site (client_id, name) values ('$C1', 'site-a') returning id")
[[ -n $C1 && -n $S1 ]] || fail "create client and site"

# Fake DMI tree so the fingerprint is strong and unique.
M=$WORK/machine
mkdir -p "$M/dmi/id"
python3 -c 'import uuid; print(uuid.uuid4())' >"$M/dmi/id/product_uuid"
echo "E2E-SYS-$RANDOM$RANDOM" >"$M/dmi/id/product_serial"
echo "E2E-BRD-$RANDOM$RANDOM" >"$M/dmi/id/board_serial"
echo "RMM e2e" >"$M/dmi/id/sys_vendor"
echo "Simulated" >"$M/dmi/id/product_name"

# Heartbeat stays short; metrics and scheduled inventory effectively never fire.
# The first inventory is sent at startup regardless of the interval.
# The release agent ignores RMM_AGENT_EXTRA_CA (debug builds only), so the dev CA
# is trusted through the platform verifier's SSL_CERT_FILE instead.
# shellcheck disable=SC2016 # expanded by the inner sh
CMD=("${SUDO[@]}" env SSL_CERT_FILE="$CA" RUST_LOG="${RUST_LOG:-info}" NO_PROXY='*'
  RMM_AGENT_TELEMETRY_INTERVALS="hb=5,metric=86400,inv=86400" RMM_AGENT_TEST_PLATFORM=1
  unshare --mount --propagation private
  sh -c 'mount --bind "$1" /sys/class && shift && exec "$@"' sh "$M" "$AGENT")

body=$(curl_api -f -X POST "$SERVER/api/v1/enrollment-tokens" \
  -H "Authorization: Bearer $ADMIN" -H 'Content-Type: application/json' \
  -d "{\"client_id\":\"$C1\",\"site_id\":\"$S1\",\"expires_in_hours\":1,\"max_uses\":1,\"allow_reattach\":false}") \
  || fail "create enrollment token"
TOKEN=$(jget token <<<"$body")
DIR=$WORK/state
out=$("${CMD[@]}" enroll --server "$SERVER" --token "$TOKEN" --state-dir "$DIR") || fail "enroll"
AG=$(sed -n 's/^enrolled: agent_id=\([^ ]*\) status=\(.*\)$/\1/p' <<<"$out")
[[ -n $AG ]] || fail "no agent id in enroll output: $out"
DEV=$(q "select device_id from tenant.agent where id = '$AG'")
[[ -n $DEV ]] || fail "no device for agent $AG"

LOG=$WORK/agent.log
"${CMD[@]}" run --state-dir "$DIR" >"$LOG" 2>&1 &
BG_PID=$!
AGENT_START=$SECONDS
for _ in $(seq 1 60); do
  grep -q 'nats connected' "$LOG" && break
  sleep 0.5
done
grep -q 'nats connected' "$LOG" || fail "agent did not connect: $(tail -n 20 "$LOG")"


inventory_at() { curl_api -f "$SERVER/api/v1/devices/$DEV" -H "Authorization: Bearer $ADMIN" | jget inventory_at || true; }
# newer <a> <b>: exit 0 when timestamp a is later than b.
newer() { python3 -I -c '
import sys
from datetime import datetime
p = lambda s: datetime.fromisoformat(s.replace("Z", "+00:00"))
sys.exit(0 if p(sys.argv[1]) > p(sys.argv[2]) else 1)' "$1" "$2"; }
# The newest process running this agent (not a sudo wrapper whose command line also matches).
agent_pid() { pgrep -n -f "rmm-agent run --state-dir $DIR" || true; }
need_pid() {
  PID=$(agent_pid)
  [[ -n $PID ]] || fail "agent process not found; agent log: $(tail -n 20 "$LOG")"
}
rss_kb() {
  need_pid
  "${SUDO[@]}" awk '/^VmRSS:/ {print $2}' "/proc/$PID/status"
}
# cpu_ms: utime+stime in ms. The comm field may contain spaces, so parse after the last ')'.
cpu_ms() {
  need_pid
  "${SUDO[@]}" cat "/proc/$PID/stat" | python3 -I -c '
import sys
f = sys.stdin.read().rsplit(")", 1)[1].split()
print((int(f[11]) + int(f[12])) * 1000 // int(sys.argv[1]))' "$CLK_TCK"
}

# Wait for the first inventory.
deadline=$((SECONDS + FIRST_BUDGET))
FIRST=
until [[ -n $FIRST ]]; do
  FIRST=$(inventory_at)
  [[ -n $FIRST ]] && break
  ((SECONDS < deadline)) || fail "no inventory_at after $FIRST_BUDGET s; agent log: $(tail -n 20 "$LOG")"
  sleep 1
done

# Idle memory after a settle.
sleep 20
RSS=$(rss_kb)
[[ $RSS =~ ^[0-9]+$ ]] || fail "could not read VmRSS: '$RSS'"

# Idle CPU over a 30 s window.
C0=$(cpu_ms)
sleep 30
IDLE_CPU=$(($(cpu_ms) - C0))

# The agent coalesces a forced scan into a collect that ran less than 60 s ago.
while ((SECONDS - AGENT_START < 65)); do sleep 1; done

C0=$(cpu_ms)
code=$(curl_api -o "$WORK/scan.out" -w '%{http_code}' -X POST "$SERVER/api/v1/devices/$DEV/inventory-scan" \
  -H "Authorization: Bearer $ADMIN")
[[ $code == 202 ]] || fail "scan answered HTTP $code, want 202: $(cat "$WORK/scan.out")"
START=$SECONDS
NEW=$FIRST
until newer "$NEW" "$FIRST"; do
  ((SECONDS - START < SCAN_BUDGET)) || fail "inventory_at still $FIRST $SCAN_BUDGET s after the scan; agent log: $(tail -n 20 "$LOG")"
  sleep 1
  NEW=$(inventory_at)
  [[ -n $NEW ]] || NEW=$FIRST
done
sleep 5
SCAN_CPU=$(($(cpu_ms) - C0))
VERSION=$("$AGENT" --version 2>/dev/null || echo unknown)

mkdir -p "$(dirname "$OUT")"
python3 -I -c '
import json, sys
base_f, out_f, clk, ver, rss, idle, scan = sys.argv[1:]
b = json.load(open(base_f))
m = {"idle_rss_kb": int(rss), "idle_cpu_ms": int(idle), "scan_cpu_ms": int(scan)}
lim = {"idle_rss_kb": b["idle_rss_kb"] * (1 + b["margin_pct"] / 100)}
for k in ("idle_cpu_ms", "scan_cpu_ms"):
    lim[k] = max(b[k] * (1 + b["cpu_margin_pct"] / 100), b[k] + 200)
res = {k: {"measured": m[k], "baseline": b[k], "limit": lim[k], "ok": m[k] <= lim[k]} for k in m}
json.dump({"clk_tck": int(clk), "agent_version": ver, "metrics": res}, open(out_f, "w"), indent=2)
bad = 0
for k, r in res.items():
    print(("PASS" if r["ok"] else "FAIL"), k, r["measured"], "<=", r["limit"])
    bad += not r["ok"]
sys.exit(1 if bad else 0)' "$BASELINE" "$OUT" "$CLK_TCK" "$VERSION" "$RSS" "$IDLE_CPU" "$SCAN_CPU"
