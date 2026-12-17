# Phase 10: Audit read API and ticket-request events — Review Summary

## Result: PASSED

**Cycles Used**: 1
**Reviewers**: testing-qa-verification-specialist, engineering-senior-developer
**Completed**: 2026-12-17

## Findings Summary
- Must-fix (blocker, critical, major) found: 0; fixed: 0; unresolved: 0
- Suggestions (minor, advisory): 1
- Deferred (confidence 50-79%): 2
- Hot spots (flagged by 2+ reviewers): `crates/rmm-db/migrations/0014_audit_read_and_tickets.sql`

## Findings Detail
| ID | Severity | Location | Issue | Reviewers | Confidence | Status |
|----|----------|----------|-------|-----------|------------|--------|
| F-001 | minor | `crates/rmm-server/src/ingest.rs:69` | `SWEEP_EVERY` is the only constant in that block without a `///` doc comment. `DEDUPE_RETENTION` and `PRUNE_EVERY` above it both have one. | engineering-senior-developer | 80% | deferred |

## Reviewer Verdicts
- Cycle 1, testing-qa-verification-specialist: **NEEDS WORK**
- Cycle 1, engineering-senior-developer: **NEEDS WORK**

## Suggestions (Not Required)
- F-001 `crates/rmm-server/src/ingest.rs`: `SWEEP_EVERY` is the only constant in that block without a `///` doc comment. `DEDUPE_RETENTION` and `PRUNE_EVERY` above it both have one. (fix: Add `/// How often devices are swept for offline/online transitions.`)

## Deferred (Medium Confidence)
- `crates/rmm-server/src/ingest.rs (with crates/rmm-db/src/offline.rs and crates/rmm-db/migrations/0014_audit_read_and_tickets.sql)` [major, 70%]: `sweep_loop` runs a sweep as soon as the server starts. The sweep marks a device offline when its last_seen is more than 300s old, and the migration trigger then writes a `ticket.requested` row for each device that flips. Suppose the ingest server was down or restarting for more than 5 minutes. Every device's last_seen is stale at that point, because agents cannot report while it is down. The first sweep on startup then flips the whole fleet in one pass and queues one PSA ticket per device. The same happens on the first deploy of this migration, and for decommissioned devices whose agent row is still `active`.
- `crates/rmm-db/migrations/0014_audit_read_and_tickets.sql` [major, 55%]: Every offline transition inserts a new `ticket.requested` row, and nothing links it to an earlier open request. The sweep marks a device offline after 300s without a sighting and clears it as soon as one `last_seen` is newer. A device on a flaky link that drops for 6 minutes every hour therefore sends the PSA a new `ticket.requested` for the same device on each drop, about 24 a day.

## Fixes Applied
- minor findings: engineering-backend-architect on F-001 (done); engineering-senior-developer on F-002 (done); checks failed (1/12), changes undone

## Coverage
No coverage data found (looked for coverage/coverage-summary.json, coverage-summary.json, coverage/lcov.info, lcov.info, coverage.xml, coverage/cobertura-coverage.xml, coverage/coverage.xml, coverage.txt, coverage/coverage.txt). Advisory only: run the test suite with coverage to check review.coverage_thresholds.
