# Codebase Map

**Analyzed:** 2026-12-17
**Generated At:** 2026-12-17T07:14:32Z
**Map Schema Version:** 2.0
**Analyzed Commit:** 27df7ac
**Source File Count:** 138
**Source Fingerprint:** 23d3fcbd962b6caf
**Scope:** project-root
**Root:** /home/user/custom-rmm
**Confidence:** MEDIUM. Refreshed after milestone 1 (phases 10-13 and the Windows dev-test fixes) with targeted reads and greps; some doc contents and check-config wiring were not re-read line by line.

```yaml
map_schema_version: "2.0"
generated_at: "2026-12-17T07:14:32Z"
analyzed_commit: "27df7ac"
source_file_count: 138
source_fingerprint: "23d3fcbd962b6caf"
source_fingerprint_kind: content
scope: project-root
```

## Architecture Overview
- Workspace of 12 crates under `crates/` plus `xtask/`. Shared layer `rmm-proto` → `rmm-trust` → `rmm-recipe` is used by both agent and server.
- Endpoint side: `rmm-platform` (Platform trait, the only crate allowing unsafe) → `rmm-agent-core` → `rmm-agent`. `rmm-watchdog` is sync std with no network (A/B apply, manifest and revocation floors). `rmm-session` is the tray helper.
- Server side: `rmm-db`, `rmm-api`, and `rmm-server` with subcommands `api`, `ingest`, `authd`, `results`, `migrate` (`crates/rmm-server/src/profile.rs`). `rmm-server` must not depend on platform or agent-core.
- Production profile: `RMM_PROFILE` defaults to `production` and refuses dev shortcuts; `profile.rs` lists unsafe settings per role and `check-config` reports them. Prod stack: `deploy/compose.prod.yaml` + `deploy/.env.production.example`, gated by `scripts/check-prod-profile.sh`.
- Agent flow: outbound-only NATS over WSS 443; authd auth callout (device-key-signed nonce, DB status check, 1-hour scoped JWT); telemetry → ingest; results → DB via the `results` role.
- Command flow: API invokes a pre-signed definition, queued on per-agent JetStream durable consumers; the agent verifies the signature chain before the executor runs. The server never creates signed definitions and holds no signing key.
- Trust chain: offline root key (`rmm-sign`, age file or YubiKey OpenPGP) signs TrustManifest and catalog docs; agents verify via `rmm-trust` and fail closed on stale trust; shell is co-signed by a technician WebAuthn assertion.
- Windows binaries link the C runtime statically (`.cargo/config.toml`), enforced in CI by `scripts/check-windows-crt.sh`.

## Language Distribution
| Extension | File Count | % of Codebase |
|-----------|------------|---------------|
| .rs | 137 | 99% |

## Detected Stack
| Layer | Technology | Evidence |
|-------|------------|----------|
| Language | Python | 1 .py files |
| Language | Rust | Cargo.toml |
| Framework | tokio | Cargo.toml |

## Conventions Detected
- **File naming**: lowercase
- **Module structure**: Monorepo
- **Config location**: none detected
- **Test approach**: separate test directories (86 test files)
- **Import style**: package / absolute
- **Linting/formatting**: none detected

## Entry Points
_None detected_

