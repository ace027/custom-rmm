# Plan 02-02 Summary: Shell role gate and RLS-backed scoping tests

## Result
**Status**: Complete
**Wave**: 2
**Agent**: engineering-security-engineer
**Completed**: 2026-12-17

## Agent Selection Rationale

| Candidate | Semantic | Heuristic | Memory | Total | Source |
|-----------|----------|-----------|--------|-------|--------|
| engineering-security-engineer | — | 8 | 1.86 | 9.86 | mandatory |
| testing-qa-verification-specialist | — | 16 | 2.04 | 18.04 | heuristic |
| engineering-senior-developer | — | 16 | 1.88 | 17.88 | heuristic |

- **Task type detected**: implementation
- **Confidence**: LOW
- **Adapter**: claude-code
- **Model tier**: sonnet

## Completed Tasks
- [x] Task 1: Gate shell grant/open on Technician (done)
- [x] Task 2: RLS-backed caller scope tests (done)

## Files Modified
- `crates/rmm-api/src/shell.rs`
- `crates/rmm-api/tests/caller_scope.rs`
- `crates/rmm-api/tests/shell.rs`

## Verification Results
4/4 verification commands passed (run by Triad after the agent finished).

## Verification Commands
| Command | Exit Code | Result |
|---------|-----------|--------|
| `bash -c 'DATABASE_URL="postgres://rmm:$(sed -n s/^RMM_PG_PASSWORD=//p deploy/.env)@localhost:5432/rmm" cargo test -p rmm-api --test shell --test caller_scope --test technicians'` | 0 | PASS |
| `cargo clippy -p rmm-api --all-targets -- -D warnings` | 0 | PASS |
| `bash -c 'DATABASE_URL="postgres://rmm:$(sed -n s/^RMM_PG_PASSWORD=//p deploy/.env)@localhost:5432/rmm" cargo test -p rmm-api --test shell'` | 0 | PASS |
| `bash -c 'DATABASE_URL="postgres://rmm:$(sed -n s/^RMM_PG_PASSWORD=//p deploy/.env)@localhost:5432/rmm" cargo test -p rmm-api --test caller_scope'` | 0 | PASS |

## Key Decisions
- I changed the existing recording-download test's technician token to carry RMM.Technician. It still gets 403 there, because that route is Admin-only.
- I added the app-token allowlist to the shared `dev_auth()` rather than building a second authenticator.
- Besides the plan's role-less and dev app token cases, the new test also covers an Integration-role user token.

## Issues Encountered
(none)

## Escalations
(none)

## Handoff Context
- **Key outputs**: crates/rmm-api/src/shell.rs; crates/rmm-api/tests/caller_scope.rs; crates/rmm-api/tests/shell.rs
- **Decisions made**: I changed the existing recording-download test's technician token to carry RMM.Technician. It still gets 403 there, because that route is Admin-only.; I added the app-token allowlist to the shared `dev_auth()` rather than building a second authenticator.; Besides the plan's role-less and dev app token cases, the new test also covers an Integration-role user token.
- **Open questions**: (none)
- **Conventions established**: Shell handlers pass the verified `Claims` to `issue_grant` and `open_session` unchanged. Their signatures are the same.; `cargo fmt -p rmm-api` ran, so some lines in already-tracked files may have been reflowed.

## Requirements Covered
- REQ-02

## Token Usage
10 requests, 576962 input tokens (510639 cached), 8905 output tokens, $0.3570
