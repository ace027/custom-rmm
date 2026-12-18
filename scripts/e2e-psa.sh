#!/usr/bin/env bash
# End-to-end PSA simulator against the dev stack. Plays a PSA (an Entra app
# listed in RMM_INTEGRATION_APP_IDS) from first sync to a signed webhook:
#   (1) the app token PUTs a client and a site by PSA id and reads them back, then
#       scopes a technician to the client (PUT integration/technicians/.../clients)
#   (2) an admin creates a webhook subscription (device.updated, ticket.requested)
#       to a local receiver and keeps the one-time secret
#   (3) an agent (test platform, same harness as scripts/e2e-scan.sh) enrolls
#       into the synced client and runs
#   (4) the app token lists the client's devices and reads the device detail
#   (5) an on-behalf-of user token runs a catalog action on the device; the run
#       reaches a terminal status and its action.issue audit row carries
#       via = the app id
#   (6) the receiver got a device.updated delivery whose webhook-signature
#       verifies with the subscription secret (Standard Webhooks) and whose
#       data.id is the device
# api and notify are restarted with the PSA app id and the dev receiver
# settings, and restored to the .env settings on exit. Every wait has a timeout
# and prints the relevant log tail. Needs root or passwordless sudo, docker,
# cargo, curl and python3.
set -euo pipefail
cd "$(dirname "$0")/.."
ROOT=$PWD
PORT=${RMM_HTTPS_PORT:-443}
export RMM_HTTPS_PORT=$PORT
COMPOSE=(docker compose -f deploy/compose.yaml)
CA=$ROOT/deploy/dev/certs/ca.pem
TRUST=$ROOT/deploy/dev/trust
SERVER=https://localhost:$PORT
SUDO=()
[[ $(id -u) -eq 0 ]] || SUDO=(sudo)
RUN_BUDGET=120
HOOK_BUDGET=60
RECV_HOST=host.docker.internal

WORK=$(mktemp -d "${TMPDIR:-/tmp}/rmm-e2e-psa.XXXXXX")
BG_PID=
RECV_PID=
RESTART=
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
  [[ -z $RECV_PID ]] || kill "$RECV_PID" 2>/dev/null || true
  if [[ -n $RESTART ]]; then
    # Back to the settings in deploy/.env (the variables only lived in this script).
    { "${COMPOSE[@]}" up -d --wait api notify && reconnect_nginx; } >/dev/null 2>&1 \
      || echo "warning: could not restore api and notify" >&2
  fi
  "${SUDO[@]}" rm -rf "$WORK"
  exit "$rc"
}
trap cleanup EXIT

fail() { echo "FAIL $*" >&2; exit 1; }
pass() { echo "PASS $*"; }

# nginx resolves `api` once at startup; a recreated api container can get a new
# address, so recreate nginx too and wait until it proxies to the api again.
reconnect_nginx() {
  "${COMPOSE[@]}" up -d --wait --force-recreate --no-deps nginx || return 1
  for _ in $(seq 1 60); do
    curl -sf --noproxy '*' --max-time 5 --cacert "$CA" "$SERVER/healthz" >/dev/null && return 0
    sleep 1
  done
  return 1
}

scripts/dev-up.sh

RMM_ROOT_PUBKEYS=$(sed -n 's/^RMM_ROOT_PUBKEYS=//p' deploy/.env) cargo build -q --locked -p rmm-agent
AGENT=$ROOT/target/debug/rmm-agent

