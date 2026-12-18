# Codebase Map

**Analyzed:** 2026-12-18
**Generated At:** 2026-12-18T05:18:01Z
**Map Schema Version:** 2.0
**Analyzed Commit:** d6947fb
**Source File Count:** 184
**Source Fingerprint:** bd4b7579eaed2a7f
**Scope:** project-root
**Root:** /home/user/custom-rmm
**Confidence:** MEDIUM: computed data was checked against entry points, CI, dev scripts and auth.rs, and wrong flags were corrected; fan-in was not computed and `auth.rs` was only grepped, not read in full.

```yaml
map_schema_version: "2.0"
generated_at: "2026-12-18T05:18:01Z"
analyzed_commit: d6947fb
source_file_count: 184
source_fingerprint: bd4b7579eaed2a7f
source_fingerprint_kind: content
scope: project-root
```

## Architecture Overview
- Rust workspace (edition 2024, `Cargo.toml`) with 12 crates under `crates/` plus `xtask/`. Shared layer: `rmm-proto` (canonical CBOR, `crates/rmm-proto/src/canonical.rs`), `rmm-trust` (envelopes, verify, store; `sign` feature gated), `rmm-recipe`.
- Endpoint side: `rmm-platform` (OS trait, the only crate meant to allow unsafe; workspace lint is `forbid`, so the per-crate override should be confirmed) → `rmm-agent-core` (enroll, identity, transport, commands, shell, update) → `rmm-agent` binary (`crates/rmm-agent/src/main.rs`: `enroll` once, then `run`). `rmm-watchdog` is a std-only A/B updater binary; `rmm-session` is the tray helper.
- Server side: `rmm-db` (pool, migrations, `scope.rs` scoped transactions, repos) → `rmm-api` (axum routes, utoipa OpenAPI, `crates/rmm-api/src/lib.rs` module list) → `rmm-server` binary (`crates/rmm-server/src/main.rs`), which runs each role as its own process.
- Server subcommands (`main.rs`): `api`, `ingest`, `authd`, `notify`, `migrate`, plus `openapi`, `dev-token`, `gen-nkey`, `check-config --role`, `healthcheck`. There is no `results` subcommand: the results consumer is spawned inside `ingest` (`ingest.rs` calls `results::run`); `check-config --role results` still exists.
- Agent flow: outbound-only NATS over WSS 443; `authd` auth callout (`crates/rmm-server/src/authd.rs`, `natsjwt.rs`) checks a device-key-signed nonce and DB status; telemetry and results both go through `ingest` (results via the `results::run` task it spawns).
- Command flow: API queues a pre-signed definition on per-agent JetStream consumers; the agent verifies the signature chain (`rmm-trust`) before `rmm-agent-core` executor runs it. The server holds no signing key (per the computed map; not re-verified here).
- Production gate: `RMM_PROFILE` defaults to `production`; `crates/rmm-server/src/profile.rs` lists unsafe settings per role; `check-config` reports them; `scripts/check-prod-profile.sh` gates `deploy/compose.prod.yaml`.

## Language Distribution
| Extension | File Count | % of Codebase |
|-----------|------------|---------------|
| .rs | 182 | 99% |
| .py | 2 | 1% |

## Detected Stack
| Layer | Technology | Evidence |
|-------|------------|----------|
| Language | Python | 2 .py files |
| Language | Rust | Cargo.toml |
| Framework | tokio | Cargo.toml |

## Conventions Detected
- **File naming**: lowercase
- **Module structure**: Monorepo
- **Config location**: none detected
- **Test approach**: separate test directories (108 test files)
- **Import style**: package / absolute
- **Linting/formatting**: none detected

## Entry Points
_None detected_

