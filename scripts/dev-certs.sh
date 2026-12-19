#!/usr/bin/env bash
# Generate a dev CA and server certificate under deploy/dev/certs.
# Idempotent: existing certs are kept unless --force is given.
# RMM_DEV_CERT_SANS (env, else deploy/.env) adds comma-separated SAN entries
# (openssl syntax, e.g. IP:192.168.250.10). When the wanted list changes, only
# the server key and cert are reissued; the CA stays the same.
set -euo pipefail
cd "$(dirname "$0")/.."
dir=deploy/dev/certs

extras=${RMM_DEV_CERT_SANS:-}
if [[ -z $extras && -f deploy/.env ]]; then
  extras=$(sed -n 's/^RMM_DEV_CERT_SANS=//p' deploy/.env | tail -n1)
fi
extras=$(printf '%s' "$extras" | tr -d ' \r')
sans="DNS:localhost,DNS:rmm.local,IP:127.0.0.1"
if [[ -n $extras ]]; then
  IFS=, read -ra entries <<<"$extras"
  for e in "${entries[@]}"; do
    if [[ ! $e =~ ^(DNS:[A-Za-z0-9.*-]+|IP:[0-9A-Fa-f:.]+)$ ]]; then
      echo "invalid RMM_DEV_CERT_SANS entry: '$e' (expected DNS:name or IP:addr)" >&2
      exit 1
    fi
  done
  sans="$sans,$extras"
fi

issue_server() {
  openssl ecparam -name prime256v1 -genkey -noout -out "$dir/server-key.pem"
  openssl req -new -key "$dir/server-key.pem" -subj "/CN=localhost" -out "$dir/server.csr"
  printf 'subjectAltName=%s\nbasicConstraints=CA:FALSE\nkeyUsage=digitalSignature\nextendedKeyUsage=serverAuth\n' "$sans" >"$dir/server.ext"
  openssl x509 -req -in "$dir/server.csr" -CA "$dir/ca.pem" -CAkey "$dir/ca-key.pem" \
    -CAcreateserial -days 825 -sha256 -extfile "$dir/server.ext" -out "$dir/server.pem"
  rm -f "$dir/server.csr" "$dir/server.ext" "$dir/ca.srl"
  printf '%s\n' "$sans" >"$dir/server.sans"
  # The nginx container runs as a different uid, so the server key must be
  # world-readable. This is acceptable only because deploy/dev is gitignored
  # and the cert is for local development.
  chmod 644 "$dir/server-key.pem" "$dir/server.pem"
}

force=${1:-}
if [[ $force != "--force" && -f $dir/ca.pem && -f $dir/ca-key.pem && -f $dir/server.pem && -f $dir/server-key.pem ]]; then
  if [[ -f $dir/server.sans ]]; then
    [[ $(<"$dir/server.sans") == "$sans" ]] && same=1 || same=0
  else
    # Old install: leave it alone unless extras are wanted.
    [[ -z $extras ]] && same=1 || same=0
  fi
  if [[ $same == 1 ]]; then
    echo "dev certs already exist in $dir (use --force to regenerate)"
    exit 0
  fi
  issue_server
  echo "reissued dev server certificate for: $sans"
  exit 0
fi

mkdir -p "$dir"
openssl ecparam -name prime256v1 -genkey -noout -out "$dir/ca-key.pem"
openssl req -x509 -new -key "$dir/ca-key.pem" -sha256 -days 825 \
  -subj "/CN=rmm dev CA" -out "$dir/ca.pem"
issue_server
chmod 600 "$dir/ca-key.pem"
chmod 644 "$dir/ca.pem"
echo "generated dev certs in $dir"
