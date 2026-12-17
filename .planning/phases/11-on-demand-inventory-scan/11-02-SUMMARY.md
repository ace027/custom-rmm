# Plan 11-02 Summary: inventory-scan endpoint

## Result
**Status**: Failed
**Wave**: 1
**Agent**: engineering-backend-architect
**Completed**: 2026-12-17
**Failure Class**: BLOCKER — $ bash -c 'SQLX_OFFLINE=true DATABASE_URL="postgres://rmm:$(sed -n s/^RMM_PG_PASSWORD=//p deploy/.env)@localhost:5432/rmm" cargo test -p rmm-api' (exit 101)

## Agent Selection Rationale

| Candidate | Semantic | Heuristic | Memory | Total | Source |
|-----------|----------|-----------|--------|-------|--------|
| engineering-backend-architect | — | 8 | 2.45 | 10.45 | mandatory |
| testing-qa-verification-specialist | — | 17 | 2.64 | 19.64 | heuristic |
| engineering-senior-developer | — | 16 | 1.96 | 17.96 | heuristic |

- **Task type detected**: implementation
- **Confidence**: LOW
- **Adapter**: claude-code
- **Model tier**: sonnet

## Completed Tasks
- [x] Task 1: Endpoint (done)
- [x] Task 2: HTTP tests and OpenAPI (done)

## Files Modified
- `crates/rmm-api/src/actions.rs`
- `crates/rmm-api/src/lib.rs`
- `crates/rmm-api/src/scan.rs`
- `crates/rmm-api/tests/scan.rs`
- `docs/openapi.json`

## Verification Results
4/5 verification commands passed (run by Triad after the agent finished).

## Verification Commands
| Command | Exit Code | Result |
|---------|-----------|--------|
| `bash -c 'SQLX_OFFLINE=true DATABASE_URL="postgres://rmm:$(sed -n s/^RMM_PG_PASSWORD=//p deploy/.env)@localhost:5432/rmm" cargo test -p rmm-api'` | 101 | FAIL |
| `cargo clippy -p rmm-api --all-targets -- -D warnings` | 0 | PASS |
| `cargo run -q -p xtask -- openapi --check` | 0 | PASS |
| `cargo build -p rmm-api -p rmm-server` | 0 | PASS |
| `bash -c 'SQLX_OFFLINE=true DATABASE_URL="postgres://rmm:$(sed -n s/^RMM_PG_PASSWORD=//p deploy/.env)@localhost:5432/rmm" cargo test -p rmm-api --test scan'` | 0 | PASS |

## Key Decisions
- The limiter slot is claimed only after the 404/409 checks pass, and released if publish or commit fails. Failed attempts do not use up the device's 60 s window.
- `policy_hash` is 32 zero bytes, as in admin.rs. A Collect command has no definition or capability ceiling, and nothing in the repo reads that field outside issue_command.
- The signed bytes are not visible over HTTP, so the test calls the public `issue_scan` directly (the same approach as `tests/actions.rs`). It decodes the envelope and asserts the body is Collect{inventory}, the target agent and client, the cmd_id and the 600 s expiry.
- If the agent is superseded between lookup and publish, the command sits unconsumed on its subject and expires after 600 s. I added no extra handling for this.

## Issues Encountered
- `cargo fmt -p rmm-api` reformatted webhooks.rs and tests/webhooks.rs. I reverted both with `git checkout`, so they are unchanged.
- BLOCKER: $ bash -c 'SQLX_OFFLINE=true DATABASE_URL="postgres://rmm:$(sed -n s/^RMM_PG_PASSWORD=//p deploy/.env)@localhost:5432/rmm" cargo test -p rmm-api' (exit 101)

