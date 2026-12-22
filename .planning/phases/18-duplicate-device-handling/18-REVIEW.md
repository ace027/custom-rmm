# Phase 18: Duplicate device handling — Review Summary

## Result: PASSED

**Cycles Used**: 2
**Reviewers**: testing-qa-verification-specialist, engineering-senior-developer
**Completed**: 2026-12-22

## Findings Summary
- Must-fix (blocker, critical, major) found: 1; fixed: 1; unresolved: 0
- Suggestions (minor, advisory): 1
- Deferred (confidence 50-79%): 1
- Hot spots (flagged by 2+ reviewers): `crates/rmm-db/src/repo.rs`

## Findings Detail
| ID | Severity | Location | Issue | Reviewers | Confidence | Status |
|----|----------|----------|-------|-----------|------------|--------|
| F-001 | major | `crates/rmm-db/src/repo.rs:560-600` | `merge_device` does not check which agent is newer. It supersedes every live agent of the original, even one that enrolled after the duplicate being merged. Case: a machine is reinstalled twice while the original still counts as recently seen, giving held devices A (older, dead agent) and B (newer, live agent), both pointing at the original. The admin merges B, then merges A to clear the leftover row. The second merge supersedes and kicks B's live agent and activates A's dead one. | testing-qa-verification-specialist, engineering-senior-developer | 90% | fixed |
| F-002 | minor | `crates/rmm-db/src/repo.rs:519-522` | A merge copies only `hostname` from the duplicate. Case: a Windows machine is reimaged to Linux on the same hardware, held for review, then merged. The original keeps `os_family = 'windows'`, while the moved agent's inventory writes a Linux `os_version`. `os_family` is only set by `insert_device`, and the inventory update never changes it. | engineering-senior-developer | 80% | deferred |

## Reviewer Verdicts
- Cycle 1, testing-qa-verification-specialist: **NEEDS WORK**
- Cycle 1, engineering-senior-developer: **PASS**
- Cycle 2, testing-qa-verification-specialist: **PASS**
- Cycle 2, engineering-senior-developer: **PASS**

## Suggestions (Not Required)
- F-002 `crates/rmm-db/src/repo.rs`: A merge copies only `hostname` from the duplicate. Case: a Windows machine is reimaged to Linux on the same hardware, held for review, then merged. The original keeps `os_family = 'windows'`, while the moved agent's inventory writes a Linux `os_version`. `os_family` is only set by `insert_device`, and the inventory update never changes it. (fix: Add `os_family` to the locked `select`, and set it in the same `update tenant.device` that sets `hostname`.)

## Deferred (Medium Confidence)
- `crates/rmm-api/src/enroll.rs` [minor, 70%]: The new row lock re-reads only `status`, not the device's newest agent. Case: a reattach matches original O with old agent X, and an admin merges a held duplicate into O before the lock is taken. The merge supersedes X and moves agent Y to O as `active`. The reattach then finds O still `active`, supersedes X again and adds agent Z. O now has two active agents, Y and Z.

## Fixes Applied
- cycle 1: engineering-backend-architect on F-001 (done); checks 9/9 passed
- minor findings: engineering-backend-architect on F-002, F-003 (done); checks 9/9 passed, 3 file(s) changed

## Cycle Delta
- cycle 1: 1 must-fix, 1 suggestions, 1 deferred, 0 dropped (low confidence)
- cycle 2: 0 must-fix (resolved 1, new 0, unchanged 0), 0 suggestions, 0 deferred, 0 dropped (low confidence)

## Coverage
No coverage data found (looked for coverage/coverage-summary.json, coverage-summary.json, coverage/lcov.info, lcov.info, coverage.xml, coverage/cobertura-coverage.xml, coverage/coverage.xml, coverage.txt, coverage/coverage.txt). Advisory only: run the test suite with coverage to check review.coverage_thresholds.
