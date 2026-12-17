# Plan 03-02 Summary: Integration client/site routes, offboard and disabled-client blocks

## Result
**Status**: Partial
**Wave**: 2
**Agent**: engineering-backend-architect
**Completed**: 2026-12-17
**Failure Class**: BLOCKER — $ bash -c 'DATABASE_URL="postgres://rmm:$(sed -n s/^RMM_PG_PASSWORD=//p deploy/.env)@localhost:5432/rmm" cargo test -p rmm-api' (exit 101)

## Agent Selection Rationale

| Candidate | Semantic | Heuristic | Memory | Total | Source |
|-----------|----------|-----------|--------|-------|--------|
| engineering-backend-architect | — | 8 | 1.47 | 9.47 | mandatory |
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
- `crates/rmm-api/src/actions.rs`
- `crates/rmm-api/src/admin.rs`
- `crates/rmm-api/src/caller.rs`
- `crates/rmm-api/src/integration.rs`
- `crates/rmm-api/src/lib.rs`
- `crates/rmm-api/tests/caller_scope.rs`
- `crates/rmm-api/tests/integration_clients.rs`
- `docs/openapi.json`

## Verification Results
5/6 verification commands passed (run by Triad after the agent finished).

## Verification Commands
| Command | Exit Code | Result |
|---------|-----------|--------|
| `bash -c 'DATABASE_URL="postgres://rmm:$(sed -n s/^RMM_PG_PASSWORD=//p deploy/.env)@localhost:5432/rmm" cargo test -p rmm-api'` | 101 | FAIL |
| `cargo clippy -p rmm-api --all-targets -- -D warnings` | 0 | PASS |
| `cargo run -q -p xtask -- openapi --check` | 0 | PASS |
| `cargo build -p rmm-api -p rmm-server` | 0 | PASS |
| `bash -c 'DATABASE_URL="postgres://rmm:$(sed -n s/^RMM_PG_PASSWORD=//p deploy/.env)@localhost:5432/rmm" cargo test -p rmm-api --test caller_scope --test enroll --test actions'` | 0 | PASS |
| `bash -c 'DATABASE_URL="postgres://rmm:$(sed -n s/^RMM_PG_PASSWORD=//p deploy/.env)@localhost:5432/rmm" cargo test -p rmm-api --test integration_clients'` | 0 | PASS |

## Key Decisions
- Every offboard call writes a `client.offboard` audit row, including a repeat that revokes nothing. Upserts audit only changes, not Unchanged results.
- Offboard returns 200 with {client_id, revoked_agents}. If the kick cannot be published it returns 503 with the status already committed, as admin revoke does.
- The disabled-client check in issue_command runs after the agent lookup and before the "agent is not active" check.

## Issues Encountered
- tests/shell.rs `caller_extractor_resolves_scope_from_bearer` fails. It expects the Integration scope to be "clients:1", but its seeded client "Acme" has no psa_company_id, so the new rule gives "clients:0".
- Blocked: tests/shell.rs is not in files_modified.
- BLOCKER: $ bash -c 'DATABASE_URL="postgres://rmm:$(sed -n s/^RMM_PG_PASSWORD=//p deploy/.env)@localhost:5432/rmm" cargo test -p rmm-api' (exit 101)

## Escalations
| # | Severity | Type | Decision | Status | Resolution |
|---|----------|------|----------|--------|------------|
| 1 | warning | out-of-scope-file | Approve a one-line edit to crates/rmm-api/tests/shell.rs, or approve a different fix. | approved | Auto-run (planning fix): tests/shell.rs added to 03-02 files_modified, limited to seeding psa_company_id on the Acme client. |
| 2 | blocker | api | Resolve: $ bash -c 'DATABASE_URL="postgres://rmm:$(sed -n s/^RMM_PG_PASSWORD=//p deploy/.env)@localhost:5432/rmm" cargo test -p rmm-api' (exit 101) | approved | Caused by #1; resolved by widening the plan's write list. |

- #1 context: The planned narrowing of Integration scope to linked clients breaks `caller_extractor_resolves_scope_from_bearer` in tests/shell.rs. The fix is to set psa_company_id on the "Acme" client the test seeds, for example `update tenant.client set psa_company_id = 'psa-acme' where id = <ctx.client>`, right after setup. Triad's full `cargo test -p rmm-api` run fails until this is done.
- #2 context: Verification failed (bash -c 'DATABASE_URL="postgres://rmm:$(sed -n s/^RMM_PG_PASSWORD=//p deploy/.env)@localhost:5432/rmm" cargo test -p rmm-api'); a BLOCKER is not auto-fixed.

## Handoff Context
- **Key outputs**: crates/rmm-api/src/actions.rs; crates/rmm-api/src/admin.rs; crates/rmm-api/src/caller.rs; crates/rmm-api/src/integration.rs; crates/rmm-api/src/lib.rs; crates/rmm-api/tests/caller_scope.rs; crates/rmm-api/tests/integration_clients.rs; docs/openapi.json
- **Decisions made**: Every offboard call writes a `client.offboard` audit row, including a repeat that revokes nothing. Upserts audit only changes, not Unchanged results.; Offboard returns 200 with {client_id, revoked_agents}. If the kick cannot be published it returns 503 with the status already committed, as admin revoke does.; The disabled-client check in issue_command runs after the agent lookup and before the "agent is not active" check.
- **Open questions**: (none)
- **Conventions established**: Integration callers now see only clients with psa_company_id set. Any new test that expects an Integration scope needs a linked client.; A concurrent first PUT of the same new psa id can lose the race and return 500. A retry succeeds. The code carries a shortcut comment.

## Requirements Covered
- REQ-03

### Failed verification output
`bash -c 'DATABASE_URL="postgres://rmm:$(sed -n s/^RMM_PG_PASSWORD=//p deploy/.env)@localhost:5432/rmm" cargo test -p rmm-api'`
```
d in 0.04s

     Running tests/shell.rs (target/debug/deps/shell-1d73782a195fa7df)

running 17 tests
test caller_extractor_resolves_scope_from_bearer ... FAILED
test expired_grant_is_410 ... ok
test grant_limits_and_challenge ... ok
test invalid_assertion_is_400_and_publishes_nothing ... ok
test legacy_plaintext_recording_still_downloads ... ok
test only_technicians_and_admins_may_grant_or_open ... ok
test recorder_limit_and_no_key ... ok
test open_twice_is_409 ... ok
test out_of_scope_technician_gets_403 ... ok
test relay_closes_at_the_recording_limit ... ok
test relay_closes_without_a_recording_key ... ok
test recording_download_is_admin_only_and_hash_checked ... ok
test revoked_credential_cannot_open ... ok
test several_credentials_need_an_explicit_choice ... ok
test someone_elses_grant_is_404 ... ok
test unassigned_technician_cannot_open ... ok
test valid_open_publishes_one_shell_open_with_the_stored_grant ... ok

failures:

---- caller_extractor_resolves_scope_from_bearer stdout ----

thread 'caller_extractor_resolves_scope_from_bearer' (5643) panicked at crates/rmm-api/tests/shell.rs:945:5:
assertion `left == right` failed
  left: (200, "clients:0")
 right: (200, "clients:1")
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace


failures:
    caller_extractor_resolves_scope_from_bearer

test result: FAILED. 16 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 3.16s

error: test failed, to rerun pass `-p rmm-api --test shell`

```

## Token Usage
17 requests, 1191491 input tokens (1108555 cached), 20656 output tokens, $0.6356
