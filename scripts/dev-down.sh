#!/usr/bin/env bash
# Stop the dev stack. With --wipe also delete its volumes and the generated
# dev state (deploy/.env, deploy/dev; both gitignored) so dev-up.sh starts fresh.
set -euo pipefail
cd "$(dirname "$0")/.."
wipe=
case "${1:-}" in
  --wipe) wipe=1 ;;
  "") ;;
  *) echo "usage: $0 [--wipe]" >&2; exit 2 ;;
esac
[[ $# -le 1 ]] || { echo "usage: $0 [--wipe]" >&2; exit 2; }

if [[ -z $wipe ]]; then
  docker compose -f deploy/compose.yaml down
  exit 0
fi
docker compose -f deploy/compose.yaml down -v
# recording.key may be owned by uid 10001, so removal needs root.
rm=(rm -rf deploy/.env deploy/dev)
if [[ $(id -u) -ne 0 ]]; then
  rm=(sudo -n "${rm[@]}")
fi
"${rm[@]}" 2>/dev/null || {
  echo "error: cannot remove deploy/.env and deploy/dev (files owned by uid 10001); run: sudo rm -rf deploy/.env deploy/dev" >&2
  exit 1
}
echo "removed volumes, deploy/.env and deploy/dev"
