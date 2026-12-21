# Project State

## Current Position
- **Phase**: 15 of 15 (complete)
- **Status**: Phase 15 shipped (2026-12-18)
- **Last Activity**: Phase 15 shipped (2026-12-18)

## Progress
```
[####################] 100% — 34/34 plans complete
```

## Recent Decisions
- Phase 15 adds the RMM prerequisites for the PSA's RMM tab (PSA design 2026-12-18, approach B, phase 0); it blocks PSA phase 25
- Milestone 2 follows Approach C from the 2026-12-17 design exploration
- PSA authenticates as an Entra app-only identity with an RMM.Integration app role
- The PSA is the source of truth for clients and sites, keyed by psa_company_id / psa_site_id
- Actions from the PSA run on the technician's authority via on-behalf-of tokens
- Change notification by HMAC-signed webhooks from an isolated notify process
- Ticket requests are webhook events, not RMM calls into the PSA
- Token classification and technician scoping come before any new endpoint
- Carried from milestone 1: offline root key, YubiKey signing, deterministic CBOR envelopes, NATS auth callout, RLS via client_id, metrics behind scoped views, WebAuthn hardware-only shell co-sign

## Next Action
All phases complete — project review finished!

## Phase 1 Results
(build started 2026-12-17)
- Plan 01-01 (Wave 1): Token classification, tenant/v2 pinning and PSA app allowlist — BLOCKED: The plan's required `pub` fields cannot compile without edits to files outside `files_modified` (and several in `files_forbidden`). There is no way around this inside auth.rs. `#[non_exhaustive]` woul
- Plan 01-01 (Wave 1): Token classification, tenant/v2 pinning and PSA app allowlist — BLOCKED: The plan requires `pub integration_app_ids: Vec<String>` on `AuthConfig`, which breaks 8 struct literals in files outside the write list. No planned change keeps them compiling.
- Plan 01-01 (Wave 1): Token classification, tenant/v2 pinning and PSA app allowlist — Complete
- Plan 01-02 (Wave 2): Classification integration tests through routes — Complete

## Phase 2 Results
(build started 2026-12-17)
- Plan 02-01 (Wave 1): Technician role and scoped Caller extractor — Complete
- Plan 02-02 (Wave 2): Shell role gate and RLS-backed scoping tests — Complete

## Phase 3 Results
(build started 2026-12-17)
- Plan 03-01 (Wave 1): PSA id schema and client/site upsert repository — Complete
- Plan 03-02 (Wave 2): Integration client/site routes, offboard and disabled-client blocks — PARTIAL: tests/shell.rs is not in files_modified.
- Plan 03-02 (Wave 2): Integration client/site routes, offboard and disabled-client blocks — Complete

## Phase 4 Results
(build started 2026-12-17)
- Plan 04-01 (Wave 1): Device updated_at and keyset device queries — Complete
- Plan 04-02 (Wave 2): Device endpoints with signed cursors — Complete

## Phase 5 Results
(build started 2026-12-17)
- Plan 05-01 (Wave 1): History and token queries in rmm-db — Complete
- Plan 05-02 (Wave 2): Event, action-run and enrollment-token endpoints — Complete

## Phase 6 Results
(build started 2026-12-17)
- Plan 06-01 (Wave 1): Bucketed metrics query in rmm-db — Complete
- Plan 06-02 (Wave 2): Metrics endpoint with limits and rate limiting — Complete

## Phase 7 Results
(build started 2026-12-17)
- Plan 07-01 (Wave 1): OBO identity (via) and catalog read — Complete
- Plan 07-02 (Wave 2): On-behalf-of action runs with technician audit — Complete

## Phase 8 Results
(build started 2026-12-17)
- Plan 08-01 (Wave 1): Webhook schema, outbox triggers and repository — Complete
- Plan 08-02 (Wave 2): Admin subscription API with encrypted secrets — Complete

