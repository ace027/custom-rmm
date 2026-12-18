# Phase 11: On-demand inventory scan — Review Summary

## Result: PASSED

**Cycles Used**: 2
**Reviewers**: testing-qa-verification-specialist, engineering-frontend-developer, engineering-infrastructure-devops
**Evaluators**: code-quality, integration, business-logic
**Completed**: 2026-12-17

## Findings Summary
- Must-fix (blocker, critical, major) found: 2; fixed: 2; unresolved: 0
- Suggestions (minor, advisory): 0
- Deferred (confidence 50-79%): 10
- Hot spots (flagged by 2+ reviewers): `crates/rmm-agent-core/src/telemetry.rs`, `crates/rmm-api/src/scan.rs`, `scripts/e2e-scan.sh`

## Findings Detail
| ID | Severity | Location | Issue | Reviewers | Confidence | Status |
|----|----------|----------|-------|-----------|------------|--------|
| F-001 | critical | `crates/rmm-agent-core/src/telemetry.rs:556-562` | `send_inventory` calls `trigger.mark_collected` on every run. That includes the scheduled change check, which runs every 5 minutes and sends nothing when the hash is unchanged. A forced scan that arrives within 60 s of any scheduled check or startup collect hits `should_collect == false`. The agent logs "coalesced" at debug level and sends no inventory. The command has already returned `Outcome::Succeeded`, and the API has already answered 202 and used up the device's rate-limit slot. `scripts/e2e-scan.sh` sleeps until 65 s after agent start so that it avoids this case. | testing-qa-verification-specialist, evaluator:code-quality, evaluator:business-logic | 90% | fixed |
| F-002 | major | `crates/rmm-agent-core/src/telemetry.rs (also crates/rmm-agent-core/src/commands.rs):557-563` | A forced scan that arrives less than 60 s after any collect is dropped (`inventory scan coalesced`, debug log only). The agent never defers or retries it. `handle_with` has already returned a `Succeeded` result, and the API has already answered 202. `mark_collected` also runs on every scheduled 5-minute check and on the startup collect. The API limiter is per device, with its own 60 s window that starts at the API call. A technician's scan can therefore be accepted end to end and then silently produce no `inventory_at` change. | evaluator:integration | 80% | fixed |

## Reviewer Verdicts
- Cycle 1, testing-qa-verification-specialist: **NEEDS WORK**
- Cycle 1, engineering-frontend-developer: **PASS**
- Cycle 1, engineering-infrastructure-devops: **PASS**
- Cycle 1, evaluator:code-quality: **NEEDS WORK**
- Cycle 1, evaluator:integration: **NEEDS WORK**
- Cycle 1, evaluator:business-logic: **NEEDS WORK**
- Cycle 2, testing-qa-verification-specialist: **PASS**
- Cycle 2, engineering-frontend-developer: **PASS**
- Cycle 2, engineering-infrastructure-devops: **PASS**
- Cycle 2, evaluator:code-quality: **PASS**
- Cycle 2, evaluator:integration: **PASS**

## Suggestions (Not Required)
(none)

## Deferred (Medium Confidence)
- `crates/rmm-api/src/scan.rs` [major, 60%]: There is no check that the active agent's version supports `Collect`. For an older agent the API signs and publishes the command and returns 202. The agent rejects it as unknown, and the 60 s slot is spent. `docs/runbooks/inventory-scan.md` line 42 only says old agents "reject the command".
- `crates/rmm-api/src/scan.rs` [minor, 60%]: The handler and `issue_scan` write no `tracing` event and bump no metric for an accepted scan, a 429 rate-limit hit, or a 409 (no active agent or disabled client). The only log lines are error and warn in the NATS paths. An operator who asks "why did the technician's scan do nothing?" has to read audit rows. A 429 or 409 leaves no trace anywhere. The agent logs the `cmd_id` at info (commands.rs:506), but the server never logs it, so the two sides can't be joined in logs.
- `crates/rmm-api/src/scan.rs` [minor, 60%]: The rate limit is an in-process map. With more than one API replica the per-device limit multiplies by the replica count. The limiter also checks only the device ID and ignores the caller. The code comment admits this (`shortcut:`).
- `crates/rmm-agent-core/src/telemetry.rs` [major, 75%]: The agent-side tests cover only `InventoryTrigger` in isolation: the 60 s limit and request coalescing. Nothing tests the telemetry loop. No test checks that a forced request after a scheduled collect produces a send, or that the `Notify` wake-up reaches `send_inventory` with `resend_after = None`. `tests/collect.rs` stops at `agent.inventory.notified()`.
- `scripts/e2e-scan.sh` [minor, 55%]: The e2e agent is a debug build (`cargo build` without `--release`). The criterion asks for the release build and update path to be verified with resource use inside the budget. The memory check is only a VmRSS ratio of at most 2x between before and after a single scan, on a debug binary. No absolute budget and no CPU or time check is applied. The release build is not exercised.
- `scripts/e2e-scan.sh` [minor, 55%]: The e2e script waits 65 s so it never hits the agent's 60 s coalescing window. It tests only the memory ratio (at most 2x the VmRSS after the first inventory), not an absolute budget. The only release-path evidence in scope is the existing `e2e-update.sh` step. The script builds a debug agent (`target/debug/rmm-agent`), not the release build named in criterion 3.
- `.github/workflows/ci.yml` [major, 75%]: CI never builds or tests a release-profile agent with this change. The Windows build is debug, and `e2e-scan.sh` runs `cargo build` for the debug binary. The update path is covered only by the existing `e2e-update.sh`, which does not carry a `Collect`. Nothing checks that an agent that has just updated to the new release accepts `Collect`.
- `crates/rmm-api/tests/scan.rs` [minor, 55%]: There are no tests for a disabled client returning 409, a failed publish releasing the slot, or the `Retry-After` value across expiry. The limiter is a process-wide static that is not reset between tests.
- `crates/rmm-agent-core/src/telemetry.rs` [minor, 60%]: The forced path calls `mark_collected` before `send_inventory`. If `spawn_blocking(collect::inventory)` panics, `send_inventory` returns silently with no log. If `publisher.enqueue` returns false, it also returns silently. In both cases the forced scan sends nothing, yet the 60 s window is consumed. A repeat request inside that window is deferred rather than run at once. The 202 response has already been sent, so the technician sees no `inventory_at` change and nothing in the logs says why.
- `crates/rmm-agent-core/src/telemetry.rs` [minor, 70%]: The tests cover `InventoryTrigger` in isolation. Nothing covers the F-001 fix in `run_telemetry_with_health`. No test sends a scheduled check followed by a forced request inside 60 s and asserts that an inventory is still published. No test covers the deferred branch firing at the end of the window. `scheduled_collect_does_not_block_forced` only asserts the initial state of a fresh trigger, so it would still pass if `send_inventory` called `mark_collected` again.

