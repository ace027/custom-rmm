# Phase 3: Client and site upsert with offboarding — Review Fixes

Fixes applied by the review loop, one section per cycle. Re-review decides whether each one holds.

## Cycle 1

**Date**: 2026-12-17
**Checks**: 10/10 passed
**Files changed**: `crates/rmm-db/src/psa.rs`, `crates/rmm-db/tests/psa.rs`

| Finding | Severity | File | Agent | Status | Notes |
|---------|----------|------|-------|--------|-------|
| F-001 | major | `crates/rmm-api/src/integration.rs (with crates/rmm-db/src/psa.rs)` | engineering-senior-developer | fix applied | F-001 and F-002 share one root cause, so one fix covers both. `psa::offboard_client` now updates agents with status `active`, `suspect_clone` or `revoked`, and returns all of them. A retry after a failed kick publish now republishes the kicks instead of returning 200 with an empty list. I changed two tests to expect this, but I could not run them. |
| F-002 | major | `crates/rmm-db/src/psa.rs (used at crates/rmm-api/src/integration.rs)` | engineering-senior-developer | fix applied | F-001 and F-002 share one root cause, so one fix covers both. `psa::offboard_client` now updates agents with status `active`, `suspect_clone` or `revoked`, and returns all of them. A retry after a failed kick publish now republishes the kicks instead of returning 200 with an empty list. I changed two tests to expect this, but I could not run them. |
