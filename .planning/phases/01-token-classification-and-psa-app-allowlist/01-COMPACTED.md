---
phase: 01-token-classification-and-psa-app-allowlist
compacted: 2026-12-17
original_summaries: [01-01-SUMMARY.md, 01-02-SUMMARY.md]
requirements_satisfied: [REQ-01]
---

# Phase 1: Token classification and PSA app allowlist — Compacted Summary

## Deliverables
- 01-01 Token classification, tenant/v2 pinning and PSA app allowlist (Complete): crates/rmm-api/src/auth.rs, crates/rmm-api/tests/auth.rs, deploy/.env.production.example
- 01-02 Classification integration tests through routes (Complete): crates/rmm-api/tests/auth_classification.rs

## Decisions
- 01-01: I followed the plan (builder for the allowlist, `AuthConfig` untouched) rather than CONTEXT's `AuthConfig.integration_app_ids` field.
- 01-01: An empty `RMM_ENTRA_TENANT_ID` counts as no tenant, so every Entra token is rejected.
- 01-01: Dev-issuer tokens skip the `tid`/`ver` checks. They are App only when `idtyp == "app"`, and then the allowlist and role rule applies.
- 01-02: Rejected tokens are checked on every route, not one. The 401 cases are: unlisted `azp`, missing `azp`, no `RMM.Integration` role, `scp` plus `idtyp` app, app to

## Conventions and Open Questions
- 01-01 convention: Use `RequireRole<Integration>` for PSA routes, and `Authenticator::verify_with_kind` when you need the kind directly.
- 01-01 convention: Entra tokens in tests must carry `ver` 2.0, a `tid` equal to `AuthConfig.tenant_id`, and `scp` for a user token. An app token needs `oid == sub`, no `scp`, an a
- 01-01 convention: `with_integration_app_ids` only takes effect before the `Authenticator` is cloned.
- 01-02 convention: The test file is self-contained and doesn't depend on a database, because the app state uses a lazy pool that never connects. `cargo fmt -p rmm-api` ran, and `g

## Files Modified
| File | Change |
|------|--------|
| `crates/rmm-api/src/auth.rs` | 01-01: Token classification, tenant/v2 pinning and PSA app allowlist |
| `crates/rmm-api/tests/auth.rs` | 01-01: Token classification, tenant/v2 pinning and PSA app allowlist |
| `deploy/.env.production.example` | 01-01: Token classification, tenant/v2 pinning and PSA app allowlist |
| `crates/rmm-api/tests/auth_classification.rs` | 01-02: Classification integration tests through routes |

## Verification
- 01-01 (REQ-01): 6/6 verification commands passed
- 01-02 (REQ-01): 2/2 verification commands passed

## Agents
- 01-01: engineering-security-engineer
- 01-02: engineering-security-engineer
