---
phase: 10-watchdog-trust-hardening
compacted: 2026-12-16
original_summaries: [10-01-SUMMARY.md, 10-02-SUMMARY.md]
requirements_satisfied: [REQ-24]
---

# Phase 10: Watchdog trust hardening — Compacted Summary

## Deliverables
- 10-01 Watchdog manifest and revocation floors, revoked-release rejection (Complete): crates/rmm-watchdog/src/apply.rs, crates/rmm-watchdog/src/state.rs, crates/rmm-watchdog/src/supervisor.rs, crates/rmm-watchdog/tests/apply.rs, crates/rmm-watchdog/tests/fixtures/README.md, crates/rmm-watchdog/tests/fixtures/manifest-old.env, crates/rmm-watchdog/tests/fixtures/manifest.env, crates/rmm-watchdog/tests/fixtures/release-revoked-key.env, crates/rmm-watchdog/tests/fixtures/revocations-artifact.env, crates/rmm-watchdog/tests/fixtures/revocations-envelope.env, crates/rmm-watchdog/tests/fixtures/revocations-expired.env, crates/rmm-watchdog/tests/fixtures/revocations-old.env, crates/rmm-watchdog/tests/fixtures/revocations.env, crates/rmm-watchdog/tests/supervisor.rs, xtask/src/action_fixtures.rs
- 10-02 Agent stages the revocation list; end-to-end checks and runbook (Complete)

## Decisions
- 10-01: The context mentioned a `.bak` fallback, but the code had none. I added `state.json.bak`, written right after state.json on every save, so the backup is never o
- 10-01: manifest.env went from seq 1 to seq 2 so that manifest-old.env (seq 1) is a real older manifest. The other release fixtures are byte-identical to before.
- 10-01: The revocation fixtures expire at NOW+59 days. The trust crate caps a revocation window at 60 days, and the list has to outlive the 30-day releases for the Expi
- 10-02: The Updater reads the stored revocation list in the same blocking task that verifies the release. The staged list therefore matches the one the release was chec

## Conventions and Open Questions
- 10-01 convention: Plan 10-02: the agent must stage `revocations.env` (its stored revocation list envelope) before READY. A new watchdog rejects any release without it as bad_revo
- 10-01 convention: Plan 10-02: `State::load` now returns `(State, Load)` and `check_pending` takes `&mut State`.
- 10-01 convention: Plan 10-02: `.planning/STATE.md` shows as modified in git. I did not touch it.
- 10-02 convention: Staging order is manifest.env, release.env, revocations.env, artifact, READY.
- 10-02 convention: on_release now takes a revocations_env parameter.
- 10-02 convention: Commit f373366 is labelled "not yet accepted by the build". It now passes, so Triad can accept it.

## Files Modified
| File | Change |
|------|--------|
| `crates/rmm-watchdog/src/apply.rs` | 10-01: Watchdog manifest and revocation floors, revoked-release rejection |
| `crates/rmm-watchdog/src/state.rs` | 10-01: Watchdog manifest and revocation floors, revoked-release rejection |
| `crates/rmm-watchdog/src/supervisor.rs` | 10-01: Watchdog manifest and revocation floors, revoked-release rejection |
| `crates/rmm-watchdog/tests/apply.rs` | 10-01: Watchdog manifest and revocation floors, revoked-release rejection |
| `crates/rmm-watchdog/tests/fixtures/README.md` | 10-01: Watchdog manifest and revocation floors, revoked-release rejection |
| `crates/rmm-watchdog/tests/fixtures/manifest-old.env` | 10-01: Watchdog manifest and revocation floors, revoked-release rejection |
| `crates/rmm-watchdog/tests/fixtures/manifest.env` | 10-01: Watchdog manifest and revocation floors, revoked-release rejection |
| `crates/rmm-watchdog/tests/fixtures/release-revoked-key.env` | 10-01: Watchdog manifest and revocation floors, revoked-release rejection |
| `crates/rmm-watchdog/tests/fixtures/revocations-artifact.env` | 10-01: Watchdog manifest and revocation floors, revoked-release rejection |
| `crates/rmm-watchdog/tests/fixtures/revocations-envelope.env` | 10-01: Watchdog manifest and revocation floors, revoked-release rejection |
| `crates/rmm-watchdog/tests/fixtures/revocations-expired.env` | 10-01: Watchdog manifest and revocation floors, revoked-release rejection |
| `crates/rmm-watchdog/tests/fixtures/revocations-old.env` | 10-01: Watchdog manifest and revocation floors, revoked-release rejection |
| `crates/rmm-watchdog/tests/fixtures/revocations.env` | 10-01: Watchdog manifest and revocation floors, revoked-release rejection |
| `crates/rmm-watchdog/tests/supervisor.rs` | 10-01: Watchdog manifest and revocation floors, revoked-release rejection |
| `xtask/src/action_fixtures.rs` | 10-01: Watchdog manifest and revocation floors, revoked-release rejection |

## Verification
- 10-01 (REQ-24): 7/7 verification commands passed
- 10-02 (REQ-24): 7/7 verification commands passed

## Agents
- 10-01: engineering-security-engineer
- 10-02: engineering-senior-developer

## Also Covered
- crates/rmm-watchdog/src/lib.rs
- crates/rmm-agent-core/src/update.rs
- crates/rmm-agent-core/src/refresh.rs
- crates/rmm-agent-core/tests/update.rs
- crates/rmm-agent/src/main.rs
- scripts/e2e-update.sh
- docs/runbooks/release.md
- docs/dev-environment.md
