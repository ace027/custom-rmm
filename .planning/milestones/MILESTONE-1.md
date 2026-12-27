# Milestone 1: v1 backend — Summary

## Completed
2026-12-17

## Goal
A security-first RMM backend and Windows agent: signed catalog actions and scripts only, outbound-only agent, tenant-isolated Postgres, installer and production deployment profile

## Metrics
| Metric | Value |
|--------|-------|
| Phases | 13 |
| Plans completed | 38/38 |
| Requirements satisfied | n/a |
| Key files | 221 created/modified |

## Phase Outcomes
| Phase | Name | Plans | Key Deliverable |
|-------|------|-------|-----------------|
| 1 | Workspace, dev environment and CI | 3/3 | Rust workspace with enforced crate layering, Docker Compose dev stack (Timescale, NATS, nginx TLS) and CI with Windows cross-build and native Windows tests |
| 2 | Trust core and signing CLI | 4/4 | Deterministic CBOR signed envelopes, manifest chain and revocation verification, WebAuthn verification, and the offline rmm-sign CLI with a YubiKey backend |
| 3 | Enrollment and NATS auth callout | 5/5 | Tenant-isolated identity schema with row-level security, one-time enrollment tokens, Entra technician auth, and a NATS auth callout issuing scoped agent JWTs |
| 4 | Heartbeat, inventory and metrics | 3/3 | Heartbeats, inventory and metrics from agent to ingest, stored in a compressed Timescale hypertable behind scoped views |
| 5 | Encrypted local store and offline sync | 2/2 | App-level AEAD encrypted local store and an offline outbox with server-side dedupe |
| 6 | Signed commands and first catalog action | 4/4 | Signed catalog definitions run by a fixed set of agent building blocks, with command issuing and result ingest; first action: print spooler restart |
| 7 | Co-signed remote shell | 4/4 | Remote shell co-signed by a technician hardware key (WebAuthn, AAGUID allowlist), ConPTY sessions, browser relay and recordings |
| 8 | Watchdog and A/B updater | 3/3 | Signed releases with artifact hosting, a watchdog with A/B slots, verified apply and health rollback, and the agent update client |
| 9 | MSI packaging | 2/2 | WiX MSI with silent enrollment, and MSI install/repair/upgrade checks in CI on Windows Server 2022 and 2025 |
| 10 | Watchdog trust hardening | 2/2 | Watchdog manifest and revocation floors, and rejection of revoked releases |
| 11 | Shell recording privacy | 2/2 | Encrypted, input-free shell recordings with a size limit and a recording key runbook |
| 12 | Production deployment profile | 2/2 | Production server profile gate, check-config, production compose and env template, and the deployment runbook |
| 13 | Agent version tracking and rollout visibility | 2/2 | Stored agent versions with change history and an agent and rollout API |

## Key Decisions
- No AI on endpoints: the agent runs only signed catalog actions and signed scripts; the server can invoke signed definitions but never create them
- Root key generated air-gapped and kept offline (age-encrypted on two USB sticks); signing key on a YubiKey (OpenPGP Ed25519, PIV fallback); signed revocation list
- Agent connects outbound only: NATS over WebSocket on TLS 443, authenticated by a Rust auth callout issuing scoped JWTs
- Postgres + TimescaleDB with row-level security and client_id on every table; metrics in a private compressed hypertable behind scoped views
- Remote shell requires a technician WebAuthn co-signature verified by the agent, hardware authenticators only; recordings encrypted, input-free, kept 1 year
- Entra ID OIDC for technician login; web UI is a separate project, this repo exposes an OpenAPI spec via utoipa
- Dependency security upgrades (2026-12-16): sqlx 0.9.1 and rusqlite 0.43 for RUSTSEC-2026-0459, url, serde_json and curve25519-dalek bumps
- Windows binaries link the C runtime statically (no VC++ Redistributable), enforced in CI; verified end to end on a real Windows host (enroll, telemetry, signed spooler action; ~5.7 MB idle RAM)

The phase plans were removed on 2026-12-27; see [CARRIED_OVER.md](../CARRIED_OVER.md) for how to read them in git.
