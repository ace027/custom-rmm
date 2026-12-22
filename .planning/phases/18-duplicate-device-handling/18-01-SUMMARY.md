# Plan 18-01 Summary: Merge a held duplicate and archive a stale device

## Result
**Status**: Complete with Warnings
**Wave**: 1
**Agent**: engineering-backend-architect
**Completed**: 2026-12-22

## Agent Selection Rationale

| Candidate | Semantic | Heuristic | Memory | Total | Source |
|-----------|----------|-----------|--------|-------|--------|
| engineering-backend-architect | — | 9 | 2.69 | 11.69 | mandatory |
| testing-api-tester | — | 17 | 4.5 | 21.5 | heuristic |
| engineering-senior-developer | — | 19 | 2.03 | 21.03 | heuristic |

- **Task type detected**: implementation
- **Confidence**: LOW
- **Adapter**: claude-code
- **Model tier**: sonnet

## Completed Tasks
- [x] Task 1: Schema and database functions (done)
- [x] Task 2: Endpoints and enrollment race (done)
- [x] Task 3: Tests (done)

## Files Modified
- `crates/rmm-api/src/admin.rs`
- `crates/rmm-api/src/devices.rs`
- `crates/rmm-api/src/enroll.rs`
- `crates/rmm-api/src/lib.rs`
- `crates/rmm-api/tests/enroll.rs`
- `crates/rmm-db/migrations/0018_device_merge.sql`
- `crates/rmm-db/src/devices.rs`
- `crates/rmm-db/src/repo.rs`
- `docs/openapi.json`
- `docs/spec.md`

## Verification Results
9/9 verification commands passed (run by Triad after the agent finished).

## Verification Commands
| Command | Exit Code | Result |
|---------|-----------|--------|
| `cargo fmt --all --check` | 0 | PASS |
| `SQLX_OFFLINE=true cargo clippy --workspace --all-targets --locked -- -D warnings` | 0 | PASS |
| `SQLX_OFFLINE=true cargo run -q -p xtask -- openapi --check` | 0 | PASS |
| `DATABASE_URL=postgres://rmm:scratch@127.0.0.1:55432/rmm cargo test -p rmm-db -p rmm-api -p rmm-server --locked` | 0 | PASS |
| `test -f crates/rmm-db/migrations/0018_device_merge.sql` | 0 | PASS |
| `SQLX_OFFLINE=true cargo check -p rmm-db --locked` | 0 | PASS |
| `grep -q 'devices/{device_id}/merge' docs/openapi.json` | 0 | PASS |
| `grep -q 'devices/{device_id}/archive' docs/openapi.json` | 0 | PASS |
| `DATABASE_URL=postgres://rmm:scratch@127.0.0.1:55432/rmm cargo test -p rmm-api --locked --test enroll --test devices` | 0 | PASS |

## Key Decisions
- Tombstones are filtered out of fingerprint matches in Rust, so the checked query and its `.sqlx` cache entry are unchanged.
- Merge returns 409 "device changed; retry" if `possible_clone_of` changes between the first read and the lock.
- spec.md did not describe approve or reject, so the new text is under the "Data model" rules.

## Issues Encountered
- With no NATS client in tests, a merge that supersedes an agent returns 503, including on repeat. The 200 response and repeat are tested with the original's agent already revoked, so there is nothing to kick. No run used a live NATS server.
- `auth_classification.rs`, `caller_scope.rs` and `tests/devices.rs` needed no change. The route list that needed updating is in `lib.rs`.
- A merge can leave the original with no live agent (see the escalation).

## Escalations
| # | Severity | Type | Decision | Status | Resolution |
|---|----------|------|----------|--------|------------|
| 1 | warning | behavior gap in the plan | Should merge return 409 when the held duplicate has no `suspect_clone` agent? I followed the plan and added no such check. | pending | INVALID: type "behavior gap in the plan" is not one of architecture, dependency, scope, schema, api, deletion, infrastructure, quality |

- #1 context: If the held agent was first revoked through `/agents/{id}/revoke`, merge still supersedes the original's live agent and moves nothing. The original then has no working agent and the machine has to enroll again. A one-line conflict check before the updates in `merge_device` would prevent this.

## Handoff Context
- **Key outputs**: crates/rmm-api/src/admin.rs; crates/rmm-api/src/devices.rs; crates/rmm-api/src/enroll.rs; crates/rmm-api/src/lib.rs; crates/rmm-api/tests/enroll.rs; crates/rmm-db/migrations/0018_device_merge.sql; crates/rmm-db/src/devices.rs; crates/rmm-db/src/repo.rs; docs/openapi.json; docs/spec.md
- **Decisions made**: Tombstones are filtered out of fingerprint matches in Rust, so the checked query and its `.sqlx` cache entry are unchanged.; Merge returns 409 "device changed; retry" if `possible_clone_of` changes between the first read and the lock.; spec.md did not describe approve or reject, so the new text is under the "Data model" rules.
- **Open questions**: (none)
- **Conventions established**: Merge returns 200 `{"device_id"}`, archive returns 204. Both return 404, 409 with a plain message, or 503 (repeat to republish the kick).; Device list and detail now include `possible_clone_of` (null across clients) and `merged_into`. `since_seq` with no status filter returns every status.

## Requirements Covered
- REQ-19

## Token Usage
14 requests, 1135437 input tokens (1030827 cached), 28011 output tokens, $0.6447
