# Project State

## Current Position
- **Phase**: 18 of 18 (executed, pending review)
- **Status**: Phase 18 under review — cycle 1/2, 0 blocker(s) remaining
- **Last Activity**: Phase 18 review cycle 1 (2026-12-22)

## Progress
```
[####################] 100% — 39/39 plans complete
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
Run `/triad:review` to verify Phase 18: Duplicate device handling

## Phase 1 Results — Archived
See .planning/milestones/MILESTONE-2.md and .planning/archive/milestone-2/01-token-classification-and-psa-app-allowlist/

## Phase 2 Results — Archived
See .planning/milestones/MILESTONE-2.md and .planning/archive/milestone-2/02-role-enforcement-and-technician-client-scoping/

## Phase 3 Results — Archived
See .planning/milestones/MILESTONE-2.md and .planning/archive/milestone-2/03-client-and-site-upsert-with-offboarding/

## Phase 4 Results — Archived
See .planning/milestones/MILESTONE-2.md and .planning/archive/milestone-2/04-device-and-inventory-api/

## Phase 5 Results — Archived
See .planning/milestones/MILESTONE-2.md and .planning/archive/milestone-2/05-events-action-run-and-enrollment-token-apis/

## Phase 6 Results — Archived
See .planning/milestones/MILESTONE-2.md and .planning/archive/milestone-2/06-metrics-query-api/

## Phase 7 Results — Archived
See .planning/milestones/MILESTONE-2.md and .planning/archive/milestone-2/07-catalog-read-and-on-behalf-of-actions/

## Phase 8 Results — Archived
See .planning/milestones/MILESTONE-2.md and .planning/archive/milestone-2/08-webhook-subscriptions-and-outbox/

## Phase 9 Results — Archived
See .planning/milestones/MILESTONE-2.md and .planning/archive/milestone-2/09-notify-delivery-service-with-egress-guards/

## Phase 10 Results — Archived
See .planning/milestones/MILESTONE-2.md and .planning/archive/milestone-2/10-audit-read-api-and-ticket-request-events/

## Phase 11 Results — Archived
See .planning/milestones/MILESTONE-2.md and .planning/archive/milestone-2/11-on-demand-inventory-scan/

## Phase 12 Results — Archived
See .planning/milestones/MILESTONE-2.md and .planning/archive/milestone-2/12-bulk-actions-with-dry-run-and-confirmation/

## Phase 13 Results — Archived
See .planning/milestones/MILESTONE-2.md and .planning/archive/milestone-2/13-agent-resource-budget-check-in-ci/

## Phase 14 Results — Archived
See .planning/milestones/MILESTONE-2.md and .planning/archive/milestone-2/14-api-contract-check-and-end-to-end-psa-simulator/

## GitHub
- Phase 15 issue: #8

## Phase 15 Results — Archived
See .planning/milestones/MILESTONE-2.md and .planning/archive/milestone-2/15-psa-integration-prerequisites/

## Quick Tasks
- 2026-12-20: rejecting a held device sets the new terminal status `rejected` (migration 0015); the device list hides it unless status=rejected; a repeat reject is 404 (#14). Dev compose lets notify deliver to a PSA on the same host (#15).
- 2026-12-20: dev Entra audience overridable (RMM_ENTRA_AUDIENCE in deploy/.env; v2 tokens carry the API client ID); Entra runbook adds access_as_user scope, RMM.Technician/RMM.Integration roles, client-app permissions, RMM_INTEGRATION_APP_IDS
- 2026-12-19: dev manifest console rp_id/origins configurable (RMM_CONSOLE_RP_ID, RMM_CONSOLE_ORIGINS in deploy/.env) so the PSA origin can co-sign shells
- 2026-12-18: phase 15 security LOW findings fixed: scoping audit lists added/removed company ids, tech_id limited to [A-Za-z0-9._-]{1,128}, per-technician advisory lock and active-client re-check on insert
- 2026-12-19: dev TLS cert takes extra SANs from RMM_DEV_CERT_SANS (e.g. IP:192.168.250.10) and reissues only the server cert under the same CA; dev-server doc lists the two manual chown steps

## Milestones
- Milestone 2: PSA integration API — Archived (2026-12-21)

## Phase 16 Results
(build started 2026-12-21)
- Plan 16-01 (Wave 1): device.online event, richer webhook payload and configurable dev NATS URL — Complete
- Plan 16-02 (Wave 2): Real-time presence from NATS connect and disconnect events — PARTIAL: Devices now go offline or online within seconds of their agent's NATS connection closing or opening, and the 5-minute sweep stays as the fallback. authd turns agent connect and disconnect advisories i
- Plan 16-02 (Wave 2): Real-time presence from NATS connect and disconnect events — Complete

## Phase 17 Results
(build started 2026-12-21)
- Plan 17-01 (Wave 1): Shell rejection reason and hardware-key list and removal — PARTIAL: Tasks 1 and 3 are done. Task 2 is only half done. The relay now sends the closed frame with the agent's reason, but nothing writes 'rejected' to the session row yet. That write is the agent-result han
- Plan 17-01 (Wave 1): Shell rejection reason and hardware-key list and removal — PARTIAL: All planned code is in place and clippy, fmt, the test builds and the OpenAPI check pass. No test was run, because no DATABASE_URL is set here. Most of the plan was already in the tree (run_as, the li
- Plan 17-02 (Wave 2): Shell as SYSTEM or the signed-in Windows user — BLOCKED: Required edits fall outside `files_modified` (`xtask/src/action_fixtures.rs`, `crates/rmm-agent-core/tests/shell_session.rs`) and inside `files_forbidden` (`crates/rmm-api/src/relay.rs`).
- Plan 17-02 (Wave 2): Shell as SYSTEM or the signed-in Windows user — Complete

## Phase 18 Results
(build started 2026-12-22)
- Plan 18-01 (Wave 1): Merge a held duplicate and archive a stale device — Complete with Warnings