## Escalations
| # | Severity | Type | Decision | Status | Resolution |
|---|----------|------|----------|--------|------------|
| 1 | blocker | api | Resolve: $ bash -c 'SQLX_OFFLINE=true DATABASE_URL="postgres://rmm:$(sed -n s/^RMM_PG_PASSWORD=//p deploy/.env)@localhost:5432/rmm" cargo test -p rmm-api' (exit 101) | approved | Auto-run: failure was devices::filters_narrow_the_list (unrelated to 11-02), intermittent under full-suite load with the disk at 97%; disk freed, test passes 3/3 alone; retrying the build once. |

- #1 context: Verification failed (bash -c 'SQLX_OFFLINE=true DATABASE_URL="postgres://rmm:$(sed -n s/^RMM_PG_PASSWORD=//p deploy/.env)@localhost:5432/rmm" cargo test -p rmm-api'); a BLOCKER is not auto-fixed.

## Handoff Context
- **Key outputs**: crates/rmm-api/src/actions.rs; crates/rmm-api/src/lib.rs; crates/rmm-api/src/scan.rs; crates/rmm-api/tests/scan.rs; docs/openapi.json
- **Decisions made**: The limiter slot is claimed only after the 404/409 checks pass, and released if publish or commit fails. Failed attempts do not use up the device's 60 s window.; `policy_hash` is 32 zero bytes, as in admin.rs. A Collect command has no definition or capability ceiling, and nothing in the repo reads that field outside issue_command.; The signed bytes are not visible over HTTP, so the test calls the public `issue_scan` directly (the same approach as `tests/actions.rs`). It decodes the envelope and asserts the body is Collect{inventory}, the target agent and client, the cmd_id and the 600 s expiry.; If the agent is superseded between lookup and publish, the command sits unconsumed on its subject and expires after 600 s. I added no extra handling for this.
- **Open questions**: (none)
- **Conventions established**: `ActorInfo`, `IssueResponse` and `issue_scan` are public in rmm-api, for the 11-03 e2e or runbook. The scan response is `202 {cmd_id}`.; The limiter is in-process, so each API replica enforces its own 60 s window.

## Requirements Covered
- REQ-12

## Error Details
Verification failed: bash -c 'SQLX_OFFLINE=true DATABASE_URL="postgres://rmm:$(sed -n s/^RMM_PG_PASSWORD=//p deploy/.env)@localhost:5432/rmm" cargo test -p rmm-api'

### Failed verification output
`bash -c 'SQLX_OFFLINE=true DATABASE_URL="postgres://rmm:$(sed -n s/^RMM_PG_PASSWORD=//p deploy/.env)@localhost:5432/rmm" cargo test -p rmm-api'`
```
s_never_service ... ok
test technician_sees_only_assigned_clients ... ok
test technician_without_assignments_sees_nothing ... ok

test result: ok. 5 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 1.63s

     Running tests/catalog.rs (target/debug/deps/catalog-62bebe3484cbd3de)

running 2 tests
test lists_for_all_roles_without_signable_material ... ok
test filters_and_rejects ... ok

test result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.74s

     Running tests/devices.rs (target/debug/deps/devices-a6b60440ba43c8ac)

running 9 tests
test auth_is_enforced ... ok
test admin_lists_everything ... ok
test detail_returns_inventory_and_agent ... ok
test bad_limits_and_cursors_are_rejected ... ok
test filters_narrow_the_list ... FAILED
test integration_sees_linked_clients_only ... ok
test paging_visits_every_row_once ... ok
test since_seq_resumes_after_a_change ... ok
test technician_is_confined_to_assigned_clients ... ok

failures:

---- filters_narrow_the_list stdout ----

thread 'filters_narrow_the_list' (7067) panicked at crates/rmm-api/tests/devices.rs:309:5:
assertion `left == right` failed
  left: []
 right: [94de4e6d-318c-4c59-be29-ced4ce48a253]
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace


failures:
    filters_narrow_the_list

test result: FAILED. 8 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 2.78s

error: test failed, to rerun pass `-p rmm-api --test devices`

```

## Token Usage
17 requests, 1156798 input tokens (1078504 cached), 17562 output tokens, $0.5870
