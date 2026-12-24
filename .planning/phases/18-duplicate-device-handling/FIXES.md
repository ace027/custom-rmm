# Phase 18: Duplicate device handling — Review Fixes

Fixes applied by the review loop, one section per cycle. Re-review decides whether each one holds.

## Cycle 1

**Date**: 2026-12-22
**Checks**: 9/9 passed
**Files changed**: `crates/rmm-api/tests/enroll.rs`, `crates/rmm-db/src/repo.rs`

| Finding | Severity | File | Agent | Status | Notes |
|---------|----------|------|-------|--------|-------|
| F-001 | major | `crates/rmm-db/src/repo.rs` | engineering-backend-architect | fix applied | F-001 fixed. `merge_device` now returns `Conflict` ("the original has a newer agent; reject this device instead") when the original has an `active` agent enrolled after the duplicate's newest `suspect_clone` agent. The new test enrolls two held duplicates, merges the newer, then checks that merging the older gets 409 and the newer agent stays `active`. Nothing committed. |
