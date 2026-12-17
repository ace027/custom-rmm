# Plan 01-01 Summary: Token classification, tenant/v2 pinning and PSA app allowlist

## Result
**Status**: Complete
**Wave**: 1
**Agent**: engineering-security-engineer
**Completed**: 2026-12-17

## Agent Selection Rationale

| Candidate | Semantic | Heuristic | Memory | Total | Source |
|-----------|----------|-----------|--------|-------|--------|
| engineering-security-engineer | — | 5 | 1.68 | 6.68 | mandatory |
| engineering-senior-developer | — | 16 | 1.88 | 17.88 | heuristic |
| testing-qa-verification-specialist | — | 14 | 1.95 | 15.95 | heuristic |

- **Task type detected**: implementation
- **Confidence**: LOW
- **Adapter**: claude-code
- **Model tier**: sonnet

## Completed Tasks
- [x] Task 1: Classify and pin tokens in verify (done)
- [x] Task 2: Kind-aware extractors (done)
- [x] Task 3: Keep existing auth tests green and document config (done)

## Files Modified
- `crates/rmm-api/src/auth.rs`
- `crates/rmm-api/tests/auth.rs`
- `deploy/.env.production.example`

## Verification Results
6/6 verification commands passed (run by Triad after the agent finished).

## Verification Commands
| Command | Exit Code | Result |
|---------|-----------|--------|
| `cargo test -p rmm-api --lib auth` | 0 | PASS |
| `cargo test -p rmm-api --test auth` | 0 | PASS |
| `cargo test -p rmm-api --no-run` | 0 | PASS |
| `cargo clippy -p rmm-api --all-targets -- -D warnings` | 0 | PASS |
| `grep -q '^RMM_INTEGRATION_APP_IDS=' deploy/.env.production.example` | 0 | PASS |
| `cargo build -p rmm-api -p rmm-server` | 0 | PASS |

## Key Decisions
- I followed the plan (builder for the allowlist, `AuthConfig` untouched) rather than CONTEXT's `AuthConfig.integration_app_ids` field.
- An empty `RMM_ENTRA_TENANT_ID` counts as no tenant, so every Entra token is rejected.
- Dev-issuer tokens skip the `tid`/`ver` checks. They are App only when `idtyp == "app"`, and then the allowlist and role rule applies.
- I added `#[allow(clippy::unwrap_used, clippy::expect_used)]` to the auth unit-test module, matching the integration tests.

## Issues Encountered
(none)

## Escalations
(none)

## Handoff Context
- **Key outputs**: crates/rmm-api/src/auth.rs; crates/rmm-api/tests/auth.rs; deploy/.env.production.example
- **Decisions made**: I followed the plan (builder for the allowlist, `AuthConfig` untouched) rather than CONTEXT's `AuthConfig.integration_app_ids` field.; An empty `RMM_ENTRA_TENANT_ID` counts as no tenant, so every Entra token is rejected.; Dev-issuer tokens skip the `tid`/`ver` checks. They are App only when `idtyp == "app"`, and then the allowlist and role rule applies.; I added `#[allow(clippy::unwrap_used, clippy::expect_used)]` to the auth unit-test module, matching the integration tests.
- **Open questions**: (none)
- **Conventions established**: Use `RequireRole<Integration>` for PSA routes, and `Authenticator::verify_with_kind` when you need the kind directly.; Entra tokens in tests must carry `ver` 2.0, a `tid` equal to `AuthConfig.tenant_id`, and `scp` for a user token. An app token needs `oid == sub`, no `scp`, an allowlisted `azp` and the `RMM.Integration` role.; `with_integration_app_ids` only takes effect before the `Authenticator` is cloned.

## Requirements Covered
- REQ-01

## Token Usage
6 requests, 286350 input tokens (235913 cached), 7579 output tokens, $0.2491