## Fixes Applied
- cycle 1: engineering-backend-architect on F-001 (done); engineering-senior-developer on F-002 (done); checks 12/15 passed
- minor findings: engineering-backend-architect on F-002, F-003, F-004, F-005, F-010 (partial); engineering-senior-developer on F-006, F-008 (partial); engineering-infrastructure-devops on F-009 (partial); left as is: F-002: not fixed. The API has no known first-Collect version to compare against, and choosing the 409 or documenting the behaviour is a design decision. The runbook is outside my writable files. / F-004: not fixed. Moving the limiter to the DB or NATS KV is a design change. The code already carries a `shortcut:` comment, and the runbook is outside my writable files. / F-005: not fixed. `run_telemetry_with_health` takes a real `async_nats::Client` and `Publisher`, so testing the loop needs a refactor to make the publisher injectable. That is a larger change. / F-010: partly wrong, partly not fixed. The disabled-client 409 is already tested in `scope_roles_and_conflicts` (tests/scan.rs:260-263). Testing slot release after a publish error needs a NATS client, and the tests build `AppState` with `None`. Making `SCAN_INTERVAL` and the limiter injectable is a design change. / F-006 (CPU/time check, signed-release flow run): no CPU or time budget exists in the repo (REQ-14 gives ~5.7 MB idle and <0.5% CPU on Windows only). The signed-release run with Collect needs the release YubiKey, so it is outside a script fix. / F-006/F-008 (50 MB ceiling): this is my choice, taken from the 50 MB memory bound in the shell e2e plans. No Linux baseline is recorded, so someone should tighten it once one is measured. / F-008 (scan shortly after a collect): this needs a design decision on the coalescing window ("Finding 1") and was not added. The script still waits 65 s to avoid the 60 s window. / F-009 (scan e2e uses a debug binary): wrong. /home/user/custom-rmm/scripts/e2e-scan.sh line 52 already runs `cargo build --release` and line 53 uses `target/release/rmm-agent`. / F-009 (memory check is debug against itself, no fixed budget): wrong. Line 27 sets `RSS_CEILING_KB=51200`, and line 171 enforces it on the release binary. The 2x check at line 170 is only additional. / F-009 (update then Collect, release path): not fixed. It means extending /home/user/custom-rmm/scripts/e2e-update.sh, which is outside the files I may write. It also builds debug binaries (lines 145-147) and sends no Collect. This needs a decision on how to build the signed release and extend that script.; checks failed (4/15), changes undone

## Cycle Delta
- cycle 1: 2 must-fix, 0 suggestions, 8 deferred, 0 dropped (low confidence)
- cycle 2: 0 must-fix (resolved 2, new 0, unchanged 0), 0 suggestions, 2 deferred, 0 dropped (low confidence)

## Coverage
No coverage data found (looked for coverage/coverage-summary.json, coverage-summary.json, coverage/lcov.info, lcov.info, coverage.xml, coverage/cobertura-coverage.xml, coverage/coverage.xml, coverage.txt, coverage/coverage.txt). Advisory only: run the test suite with coverage to check review.coverage_thresholds.
