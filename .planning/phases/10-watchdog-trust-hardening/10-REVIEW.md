# Phase 10: Watchdog trust hardening — Review Summary

## Result: PASSED

**Cycles Used**: 1
**Reviewers**: testing-qa-verification-specialist, marketing-content-social-strategist
**Completed**: 2026-12-16

## Findings Summary
- Must-fix (blocker, critical, major) found: 0; fixed: 0; unresolved: 0
- Suggestions (minor, advisory): 0
- Deferred (confidence 50-79%): 2
- Hot spots (flagged by 2+ reviewers): none

## Findings Detail
(none)

## Reviewer Verdicts
- Cycle 1, testing-qa-verification-specialist: **NEEDS WORK**
- Cycle 1, marketing-content-social-strategist: **PASS**

## Suggestions (Not Required)
(none)

## Deferred (Medium Confidence)
- `crates/rmm-watchdog/src/state.rs (also crates/rmm-watchdog/src/supervisor.rs)` [major, 70%]: `State::load` returns `Load::Fresh` whenever neither `state.json` nor `state.json.bak` exists, and it does this even when the install is already populated. The watchdog then builds a bootstrap state with `manifest_seq_floor`, `revocations_seq_floor` and `release_seq_floor` all 0. The supervisor treats `Fresh` as unfrozen (`frozen = loaded == Load::Corrupt`). Say both state files are deleted, or lost to a bad restore, on a machine that has `slots/a` or `slots/b` and an accepted manifest at seq 7. The next `check_pending` will accept a validly signed manifest at seq 1 and an old revocation list, and it will install an older release that was already revoked. The test `missing_state_uses_bootstrap_version` only covers an empty root, so it never exercises this case.
- `crates/rmm-watchdog/src/state.rs` [advisory, 50%]: If `state.json` and `state.json.bak` are both absent, `State::load` returns `Load::Fresh` with all floors at 0. Updates are then accepted. This matches the 10-CONTEXT.md decision ("absent file = fresh install, floors 0") and is tested by `absent_state_starts_normally...`. It does not fully meet the stated criterion "a corrupt or missing state file never lowers the floors". An attacker who can delete both files, and who has an old validly signed manifest and release, can reset the floors to 0 and get that release installed.

## Fixes Applied
- minor findings: engineering-backend-architect on F-002 (done); left as is: F-002 (docs part): I did not edit `docs/runbooks/release.md` or the README, because they are outside the writable list. The decision is recorded in the code comment only. / F-002 (optional freeze): I did not treat Fresh as Corrupt when `slots/` already holds a binary. That is a design change, and it would conflict with the 10-CONTEXT.md decision and the existing `absent_state_starts_normally...` test.; checks 13/13 passed, 1 file(s) changed

## Coverage
No coverage data found (looked for coverage/coverage-summary.json, coverage-summary.json, coverage/lcov.info, lcov.info, coverage.xml, coverage/cobertura-coverage.xml, coverage/coverage.xml, coverage.txt, coverage/coverage.txt). Advisory only: run the test suite with coverage to check review.coverage_thresholds.
