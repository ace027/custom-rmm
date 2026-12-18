# Plan 03-01 Summary: PSA id schema and client/site upsert repository

## Result
**Status**: Complete
**Wave**: 1
**Agent**: engineering-backend-architect
**Completed**: 2026-12-17

## Agent Selection Rationale

| Candidate | Semantic | Heuristic | Memory | Total | Source |
|-----------|----------|-----------|--------|-------|--------|
| engineering-backend-architect | — | 9 | 1.47 | 10.47 | mandatory |
| engineering-senior-developer | — | 17 | 1.88 | 18.88 | heuristic |
| testing-qa-verification-specialist | — | 16 | 2.13 | 18.13 | heuristic |

- **Task type detected**: implementation
- **Confidence**: LOW
- **Adapter**: claude-code
- **Model tier**: sonnet

## Completed Tasks
- [x] Task 1: Migration 0009 (done)
- [x] Task 2: psa.rs repository (done)
- [x] Task 3: DB tests (done)

## Files Modified
- `crates/rmm-db/migrations/0009_psa_clients.sql`
- `crates/rmm-db/src/lib.rs`
- `crates/rmm-db/src/psa.rs`
- `crates/rmm-db/tests/psa.rs`

## Verification Results
4/4 verification commands passed (run by Triad after the agent finished).

## Verification Commands
| Command | Exit Code | Result |
|---------|-----------|--------|
| `bash -c 'DATABASE_URL="postgres://rmm:$(sed -n s/^RMM_PG_PASSWORD=//p deploy/.env)@localhost:5432/rmm" cargo test -p rmm-db'` | 0 | PASS |
| `cargo clippy -p rmm-db --all-targets -- -D warnings` | 0 | PASS |
| `cargo build -p rmm-db` | 0 | PASS |
| `bash -c 'DATABASE_URL="postgres://rmm:$(sed -n s/^RMM_PG_PASSWORD=//p deploy/.env)@localhost:5432/rmm" cargo test -p rmm-db --test psa'` | 0 | PASS |

## Key Decisions
- `offboard_client` returns `repo::AgentRow` (id, client_id, device_id, status, nkey) rather than a new type.
- `upsert_site` looks up the existing site by `psa_site_id` and `client_id`. The caller must check `site_owner_by_psa` first for the 409 case. If the id belongs to another client, the insert hits ON CONFLICT DO NOTHING and the re-select finds nothing, so it returns `RowNotFound`.
- To serialize concurrent upserts, the code runs SELECT FOR UPDATE, then INSERT ON CONFLICT DO NOTHING, then re-selects if the insert lost a race. I did not run a concurrent-upsert test.
- Tests build Uuids with `Uuid::from_u128`, because the `v4` feature is not enabled in rmm-db. Plan 03-02 can use `Uuid::new_v4()` in rmm-api if that crate has the feature.

## Issues Encountered
(none)

## Escalations
(none)

## Handoff Context
- **Key outputs**: crates/rmm-db/migrations/0009_psa_clients.sql; crates/rmm-db/src/lib.rs; crates/rmm-db/src/psa.rs; crates/rmm-db/tests/psa.rs
- **Decisions made**: `offboard_client` returns `repo::AgentRow` (id, client_id, device_id, status, nkey) rather than a new type.; `upsert_site` looks up the existing site by `psa_site_id` and `client_id`. The caller must check `site_owner_by_psa` first for the 409 case. If the id belongs to another client, the insert hits ON CONFLICT DO NOTHING and the re-select finds nothing, so it returns `RowNotFound`.; To serialize concurrent upserts, the code runs SELECT FOR UPDATE, then INSERT ON CONFLICT DO NOTHING, then re-selects if the insert lost a race. I did not run a concurrent-upsert test.; Tests build Uuids with `Uuid::from_u128`, because the `v4` feature is not enabled in rmm-db. Plan 03-02 can use `Uuid::new_v4()` in rmm-api if that crate has the feature.
- **Open questions**: (none)
- **Conventions established**: `client_id_by_psa` and `site_owner_by_psa` should run under `Scope::Service`. Run upserts and offboard under `Scope::Clients([id])`.; `offboard_client` does not write the audit row or publish kicks. rmm-api must do both from the returned agents.; Offboard on an already disabled client bumps no version and returns an empty list.

## Requirements Covered
- REQ-03

## Token Usage
9 requests, 396285 input tokens (351219 cached), 10657 output tokens, $0.2895
