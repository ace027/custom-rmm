---
phase: 10-audit-read-api-and-ticket-request-events
compacted: 2026-12-17
original_summaries: [10-01-SUMMARY.md, 10-02-SUMMARY.md]
requirements_satisfied: [REQ-08, REQ-11]
---

# Phase 10: Audit read API and ticket-request events — Compacted Summary

## Deliverables
- 10-01 Offline tracking, ticket events and audit queries in rmm-db (Complete): crates/rmm-db/migrations/0014_audit_read_and_tickets.sql, crates/rmm-db/src/audit.rs, crates/rmm-db/src/devices.rs, crates/rmm-db/src/lib.rs, crates/rmm-db/src/offline.rs, crates/rmm-db/src/webhooks.rs, crates/rmm-db/tests/audit.rs, crates/rmm-db/tests/tickets.rs
- 10-02 Audit read API, offline sweep loop and device offline field (Complete): crates/rmm-api/src/audit.rs, crates/rmm-api/src/devices.rs, crates/rmm-api/src/lib.rs, crates/rmm-api/tests/audit.rs, crates/rmm-server/src/ingest.rs, docs/openapi.json

## Decisions
- 10-01: `sweep` takes the newest non-superseded agent per device, using `coalesce(last_seen, enrolled_at)`. It marks the device offline only if that agent is `active`. 
- 10-01: The `device.offline` and `ticket.requested` rows are inserted in one statement, and the `device.updated` condition is unchanged, so an `offline_since` change al
- 10-01: `sweep` and `list_audit` use runtime queries, so the `.sqlx` cache is unaffected.
- 10-02: The audit scope comes from caller.scope: a Service scope (Admin) maps to All, and a Clients list maps to Clients.
- 10-02: The audit.read row carries a client_id only when the client_id filter is inside the caller's scope. Otherwise it is stored as NULL, so a caller cannot plant row
- 10-02: Paging uses a `cursor` parameter, per the task text, not the `before` named in CONTEXT.

## Conventions and Open Questions
- 10-01 convention: `offline::sweep(&mut Tx)` returns `(went_offline, came_back)`. It must run as `rmm_ingest` under `Scope::Service`
- 10-01 convention: the test does this.
- 10-01 convention: `audit::list_audit(tx, &AuditScope, &AuditFilter)` orders by `id DESC` and takes `before` as exclusive. An empty `Clients(vec![])` returns nothing, and a `clien
- 10-02 convention: GET /api/v1/audit takes client_id, action, actor, cursor and limit. Items are id, at, actor, action, client_id, target, detail.
- 10-02 convention: The audit.read actor is Claims::actor(), which is the bare id (for example "tech-1"), not prefixed with "user:".
- 10-02 convention: The audit.read detail holds client_id, action, actor, a cursor boolean and count.

## Files Modified
| File | Change |
|------|--------|
| `crates/rmm-db/migrations/0014_audit_read_and_tickets.sql` | 10-01: Offline tracking, ticket events and audit queries in rmm-db |
| `crates/rmm-db/src/audit.rs` | 10-01: Offline tracking, ticket events and audit queries in rmm-db |
| `crates/rmm-db/src/devices.rs` | 10-01: Offline tracking, ticket events and audit queries in rmm-db |
| `crates/rmm-db/src/lib.rs` | 10-01: Offline tracking, ticket events and audit queries in rmm-db |
| `crates/rmm-db/src/offline.rs` | 10-01: Offline tracking, ticket events and audit queries in rmm-db |
| `crates/rmm-db/src/webhooks.rs` | 10-01: Offline tracking, ticket events and audit queries in rmm-db |
| `crates/rmm-db/tests/audit.rs` | 10-01: Offline tracking, ticket events and audit queries in rmm-db |
| `crates/rmm-db/tests/tickets.rs` | 10-01: Offline tracking, ticket events and audit queries in rmm-db |
| `crates/rmm-api/src/audit.rs` | 10-02: Audit read API, offline sweep loop and device offline field |
| `crates/rmm-api/src/devices.rs` | 10-02: Audit read API, offline sweep loop and device offline field |
| `crates/rmm-api/src/lib.rs` | 10-02: Audit read API, offline sweep loop and device offline field |
| `crates/rmm-api/tests/audit.rs` | 10-02: Audit read API, offline sweep loop and device offline field |
| `crates/rmm-server/src/ingest.rs` | 10-02: Audit read API, offline sweep loop and device offline field |
| `docs/openapi.json` | 10-02: Audit read API, offline sweep loop and device offline field |

## Verification
- 10-01 (REQ-08, REQ-11): 4/4 verification commands passed
- 10-02 (REQ-08, REQ-11): 8/8 verification commands passed

## Agents
- 10-01: engineering-backend-architect
- 10-02: engineering-security-engineer
