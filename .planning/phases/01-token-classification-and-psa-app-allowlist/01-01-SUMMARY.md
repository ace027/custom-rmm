# Plan 01-01 Summary: Token classification, tenant/v2 pinning and PSA app allowlist

## Result
**Status**: BLOCKED
**Wave**: 1
**Agent**: engineering-security-engineer
**Completed**: 2026-12-17
**Failure Class**: BLOCKER — $ grep -q '^RMM_INTEGRATION_APP_IDS=' deploy/.env.production.example (exit 1)

## Agent Selection Rationale

| Candidate | Semantic | Heuristic | Memory | Total | Source |
|-----------|----------|-----------|--------|-------|--------|
| engineering-security-engineer | — | 5 | 1.56 | 6.5600000000000005 | mandatory |
| engineering-senior-developer | — | 16 | 1.88 | 17.88 | heuristic |
| testing-qa-verification-specialist | — | 14 | 1.95 | 15.95 | heuristic |

- **Task type detected**: implementation
- **Confidence**: LOW
- **Adapter**: claude-code
- **Model tier**: sonnet

## Completed Tasks
- [ ] Task 1: Classify and pin tokens in verify (skipped)
- [ ] Task 2: Kind-aware extractors (skipped)
- [ ] Task 3: Keep existing auth tests green and document config (skipped)

## Files Modified
(none)

## Verification Results
4/5 verification commands passed (run by Triad after the agent finished).

## Verification Commands
| Command | Exit Code | Result |
|---------|-----------|--------|
| `cargo test -p rmm-api --lib auth` | 0 | PASS |
| `cargo test -p rmm-api --test auth` | 0 | PASS |
| `cargo clippy -p rmm-api --all-targets -- -D warnings` | 0 | PASS |
| `cargo build -p rmm-api -p rmm-server` | 0 | PASS |
| `grep -q '^RMM_INTEGRATION_APP_IDS=' deploy/.env.production.example` | 1 | FAIL |

## Key Decisions
(none)

## Issues Encountered
- `AuthConfig` is built with a full struct literal, no `..Default::default()`, in `crates/rmm-api/tests/{actions,artifacts,distribution,enroll,fleet,shell,technicians}.rs` and `crates/rmm-server/src/dev_token.rs:104`. Adding `integration_app_ids` breaks all of these.
- `crates/rmm-api/tests/shell.rs:232` builds `Claims { sub, oid, name, roles }` with no `..Default`. Adding `tid`, `ver`, `scp`, `idtyp`, `azp`, `appid` and `kind` breaks it.
- Of those files, shell.rs, enroll.rs, artifacts.rs and technicians.rs are explicitly forbidden. dev_token.rs, actions.rs, distribution.rs and fleet.rs are outside `files_modified`. The `cargo build -p rmm-server` verification would fail on dev_token.rs.
- Blocked: The plan's required `pub` fields cannot compile without edits to files outside `files_modified` (and several in `files_forbidden`). There is no way around this inside auth.rs. `#[non_exhaustive]` would not help the existing in-crate literals, and `Default` does not help literals that omit `..`.
- BLOCKER: $ grep -q '^RMM_INTEGRATION_APP_IDS=' deploy/.env.production.example (exit 1)

## Escalations
| # | Severity | Type | Decision | Status | Resolution |
|---|----------|------|----------|--------|------------|
| 1 | blocker | plan-scope / API contract | Pick one of these. (a) Widen `files_modified` so the literals get `..Default::default()`: `dev_token.rs`, `actions.rs`, `distribution.rs`, `fleet.rs`, and the forbidden `enroll.rs`, `artifacts.rs`, `shell.rs` and `technicians.rs`. (b) Keep the new `AuthConfig` and `Claims` data out of the public struct literals. For example, `AuthConfig` could get a builder method such as `with_integration_app_ids(Vec<String>)` that stores the list outside the struct fields, and `kind` could move out of `Claims`. That means changing the plan's required interface. (c) Accept (a) as a mechanical one-line change per file. | pending | INVALID: type "plan-scope / API contract" is not one of architecture, dependency, scope, schema, api, deletion, infrastructure, quality |
| 2 | blocker | quality | Resolve: $ grep -q '^RMM_INTEGRATION_APP_IDS=' deploy/.env.production.example (exit 1) | pending |  |

- #1 context: Option (a)/(c) is the smallest change. Each edit adds `..Default::default()` or `..AuthConfig::default()` to an existing literal and changes no test behaviour. `AuthConfig` and `Claims` already derive `Default`. Once approved, I can finish all three tasks.
- #2 context: Verification failed (grep -q '^RMM_INTEGRATION_APP_IDS=' deploy/.env.production.example); a BLOCKER is not auto-fixed.

## Handoff Context
- **Key outputs**: (none)
- **Decisions made**: (none)
- **Open questions**: (none)
- **Conventions established**: (none)

## Requirements Covered
- REQ-01

### Failed verification output
`grep -q '^RMM_INTEGRATION_APP_IDS=' deploy/.env.production.example`
```

```

## Token Usage
5 requests, 219704 input tokens (165952 cached), 2168 output tokens, $0.1892
