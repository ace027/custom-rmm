---
phase: 14-api-contract-check-and-end-to-end-psa-simulator
compacted: 2026-12-18
original_summaries: [14-01-SUMMARY.md, 14-02-SUMMARY.md, 14-03-SUMMARY.md]
requirements_satisfied: [REQ-15]
---

# Phase 14: API contract check and end-to-end PSA simulator — Compacted Summary

## Deliverables
- 14-01 OpenAPI additive-only contract check (Complete): .github/workflows/ci.yml, scripts/check-openapi-compat.py, scripts/test-openapi-compat.sh
- 14-02 Dev tokens for PSA callers and a dev-only webhook receiver path (Complete): crates/rmm-server/src/dev_token.rs, crates/rmm-server/src/main.rs, crates/rmm-server/src/notify/guard.rs, crates/rmm-server/src/notify/worker.rs, crates/rmm-server/src/profile.rs, deploy/compose.yaml, docs/dev-environment.md
- 14-03 End-to-end PSA simulator (Complete): .github/workflows/ci.yml, docs/runbooks/psa-simulator.md, scripts/e2e-psa.sh

## Decisions
- 14-01: The spec has no enums, so the enum case uses a derived base/head pair that adds a probe enum, and checks the output contains "enum Probe value flagged".
- 14-01: The CI step is in the lint job, which already runs the OpenAPI --check.
- 14-01: Response types may only narrow, so becoming non-nullable passes. Request types may only widen.
- 14-02: The `RMM_PROFILE=dev` check in worker.rs reads the var directly, not through `crate::profile`, because tests/notify.rs includes the notify module without the pr
- 14-02: The profile test lives inline in profile.rs because tests/profile.rs is outside the file list.
- 14-02: A dev receiver host bypasses the whole forbidden-address check, link-local included, per the plan. It must still be on `RMM_WEBHOOK_HOST_ALLOWLIST`.
- 14-03: The API accepts only https webhook URLs (crates/rmm-api/src/webhooks.rs check_url), and the dev receiver bypass applies only at delivery. The script therefore c
- 14-03: The OBO token uses RMM.Admin rather than Technician, which would need a technician_client assignment.
- 14-03: Restore on exit is `docker compose up -d --wait api notify` without the script's env vars, so both services return to the deploy/.env settings.

## Conventions and Open Questions
- 14-01 convention: CI base is the merge-base with origin/<base_ref> on pull_request and HEAD^ on push. The step passes with a notice if the base has no docs/openapi.json.
- 14-02 convention: Mint an app token with `rmm-server dev-token --app <ID> --role RMM.Integration`. Mint an on-behalf-of user token with `--azp <ID> --scp access_as_user`.
- 14-02 convention: The api only accepts app tokens for ids listed in `RMM_INTEGRATION_APP_IDS`, set in `deploy/.env`.
- 14-02 convention: Receiver setup is `RMM_NOTIFY_DEV_RECEIVER_HOSTS=host.docker.internal`, with the same name also in `RMM_WEBHOOK_HOST_ALLOWLIST`.
- 14-03 convention: Only run on port 8443. I did not run the script on 443 or in CI.
- 14-03 convention: The script leaves the dev stack running.
- 14-03 convention: It adds a client e2e-psa-<tag> and an agent to the dev DB on each run.

## Files Modified
| File | Change |
|------|--------|
| `.github/workflows/ci.yml` | 14-01: OpenAPI additive-only contract check |
| `scripts/check-openapi-compat.py` | 14-01: OpenAPI additive-only contract check |
| `scripts/test-openapi-compat.sh` | 14-01: OpenAPI additive-only contract check |
| `crates/rmm-server/src/dev_token.rs` | 14-02: Dev tokens for PSA callers and a dev-only webhook receiver path |
| `crates/rmm-server/src/main.rs` | 14-02: Dev tokens for PSA callers and a dev-only webhook receiver path |
| `crates/rmm-server/src/notify/guard.rs` | 14-02: Dev tokens for PSA callers and a dev-only webhook receiver path |
| `crates/rmm-server/src/notify/worker.rs` | 14-02: Dev tokens for PSA callers and a dev-only webhook receiver path |
| `crates/rmm-server/src/profile.rs` | 14-02: Dev tokens for PSA callers and a dev-only webhook receiver path |
| `deploy/compose.yaml` | 14-02: Dev tokens for PSA callers and a dev-only webhook receiver path |
| `docs/dev-environment.md` | 14-02: Dev tokens for PSA callers and a dev-only webhook receiver path |
| `.github/workflows/ci.yml` | 14-03: End-to-end PSA simulator |
| `docs/runbooks/psa-simulator.md` | 14-03: End-to-end PSA simulator |
| `scripts/e2e-psa.sh` | 14-03: End-to-end PSA simulator |

## Verification
- 14-01 (REQ-15): 5/5 verification commands passed
- 14-02 (REQ-15): 9/9 verification commands passed
- 14-03 (REQ-15): 4/4 verification commands passed

## Agents
- 14-01: testing-api-tester
- 14-02: engineering-security-engineer
- 14-03: testing-qa-verification-specialist

## Also Covered
- crates/rmm-server/src/notify/mod.rs
