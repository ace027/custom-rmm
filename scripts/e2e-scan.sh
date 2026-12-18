#!/usr/bin/env bash
# End-to-end on-demand inventory scan against the dev stack. A debug Linux agent
# (test platform, fake DMI, same conventions as scripts/e2e-actions.sh) enrolls
# with telemetry intervals so long that no scheduled inventory fires during the
# test. Checks:
#   (1) POST /api/v1/devices/{id}/inventory-scan answers 202 and inventory_at
#       becomes newer within SCAN_BUDGET seconds
#   (2) a second POST within 60 s answers 429
#   (3) the agent's VmRSS after the scan is at most twice the VmRSS before it
# Every wait has a timeout, so a restarted stack fails the script instead of
# hanging it. Needs root or passwordless sudo, docker, cargo, curl and python3.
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

WORK=$(mktemp -d "${TMPDIR:-/tmp}/rmm-e2e-scan.XXXXXX")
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

fail() { echo "FAIL $*" >&2; exit 1; }
pass() { echo "PASS $*"; }

scripts/dev-up.sh

RMM_ROOT_PUBKEYS=$(sed -n 's/^RMM_ROOT_PUBKEYS=//p' deploy/.env) cargo build -q --locked -p rmm-agent
AGENT=$ROOT/target/debug/rmm-agent

q() {
  "${COMPOSE[@]}" exec -T timescale psql -U rmm -d rmm -v ON_ERROR_STOP=1 -tAq \
    -c "SET rmm.service = 'on'; $1"
}
curl_api() { curl -sS --noproxy '*' --max-time 20 --cacert "$CA" "$@"; }
jget() { python3 -I -c 'import json,sys; v=json.load(sys.stdin)
for k in sys.argv[1:]: v=v[k]
print(v if v is not None else "")' "$@"; }

ADMIN=$("${COMPOSE[@]}" exec -T api rmm-server dev-token --role RMM.Admin --sub e2e-scan)
[[ -n $ADMIN ]] || fail "dev-token"

tag=$RANDOM$RANDOM
C1=$(q "insert into tenant.client (name) values ('e2e-scan-$tag') returning id")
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
# shellcheck disable=SC2016 # expanded by the inner sh
CMD=("${SUDO[@]}" env RMM_AGENT_EXTRA_CA="$CA" RUST_LOG="${RUST_LOG:-info}" NO_PROXY='*'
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

inventory_at() { curl_api -f "$SERVER/api/v1/devices/$DEV" -H "Authorization: Bearer $ADMIN" | jget inventory_at; }
# newer <a> <b>: exit 0 when timestamp a is later than b.
newer() { python3 -I -c '
import sys
from datetime import datetime
p = lambda s: datetime.fromisoformat(s.replace("Z", "+00:00"))
sys.exit(0 if p(sys.argv[1]) > p(sys.argv[2]) else 1)' "$1" "$2"; }
# agent_rss_kb: VmRSS of the newest process running this agent (the agent itself,
# not a sudo wrapper whose command line also matches).
agent_pid() { pgrep -n -f "rmm-agent run --state-dir $DIR" || true; }
agent_rss_kb() {
  local pid
  pid=$(agent_pid)
  [[ -n $pid ]] || fail "agent process not found"
  "${SUDO[@]}" awk '/^VmRSS:/ {print $2}' "/proc/$pid/status"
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
RSS0=$(agent_rss_kb)
[[ $RSS0 =~ ^[0-9]+$ ]] || fail "could not read VmRSS: '$RSS0'"
echo "first inventory_at=$FIRST VmRSS=${RSS0} kB"

# The agent coalesces a forced scan into a collect that ran less than 60 s ago
# (FORCED_MIN_INTERVAL), and the first inventory is collected at startup, so wait
# it out before asking for a scan.
while ((SECONDS - AGENT_START < 65)); do sleep 1; done

# (1) Scan.
code=$(curl_api -o "$WORK/scan.out" -w '%{http_code}' -X POST "$SERVER/api/v1/devices/$DEV/inventory-scan" \
  -H "Authorization: Bearer $ADMIN")
[[ $code == 202 ]] || fail "(1) scan answered HTTP $code, want 202: $(cat "$WORK/scan.out")"
[[ -n $(jget cmd_id <"$WORK/scan.out") ]] || fail "(1) no cmd_id in: $(cat "$WORK/scan.out")"
START=$SECONDS
NEW=$FIRST
until newer "$NEW" "$FIRST"; do
  ((SECONDS - START < SCAN_BUDGET)) || fail "(1) inventory_at still $FIRST $SCAN_BUDGET s after the scan; agent log: $(tail -n 20 "$LOG")"
  sleep 1
  NEW=$(inventory_at)
  [[ -n $NEW ]] || NEW=$FIRST
done
pass "(1) scan answered 202; inventory_at $FIRST -> $NEW in $((SECONDS - START)) s"

# (2) Rate limit.
code=$(curl_api -o "$WORK/scan2.out" -w '%{http_code}' -X POST "$SERVER/api/v1/devices/$DEV/inventory-scan" \
  -H "Authorization: Bearer $ADMIN")
[[ $code == 429 ]] || fail "(2) second scan answered HTTP $code, want 429: $(cat "$WORK/scan2.out")"
pass "(2) second scan within 60 s answered 429"

# (3) Memory.
RSS1=$(agent_rss_kb)
[[ $RSS1 =~ ^[0-9]+$ ]] || fail "could not read VmRSS: '$RSS1'"
((RSS1 <= 2 * RSS0)) || fail "(3) VmRSS grew from $RSS0 kB to $RSS1 kB (more than 2x)"
pass "(3) VmRSS $RSS0 kB -> $RSS1 kB (within 2x)"

echo "e2e scan: all checks passed"
