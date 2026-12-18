---
phase: 05-events-action-run-and-enrollment-token-apis
compacted: 2026-12-17
original_summaries: [05-01-SUMMARY.md, 05-02-SUMMARY.md]
requirements_satisfied: [REQ-05]
---

# Phase 5: Events, action-run and enrollment-token APIs — Compacted Summary

## Deliverables
- 05-01 History and token queries in rmm-db (Complete): crates/rmm-db/src/history.rs, crates/rmm-db/src/lib.rs, crates/rmm-db/tests/history.rs
- 05-02 Event, action-run and enrollment-token endpoints (Complete): crates/rmm-api/src/history.rs, crates/rmm-api/tests/history.rs

## Decisions
- 05-01: The plan gave no types for `client_id` and `device_id` on `RunFilter` and `TokenFilter`, so both are plain `Uuid`; only `agent_id` and `site_id` are `Option`. T
- 05-01: Token state is derived in SQL with the plan's precedence (revoked, expired, used_up, active). The state filter runs in an outer select on that derived column.
- 05-01: Revoke runs the UPDATE and, if no row changed, a SELECT. RLS makes out-of-scope ids return `None`.
- 05-02: client_id and device_id are required query params on the action-runs list, and client_id on the token list. They are plain Uuid in the 05-01 filters, so a missi
- 05-02: Event ids ride in the shared cursor as Uuid::from_u64_pair(0, id), as CONTEXT specified.
- 05-02: Action-run status is validated against the six table CHECK values. Token state is validated against active, revoked, expired and used_up. An invalid value retur

## Conventions and Open Questions
- 05-01 convention: Callers need the final row's `(at, id)` for events, `(created_at, cmd_id)` for runs and `(created_at, id)` for tokens as the `before` cursor. The last two use `
- 05-01 convention: `TokenRow.state` is derived and `token_hash` is never selected.
- 05-01 convention: `revoke_enrollment_token` returns `Some((client, true))` the first time, `Some((client, false))` on repeats and `None` for unknown or out-of-scope ids. The API 
- 05-02 convention: Routes live in crates/rmm-api/src/history.rs. The list endpoints return `{items, next_cursor}`.
- 05-02 convention: Revoke returns 204 whether or not the token was already revoked. It audits `enrollment_token.revoke` with target `enrollment_token:<id>` only on the first call.
- 05-02 convention: The working tree already holds uncommitted changes from earlier phase 4 work, which are not mine: actions.rs, admin.rs, caller.rs, integration.rs, tests/caller_

## Files Modified
| File | Change |
|------|--------|
| `crates/rmm-db/src/history.rs` | 05-01: History and token queries in rmm-db |
| `crates/rmm-db/src/lib.rs` | 05-01: History and token queries in rmm-db |
| `crates/rmm-db/tests/history.rs` | 05-01: History and token queries in rmm-db |
| `crates/rmm-api/src/history.rs` | 05-02: Event, action-run and enrollment-token endpoints |
| `crates/rmm-api/tests/history.rs` | 05-02: Event, action-run and enrollment-token endpoints |

## Verification
- 05-01 (REQ-05): 4/4 verification commands passed
- 05-02 (REQ-05): 5/5 verification commands passed

## Agents
- 05-01: engineering-backend-architect
- 05-02: engineering-backend-architect

## Also Covered
- crates/rmm-api/src/lib.rs
- docs/openapi.json
