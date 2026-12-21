# Plan 02-01 Summary: Technician role and scoped Caller extractor

## Result
**Status**: Complete
**Wave**: 1
**Agent**: engineering-security-engineer
**Completed**: 2026-12-17

## Agent Selection Rationale

| Candidate | Semantic | Heuristic | Memory | Total | Source |
|-----------|----------|-----------|--------|-------|--------|
| engineering-security-engineer | — | 5 | 1.86 | 6.86 | mandatory |
| engineering-senior-developer | — | 17 | 1.88 | 18.88 | heuristic |
| testing-qa-verification-specialist | — | 12 | 2.04 | 14.04 | heuristic |

- **Task type detected**: implementation
- **Confidence**: LOW
- **Adapter**: claude-code
- **Model tier**: sonnet

## Completed Tasks
- [x] Task 1: Any-of roles and Technician marker (done)
- [x] Task 2: Caller extractor and scope_for (done)

## Files Modified
- `crates/rmm-api/src/auth.rs`
- `crates/rmm-api/src/caller.rs`
- `crates/rmm-api/src/lib.rs`

## Verification Results
6/6 verification commands passed (run by Triad after the agent finished).

## Verification Commands
| Command | Exit Code | Result |
|---------|-----------|--------|
| `cargo test -p rmm-api --lib` | 0 | PASS |
| `cargo clippy -p rmm-api --all-targets -- -D warnings` | 0 | PASS |
| `cargo build -p rmm-server` | 0 | PASS |
| `cargo test -p rmm-api --lib auth` | 0 | PASS |
| `cargo build -p rmm-api` | 0 | PASS |
| `cargo build -p rmm-api -p rmm-server` | 0 | PASS |

## Key Decisions
- `RequireRole` now checks `R::ROLES` directly with `has_role`. `require_role()` is unchanged.
- `scope_for` gives Admin the service scope first, so a token holding both Admin and Technician gets Admin scope.
- A technician with no assigned clients gets `Scope::Clients(vec![])`, not 403.
- A user token with only `RMM.Integration` or no role gets 403.
- App callers get `Scope::Clients` with the ids of all active clients, never `Scope::Service`.

## Issues Encountered
(none)

## Escalations
(none)

## Handoff Context
- **Key outputs**: crates/rmm-api/src/auth.rs; crates/rmm-api/src/caller.rs; crates/rmm-api/src/lib.rs
- **Decisions made**: `RequireRole` now checks `R::ROLES` directly with `has_role`. `require_role()` is unchanged.; `scope_for` gives Admin the service scope first, so a token holding both Admin and Technician gets Admin scope.; A technician with no assigned clients gets `Scope::Clients(vec![])`, not 403.; A user token with only `RMM.Integration` or no role gets 403.; App callers get `Scope::Clients` with the ids of all active clients, never `Scope::Service`.
- **Open questions**: (none)
- **Conventions established**: Plan 02-02 should delete the private `technician_clients` in `shell.rs`, which is a copy of the new one, and use `crate::caller::technician_clients`.; The shell grant and open handlers should take `RequireRole<Technician>` instead of `Claims`.; `Caller` is ready for PSA endpoints in phase 4 and later.

## Requirements Covered
- REQ-02

## Token Usage
4 requests, 168250 input tokens (125401 cached), 3898 output tokens, $0.1712
