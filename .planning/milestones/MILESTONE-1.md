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

## Files Created
- .github/workflows/ci.yml
- .planning/STATE.md
- .sqlx/query-0373b549524bfcd17379f63976561a476def698b4500200ddadb1f1f07058e0e.json
- .sqlx/query-0b100ff04558a0fc2b4a5f6726dcbb6cc30812c073b24b5058bd9a1db1e34fb0.json
- .sqlx/query-19aa185257ae3255f1a7f0f0ef38b9d31395259134795b4821bc427b911043ad.json
- .sqlx/query-1f8c30ec8e1ffa51e448ad38475a7bcd007bd60989dadd6191dd55cfe7f4652e.json
- .sqlx/query-347c2426cb39d662aa0435b4644a39d762f64300bbc43e01774c83606ad4720a.json
- .sqlx/query-35aff84b44dee0617ba0f7f5f6751ac4c551187e41daf10ed902589bbb44a3f9.json
- .sqlx/query-3ae1646e3f96fa18eb8c6691a7775fb31e52eef378b44b155e3a1aaa96533789.json
- .sqlx/query-4246b70cec235d64404d88f279b4b51a28f7d0dbdc5723fcf00053d662cd7b28.json
- .sqlx/query-8147cc0ec8108603672d55fdb307e7c7a952c53f64e6a5ecc9acdef0075b4932.json
- .sqlx/query-8bf24669ddee2c88b5efcc3a8da2f112ce59ff3a598449954ba45bbbfac83108.json
- .sqlx/query-963ec38da1c2348a21af9d7a18709fc7557745ceeb75a589d660a334537f9e02.json
- .sqlx/query-9fa6bf89e1049a9886bb9ed5c66a4ccc0144bd512ff96dabcc877d260fab2321.json
- .sqlx/query-a05ba31298e23a6fd1312745cd4f450ba7c0e1275a1a6b18d2867719b2ae9c02.json
- .sqlx/query-a1d905460892ce9a5f2cde37dd05b8593419300bca0112077e213f06977123c4.json
- .sqlx/query-a2835fdeb8c2bb2434c032401f9e9dd3d6aa4bb460bcb286400fb1d708e56283.json
- .sqlx/query-a7808595433509122fc980413341df2aecde186471684a528f08c172a3878820.json
- .sqlx/query-ad56fcdca8332f0c67c101bb23f6085f39c8f2ef35c10575267b9d78c8814c01.json
- .sqlx/query-b10fd302a9e87995c7b47f67ee08fc2a91ddd8392e73ab5fb52e6c8771a71f8d.json
- .sqlx/query-b3aafbde51430c40abf9a22a0c82c54653de071f4f25b24937ad4a03dae84bdb.json
- .sqlx/query-b47ca99aedb13917d685ee37e70e51608070bdd7fccaba8ea00679780186e7c8.json
- .sqlx/query-bce62c5c0c405bd0f38953be0726bcd08eddf28b5e394305c1a7df271ab8a089.json
- .sqlx/query-bd1a58ca0e88bd559396221feb135f72d7f5d16ab3265ad1eeaa974a900f6a81.json
- .sqlx/query-cceac426161c530534b613fccc0063dfbe7749e3b344777e4b2617aea6bf0390.json
- .sqlx/query-d7e492e45470703fe6987efa3d43f6d2b95e5fbcbc0fbc04470eb51cba350d82.json
- .sqlx/query-d8c1905dfc3b5aa4d56a2e9a5e2033271a30c7ef4455ec0fe7791b17ddc78032.json
- .sqlx/query-e10d5938075917a9dbdb0c15532d3f48047d6902e7ef92b28340e16d1f3e919d.json
- .sqlx/query-f21e1c7469bd3b0d888a7367efd7d49880ebd35cc3bbc0edd244d72be7c479d3.json
- .sqlx/query-f61dc00355ecce647118e4a86632d0d38741871a17a7737e24fc1d53428323c9.json
- .sqlx/query-f69ce15fc3aaeae0d6e14add0d47b84139fe7d6220a448e3582bd92ad08ab61a.json
- Cargo.lock
- Cargo.toml
- README.md
- clippy.toml
- commands.rs
- crates/rmm-agent-core/Cargo.toml
- crates/rmm-agent-core/src/blocks.rs
- crates/rmm-agent-core/src/commands.rs
- crates/rmm-agent-core/src/enroll.rs
- crates/rmm-agent-core/src/executor.rs
- crates/rmm-agent-core/src/health.rs
- crates/rmm-agent-core/src/identity.rs
- crates/rmm-agent-core/src/lib.rs
- crates/rmm-agent-core/src/refresh.rs
- crates/rmm-agent-core/src/shell.rs
- crates/rmm-agent-core/src/store.rs
- crates/rmm-agent-core/src/telemetry.rs
- crates/rmm-agent-core/src/transport.rs
- crates/rmm-agent-core/src/update.rs
- crates/rmm-agent-core/tests/commands.rs
- crates/rmm-agent-core/tests/enroll_client.rs
- crates/rmm-agent-core/tests/executor.rs
- crates/rmm-agent-core/tests/refresh.rs
- crates/rmm-agent-core/tests/update.rs
- crates/rmm-agent/Cargo.toml
- crates/rmm-agent/src/main.rs
- crates/rmm-agent/tests/cli.rs
- crates/rmm-api/Cargo.toml
- crates/rmm-api/src/actions.rs
- crates/rmm-api/src/admin.rs
- crates/rmm-api/src/artifacts.rs
- crates/rmm-api/src/attestation.rs
- crates/rmm-api/src/auth.rs
- crates/rmm-api/src/distribution.rs
- crates/rmm-api/src/enroll.rs
- crates/rmm-api/src/lib.rs
- crates/rmm-api/src/state.rs
- crates/rmm-api/tests/actions.rs
- crates/rmm-api/tests/artifacts.rs
- crates/rmm-api/tests/auth.rs
- crates/rmm-api/tests/distribution.rs
- crates/rmm-api/tests/enroll.rs
- crates/rmm-api/tests/technicians.rs
- crates/rmm-db/Cargo.toml
- crates/rmm-db/migrations/0001_init.sql
- crates/rmm-db/migrations/0002_identity.sql
- crates/rmm-db/migrations/0003_telemetry.sql
- crates/rmm-db/migrations/0005_actions.sql
- crates/rmm-db/migrations/0007_releases.sql
- crates/rmm-db/migrations/0008_agent_version.sql
- crates/rmm-db/src/actions.rs
- crates/rmm-db/src/lib.rs
- crates/rmm-db/src/releases.rs
- crates/rmm-db/src/repo.rs
- crates/rmm-db/src/scope.rs
- crates/rmm-db/src/telemetry.rs
- crates/rmm-db/tests/actions.rs
- crates/rmm-db/tests/identity.rs
- crates/rmm-db/tests/telemetry.rs
- crates/rmm-db/tests/telemetry_rls.rs
- crates/rmm-platform/Cargo.toml
- crates/rmm-platform/src/fake.rs
- crates/rmm-platform/src/indicator.rs
- crates/rmm-platform/src/keystore.rs
- crates/rmm-platform/src/lib.rs
- crates/rmm-platform/src/linux.rs
- crates/rmm-platform/src/macos.rs
- crates/rmm-platform/src/pty.rs
- crates/rmm-platform/src/quarantine.rs
- crates/rmm-platform/src/services.rs
- crates/rmm-platform/src/smbios.rs
- crates/rmm-platform/src/windows.rs
- crates/rmm-platform/tests/indicator.rs
- crates/rmm-platform/tests/pty.rs
- crates/rmm-platform/tests/windows_spooler.rs
- crates/rmm-proto/Cargo.toml
- crates/rmm-proto/src/canonical.rs
- crates/rmm-proto/src/enroll.rs
- crates/rmm-proto/src/lib.rs
- crates/rmm-proto/src/shell.rs
- crates/rmm-proto/src/subjects.rs
- crates/rmm-proto/tests/canonical_props.rs
- crates/rmm-proto/tests/shell.rs
- crates/rmm-recipe/Cargo.toml
- crates/rmm-recipe/src/lib.rs
- crates/rmm-server/Cargo.toml
- crates/rmm-server/src/api.rs
- crates/rmm-server/src/authd.rs
- crates/rmm-server/src/dev_token.rs
- crates/rmm-server/src/ingest.rs
- crates/rmm-server/src/main.rs
- crates/rmm-server/src/natsjwt.rs
- crates/rmm-server/src/results.rs
- crates/rmm-server/tests/ingest.rs
- crates/rmm-server/tests/natsjwt.rs
- crates/rmm-server/tests/results.rs
- crates/rmm-session/Cargo.toml
- crates/rmm-session/src/main.rs
- crates/rmm-sign/Cargo.toml
- crates/rmm-sign/src/cli.rs
- crates/rmm-sign/src/drafts.rs
- crates/rmm-sign/src/main.rs
- crates/rmm-sign/tests/cli.rs
- crates/rmm-trust/Cargo.toml
- crates/rmm-trust/src/docs.rs
- crates/rmm-trust/src/envelope.rs
- crates/rmm-trust/src/error.rs
- crates/rmm-trust/src/keys.rs
- crates/rmm-trust/src/lib.rs
- crates/rmm-trust/src/sign.rs
- crates/rmm-trust/src/store.rs
- crates/rmm-trust/src/verify.rs
- crates/rmm-trust/src/webauthn.rs
- crates/rmm-trust/tests/docs_vectors.rs
- crates/rmm-trust/tests/envelope_vectors.rs
- crates/rmm-trust/tests/release.rs
- crates/rmm-trust/tests/trust_store.rs
- crates/rmm-trust/tests/vectors/docs.json
- crates/rmm-trust/tests/vectors/envelope.json
- crates/rmm-trust/tests/webauthn.rs
- crates/rmm-watchdog/Cargo.toml
- crates/rmm-watchdog/src/apply.rs
- crates/rmm-watchdog/src/lib.rs
- crates/rmm-watchdog/src/main.rs
- crates/rmm-watchdog/src/service_windows.rs
- crates/rmm-watchdog/src/state.rs
- crates/rmm-watchdog/src/supervisor.rs
- crates/rmm-watchdog/tests/apply.rs
- crates/rmm-watchdog/tests/fixtures/README.md
- crates/rmm-watchdog/tests/fixtures/agent-0.1.1.sh
- crates/rmm-watchdog/tests/fixtures/agent-crash.sh
- crates/rmm-watchdog/tests/fixtures/agent-silent.sh
- crates/rmm-watchdog/tests/fixtures/manifest-old.env
- crates/rmm-watchdog/tests/fixtures/manifest.env
- crates/rmm-watchdog/tests/fixtures/release-0.1.1.env
- crates/rmm-watchdog/tests/fixtures/release-crash.env
- crates/rmm-watchdog/tests/fixtures/release-downgrade.env
- crates/rmm-watchdog/tests/fixtures/release-revoked-key.env
- crates/rmm-watchdog/tests/fixtures/release-silent.env
- crates/rmm-watchdog/tests/fixtures/release-tampered-hash.env
- crates/rmm-watchdog/tests/fixtures/release-wrong-role.env
- crates/rmm-watchdog/tests/fixtures/revocations-artifact.env
- crates/rmm-watchdog/tests/fixtures/revocations-envelope.env
- crates/rmm-watchdog/tests/fixtures/revocations-expired.env
- crates/rmm-watchdog/tests/fixtures/revocations-old.env
- crates/rmm-watchdog/tests/fixtures/revocations.env
- crates/rmm-watchdog/tests/fixtures/root.pub.hex
- crates/rmm-watchdog/tests/supervisor.rs
- deny.toml
- deploy/.env.example
- deploy/.env.production.example
- deploy/compose.prod.yaml
- deploy/compose.yaml
- deploy/nats/nats.conf
- deploy/nginx/nginx.conf
- deploy/server.Dockerfile
- dev-up.sh
- docs/dev-environment.md
- docs/openapi.json
- docs/runbooks/deployment.md
- docs/runbooks/entra-setup.md
- docs/runbooks/msi-install.md
- docs/runbooks/recordings.md
- docs/runbooks/release.md
- docs/runbooks/technician-onboarding.md
- docs/spec.md
- installer/wix/Package.wxs
- installer/wix/README.md
- main.rs
- nats.conf
- rmm-trust/Cargo.toml
- rust-toolchain.toml
- rustfmt.toml
- scripts/check-layering.sh
- scripts/check-prod-profile.sh
- scripts/ci-local.sh
- scripts/dev-certs.sh
- scripts/dev-trust.sh
- scripts/dev-up.sh
- scripts/e2e-enroll.sh
- scripts/e2e-shell.sh
- scripts/e2e-update.sh
- scripts/smoke-dev.sh
- scripts/test-layering.sh
- scripts/yubikey-smoke.sh
- test-layering.sh
- xtask/Cargo.toml
- xtask/src/action_fixtures.rs
- xtask/src/main.rs
- xtask/src/msi.rs

## Archive Location
.planning/archive/milestone-1/
Archived on 2026-12-17
