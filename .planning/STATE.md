# Project State

## Current Position
- **Phase**: 0 of 14 (not started)
- **Status**: Initialized — ready for `/triad:plan 1`
- **Last Activity**: Project initialization (2026-12-17)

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
Run `/triad:plan 1` to begin Phase 1: Token classification and PSA app allowlist
