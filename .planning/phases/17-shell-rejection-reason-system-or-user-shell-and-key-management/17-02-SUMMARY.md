# Plan 17-02 Summary: Shell as SYSTEM or the signed-in Windows user

## Result
**Status**: BLOCKED
**Wave**: 2
**Agent**: engineering-security-engineer
**Completed**: 2026-12-21
**Failure Class**: BLOCKER — Required edits fall outside `files_modified` (`xtask/src/action_fixtures.rs`, `crates/rmm-agent-core/tests/shell_session.rs`) and inside `files_forbidden` (`crates/rmm-api/src/relay.rs`).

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
- [ ] Task 1: Grant field, API, audit and recording (skipped)
- [ ] Task 2: Agent honours run_as (skipped)
- [ ] Task 3: Windows user-session spawn (skipped)

## Files Modified
(none)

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
- Proposed edit, `/home/user/custom-rmm/xtask/src/action_fixtures.rs:397`: add `run_as: None` to the `ShellGrant` literal. Fixture bytes should not change.
- Proposed edit, `/home/user/custom-rmm/crates/rmm-agent-core/tests/shell_session.rs`: add `run_as: None` to the literal at line 192, and a fourth ignored closure argument in `factory` at line 160.
- Proposed edit, `/home/user/custom-rmm/crates/rmm-api/src/relay.rs:209`: pass `&row.run_as` to `Recorder::create`. The row type already has the field from 17-01. No other relay change is needed.

## Issues Encountered
- `cargo clippy --workspace --all-targets`, `cargo test -p rmm-agent-core` and `cargo run -p xtask -- openapi --check` cannot compile once the required field exists, unless the first two files are edited.
- Leaving `relay.rs` untouched would mean recordings do not carry `run_as`, which fails a success criterion.
- No DATABASE_URL was found in this environment. The plan only compiles the rmm-api tests (`--no-run`), so the new store and audit assertions will need a run against a database.
- The Windows user-shell path can only be type-checked and linted from this Linux host. Opening a real shell as the console user needs a test on a Windows machine with the agent running as SYSTEM.
- Blocked: Required edits fall outside `files_modified` (`xtask/src/action_fixtures.rs`, `crates/rmm-agent-core/tests/shell_session.rs`) and inside `files_forbidden` (`crates/rmm-api/src/relay.rs`).
- BLOCKER: Required edits fall outside `files_modified` (`xtask/src/action_fixtures.rs`, `crates/rmm-agent-core/tests/shell_session.rs`) and inside `files_forbidden` (`crates/rmm-api/src/relay.rs`).

## Escalations
| # | Severity | Type | Decision | Status | Resolution |
|---|----------|------|----------|--------|------------|
| 1 | blocker | out-of-scope files | Allow edits to `xtask/src/action_fixtures.rs` and `crates/rmm-agent-core/tests/shell_session.rs`, limited to `run_as: None` in each `ShellGrant` literal and one extra ignored closure argument in the test factory. | pending | INVALID: type "out-of-scope files" is not one of architecture, dependency, scope, schema, api, deletion, infrastructure, quality |
| 2 | blocker | forbidden file | Either allow a one-argument change at `crates/rmm-api/src/relay.rs:209` to pass `&row.run_as` to `Recorder::create`, or drop `run_as` from the recording header in this plan. I recommend allowing the change, because the header is part of the audit evidence for which account a shell ran as. | pending | INVALID: type "forbidden file" is not one of architecture, dependency, scope, schema, api, deletion, infrastructure, quality |
| 3 | blocker | api | Resolve: Required edits fall outside `files_modified` (`xtask/src/action_fixtures.rs`, `crates/rmm-agent-core/tests/shell_session.rs`) and inside `files_forbidden` (`crates/rmm-api/src/relay.rs`). | pending |  |

- #1 context: The plan requires a new public field on `ShellGrant` and a `run_as` parameter on the spawn path. Rust struct literals must name every field, so both files stop compiling, and the plan's own verification commands build them.
- #2 context: `Recorder::create` writes the header, and `relay.rs` is its only production caller. It currently receives no `run_as` or session row, so `recording.rs` cannot get the value by itself.
- #3 context: The agent returned blocked; a BLOCKER is not auto-fixed.

## Handoff Context
- **Key outputs**: (none)
- **Decisions made**: Proposed edit, `/home/user/custom-rmm/xtask/src/action_fixtures.rs:397`: add `run_as: None` to the `ShellGrant` literal. Fixture bytes should not change.; Proposed edit, `/home/user/custom-rmm/crates/rmm-agent-core/tests/shell_session.rs`: add `run_as: None` to the literal at line 192, and a fourth ignored closure argument in `factory` at line 160.; Proposed edit, `/home/user/custom-rmm/crates/rmm-api/src/relay.rs:209`: pass `&row.run_as` to `Recorder::create`. The row type already has the field from 17-01. No other relay change is needed.
- **Open questions**: (none)
- **Conventions established**: nothing on disk from this plan. After approval, resume this agent or re-run 17-02 with the three files added to `files_modified` and `relay.rs` removed from `files_forbidden`.

## Requirements Covered
- REQ-18

## Token Usage
5 requests, 360507 input tokens (255144 cached), 5830 output tokens, $0.6944
