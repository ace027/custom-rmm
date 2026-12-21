# Plan 17-01 Summary: Shell rejection reason and hardware-key list and removal

## Result
**Status**: Partial
**Wave**: 1
**Agent**: engineering-backend-architect
**Completed**: 2026-12-21

## Agent Selection Rationale

| Candidate | Semantic | Heuristic | Memory | Total | Source |
|-----------|----------|-----------|--------|-------|--------|
| engineering-backend-architect | — | 13 | 2.68 | 15.68 | mandatory |
| engineering-senior-developer | — | 21 | 2.03 | 23.03 | heuristic |
| testing-api-tester | — | 17 | 4.5 | 21.5 | heuristic |

- **Task type detected**: implementation
- **Confidence**: LOW
- **Adapter**: claude-code
- **Model tier**: sonnet

## Completed Tasks
- [x] Task 1: Migration and DB functions (done)
- [ ] Task 2: Rejection reason reaches the browser (partial)
- [x] Task 3: Key list and removal endpoints (done)

## Files Modified
- `crates/rmm-api/src/lib.rs`
- `crates/rmm-api/src/relay.rs`
- `crates/rmm-api/src/shell.rs`
- `crates/rmm-api/src/technicians.rs`
- `crates/rmm-api/tests/shell.rs`
- `crates/rmm-api/tests/technicians.rs`
- `crates/rmm-db/migrations/0017_shell_run_as.sql`
- `crates/rmm-db/src/shell.rs`
- `crates/rmm-db/tests/shell.rs`
- `docs/openapi.json`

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
- list_credentials_for_tech includes revoked keys, because the response carries revoked_at.
- A refusal code that is not one of unknown_tech, expired, bad_signature, wrong_agent or busy goes out as reason "other", with the raw code in the message. Real agent codes such as spawn_failed or binding therefore show as "other".
- The relay does not tell the agent to Close on a refusal, and the recording is still created and finished (empty).

## Issues Encountered
- The result handler is crates/rmm-server/src/results.rs, which ingest.rs mounts via #[path]. It is not in files_modified. Its process_one drops a ShellOpen result as unknown_cmd (Term), because open_session never inserts an action_run.
- Nothing links a result's cmd_id to a session. The cmd_id is only in the shell.open audit details.
- The "technician-list republish after registration" does not exist in the code. The techlist is an offline-signed draft endpoint only, so DELETE does not republish anything.

## Escalations
| # | Severity | Type | Decision | Status | Resolution |
|---|----------|------|----------|--------|------------|
| 1 | blocker | out-of-scope file and design decision | The ActionResult-to-session link needs an owner decision and a file outside the list. Either approve edits to crates/rmm-server/src/results.rs, or another way to deliver the refusal. The linking option I would pick is to store the ShellOpen cmd_id on tenant.shell_session in 0017. That means adding an open_cmd_id bytea column set in open_session, and in results.rs process_one, before the unknown_cmd branch, finding the session by cmd_id. For a failed or rejected result whose precheck stage detail is {"status":"rejected","reason":code}, it would call update_shell_status(grant_id, ['pending','opening'], 'rejected', Some(code)) and ack. The relay half is ready and needs no change. | pending | INVALID: type "out-of-scope file and design decision" is not one of architecture, dependency, scope, schema, api, deletion, infrastructure, quality |

- #1 context: Only the signed agent result carries the agent's refusal reason. results.rs is the only place the server receives it.

## Handoff Context
- **Key outputs**: crates/rmm-api/src/lib.rs; crates/rmm-api/src/relay.rs; crates/rmm-api/src/shell.rs; crates/rmm-api/src/technicians.rs; crates/rmm-api/tests/shell.rs; crates/rmm-api/tests/technicians.rs; crates/rmm-db/migrations/0017_shell_run_as.sql; crates/rmm-db/src/shell.rs; crates/rmm-db/tests/shell.rs; docs/openapi.json
- **Decisions made**: list_credentials_for_tech includes revoked keys, because the response carries revoked_at.; A refusal code that is not one of unknown_tech, expired, bad_signature, wrong_agent or busy goes out as reason "other", with the raw code in the message. Real agent codes such as spawn_failed or binding therefore show as "other".; The relay does not tell the agent to Close on a refusal, and the recording is still created and finished (empty).
- **Open questions**: (none)
- **Conventions established**: Wave 2 can use the run_as column. Callers pass "system" for now; the grant field and the audit and recording-header wiring are not done.; NewShellSession now requires run_as.; Technician credential routes use Scope::Clients(vec![]) and the caller's claims.tech_id().

## Requirements Covered
- REQ-18

## Token Usage
23 requests, 1695022 input tokens (1605700 cached), 18392 output tokens, $0.7283
