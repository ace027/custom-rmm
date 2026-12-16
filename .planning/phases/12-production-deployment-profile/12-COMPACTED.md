---
phase: 12-production-deployment-profile
compacted: 2026-12-16
original_summaries: [12-01-SUMMARY.md, 12-02-SUMMARY.md]
requirements_satisfied: [REQ-26]
---

# Phase 12: Production deployment profile — Compacted Summary

## Deliverables
- 12-01 Server profile gate and check-config (Complete)
- 12-02 Production compose, env template, CI check and deployment runbook (Complete): .github/workflows/ci.yml, .gitignore, README.md, deploy/.env.production.example, deploy/compose.prod.yaml, docs/dev-environment.md, docs/runbooks/deployment.md, scripts/check-prod-profile.sh, scripts/ci-local.sh

## Decisions
- 12-01: The database variable checked is RMM_DATABASE_URL, the name the code and compose use. The plan text says DATABASE_URL.
- 12-01: The example password constant is dev-only-pg-password.
- 12-01: The RMM_RECORDING_KEY_FILE check is included for the api role, because rmm-api/src/recording_crypto.rs reads that variable.
- 12-02: RMM_DATABASE_URL is built inside compose from RMM_PG_PASSWORD, so the env template has no URL; the password must be hex (documented).
- 12-02: Host paths for the NATS config, TLS dir, command key, recording key and WebAuthn root are required variables (RMM_NATS_CONF_FILE, RMM_TLS_DIR, RMM_COMMAND_KEY_H
- 12-02: RMM_ROOT_PUBKEYS is also passed to ingest and authd, because check-config requires it for every role.

## Conventions and Open Questions
- 12-01 convention: Plan 12-02: a production deploy must set RMM_PROFILE=production (or leave it unset) and supply RMM_ROOT_PUBKEYS, RMM_ENTRA_TENANT_ID, RMM_ENTRA_AUDIENCE, a wss:
- 12-01 convention: `rmm-server check-config --role <r>` prints `config: VAR: message` lines to stderr and exits 1 on any violation.

## Files Modified
| File | Change |
|------|--------|
| `.github/workflows/ci.yml` | 12-02: Production compose, env template, CI check and deployment runbook |
| `.gitignore` | 12-02: Production compose, env template, CI check and deployment runbook |
| `README.md` | 12-02: Production compose, env template, CI check and deployment runbook |
| `deploy/.env.production.example` | 12-02: Production compose, env template, CI check and deployment runbook |
| `deploy/compose.prod.yaml` | 12-02: Production compose, env template, CI check and deployment runbook |
| `docs/dev-environment.md` | 12-02: Production compose, env template, CI check and deployment runbook |
| `docs/runbooks/deployment.md` | 12-02: Production compose, env template, CI check and deployment runbook |
| `scripts/check-prod-profile.sh` | 12-02: Production compose, env template, CI check and deployment runbook |
| `scripts/ci-local.sh` | 12-02: Production compose, env template, CI check and deployment runbook |

## Verification
- 12-01 (REQ-26): 7/7 verification commands passed
- 12-02 (REQ-26): 9/9 verification commands passed

## Agents
- 12-01: engineering-security-engineer
- 12-02: engineering-infrastructure-devops

## Also Covered
- crates/rmm-server/src/profile.rs
- crates/rmm-server/src/main.rs
- crates/rmm-server/src/api.rs
- crates/rmm-server/src/ingest.rs
- crates/rmm-server/src/authd.rs
- crates/rmm-server/src/results.rs
- crates/rmm-server/src/dev_token.rs
- crates/rmm-server/tests/profile.rs
- deploy/compose.yaml
