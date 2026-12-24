# Plan 03-02 Summary: Integration client/site routes, offboard and disabled-client blocks

## Result
**Status**: Complete
**Wave**: 2
**Agent**: engineering-backend-architect
**Completed**: 2026-12-17

## Agent Selection Rationale

| Candidate | Semantic | Heuristic | Memory | Total | Source |
|-----------|----------|-----------|--------|-------|--------|
| engineering-backend-architect | — | 8 | 1.64 | 9.64 | mandatory |
| testing-qa-verification-specialist | — | 16 | 2.13 | 18.13 | heuristic |
| engineering-senior-developer | — | 16 | 1.88 | 17.88 | heuristic |

- **Task type detected**: implementation
- **Confidence**: LOW
- **Adapter**: claude-code
- **Model tier**: sonnet

## Completed Tasks
- [x] Task 1: Integration routes (done)
- [x] Task 2: Disabled-client blocks and linked-client scope (done)
- [x] Task 3: HTTP tests and OpenAPI (done)

## Files Modified
- `crates/rmm-api/tests/shell.rs`

## Verification Results
6/6 verification commands passed (run by Triad after the agent finished).

## Verification Commands
| Command | Exit Code | Result |
|---------|-----------|--------|
| `bash -c 'DATABASE_URL="postgres://rmm:$(sed -n s/^RMM_PG_PASSWORD=//p deploy/.env)@localhost:5432/rmm" cargo test -p rmm-api'` | 0 | PASS |
| `cargo clippy -p rmm-api --all-targets -- -D warnings` | 0 | PASS |
| `cargo run -q -p xtask -- openapi --check` | 0 | PASS |
| `cargo build -p rmm-api -p rmm-server` | 0 | PASS |
| `bash -c 'DATABASE_URL="postgres://rmm:$(sed -n s/^RMM_PG_PASSWORD=//p deploy/.env)@localhost:5432/rmm" cargo test -p rmm-api --test caller_scope --test enroll --test actions'` | 0 | PASS |
| `bash -c 'DATABASE_URL="postgres://rmm:$(sed -n s/^RMM_PG_PASSWORD=//p deploy/.env)@localhost:5432/rmm" cargo test -p rmm-api --test integration_clients'` | 0 | PASS |

## Key Decisions
- A new client id is `Uuid::new_v4()`, generated after the Service-scoped lookup finds no existing client.
- Offboard returns 200 with `{client_id, revoked_agents}`. If the kick publish fails it returns 503 after the status change is committed.
- An unchanged upsert writes no audit row.

## Issues Encountered
- The earlier `shell.rs` run failed because `caller_extractor_resolves_scope_from_bearer` expected `clients:1` for the app token. The fix was to seed `psa_company_id` on `ctx.client` in that test, which is the only change the plan allows in `shell.rs`.

## Escalations
(none)

## Handoff Context
- **Key outputs**: crates/rmm-api/tests/shell.rs
- **Decisions made**: A new client id is `Uuid::new_v4()`, generated after the Service-scoped lookup finds no existing client.; Offboard returns 200 with `{client_id, revoked_agents}`. If the kick publish fails it returns 503 after the status change is committed.; An unchanged upsert writes no audit row.
- **Open questions**: (none)
- **Conventions established**: Integration callers only see clients with `psa_company_id` set. Any other test that seeds a client for an app token needs it set.; 03-02-SUMMARY.md is not written (Triad does that).

## Requirements Covered
- REQ-03

## Token Usage
10 requests, 537442 input tokens (482147 cached), 3347 output tokens, $0.2681
