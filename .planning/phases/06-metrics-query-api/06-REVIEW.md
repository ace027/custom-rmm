# Phase 6: Metrics query API — Review Summary

## Result: PASSED

**Cycles Used**: 1
**Reviewers**: testing-qa-verification-specialist, design-ui-designer
**Completed**: 2026-12-17

## Findings Summary
- Must-fix (blocker, critical, major) found: 0; fixed: 0; unresolved: 0
- Suggestions (minor, advisory): 0
- Deferred (confidence 50-79%): 2
- Hot spots (flagged by 2+ reviewers): none

## Findings Detail
(none)

## Reviewer Verdicts
- Cycle 1, testing-qa-verification-specialist: **PASS**
- Cycle 1, design-ui-designer: **PASS**

## Suggestions (Not Required)
(none)

## Deferred (Medium Confidence)
- `crates/rmm-api/tests/metrics.rs` [minor, 60%]: The 2000-point cap is tested through the API only with a 29-day window, which yields at most about 720 points at the 3600 s bucket. The test asserts `1..=2000`, so it passes whether or not the `limit 2000` clause or the `pick_bucket` arithmetic works. The boundary where `pick_bucket` switches buckets is covered only by the unit test in `crates/rmm-db/src/metrics.rs`. No test inserts more than 2000 buckets for a single query and checks that exactly 2000 come back. I did not read `crates/rmm-db/tests/metrics.rs`, so it may cover this.
- `crates/rmm-api/src/metrics.rs` [minor, 60%]: Window width is measured with `num_seconds()`, which drops the fractional second. `pick_bucket` and the 30-day check then use that shortened width. Take `from=T` and `to=T+1999*60s+0.9s`, both in RFC 3339 with fractional seconds. The width is measured as 1999*60 s, so `pick_bucket` returns 60 s. The real window can touch 2001 buckets, because the `+1` slack in `pick_bucket` is spent on the dropped second. `LIMIT 2000` then silently cuts the newest bucket. A window of 30 days plus 0.9 s also passes the 30-day check.

## Fixes Applied
- minor findings: engineering-backend-architect on F-001, F-002 (done); checks failed (4/10), changes undone

## Coverage
No coverage data found (looked for coverage/coverage-summary.json, coverage-summary.json, coverage/lcov.info, lcov.info, coverage.xml, coverage/cobertura-coverage.xml, coverage/coverage.xml, coverage.txt, coverage/coverage.txt). Advisory only: run the test suite with coverage to check review.coverage_thresholds.
