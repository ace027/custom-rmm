# Phase 12: Bulk actions with dry run and confirmation — Review Summary

## Result: PASSED

**Cycles Used**: 2
**Reviewers**: testing-qa-verification-specialist, design-ui-designer
**Completed**: 2026-12-18

## Findings Summary
- Must-fix (blocker, critical, major) found: 2; fixed: 2; unresolved: 0
- Suggestions (minor, advisory): 0
- Deferred (confidence 50-79%): 3
- Hot spots (flagged by 2+ reviewers): `crates/rmm-api/src/bulk.rs`

## Findings Detail
| ID | Severity | Location | Issue | Reviewers | Confidence | Status |
|----|----------|----------|-------|-----------|------------|--------|
| F-001 | major | `crates/rmm-api/src/bulk.rs:162-185` | The confirmation token is a MAC over (actor, client, content id, params hash, agent set, expiry). It has no nonce and is never marked as spent. A tech previews once and then POSTs `/api/v1/bulk-actions` with the same token several times within the 300 s TTL. Each call passes `check`, writes a new `action.bulk` audit row and spawns a new `Dispatch` with a fresh `bulk_id`. Every device then gets the command again. A client retry after a timeout or a double click produces the same result. | testing-qa-verification-specialist | 80% | fixed |
| F-002 | major | `crates/rmm-api/src/bulk.rs:334-401` | The confirmation token is not single-use. `execute` only runs `Binding::check`, which verifies the MAC and expiry, and nothing records that the token was used. A double-clicked confirm, a client retry after a timeout, or a replay inside the 300 s window passes every check again. Each call writes a new `action.bulk` audit row with a new `bulk_id` and spawns another `Dispatch`. A "reboot" or script bulk action therefore runs twice on every device in the set. | testing-qa-verification-specialist, design-ui-designer | 85% | fixed |

## Reviewer Verdicts
- Cycle 1, testing-qa-verification-specialist: **NEEDS WORK**
- Cycle 1, design-ui-designer: **NEEDS WORK**
- Cycle 2, testing-qa-verification-specialist: **PASS**
- Cycle 2, design-ui-designer: **PASS**

## Suggestions (Not Required)
(none)

## Deferred (Medium Confidence)
- `crates/rmm-api/src/cursor.rs` [minor, 60%]: The token MAC key is the per-process random key used for cursors. A token issued by one API replica, or before a restart, fails `verify_token` on another replica or after the restart. It then surfaces as a 409 "request or device set changed", not as an invalid token.
- `crates/rmm-api/tests/bulk.rs` [minor, 70%]: The tests do not cover three cases. They never replay a used token. They never run `execute` over the cap, even though the criterion says over-cap requests are rejected. They never present a token from a different caller. Only `preview` is tested over the cap. The execute path runs the same `resolve`, so a later refactor that moves the cap check could break it unnoticed.
- `crates/rmm-api/tests/bulk.rs` [minor, 60%]: The new single-use test only replays the token one call after another. F-001/F-002 also name concurrent double clicks, and the code handles those with `pg_advisory_xact_lock` in `bulk.rs` lines 371-374. No test runs two `execute` calls at the same time. If the lock were removed, the sequential replay test would still pass, because the second call would find the committed audit row.

## Fixes Applied
- cycle 1: engineering-backend-architect on F-001, F-002 (done); checks 12/13 passed
- minor findings: engineering-backend-architect on F-003, F-004, F-003 (partial); left as is: F-003 (shared bulk token key): not built, because a configured key is a design change. I only noted the limit in `cursor.rs`. I could not edit `docs/runbooks/bulk-actions.md`, since it is outside my writable files. / F-004 (cap on execute): the suite cannot lower the cap after a preview. Instead `execute_enforces_the_cap` previews two devices at cap 2, then executes the same token against all three. It expects 422, because `resolve` runs its cap check before the token check. The test still fails if `resolve` stops enforcing the cap on execute. / F-004 (token replay): already covered by the existing `token_is_single_use`, so I added nothing. / F-004 (different caller): `token_is_bound_to_its_caller` presents an admin token from a second admin (oid `admin-2`) and expects 409. I did not use a technician, because the test fixture has no technician with an assigned client, so that would return 404.; checks failed (1/13), changes undone

## Cycle Delta
- cycle 1: 2 must-fix, 0 suggestions, 2 deferred, 0 dropped (low confidence)
- cycle 2: 0 must-fix (resolved 2, new 0, unchanged 0), 0 suggestions, 1 deferred, 0 dropped (low confidence)

## Coverage
No coverage data found (looked for coverage/coverage-summary.json, coverage-summary.json, coverage/lcov.info, lcov.info, coverage.xml, coverage/cobertura-coverage.xml, coverage/coverage.xml, coverage.txt, coverage/coverage.txt). Advisory only: run the test suite with coverage to check review.coverage_thresholds.
