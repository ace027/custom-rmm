# Plan 17-02 Summary: Shell as SYSTEM or the signed-in Windows user

## Result
**Status**: Complete
**Wave**: 2
**Agent**: engineering-security-engineer
**Completed**: 2026-12-21

## Agent Selection Rationale

| Candidate | Semantic | Heuristic | Memory | Total | Source |
|-----------|----------|-----------|--------|-------|--------|
| engineering-security-engineer | — | 8 | 2.43 | 10.43 | mandatory |
| engineering-senior-developer | — | 20 | 2.03 | 22.03 | heuristic |
| testing-api-tester | — | 17 | 4.5 | 21.5 | heuristic |

- **Task type detected**: implementation
- **Confidence**: LOW
- **Adapter**: claude-code
- **Model tier**: sonnet

## Completed Tasks
- [x] Task 1: Grant field, API, audit and recording (done)
- [x] Task 2: Agent honours run_as (done)
- [x] Task 3: Windows user-session spawn (done)

## Files Modified
- `crates/rmm-agent-core/src/shell.rs`
- `crates/rmm-agent-core/src/shell_verify.rs`
- `crates/rmm-agent-core/tests/shell_session.rs`
- `crates/rmm-agent-core/tests/shell_verify.rs`
- `crates/rmm-api/src/lib.rs`
- `crates/rmm-api/src/recording.rs`
- `crates/rmm-api/src/relay.rs`
- `crates/rmm-api/src/shell.rs`
- `crates/rmm-api/tests/shell.rs`
- `crates/rmm-platform/Cargo.toml`
- `crates/rmm-platform/src/lib.rs`
- `crates/rmm-platform/src/pty.rs`
- `crates/rmm-platform/tests/pty.rs`
- `crates/rmm-trust/src/docs.rs`
- `crates/rmm-trust/tests/docs_vectors.rs`
- `docs/openapi.json`
- `docs/spec.md`
- `xtask/src/action_fixtures.rs`

## Verification Results
10/10 verification commands passed (run by Triad after the agent finished).

## Verification Commands
| Command | Exit Code | Result |
|---------|-----------|--------|
| `cargo fmt --all --check` | 0 | PASS |
| `SQLX_OFFLINE=true cargo clippy --workspace --all-targets --locked -- -D warnings` | 0 | PASS |
| `cargo clippy -q -p rmm-platform --target x86_64-pc-windows-msvc --locked -- -D warnings` | 0 | PASS |
| `SQLX_OFFLINE=true cargo test -p rmm-trust -p rmm-agent-core -p rmm-platform --locked` | 0 | PASS |
| `SQLX_OFFLINE=true cargo test -p rmm-api --locked --no-run` | 0 | PASS |
| `SQLX_OFFLINE=true cargo run -q -p xtask -- openapi --check` | 0 | PASS |
| `SQLX_OFFLINE=true cargo test -p rmm-trust --locked` | 0 | PASS |
| `SQLX_OFFLINE=true cargo test -p rmm-agent-core --locked` | 0 | PASS |
| `cargo check -q -p rmm-platform --target x86_64-pc-windows-msvc --locked` | 0 | PASS |
| `SQLX_OFFLINE=true cargo test -p rmm-platform --locked` | 0 | PASS |

## Key Decisions
- Any `WTSQueryUserToken` failure becomes `no_user_session`, as planned. The Windows error text goes to the agent log, so an agent not running as SYSTEM can be told apart there.
- `unsupported` is checked before the grant id is used up. `no_user_session` comes from the spawn, so the technician needs a new grant to retry.
- The user shell gets the user's normal (not elevated) token and their own environment. Nothing from the agent's environment is passed on.
- The ConPTY flags match portable-pty's, so both kinds of shell should behave the same in the browser.
- The `windows` features are in `rmm-platform/Cargo.toml`, as other crates here do. The root `Cargo.toml` and `Cargo.lock` did not change.

## Issues Encountered
- MEDIUM (verification gap): before release, test on Windows with the agent as SYSTEM: open, type, resize, exit code, close, and nobody signed in. The main unknown is whether a console created in the service's session accepts a shell from the user's session.
- LOW (residual risk, no CVSS score): the console host for a user shell runs as the agent (SYSTEM) while the shell attached to it runs as the user. A flaw in the Windows console host would therefore be reachable from that user's session.
- A user connected only by Remote Desktop is not at the console, so the agent answers `no_user_session`. This is in the spec.

## Escalations
(none)

## Handoff Context
- **Key outputs**: crates/rmm-agent-core/src/shell.rs; crates/rmm-agent-core/src/shell_verify.rs; crates/rmm-agent-core/tests/shell_session.rs; crates/rmm-agent-core/tests/shell_verify.rs; crates/rmm-api/src/lib.rs; crates/rmm-api/src/recording.rs; crates/rmm-api/src/relay.rs; crates/rmm-api/src/shell.rs; crates/rmm-api/tests/shell.rs; crates/rmm-platform/Cargo.toml; crates/rmm-platform/src/lib.rs; crates/rmm-platform/src/pty.rs; crates/rmm-platform/tests/pty.rs; crates/rmm-trust/src/docs.rs; crates/rmm-trust/tests/docs_vectors.rs; docs/openapi.json; docs/spec.md; xtask/src/action_fixtures.rs
- **Decisions made**: Any `WTSQueryUserToken` failure becomes `no_user_session`, as planned. The Windows error text goes to the agent log, so an agent not running as SYSTEM can be told apart there.; `unsupported` is checked before the grant id is used up. `no_user_session` comes from the spawn, so the technician needs a new grant to retry.; The user shell gets the user's normal (not elevated) token and their own environment. Nothing from the agent's environment is passed on.; The ConPTY flags match portable-pty's, so both kinds of shell should behave the same in the browser.; The `windows` features are in `rmm-platform/Cargo.toml`, as other crates here do. The root `Cargo.toml` and `Cargo.lock` did not change.
- **Open questions**: (none)
- **Conventions established**: API: `POST /api/v1/agents/{agent_id}/shell` accepts `run_as`: `system` (default) or `user`.; Agents without this change reject `user` grants as `bad_grant`.; `rejection_frame` still reports both new codes as reason `other`, with the raw code in the message. Friendly texts would be a small follow-up in `crates/rmm-api/src/shell.rs`.; `spawn_shell` and `PtyFactory` now take `(kind, run_as, cols, rows)`. `Recorder::create` takes `run_as` after `title`.

## Requirements Covered
- REQ-18

## Token Usage
10 requests, 1335259 input tokens (1153128 cached), 31774 output tokens, $1.7767
