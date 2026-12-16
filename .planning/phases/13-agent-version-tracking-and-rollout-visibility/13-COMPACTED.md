---
phase: 13-agent-version-tracking-and-rollout-visibility
compacted: 2026-12-16
original_summaries: [13-01-SUMMARY.md, 13-02-SUMMARY.md]
requirements_satisfied: [REQ-27]
---

# Phase 13: Agent version tracking and rollout visibility — Compacted Summary

## Deliverables
- 13-01 Store the reported agent version and record changes (Complete): .sqlx/query-b10fd302a9e87995c7b47f67ee08fc2a91ddd8392e73ab5fb52e6c8771a71f8d.json, .sqlx/query-cceac426161c530534b613fccc0063dfbe7749e3b344777e4b2617aea6bf0390.json, crates/rmm-db/migrations/0008_agent_version.sql, crates/rmm-db/src/telemetry.rs, crates/rmm-db/tests/telemetry.rs, crates/rmm-server/src/ingest.rs, crates/rmm-server/tests/ingest.rs
- 13-02 Agent and rollout API, end-to-end check and runbook (Complete)

## Decisions
- 13-01: The device_event table has no detail column, so the event stores before={"version":from} and after={"version":to}, matching inventory.changed, and no schema cha
- 13-01: An older heartbeat (out of order) never overwrites a newer stored version or version_reported_at. last_seen is still set unconditionally, as in the old code.
- 13-01: Semver validation uses rmm_trust::docs::is_semver, which rmm-server already depends on. The workspace semver crate is not a dependency of rmm-server, and adding
- 13-02: The fleet queries use runtime sqlx::query, so there is no new .sqlx offline data.
- 13-02: An agent on a version higher than the latest release counts as neither on_latest nor behind. This is documented in the runbook.

## Conventions and Open Questions
- 13-01 convention: The agent version lives in tenant.agent.version and tenant.agent.version_reported_at. rmm_ingest can update both.
- 13-01 convention: record_heartbeat returns Option<VersionChange{from,to}>. Plan 13-02 can read the version-change events as type 'agent.version_changed' with before.version and a
- 13-01 convention: The migration is 0008_agent_version.sql, and the sqlx offline data lives in /home/user/custom-rmm/.sqlx (crates/rmm-db/.sqlx does not exist).
- 13-02 convention: Rollout and agent endpoints are at /api/v1/admin/rollout and /api/v1/admin/agents (Admin role).

## Files Modified
| File | Change |
|------|--------|
| `.sqlx/query-b10fd302a9e87995c7b47f67ee08fc2a91ddd8392e73ab5fb52e6c8771a71f8d.json` | 13-01: Store the reported agent version and record changes |
| `.sqlx/query-cceac426161c530534b613fccc0063dfbe7749e3b344777e4b2617aea6bf0390.json` | 13-01: Store the reported agent version and record changes |
| `crates/rmm-db/migrations/0008_agent_version.sql` | 13-01: Store the reported agent version and record changes |
| `crates/rmm-db/src/telemetry.rs` | 13-01: Store the reported agent version and record changes |
| `crates/rmm-db/tests/telemetry.rs` | 13-01: Store the reported agent version and record changes |
| `crates/rmm-server/src/ingest.rs` | 13-01: Store the reported agent version and record changes |
| `crates/rmm-server/tests/ingest.rs` | 13-01: Store the reported agent version and record changes |

## Verification
- 13-01 (REQ-27): 7/7 verification commands passed
- 13-02 (REQ-27): 9/9 verification commands passed

## Agents
- 13-01: engineering-backend-architect
- 13-02: engineering-senior-developer

## Also Covered
- crates/rmm-db/.sqlx/
- crates/rmm-api/src/fleet.rs
- crates/rmm-api/src/lib.rs
- crates/rmm-api/tests/fleet.rs
- crates/rmm-db/src/fleet.rs
- crates/rmm-db/src/lib.rs
- crates/rmm-db/.sqlx/
- docs/openapi.json
- scripts/e2e-update.sh
- docs/runbooks/release.md
