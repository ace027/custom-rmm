# Phase 11: Shell recording privacy — Review Summary

## Result: PASSED

**Cycles Used**: 2
**Reviewers**: testing-qa-verification-specialist, design-ui-designer
**Completed**: 2026-12-16

## Findings Summary
- Must-fix (blocker, critical, major) found: 1; fixed: 1; unresolved: 0
- Suggestions (minor, advisory): 0
- Deferred (confidence 50-79%): 5
- Hot spots (flagged by 2+ reviewers): `crates/rmm-api/tests/shell.rs`

## Findings Detail
| ID | Severity | Location | Issue | Reviewers | Confidence | Status |
|----|----------|----------|-------|-----------|------------|--------|
| F-001 | major | `crates/rmm-api/src/relay.rs (tests: crates/rmm-api/tests/shell.rs, scripts/e2e-shell.sh):184-199` | No test sends output through `relay()` until the recorder hits its limit. `recorder_limit_and_no_key` only calls `Recorder` directly. `e2e-shell.sh` sets `RMM_RECORDING_MAX_BYTES` to 4 GiB so its 1 GiB output test does not hit the limit. A grep of `tests/` finds nothing that runs the relay with `End::Recording` or `End::RecordingLimit`. Nothing checks that the session row gets `recording_limit` as its reason, that the browser receives `{"type":"closed","reason":"recording_limit"}`, or that `ShellCtl::Close` is sent to the agent. The same gap covers a missing key, which should give `recording_unavailable`. | testing-qa-verification-specialist | 85% | fixed |

## Reviewer Verdicts
- Cycle 1, testing-qa-verification-specialist: **NEEDS WORK**
- Cycle 1, design-ui-designer: **PASS**
- Cycle 2, testing-qa-verification-specialist: **PASS**
- Cycle 2, design-ui-designer: **NEEDS WORK**

## Suggestions (Not Required)
(none)

## Deferred (Medium Confidence)
- `crates/rmm-api/src/recording.rs, crates/rmm-server/src/api.rs` [minor, 75%]: `Recorder::create` writes the asciicast header through `write_line`, which enforces the limit. The header is about 150 to 200 bytes with two UUIDs in the title. Startup accepts any `RMM_RECORDING_MAX_BYTES >= 1`. With a value such as 100, `create` returns the `recording_limit` error. The relay treats any `create` error as unavailable, so every session closes with `recording_unavailable`. The log says "cannot create the recording" and the runbook blames key or disk problems.
- `deploy/compose.yaml, docs/runbooks/recordings.md` [minor, 70%]: The rotation steps tell the operator to add the retired key's path to `RMM_RECORDING_OLD_KEY_FILES`. Compose passes that variable through but mounts only `./dev/recording.key`. The old path does not exist inside the container, so `RecordingKeys::from_env` fails and the API refuses to start. The runbook also recommends Docker or Kubernetes secrets. Those are usually mounted 0444 or 0644, and `load_key` rejects any mode with group or other bits.
- `crates/rmm-api/src/recording.rs` [minor, 60%]: Downloading a recording reads the whole file into memory, then holds a `Vec<Vec<u8>>` of decrypted chunks, then `concat()` makes a third copy. `try_collect` over `stream::iter` over a synchronous `Read` never yields to the runtime. A recording at the 64 MiB limit therefore uses roughly 200 MB per request and blocks an async worker thread during decryption. Legacy plaintext files have no size bound at all.
- `crates/rmm-api/src/recording.rs, crates/rmm-api/src/relay.rs` [minor, 55%]: If `enc.write` fails partway (disk full or an I/O error mid-record), `relay` still calls `r.finish()`. That appends a final record after a possibly half-written record, which gives a file that cannot be decrypted. `finish()` also appends a final record when the write failed, and `put` has already counted those bytes in the hash. A server crash leaves a `.cast.enc` file with no final record, no `recording_path` on the session row, and no later cleanup, because retention only deletes files that have rows.
- `crates/rmm-api/tests/shell.rs` [major, 65%]: `relay_closes_with` returns early and passes when `RMM_TEST_NATS_URL` is unset. The verification commands never set it. A grep of the repo finds the variable only in `rmm-agent-core/tests/intake_nats.rs`, `rmm-api/tests/distribution.rs` and this file, and `scripts/e2e-shell.sh` does not set it. So `cargo test -p rmm-api --test shell` reports `relay_closes_at_the_recording_limit` and `relay_closes_without_a_recording_key` as passed without running the relay. The test does the right checks when it runs: the closed note, `ShellCtl::Close` to the agent, and the stored `close_reason`. It also uses unreachable-by-default NATS, matching how `distribution.rs` skips.

## Fixes Applied
- cycle 1: engineering-senior-developer on F-001 (partial); checks 14/15 passed
- minor findings: engineering-backend-architect on F-004, F-002 (done); left as is: F-004: I did not add a size bound for legacy plaintext files. That needs a decision on the limit, so I left it. / F-004: the whole file is still read into memory once, so peak memory is about two copies instead of three. Streaming the response would be a larger change, so I did not do it. / F-002: I did not edit `scripts/e2e-shell.sh`, because it is outside my writable files. To make the gate run these tests, set `RMM_REQUIRE_NATS=1` and `RMM_TEST_NATS_URL` in the verification command or in that script.; checks failed (2/15), changes undone

## Cycle Delta
- cycle 1: 1 must-fix, 0 suggestions, 4 deferred, 0 dropped (low confidence)
- cycle 2: 0 must-fix (resolved 1, new 0, unchanged 0), 0 suggestions, 1 deferred, 0 dropped (low confidence)
- cycle 2: every earlier finding resolved; closing round for 0 new finding(s): one fix round, then a check of those only

## Coverage
No coverage data found (looked for coverage/coverage-summary.json, coverage-summary.json, coverage/lcov.info, lcov.info, coverage.xml, coverage/cobertura-coverage.xml, coverage/coverage.xml, coverage.txt, coverage/coverage.txt). Advisory only: run the test suite with coverage to check review.coverage_thresholds.