## Functionality Inventory
| Feature | Entry | Key files |
| --- | --- | --- |
| Signed envelopes, trust verify | rmm-trust lib | `crates/rmm-trust/src/envelope.rs`, `verify.rs`, `store.rs` |
| Enrollment (scoped token, PoP) | `/v1/enroll`, `rmm-agent enroll` | `crates/rmm-api/src/enroll.rs`, `crates/rmm-agent-core/src/enroll.rs` |
| NATS auth callout | `rmm-server authd` | `crates/rmm-server/src/authd.rs`, `natsjwt.rs` |
| Telemetry ingest | `rmm-server ingest` | `crates/rmm-server/src/ingest.rs` |
| Results consumer | spawned by `rmm-server ingest` | `crates/rmm-server/src/results.rs` |
| Webhook fan-out | `rmm-server notify` | `crates/rmm-server/src/notify/` |
| Production profile gate, config check | `RMM_PROFILE`, `check-config` | `crates/rmm-server/src/profile.rs`, `deploy/compose.prod.yaml`, `scripts/check-prod-profile.sh` |
| Signed command intake and executor | agent-core | `crates/rmm-agent-core/src/commands.rs`, `executor.rs`, `blocks.rs` |
| Catalog actions (print spooler) | catalog/actions API | `crates/rmm-api/src/actions.rs`, `catalog.rs`, `crates/rmm-recipe`, `catalog/printing.spooler-restart.json` |
| Remote shell (co-signed) | shell grant API, agent | `crates/rmm-api/src/shell.rs`, `crates/rmm-agent-core/src/shell_verify.rs`, `shell.rs`, `crates/rmm-platform/src/pty.rs` |
| Shell recordings (encrypted, size-limited) | API | `crates/rmm-api/src/recording.rs`, `recording_crypto.rs` |
| Agent version, device events, rollouts | API, DB | `crates/rmm-api/src/fleet.rs`, `crates/rmm-db/src/fleet.rs` |
| WebAuthn registration, attestation | technicians API | `crates/rmm-api/src/technicians.rs`, `attestation.rs`, `crates/rmm-trust/src/webauthn.rs` |
| Admin trust upload | admin API | `crates/rmm-api/src/admin.rs` |
| Artifacts and distribution | API, NATS responders | `crates/rmm-api/src/artifacts.rs`, `distribution.rs` |
| WebSocket relay | API | `crates/rmm-api/src/relay.rs` |
| A/B watchdog, floors, updater | watchdog bin, agent update client | `crates/rmm-watchdog/src/apply.rs`, `supervisor.rs`, `state.rs`; `crates/rmm-agent-core/src/update.rs`, `refresh.rs` |
| Platform (DPAPI, SCM, PTY, quarantine, indicator) | rmm-platform | `crates/rmm-platform/src/windows.rs`, `keystore.rs`, `services.rs`, `pty.rs`, `quarantine.rs`, `indicator.rs` |
| Offline signing CLI | rmm-sign | `crates/rmm-sign/src/cli.rs`, `drafts.rs`, `file_backend.rs`, `card_backend.rs` |
| MSI packaging | `cargo run -p xtask -- msi` | `installer/wix/Package.wxs`, `xtask/src/msi.rs`, `scripts/msi-check.ps1` |
| DB schema and migrations | rmm-db | `crates/rmm-db/src/lib.rs`, `crates/rmm-db/migrations/` 0001-0008 |

## Module Ownership
| Module | Responsibility | Suggested agent |
| --- | --- | --- |
| rmm-trust, rmm-sign | Signature verify, trust manifests, signing ceremony | engineering-security-engineer |
| rmm-server authd.rs, natsjwt.rs; rmm-api auth.rs, shell.rs, attestation.rs, technicians.rs; agent-core shell_verify.rs | Auth callout, token/role checks, shell grants, attestation, co-sign | engineering-security-engineer |
| rmm-api recording.rs, recording_crypto.rs | Encrypted recordings, size limit, key handling | engineering-security-engineer |
| rmm-watchdog apply.rs, state.rs | Manifest and revocation floors, release verification | engineering-security-engineer |
| rmm-server ingest.rs, results.rs, notify/ | Telemetry, result persistence, webhook delivery | engineering-backend-architect |
| rmm-db (migrations, repo.rs, shell.rs, scope.rs, fleet.rs) | Schema, RLS, scoped transactions, audited dynamic SQL | engineering-backend-architect |
| rmm-api routes, OpenAPI | HTTP handlers, utoipa docs | engineering-backend-architect |
| rmm-agent-core, rmm-recipe | Command executor, store, transport, shell sessions, updates | engineering-senior-developer |
| rmm-platform, rmm-watchdog (non-security), rmm-session | OS-specific code, services, indicator | engineering-senior-developer |
| scripts/, deploy/, .github/workflows, installer/, xtask, .cargo | Compose, CI, e2e, MSI, Windows CRT check | engineering-infrastructure-devops |
| crate tests/, inline tests, e2e scripts | Verification | testing-qa-verification-specialist |
| API contract and simulators | OpenAPI checks (`scripts/check-openapi-compat.py`), PSA simulator | testing-api-tester |
| docs/, README | Operator and dev docs, runbooks | product-technical-writer |

