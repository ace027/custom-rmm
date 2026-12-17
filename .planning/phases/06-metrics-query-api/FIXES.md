# Phase 6: Metrics query API — Review Fixes

Fixes applied by the review loop, one section per cycle. Re-review decides whether each one holds.

## Cycle 1

**Date**: 2026-12-17
**Checks**: 10/10 passed
**Files changed**: `crates/rmm-db/src/metrics.rs`, `crates/rmm-db/tests/metrics.rs`

| Finding | Severity | File | Agent | Status | Notes |
|---------|----------|------|-------|--------|-------|
| F-001 | major | `crates/rmm-db/src/metrics.rs` | engineering-backend-architect | not fixed | partial |
| F-002 | major | `crates/rmm-db/tests/metrics.rs` | engineering-backend-architect | not fixed | partial |
| F-004 | major | `crates/rmm-db/src/metrics.rs (also crates/rmm-api/src/metrics.rs)` | engineering-senior-developer | fix applied | pick_bucket now requires ceil(window/bucket) + 1 <= MAX_POINTS, so a window that doesn't start on a bucket boundary still fits under the 2000-point cap. I updated the doc comment and the boundary assertions (2000 became 1999 for the 60 s and 86400 s edges). |