q() {
  "${COMPOSE[@]}" exec -T timescale psql -U rmm -d rmm -v ON_ERROR_STOP=1 -tAq \
    -c "SET rmm.service = 'on'; $1"
}
curl_api() { curl -sS --noproxy '*' --max-time 20 --cacert "$CA" "$@"; }
jget() { python3 -I -c 'import json,sys; v=json.load(sys.stdin)
for k in sys.argv[1:]: v=v[int(k)] if isinstance(v,list) else v[k]
print(v if v is not None else "")' "$@"; }

# --- Receiver on a free port: one JSON line per request (headers, body). ---
cat >"$WORK/receiver.py" <<'PY'
import json, sys
from http.server import BaseHTTPRequestHandler, HTTPServer

out, portfile = sys.argv[1], sys.argv[2]


class H(BaseHTTPRequestHandler):
    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("content-length", 0))).decode()
        with open(out, "a") as f:
            f.write(json.dumps({"headers": dict(self.headers), "body": body}) + "\n")
        self.send_response(200)
        self.send_header("content-length", "0")
        self.end_headers()

    def log_message(self, *a):
        pass


srv = HTTPServer(("0.0.0.0", 0), H)
with open(portfile, "w") as f:
    f.write(str(srv.server_port))
srv.serve_forever()
PY
: >"$WORK/hooks.jsonl"
python3 -I "$WORK/receiver.py" "$WORK/hooks.jsonl" "$WORK/port" &
RECV_PID=$!
for _ in $(seq 1 50); do
  [[ -s $WORK/port ]] && break
  sleep 0.1
done
[[ -s $WORK/port ]] || fail "receiver did not start"
RPORT=$(<"$WORK/port")

# --- api and notify with the PSA app id and the dev receiver. ---
APP=$(python3 -c 'import uuid; print(uuid.uuid4())')
RESTART=1
RMM_INTEGRATION_APP_IDS=$APP RMM_WEBHOOK_HOST_ALLOWLIST=$RECV_HOST RMM_NOTIFY_DEV_RECEIVER_HOSTS=$RECV_HOST \
  "${COMPOSE[@]}" up -d --wait api notify >"$WORK/up.log" 2>&1 \
  || fail "restart api and notify: $(tail -n 20 "$WORK/up.log")"
reconnect_nginx >>"$WORK/up.log" 2>&1 || fail "nginx did not reach the restarted api: $(tail -n 20 "$WORK/up.log")"

dev_token() { "${COMPOSE[@]}" exec -T api rmm-server dev-token "$@"; }
APPTOK=$(dev_token --app "$APP" --role RMM.Integration --sub psa-sim) || fail "app dev-token"
ADMIN=$(dev_token --role RMM.Admin --sub e2e-psa) || fail "admin dev-token"
OBO=$(dev_token --azp "$APP" --scp access_as_user --role RMM.Admin --sub e2e-psa-user) || fail "obo dev-token"
[[ -n $APPTOK && -n $ADMIN && -n $OBO ]] || fail "empty dev token"

tag=$RANDOM$RANDOM
PSA_CO=psa-co-$tag
PSA_SITE=psa-site-$tag

# (1) Sync a client and a site by PSA id, read them back.
code=$(curl_api -o "$WORK/c.out" -w '%{http_code}' -X PUT "$SERVER/api/v1/integration/clients/$PSA_CO" \
  -H "Authorization: Bearer $APPTOK" -H 'Content-Type: application/json' -d "{\"name\":\"e2e-psa-$tag\"}")
[[ $code == 201 ]] || fail "(1) put client HTTP $code: $(cat "$WORK/c.out")"
C1=$(jget id <"$WORK/c.out")
code=$(curl_api -o "$WORK/s.out" -w '%{http_code}' -X PUT \
  "$SERVER/api/v1/integration/clients/$PSA_CO/sites/$PSA_SITE" \
  -H "Authorization: Bearer $APPTOK" -H 'Content-Type: application/json' -d '{"name":"site-a"}')
[[ $code == 201 ]] || fail "(1) put site HTTP $code: $(cat "$WORK/s.out")"
S1=$(jget id <"$WORK/s.out")
code=$(curl_api -o "$WORK/c2.out" -w '%{http_code}' -X PUT "$SERVER/api/v1/integration/clients/$PSA_CO" \
  -H "Authorization: Bearer $APPTOK" -H 'Content-Type: application/json' -d "{\"name\":\"e2e-psa-$tag\"}")
