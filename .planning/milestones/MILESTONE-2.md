# Milestone 2: PSA integration API — Summary

## Completed
2026-12-21

## Goal
The API surface the PSA needs: token classification and role scoping, client/site upsert and offboarding, device, event, action-run, metrics, catalog and on-behalf-of action APIs, signed webhooks with the notify service, audit, scans, bulk actions and the PSA prerequisites.

## Metrics
| Metric | Value |
|--------|-------|
| Phases | 15 |
| Plans completed | 34/34 |
| Requirements satisfied | n/a |
| Key files | 82 created/modified |

## Phase Outcomes
| Phase | Name | Plans | Key Deliverable |
|-------|------|-------|-----------------|
| 1 | Token classification and PSA app allowlist | 2/2 | Token classification (user vs app) and the PSA integration app allowlist |
| 2 | Role enforcement and technician client scoping | 2/2 | Role enforcement (Admin, Technician, Integration) and technician-to-client scoping |
| 3 | Client and site upsert with offboarding | 2/2 | Idempotent client and site upsert keyed by PSA ids, with offboarding (client disabled, agents and tokens revoked) |
| 4 | Device and inventory API | 2/2 | Device and inventory API with change-sequence paging |
| 5 | Events, action-run and enrollment-token APIs | 2/2 | Device events, action-run and enrollment-token APIs |
| 6 | Metrics query API | 2/2 | Metrics query API over scoped views |
| 7 | Catalog read and on-behalf-of actions | 2/2 | Catalog read and on-behalf-of signed actions |
| 8 | Webhook subscriptions and outbox | 2/2 | Webhook subscriptions with a transactional outbox |
| 9 | notify delivery service with egress guards | 4/4 | notify delivery service with egress guards (host allowlist, private-address refusal, pinned DNS) |
| 10 | Audit read API and ticket-request events | 2/2 | Audit read API and ticket.requested events (offline devices, failed or rolled-back runs) |
| 11 | On-demand inventory scan | 3/3 | On-demand inventory scan |
| 12 | Bulk actions with dry run and confirmation | 2/2 | Bulk actions with a dry-run preview, confirmation and a 50-device cap |
| 13 | Agent resource-budget check in CI | 2/2 | Agent resource-budget check in CI |
| 14 | API contract check and end-to-end PSA simulator | 3/3 | API contract check (OpenAPI freshness) and an end-to-end PSA simulator |
| 15 | PSA integration prerequisites | 2/2 | PSA prerequisites: app read of action runs, technician-scope endpoint and proven Entra token shapes |

## Key Decisions
- Milestone 2 follows Approach C from the 2026-12-17 design exploration
- Entra v2 access tokens: aud is the API app's client ID (GUID); RMM_ENTRA_AUDIENCE comes from deploy/.env
- The PSA pushes technician scope; the RMM never calls the PSA except by signed webhook
- Rejected devices get the terminal status 'rejected' (migration 0015, 2026-12-21)
- Dev notify can deliver to a PSA on the same host through RMM_NOTIFY_RECEIVER_HOST and RMM_NOTIFY_CA_BUNDLE
- Carried forward: RMM #16 (shell rejection reason to the relay), RMM #18 (list and remove own keys), backlog FR-1 to FR-6

The phase plans were removed on 2026-12-27; see [CARRIED_OVER.md](../CARRIED_OVER.md) for how to read them in git.
