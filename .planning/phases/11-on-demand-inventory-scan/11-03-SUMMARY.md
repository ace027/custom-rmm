# Plan 11-03 Summary: End-to-end scan, release path and runbook

## Result
**Status**: Partial
**Wave**: 2
**Agent**: testing-qa-verification-specialist
**Completed**: 2026-12-17
**Failure Class**: BLOCKER — $ bash scripts/e2e-scan.sh (exit 1)

## Agent Selection Rationale

| Candidate | Semantic | Heuristic | Memory | Total | Source |
|-----------|----------|-----------|--------|-------|--------|
| testing-qa-verification-specialist | — | 16 | 2.64 | 18.64 | mandatory |
| engineering-infrastructure-devops | — | 16 | 2.85 | 18.85 | heuristic |
| engineering-senior-developer | — | 16 | 2.03 | 18.03 | heuristic |

- **Task type detected**: quality-review
- **Confidence**: LOW
- **Adapter**: claude-code
- **Model tier**: sonnet

## Completed Tasks
- [ ] Task 1: e2e-scan.sh and CI (partial)
- [x] Task 2: Release path and runbook (done)

## Files Modified
- `.github/workflows/ci.yml`
- `docs/runbooks/dev-windows-agent.md`
- `docs/runbooks/inventory-scan.md`
- `scripts/e2e-scan.sh`

## Verification Results
3/4 verification commands passed (run by Triad after the agent finished).

## Verification Commands
| Command | Exit Code | Result |
|---------|-----------|--------|
| `bash scripts/e2e-scan.sh` | 1 | FAIL |
| `bash scripts/e2e-update.sh` | 0 | PASS |
| `grep -q 'inventory-scan' docs/runbooks/inventory-scan.md` | 0 | PASS |
| `grep -q 'inventory-scan' docs/runbooks/dev-windows-agent.md` | 0 | PASS |

## Key Decisions
- The script waits 65 s after agent start before scanning. Otherwise the agent skips the scan (FORCED_MIN_INTERVAL, 60 s after the startup collect). My first run failed for that reason.
- The runbook states the current behavior: inventory_at moves only when the stored inventory hash differs.

## Issues Encountered
- Root cause: apply_inventory in crates/rmm-db/src/telemetry.rs (lines 210-212) returns early when the hash is unchanged, before the update that sets inventory_at. A forced scan of an unchanged device is therefore invisible through inventory_at. Success criterion 2 cannot pass until that is decided.
- I did not try the other path: a scan that changes the hash. I did not run e2e-scan.sh after resetting inventory_hash in the database.
- Blocked: The fix is in crates/rmm-db (forbidden) and is a server semantics decision.
- BLOCKER: $ bash scripts/e2e-scan.sh (exit 1)

## Escalations
| # | Severity | Type | Decision | Status | Resolution |
|---|----------|------|----------|--------|------------|
| 1 | blocker | architecture/behavior | Should a forced inventory scan bump inventory_at when the inventory hash is unchanged? | approved | Same question as #2: a forced scan now bumps inventory_at (commit 6378759). |
| 2 | blocker | quality | Resolve: $ bash scripts/e2e-scan.sh (exit 1) | approved | User approved the fix: apply_inventory now sets inventory_at when the hash is unchanged (commit 6378759); e2e-scan.sh passes all 3 checks. |

- #1 context: apply_inventory in crates/rmm-db/src/telemetry.rs (lines 210-212) returns early on an equal hash, so inventory_at stays put and the PSA cannot see a scan complete. Options: (a) in the unchanged-hash branch, run `update tenant.device set inventory_at = $at` and still write no event; (b) let the PSA treat the audit row or the command result as completion and drop the inventory_at criterion; (c) make the e2e script change the inventory before scanning, which proves the path but not the unchanged-device case. I recommend (a). It touches crates/ (an rmm-db change plus an ingest test), so it needs a plan amendment or a 11-01/11-02 follow-up.
- #2 context: Verification failed (bash scripts/e2e-scan.sh); a BLOCKER is not auto-fixed.

## Handoff Context
- **Key outputs**: .github/workflows/ci.yml; docs/runbooks/dev-windows-agent.md; docs/runbooks/inventory-scan.md; scripts/e2e-scan.sh
- **Decisions made**: The script waits 65 s after agent start before scanning. Otherwise the agent skips the scan (FORCED_MIN_INTERVAL, 60 s after the startup collect). My first run failed for that reason.; The runbook states the current behavior: inventory_at moves only when the stored inventory hash differs.
- **Open questions**: (none)
- **Conventions established**: Once the server decision below is made, rerun bash scripts/e2e-scan.sh. Checks (2) and (3) are untested.; If the server starts bumping inventory_at, update the "Observing completion" paragraph in inventory-scan.md.

## Requirements Covered
- REQ-12

### Failed verification output
`bash scripts/e2e-scan.sh`
```
m:[0m test platform enabled: services are simulated
[2m2026-12-17T16:27:43.187961Z[0m [32m INFO[0m [2mrmm_agent[0m[2m:[0m no watchdog root: updates are disabled
[2m2026-12-17T16:27:43.194013Z[0m [33m WARN[0m [2mrmm_agent_core::telemetry[0m[2m:[0m outbox drain incomplete [3msent[0m[2m=[0m0 [3mfailed[0m[2m=[0m1
[2m2026-12-17T16:27:44.138173Z[0m [32m INFO[0m [2masync_nats::connector[0m[2m:[0m connected successfully [3mserver[0m[2m=[0m8080 [3mmax_payload[0m[2m=[0m1048576
[2m2026-12-17T16:27:44.138479Z[0m [32m INFO[0m [2masync_nats[0m[2m:[0m event: connected
[2m2026-12-17T16:27:44.138636Z[0m [32m INFO[0m [2mrmm_agent[0m[2m:[0m nats connected
[2m2026-12-17T16:27:44.140594Z[0m [32m INFO[0m [2mrmm_agent_core::commands[0m[2m:[0m bound to command consumer [3mconsumer[0m[2m=[0magent_802381b0-a059-4378-a084-ecc730af0671
[2m2026-12-17T16:27:44.187091Z[0m [32m INFO[0m [2mrmm_agent_core::refresh[0m[2m:[0m release offered [3mversion[0m[2m=[0m0.0.1 [3mseq[0m[2m=[0m1797524644819472356
[2m2026-12-17T16:28:48.385515Z[0m [32m INFO[0m [2mrmm_agent_core::commands[0m[2m:[0m collect command accepted [3mcmd_id[0m[2m=[0mccf3981db104ba954a2481cc41f23c97 [3mkind[0m[2m=[0minventory
[2m2026-12-17T16:28:48.385603Z[0m [32m INFO[0m [2mrmm_agent_core::commands[0m[2m:[0m command finished [3mcmd_id[0m[2m=[0mccf3981db104ba954a2481cc41f23c97 [3moutcome[0m[2m=[0mSucceeded [3mreason[0m[2m=[0mNone

```

## Token Usage
13 requests, 626123 input tokens (573558 cached), 11338 output tokens, $0.3595