[[ $code == 200 && $(jget id <"$WORK/c2.out") == "$C1" && $(jget psa_company_id <"$WORK/c2.out") == "$PSA_CO" ]] \
  || fail "(1) client read back (idempotent PUT) HTTP $code: $(cat "$WORK/c2.out")"
code=$(curl_api -o "$WORK/s2.out" -w '%{http_code}' -X PUT \
  "$SERVER/api/v1/integration/clients/$PSA_CO/sites/$PSA_SITE" \
  -H "Authorization: Bearer $APPTOK" -H 'Content-Type: application/json' -d '{"name":"site-a"}')
[[ $code == 200 && $(jget id <"$WORK/s2.out") == "$S1" && $(jget client_id <"$WORK/s2.out") == "$C1" ]] \
  || fail "(1) site read back HTTP $code: $(cat "$WORK/s2.out")"
pass "(1) app token synced client $C1 and site $S1 by PSA id; read back unchanged"
TECH_ID=psa-tech-$tag
code=$(curl_api -o "$WORK/t.out" -w '%{http_code}' -X PUT "$SERVER/api/v1/integration/technicians/$TECH_ID/clients" \
  -H "Authorization: Bearer $APPTOK" -H 'Content-Type: application/json' \
  -d "{\"display_name\":\"e2e tech\",\"psa_company_ids\":[\"$PSA_CO\"]}")
[[ $code == 200 && $(jget tech_id <"$WORK/t.out") == "$TECH_ID" && $(jget psa_company_ids 0 <"$WORK/t.out") == "$PSA_CO" ]] \
  || fail "(1) scope technician HTTP $code: $(cat "$WORK/t.out")"
pass "(1) app token scoped technician $TECH_ID to $PSA_CO"

# (2) Webhook subscription to the receiver.
code=$(curl_api -o "$WORK/w.out" -w '%{http_code}' -X POST "$SERVER/api/v1/webhooks" \
  -H "Authorization: Bearer $ADMIN" -H 'Content-Type: application/json' \
  -d "{\"url\":\"https://$RECV_HOST:$RPORT/hook\",\"event_types\":[\"device.updated\",\"ticket.requested\"],\"client_ids\":[\"$C1\"]}")
[[ $code == 201 ]] || fail "(2) create webhook HTTP $code: $(cat "$WORK/w.out")"
SECRET=$(jget secret <"$WORK/w.out")
[[ $SECRET == whsec_* ]] || fail "(2) no whsec_ secret in: $(cat "$WORK/w.out")"
# The API only accepts https URLs, but the dev receiver is plain http (notify
# allows that for RMM_NOTIFY_DEV_RECEIVER_HOSTS only), so switch the stored scheme.
SUB=$(jget id <"$WORK/w.out")
[[ $(q "update msp.webhook_subscription set url = 'http://$RECV_HOST:$RPORT/hook' where id = '$SUB' returning 1") == 1 ]] \
  || fail "(2) could not point subscription $SUB at the plain-http receiver"
pass "(2) subscription $SUB created; delivers to http://$RECV_HOST:$RPORT/hook"

# (3) Enroll and run an agent in the synced client.
M=$WORK/machine
mkdir -p "$M/dmi/id"
python3 -c 'import uuid; print(uuid.uuid4())' >"$M/dmi/id/product_uuid"
echo "E2E-SYS-$RANDOM$RANDOM" >"$M/dmi/id/product_serial"
echo "E2E-BRD-$RANDOM$RANDOM" >"$M/dmi/id/board_serial"
echo "RMM e2e" >"$M/dmi/id/sys_vendor"
echo "Simulated" >"$M/dmi/id/product_name"
# shellcheck disable=SC2016 # expanded by the inner sh
CMD=("${SUDO[@]}" env RMM_AGENT_EXTRA_CA="$CA" RUST_LOG="${RUST_LOG:-info}" NO_PROXY='*'
  RMM_AGENT_TELEMETRY_INTERVALS="hb=5,metric=30,inv=60" RMM_AGENT_TEST_PLATFORM=1
  unshare --mount --propagation private
  sh -c 'mount --bind "$1" /sys/class && shift && exec "$@"' sh "$M" "$AGENT")

