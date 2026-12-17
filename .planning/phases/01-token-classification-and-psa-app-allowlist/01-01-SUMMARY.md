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
| engineering-security-engineer | — | 5 | 1.62 | 6.62 | mandatory |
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
- Each of these builds `AuthConfig { tenant_id, audience, allow_dev, dev_pubkey_pem }` with no `..Default::default()`. All of them fail to compile once the field is added.
- `/home/user/custom-rmm/crates/rmm-api/tests/enroll.rs:42` (forbidden)
- `/home/user/custom-rmm/crates/rmm-api/tests/shell.rs:213` (forbidden)
- `/home/user/custom-rmm/crates/rmm-api/tests/technicians.rs:874` (forbidden)
- `/home/user/custom-rmm/crates/rmm-api/tests/actions.rs:146` (not in the plan's list)
- `/home/user/custom-rmm/crates/rmm-api/tests/artifacts.rs:36` (forbidden)
- `/home/user/custom-rmm/crates/rmm-api/tests/distribution.rs:45` (not in the plan's list)
- `/home/user/custom-rmm/crates/rmm-api/tests/fleet.rs:44` (not in the plan's list)
- `/home/user/custom-rmm/crates/rmm-server/src/dev_token.rs:104` (outside rmm-api)
- The plan's verification includes `cargo clippy -p rmm-api --all-targets` and `cargo build -p rmm-server`, so both would fail.
- The CONTEXT file says the other rmm-api tests "must keep passing unchanged", which the required public field contradicts.
- Blocked: The plan requires `pub integration_app_ids: Vec<String>` on `AuthConfig`, which breaks 8 struct literals in files outside the write list. No planned change keeps them compiling.
- BLOCKER: $ grep -q '^RMM_INTEGRATION_APP_IDS=' deploy/.env.production.example (exit 1)

## Escalations
| # | Severity | Type | Decision | Status | Resolution |
|---|----------|------|----------|--------|------------|
| 1 | blocker | api-contract | Pick one of the following. Option 1 is the smallest change and keeps the forbidden-files constraint. 1. Keep `AuthConfig` field-compatible: make `integration_app_ids` not a public struct field. Instead add a builder, `AuthConfig::with_integration_app_ids(self, ids) -> Self`, and have `from_env` use it. No other file changes. 2. Widen the plan's write list to add `..Default::default()` to the 8 literals above, including the forbidden test files. | approved | User chose option 1: AuthConfig gets a builder AuthConfig::with_integration_app_ids(self, ids) -> Self instead of a public field; plan 01-01 re-planned accordingly. |
| 2 | blocker | quality | Resolve: $ grep -q '^RMM_INTEGRATION_APP_IDS=' deploy/.env.production.example (exit 1) | approved | Caused by escalation #1 stopping the plan before task 3; resolved by the re-plan. |

- #1 context: `AuthConfig` already derives `Default`, so option 2 is a one-line edit per literal. It still needs approval because five of those files are forbidden for this plan and two more are outside its list. Option 1 contradicts the plan's "Required interfaces" line `AuthConfig: add pub integration_app_ids: Vec<String>`. Tests in `tests/auth.rs` could then set the allowlist through the builder.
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
4 requests, 166849 input tokens (151389 cached), 2115 output tokens, $0.0901
