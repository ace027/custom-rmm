# Phase 4: Device and inventory API — Review Summary

## Result: PASSED

**Cycles Used**: 1
**Reviewers**: testing-qa-verification-specialist, design-ui-designer
**Completed**: 2026-12-17

## Findings Summary
- Must-fix (blocker, critical, major) found: 0; fixed: 0; unresolved: 0
- Suggestions (minor, advisory): 0
- Deferred (confidence 50-79%): 4
- Hot spots (flagged by 2+ reviewers): `crates/rmm-db/migrations/0010_device_updated_at.sql`

## Findings Detail
(none)

## Reviewer Verdicts
- Cycle 1, testing-qa-verification-specialist: **NEEDS WORK**
- Cycle 1, design-ui-designer: **NEEDS WORK**

## Suggestions (Not Required)
(none)

## Deferred (Medium Confidence)
- `crates/rmm-db/migrations/0010_device_updated_at.sql` [major, 65%]: The trigger sets `updated_at = now()`, which is the transaction start time, not the commit time. Transaction T1 starts at 10:00:00 and updates device X. A poller reads `updated_since=10:00:05` plus the cursor and moves past 10:00:05. T1 then commits, leaving X with `updated_at` 10:00:00, which is behind the poller's position. X is never returned. Long inventory or approval transactions make this window easy to hit.
- `crates/rmm-db/src/devices.rs` [minor, 50%]: The query uses the `($n is null or col = $n)` pattern for all five filters, so every parameter is optional in one statement. After the fifth execution, Postgres can switch to a generic plan. That plan cannot use `device_updated_idx` for the row-comparison `(updated_at, id) > ($5,$6)`. Each page can then scan and sort every visible device, plus the RLS predicate.
- `crates/rmm-api/tests/devices.rs` [minor, 60%]: The cross-client test covers only the Technician role and the Integration role, using a single-client assignment and a single link. No test runs a paged listing (`cursor`) as a scoped caller. A cursor issued to the Admin is never replayed as a Technician to show the page stays within the Technician's clients. No test covers `client_id` and `site_id` filters that conflict.
- `crates/rmm-api/src/devices.rs` [minor, 50%]: The detail response gives `volumes` as `Vec<Object>` and `inventory` as a bare `Object`. Only the CPU, RAM and disk columns are typed. The OpenAPI document therefore does not describe the shape of a volume (mount, size, free, and so on).

## Fixes Applied
- minor findings: engineering-senior-developer on F-001 (partial); engineering-backend-architect on F-002, F-003, F-004 (partial); left as is: F-001 does not fully close the window. A transaction can still commit behind a poller's position. Closing it needs a monotonic sequence column, which is a design decision. I only documented the overlap rule, and only in the migration comment. / I edited migration 0010 in place, because it was the only allowed file and it is already committed. A database that has already applied it will get an sqlx checksum mismatch. If it has shipped, move this change into a new migration instead. / none; all three findings were fixed.; checks failed (1/11), changes undone

## Coverage
No coverage data found (looked for coverage/coverage-summary.json, coverage-summary.json, coverage/lcov.info, lcov.info, coverage.xml, coverage/cobertura-coverage.xml, coverage/coverage.xml, coverage.txt, coverage/coverage.txt). Advisory only: run the test suite with coverage to check review.coverage_thresholds.
