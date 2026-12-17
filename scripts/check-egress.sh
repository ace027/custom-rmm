#!/usr/bin/env bash
# Prove network isolation: against the running dev stack, ingest and authd cannot
# open outbound connections and only api and notify sit on the egress network;
# the dev and production compose files agree on network membership.
set -euo pipefail
cd "$(dirname "$0")/.."

fail() { echo "FAIL: $*" >&2; exit 1; }
compose=(docker compose -f deploy/compose.yaml)

for svc in ingest authd; do
  if "${compose[@]}" exec -T "$svc" /usr/local/bin/rmm-server healthcheck https://1.1.1.1/ >/dev/null 2>&1; then
    fail "$svc reached https://1.1.1.1/"
  fi
  echo "ok: $svc has no outbound access"
done

members=$(docker network inspect rmm_egress --format '{{range .Containers}}{{.Name}} {{end}}') \
  || fail "network rmm_egress not found (is the dev stack up?)"
got=$(for n in $members; do docker inspect --format '{{index .Config.Labels "com.docker.compose.service"}}' "$n"; done | sort | tr '\n' ' ')
[[ $got == "api notify " ]] || fail "rmm_egress members are '$got', want 'api notify '"
echo "ok: egress network members: $got"

# Static check of both compose files (prod with dummy values for required vars).
prodenv=$(mktemp)
trap 'rm -f "$prodenv"' EXIT
sed -E 's/^([A-Z0-9_]+)=$/\1=\/placeholder/' deploy/.env.production.example >"$prodenv"
for pair in "deploy/compose.yaml:dev" "deploy/compose.prod.yaml:prod"; do
  file=${pair%%:*} kind=${pair##*:}
  if [[ $kind == prod ]]; then
    docker compose -f "$file" --env-file "$prodenv" config --format json
  else
    docker compose -f "$file" config --format json
  fi | python3 -I -c '
import json, sys
kind = sys.argv[1]
c = json.load(sys.stdin)
nets = c["networks"]
if nets["backend"].get("internal") is not True:
    sys.exit("backend network is not internal")
members = lambda n: sorted(k for k, v in c["services"].items() if n in v.get("networks", {}))
egress = members("egress")
if egress != ["api", "notify"]:
    sys.exit(f"{kind}: egress members {egress}, want [api, notify]")
for k, v in c["services"].items():
    if "default" in v.get("networks", {}):
        sys.exit(f"{kind}: {k} is on the default network")
if kind == "prod" and "devports" in nets:
    sys.exit("prod defines devports")
if kind == "prod" and members("devports"):
    sys.exit("prod attaches services to devports")
' "$kind" || fail "$file network membership"
  echo "ok: $file network membership"
done
echo "egress check passed"
