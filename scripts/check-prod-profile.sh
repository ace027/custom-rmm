#!/usr/bin/env bash
# Prove the production profile accepts a good configuration and rejects each
# development shortcut. Needs neither Docker nor a database. Exits 1 on any FAIL.
set -euo pipefail
cd "$(dirname "$0")/.."

fail=0
report() { # status message
  printf '%s %s\n' "$1" "$2"
  if [ "$1" = FAIL ]; then fail=1; fi
}

cargo build -q -p rmm-server
bin=target/debug/rmm-server

good=(
  RMM_DATABASE_URL=postgres://rmm:0123456789abcdef@timescale:5432/rmm
  RMM_ROOT_PUBKEYS=d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a
  RMM_ENTRA_TENANT_ID=00000000-0000-0000-0000-000000000001
  RMM_ENTRA_AUDIENCE=api://rmm
  RMM_NATS_PUBLIC_URL=wss://rmm.example.org/nats
  RMM_RECORDING_KEY_FILE=/run/rmm-recording.key
)

# run_case ROLE EXPECTED_VAR|- NAME [VAR=value ...]: run check-config with a
# clean environment of $good plus overrides. `VAR=` removes VAR.
run_case() {
  local role=$1 want=$2 name=$3
  shift 3
  local -a env_args=("${good[@]}" "$@")
  local out rc=0
  out=$(env -i PATH="$PATH" "${env_args[@]}" "$bin" check-config --role "$role" 2>&1) || rc=$?
  if [ "$want" = - ]; then
    if [ "$rc" -eq 0 ]; then report PASS "$role: $name"; else report FAIL "$role: $name (exit $rc: $out)"; fi
  elif [ "$rc" -eq 1 ] && grep -q "config: $want:" <<<"$out"; then
    report PASS "$role: $name rejected ($want)"
  else
    report FAIL "$role: $name not rejected as $want (exit $rc: $out)"
  fi
}

# Later assignments win in env(1); an empty value counts as unset for every check.
for role in api ingest authd; do
  run_case "$role" - "good production configuration"
  run_case "$role" - "explicit RMM_PROFILE=production" RMM_PROFILE=production
  run_case "$role" RMM_AUTH_ALLOW_DEV "dev tokens enabled" RMM_AUTH_ALLOW_DEV=1
  run_case "$role" RMM_AUTH_DEV_PUBKEY_FILE "dev token key" RMM_AUTH_DEV_PUBKEY_FILE=/run/rmm-auth/dev-pub.pem
  run_case "$role" RMM_WEBAUTHN_AAGUIDS "dev AAGUID" RMM_WEBAUTHN_AAGUIDS=726d6d2d6465762d66616b652d6b6579
  run_case "$role" RMM_ROOT_PUBKEYS "empty root keys" RMM_ROOT_PUBKEYS=
  run_case "$role" RMM_DATABASE_URL "example database password" \
    RMM_DATABASE_URL=postgres://rmm:dev-only-pg-password@timescale:5432/rmm
done
run_case api RMM_ENTRA_TENANT_ID "empty Entra tenant" RMM_ENTRA_TENANT_ID=
run_case api RMM_ENTRA_AUDIENCE "empty Entra audience" RMM_ENTRA_AUDIENCE=
run_case api RMM_NATS_PUBLIC_URL "unset public NATS URL" RMM_NATS_PUBLIC_URL=
run_case api RMM_NATS_PUBLIC_URL "ws:// public NATS URL" RMM_NATS_PUBLIC_URL=ws://rmm.example.org/nats
run_case api RMM_NATS_PUBLIC_URL "localhost public NATS URL" RMM_NATS_PUBLIC_URL=wss://localhost/nats
run_case api RMM_NATS_PUBLIC_URL "127.0.0.1 public NATS URL" RMM_NATS_PUBLIC_URL=wss://127.0.0.1:443/nats
run_case api RMM_RECORDING_KEY_FILE "no recording key" RMM_RECORDING_KEY_FILE=

exit "$fail"