## Phase 9 Results
(build started 2026-12-17)
- Plan 09-01 (Wave 1): Delivery schema, fan-out and claiming in rmm-db — Complete
- Plan 09-02 (Wave 1): Egress guard and Standard Webhooks signer — Complete
- Plan 09-03 (Wave 2): notify role, worker and dead-letter API — Complete
- Plan 09-04 (Wave 3): Network isolation, key wiring and egress check — PARTIAL: Both compose files now have the isolated networks and a `notify` service, and the webhook key is wired into api and notify. `dev-up.sh` and `check-egress.sh` pass against the live dev stack, and `chec
- Plan 09-04 (Wave 3): Network isolation, key wiring and egress check — Complete

## Phase 10 Results
(build started 2026-12-17)
- Plan 10-01 (Wave 1): Offline tracking, ticket events and audit queries in rmm-db — Complete
- Plan 10-02 (Wave 2): Audit read API, offline sweep loop and device offline field — Complete

## Phase 11 Results
(build started 2026-12-17)
- Plan 11-01 (Wave 1): Agent accepts Collect inventory with coalescing — Complete
- Plan 11-02 (Wave 1): inventory-scan endpoint — FAILED: Verification failed: bash -c 'SQLX_OFFLINE=true DATABASE_URL="postgres://rmm:$(sed -n s/^RMM_PG_PASSWORD=//p deploy/.env)@localhost:5432/rmm" cargo test -p rmm-api'
- Plan 11-02 (Wave 1): inventory-scan endpoint — Complete
- Plan 11-03 (Wave 2): End-to-end scan, release path and runbook — PARTIAL: The fix is in crates/rmm-db (forbidden) and is a server semantics decision.
- Plan 11-03 (Wave 2): End-to-end scan, release path and runbook — PARTIAL: The scan script, CI step and both runbook edits were already on disk and committed (commits 20d68dd and 6378759), and I made no changes. I could not get a passing run of `e2e-scan.sh` or `e2e-update.s
- Plan 11-03 (Wave 2): End-to-end scan, release path and runbook — Complete

## Phase 12 Results
(build started 2026-12-17)
- Plan 12-01 (Wave 1): Bulk action dry run, confirmation token and staggered dispatch — BLOCKED: `ActorInfo` is built as a full struct literal in `crates/rmm-api/src/scan.rs:190`, which is not in `files_modified`. Adding `pub bulk_id: Option<Uuid>` makes that file fail to compile.
- Plan 12-01 (Wave 1): Bulk action dry run, confirmation token and staggered dispatch — Complete
- Plan 12-02 (Wave 2): Device cap setting and bulk-action runbook — PARTIAL: RMM_BULK_DEVICE_CAP is read at startup and passed to `AppState::with_bulk_cap`. The default is 50. A value that is not a number or is below 1 stops startup. The runbook and the env example are written
- Plan 12-02 (Wave 2): Device cap setting and bulk-action runbook — Complete

## Phase 13 Results
(build started 2026-12-18)
- Plan 13-01 (Wave 1): Agent budget measurement script and baseline — Complete
- Plan 13-02 (Wave 2): CI job and budget runbook — Complete

## Phase 14 Results
(build started 2026-12-18)
- Plan 14-01 (Wave 1): OpenAPI additive-only contract check — Complete
- Plan 14-02 (Wave 1): Dev tokens for PSA callers and a dev-only webhook receiver path — Complete
- Plan 14-03 (Wave 2): End-to-end PSA simulator — Complete

## GitHub
- Phase 15 issue: #8

## Phase 15 Results
(build started 2026-12-18)
- Plan 15-01 (Wave 1): App read of single action runs and PSA token-shape tests — PARTIAL: get_action_run now admits App callers, and the PSA token-shape and action-run tests are added. Everything compiles. The auth_classification tests pass, including the 3 new ones. The 3 new obo_actions 
- Plan 15-01 (Wave 1): App read of single action runs and PSA token-shape tests — Complete
- Plan 15-02 (Wave 2): Integration-only technician scoping endpoint — PARTIAL: The PUT /api/v1/integration/technicians/{tech_id}/clients endpoint is built, routed, audited and in OpenAPI. All required verification commands pass. The 8 new DB tests compile, but I could not run th
- Plan 15-02 (Wave 2): Integration-only technician scoping endpoint — Complete

## Quick Tasks
- 2026-12-20: rejecting a held device sets the new terminal status `rejected` (migration 0015); the device list hides it unless status=rejected; a repeat reject is 404 (#14). Dev compose lets notify deliver to a PSA on the same host (#15).
- 2026-12-20: dev Entra audience overridable (RMM_ENTRA_AUDIENCE in deploy/.env; v2 tokens carry the API client ID); Entra runbook adds access_as_user scope, RMM.Technician/RMM.Integration roles, client-app permissions, RMM_INTEGRATION_APP_IDS
- 2026-12-19: dev manifest console rp_id/origins configurable (RMM_CONSOLE_RP_ID, RMM_CONSOLE_ORIGINS in deploy/.env) so the PSA origin can co-sign shells
- 2026-12-18: phase 15 security LOW findings fixed: scoping audit lists added/removed company ids, tech_id limited to [A-Za-z0-9._-]{1,128}, per-technician advisory lock and active-client re-check on insert
- 2026-12-19: dev TLS cert takes extra SANs from RMM_DEV_CERT_SANS (e.g. IP:192.168.250.10) and reissues only the server cert under the same CA; dev-server doc lists the two manual chown steps

## Milestones
- Milestone 2: PSA integration API — Complete (2026-12-21)
