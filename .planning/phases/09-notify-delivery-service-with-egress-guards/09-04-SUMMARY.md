# Plan 09-04 Summary: Network isolation, key wiring and egress check

## Result
**Status**: Partial
**Wave**: 3
**Agent**: engineering-infrastructure-devops
**Completed**: 2026-12-17
**Failure Class**: BLOCKER — $ bash -c 'docker compose -f deploy/compose.prod.yaml --env-file deploy/.env.production.example config -q' (exit 1)

## Agent Selection Rationale

| Candidate | Semantic | Heuristic | Memory | Total | Source |
|-----------|----------|-----------|--------|-------|--------|
| engineering-infrastructure-devops | — | 18 | 2.68 | 20.68 | heuristic |
| testing-qa-verification-specialist | — | 14 | 2.54 | 16.54 | heuristic |
| engineering-senior-developer | — | 11 | 1.88 | 12.879999999999999 | heuristic |

- **Task type detected**: implementation
- **Confidence**: HIGH
- **Adapter**: claude-code
- **Model tier**: sonnet

## Completed Tasks
- [ ] Task 1: Compose networks and notify service (partial)
- [x] Task 2: Egress check script and CI (done)

## Files Modified
- `.github/workflows/ci.yml`
- `deploy/.env.production.example`
- `deploy/compose.prod.yaml`
- `deploy/compose.yaml`
- `docs/dev-environment.md`
- `scripts/check-egress.sh`
- `scripts/dev-up.sh`

## Verification Results
3/4 verification commands passed (run by Triad after the agent finished).

## Verification Commands
| Command | Exit Code | Result |
|---------|-----------|--------|
| `docker compose -f deploy/compose.yaml config -q` | 0 | PASS |
| `bash -c 'scripts/dev-up.sh >/dev/null && scripts/check-egress.sh'` | 0 | PASS |
| `bash scripts/check-prod-profile.sh` | 0 | PASS |
| `bash -c 'docker compose -f deploy/compose.prod.yaml --env-file deploy/.env.production.example config -q'` | 1 | FAIL |

## Key Decisions
- notify uses the same `RMM_DATABASE_URL` as ingest. The existing compose files have no per-role DB logins, so no `crates/` change was needed.
- nginx joins `edge` as well as `backend`, because a published port does not work on an internal-only network. api joins `egress`, which also lets its 127.0.0.1:8080 dev port publish.
- `check-egress.sh` fills the empty values in `.env.production.example` with dummy values before running the prod compose check, so the static check works with the example file.
- The dev `RMM_WEBHOOK_HOST_ALLOWLIST` defaults to empty, so notify delivers nothing and logs a warning until it is set. Prod requires it.

## Issues Encountered
- The plan's prod `config -q` command fails, and it failed before this change too (the example's empty `RMM_PG_PASSWORD` and `RMM_SERVER_IMAGE` trip the `:?` checks). Making it pass would mean putting placeholder values in the example file, which weakens the "fill in every value" guard. I did not do that and need a decision.
- BLOCKER: $ bash -c 'docker compose -f deploy/compose.prod.yaml --env-file deploy/.env.production.example config -q' (exit 1)

## Escalations
| # | Severity | Type | Decision | Status | Resolution |
|---|----------|------|----------|--------|------------|
| 1 | info | verification | Should the prod verification command in 09-04 be changed, or the example env file given placeholder values? | pending | INVALID: type "verification" is not one of architecture, dependency, scope, schema, api, deletion, infrastructure, quality |
| 2 | blocker | quality | Resolve: $ bash -c 'docker compose -f deploy/compose.prod.yaml --env-file deploy/.env.production.example config -q' (exit 1) | approved | Auto-run planning fix: the prod compose check never passed with the blank example env (fails on HEAD too); verification now fills blank variables with placeholders. |

- #1 context: `docker compose -f deploy/compose.prod.yaml --env-file deploy/.env.production.example config -q` cannot succeed with the empty example file. Prod network membership is checked in `scripts/check-egress.sh` instead, using dummy values.
- #2 context: Verification failed (bash -c 'docker compose -f deploy/compose.prod.yaml --env-file deploy/.env.production.example config -q'); a BLOCKER is not auto-fixed.

## Handoff Context
- **Key outputs**: .github/workflows/ci.yml; deploy/.env.production.example; deploy/compose.prod.yaml; deploy/compose.yaml; docs/dev-environment.md; scripts/check-egress.sh; scripts/dev-up.sh
- **Decisions made**: notify uses the same `RMM_DATABASE_URL` as ingest. The existing compose files have no per-role DB logins, so no `crates/` change was needed.; nginx joins `edge` as well as `backend`, because a published port does not work on an internal-only network. api joins `egress`, which also lets its 127.0.0.1:8080 dev port publish.; `check-egress.sh` fills the empty values in `.env.production.example` with dummy values before running the prod compose check, so the static check works with the example file.; The dev `RMM_WEBHOOK_HOST_ALLOWLIST` defaults to empty, so notify delivers nothing and logs a warning until it is set. Prod requires it.
- **Open questions**: (none)
- **Conventions established**: Egress is enforced by `backend` being `internal: true`. Only api and notify join `egress`, and `scripts/check-egress.sh` asserts it. Any new service must be added to `backend` only.; `rmm-server notify` has no health listener, so the notify service has no healthcheck.

## Requirements Covered
- REQ-10

### Failed verification output
`bash -c 'docker compose -f deploy/compose.prod.yaml --env-file deploy/.env.production.example config -q'`
```
WORD is missing a value: set RMM_NATS_AUTHD_PASSWORD
error while interpolating services.nats.environment.RMM_NATS_INGEST_PASSWORD: required variable RMM_NATS_INGEST_PASSWORD is missing a value: set RMM_NATS_INGEST_PASSWORD
error while interpolating services.nats.environment.RMM_NATS_SYS_PASSWORD: required variable RMM_NATS_SYS_PASSWORD is missing a value: set RMM_NATS_SYS_PASSWORD
error while interpolating services.nats.volumes.[]: required variable RMM_NATS_CONF_FILE is missing a value: set RMM_NATS_CONF_FILE
error while interpolating services.nginx.volumes.[]: required variable RMM_TLS_DIR is missing a value: set RMM_TLS_DIR
error while interpolating services.notify.environment.RMM_DATABASE_URL: required variable RMM_PG_PASSWORD is missing a value: set RMM_PG_PASSWORD
error while interpolating services.notify.environment.RMM_WEBHOOK_HOST_ALLOWLIST: required variable RMM_WEBHOOK_HOST_ALLOWLIST is missing a value: set RMM_WEBHOOK_HOST_ALLOWLIST
error while interpolating services.notify.image: required variable RMM_SERVER_IMAGE is missing a value: set RMM_SERVER_IMAGE
error while interpolating services.notify.volumes.[]: required variable RMM_WEBHOOK_KEY_HOST_FILE is missing a value: set RMM_WEBHOOK_KEY_HOST_FILE
error while interpolating services.timescale.environment.POSTGRES_PASSWORD: required variable RMM_PG_PASSWORD is missing a value: set RMM_PG_PASSWORD
error while interpolating x-server.image: required variable RMM_SERVER_IMAGE is missing a value: set RMM_SERVER_IMAGE

```

## Token Usage
10 requests, 506646 input tokens (453362 cached), 8773 output tokens, $0.3116
