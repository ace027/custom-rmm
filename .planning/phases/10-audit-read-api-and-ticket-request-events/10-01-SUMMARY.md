# Plan 10-01 Summary: Offline tracking, ticket events and audit queries in rmm-db

## Result
**Status**: Complete
**Wave**: 1
**Agent**: engineering-backend-architect
**Completed**: 2026-12-17

## Agent Selection Rationale

| Candidate | Semantic | Heuristic | Memory | Total | Source |
|-----------|----------|-----------|--------|-------|--------|
| engineering-backend-architect | — | 12 | 2.4 | 14.4 | mandatory |
| engineering-senior-developer | — | 17 | 1.88 | 18.88 | heuristic |
| testing-qa-verification-specialist | — | 16 | 2.6 | 18.6 | heuristic |

- **Task type detected**: implementation
- **Confidence**: LOW
- **Adapter**: claude-code
- **Model tier**: sonnet

## Completed Tasks
- [x] Task 1: Migration 0014 (done)
- [x] Task 2: Rust functions (done)
- [x] Task 3: DB tests (done)

## Files Modified
- `crates/rmm-db/migrations/0014_audit_read_and_tickets.sql`
- `crates/rmm-db/src/audit.rs`
- `crates/rmm-db/src/devices.rs`
- `crates/rmm-db/src/lib.rs`
- `crates/rmm-db/src/offline.rs`
- `crates/rmm-db/src/webhooks.rs`
- `crates/rmm-db/tests/audit.rs`
- `crates/rmm-db/tests/tickets.rs`

## Verification Results
4/4 verification commands passed (run by Triad after the agent finished).

## Verification Commands
| Command | Exit Code | Result |
|---------|-----------|--------|
| `bash -c 'SQLX_OFFLINE=true DATABASE_URL="postgres://rmm:$(sed -n s/^RMM_PG_PASSWORD=//p deploy/.env)@localhost:5432/rmm" cargo test -p rmm-db'` | 0 | PASS |
| `cargo clippy -p rmm-db --all-targets -- -D warnings` | 0 | PASS |
| `cargo build -p rmm-db` | 0 | PASS |
| `bash -c 'SQLX_OFFLINE=true DATABASE_URL="postgres://rmm:$(sed -n s/^RMM_PG_PASSWORD=//p deploy/.env)@localhost:5432/rmm" cargo test -p rmm-db --test tickets --test audit'` | 0 | PASS |

## Key Decisions
- `sweep` takes the newest non-superseded agent per device, using `coalesce(last_seen, enrolled_at)`. It marks the device offline only if that agent is `active`. It clears `offline_since` when the same timestamp is within 300 s, whatever the agent's status.
- The `device.offline` and `ticket.requested` rows are inserted in one statement, and the `device.updated` condition is unchanged, so an `offline_since` change alone emits no `device.updated`.
- `sweep` and `list_audit` use runtime queries, so the `.sqlx` cache is unaffected.

## Issues Encountered
(none)

## Escalations
(none)

## Handoff Context
- **Key outputs**: crates/rmm-db/migrations/0014_audit_read_and_tickets.sql; crates/rmm-db/src/audit.rs; crates/rmm-db/src/devices.rs; crates/rmm-db/src/lib.rs; crates/rmm-db/src/offline.rs; crates/rmm-db/src/webhooks.rs; crates/rmm-db/tests/audit.rs; crates/rmm-db/tests/tickets.rs
- **Decisions made**: `sweep` takes the newest non-superseded agent per device, using `coalesce(last_seen, enrolled_at)`. It marks the device offline only if that agent is `active`. It clears `offline_since` when the same timestamp is within 300 s, whatever the agent's status.; The `device.offline` and `ticket.requested` rows are inserted in one statement, and the `device.updated` condition is unchanged, so an `offline_since` change alone emits no `device.updated`.; `sweep` and `list_audit` use runtime queries, so the `.sqlx` cache is unaffected.
- **Open questions**: (none)
- **Conventions established**: `offline::sweep(&mut Tx)` returns `(went_offline, came_back)`. It must run as `rmm_ingest` under `Scope::Service`; the test does this.; `audit::list_audit(tx, &AuditScope, &AuditFilter)` orders by `id DESC` and takes `before` as exclusive. An empty `Clients(vec![])` returns nothing, and a `client_id` filter outside the scope also returns nothing.; `rmm_api` can now SELECT `msp.audit_event`. The audit-read self-audit row (`audit.read`) is for 10-02 to write via `repo::insert_audit`.; `resource_url` is unchanged and already covers `device` and `action_run`.

## Requirements Covered
- REQ-08
- REQ-11

## Token Usage
7 requests, 367449 input tokens (301912 cached), 12395 output tokens, $0.3482
