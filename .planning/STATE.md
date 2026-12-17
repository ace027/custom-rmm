# Project State

## Current Position
- **Phase**: 3 of 14 (executed, pending review)
- **Status**: Phase 3 under review — cycle 1/2, 0 blocker(s) remaining
- **Last Activity**: Phase 3 review cycle 1 (2026-12-17)

## Progress
```
[####................] 20% — 6/30 plans complete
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
Run `/triad:review` to verify Phase 3: Client and site upsert with offboarding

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
