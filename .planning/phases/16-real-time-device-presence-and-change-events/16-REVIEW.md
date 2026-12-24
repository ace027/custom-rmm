# Phase 16: Real-time device presence and change events — Review Summary

## Result: PASSED

**Cycles Used**: 2
**Reviewers**: testing-qa-verification-specialist, design-ui-designer
**Completed**: 2026-12-21

## Findings Summary
- Must-fix (blocker, critical, major) found: 2; fixed: 2; unresolved: 0
- Suggestions (minor, advisory): 0
- Deferred (confidence 50-79%): 3
- Hot spots (flagged by 2+ reviewers): none

## Findings Detail
| ID | Severity | Location | Issue | Reviewers | Confidence | Status |
|----|----------|----------|-------|-----------|------------|--------|
| F-001 | major | `crates/rmm-db/src/webhooks.rs (also crates/rmm-db/migrations/0016_device_online_event.sql):11-21` | Nothing emits `action_run.updated`. `EVENT_TYPES` has only `action_run.queued` and `action_run.finished`, and migration 0016 does not touch `outbox_action_run`. A PSA that subscribes to `action_run.updated` gets an exact-name check from `check_event_type`, which rejects it. A subscriber on the wildcard `action_run.*` never receives an `action_run.updated` event. `16-CONTEXT.md` line 20 says the two existing events "satisfy" the criterion, but the stated success criterion names `action_run.updated` explicitly. | testing-qa-verification-specialist | 85% | fixed |
| F-002 | critical | `crates/rmm-db/migrations/0016_device_online_event.sql (also crates/rmm-db/src/webhooks.rs):1-26` | The phase requires an `action_run.updated` webhook. It does not exist anywhere. `grep -rn "action_run.updated" crates docs deploy` returns nothing. Migration 0016 only redefines `tenant.outbox_device()` to add `device.online`. `tenant.outbox_action_run()` still emits only `action_run.queued` and `action_run.finished` (and `ticket.requested`) from 0014. `EVENT_TYPES` has no `action_run.updated`, so `check_event_type("action_run.updated")` returns false. A subscriber who sends `{"event_types":["action_run.updated"]}` gets a validation error. A change to a run's stages or result produces no event. | design-ui-designer | 92% | fixed |

## Reviewer Verdicts
- Cycle 1, testing-qa-verification-specialist: **NEEDS WORK**
- Cycle 1, design-ui-designer: **NEEDS WORK**
- Cycle 2, testing-qa-verification-specialist: **PASS**
- Cycle 2, design-ui-designer: **PASS**

## Suggestions (Not Required)
(none)

## Deferred (Medium Confidence)
- `crates/rmm-db/src/offline.rs` [major, 60%]: A disconnect only takes the device offline when `p.seen <= least(at, now())`. Ingest stores a heartbeat's own `sent_at` as `last_seen`, and `in_window` accepts values up to 5 minutes in the future. Take an agent whose clock is 2 minutes ahead. Its last heartbeat sets `last_seen = now + 2min`. When the agent stops, the disconnect advisory has `at = now`, so `seen <= at` fails and the update touches no rows. The device stays online until the sweep sees `seen < now - 300s`, which is about 7 minutes later. This is not the half-open case; it is a clean disconnect that the code ignores.
- `crates/rmm-db/migrations/0016_device_online_event.sql` [minor, 60%]: `action_run.updated` now exists. It is in `EVENT_TYPES`, and migration 0016 redefines `outbox_action_run()` to emit it. The db test shows `queued`, `updated` and `finished` on finish, and the API test shows subscriptions accept both `action_run.updated` and `action_run.*`. A stage-only update (status unchanged, `stages` changed) is covered by the trigger's `OR NEW.stages IS DISTINCT FROM OLD.stages` branch, but no test exercises it. Only the finish path is tested. A later edit to that branch would pass the tests.
- `crates/rmm-db/tests/webhooks.rs` [minor, 60%]: The only `action_run.updated` test finishes a run. That path changes `status`, `stages` and `finished_at` together, so all four conditions in the 0016 trigger fire at once. A run that stays `running` while only `stages` or `result_envelope` changes, which is the case the migration comment names, has no test. If someone narrows that OR-chain, for example by dropping `stages`, every test still passes.

## Fixes Applied
- cycle 1: engineering-senior-developer on F-001, F-002 (partial); checks 14/14 passed
- minor findings: engineering-backend-architect on F-002, F-004 (partial); engineering-senior-developer on F-003 (partial); left as is: none; both findings were fixed. / none unfixed. I used `queued` rather than `running` because no `running` status appears in the migrations.; checks failed (1/14), changes undone

## Cycle Delta
- cycle 1: 2 must-fix, 0 suggestions, 1 deferred, 0 dropped (low confidence)
- cycle 2: 0 must-fix (resolved 2, new 0, unchanged 0), 0 suggestions, 2 deferred, 0 dropped (low confidence)

## Coverage
No coverage data found (looked for coverage/coverage-summary.json, coverage-summary.json, coverage/lcov.info, lcov.info, coverage.xml, coverage/cobertura-coverage.xml, coverage/coverage.xml, coverage.txt, coverage/coverage.txt). Advisory only: run the test suite with coverage to check review.coverage_thresholds.
