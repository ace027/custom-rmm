# Plan 12-02 Summary: Production compose, env template, CI check and deployment runbook

## Result
**Status**: Complete
**Wave**: 2
**Agent**: engineering-infrastructure-devops
**Completed**: 2026-12-16

## Agent Selection Rationale

| Candidate | Semantic | Heuristic | Memory | Total | Source |
|-----------|----------|-----------|--------|-------|--------|
| engineering-infrastructure-devops | — | 21 | 1.98 | 22.98 | heuristic |
| testing-qa-verification-specialist | — | 17 | 1.72 | 18.72 | heuristic |
| engineering-senior-developer | — | 13 | 1.76 | 14.76 | heuristic |

- **Task type detected**: implementation
- **Confidence**: HIGH
- **Adapter**: claude-code
- **Model tier**: sonnet

## Completed Tasks
- [x] Task 1: Production compose and env template (done)
- [x] Task 2: CI check of the production profile (done)
- [x] Task 3: Deployment runbook (done)

## Files Modified
- `.github/workflows/ci.yml`
- `.gitignore`
- `README.md`
- `deploy/.env.production.example`
- `deploy/compose.prod.yaml`
- `docs/dev-environment.md`
- `docs/runbooks/deployment.md`
- `scripts/check-prod-profile.sh`
- `scripts/ci-local.sh`

## Verification Results
9/9 verification commands passed (run by Triad after the agent finished).

## Verification Commands
| Command | Exit Code | Result |
|---------|-----------|--------|
| `bash scripts/check-prod-profile.sh` | 0 | PASS |
| `! grep -q 'ALLOW_DEV' deploy/compose.prod.yaml` | 0 | PASS |
| `test -s docs/runbooks/deployment.md` | 0 | PASS |
| `! grep -q '726d6d2d6465762d66616b652d6b6579' deploy/.env.production.example deploy/compose.prod.yaml` | 0 | PASS |
| `git check-ignore -q deploy/.env.production` | 0 | PASS |
| `! docker compose -f deploy/compose.prod.yaml --env-file deploy/.env.production.example config -q 2>/dev/null` | 0 | PASS |
| `bash -n scripts/check-prod-profile.sh` | 0 | PASS |
| `grep -q 'check-prod-profile.sh' .github/workflows/ci.yml` | 0 | PASS |
| `grep -q 'deployment.md' README.md` | 0 | PASS |

## Key Decisions
- RMM_DATABASE_URL is built inside compose from RMM_PG_PASSWORD, so the env template has no URL; the password must be hex (documented).
- Host paths for the NATS config, TLS dir, command key, recording key and WebAuthn root are required variables (RMM_NATS_CONF_FILE, RMM_TLS_DIR, RMM_COMMAND_KEY_HOST_FILE, RMM_RECORDING_KEY_HOST_FILE, RMM_WEBAUTHN_ROOT_HOST_FILE).
- RMM_ROOT_PUBKEYS is also passed to ingest and authd, because check-config requires it for every role.
- RMM_TIMESCALE_IMAGE is an optional override. Its default is still latest-pg17, the same as dev, so the Postgres image is not pinned unless the operator sets it.

## Issues Encountered
(none)

## Escalations
(none)

## Handoff Context
- **Key outputs**: .github/workflows/ci.yml; .gitignore; README.md; deploy/.env.production.example; deploy/compose.prod.yaml; docs/dev-environment.md; docs/runbooks/deployment.md; scripts/check-prod-profile.sh; scripts/ci-local.sh
- **Decisions made**: RMM_DATABASE_URL is built inside compose from RMM_PG_PASSWORD, so the env template has no URL; the password must be hex (documented).; Host paths for the NATS config, TLS dir, command key, recording key and WebAuthn root are required variables (RMM_NATS_CONF_FILE, RMM_TLS_DIR, RMM_COMMAND_KEY_HOST_FILE, RMM_RECORDING_KEY_HOST_FILE, RMM_WEBAUTHN_ROOT_HOST_FILE).; RMM_ROOT_PUBKEYS is also passed to ingest and authd, because check-config requires it for every role.; RMM_TIMESCALE_IMAGE is an optional override. Its default is still latest-pg17, the same as dev, so the Postgres image is not pinned unless the operator sets it.
- **Open questions**: (none)
- **Conventions established**: (none)

## Requirements Covered
- REQ-26

## Token Usage
8 requests, 399582 input tokens (344702 cached), 13962 output tokens, $0.3458
