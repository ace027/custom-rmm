# Plan 14-03 Summary: End-to-end PSA simulator

## Result
**Status**: Complete
**Wave**: 2
**Agent**: testing-qa-verification-specialist
**Completed**: 2026-12-18

## Agent Selection Rationale

| Candidate | Semantic | Heuristic | Memory | Total | Source |
|-----------|----------|-----------|--------|-------|--------|
| testing-qa-verification-specialist | — | 17 | 2.81 | 19.81 | mandatory |
| engineering-infrastructure-devops | — | 18 | 3.13 | 21.13 | heuristic |
| engineering-senior-developer | — | 14 | 2.03 | 16.03 | heuristic |

- **Task type detected**: quality-review
- **Confidence**: LOW
- **Adapter**: claude-code
- **Model tier**: sonnet

## Completed Tasks
- [x] Task 1: Simulator (done)
- [x] Task 2: CI and runbook (done)

## Files Modified
- `.github/workflows/ci.yml`
- `docs/runbooks/psa-simulator.md`
- `scripts/e2e-psa.sh`

## Verification Results
4/4 verification commands passed (run by Triad after the agent finished).

## Verification Commands
| Command | Exit Code | Result |
|---------|-----------|--------|
| `bash scripts/e2e-psa.sh` | 0 | PASS |
| `grep -q 'scripts/e2e-psa.sh' .github/workflows/ci.yml` | 0 | PASS |
| `bash -n scripts/e2e-psa.sh` | 0 | PASS |
| `grep -q 'RMM_NOTIFY_DEV_RECEIVER_HOSTS' docs/runbooks/psa-simulator.md` | 0 | PASS |

## Key Decisions
- The API accepts only https webhook URLs (crates/rmm-api/src/webhooks.rs check_url), and the dev receiver bypass applies only at delivery. The script therefore creates the subscription with an https URL, then rewrites msp.webhook_subscription.url to http via psql.
- The OBO token uses RMM.Admin rather than Technician, which would need a technician_client assignment.
- Restore on exit is `docker compose up -d --wait api notify` without the script's env vars, so both services return to the deploy/.env settings.
- Check (5) requires the run to end succeeded. The audit row is action.issue, with detail.via equal to the app id.

## Issues Encountered
- Without a DB rewrite, the PSA-facing API cannot register the plain-http dev receiver. The rewrite is a script workaround.

## Escalations
(none)

## Handoff Context
- **Key outputs**: .github/workflows/ci.yml; docs/runbooks/psa-simulator.md; scripts/e2e-psa.sh
- **Decisions made**: The API accepts only https webhook URLs (crates/rmm-api/src/webhooks.rs check_url), and the dev receiver bypass applies only at delivery. The script therefore creates the subscription with an https URL, then rewrites msp.webhook_subscription.url to http via psql.; The OBO token uses RMM.Admin rather than Technician, which would need a technician_client assignment.; Restore on exit is `docker compose up -d --wait api notify` without the script's env vars, so both services return to the deploy/.env settings.; Check (5) requires the run to end succeeded. The audit row is action.issue, with detail.via equal to the app id.
- **Open questions**: (none)
- **Conventions established**: Only run on port 8443. I did not run the script on 443 or in CI.; The script leaves the dev stack running.; It adds a client e2e-psa-<tag> and an agent to the dev DB on each run.

## Requirements Covered
- REQ-15

## Token Usage
19 requests, 1211202 input tokens (1136921 cached), 16480 output tokens, $0.5779
