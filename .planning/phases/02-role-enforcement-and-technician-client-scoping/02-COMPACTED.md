---
phase: 02-role-enforcement-and-technician-client-scoping
compacted: 2026-12-17
original_summaries: [02-01-SUMMARY.md, 02-02-SUMMARY.md]
requirements_satisfied: [REQ-02]
---

# Phase 2: Role enforcement and technician client scoping — Compacted Summary

## Deliverables
- 02-01 Technician role and scoped Caller extractor (Complete): crates/rmm-api/src/auth.rs, crates/rmm-api/src/caller.rs, crates/rmm-api/src/lib.rs
- 02-02 Shell role gate and RLS-backed scoping tests (Complete): crates/rmm-api/src/shell.rs, crates/rmm-api/tests/caller_scope.rs, crates/rmm-api/tests/shell.rs

## Decisions
- 02-01: `RequireRole` now checks `R::ROLES` directly with `has_role`. `require_role()` is unchanged.
- 02-01: `scope_for` gives Admin the service scope first, so a token holding both Admin and Technician gets Admin scope.
- 02-01: A technician with no assigned clients gets `Scope::Clients(vec![])`, not 403.
- 02-02: I changed the existing recording-download test's technician token to carry RMM.Technician. It still gets 403 there, because that route is Admin-only.
- 02-02: I added the app-token allowlist to the shared `dev_auth()` rather than building a second authenticator.
- 02-02: Besides the plan's role-less and dev app token cases, the new test also covers an Integration-role user token.

## Conventions and Open Questions
- 02-01 convention: Plan 02-02 should delete the private `technician_clients` in `shell.rs`, which is a copy of the new one, and use `crate::caller::technician_clients`.
- 02-01 convention: The shell grant and open handlers should take `RequireRole<Technician>` instead of `Claims`.
- 02-01 convention: `Caller` is ready for PSA endpoints in phase 4 and later.
- 02-02 convention: Shell handlers pass the verified `Claims` to `issue_grant` and `open_session` unchanged. Their signatures are the same.
- 02-02 convention: `cargo fmt -p rmm-api` ran, so some lines in already-tracked files may have been reflowed.

## Files Modified
| File | Change |
|------|--------|
| `crates/rmm-api/src/auth.rs` | 02-01: Technician role and scoped Caller extractor |
| `crates/rmm-api/src/caller.rs` | 02-01: Technician role and scoped Caller extractor |
| `crates/rmm-api/src/lib.rs` | 02-01: Technician role and scoped Caller extractor |
| `crates/rmm-api/src/shell.rs` | 02-02: Shell role gate and RLS-backed scoping tests |
| `crates/rmm-api/tests/caller_scope.rs` | 02-02: Shell role gate and RLS-backed scoping tests |
| `crates/rmm-api/tests/shell.rs` | 02-02: Shell role gate and RLS-backed scoping tests |

## Verification
- 02-01 (REQ-02): 6/6 verification commands passed
- 02-02 (REQ-02): 4/4 verification commands passed

## Agents
- 02-01: engineering-security-engineer
- 02-02: engineering-security-engineer