## Functionality Inventory
| Feature | Entry | Key files |
| --- | --- | --- |
| Signed envelopes, trust verify | rmm-trust lib | `crates/rmm-trust/src/envelope.rs`, `verify.rs`, `store.rs` |
| Enrollment (scoped token, PoP) | `/v1/enroll` | `crates/rmm-api/src/enroll.rs`, `crates/rmm-agent-core/src/enroll.rs` |
| NATS auth callout | `rmm-server authd` | `crates/rmm-server/src/authd.rs`, `natsjwt.rs` |
| Telemetry ingest | `rmm-server ingest` | `crates/rmm-server/src/ingest.rs` |
| Results consumer | `rmm-server results` | `crates/rmm-server/src/results.rs` |
| Production profile gate, config check | `RMM_PROFILE`, `check-config` | `crates/rmm-server/src/profile.rs`, `deploy/compose.prod.yaml`, `scripts/check-prod-profile.sh` |
| Signed command intake and executor | agent-core | `crates/rmm-agent-core/src/commands.rs`, `executor.rs`, `blocks.rs` |
| Catalog actions (print spooler) | catalog/actions API | `crates/rmm-api/src/actions.rs`, `crates/rmm-recipe`, `catalog/printing.spooler-restart.json` |
| Remote shell (co-signed) | shell grant API, agent | `crates/rmm-api/src/shell.rs`, `crates/rmm-agent-core/src/shell_verify.rs`, `shell.rs`, `crates/rmm-platform/src/pty.rs` |
| Shell recordings (encrypted, input-free, size-limited) | API | `crates/rmm-api/src/recording.rs` |
| Agent version + device events, admin agent/rollout API | API, DB | `crates/rmm-api/src/fleet.rs`, `crates/rmm-db/src/fleet.rs` |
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
| rmm-server authd.rs/natsjwt.rs; rmm-api auth.rs, shell.rs, attestation.rs, technicians.rs; agent-core shell_verify.rs | Auth callout, token/role checks, shell grants, hardware attestation, co-sign | engineering-security-engineer |
| rmm-api recording.rs | Encrypted recordings, size limit, key handling | engineering-security-engineer |
| rmm-watchdog apply.rs, state.rs | Manifest and revocation floors, release verification | engineering-security-engineer |
| rmm-server ingest.rs, results.rs | Telemetry and result persistence | engineering-backend-architect |
| rmm-db (migrations, repo.rs, shell.rs, scope.rs, fleet.rs) | Schema, RLS, scoped transactions, audited dynamic SQL | engineering-backend-architect |
| rmm-api routes, OpenAPI | HTTP handlers, utoipa docs | engineering-backend-architect |
| rmm-agent-core, rmm-recipe | Command executor, store, transport, shell sessions, updates | engineering-senior-developer |
| rmm-platform, rmm-watchdog (non-security), rmm-session | OS-specific code, services, indicator | engineering-senior-developer |
| scripts/, deploy/, .github/workflows, installer/, xtask, .cargo | Compose (dev, prod), CI, e2e, MSI, Windows CRT check | engineering-infrastructure-devops |
| crate tests/, e2e scripts | Verification | testing-qa-verification-specialist |
| API contract and simulators | OpenAPI checks, PSA simulator | testing-api-tester |
| docs/, README | Operator and dev docs, runbooks | product-technical-writer |

## Risk Areas
- Untested (MEDIUM): `xtask/src/action_fixtures.rs`, `xtask/src/fake_authn.rs`, `crates/rmm-watchdog/src/service_windows.rs`.
- Largest files: `crates/rmm-server/src/authd.rs` (~1100 lines), `crates/rmm-server/src/ingest.rs`, `crates/rmm-agent-core/src/commands.rs`, `crates/rmm-platform/src/quarantine.rs`, `crates/rmm-agent-core/src/shell.rs`.
- Security-critical: `crates/rmm-trust/src/verify.rs`, `store.rs`; `crates/rmm-server/src/authd.rs`, `natsjwt.rs`; `crates/rmm-agent-core/src/shell_verify.rs`; `crates/rmm-api/src/attestation.rs`; `crates/rmm-watchdog/src/apply.rs`; `crates/rmm-api/src/recording.rs`.
- Auth gap (milestone 2 phases 1-2): `crates/rmm-api/src/auth.rs` enforces only `RMM.Admin`; `RMM.Technician` is never checked and shell grant/open accept any valid token; claims carry no `idtyp`/`scp`/`tid`/`azp`, so app and user tokens are indistinguishable. Tenant isolation relies on RLS via `begin_scoped` in `crates/rmm-db/src/scope.rs`.
- Dynamic SQL: sqlx 0.9 requires `sqlx::AssertSqlSafe(...)` with an audit comment (sites in `crates/rmm-db/src/repo.rs`, `shell.rs`, `scope.rs`).
- Windows-only paths (`crates/rmm-platform/src/windows.rs`, `crates/rmm-watchdog/src/service_windows.rs`, `installer/wix/Package.wxs`) run only in the `test-windows` and `msi` CI jobs.
- The secret-exposure warning on `crates/rmm-api/tests/enroll.rs` is a test-only enrollment token in a throwaway sqlx test database, not a real credential.
- Known gaps: manual MSI matrix and real YubiKey registration pending.

## Technical Debt Signals
**TODO/FIXME/HACK/XXX density**: 0 per source file — LOW

_None detected_

### Complexity (largest files)
| File | Lines | Level |
|------|-------|-------|
| `crates/rmm-server/src/authd.rs` | 1113 | HIGH |
| `crates/rmm-server/src/ingest.rs` | 954 | HIGH |
| `crates/rmm-agent-core/src/commands.rs` | 925 | HIGH |
| `crates/rmm-platform/src/quarantine.rs` | 862 | HIGH |
| `crates/rmm-agent-core/src/shell.rs` | 793 | HIGH |

### Git Hotspots (90 days)
_Skipped: fewer than 10 commits in 90 days, or not a git repository._

### Hygiene
_None detected_

## Dependency Risk
Direct dependencies: see manifest. Package manager not available or no lockfile found. Dependency currency check skipped. (Network checks are off: run `npm outdated` or the ecosystem equivalent to check currency.)

