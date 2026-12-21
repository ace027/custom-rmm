---
phase: 03-client-and-site-upsert-with-offboarding
compacted: 2026-12-17
original_summaries: [03-01-SUMMARY.md, 03-02-SUMMARY.md]
requirements_satisfied: [REQ-03]
---

# Phase 3: Client and site upsert with offboarding — Compacted Summary

## Deliverables
- 03-01 PSA id schema and client/site upsert repository (Complete): crates/rmm-db/migrations/0009_psa_clients.sql, crates/rmm-db/src/lib.rs, crates/rmm-db/src/psa.rs, crates/rmm-db/tests/psa.rs
- 03-02 Integration client/site routes, offboard and disabled-client blocks (Complete): crates/rmm-api/tests/shell.rs

## Decisions
- 03-01: `offboard_client` returns `repo::AgentRow` (id, client_id, device_id, status, nkey) rather than a new type.
- 03-01: `upsert_site` looks up the existing site by `psa_site_id` and `client_id`. The caller must check `site_owner_by_psa` first for the 409 case. If the id belongs t
- 03-01: To serialize concurrent upserts, the code runs SELECT FOR UPDATE, then INSERT ON CONFLICT DO NOTHING, then re-selects if the insert lost a race. I did not run a
- 03-02: A new client id is `Uuid::new_v4()`, generated after the Service-scoped lookup finds no existing client.
- 03-02: Offboard returns 200 with `{client_id, revoked_agents}`. If the kick publish fails it returns 503 after the status change is committed.
- 03-02: An unchanged upsert writes no audit row.

## Conventions and Open Questions
- 03-01 convention: `client_id_by_psa` and `site_owner_by_psa` should run under `Scope::Service`. Run upserts and offboard under `Scope::Clients([id])`.
- 03-01 convention: `offboard_client` does not write the audit row or publish kicks. rmm-api must do both from the returned agents.
- 03-01 convention: Offboard on an already disabled client bumps no version and returns an empty list.
- 03-02 convention: Integration callers only see clients with `psa_company_id` set. Any other test that seeds a client for an app token needs it set.
- 03-02 convention: 03-02-SUMMARY.md is not written (Triad does that).

## Files Modified
| File | Change |
|------|--------|
| `crates/rmm-db/migrations/0009_psa_clients.sql` | 03-01: PSA id schema and client/site upsert repository |
| `crates/rmm-db/src/lib.rs` | 03-01: PSA id schema and client/site upsert repository |
| `crates/rmm-db/src/psa.rs` | 03-01: PSA id schema and client/site upsert repository |
| `crates/rmm-db/tests/psa.rs` | 03-01: PSA id schema and client/site upsert repository |
| `crates/rmm-api/tests/shell.rs` | 03-02: Integration client/site routes, offboard and disabled-client blocks |

## Verification
- 03-01 (REQ-03): 4/4 verification commands passed
- 03-02 (REQ-03): 6/6 verification commands passed

## Agents
- 03-01: engineering-backend-architect
- 03-02: engineering-backend-architect

## Also Covered
- crates/rmm-api/src/integration.rs
- crates/rmm-api/src/lib.rs
- crates/rmm-api/src/admin.rs
- crates/rmm-api/src/actions.rs
- crates/rmm-api/src/caller.rs
- crates/rmm-api/tests/integration_clients.rs
- crates/rmm-api/tests/caller_scope.rs
- docs/openapi.json
