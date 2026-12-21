# Phase 16: Real-time device presence and change events — Review Fixes

Fixes applied by the review loop, one section per cycle. Re-review decides whether each one holds.

## Cycle 1

**Date**: 2026-12-21
**Checks**: 14/14 passed
**Files changed**: `crates/rmm-api/tests/webhooks.rs`, `crates/rmm-db/migrations/0016_device_online_event.sql`, `crates/rmm-db/src/webhooks.rs`, `crates/rmm-db/tests/webhooks.rs`

| Finding | Severity | File | Agent | Status | Notes |
|---------|----------|------|-------|--------|-------|
| F-001 | major | `crates/rmm-db/src/webhooks.rs (also crates/rmm-db/migrations/0016_device_online_event.sql)` | engineering-senior-developer | not fixed | partial |
| F-002 | critical | `crates/rmm-db/migrations/0016_device_online_event.sql (also crates/rmm-db/src/webhooks.rs)` | engineering-senior-developer | not fixed | partial |
