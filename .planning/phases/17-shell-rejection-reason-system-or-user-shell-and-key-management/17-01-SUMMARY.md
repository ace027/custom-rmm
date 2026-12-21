# Plan 17-01 Summary: Shell rejection reason and hardware-key list and removal

## Result
**Status**: Partial
**Wave**: 1
**Agent**: engineering-backend-architect
**Completed**: 2026-12-21

## Agent Selection Rationale

| Candidate | Semantic | Heuristic | Memory | Total | Source |
|-----------|----------|-----------|--------|-------|--------|
| engineering-backend-architect | — | 13 | 2.69 | 15.69 | mandatory |
| engineering-senior-developer | — | 21 | 2.03 | 23.03 | heuristic |
| testing-api-tester | — | 15 | 4.5 | 19.5 | heuristic |

- **Task type detected**: implementation
- **Confidence**: LOW
- **Adapter**: claude-code
- **Model tier**: sonnet

## Completed Tasks
- [x] Task 1: Migration and DB functions (done)
- [x] Task 2: Rejection reason reaches the browser (done)
- [x] Task 3: Key list and removal endpoints (done)

## Files Modified
- `crates/rmm-server/src/results.rs`

## Verification Results
7/7 verification commands passed (run by Triad after the agent finished).

## Verification Commands
| Command | Exit Code | Result |
|---------|-----------|--------|
| `cargo fmt --all --check` | 0 | PASS |
| `SQLX_OFFLINE=true cargo clippy --workspace --all-targets --locked -- -D warnings` | 0 | PASS |
| `SQLX_OFFLINE=true cargo test -p rmm-db -p rmm-api -p rmm-server --locked --no-run` | 0 | PASS |
| `SQLX_OFFLINE=true cargo run -q -p xtask -- openapi --check` | 0 | PASS |
| `SQLX_OFFLINE=true cargo test -p rmm-db --locked --no-run` | 0 | PASS |
| `SQLX_OFFLINE=true cargo test -p rmm-api --locked --no-run` | 0 | PASS |
| `SQLX_OFFLINE=true cargo test -p rmm-server --locked --no-run` | 0 | PASS |

## Key Decisions
- A single `reject_shell_by_cmd` replaces the plan's lookup plus `update_shell_status`. It also checks `agent_id`, so one agent cannot reject another agent's session.
- `rmm_ingest` needed new grants on `tenant.shell_session`, and they sit in migration 0017.

## Issues Encountered
- The DB-backed tests (`rmm-db` and `rmm-api` `sqlx::test`) did not run, and nothing has exercised migration 0017's new grants against a real database.
- There is no test that feeds a refusal through `results.rs` itself. The `rmm-api` refusal tests set the `rejected` status directly.

## Escalations
(none)

## Handoff Context
- **Key outputs**: crates/rmm-server/src/results.rs
- **Decisions made**: A single `reject_shell_by_cmd` replaces the plan's lookup plus `update_shell_status`. It also checks `agent_id`, so one agent cannot reject another agent's session.; `rmm_ingest` needed new grants on `tenant.shell_session`, and they sit in migration 0017.
- **Open questions**: (none)
- **Conventions established**: Plan 17-02 can use `ShellSessionRow.run_as` and `NewShellSession.run_as`; `shell.rs` currently passes "system".; `shell.grant` and `shell.open` audit details do not include `run_as` yet.

## Requirements Covered
- REQ-18

## Token Usage
15 requests, 925474 input tokens (858513 cached), 8337 output tokens, $0.4225