## Risk Areas
- Untested, corrected: `xtask/src/fake_authn.rs` (492 lines) has no test attributes and no references from tests, so it stays untested. `crates/rmm-watchdog/src/service_windows.rs` has no inline tests, and it is compiled only on Windows (`#[cfg(windows)] mod service_windows;` in `crates/rmm-watchdog/src/main.rs`). Its `#[cfg(test)]` module at `main.rs` line 178 covers `main.rs`, not this file. The computed map's flag for `xtask/src/action_fixtures.rs` is wrong: it has an inline `#[cfg(test)] mod tests` at line 702 with a `#[test]` at line 714, so it is not untested.
- Other untested candidates from the computed map still stand: `scripts/check-openapi-compat.py`, `crates/rmm-sign/src/drafts.rs` (not inspected here).
- High complexity: `authd.rs` (1113 lines), `ingest.rs` (978), `agent-core/src/commands.rs` (938), `platform/src/quarantine.rs` (862), `agent-core/src/shell.rs` (793).
- Security-critical: `rmm-trust/src/verify.rs`, `store.rs`; `rmm-server/src/authd.rs`, `natsjwt.rs`; `rmm-agent-core/src/shell_verify.rs`; `rmm-api/src/attestation.rs`; `rmm-watchdog/src/apply.rs`; `rmm-api/src/recording.rs`.
- Auth: the old "RMM.Admin only" gap is closed. `crates/rmm-api/src/auth.rs` now defines `RMM.Technician` and checks `idtyp`, `scp` and `azp` (integration app allowlist). Changes to it stay with the owner/main model.
- Dynamic SQL: sqlx 0.9 requires `sqlx::AssertSqlSafe(...)` with an audit comment (`rmm-db/src/repo.rs`, `shell.rs`, `scope.rs`).
- Windows-only paths (`platform/src/windows.rs`, `watchdog/src/service_windows.rs`, `installer/wix/Package.wxs`) run only in CI jobs `windows-cross` and `msi`. CI `windows-cross` only cross-builds and clippies; it does not run the Windows tests.
- Hotspot data: git hotspots skipped (fewer than 10 commits in 90 days).
- Known gaps (old narrative, unverified): manual MSI matrix and real YubiKey registration pending.
- Fan-in: the computed map reports none, so no hub list is available; `rmm-db` `lib.rs` and `rmm-trust` `lib.rs` are the obvious re-export hubs but were not counted.
- Debt: TODO/FIXME density is 0 per file (LOW). No debt markers were found, which is not the same as no debt.
- The `enroll.rs` secret-exposure warning is a test-only enrollment token in a throwaway sqlx test database, not a credential.

## Technical Debt Signals
**TODO/FIXME/HACK/XXX density**: 0 per source file — LOW

_None detected_

### Complexity (largest files)
| File | Lines | Level |
|------|-------|-------|
| `crates/rmm-server/src/authd.rs` | 1113 | HIGH |
| `crates/rmm-server/src/ingest.rs` | 978 | HIGH |
| `crates/rmm-agent-core/src/commands.rs` | 938 | HIGH |
| `crates/rmm-platform/src/quarantine.rs` | 862 | HIGH |
| `crates/rmm-agent-core/src/shell.rs` | 793 | HIGH |

