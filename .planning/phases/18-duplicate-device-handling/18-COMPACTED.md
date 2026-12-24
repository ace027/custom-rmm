---
phase: 18-duplicate-device-handling
compacted: 2026-12-22
original_summaries: [18-01-SUMMARY.md]
requirements_satisfied: [REQ-19]
---

# Phase 18: Duplicate device handling — Compacted Summary

## Deliverables
- 18-01 Merge a held duplicate and archive a stale device (Complete with Warnings): crates/rmm-api/src/admin.rs, crates/rmm-api/src/devices.rs, crates/rmm-api/src/enroll.rs, crates/rmm-api/src/lib.rs, crates/rmm-api/tests/enroll.rs, crates/rmm-db/migrations/0018_device_merge.sql, crates/rmm-db/src/devices.rs, crates/rmm-db/src/repo.rs, docs/openapi.json, docs/spec.md

## Decisions
- 18-01: Tombstones are filtered out of fingerprint matches in Rust, so the checked query and its `.sqlx` cache entry are unchanged.
- 18-01: Merge returns 409 "device changed; retry" if `possible_clone_of` changes between the first read and the lock.
- 18-01: spec.md did not describe approve or reject, so the new text is under the "Data model" rules.

## Conventions and Open Questions
- 18-01 convention: Merge returns 200 `{"device_id"}`, archive returns 204. Both return 404, 409 with a plain message, or 503 (repeat to republish the kick).
- 18-01 convention: Device list and detail now include `possible_clone_of` (null across clients) and `merged_into`. `since_seq` with no status filter returns every status.

## Files Modified
| File | Change |
|------|--------|
| `crates/rmm-api/src/admin.rs` | 18-01: Merge a held duplicate and archive a stale device |
| `crates/rmm-api/src/devices.rs` | 18-01: Merge a held duplicate and archive a stale device |
| `crates/rmm-api/src/enroll.rs` | 18-01: Merge a held duplicate and archive a stale device |
| `crates/rmm-api/src/lib.rs` | 18-01: Merge a held duplicate and archive a stale device |
| `crates/rmm-api/tests/enroll.rs` | 18-01: Merge a held duplicate and archive a stale device |
| `crates/rmm-db/migrations/0018_device_merge.sql` | 18-01: Merge a held duplicate and archive a stale device |
| `crates/rmm-db/src/devices.rs` | 18-01: Merge a held duplicate and archive a stale device |
| `crates/rmm-db/src/repo.rs` | 18-01: Merge a held duplicate and archive a stale device |
| `docs/openapi.json` | 18-01: Merge a held duplicate and archive a stale device |
| `docs/spec.md` | 18-01: Merge a held duplicate and archive a stale device |

## Verification
- 18-01 (REQ-19): 9/9 verification commands passed

## Agents
- 18-01: engineering-backend-architect

## Also Covered
- crates/rmm-api/tests/devices.rs
- crates/rmm-api/tests/auth_classification.rs
- crates/rmm-api/tests/caller_scope.rs
- crates/rmm-db/tests/
