---
phase: 17-shell-rejection-reason-system-or-user-shell-and-key-management
compacted: 2026-12-21
original_summaries: [17-01-SUMMARY.md, 17-02-SUMMARY.md]
requirements_satisfied: [REQ-18]
---

# Phase 17: Shell rejection reason, SYSTEM or user shell, and key management — Compacted Summary

## Deliverables
- 17-01 Shell rejection reason and hardware-key list and removal (Complete): crates/rmm-server/src/results.rs
- 17-02 Shell as SYSTEM or the signed-in Windows user (Complete): crates/rmm-agent-core/src/shell.rs, crates/rmm-agent-core/src/shell_verify.rs, crates/rmm-agent-core/tests/shell_session.rs, crates/rmm-agent-core/tests/shell_verify.rs, crates/rmm-api/src/lib.rs, crates/rmm-api/src/recording.rs, crates/rmm-api/src/relay.rs, crates/rmm-api/src/shell.rs, crates/rmm-api/tests/shell.rs, crates/rmm-platform/Cargo.toml, crates/rmm-platform/src/lib.rs, crates/rmm-platform/src/pty.rs, crates/rmm-platform/tests/pty.rs, crates/rmm-trust/src/docs.rs, crates/rmm-trust/tests/docs_vectors.rs, docs/openapi.json, docs/spec.md, xtask/src/action_fixtures.rs

## Decisions
- 17-01: A single `reject_shell_by_cmd` replaces the plan's lookup plus `update_shell_status`. It also checks `agent_id`, so one agent cannot reject another agent's sess
- 17-01: `rmm_ingest` needed new grants on `tenant.shell_session`, and they sit in migration 0017.
- 17-02: Any `WTSQueryUserToken` failure becomes `no_user_session`, as planned. The Windows error text goes to the agent log, so an agent not running as SYSTEM can be to
- 17-02: `unsupported` is checked before the grant id is used up. `no_user_session` comes from the spawn, so the technician needs a new grant to retry.
- 17-02: The user shell gets the user's normal (not elevated) token and their own environment. Nothing from the agent's environment is passed on.

## Conventions and Open Questions
- 17-01 convention: Plan 17-02 can use `ShellSessionRow.run_as` and `NewShellSession.run_as`
- 17-01 convention: `shell.rs` currently passes "system".
- 17-01 convention: `shell.grant` and `shell.open` audit details do not include `run_as` yet.
- 17-02 convention: API: `POST /api/v1/agents/{agent_id}/shell` accepts `run_as`: `system` (default) or `user`.
- 17-02 convention: Agents without this change reject `user` grants as `bad_grant`.
- 17-02 convention: `rejection_frame` still reports both new codes as reason `other`, with the raw code in the message. Friendly texts would be a small follow-up in `crates/rmm-api

## Files Modified
| File | Change |
|------|--------|
| `crates/rmm-server/src/results.rs` | 17-01: Shell rejection reason and hardware-key list and removal |
| `crates/rmm-agent-core/src/shell.rs` | 17-02: Shell as SYSTEM or the signed-in Windows user |
| `crates/rmm-agent-core/src/shell_verify.rs` | 17-02: Shell as SYSTEM or the signed-in Windows user |
| `crates/rmm-agent-core/tests/shell_session.rs` | 17-02: Shell as SYSTEM or the signed-in Windows user |
| `crates/rmm-agent-core/tests/shell_verify.rs` | 17-02: Shell as SYSTEM or the signed-in Windows user |
| `crates/rmm-api/src/lib.rs` | 17-02: Shell as SYSTEM or the signed-in Windows user |
| `crates/rmm-api/src/recording.rs` | 17-02: Shell as SYSTEM or the signed-in Windows user |
| `crates/rmm-api/src/relay.rs` | 17-02: Shell as SYSTEM or the signed-in Windows user |
| `crates/rmm-api/src/shell.rs` | 17-02: Shell as SYSTEM or the signed-in Windows user |
| `crates/rmm-api/tests/shell.rs` | 17-02: Shell as SYSTEM or the signed-in Windows user |
| `crates/rmm-platform/Cargo.toml` | 17-02: Shell as SYSTEM or the signed-in Windows user |
| `crates/rmm-platform/src/lib.rs` | 17-02: Shell as SYSTEM or the signed-in Windows user |
| `crates/rmm-platform/src/pty.rs` | 17-02: Shell as SYSTEM or the signed-in Windows user |
| `crates/rmm-platform/tests/pty.rs` | 17-02: Shell as SYSTEM or the signed-in Windows user |
| `crates/rmm-trust/src/docs.rs` | 17-02: Shell as SYSTEM or the signed-in Windows user |
| `crates/rmm-trust/tests/docs_vectors.rs` | 17-02: Shell as SYSTEM or the signed-in Windows user |
| `docs/openapi.json` | 17-02: Shell as SYSTEM or the signed-in Windows user |
| `docs/spec.md` | 17-02: Shell as SYSTEM or the signed-in Windows user |
| `xtask/src/action_fixtures.rs` | 17-02: Shell as SYSTEM or the signed-in Windows user |

## Verification
- 17-01 (REQ-18): 7/7 verification commands passed
- 17-02 (REQ-18): 10/10 verification commands passed

## Agents
- 17-01: engineering-backend-architect
- 17-02: engineering-security-engineer

## Also Covered
- crates/rmm-db/migrations/0017_shell_run_as.sql
- crates/rmm-db/src/shell.rs
- crates/rmm-db/tests/shell.rs
- crates/rmm-api/src/technicians.rs
- crates/rmm-api/tests/technicians.rs
- crates/rmm-server/src/ingest.rs
- crates/rmm-agent-core/src/commands.rs
- crates/rmm-agent/src/main.rs
- Cargo.lock
