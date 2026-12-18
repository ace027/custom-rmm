# Phase 15: PSA integration prerequisites -- Context

## Phase Goal
The RMM-side prerequisites for the PSA's RMM tab integration (PSA milestone 6): the PSA app can read single action runs for its linked clients, the PSA can set each technician's client list, and tests prove the PSA's app-only and on-behalf-of token shapes are accepted.

## Requirements Covered
- REQ-16: PSA integration prerequisites: app read of single action runs on linked clients, an Integration-only technician-to-client scoping endpoint, and tests proving the PSA's app-only and on-behalf-of token shapes are accepted

## What Already Exists (from prior phases)
- Phase 1-2: token classification (crates/rmm-api/src/auth.rs, tests/auth_classification.rs:147-212 already cover app-positive, unlisted/missing azp, wrong tid, ver 1.0, scp+idtyp app, oid!=sub) and role enforcement (RequireRole<Integration>, auth.rs:578)
- Phase 3: Integration-only client/site upsert and offboard (crates/rmm-api/src/integration.rs; audit via repo::insert_audit at integration.rs:232,368; routes at lib.rs:356-364; OpenAPI paths at lib.rs:173-185; tests/integration_clients.rs)
- Phase 5/7: action runs. list_action_runs (history.rs:275) admits App callers scoped by caller.rs:63-72 (active clients with psa_company_id); get_action_run (actions.rs:667-681) admits only CallerKind::User with Admin/Technician and scopes via read_run (actions.rs:623); tests/obo_actions.rs:358-362 asserts an app poll is 403
- msp.technician (tech_id text PK, display_name) and msp.technician_client (tech_id FK, client_id FK tenant.client, PK both; no RLS; rmm_api has SELECT, INSERT, DELETE) from migration 0006_shell.sql; crates/rmm-db/src/shell.rs has a technician upsert (line ~18) and add_technician_client (line ~30) but no remove/replace; tech_id is the token oid, else sub (auth.rs:167-181)
- Phase 14: OpenAPI drift check (`cargo run -q -p xtask -- openapi --check`) and the PSA simulator scripts/e2e-psa.sh (docker stack; not in ci.yml)

## Key Design Decisions
- Design source: custom-psa-nolegion .planning/explorations/2026-12-18-rmm-tab-integration-design.md (approach B, phase 0); this phase blocks PSA phase 25
- User (on-behalf-of) tokens are NOT checked against the azp allowlist: that would block technicians using other client apps and is an owner decision; the phase only proves allowlisted-azp OBO tokens are accepted and attributed via=azp
- Scoping endpoint: PUT /api/v1/integration/technicians/{tech_id}/clients, Integration role only, replace semantics, body keyed by psa_company_id (the PSA's own ids, as for client upsert); unknown, unlinked or offboarded companies -> 422 and nothing changes; empty list clears
- The technician row is upserted when missing so the PSA can scope a technician before their first RMM sign-in
- No new migration: existing grants cover the writes (verify; if a grant is missing, stop and report rather than add a migration)
- Local verification is compile/clippy/fmt/OpenAPI check only: #[sqlx::test] needs TimescaleDB, which this environment lacks; DB tests run in the PR's CI test-linux job, and per RETRO the phase is not shipped until that job is green
- Compile with SQLX_OFFLINE=true (setting DATABASE_URL without a migrated DB breaks the sqlx macros)

## Plan Structure
- **Plan 15-01 (Wave 1)**: App read of single action runs and PSA token-shape tests -- GET /api/v1/action-runs/{id} accepts the PSA's app token (RMM.Integration) for runs on linked active clients, matching list_action_runs, and tests pin the PSA's app-only and on-behalf-of token shapes.
- **Plan 15-02 (Wave 2)**: Integration-only technician scoping endpoint -- Add PUT /api/v1/integration/technicians/{tech_id}/clients so the PSA sets which clients each technician can act on, with replace semantics, audit and tests, and cover it in the PSA simulator.