## Agent Guidance
- Layering: `scripts/check-layering.sh` (self-test `scripts/test-layering.sh`). Agent crates must not enable the rmm-trust `sign` feature (`scripts/check-agent-no-sign.sh` checks the binary). The watchdog must not depend on tokio, reqwest, async-nats or hyper.
- Keep the static CRT for Windows (`.cargo/config.toml`); run `scripts/check-windows-crt.sh` after build-config changes.
- Conventions: `cargo fmt --all --check`; `cargo clippy --workspace --all-targets --locked -- -D warnings`; `cargo deny check`.
- Dynamic SQL: wrap in `sqlx::AssertSqlSafe(...)` with an audit comment; never interpolate values, bind them.
- After route changes: `cargo run -q -p xtask -- openapi` to regenerate `docs/openapi.json` (CI fails on drift).
- After query changes: `cargo sqlx prepare --workspace` with the stack up; commit `.sqlx/`.
- Signed fixtures: regenerate with `cargo run -p xtask -- action-fixtures`; never hand-edit.
- Tests live in each crate's `tests/`; DB tests use `#[sqlx::test]` and need `DATABASE_URL`. e2e scripts run the agent as root via sudo.
- Milestone 2 (PSA-ready API): before touching auth, read `crates/rmm-api/src/auth.rs` and `crates/rmm-db/src/scope.rs`; scope every new read through `begin_scoped`, never the service bypass for request handlers.
- Never edit applied migrations 0001-0008; add new ones. No AI on endpoints, no server-created signed definitions, no obfuscation or -EncodedCommand, no n8n, no web UI in this repo.

## Dependency Graph
**Files analyzed**: 138 | **Internal edges**: 0 | **External deps**: 379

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
| `crates/rmm-sign/src/drafts.rs` | 167 | 0 | 1.7 | MEDIUM |
| `crates/rmm-sign/src/file_backend.rs` | 124 | 0 | 1.2 | MEDIUM |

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
- Prerequisites: `docs/dev-environment.md` (Ubuntu 24.04 install steps, including docker-buildx).
- Dev stack: `scripts/dev-up.sh` runs a preflight (docker, compose, buildx, cargo, openssl, curl, pkg-config/libpcsclite), creates `deploy/.env` from the example, generates certs and dev trust, builds `rmm-server:dev`, starts the stack and prints a ready summary (URL, CA, token command, sample curl).
- Teardown: `scripts/dev-down.sh`; `scripts/dev-down.sh --wipe` also removes volumes, `deploy/.env` and `deploy/dev`.
- Smoke: `scripts/smoke-dev.sh`.
- Dev trust: `scripts/dev-trust.sh` (throwaway chain under gitignored `deploy/dev/trust`).
- Windows agent against the dev stack: `docs/runbooks/dev-windows-agent.md`.
- Production: `deploy/compose.prod.yaml` with `deploy/.env.production.example`; run `scripts/check-prod-profile.sh` and `rmm-server check-config` first (`docs/runbooks/deployment.md`).
- Tests: `DATABASE_URL=postgres://rmm:<RMM_PG_PASSWORD from deploy/.env>@127.0.0.1:5432/rmm cargo test --workspace --locked` with the stack up (same as `adapter.test_command` in `settings.json`); read the password at runtime, never print it.
- E2E: `scripts/e2e-{enroll,telemetry,offline,actions,shell,update}.sh`.
- Windows cross-build: `cargo xwin build --target x86_64-pc-windows-msvc -p rmm-agent --locked`. MSI: `cargo run -p xtask -- msi` on Windows with WiX 5, then `scripts/msi-check.ps1`.
- Local CI: `scripts/ci-local.sh [lint|windows-cross|test-linux]`.

## Pattern Library
- Verify-then-decode signed envelopes: `crates/rmm-trust/src/envelope.rs`, `verify.rs`.
- Scoped RLS transaction: `crates/rmm-db/src/scope.rs` (`begin_scoped`, `rmm.client_ids`; `Scope::Service(...)` only for background roles).
- Audited dynamic SQL with `sqlx::AssertSqlSafe`: `crates/rmm-db/src/repo.rs`.
- Role-gated handlers via `RequireRole<Admin>` extractor: `crates/rmm-api/src/auth.rs`.
- Production profile gate with per-role unsafe-setting list: `crates/rmm-server/src/profile.rs`.
- Platform trait plus fake for tests: `crates/rmm-platform/src/lib.rs`, `fake.rs`.
- Strict canonical CBOR decode (re-encode and compare): `crates/rmm-proto/src/canonical.rs`.
- e2e scripts with PASS/FAIL lines against the dev stack: `scripts/e2e-*.sh`.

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
