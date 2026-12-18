# Plan 10-01 Summary: Watchdog manifest and revocation floors, revoked-release rejection

## Result
**Status**: Complete
**Wave**: 1
**Agent**: engineering-security-engineer
**Completed**: 2026-12-16

## Agent Selection Rationale

| Candidate | Semantic | Heuristic | Memory | Total | Source |
|-----------|----------|-----------|--------|-------|--------|
| engineering-security-engineer | — | 9 | 1.06 | 10.06 | mandatory |
| engineering-infrastructure-devops | — | 20 | 1.5 | 21.5 | heuristic |
| testing-qa-verification-specialist | — | 19 | 1.45 | 20.45 | heuristic |

- **Task type detected**: implementation
- **Confidence**: LOW
- **Adapter**: claude-code
- **Model tier**: sonnet

## Completed Tasks
- [x] Task 1: State floors and corrupt-state detection (done)
- [x] Task 2: Manifest floor, revocation list and revoked check in verify_pending (done)

## Files Modified
- `crates/rmm-watchdog/src/apply.rs`
- `crates/rmm-watchdog/src/state.rs`
- `crates/rmm-watchdog/src/supervisor.rs`
- `crates/rmm-watchdog/tests/apply.rs`
- `crates/rmm-watchdog/tests/fixtures/README.md`
- `crates/rmm-watchdog/tests/fixtures/manifest-old.env`
- `crates/rmm-watchdog/tests/fixtures/manifest.env`
- `crates/rmm-watchdog/tests/fixtures/release-revoked-key.env`
- `crates/rmm-watchdog/tests/fixtures/revocations-artifact.env`
- `crates/rmm-watchdog/tests/fixtures/revocations-envelope.env`
- `crates/rmm-watchdog/tests/fixtures/revocations-expired.env`
- `crates/rmm-watchdog/tests/fixtures/revocations-old.env`
- `crates/rmm-watchdog/tests/fixtures/revocations.env`
- `crates/rmm-watchdog/tests/supervisor.rs`
- `xtask/src/action_fixtures.rs`

## Verification Results
7/7 verification commands passed (run by Triad after the agent finished).

## Verification Commands
| Command | Exit Code | Result |
|---------|-----------|--------|
| `cargo test -p rmm-watchdog` | 0 | PASS |
| `cargo clippy -p rmm-watchdog -p xtask --all-targets -- -D warnings` | 0 | PASS |
| `cargo fmt --all --check` | 0 | PASS |
| `bash scripts/check-layering.sh` | 0 | PASS |
| `cargo test -p rmm-watchdog --test supervisor` | 0 | PASS |
| `cargo test -p rmm-watchdog --test apply` | 0 | PASS |
| `t=$(mktemp -d) && cp -r crates/rmm-watchdog/tests/fixtures "$t/fx" && cargo run -q -p xtask -- action-fixtures && diff -r "$t/fx" crates/rmm-watchdog/tests/fixtures` | 0 | PASS |

## Key Decisions
- The context mentioned a `.bak` fallback, but the code had none. I added `state.json.bak`, written right after state.json on every save, so the backup is never older than the main file.
- manifest.env went from seq 1 to seq 2 so that manifest-old.env (seq 1) is a real older manifest. The other release fixtures are byte-identical to before.
- The revocation fixtures expire at NOW+59 days. The trust crate caps a revocation window at 60 days, and the list has to outlive the 30-day releases for the Expired test to still reach the release check.
- A failed save of a raised floor is logged and the in-memory floor stands, the same as the supervisor's existing commit().

## Issues Encountered
- The edge case "revocations.env valid but signed under a different manifest" is only tested as a tampered-signature list. All fixtures share one catalog key, so no list is signed by a key the staged manifest doesn't certify, and no test covers that case directly.

## Escalations
(none)

## Handoff Context
- **Key outputs**: crates/rmm-watchdog/src/apply.rs; crates/rmm-watchdog/src/state.rs; crates/rmm-watchdog/src/supervisor.rs; crates/rmm-watchdog/tests/apply.rs; crates/rmm-watchdog/tests/fixtures/README.md; crates/rmm-watchdog/tests/fixtures/manifest-old.env; crates/rmm-watchdog/tests/fixtures/manifest.env; crates/rmm-watchdog/tests/fixtures/release-revoked-key.env; crates/rmm-watchdog/tests/fixtures/revocations-artifact.env; crates/rmm-watchdog/tests/fixtures/revocations-envelope.env; crates/rmm-watchdog/tests/fixtures/revocations-expired.env; crates/rmm-watchdog/tests/fixtures/revocations-old.env; crates/rmm-watchdog/tests/fixtures/revocations.env; crates/rmm-watchdog/tests/supervisor.rs; xtask/src/action_fixtures.rs
- **Decisions made**: The context mentioned a `.bak` fallback, but the code had none. I added `state.json.bak`, written right after state.json on every save, so the backup is never older than the main file.; manifest.env went from seq 1 to seq 2 so that manifest-old.env (seq 1) is a real older manifest. The other release fixtures are byte-identical to before.; The revocation fixtures expire at NOW+59 days. The trust crate caps a revocation window at 60 days, and the list has to outlive the 30-day releases for the Expired test to still reach the release check.; A failed save of a raised floor is logged and the in-memory floor stands, the same as the supervisor's existing commit().
- **Open questions**: (none)
- **Conventions established**: Plan 10-02: the agent must stage `revocations.env` (its stored revocation list envelope) before READY. A new watchdog rejects any release without it as bad_revocations.; Plan 10-02: `State::load` now returns `(State, Load)` and `check_pending` takes `&mut State`.; Plan 10-02: `.planning/STATE.md` shows as modified in git. I did not touch it.

## Requirements Covered
- REQ-24

## Token Usage
16 requests, 1411256 input tokens (1309877 cached), 23319 output tokens, $0.7486
