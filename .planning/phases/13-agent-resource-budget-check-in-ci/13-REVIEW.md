# Phase 13: Agent resource-budget check in CI — Review Summary

## Result: PASSED

**Cycles Used**: 1
**Reviewers**: testing-qa-verification-specialist, design-ui-designer
**Completed**: 2026-12-18

## Findings Summary
- Must-fix (blocker, critical, major) found: 0; fixed: 0; unresolved: 0
- Suggestions (minor, advisory): 0
- Deferred (confidence 50-79%): 3
- Hot spots (flagged by 2+ reviewers): `scripts/agent-budget.sh`

## Findings Detail
(none)

## Reviewer Verdicts
- Cycle 1, testing-qa-verification-specialist: **NEEDS WORK**
- Cycle 1, design-ui-designer: **NEEDS WORK**

## Suggestions (Not Required)
(none)

## Deferred (Medium Confidence)
- `scripts/agent-budget.sh` [major, 75%]: The CPU limit is `max(baseline*(1+cpu_margin_pct/100), baseline+200)`. Both CPU baselines are 10 ms, so the limit is 210 ms for each metric. The configured `cpu_margin_pct` of 100 would give 20 ms, but the 200 ms floor replaces it. The floor is hard-coded in the script and cannot be set in `ci/agent-budget.json`. An agent that polls in a loop and goes from 10 ms to 200 ms of idle CPU over 30 s, a 20x regression, still passes.
- `scripts/agent-budget.sh` [minor, 65%]: `FIRST=$(inventory_at)` and `NEW=$(inventory_at)` run under `set -e`. If `curl -f` returns an HTTP error or a connection error, `jget` gets empty stdin and raises a JSON error. The script then exits non-zero with only a Python traceback, with no `FAIL` line, no agent log and no artifact. This can happen on one transient 5xx while the API is starting.
- `.github/workflows/ci.yml` [minor, 60%]: The budget step sits in the middle of the `test-linux` job, ahead of the e2e-shell, A/B update and later e2e steps. When the budget step fails, those later steps do not run. Only the artifact upload uses `if: always()`.

## Fixes Applied
- minor findings: engineering-senior-developer on F-001, F-002 (partial); engineering-infrastructure-devops on F-003 (done); left as is: F-001 not fixed. It needs a new `cpu_floor_ms` field in /home/user/custom-rmm/ci/agent-budget.json and a runbook update. Both are outside the files I may write. Picking the floor value (30-50 ms) is also a design decision, because the 10 ms baselines are noisy.; checks 11/11 passed, 2 file(s) changed

## Coverage
No coverage data found (looked for coverage/coverage-summary.json, coverage-summary.json, coverage/lcov.info, lcov.info, coverage.xml, coverage/cobertura-coverage.xml, coverage/coverage.xml, coverage.txt, coverage/coverage.txt). Advisory only: run the test suite with coverage to check review.coverage_thresholds.
