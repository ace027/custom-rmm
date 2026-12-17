# Phase 7: Catalog read and on-behalf-of actions — Review Summary

## Result: PASSED

**Cycles Used**: 2
**Reviewers**: testing-qa-verification-specialist, design-ui-designer
**Completed**: 2026-12-17

## Findings Summary
- Must-fix (blocker, critical, major) found: 1; fixed: 1; unresolved: 0
- Suggestions (minor, advisory): 1
- Deferred (confidence 50-79%): 2
- Hot spots (flagged by 2+ reviewers): `crates/rmm-api/src/actions.rs`

## Findings Detail
| ID | Severity | Location | Issue | Reviewers | Confidence | Status |
|----|----------|----------|-------|-----------|------------|--------|
| F-001 | major | `crates/rmm-api/src/actions.rs:491-533` | An OBO technician can issue an action, but they cannot read its result. `issue_action` returns 202 with a `cmd_id`. `IssueResponse` tells the caller to poll `GET /api/v1/action-runs/{cmd_id}`. That route uses `RequireRole<Admin>` with the fixed scope `Scope::Service("admin-actions")`. A PSA technician with only `RMM.Technician` gets 403 for a run they just started. `/api/v1/action-runs` (the list) needs `client_id` and `device_id`, so it does not replace a lookup by id. `read_run` already takes a `scope` argument, so the scoped version only needs a different extractor. | testing-qa-verification-specialist | 85% | fixed |
| F-002 | advisory | `crates/rmm-api/src/actions.rs:599-613` | F-001 is fixed. `get_action_run` takes `Caller`, requires a user with Admin or Technician, and calls `read_run` with `caller.scope`. The route is registered at `lib.rs:294` and is in the OpenAPI list at `lib.rs:169`. `obo_actions.rs:336-363` covers an in-scope technician (200), an out-of-scope run (404) and the Integration identity (403). I did not run the build or tests. This finding changes nothing. | testing-qa-verification-specialist, design-ui-designer | 85% | deferred |

## Reviewer Verdicts
- Cycle 1, testing-qa-verification-specialist: **NEEDS WORK**
- Cycle 1, design-ui-designer: **PASS**
- Cycle 2, testing-qa-verification-specialist: **PASS**
- Cycle 2, design-ui-designer: **PASS**

## Suggestions (Not Required)
- F-002 `crates/rmm-api/src/actions.rs`: F-001 is fixed. `get_action_run` takes `Caller`, requires a user with Admin or Technician, and calls `read_run` with `caller.scope`. The route is registered at `lib.rs:294` and is in the OpenAPI list at `lib.rs:169`. `obo_actions.rs:336-363` covers an in-scope technician (200), an out-of-scope run (404) and the Integration identity (403). I did not run the build or tests. This finding changes nothing. (fix: None.)

## Deferred (Medium Confidence)
- `crates/rmm-api/src/catalog.rs` [minor, 60%]: The listing decodes stored envelopes without checking revocation or the current trust state. A definition that is revoked after upload still appears in the catalog. `issue_command_as` re-runs `check_definition` and returns 422 "definition is revoked" for it.
- `crates/rmm-api/src/actions.rs` [minor, 60%]: `IssueResponse.cmd_id` says to poll `/api/v1/action-runs/{cmd_id}`. That route uses `RequireRole<Admin>` and `Scope::Service("admin-actions")`. A technician OBO token, or an Integration app token, that issues an action gets a `cmd_id` and then gets 403 when it polls it. The only scoped read is the list endpoint in `history.rs`. The `read_run(scope)` function is already scope-aware, but `get_action_run` does not pass it the caller's scope.

## Fixes Applied
- cycle 1: engineering-backend-architect on F-001 (done); checks 8/9 passed
- minor findings: engineering-backend-architect on F-002, F-002, F-003 (done); left as is: F-002 [advisory] and F-003: already fixed. `get_action_run` takes `Caller`, allows Admin and Technician users, and calls `read_run` with `caller.scope`. The 403 text in the utoipa path is already updated.; checks failed (1/9), changes undone

## Cycle Delta
- cycle 1: 1 must-fix, 0 suggestions, 2 deferred, 0 dropped (low confidence)
- cycle 2: 0 must-fix (resolved 1, new 0, unchanged 0), 1 suggestions, 0 deferred, 0 dropped (low confidence)

## Coverage
No coverage data found (looked for coverage/coverage-summary.json, coverage-summary.json, coverage/lcov.info, lcov.info, coverage.xml, coverage/cobertura-coverage.xml, coverage/coverage.xml, coverage.txt, coverage/coverage.txt). Advisory only: run the test suite with coverage to check review.coverage_thresholds.
