#!/bin/bash
# First install on a fresh Ubuntu 24.04 server (docs/runbooks/deployment.md):
#   curl -fsSLO https://github.com/ace027/custom-rmm/releases/latest/download/install.sh
#   sudo bash install.sh
# Checks that the server kit was built and signed by this repository's release workflow, installs
# it, and starts `mspctl setup`. Arguments go to `mspctl setup`.
set -euo pipefail

repo=ace027/custom-rmm
cosign=ghcr.io/sigstore/cosign/cosign@sha256:b29487e48205d875c324c79583e2806d9d269c0fa299e0861bbec023d8430c8b # v3.0.2

die() { echo "install.sh: $*" >&2; exit 1; }
[[ $EUID -eq 0 ]] || die "run it with sudo"
# shellcheck disable=SC1091
. /etc/os-release
[[ ${ID:-} == ubuntu && ${VERSION_ID:-} == 24.04 ]] || die "this needs Ubuntu 24.04"
[[ $(dpkg --print-architecture) == amd64 ]] || die "this needs a 64-bit Intel or AMD server"

echo "==> installing Docker"
export DEBIAN_FRONTEND=noninteractive
apt-get update -q >/dev/null
apt-get install -y -q curl docker.io python3 >/dev/null

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
chmod 755 "$work" # the signature checker does not run as root
cd "$work"
get() { curl -fsSL --proto '=https' --proto-redir '=https' -o "$2" "$1"; }
echo "==> downloading and checking the server kit"
base=https://github.com/$repo/releases/latest/download
get "$base/release.json" release.json
get "$base/release.sigstore.json" release.sigstore.json
chmod 644 release.json release.sigstore.json
docker run --rm --read-only --tmpfs /tmp -e HOME=/tmp -v "$work:/release:ro" "$cosign" verify-blob \
  --bundle /release/release.sigstore.json \
  --certificate-identity "https://github.com/$repo/.github/workflows/release.yml@refs/heads/main" \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com \
  /release/release.json || die "the release is not signed by its release workflow. Nothing was installed."
read -r seq tag sum < <(python3 -I -c '
import json, sys
r = json.load(open(sys.argv[1]))
print(int(r["seq"]), r["tag"], r["files"]["kit.tar.gz"]["sha256"])' release.json)
[[ $tag =~ ^[a-z0-9.-]+$ && $sum =~ ^[0-9a-f]{64}$ ]] || die "the release description is not valid"
installed=$(basename "$(readlink /usr/local/lib/msp/current || true)")
[[ ! $installed =~ ^[0-9]+$ ]] || ((seq >= installed)) || die "this server has kit $installed, which is newer than $seq"
get "https://github.com/$repo/releases/download/$tag/kit.tar.gz" kit.tar.gz
echo "$sum  kit.tar.gz" | sha256sum -c --quiet - || die "the server kit does not match the signed release"

dest=/usr/local/lib/msp/$seq
rm -rf "$dest"
mkdir -p "$dest"
tar -xzf kit.tar.gz -C "$dest" --no-same-owner
ln -sfn "$dest" /usr/local/lib/msp/current
ln -sfn /usr/local/lib/msp/current/mspctl /usr/local/bin/mspctl
cd /
if [[ -t 0 ]]; then exec mspctl setup "$@"; fi
exec mspctl setup "$@" </dev/tty
