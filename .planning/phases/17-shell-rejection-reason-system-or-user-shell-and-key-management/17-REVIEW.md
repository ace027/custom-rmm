# Phase 17: Shell rejection reason, SYSTEM or user shell, and key management — Review Summary

## Result: PASSED

**Cycles Used**: 1
**Reviewers**: testing-qa-verification-specialist, engineering-laravel-specialist
**Completed**: 2026-12-21

## Findings Summary
- Must-fix (blocker, critical, major) found: 0; fixed: 0; unresolved: 0
- Suggestions (minor, advisory): 0
- Deferred (confidence 50-79%): 3
- Hot spots (flagged by 2+ reviewers): none

## Findings Detail
(none)

## Reviewer Verdicts
- Cycle 1, testing-qa-verification-specialist: **PASS**
- Cycle 1, engineering-laravel-specialist: **NEEDS WORK**

## Suggestions (Not Required)
(none)

## Deferred (Medium Confidence)
- `crates/rmm-server/src/results.rs (with crates/rmm-api/src/relay.rs)` [major, 60%]: `shell_refusal` only recognises a rejection that carries a failed `precheck` stage with `{"status":"rejected"}`. That stage exists only when `verify_shell_open` or `ShellManager::open` fails. Other refusals come from `check_command` and arrive as a plain `executor::rejected` result with no stages. These include a stale trust manifest (`StaleTrust`), an expired command, a command-level replay and a bad command signature. The server then finds no session by command id and no `action_run` row, counts it as `unknown_cmd` and terminates it, so the session stays `opening`. The relay polls only for `status == 'rejected'` and has no deadline shorter than `max_duration + 30s`, which can be up to 4 h 30 s. In this case the technician's browser shows nothing for hours and gets no `closed` frame.
- `crates/rmm-api/src/shell.rs` [major, 60%]: `open_session` calls `set_open_cmd` and moves the session to `opening` inside the transaction. It publishes the signed `ShellOpen` to NATS and only then calls `tx.commit()` (line 579). The agent's refusal result can reach `results.rs` before that commit. `reject_shell_by_cmd` (crates/rmm-db/src/shell.rs:549) then matches no row, because `open_cmd_id` is not visible yet. The code falls through to `action_run`, finds nothing, and returns `Verdict::Term` (results.rs:230-241), so the refusal is dropped for good. The session stays `opening` and the browser relay never sees the rejection. It waits until `max_duration` plus 30s, which can be up to 4 hours. This is the same kind of race issue #16 describes. It only occurs when the agent is online and answers within the few milliseconds before the API commit.
- `crates/rmm-api/src/relay.rs` [minor, 60%]: The refusal is checked once before the recorder exists (line 180) and then polled every second in the loop. When the poll catches a refusal (`End::Rejected`), the `Recorder` has already been created and subscribed. The code then calls `r.finish()` and `mark_closed(..., recording)`. `mark_closed` runs `set_recording` even though `update_shell_status` matches no row, because the status is already `rejected`. A header-only recording file is written to disk and its hash and path are stored on a session that never ran a shell.

## Fixes Applied
- minor findings: engineering-backend-architect on F-002, F-003 (partial); left as is: F-002 not fixed. The suggested fix is in crates/rmm-server/src/results.rs (return a retry verdict when reject_shell_by_cmd matches no row), which is outside my writable files. / The alternative fix (commit open_cmd_id and the opening status before publishing, then revert to pending if the publish fails) changes the single-use grant flow in shell.rs. That is a design decision, so I left it.; checks 13/13 passed, 1 file(s) changed

## Coverage
No coverage data found (looked for coverage/coverage-summary.json, coverage-summary.json, coverage/lcov.info, lcov.info, coverage.xml, coverage/cobertura-coverage.xml, coverage/coverage.xml, coverage.txt, coverage/coverage.txt). Advisory only: run the test suite with coverage to check review.coverage_thresholds.

## After the review
- F-002 fixed: a shell refusal that arrives before the API commits its session is redelivered for up to 30 s (results.rs), with a test. Full workspace suite against TimescaleDB: 819 passed.