body=$(curl_api -f -X POST "$SERVER/api/v1/enrollment-tokens" \
  -H "Authorization: Bearer $ADMIN" -H 'Content-Type: application/json' \
  -d "{\"client_id\":\"$C1\",\"site_id\":\"$S1\",\"expires_in_hours\":1,\"max_uses\":1,\"allow_reattach\":false}") \
  || fail "(3) create enrollment token"
TOKEN=$(jget token <<<"$body")
DIR=$WORK/state
out=$("${CMD[@]}" enroll --server "$SERVER" --token "$TOKEN" --state-dir "$DIR") || fail "(3) enroll"
AG=$(sed -n 's/^enrolled: agent_id=\([^ ]*\) status=\(.*\)$/\1/p' <<<"$out")
[[ -n $AG ]] || fail "(3) no agent id in enroll output: $out"
DEV=$(q "select device_id from tenant.agent where id = '$AG'")
[[ -n $DEV ]] || fail "(3) no device for agent $AG"
LOG=$WORK/agent.log
"${CMD[@]}" run --state-dir "$DIR" >"$LOG" 2>&1 &
BG_PID=$!
for _ in $(seq 1 60); do
  grep -q 'nats connected' "$LOG" && break
  sleep 0.5
done
grep -q 'nats connected' "$LOG" || fail "(3) agent did not connect: $(tail -n 20 "$LOG")"
pass "(3) agent $AG enrolled into $C1 and connected; device $DEV"

# (4) Reads with the app token: device list and detail with inventory.
deadline=$((SECONDS + 90))
until [[ -n $(curl_api -f "$SERVER/api/v1/devices/$DEV" -H "Authorization: Bearer $APPTOK" | jget inventory_at) ]]; do
  ((SECONDS < deadline)) || fail "(4) no inventory_at after 90 s; agent log: $(tail -n 20 "$LOG")"
  sleep 2
done
list=$(curl_api -f "$SERVER/api/v1/devices?client_id=$C1" -H "Authorization: Bearer $APPTOK") || fail "(4) list devices"
python3 -I -c '
import json, sys
items = json.load(sys.stdin)["items"]
assert [i["id"] for i in items] == [sys.argv[1]], items
assert items[0]["client_id"] == sys.argv[2], items' "$DEV" "$C1" <<<"$list" || fail "(4) device list for the client: $list"
detail=$(curl_api -f "$SERVER/api/v1/devices/$DEV" -H "Authorization: Bearer $APPTOK") || fail "(4) read device"
python3 -I -c '
import json, sys
d = json.load(sys.stdin)
assert d["id"] == sys.argv[1] and d["inventory"], d' "$DEV" <<<"$detail" || fail "(4) device detail lacks inventory: $detail"
pass "(4) app token listed the client's device and read its detail with inventory"

# (5) On-behalf-of action, audited with via = the app id.
body=$(curl_api -f -X PUT "$SERVER/api/v1/catalog" -H "Authorization: Bearer $ADMIN" \
  -H 'Content-Type: application/octet-stream' \
  --data-binary "@$TRUST/printing.spooler-restart.env") || fail "(5) upload spooler definition"
