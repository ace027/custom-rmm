#!/usr/bin/env bash
# The same as offline-sign.ps1, for a Linux live USB: signs the trust manifest
# next to this file with the root key, on a computer without a network.
#
# Usage: bash offline-sign.sh
# Environment, for a test with throwaway keys: RMM_KEY_FILE, RMM_NEW_KEY_FOLDER,
# RMM_COPY_FOLDER, RMM_TEST_WITH_NETWORK=1, RMM_SIGN_PASSPHRASE.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
draft=$here/manifest.json
current=$here/manifest-current.env
out=$here/manifest.env
die() { echo "error: $*" >&2; exit 1; }

[[ -f $here/rmm-sign && -f $draft ]] || die "rmm-sign or manifest.json is missing. Prepare the USB stick again."
echo "rmm-sign fingerprint: $(sha256sum "$here/rmm-sign" | cut -c1-16)"
echo "Compare it with the one that the other computer shows."

# In memory: the stick may not allow programs to run.
work=$(mktemp -d /dev/shm/rmm-sign.XXXXXX)
trap 'rm -rf "$work"' EXIT
install -m 700 "$here/rmm-sign" "$work/rmm-sign"
sign=$work/rmm-sign

while [[ -z ${RMM_TEST_WITH_NETWORK:-} ]]; do
  up=$(ip -o link show up | awk -F': ' '$2 != "lo" && /LOWER_UP/ { print $2 }')
  [[ -n $up ]] || break
  echo "This computer still has a network: ${up//$'\n'/, }"
  read -rp "Turn off Wi-Fi and unplug the cable, then press Enter. "
done

public_key() {
  local key
  key=$("$sign" pubkey --backend "file:$1" | sed -n 's/^public_key: //p') || true
  [[ $key =~ ^[0-9a-f]{64}$ ]] || die "cannot open $1. Is the passphrase right?"
  echo "$key"
}
# Which disk or stick a path is on.
device() { stat -L -c %d "$1"; }
off_this_stick() {
  [[ $(device "$1") != "$(device "$here")" ]] \
    || die "$1 is on this stick, which goes back to a computer with a network. The root key must be on another one."
}
secret() { local s; read -rsp "$1: " s; echo >&2; printf %s "$s"; }

if [[ ! -f $current ]]; then
  first=1
  echo "There is no manifest yet, so this makes a new root key."
  new=${RMM_NEW_KEY_FOLDER:-}
  copy=${RMM_COPY_FOLDER:-}
  [[ -n $new ]] || read -rp "Folder for the root key (a new USB stick): " new
  [[ -n $copy ]] || read -rp "Folder for its copy (another new USB stick): " copy
  [[ -d $new && -d $copy ]] || die "both folders must exist"
  new=$(cd "$new" && pwd) copy=$(cd "$copy" && pwd)
  [[ $new != "$copy" ]] || die "the copy needs another place"
  off_this_stick "$new"
  off_this_stick "$copy"
  key_file=$new/root.age
  if [[ -e $key_file ]]; then
    echo "$key_file is there from an earlier try. Going on with it."
    if [[ -z ${RMM_SIGN_PASSPHRASE:-} ]]; then
      RMM_SIGN_PASSPHRASE=$(secret "Its passphrase")
      export RMM_SIGN_PASSPHRASE
    fi
  elif [[ -e $copy/root.age ]]; then
    die "there is a root key in $copy but not in $new. Swap the two, or use an empty stick."
  elif [[ -z ${RMM_SIGN_PASSPHRASE:-} ]]; then
    echo "Choose a passphrase of at least six random words. Without it the key is useless."
    pass=$(secret "Passphrase")
    ((${#pass} >= 20)) || die "that passphrase is too short"
    [[ $pass == "$(secret "The same again")" ]] || die "the two are different"
    export RMM_SIGN_PASSPHRASE=$pass
  fi
  [[ -e $key_file ]] || "$sign" keygen-root --out "$key_file" >/dev/null || die "the root key was not made"
  [[ -e $copy/root.age ]] || cp "$key_file" "$copy/root.age"
  root=$(public_key "$key_file")
  [[ $(public_key "$copy/root.age") == "$root" ]] || die "the root key and its copy are not the same key"
  sed "s/ROOT_PUBLIC_KEY/$root/" "$draft" >"$work/draft"
  grep -q "$root" "$work/draft" || die "the draft is for another root key. Prepare the USB stick again."
  cat "$work/draft" >"$draft"
  prev=()
else
  first=
  key_file=${RMM_KEY_FILE:-}
  [[ -n $key_file ]] || key_file=$(find /media /mnt /run/media -maxdepth 4 -name root.age -type f 2>/dev/null | head -n 1)
  [[ -n $key_file ]] || read -rp "Put in the USB stick with the root key. Where is root.age: " key_file
  off_this_stick "$key_file"
  echo "Root key: $key_file"
  if [[ -z ${RMM_SIGN_PASSPHRASE:-} ]]; then
    RMM_SIGN_PASSPHRASE=$(secret "Passphrase of the root key")
    export RMM_SIGN_PASSPHRASE
  fi
  root=$(public_key "$key_file")
  # The server is not trusted here: the manifest it gave must be signed by this key.
  # As of the day it was signed, because it may have expired.
  when=$("$sign" inspect "$current" | sed -n 's/^ *"issued_at": \([0-9]*\).*/\1/p' | head -n 1)
  "$sign" verify --roots "$root" --root-threshold 1 --now "$when" "$current" >/dev/null \
    || die "the current manifest was not signed with this root key. Do not sign. Find out why first."
  prev=(--prev "$current")
fi

echo "Below, lines with - go away and lines with + are new. Read them before you type yes."
"$sign" sign --type manifest --in "$draft" --backend "file:$key_file" --out "$out" --force "${prev[@]}" \
  || die "nothing was signed"
"$sign" verify --roots "$root" --root-threshold 1 "$out" >/dev/null || die "the new manifest does not verify"
printf %s "$root" >"$here/root.pub"
sync
echo
echo "Root public key: $(sed 's/..../& /g' <<<"$root")"
if [[ -n $first ]]; then
  echo "Write it in your key register now. The other computer asks you to compare it."
fi
echo "Done. Take this USB stick back to the other computer."
[[ -z $first ]] || echo "Keep the root key in a safe, its copy in another building, and the passphrase apart from both."
