# Plan 15-01 Summary: App read of single action runs and PSA token-shape tests

## Result
**Status**: Complete
**Wave**: 1
**Agent**: engineering-security-engineer
**Completed**: 2026-12-18

## Agent Selection Rationale

| Candidate | Semantic | Heuristic | Memory | Total | Source |
|-----------|----------|-----------|--------|-------|--------|
| engineering-security-engineer | — | 5 | 2.38 | 7.38 | mandatory |
| testing-api-tester | — | 18 | 4.5 | 22.5 | heuristic |
| engineering-senior-developer | — | 16 | 2.03 | 18.03 | heuristic |

- **Task type detected**: implementation
- **Confidence**: LOW
- **Adapter**: claude-code
- **Model tier**: sonnet

## Completed Tasks
- [x] Task 1: Admit app callers in get_action_run (done)
- [x] Task 2: Flip and extend action-run tests (done)
- [x] Task 3: Pin the PSA token shapes (done)

## Files Modified
(none)

## Verification Results
11/11 verification commands passed (run by Triad after the agent finished).

## Verification Commands
| Command | Exit Code | Result |
|---------|-----------|--------|
| `cargo fmt --all --check` | 0 | PASS |
| `SQLX_OFFLINE=true cargo clippy --workspace --all-targets --locked -- -D warnings` | 0 | PASS |
| `SQLX_OFFLINE=true cargo test -p rmm-api --locked --no-run` | 0 | PASS |
| `SQLX_OFFLINE=true cargo run -q -p xtask -- openapi --check` | 0 | PASS |
| `SQLX_OFFLINE=true cargo clippy -p rmm-api --all-targets --locked -- -D warnings` | 0 | PASS |
| `SQLX_OFFLINE=true cargo test -p rmm-api --locked --test obo_actions --no-run` | 0 | PASS |
| `grep -q 'fn app_reads_run_on_linked_client' crates/rmm-api/tests/obo_actions.rs` | 0 | PASS |
| `grep -q 'fn app_cannot_read_run_on_other_client' crates/rmm-api/tests/obo_actions.rs` | 0 | PASS |
| `SQLX_OFFLINE=true cargo test -p rmm-api --locked --test auth_classification --no-run` | 0 | PASS |
| `grep -q 'fn obo_user_token_from_psa_app_is_user' crates/rmm-api/tests/auth_classification.rs` | 0 | PASS |
| `grep -q 'fn psa_app_only_token_is_app' crates/rmm-api/tests/auth_classification.rs` | 0 | PASS |

## Key Decisions
(none)

## Issues Encountered
- The "app without RMM.Integration" case returns 401, not the plan's 403. The authenticator refuses such tokens before the handler runs, and auth.rs is a forbidden file. The test asserts 401.
- The #[sqlx::test] cases need a database, so I compiled them but did not run them. Per the plan they run in CI test-linux.

## Escalations
(none)

## Handoff Context
- **Key outputs**: (none)
- **Decisions made**: (none)
- **Open questions**: (none)
- **Conventions established**: (none)

## Requirements Covered
- REQ-16

## Token Usage
4 requests, 125123 input tokens (115003 cached), 1636 output tokens, $0.0647