### Git Hotspots (90 days)
_Skipped: fewer than 10 commits in 90 days, or not a git repository._

### Hygiene
_None detected_

## Dependency Risk
Direct dependencies: see manifest. Package manager not available or no lockfile found. Dependency currency check skipped. (Network checks are off: run `npm outdated` or the ecosystem equivalent to check currency.)

## Agent Guidance
- Layering: `scripts/check-layering.sh` (self-test `scripts/test-layering.sh`). Agent crates must not enable the `rmm-trust` `sign` feature (`scripts/check-agent-no-sign.sh`). The watchdog must not depend on tokio, reqwest, async-nats or hyper. `rmm-server` must not depend on platform or agent-core.
- Windows: keep the static CRT (`.cargo/config.toml`); run `scripts/check-windows-crt.sh` after build-config changes.
- Conventions: `cargo fmt --all --check`; `cargo clippy --workspace --all-targets --locked -- -D warnings`; `cargo deny check`. Workspace clippy warns on `unwrap_used`, denies `dbg_macro`.
- Tests: unit tests are often inline `#[cfg(test)]` modules (e.g., `rmm-agent-core/src/lib.rs`, `xtask/src/action_fixtures.rs`); integration tests live in each crate's `tests/` (e.g., `crates/rmm-watchdog/tests/apply.rs`, `supervisor.rs`). DB tests use `#[sqlx::test]` and need `DATABASE_URL`.
- Dynamic SQL: wrap in `sqlx::AssertSqlSafe(...)` with an audit comment; bind values, never interpolate.
- After route changes: `cargo run -q -p xtask -- openapi` to regenerate `docs/openapi.json` (CI fails on drift; additive-only check against base).
- After query changes: `cargo sqlx prepare --workspace` with the stack up; commit `.sqlx/` (CI runs with `SQLX_OFFLINE=true`).
- Signed fixtures: regenerate with `cargo run -p xtask -- action-fixtures`; never hand-edit.
- Before touching auth, read `crates/rmm-api/src/auth.rs` and `crates/rmm-db/src/scope.rs`; request handlers scope reads through `begin_scoped`, not the service bypass.
- Do not edit applied migrations 0001-0008; add new ones. No AI on endpoints, no server-created signed definitions, no obfuscation or `-EncodedCommand`, no n8n, no web UI in this repo.

## Dependency Graph
**Files analyzed**: 184 | **Internal edges**: 0 | **External deps**: 422

### Fan-out (most imports)
_None detected_

### Fan-in (most imported)
_None detected_

### Key Dependency Chains
_None detected_

## Test Coverage Map
**Test convention**: tests/ or test/ directory
**Coverage**: 100% of sampled source files have a matching test — HIGH
**Source**: file-name matching (no coverage report read)

### Critical Untested Files
| File | Lines | Fan-in | Risk Score | Risk Level |
|------|-------|--------|------------|------------|
| `xtask/src/action_fixtures.rs` | 792 | 0 | 7.9 | MEDIUM |
| `xtask/src/fake_authn.rs` | 492 | 0 | 4.9 | MEDIUM |
| `crates/rmm-watchdog/src/service_windows.rs` | 234 | 0 | 2.3 | MEDIUM |
| `scripts/check-openapi-compat.py` | 191 | 0 | 1.9 | MEDIUM |
| `crates/rmm-sign/src/drafts.rs` | 167 | 0 | 1.7 | MEDIUM |

## API Surface
No web framework detected or no HTTP route definitions found.

## Config & Environment
**Config files**: 3 detected | **Env variables**: 0 referenced | **Sensitive vars**: 0

### Config Files
| File |
|------|
| `.github/workflows/ci.yml` |
| `deploy/.env.example` |
| `deploy/.env.production.example` |

### Environment Variables
_None detected_

### Secret Exposure Warnings
- MEDIUM: crates/rmm-api/tests/enroll.rs has a long literal assigned to a key/secret/token name (value not shown)

