# Project State

## Current Position
- **Phase**: 13 of 13 (complete)
- **Status**: Phase 12 shipped (2026-12-16)
- **Last Activity**: Phase 12 shipped (2026-12-16)

## Progress
```
[####################] 100% — 38/38 plans complete
```

## Recent Decisions
- Windows test findings (2026-12-17, PR #5): Windows binaries now link the C runtime statically (`.cargo/config.toml`, guarded in CI by `scripts/check-windows-crt.sh`) because the agent silently failed to start without the VC++ Redistributable; dev prerequisites include `docker-buildx`; `docs/runbooks/dev-windows-agent.md` covers a Windows agent against the dev stack on a Hyper-V VM. Verified end to end: enroll, telemetry and a signed `printing.spooler-restart` run succeeded on a real Windows host (debug agent idle ~5.7 MB RAM, inventory under 0.5% CPU). Next-milestone candidates: client/site, inventory and metrics API endpoints, on-demand inventory, PSA integration, an agent resource-budget check
- Quick task (2026-12-17): simpler test-server setup — `scripts/dev-up.sh` checks host prerequisites before building and prints a ready summary (URL, CA, token command, sample curl); new `scripts/dev-down.sh [--wipe]` stops or fully resets the dev stack
- Approach B (balanced) from the design exploration
- Remote shell requires a technician WebAuthn co-signature verified by the agent
- Hardware-only authenticators for shell co-sign (AAGUID allowlist)
- YubiKey signing via OpenPGP applet Ed25519 with openpgp-card crates; PIV Ed25519 (fw 5.7+) is the fallback
- Deterministic CBOR envelopes, signatures over a fixed digest
- NATS agent auth via a Rust auth callout issuing scoped JWTs
- Agent key Ed25519 wrapped by DPAPI in phase 1; TPM later
- Metrics in a private compressed hypertable behind scoped views
- App-level AEAD local store instead of SQLCipher
- CI uses both cargo-xwin cross-compile and a native Windows runner
- Entra ID OIDC for technician login; recordings retained 1 year; revocation mirror deferred
- Root key generated air-gapped, age-encrypted on two USB sticks (safe + offsite)
- Foundation is broken into 9 Triad phases (design milestones M0-M8); product phases 2-6 come later
- Open a pull request for the working branch through the GitHub MCP tools so CI runs on every push (replaces the earlier "no PR" default; gh CLI is not available)
- Phase 4 throughput check split (user-approved): real agent at 50 ms interval must land >= 40 batches in 20 s (sysinfo CPU sampling blocks 200 ms per sample); ingest capacity proven by a 10000-sample burst within 60 s
- rmm-sign extended (user-approved quick task): `definition` doc type (validated with rmm-recipe, catalog role) and `keygen-command` for the online server command key (0600 seed file; no seed export for root, catalog or card keys)
- Post-merge code read (quick task): the agent now refuses a release whose envelope or artifact hash is on the signed revocation list; the nginx shell-relay location no longer logs the ticket query string; technician-onboarding runbook corrected (agents refresh trust every 15 min). Open recommendations: watchdog manifest seq floor, release revocation in the watchdog, keystrokes in recordings, agent version storage, a production deployment profile
- Dependency security upgrades (user-approved, 2026-12-16): url 2.5.9, serde_json 1.0.157, curve25519-dalek 5.1.0; sqlx 0.8 -> 0.9.1 and rusqlite 0.32 -> 0.43 (libsqlite3-sys 0.40, SQLite >= 3.54, RUSTSEC-2026-0459) since only one libsqlite3-sys may link; 7 audited dynamic SQL sites marked AssertSqlSafe; curve25519-dalek 4.1.3 (via nkeys and age) ignored as RUSTSEC-2026-0620 needs a nightly build

## Next Action
All phases complete — project review finished!

## Phase 1 Results — Archived
See .planning/milestones/MILESTONE-1.md and .planning/archive/milestone-1/01-workspace-dev-environment-and-ci/

## Phase 2 Results — Archived
See .planning/milestones/MILESTONE-1.md and .planning/archive/milestone-1/02-trust-core-and-signing-cli/

## Phase 3 Results — Archived
See .planning/milestones/MILESTONE-1.md and .planning/archive/milestone-1/03-enrollment-and-nats-auth-callout/

## Phase 4 Results — Archived
See .planning/milestones/MILESTONE-1.md and .planning/archive/milestone-1/04-heartbeat-inventory-and-metrics/

## Phase 5 Results — Archived
See .planning/milestones/MILESTONE-1.md and .planning/archive/milestone-1/05-encrypted-local-store-and-offline-sync/

## Phase 6 Results — Archived
See .planning/milestones/MILESTONE-1.md and .planning/archive/milestone-1/06-signed-commands-and-first-catalog-action/

## Phase 7 Results — Archived
See .planning/milestones/MILESTONE-1.md and .planning/archive/milestone-1/07-co-signed-remote-shell/

## Phase 8 Results — Archived
See .planning/milestones/MILESTONE-1.md and .planning/archive/milestone-1/08-watchdog-and-ab-updater/

## Phase 9 Results — Archived
See .planning/milestones/MILESTONE-1.md and .planning/archive/milestone-1/09-msi-packaging/

## Phase 10 Results — Archived
See .planning/milestones/MILESTONE-1.md and .planning/archive/milestone-1/10-watchdog-trust-hardening/

## Phase 11 Results — Archived
See .planning/milestones/MILESTONE-1.md and .planning/archive/milestone-1/11-shell-recording-privacy/

## Phase 12 Results — Archived
See .planning/milestones/MILESTONE-1.md and .planning/archive/milestone-1/12-production-deployment-profile/

## Phase 13 Results — Archived
See .planning/milestones/MILESTONE-1.md and .planning/archive/milestone-1/13-agent-version-tracking-and-rollout-visibility/

## Milestones
- Milestone 1: v1 backend — Archived (2026-12-17)
