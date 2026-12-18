# Plan 13-01 Summary: Store the reported agent version and record changes

## Result
**Status**: Complete
**Wave**: 1
**Agent**: engineering-backend-architect
**Completed**: 2026-12-16

## Agent Selection Rationale

| Candidate | Semantic | Heuristic | Memory | Total | Source |
|-----------|----------|-----------|--------|-------|--------|
| engineering-backend-architect | — | 11 | 1.34 | 12.34 | mandatory |
| engineering-senior-developer | — | 21 | 1.76 | 22.76 | heuristic |
| testing-qa-verification-specialist | — | 17 | 1.85 | 18.85 | heuristic |

- **Task type detected**: implementation
- **Confidence**: LOW
- **Adapter**: claude-code
- **Model tier**: sonnet

## Completed Tasks
- [x] Task 1: Migration and repository function (done)
- [x] Task 2: Ingest uses the reported version (done)

## Files Modified
- `.sqlx/query-b10fd302a9e87995c7b47f67ee08fc2a91ddd8392e73ab5fb52e6c8771a71f8d.json`
- `.sqlx/query-cceac426161c530534b613fccc0063dfbe7749e3b344777e4b2617aea6bf0390.json`
- `crates/rmm-db/migrations/0008_agent_version.sql`
- `crates/rmm-db/src/telemetry.rs`
- `crates/rmm-db/tests/telemetry.rs`
- `crates/rmm-server/src/ingest.rs`
- `crates/rmm-server/tests/ingest.rs`

## Verification Results
7/7 verification commands passed (run by Triad after the agent finished).

## Verification Commands
| Command | Exit Code | Result |
|---------|-----------|--------|
| `DATABASE_URL=postgres://rmm:$(grep '^RMM_PG_PASSWORD=' deploy/.env.example \| cut -d= -f2)@127.0.0.1:5432/rmm cargo test -p rmm-db -p rmm-server --locked` | 0 | PASS |
| `cargo fmt --all --check` | 0 | PASS |
| `bash scripts/check-layering.sh` | 0 | PASS |
| `DATABASE_URL=postgres://rmm:$(grep '^RMM_PG_PASSWORD=' deploy/.env.example \| cut -d= -f2)@127.0.0.1:5432/rmm cargo test -p rmm-db --test telemetry` | 0 | PASS |
| `DATABASE_URL=postgres://rmm:$(grep '^RMM_PG_PASSWORD=' deploy/.env.example \| cut -d= -f2)@127.0.0.1:5432/rmm SQLX_OFFLINE=false cargo sqlx prepare --workspace --check` | 0 | PASS |
| `DATABASE_URL=postgres://rmm:$(grep '^RMM_PG_PASSWORD=' deploy/.env.example \| cut -d= -f2)@127.0.0.1:5432/rmm cargo test -p rmm-server --test ingest` | 0 | PASS |
| `cargo clippy -p rmm-db -p rmm-server --all-targets -- -D warnings` | 0 | PASS |

## Key Decisions
- The device_event table has no detail column, so the event stores before={"version":from} and after={"version":to}, matching inventory.changed, and no schema change was needed.
- An older heartbeat (out of order) never overwrites a newer stored version or version_reported_at. last_seen is still set unconditionally, as in the old code.
- Semver validation uses rmm_trust::docs::is_semver, which rmm-server already depends on. The workspace semver crate is not a dependency of rmm-server, and adding it would have meant editing Cargo files outside the plan.
- The server tests read the stored version by re-reporting it with record_heartbeat, because rmm-server has no sqlx dev-dependency. It returns None only when the stored version matches.

## Issues Encountered
- crates/rmm-db/tests/telemetry_rls.rs still calls touch_heartbeat. It is outside my file list, so I kept touch_heartbeat instead of removing it. Ingest no longer uses it, and it can be deleted when that test file is next touched.
- The plan names crates/rmm-db/tests/telemetry.rs, but only telemetry_rls.rs existed, so I created telemetry.rs. This also makes `--test telemetry` resolve.
- The dev database had no sqlx migration tracking. While verifying, I dropped and recreated _sqlx_migrations. It now holds versions 1 to 8 and the column exists. A fresh environment applies 0008 through the normal migrate path.

## Escalations
(none)

## Handoff Context
- **Key outputs**: .sqlx/query-b10fd302a9e87995c7b47f67ee08fc2a91ddd8392e73ab5fb52e6c8771a71f8d.json; .sqlx/query-cceac426161c530534b613fccc0063dfbe7749e3b344777e4b2617aea6bf0390.json; crates/rmm-db/migrations/0008_agent_version.sql; crates/rmm-db/src/telemetry.rs; crates/rmm-db/tests/telemetry.rs; crates/rmm-server/src/ingest.rs; crates/rmm-server/tests/ingest.rs
- **Decisions made**: The device_event table has no detail column, so the event stores before={"version":from} and after={"version":to}, matching inventory.changed, and no schema change was needed.; An older heartbeat (out of order) never overwrites a newer stored version or version_reported_at. last_seen is still set unconditionally, as in the old code.; Semver validation uses rmm_trust::docs::is_semver, which rmm-server already depends on. The workspace semver crate is not a dependency of rmm-server, and adding it would have meant editing Cargo files outside the plan.; The server tests read the stored version by re-reporting it with record_heartbeat, because rmm-server has no sqlx dev-dependency. It returns None only when the stored version matches.
- **Open questions**: (none)
- **Conventions established**: The agent version lives in tenant.agent.version and tenant.agent.version_reported_at. rmm_ingest can update both.; record_heartbeat returns Option<VersionChange{from,to}>. Plan 13-02 can read the version-change events as type 'agent.version_changed' with before.version and after.version.; The migration is 0008_agent_version.sql, and the sqlx offline data lives in /home/user/custom-rmm/.sqlx (crates/rmm-db/.sqlx does not exist).

## Requirements Covered
- REQ-27

## Token Usage
29 requests, 1680955 input tokens (1615604 cached), 19048 output tokens, $0.6769