## Setup / Runbook
- Prerequisites: `docs/dev-environment.md` (Ubuntu 24.04, docker-buildx).
- Dev stack: `scripts/dev-up.sh` preflights docker, compose, buildx, cargo, openssl, curl, pkg-config and libpcsclite; creates `deploy/.env` from `deploy/.env.example` if missing; generates certs and dev trust; builds `rmm-server:dev` via `deploy/server.Dockerfile`; generates the auth callout issuer nkey once; starts the stack.
- Teardown: `scripts/dev-down.sh` (`--wipe` also removes volumes, `deploy/.env` and `deploy/dev`).
- Smoke: `scripts/smoke-dev.sh`. Dev trust: `scripts/dev-trust.sh`.
- Windows agent against dev stack: `docs/runbooks/dev-windows-agent.md`.
- Production: `deploy/compose.prod.yaml` with `deploy/.env.production.example`; run `scripts/check-prod-profile.sh` and `rmm-server check-config --role <role>` first (`docs/runbooks/deployment.md`).
- Tests: `cargo test --workspace --locked` with `DATABASE_URL` pointing at the dev Postgres (read the password from the gitignored env file at runtime; never print it).
- E2E: `scripts/e2e-{enroll,telemetry,offline,actions,shell,update}.sh`.
- Windows cross-build: `cargo xwin build --target x86_64-pc-windows-msvc -p rmm-agent --locked`. MSI: `cargo run -p xtask -- msi` on Windows with WiX 5, then `scripts/msi-check.ps1`.
- Local CI: `scripts/ci-local.sh [lint|windows-cross|test-linux]`.
- CI (`.github/workflows/ci.yml`): jobs `lint`, `windows-cross`, `test-linux`, `test-windows` and `msi`.

## Pattern Library
- Verify-then-decode signed envelopes: `crates/rmm-trust/src/envelope.rs`, `verify.rs`.
- Scoped RLS transaction: `crates/rmm-db/src/scope.rs` (`begin_scoped`, `rmm.client_ids`; service scope only for background roles).
- Audited dynamic SQL with `sqlx::AssertSqlSafe`: `crates/rmm-db/src/repo.rs`.
- Role-gated handlers via `RequireRole<Admin>` extractor: `crates/rmm-api/src/auth.rs`.
- Production profile gate with per-role unsafe-setting list: `crates/rmm-server/src/profile.rs`.
- Platform trait plus fake for tests: `crates/rmm-platform/src/lib.rs`, `fake.rs`.
- Strict canonical CBOR decode (re-encode and compare): `crates/rmm-proto/src/canonical.rs`.
- Process-per-role server binary: `crates/rmm-server/src/main.rs` (one `Command` enum variant per process).

## Monorepo Structure
| Package | Path |
|---------|------|
| rmm-agent-core | `crates/rmm-agent-core` |
| rmm-agent | `crates/rmm-agent` |
| rmm-api | `crates/rmm-api` |
| rmm-db | `crates/rmm-db` |
| rmm-platform | `crates/rmm-platform` |
| rmm-proto | `crates/rmm-proto` |
| rmm-recipe | `crates/rmm-recipe` |
| rmm-server | `crates/rmm-server` |
| rmm-session | `crates/rmm-session` |
| rmm-sign | `crates/rmm-sign` |
| rmm-trust | `crates/rmm-trust` |
| rmm-watchdog | `crates/rmm-watchdog` |
| xtask | `xtask` |

## Directory Mappings
| Category | Primary Location | Priority | Pattern |
|----------|------------------|----------|---------|
| tests | `crates/rmm-agent-core/tests` | explicit | `crates/rmm-agent-core/tests/**` |
| scripts | `scripts` | inferred | `scripts/**` |
| docs | `docs` | inferred | `docs/**` |

### Path Enforcement Rules
Strictness: warn (writes outside a category's location are reported, not blocked).

## Retrieval Artifacts
- Chunk index: `.planning/codebase/index.jsonl`
- Symbols: `.planning/codebase/symbols.json`
- Search guide: `.planning/codebase/search.md`
