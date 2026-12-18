---
phase: 12-bulk-actions-with-dry-run-and-confirmation
compacted: 2026-12-18
original_summaries: [12-01-SUMMARY.md, 12-02-SUMMARY.md]
requirements_satisfied: [REQ-13]
---

# Phase 12: Bulk actions with dry run and confirmation — Compacted Summary

## Deliverables
- 12-01 Bulk action dry run, confirmation token and staggered dispatch (Complete): crates/rmm-api/src/bulk.rs, crates/rmm-api/src/cursor.rs, crates/rmm-api/src/lib.rs, crates/rmm-api/src/scan.rs, crates/rmm-api/src/state.rs, crates/rmm-api/tests/bulk.rs, crates/rmm-db/src/actions.rs, docs/openapi.json
- 12-02 Device cap setting and bulk-action runbook (Complete)

## Decisions
- 12-01: The execute handler checks the token before the command key. A missing key returns 503 after token verification and before the audit write.
- 12-01: Params are hashed with `serde_json::to_vec` of the request value, so preview and execute must send the same params shape.
- 12-01: Preview and execute share one `resolve` function (client lookup, `device_ids` checks, definition and params check, targets, cap).

## Conventions and Open Questions
- 12-01 convention: Plan 12-02 passes `RMM_BULK_DEVICE_CAP` through `AppState::with_bulk_cap` in crates/rmm-server/src/api.rs.
- 12-01 convention: Token tag mismatch returns 409, and malformed or expired tokens return 422. Dispatch failures are only logged with `tracing::warn`.

## Files Modified
| File | Change |
|------|--------|
| `crates/rmm-api/src/bulk.rs` | 12-01: Bulk action dry run, confirmation token and staggered dispatch |
| `crates/rmm-api/src/cursor.rs` | 12-01: Bulk action dry run, confirmation token and staggered dispatch |
| `crates/rmm-api/src/lib.rs` | 12-01: Bulk action dry run, confirmation token and staggered dispatch |
| `crates/rmm-api/src/scan.rs` | 12-01: Bulk action dry run, confirmation token and staggered dispatch |
| `crates/rmm-api/src/state.rs` | 12-01: Bulk action dry run, confirmation token and staggered dispatch |
| `crates/rmm-api/tests/bulk.rs` | 12-01: Bulk action dry run, confirmation token and staggered dispatch |
| `crates/rmm-db/src/actions.rs` | 12-01: Bulk action dry run, confirmation token and staggered dispatch |
| `docs/openapi.json` | 12-01: Bulk action dry run, confirmation token and staggered dispatch |

## Verification
- 12-01 (REQ-13): 7/7 verification commands passed
- 12-02 (REQ-13): 6/6 verification commands passed

## Agents
- 12-01: engineering-backend-architect
- 12-02: engineering-backend-architect

## Also Covered
- crates/rmm-api/src/actions.rs
- deploy/.env.production.example
- docs/runbooks/bulk-actions.md
