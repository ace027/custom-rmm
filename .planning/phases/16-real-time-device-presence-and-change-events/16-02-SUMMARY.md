# Plan 16-02 Summary: Real-time presence from NATS connect and disconnect events

## Result
**Status**: Complete
**Wave**: 2
**Agent**: engineering-backend-architect
**Completed**: 2026-12-21

## Agent Selection Rationale

| Candidate | Semantic | Heuristic | Memory | Total | Source |
|-----------|----------|-----------|--------|-------|--------|
| engineering-backend-architect | — | 11 | 2.66 | 13.66 | mandatory |
| engineering-senior-developer | — | 16 | 2.03 | 18.03 | heuristic |
| testing-qa-verification-specialist | — | 14 | 2.91 | 16.91 | heuristic |

- **Task type detected**: implementation
- **Confidence**: LOW
- **Adapter**: claude-code
- **Model tier**: sonnet

## Completed Tasks
- [x] Task 1: DB presence update (done)
- [x] Task 2: authd advisory listener (done)
- [x] Task 3: ingest consumer and docs (done)

## Files Modified
(none)

## Verification Results
7/7 verification commands passed (run by Triad after the agent finished).

## Verification Commands
| Command | Exit Code | Result |
|---------|-----------|--------|
| `cargo fmt --all --check` | 0 | PASS |
| `SQLX_OFFLINE=true cargo clippy --workspace --all-targets --locked -- -D warnings` | 0 | PASS |
| `SQLX_OFFLINE=true cargo test -p rmm-db -p rmm-server --locked --no-run` | 0 | PASS |
| `SQLX_OFFLINE=true cargo test -p rmm-server --locked --bins` | 0 | PASS |
| `SQLX_OFFLINE=true cargo test -p rmm-db --locked --no-run` | 0 | PASS |
| `SQLX_OFFLINE=true cargo test -p rmm-server --locked --bins authd` | 0 | PASS |
| `SQLX_OFFLINE=true cargo test -p rmm-server --locked --no-run` | 0 | PASS |

## Key Decisions
- The agent's identity comes only from server-assigned advisory fields (`client.user`, `client.name_tag`), never from `client.name`, which the client chooses itself and could use to spoof another agent.

## Issues Encountered
- The DB integration tests (rmm-db tests/presence.rs, and the rmm-server presence DB test) were compiled but not run, because they need Postgres with TimescaleDB.

## Escalations
(none)

## Handoff Context
- **Key outputs**: (none)
- **Decisions made**: The agent's identity comes only from server-assigned advisory fields (`client.user`, `client.name_tag`), never from `client.name`, which the client chooses itself and could use to spoof another agent.
- **Open questions**: (none)
- **Conventions established**: Internal subject `rmm.internal.presence` carries `{"agent_id": uuid, "online": bool, "at": RFC3339}`. `rmm_db::offline` re-exports `DateTime` and `Utc`.

## Requirements Covered
- REQ-17

## Token Usage
13 requests, 632334 input tokens (571289 cached), 5309 output tokens, $0.5256
