# Phase 7: Catalog read and on-behalf-of actions — Review Fixes

Fixes applied by the review loop, one section per cycle. Re-review decides whether each one holds.

## Cycle 1

**Date**: 2026-12-17
**Checks**: 8/9 passed
**Files changed**: `crates/rmm-api/src/actions.rs`, `crates/rmm-api/tests/obo_actions.rs`

| Finding | Severity | File | Agent | Status | Notes |
|---------|----------|------|-------|--------|-------|
| F-001 | major | `crates/rmm-api/src/actions.rs` | engineering-backend-architect | fix applied | `get_action_run` now takes `Caller` and accepts User callers holding Admin or Technician, the same check `issue_action` uses. It reads the run under `caller.scope` with `claims.actor()`, so RLS returns 404 for runs in other clients. The Integration identity gets 403. The 403 and 404 descriptions in the OpenAPI annotation are updated. |
