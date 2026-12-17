# Phase 6: Metrics query API — Review Summary

## Result: ESCALATED

**Cycles Used**: 2
**Reviewers**: testing-qa-verification-specialist, design-ui-designer
**Completed**: 2026-12-17

## Findings Summary
- Must-fix (blocker, critical, major) found: 3; fixed: 2; unresolved: 1
- Suggestions (minor, advisory): 1
- Deferred (confidence 50-79%): 1
- Hot spots (flagged by 2+ reviewers): `crates/rmm-api/tests/metrics.rs`, `crates/rmm-db/tests/metrics.rs`

## Findings Detail
| ID | Severity | Location | Issue | Reviewers | Confidence | Status |
|----|----------|----------|-------|-----------|------------|--------|
| F-001 | major | `crates/rmm-db/src/metrics.rs:15-21` | `pick_bucket` assumes `ceil(window / bucket)` buckets. `time_bucket` aligns buckets to the epoch, not to `from`, so an unaligned `from` can produce one extra bucket. For example, a window of exactly 120000 s (2000 × 60 s) with `from` not on a minute boundary spans 2001 buckets. `ORDER BY 1 LIMIT 2000` then silently drops the newest bucket. The same happens near 2000 × 900 s (about 20.8 days), which is inside the 30-day limit. | testing-qa-verification-specialist | 85% | fixed |
| F-002 | major | `crates/rmm-db/tests/metrics.rs:162-174` | F-002 is only partly fixed. `exceeding_the_timeout_is_sqlstate_57014` runs a raw `select pg_sleep(1)` with its own `SET LOCAL statement_timeout = '50ms'`. It never calls `metric_series`, so nothing proves the 2 s timeout set inside `metric_series` makes a slow metrics query fail with 57014. The test only matches the error shape with a `matches!` pattern that is a copy of `is_timeout`. It does not call `is_timeout`. `rmm-api/src/metrics.rs:159-161` and `:223` (the 503 mapping) still have no test: `rg 503` finds nothing under `crates/rmm-api/tests/metrics.rs`. If the mapping broke, a timed-out query would return 500 and every test would still pass. | testing-qa-verification-specialist | 80% | open |
| F-003 | minor | `crates/rmm-api/tests/metrics.rs:282-293` | The 2000-point cap test seeds 3000 samples and uses a 29-day window at the 3600 s bucket, which yields about 700 points. It never reaches or exceeds 2000, so `assert!((1..=2000).contains(&n))` passes without the cap being hit. The unit test only covers `pick_bucket` and does not cover the SQL `LIMIT`. | testing-qa-verification-specialist, design-ui-designer | 80% | deferred |
| F-004 | major | `crates/rmm-db/src/metrics.rs (also crates/rmm-api/src/metrics.rs):17-21` | `pick_bucket` counts buckets as `ceil(window / bucket)`. `time_bucket` aligns buckets to fixed boundaries, so a window that doesn't start on a boundary touches one more bucket. Take `from` = 00:00:30, `to` = 33:50:30 (a 120000 s window), which `pick_bucket` maps to the 60 s bucket (it says 2000 points). The query actually yields 2001 buckets. `limit 2000` then silently drops the newest bucket. The response has no truncation signal, so the series looks complete but its last minute is missing. The same happens at every bucket-size boundary (for example 2000 × 300 s). | design-ui-designer | 80% | fixed |

## Unresolved Findings
| ID | Severity | Location | Issue | Reviewers | Confidence | Status |
|----|----------|----------|-------|-----------|------------|--------|
| F-002 | major | `crates/rmm-db/tests/metrics.rs:162-174` | F-002 is only partly fixed. `exceeding_the_timeout_is_sqlstate_57014` runs a raw `select pg_sleep(1)` with its own `SET LOCAL statement_timeout = '50ms'`. It never calls `metric_series`, so nothing proves the 2 s timeout set inside `metric_series` makes a slow metrics query fail with 57014. The test only matches the error shape with a `matches!` pattern that is a copy of `is_timeout`. It does not call `is_timeout`. `rmm-api/src/metrics.rs:159-161` and `:223` (the 503 mapping) still have no test: `rg 503` finds nothing under `crates/rmm-api/tests/metrics.rs`. If the mapping broke, a timed-out query would return 500 and every test would still pass. | testing-qa-verification-specialist | 80% | open |

