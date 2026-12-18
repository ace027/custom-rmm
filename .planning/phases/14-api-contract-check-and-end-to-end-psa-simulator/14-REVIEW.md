# Phase 14: API contract check and end-to-end PSA simulator — Review Summary

## Result: PASSED

**Cycles Used**: 2
**Reviewers**: testing-qa-verification-specialist, testing-api-tester, engineering-infrastructure-devops
**Evaluators**: code-quality, integration, business-logic
**Completed**: 2026-12-18

## Findings Summary
- Must-fix (blocker, critical, major) found: 2; fixed: 2; unresolved: 0
- Suggestions (minor, advisory): 1
- Deferred (confidence 50-79%): 5
- Hot spots (flagged by 2+ reviewers): `scripts/check-openapi-compat.py`, `.github/workflows/ci.yml`, `scripts/e2e-psa.sh`, `scripts/test-openapi-compat.sh`, `docs/dev-environment.md`

## Findings Detail
| ID | Severity | Location | Issue | Reviewers | Confidence | Status |
|----|----------|----------|-------|-----------|------------|--------|
| F-001 | critical | `scripts/check-openapi-compat.py:62-100` | `schema()` never descends into `oneOf` or `anyOf` variants. It only compares their count (lines 80-82). The spec wraps nullable objects as `oneOf: [{type: null}, {$ref}]`. That is the only route to `AgentBody` (via `DeviceItem.agent`) and to `LatestRelease` (via `Rollout.latest_release`). I deleted the first property of `AgentBody`, then of `LatestRelease`, and ran the checker on each. Both runs printed `openapi: additive-only` and exited 0. Type changes, enum value removals and required-flag changes inside those variants are also missed. A variant swapped for another with the same count passes as well. | testing-qa-verification-specialist, evaluator:code-quality, evaluator:integration, evaluator:business-logic | 95% | fixed |
| F-002 | major | `scripts/test-openapi-compat.sh:31-65` | The self-test covers only a removed path, a removed response property, a response property that became optional, a request property that became required, and an enum value removed from a synthetic `Probe` schema. Three kinds of mutation are not tested: - a removed HTTP method, a removed parameter, a removed response code, or a type change - a removal inside a nullable `oneOf` (Finding 1) - a renamed nested field No test would have caught Finding 1. | evaluator:code-quality, evaluator:integration, evaluator:business-logic | 80% | fixed |
| F-003 | advisory | `scripts/check-openapi-compat.py, scripts/test-openapi-compat.sh` | None. This entry only records the PASS. | testing-api-tester | 90% | deferred |

## Reviewer Verdicts
- Cycle 1, testing-qa-verification-specialist: **NEEDS WORK**
- Cycle 1, testing-api-tester: **PASS**
- Cycle 1, engineering-infrastructure-devops: **PASS**
- Cycle 1, evaluator:code-quality: **NEEDS WORK**
- Cycle 1, evaluator:integration: **NEEDS WORK**
- Cycle 1, evaluator:business-logic: **NEEDS WORK**
- Cycle 2, testing-qa-verification-specialist: **PASS**
- Cycle 2, testing-api-tester: **PASS**
- Cycle 2, engineering-infrastructure-devops: **PASS**
- Cycle 2, evaluator:integration: **PASS**

## Suggestions (Not Required)
- F-003 `scripts/check-openapi-compat.py, scripts/test-openapi-compat.sh`: None. This entry only records the PASS. (fix: n/a)

## Deferred (Medium Confidence)
- `.github/workflows/ci.yml` [minor, 60%]: On push events the base is `HEAD^`. If `git show "$base:docs/openapi.json"` fails for any reason (no parent, or the file is missing), the step prints a message and exits 0. A multi-commit push is checked only against its last commit.
- `scripts/e2e-psa.sh` [minor, 60%]: The step (6) verifier re-opens `hooks.jsonl` and calls `json.loads` on every line each second. The receiver appends lines concurrently, so the verifier can read a half-written line and raise `JSONDecodeError`. A delivery with no `webhook-*` headers would raise `KeyError`, and so would a body with no `type` key (`b["type"]`). Any of these exceptions exits the python process non-zero, which the script reports as "(6) no verified delivery". The file handle is also never closed.
- `docs/dev-environment.md` [minor, 65%]: The docs say `dev-token --app <APP_ID> [--role RMM.Integration]`, which implies the role is optional. The `--role` default is `RMM.Admin` (main.rs line 46), so `--app` alone mints an app token carrying the Admin role.
- `crates/rmm-server/src/main.rs` [minor, 60%]: `dev-token --app <ID>` without `--role` mints an app token holding `RMM.Admin`, because that is the default role. The help text says it "needs the integration role". `docs/dev-environment.md` line 275 writes `[--role RMM.Integration]` as if that were the default.
- `scripts/test-openapi-compat.sh` [minor, 55%]: Both nullable-`oneOf` tests mutate only `AgentBody.version`, which is reached through `DeviceItem.agent`. Nothing mutates `LatestRelease`, which is reached through `Rollout.latest_release`. Nothing tests an enum removal or a type change inside a `oneOf` variant either. The checker recurses correctly for these cases today. A later change to the variant pairing (`vkey`, line 87) could break one route without any test failing.

## Fixes Applied
- cycle 1: engineering-backend-architect on F-001 (done); engineering-senior-developer on F-002 (done); checks 18/18 passed
- minor findings: engineering-infrastructure-devops on F-002 (done); engineering-senior-developer on F-003, F-005, F-004 (done); engineering-backend-architect on F-006 (done); checks 18/18 passed, 5 file(s) changed

## Cycle Delta
- cycle 1: 2 must-fix, 0 suggestions, 4 deferred, 0 dropped (low confidence)
- cycle 2: 0 must-fix (resolved 2, new 0, unchanged 0), 1 suggestions, 1 deferred, 0 dropped (low confidence)

## Coverage
No coverage data found (looked for coverage/coverage-summary.json, coverage-summary.json, coverage/lcov.info, lcov.info, coverage.xml, coverage/cobertura-coverage.xml, coverage/coverage.xml, coverage.txt, coverage/coverage.txt). Advisory only: run the test suite with coverage to check review.coverage_thresholds.
