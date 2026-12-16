# Plan 13-02 Summary: Agent and rollout API, end-to-end check and runbook

## Result
**Status**: Partial
**Wave**: 2
**Agent**: engineering-senior-developer
**Completed**: 2026-12-16
**Failure Class**: BLOCKER — $ bash scripts/e2e-update.sh (exit 1)

## Agent Selection Rationale

| Candidate | Semantic | Heuristic | Memory | Total | Source |
|-----------|----------|-----------|--------|-------|--------|
| engineering-senior-developer | — | 16 | 1.76 | 17.76 | mandatory |
| testing-qa-verification-specialist | — | 19 | 1.85 | 20.85 | heuristic |
| engineering-infrastructure-devops | — | 18 | 2.68 | 20.68 | heuristic |

- **Task type detected**: implementation
- **Confidence**: LOW
- **Adapter**: claude-code
- **Model tier**: sonnet

## Completed Tasks
- [x] Task 1: Fleet queries and endpoints (done)
- [ ] Task 2: End-to-end check and runbook (partial)

## Files Modified
- `crates/rmm-api/src/fleet.rs`
- `crates/rmm-api/src/lib.rs`
- `crates/rmm-api/tests/fleet.rs`
- `crates/rmm-db/src/fleet.rs`
- `crates/rmm-db/src/lib.rs`
- `docs/openapi.json`
- `docs/runbooks/release.md`
- `scripts/e2e-update.sh`

## Verification Results
8/9 verification commands passed (run by Triad after the agent finished).

## Verification Commands
| Command | Exit Code | Result |
|---------|-----------|--------|
| `DATABASE_URL=postgres://rmm:$(grep '^RMM_PG_PASSWORD=' deploy/.env.example \| cut -d= -f2)@127.0.0.1:5432/rmm cargo test -p rmm-api --locked` | 0 | PASS |
| `cargo clippy -p rmm-api -p rmm-db --all-targets -- -D warnings` | 0 | PASS |
| `cargo fmt --all --check` | 0 | PASS |
| `bash scripts/e2e-update.sh` | 1 | FAIL |
| `DATABASE_URL=postgres://rmm:$(grep '^RMM_PG_PASSWORD=' deploy/.env.example \| cut -d= -f2)@127.0.0.1:5432/rmm cargo test -p rmm-api --test fleet` | 0 | PASS |
| `t=$(mktemp) && cp docs/openapi.json "$t" && cargo run -q -p xtask -- openapi && cmp docs/openapi.json "$t"` | 0 | PASS |
| `DATABASE_URL=postgres://rmm:$(grep '^RMM_PG_PASSWORD=' deploy/.env.example \| cut -d= -f2)@127.0.0.1:5432/rmm SQLX_OFFLINE=false cargo sqlx prepare --workspace --check` | 0 | PASS |
| `bash -n scripts/e2e-update.sh` | 0 | PASS |
| `grep -q 'admin/rollout' docs/runbooks/release.md` | 0 | PASS |

## Key Decisions
- The fleet queries use runtime-checked sqlx::query, as releases.rs does, so .sqlx and crates/rmm-db/.sqlx did not change.
- semver is not a dependency of rmm-api or rmm-db, and the plan did not allow Cargo edits. Version precedence is a small function in crates/rmm-api/src/fleet.rs that uses rmm_trust::docs::is_semver. Build metadata is ignored.
- An agent on a version higher than the latest release counts as neither on_latest nor behind. Unparseable versions count as behind. With no release, on_latest is 0 and behind equals total_active.
- An unknown `status` filter returns 400. A `limit` above 500 is clamped, not rejected.
- The e2e agent poll also filters by this run's client_id, so it only matches this run's agent.

## Issues Encountered
- The e2e run cannot start the stack. The `migrate` service exits 1 with "RMM_DATABASE_URL: uses the example password from deploy/.env.example". The uncommitted deploy/compose.yaml, crates/rmm-server/src/main.rs and crates/rmm-server/src/profile.rs changes add RMM_PROFILE=dev to api, ingest and authd but not to `migrate`. None of these are mine or in my file list.
- My e2e attempt recreated the api, ingest, authd and migrate containers, and they are not running now. They will come back once migrate gets RMM_PROFILE: dev (or the profile work is fixed) and dev-up.sh runs again.
- The e2e assertions in check (1) and (2) have not run against a live stack.
- BLOCKER: $ bash scripts/e2e-update.sh (exit 1)