## Resolved Findings
| ID | Severity | Location | Issue | Reviewers | Confidence | Status |
|----|----------|----------|-------|-----------|------------|--------|
| F-001 | major | `crates/rmm-db/src/metrics.rs:15-21` | `pick_bucket` assumes `ceil(window / bucket)` buckets. `time_bucket` aligns buckets to the epoch, not to `from`, so an unaligned `from` can produce one extra bucket. For example, a window of exactly 120000 s (2000 × 60 s) with `from` not on a minute boundary spans 2001 buckets. `ORDER BY 1 LIMIT 2000` then silently drops the newest bucket. The same happens near 2000 × 900 s (about 20.8 days), which is inside the 30-day limit. | testing-qa-verification-specialist | 85% | fixed |
| F-003 | minor | `crates/rmm-api/tests/metrics.rs:282-293` | The 2000-point cap test seeds 3000 samples and uses a 29-day window at the 3600 s bucket, which yields about 700 points. It never reaches or exceeds 2000, so `assert!((1..=2000).contains(&n))` passes without the cap being hit. The unit test only covers `pick_bucket` and does not cover the SQL `LIMIT`. | testing-qa-verification-specialist, design-ui-designer | 80% | deferred |
| F-004 | major | `crates/rmm-db/src/metrics.rs (also crates/rmm-api/src/metrics.rs):17-21` | `pick_bucket` counts buckets as `ceil(window / bucket)`. `time_bucket` aligns buckets to fixed boundaries, so a window that doesn't start on a boundary touches one more bucket. Take `from` = 00:00:30, `to` = 33:50:30 (a 120000 s window), which `pick_bucket` maps to the 60 s bucket (it says 2000 points). The query actually yields 2001 buckets. `limit 2000` then silently drops the newest bucket. The response has no truncation signal, so the series looks complete but its last minute is missing. The same happens at every bucket-size boundary (for example 2000 × 300 s). | design-ui-designer | 80% | fixed |

## Recommendation
Fix the unresolved findings by hand, accept the phase as is, or investigate further.

## Reviewer Verdicts
- Cycle 1, testing-qa-verification-specialist: **NEEDS WORK**
- Cycle 1, design-ui-designer: **NEEDS WORK**
- Cycle 2, testing-qa-verification-specialist: **NEEDS WORK**
- Cycle 2, design-ui-designer: **NEEDS WORK**

## Suggestions (Not Required)
- F-003 `crates/rmm-api/tests/metrics.rs`: The 2000-point cap test seeds 3000 samples and uses a 29-day window at the 3600 s bucket, which yields about 700 points. It never reaches or exceeds 2000, so `assert!((1..=2000).contains(&n))` passes without the cap being hit. The unit test only covers `pick_bucket` and does not cover the SQL `LIMIT`. (fix: Add a db test that calls `metric_series` with a window and bucket pair that produces more than 2000 buckets, for example 60 s buckets over 3 days with a sample in each. Assert that exactly 2000 points come back.)

## Deferred (Medium Confidence)
- `crates/rmm-db/tests/metrics.rs` [minor, 60%]: There is no regression test against real data for F-001/F-004. The only coverage is the `pick_bucket` unit test, which asserts the formula. No DB test runs an unaligned `from` (for example `from` = 00:00:30 with a 1999 × 60 s window) through `pick_bucket` and `metric_series`, so the claim that the returned count is never truncated is untested. `aggregates_per_bucket_and_scopes_by_client` uses a bucket-aligned `base`.

## Fixes Applied
- cycle 1: engineering-backend-architect on F-001, F-002 (partial); engineering-senior-developer on F-004 (done); checks 10/10 passed

## Cycle Delta
- cycle 1: 3 must-fix, 1 suggestions, 0 deferred, 0 dropped (low confidence)
- cycle 2: 1 must-fix (resolved 2, new 0, unchanged 1), 0 suggestions, 1 deferred, 0 dropped (low confidence)

## Coverage
No coverage data found (looked for coverage/coverage-summary.json, coverage-summary.json, coverage/lcov.info, lcov.info, coverage.xml, coverage/cobertura-coverage.xml, coverage/coverage.xml, coverage.txt, coverage/coverage.txt). Advisory only: run the test suite with coverage to check review.coverage_thresholds.
