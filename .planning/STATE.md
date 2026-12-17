# Project State

## Current Position
- **Phase**: 1 of 14 (partial — 1 plan(s) failed)
- **Status**: Phase 1 partial — 01-01 failed, stopped after wave 1, review needed
- **Last Activity**: Plan 01-01 execution (2026-12-17)

## Progress
```
[....................] 0% — 0/30 plans complete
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
Fix the failed plans and run `/triad:build` again (completed plans are kept), or run `/triad:review`

## Phase 1 Results
(build started 2026-12-17)
- Plan 01-01 (Wave 1): Token classification, tenant/v2 pinning and PSA app allowlist — BLOCKED: The plan's required `pub` fields cannot compile without edits to files outside `files_modified` (and several in `files_forbidden`). There is no way around this inside auth.rs. `#[non_exhaustive]` woul
- Plan 01-01 (Wave 1): Token classification, tenant/v2 pinning and PSA app allowlist — BLOCKED: The plan requires `pub integration_app_ids: Vec<String>` on `AuthConfig`, which breaks 8 struct literals in files outside the write list. No planned change keeps them compiling.
