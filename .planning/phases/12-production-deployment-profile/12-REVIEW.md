# Phase 12: Production deployment profile — Review Summary

## Result: PASSED

**Cycles Used**: 2
**Reviewers**: testing-qa-verification-specialist, engineering-infrastructure-devops
**Completed**: 2026-12-16

## Findings Summary
- Must-fix (blocker, critical, major) found: 1; fixed: 1; unresolved: 0
- Suggestions (minor, advisory): 1
- Deferred (confidence 50-79%): 3
- Hot spots (flagged by 2+ reviewers): `crates/rmm-server/src/profile.rs`

## Findings Detail
| ID | Severity | Location | Issue | Reviewers | Confidence | Status |
|----|----------|----------|-------|-----------|------------|--------|
| F-001 | critical | `crates/rmm-server/src/profile.rs:110-118` | The dev AAGUID check compares each list entry to the 32-character hex string with `eq_ignore_ascii_case`. The runtime parser, `parse_aaguids` in crates/rmm-api/src/attestation.rs:696, strips `-` before decoding. Setting `RMM_WEBAUTHN_AAGUIDS=726d6d2d-6465-762d-6661-6b652d6b6579` therefore passes `check` in production. The API then allowlists the fake authenticator. | testing-qa-verification-specialist, engineering-infrastructure-devops | 92% | fixed |
| F-002 | advisory | `crates/rmm-server/src/profile.rs:110-118` | F-001 is fixed. The check trims each entry, strips every `-`, and compares case-insensitively. That matches `parse_aaguids`, which trims, strips every `-`, and decodes with `HEXLOWER_PERMISSIVE`. The hyphenated dev AAGUID `726d6d2d-6465-762d-6661-6b652d6b6579` is now rejected, and `tests/profile.rs:57` covers that input. I found no input that `parse_aaguids` would accept as the dev AAGUID but this check would miss. I did not run the verification commands. | testing-qa-verification-specialist | 85% | deferred |

## Reviewer Verdicts
- Cycle 1, testing-qa-verification-specialist: **NEEDS WORK**
- Cycle 1, engineering-infrastructure-devops: **NEEDS WORK**
- Cycle 2, testing-qa-verification-specialist: **PASS**
- Cycle 2, engineering-infrastructure-devops: **PASS**

## Suggestions (Not Required)
- F-002 `crates/rmm-server/src/profile.rs`: F-001 is fixed. The check trims each entry, strips every `-`, and compares case-insensitively. That matches `parse_aaguids`, which trims, strips every `-`, and decodes with `HEXLOWER_PERMISSIVE`. The hyphenated dev AAGUID `726d6d2d-6465-762d-6661-6b652d6b6579` is now rejected, and `tests/profile.rs:57` covers that input. I found no input that `parse_aaguids` would accept as the dev AAGUID but this check would miss. I did not run the verification commands. (fix: None.)

## Deferred (Medium Confidence)
- `crates/rmm-server/src/profile.rs` [minor, 60%]: The database password check runs only when `RMM_DATABASE_URL` is set. If it is unset, no violation is raised, because `env_required` fails later. `migrate` (main.rs:233) never calls `enforce`. The compose.prod `migrate` service sets no `RMM_PROFILE`, and the code defaults to production, so a dev password in the URL is not rejected there. Because `RMM_PG_PASSWORD` is only checked as non-empty by compose, `dev-only-pg-password` in `.env.production` would start the whole prod stack, since `migrate` skips the check and the other services share the URL.
- `deploy/compose.prod.yaml` [minor, 70%]: The production compose file defaults the database to `timescale/timescaledb:latest-pg17`, a floating tag. A `docker compose pull` or a host rebuild can move Postgres or Timescale to a new patch or extension version unannounced.
- `.github/workflows/ci.yml` [minor, 75%]: CI runs `check-prod-profile.sh`, which only exercises the Rust config check. Nothing in CI renders `deploy/compose.prod.yaml`. A broken interpolation, a removed `:?` guard, or a re-added `ALLOW_DEV` or dev-AAGUID value in the prod compose or env template would merge unnoticed. The `! grep ALLOW_DEV` and `docker compose ... config` checks exist only in the local verification list.

## Fixes Applied
- cycle 1: engineering-backend-architect on F-001 (partial); checks 16/16 passed
- minor findings: engineering-backend-architect on F-002, F-002 (done); engineering-senior-developer on F-003 (partial); engineering-infrastructure-devops on F-004 (done); left as is: The first F-002 (advisory) was not changed: it only records that F-001 is closed, and no fix is needed. / I deviated from the suggested fix. A plain `enforce(Role::Results)` would also demand `RMM_ROOT_PUBKEYS`, which the migrate container doesn't have. So I added a dedicated `Migrate` role that checks only the DB password. / F-003 (example file half): deploy/.env.production.example (lines 6-7) still says "Optional ... default latest-pg17" and has RMM_TIMESCALE_IMAGE commented out. It needs an uncommented, pinned `RMM_TIMESCALE_IMAGE=timescale/timescaledb:<pinned tag>` line. I couldn't verify a pinned tag, and the file is outside my writable list. docs/runbooks/deployment.md may also mention the default.; checks failed (1/16), changes undone

## Cycle Delta
- cycle 1: 1 must-fix, 0 suggestions, 3 deferred, 0 dropped (low confidence)
- cycle 2: 0 must-fix (resolved 1, new 0, unchanged 0), 1 suggestions, 0 deferred, 0 dropped (low confidence)

## Coverage
No coverage data found (looked for coverage/coverage-summary.json, coverage-summary.json, coverage/lcov.info, lcov.info, coverage.xml, coverage/cobertura-coverage.xml, coverage/coverage.xml, coverage.txt, coverage/coverage.txt). Advisory only: run the test suite with coverage to check review.coverage_thresholds.
