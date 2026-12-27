#!/usr/bin/env bash
# Fail if a Windows binary imports the dynamic C runtime (VCRUNTIME*.dll,
# api-ms-win-crt-*), which needs the VC++ Redistributable on the target.
# Usage: scripts/check-windows-crt.sh [exe...]  (default: the x86_64 debug bins)
set -euo pipefail
cd "$(dirname "$0")/.."
d=target/x86_64-pc-windows-msvc/debug
[ $# -gt 0 ] || set -- "$d/rmm-agent.exe" "$d/rmm-watchdog.exe" "$d/rmm-session.exe" "$d/rmm-secure-root.exe"
rc=0
for f in "$@"; do
  # Read the imports first so a missing file or objdump failure fails the check.
  imports=$(llvm-objdump -p "$f") || { echo "FAIL $f: cannot read imports" >&2; rc=1; continue; }
  if grep -iE 'DLL Name: (vcruntime|api-ms-win-crt)' <<<"$imports"; then
    echo "FAIL $f imports the dynamic C runtime" >&2; rc=1
  else
    echo "ok $f"
  fi
done
exit $rc
