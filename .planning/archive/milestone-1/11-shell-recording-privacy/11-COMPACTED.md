---
phase: 11-shell-recording-privacy
compacted: 2026-12-16
original_summaries: [11-01-SUMMARY.md, 11-02-SUMMARY.md]
requirements_satisfied: [REQ-25]
---

# Phase 11: Shell recording privacy — Compacted Summary

## Deliverables
- 11-01 Encrypted, input-free recordings with a size limit (Complete)
- 11-02 Recording key in the dev stack, end-to-end check and runbook (Complete): deploy/.env.example, deploy/compose.yaml, docs/dev-environment.md, docs/runbooks/recordings.md, docs/runbooks/technician-onboarding.md, scripts/dev-up.sh, scripts/e2e-shell.sh

## Decisions
- 11-02: The stored recording hash is of the encrypted file, so check (8) hashes the file on disk, not the download. It reads the file via the `recording_path` in the DB
- 11-02: Check (4) prints 1 GiB through a recorded session, which the new 64 MiB default limit closed with `recording_limit`. The e2e now exports `RMM_RECORDING_MAX_BYTE
- 11-02: A non-root host without passwordless sudo can't chown the key to uid 10001. The script warns and recording stays unavailable, instead of making the key world-re

## Conventions and Open Questions
- 11-01 convention: Plan 11-02 can build on these env vars: `RMM_RECORDING_KEY_FILE` (64 hex chars, mode 0600), `RMM_RECORDING_OLD_KEY_FILES` (comma separated) and `RMM_RECORDING_M
- 11-02 convention: `RMM_RECORDING_MAX_BYTES` defaults to 67108864 in compose, and e2e-shell.sh overrides it only for its own run.

## Files Modified
| File | Change |
|------|--------|
| `deploy/.env.example` | 11-02: Recording key in the dev stack, end-to-end check and runbook |
| `deploy/compose.yaml` | 11-02: Recording key in the dev stack, end-to-end check and runbook |
| `docs/dev-environment.md` | 11-02: Recording key in the dev stack, end-to-end check and runbook |
| `docs/runbooks/recordings.md` | 11-02: Recording key in the dev stack, end-to-end check and runbook |
| `docs/runbooks/technician-onboarding.md` | 11-02: Recording key in the dev stack, end-to-end check and runbook |
| `scripts/dev-up.sh` | 11-02: Recording key in the dev stack, end-to-end check and runbook |
| `scripts/e2e-shell.sh` | 11-02: Recording key in the dev stack, end-to-end check and runbook |

## Verification
- 11-01 (REQ-25): 8/8 verification commands passed
- 11-02 (REQ-25): 7/7 verification commands passed

## Agents
- 11-01: engineering-security-engineer
- 11-02: engineering-infrastructure-devops

## Also Covered
- crates/rmm-api/Cargo.toml
- Cargo.toml
- Cargo.lock
- crates/rmm-api/src/recording.rs
- crates/rmm-api/src/recording_crypto.rs
- crates/rmm-api/src/relay.rs
- crates/rmm-api/src/state.rs
- crates/rmm-api/src/lib.rs
- crates/rmm-api/tests/shell.rs
- crates/rmm-api/tests/recording.rs
- crates/rmm-server/src/api.rs
- docs/openapi.json