CID=$(jget content_id <<<"$body")
[[ ${#CID} -eq 64 ]] || fail "(5) no content id in catalog response: $body"
"${SUDO[@]}" mkdir -p "$DIR/test-spool"
echo "job $tag" | "${SUDO[@]}" tee "$DIR/test-spool/psa-1.spl" >/dev/null
resp=$(curl_api -f -X POST "$SERVER/api/v1/agents/$AG/actions" \
  -H "Authorization: Bearer $OBO" -H 'Content-Type: application/json' \
  -d "{\"definition_content_id\":\"$CID\",\"params\":{}}") || fail "(5) issue action: $resp"
CMD_ID=$(jget cmd_id <<<"$resp")
[[ -n $CMD_ID ]] || fail "(5) no cmd_id in: $resp"
deadline=$((SECONDS + RUN_BUDGET))
while :; do
  RUN=$(curl_api -f "$SERVER/api/v1/action-runs/$CMD_ID" -H "Authorization: Bearer $OBO") \
    || fail "(5) read action run $CMD_ID"
  status=$(jget status <<<"$RUN")
  [[ $status != queued && $status != running ]] && break
  ((SECONDS < deadline)) || fail "(5) run $CMD_ID still $status after $RUN_BUDGET s; agent log: $(tail -n 20 "$LOG")"
  sleep 1
done
[[ $status == succeeded ]] || fail "(5) status $status, want succeeded; run: $RUN; agent log: $(tail -n 20 "$LOG")"
audit=$(curl_api -f "$SERVER/api/v1/audit?client_id=$C1&action=action.issue" -H "Authorization: Bearer $ADMIN") \
  || fail "(5) read audit"
python3 -I -c '
import json, sys
cmd, app = sys.argv[1:]
rows = [r for r in json.load(sys.stdin)["items"] if r["detail"].get("cmd_id") == cmd]
assert len(rows) == 1 and rows[0]["detail"].get("via") == app, rows' "$CMD_ID" "$APP" <<<"$audit" \
  || fail "(5) no action.issue audit row for $CMD_ID with via=$APP: $audit"
pass "(5) on-behalf-of action $CMD_ID succeeded; audit row records via=$APP"

# (6) A signed device.updated delivery reached the receiver.
python3 -I - "$WORK/hooks.jsonl" "$SECRET" "$DEV" "$HOOK_BUDGET" >"$WORK/verify.out" 2>&1 <<'PY' || { cat "$WORK/verify.out" >&2; fail "(6) no verified device.updated delivery for $DEV within $HOOK_BUDGET s; notify log: $("${COMPOSE[@]}" logs --tail 20 notify 2>&1)"; }
import base64, hashlib, hmac, json, sys, time

path, secret, dev, budget = sys.argv[1], sys.argv[2], sys.argv[3], int(sys.argv[4])
key = base64.b64decode(secret.removeprefix("whsec_"))
deadline = time.time() + budget
seen = []
while time.time() < deadline:
    with open(path) as f:
        lines = f.readlines()
    for line in lines:
        # The receiver appends concurrently: skip half-written or malformed records.
        try:
            r = json.loads(line)
            h = {k.lower(): v for k, v in r["headers"].items()}
            msg = f'{h["webhook-id"]}.{h["webhook-timestamp"]}.{r["body"]}'.encode()
            want = base64.b64encode(hmac.new(key, msg, hashlib.sha256).digest()).decode()
            sigs = [s.split(",", 1)[1] for s in h["webhook-signature"].split() if s.startswith("v1,")]
            b = json.loads(r["body"])
        except (ValueError, KeyError, AttributeError):
            continue
        seen.append((b.get("type"), b.get("data", {}).get("id"), want in sigs))
        if b.get("type") == "device.updated" and b["data"]["id"] == dev and want in sigs and b["id"] == h["webhook-id"]:
            print("verified", h["webhook-id"])
            sys.exit(0)
    time.sleep(1)
print("deliveries seen (type, data.id, signature ok):", seen)
sys.exit(1)
PY
pass "(6) receiver got a device.updated delivery for $DEV with a valid webhook-signature ($(<"$WORK/verify.out"))"

echo "e2e psa: all checks passed"
