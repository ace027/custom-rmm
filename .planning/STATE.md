# Project State

## Current Position
- **Phase**: 14 of 14 (complete)
- **Status**: Phase 14 shipped (2026-12-18)
- **Last Activity**: Phase 14 shipped (2026-12-18)

## Progress
```
[####################] 100% — 32/32 plans complete
```

## Recent Decisions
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

## Phase 1 Results — Archived
See .planning/milestones/MILESTONE-1.md and .planning/archive/milestone-1/01-token-classification-and-psa-app-allowlist/

## Phase 2 Results — Archived
See .planning/milestones/MILESTONE-1.md and .planning/archive/milestone-1/02-role-enforcement-and-technician-client-scoping/

## Phase 3 Results — Archived
See .planning/milestones/MILESTONE-1.md and .planning/archive/milestone-1/03-client-and-site-upsert-with-offboarding/

## Phase 4 Results — Archived
See .planning/milestones/MILESTONE-1.md and .planning/archive/milestone-1/04-device-and-inventory-api/

## Phase 5 Results — Archived
See .planning/milestones/MILESTONE-1.md and .planning/archive/milestone-1/05-events-action-run-and-enrollment-token-apis/

## Phase 6 Results — Archived
See .planning/milestones/MILESTONE-1.md and .planning/archive/milestone-1/06-metrics-query-api/

## Phase 7 Results — Archived
See .planning/milestones/MILESTONE-1.md and .planning/archive/milestone-1/07-catalog-read-and-on-behalf-of-actions/

## Phase 8 Results — Archived
See .planning/milestones/MILESTONE-1.md and .planning/archive/milestone-1/08-webhook-subscriptions-and-outbox/

## Phase 9 Results — Archived
See .planning/milestones/MILESTONE-1.md and .planning/archive/milestone-1/09-notify-delivery-service-with-egress-guards/

## Phase 10 Results — Archived
See .planning/milestones/MILESTONE-1.md and .planning/archive/milestone-1/10-audit-read-api-and-ticket-request-events/

## Phase 11 Results — Archived
See .planning/milestones/MILESTONE-1.md and .planning/archive/milestone-1/11-on-demand-inventory-scan/

## Phase 12 Results — Archived
See .planning/milestones/MILESTONE-1.md and .planning/archive/milestone-1/12-bulk-actions-with-dry-run-and-confirmation/

## Phase 13 Results — Archived
See .planning/milestones/MILESTONE-1.md and .planning/archive/milestone-1/13-agent-resource-budget-check-in-ci/

## Phase 14 Results — Archived
See .planning/milestones/MILESTONE-1.md and .planning/archive/milestone-1/14-api-contract-check-and-end-to-end-psa-simulator/

## Milestones
- Milestone 1: PSA-ready API — Archived (2026-12-18)
