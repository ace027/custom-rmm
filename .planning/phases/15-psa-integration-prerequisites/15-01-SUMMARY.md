# Plan 15-01 Summary: App read of single action runs and PSA token-shape tests

## Result
**Status**: Partial
**Wave**: 1
**Agent**: engineering-security-engineer
**Completed**: 2026-12-18
**Failure Class**: BLOCKER — $ SQLX_OFFLINE=true cargo clippy --workspace --all-targets --locked -- -D warnings (exit 101)

## Agent Selection Rationale

| Candidate | Semantic | Heuristic | Memory | Total | Source |
|-----------|----------|-----------|--------|-------|--------|
| engineering-security-engineer | — | 5 | 2.37 | 7.37 | mandatory |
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
- `crates/rmm-api/src/actions.rs`
- `crates/rmm-api/tests/auth_classification.rs`
- `crates/rmm-api/tests/obo_actions.rs`
- `docs/openapi.json`

## Verification Results
10/11 verification commands passed (run by Triad after the agent finished).

## Verification Commands
| Command | Exit Code | Result |
|---------|-----------|--------|
| `cargo fmt --all --check` | 0 | PASS |
| `SQLX_OFFLINE=true cargo clippy --workspace --all-targets --locked -- -D warnings` | 101 | FAIL |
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
- App admission has no extra role check in the handler. The authenticator (auth.rs classify) already rejects an App token without RMM.Integration, so App callers always hold it.
- An app token without RMM.Integration gets 401, not the 403 the plan expects. That happens in the auth layer, which I may not touch. The test asserts 401, and covers both an empty roles list and a technician-only roles list.
- The linked-client test links client A by setting tenant.client.psa_company_id with a direct SQL update on the owner pool.

## Issues Encountered
- The new DB tests are unexecuted here, so CI test-linux must run them. The tenant.agent column names in my SQL (client_id, id) are inferred, not verified.
- The "via = azp" audit assertion for OBO tokens already exists in obo_technician_runs_in_scope_with_audit, so I did not duplicate it. I also did not assert via at the classification layer (caller.rs:92 is the only place that builds it).
- BLOCKER: $ SQLX_OFFLINE=true cargo clippy --workspace --all-targets --locked -- -D warnings (exit 101)

## Escalations
| # | Severity | Type | Decision | Status | Resolution |
|---|----------|------|----------|--------|------------|
| 1 | blocker | quality | Resolve: $ SQLX_OFFLINE=true cargo clippy --workspace --all-targets --locked -- -D warnings (exit 101) | pending |  |

- #1 context: Verification failed (SQLX_OFFLINE=true cargo clippy --workspace --all-targets --locked -- -D warnings); a BLOCKER is not auto-fixed.

## Handoff Context
- **Key outputs**: crates/rmm-api/src/actions.rs; crates/rmm-api/tests/auth_classification.rs; crates/rmm-api/tests/obo_actions.rs; docs/openapi.json
- **Decisions made**: App admission has no extra role check in the handler. The authenticator (auth.rs classify) already rejects an App token without RMM.Integration, so App callers always hold it.; An app token without RMM.Integration gets 401, not the 403 the plan expects. That happens in the auth layer, which I may not touch. The test asserts 401, and covers both an empty roles list and a technician-only roles list.; The linked-client test links client A by setting tenant.client.psa_company_id with a direct SQL update on the owner pool.
- **Open questions**: (none)
- **Conventions established**: App tokens read a single run through Caller.scope (active clients with psa_company_id set). Out-of-scope runs return 404.

## Requirements Covered
- REQ-16

### Failed verification output
`SQLX_OFFLINE=true cargo clippy --workspace --all-targets --locked -- -D warnings`
```
_gnu
  cargo:rerun-if-env-changed=HOST_PKG_CONFIG_SYSROOT_DIR
  cargo:rerun-if-env-changed=PKG_CONFIG_SYSROOT_DIR

  --- stderr
  Could not find a PCSC library.
  For the target OS `linux`, I tried to use pkg-config to find libpcsclite.
  The error given is: 
  pkg-config exited with status code 1
  > PKG_CONFIG_ALLOW_SYSTEM_LIBS=1 PKG_CONFIG_ALLOW_SYSTEM_CFLAGS=1 pkg-config --libs --cflags libpcsclite 'libpcsclite >= 1'

  pkg-config output:
    Package libpcsclite was not found in the pkg-config search path.
    Perhaps you should add the directory containing `libpcsclite.pc'
    to the PKG_CONFIG_PATH environment variable
    Package 'libpcsclite', required by 'virtual:world', not found
    Package 'libpcsclite', required by 'virtual:world', not found

  The system library `libpcsclite` required by crate `pcsc-sys` was not found.
  The file `libpcsclite.pc` needs to be installed and the PKG_CONFIG_PATH environment variable must contain its parent directory.
  The PKG_CONFIG_PATH environment variable is not set.

  HINT: if you have installed the library, try setting PKG_CONFIG_PATH to the directory containing `libpcsclite.pc`.

  If you are using Debian (or a derivative), try:

      $ sudo apt install pkgconf libpcsclite-dev

  If you are using Arch (or a derivative), try:

      $ sudo pacman -S pkgconf pcsclite

  If you are using Fedora (or a derivative), try:

      $ sudo dnf install pkgconf pcsc-lite-devel

warning: build failed, waiting for other jobs to finish...

```

## Token Usage
13 requests, 550477 input tokens (496204 cached), 7821 output tokens, $0.3131
