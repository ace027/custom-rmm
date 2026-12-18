# Phase 9: notify delivery service with egress guards — Review Fixes

Fixes applied by the review loop, one section per cycle. Re-review decides whether each one holds.

## Cycle 1

**Date**: 2026-12-17
**Checks**: 16/19 passed
**Files changed**: `scripts/check-egress.sh`

| Finding | Severity | File | Agent | Status | Notes |
|---------|----------|------|-------|--------|-------|
| F-001 | major | `scripts/check-egress.sh` | engineering-senior-developer | fix applied | F-001 fixed in scripts/check-egress.sh. The probe now targets http://1.1.1.1:80/, so the TCP connect is attempted. ingest and authd pass only if the output contains "connect 1.1.1.1:80", which is the connect-failure text from probe(). A 2xx or non-2xx reply, or a timeout, now fails the check. A positive control runs the same probe from notify. It must get past the connect (no connect error, no timeout), so the check can fail. |

## Cycle 2

**Date**: 2026-12-17
**Checks**: 16/19 passed
**Files changed**: `scripts/check-egress.sh`

| Finding | Severity | File | Agent | Status | Notes |
|---------|----------|------|-------|--------|-------|
| F-001 | major | `scripts/check-egress.sh` | engineering-senior-developer | fix applied | F-001 fixed in scripts/check-egress.sh. The notify control now passes only on exit 0 with empty output, or a non-zero exit with output starting `unhealthy:`. `healthcheck` prints exactly `unhealthy: ...` on a non-2xx reply (main.rs:128, 210). `probe()` no longer swallows the exit status. It sets `rc` and `out` separately, and the ingest/authd negative checks use it too. |
