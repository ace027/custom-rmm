# Milestone 1: PSA-ready API — Summary

## Completed
2026-12-18

## Goal
A PSA can sync, read, act on behalf of technicians and receive signed webhooks through a stable, contract-checked API.

## Metrics
| Metric | Value |
|--------|-------|
| Phases | 14 |
| Plans completed | 32/32 |
| Requirements satisfied | n/a |
| Key files | 82 created/modified |

## Phase Outcomes
| Phase | Name | Plans | Key Deliverable |
|-------|------|-------|-----------------|
| 1 | Token classification and PSA app allowlist | 2/2 | Tokens classified as user or app; PSA app allowlist via RMM_INTEGRATION_APP_IDS |
| 2 | Role enforcement and technician client scoping | 2/2 | Technician role with client-scoped Caller, backed by RLS |
| 3 | Client and site upsert with offboarding | 2/2 | PSA-keyed client/site upsert with offboarding and disabled-client blocks |
| 4 | Device and inventory API | 2/2 | Device and inventory API with signed keyset cursors and change_seq sync |
| 5 | Events, action-run and enrollment-token APIs | 2/2 | Event, action-run and enrollment-token read APIs |
| 6 | Metrics query API | 2/2 | Bucketed metrics query API with limits and rate limiting |
| 7 | Catalog read and on-behalf-of actions | 2/2 | Catalog read and on-behalf-of action runs audited to the technician |
| 8 | Webhook subscriptions and outbox | 2/2 | Webhook subscriptions with sealed secrets and an outbox fed by triggers |
| 9 | notify delivery service with egress guards | 4/4 | Isolated notify service: Standard Webhooks signing, egress guard, dead letters |
| 10 | Audit read API and ticket-request events | 2/2 | Audit read API, offline tracking and ticket-request events |
| 11 | On-demand inventory scan | 3/3 | On-demand inventory scan with agent-side coalescing |
| 12 | Bulk actions with dry run and confirmation | 2/2 | Bulk actions with dry run, single-use confirmation token and device cap |
| 13 | Agent resource-budget check in CI | 2/2 | Agent idle/scan RSS and CPU budget enforced in CI |
| 14 | API contract check and end-to-end PSA simulator | 3/3 | Additive-only OpenAPI contract check and end-to-end PSA simulator |

## Key Decisions
- PSA authenticates as an Entra app-only identity with an RMM.Integration app role
- The PSA is the source of truth for clients and sites, keyed by psa_company_id / psa_site_id
- Actions from the PSA run on the technician's authority via on-behalf-of tokens
- Change notification by Standard Webhooks-signed deliveries from an isolated notify process with an egress guard
- Ticket requests are webhook events, not RMM calls into the PSA
- Token classification and technician scoping come before any new endpoint
- Plain device lists are ordered by id; change sync (since_seq) orders by (change_xid, id) behind a snapshot horizon
- The OpenAPI spec may only change additively; CI checks against the merge base

## Files Created
- .github/workflows/ci.yml
- Cargo.lock
- Cargo.toml
- DeviceDetail.inventory
- ci/agent-budget.json
- crates/rmm-agent-core/src/commands.rs
- crates/rmm-agent-core/src/telemetry.rs
- crates/rmm-agent-core/tests/collect.rs
- crates/rmm-agent/src/main.rs
- crates/rmm-api/Cargo.toml
- crates/rmm-api/src/actions.rs
- crates/rmm-api/src/audit.rs
- crates/rmm-api/src/auth.rs
- crates/rmm-api/src/bulk.rs
- crates/rmm-api/src/caller.rs
- crates/rmm-api/src/catalog.rs
- crates/rmm-api/src/cursor.rs
- crates/rmm-api/src/devices.rs
- crates/rmm-api/src/history.rs
- crates/rmm-api/src/lib.rs
- crates/rmm-api/src/metrics.rs
- crates/rmm-api/src/scan.rs
- crates/rmm-api/src/shell.rs
- crates/rmm-api/src/state.rs
- crates/rmm-api/src/webhooks.rs
- crates/rmm-api/tests/audit.rs
- crates/rmm-api/tests/auth.rs
- crates/rmm-api/tests/auth_classification.rs
- crates/rmm-api/tests/bulk.rs
- crates/rmm-api/tests/caller_scope.rs
- crates/rmm-api/tests/catalog.rs
- crates/rmm-api/tests/devices.rs
- crates/rmm-api/tests/history.rs
- crates/rmm-api/tests/metrics.rs
- crates/rmm-api/tests/obo_actions.rs
- crates/rmm-api/tests/shell.rs
- crates/rmm-api/tests/webhooks.rs
- crates/rmm-db/migrations/0009_psa_clients.sql
- crates/rmm-db/migrations/0010_device_updated_at.sql
- crates/rmm-db/migrations/0012_webhooks.sql
- crates/rmm-db/migrations/0013_webhook_delivery.sql
- crates/rmm-db/migrations/0014_audit_read_and_tickets.sql
- crates/rmm-db/src/actions.rs
- crates/rmm-db/src/audit.rs
- crates/rmm-db/src/delivery.rs
- crates/rmm-db/src/devices.rs
- crates/rmm-db/src/history.rs
- crates/rmm-db/src/lib.rs
- crates/rmm-db/src/metrics.rs
- crates/rmm-db/src/offline.rs
- crates/rmm-db/src/psa.rs
- crates/rmm-db/src/webhooks.rs
- crates/rmm-db/tests/audit.rs
- crates/rmm-db/tests/delivery.rs
- crates/rmm-db/tests/devices.rs
- crates/rmm-db/tests/history.rs
- crates/rmm-db/tests/metrics.rs
- crates/rmm-db/tests/psa.rs
- crates/rmm-db/tests/tickets.rs
- crates/rmm-db/tests/webhooks.rs
- crates/rmm-server/Cargo.toml
- crates/rmm-server/src/api.rs
- crates/rmm-server/src/dev_token.rs
- crates/rmm-server/src/ingest.rs
- crates/rmm-server/src/main.rs
- crates/rmm-server/src/notify/guard.rs
- crates/rmm-server/src/notify/mod.rs
- crates/rmm-server/src/notify/sign.rs
- crates/rmm-server/src/notify/worker.rs
- crates/rmm-server/src/profile.rs
- crates/rmm-server/tests/notify.rs
- crates/rmm-server/tests/profile.rs
- deploy/.env.production.example
- deploy/compose.yaml
- docs/dev-environment.md
- docs/openapi.json
- docs/runbooks/agent-budget.md
- docs/runbooks/psa-simulator.md
- scripts/agent-budget.sh
- scripts/check-openapi-compat.py
- scripts/e2e-psa.sh
- scripts/test-openapi-compat.sh

## Archive Location
.planning/archive/milestone-1/
Archived on 2026-12-18