## Escalations
| # | Severity | Type | Decision | Status | Resolution |
|---|----------|------|----------|--------|------------|
| 1 | blocker | out-of-scope-file | Add `RMM_PROFILE: dev` to the `migrate` service in deploy/compose.yaml, or change the profile checks so migrate passes with the example password. Then rerun scripts/e2e-update.sh. | pending | INVALID: type "out-of-scope-file" is not one of architecture, dependency, scope, schema, api, deletion, infrastructure, quality |
| 2 | blocker | api | Resolve: $ bash scripts/e2e-update.sh (exit 1) | pending |  |

- #1 context: The in-progress profile work, which is not part of plan 13-02, rejects the example password in the `migrate` container. That keeps the dev stack from starting, so the e2e verification for this plan cannot run. deploy/compose.yaml is outside this plan's file list.
- #2 context: Verification failed (bash scripts/e2e-update.sh); a BLOCKER is not auto-fixed.

## Handoff Context
- **Key outputs**: crates/rmm-api/src/fleet.rs; crates/rmm-api/src/lib.rs; crates/rmm-api/tests/fleet.rs; crates/rmm-db/src/fleet.rs; crates/rmm-db/src/lib.rs; docs/openapi.json; docs/runbooks/release.md; scripts/e2e-update.sh
- **Decisions made**: The fleet queries use runtime-checked sqlx::query, as releases.rs does, so .sqlx and crates/rmm-db/.sqlx did not change.; semver is not a dependency of rmm-api or rmm-db, and the plan did not allow Cargo edits. Version precedence is a small function in crates/rmm-api/src/fleet.rs that uses rmm_trust::docs::is_semver. Build metadata is ignored.; An agent on a version higher than the latest release counts as neither on_latest nor behind. Unparseable versions count as behind. With no release, on_latest is 0 and behind equals total_active.; An unknown `status` filter returns 400. A `limit` above 500 is clamped, not rejected.; The e2e agent poll also filters by this run's client_id, so it only matches this run's agent.
- **Open questions**: (none)
- **Conventions established**: Endpoints: GET /api/v1/admin/agents returns {agents, total}. GET /api/v1/admin/rollout returns {latest_release, total_active, on_latest, behind, versions}.; After the compose.yaml/profile issue is fixed, rerun `bash scripts/e2e-update.sh`.

## Requirements Covered
- REQ-27

### Failed verification output
`bash scripts/e2e-update.sh`
```
server /usr/local/bin/rmm-server
#14 CACHED

#15 exporting to image
#15 exporting layers done
#15 exporting manifest sha256:81e00ad2cc286b42f5b176ba1919c68fed9add813ea2b9385ff7d5f5716adc72 done
#15 exporting config sha256:1828b294430081a02ef12e07e644b72a48dc3fada036d0c2ce51f7f02c8eaf03 done
#15 exporting attestation manifest sha256:007a7b762dd428eb38d43f7e8d435ac553b10e1aa10fb2aee8e0216fb5e6e252 done
#15 exporting manifest list sha256:a6015ab2656427a110b5ed16f1eb8bec20497552c63db6bb6aeb74cb33cff0de done
#15 naming to docker.io/library/rmm-server:dev done
#15 unpacking to docker.io/library/rmm-server:dev done
#15 DONE 0.0s
dev-trust: trust documents already signed (use --force to re-sign)
 Container rmm-nginx-1 Running 
 Container rmm-timescale-1 Running 
 Container rmm-nats-1 Running 
 Container rmm-timescale-1 Waiting 
 Container rmm-nats-1 Waiting 
 Container rmm-timescale-1 Healthy 
 Container rmm-migrate-1 Starting 
 Container rmm-nats-1 Healthy 
 Container rmm-migrate-1 Started 
 Container rmm-migrate-1 Waiting 
 Container rmm-migrate-1 Error service "migrate" didn't complete successfully: exit 1
 Container rmm-ingest-1 not started: condition "service_completed_successfully" of service "migrate" not met 
 Container rmm-authd-1 not started: condition "service_completed_successfully" of service "migrate" not met 
 Container rmm-api-1 not started: condition "service_completed_successfully" of service "migrate" not met 
service "migrate" didn't complete successfully: exit 1

```

## Token Usage
24 requests, 1891367 input tokens (1794433 cached), 25020 output tokens, $0.8514
