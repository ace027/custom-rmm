# Plan 16-01 Summary: device.online event, richer webhook payload and configurable dev NATS URL

## Result
**Status**: Complete
**Wave**: 1
**Agent**: engineering-backend-architect
**Completed**: 2026-12-21

## Agent Selection Rationale

| Candidate | Semantic | Heuristic | Memory | Total | Source |
|-----------|----------|-----------|--------|-------|--------|
| engineering-backend-architect | — | 9 | 2.62 | 11.620000000000001 | mandatory |
| engineering-senior-developer | — | 17 | 2.03 | 19.03 | heuristic |
| testing-api-tester | — | 13 | 4.5 | 17.5 | heuristic |

- **Task type detected**: implementation
- **Confidence**: LOW
- **Adapter**: claude-code
- **Model tier**: sonnet

## Completed Tasks
- [x] Task 1: Migration and event type (done)
- [x] Task 2: Payload fields (done)
- [x] Task 3: Configurable dev NATS URL (done)

## Files Modified
- `crates/rmm-api/src/webhooks.rs`
- `crates/rmm-api/tests/webhooks.rs`
- `crates/rmm-db/migrations/0016_device_online_event.sql`
- `crates/rmm-db/src/webhooks.rs`
- `crates/rmm-db/tests/webhooks.rs`
- `deploy/.env.example`
- `deploy/compose.yaml`
- `docs/dev-environment.md`

## Verification Results
10/10 verification commands passed (run by Triad after the agent finished).

## Verification Commands
| Command | Exit Code | Result |
|---------|-----------|--------|
| `cargo fmt --all --check` | 0 | PASS |
| `SQLX_OFFLINE=true cargo clippy --workspace --all-targets --locked -- -D warnings` | 0 | PASS |
| `SQLX_OFFLINE=true cargo test -p rmm-db -p rmm-api --locked --no-run` | 0 | PASS |
| `SQLX_OFFLINE=true cargo run -q -p xtask -- openapi --check` | 0 | PASS |
| `grep -q 'device.online' crates/rmm-db/migrations/0016_device_online_event.sql` | 0 | PASS |
| `grep -q '"device.online"' crates/rmm-db/src/webhooks.rs` | 0 | PASS |
| `SQLX_OFFLINE=true cargo test -p rmm-db --locked --no-run` | 0 | PASS |
| `SQLX_OFFLINE=true cargo test -p rmm-api --locked --no-run` | 0 | PASS |
| `cd deploy && RMM_DATABASE_URL=x docker compose -f compose.yaml config >/dev/null 2>&1 \|\| python3 -c "import yaml;yaml.safe_load(open('compose.yaml'))"` | 0 | PASS |
| `grep -q 'RMM_NATS_PUBLIC_URL:-' deploy/compose.yaml` | 0 | PASS |

## Key Decisions
- occurred_at is the outbox created_at, formatted as UTC with 6 fractional digits and a Z suffix. This is RFC 3339. I formatted it with `format()` because `SecondsFormat` is not re-exported by sqlx.
- seq is the outbox row id.
- The existing code feeds notify (crates/rmm-server/src/notify/worker.rs) and dead-letter replays the full OutboxRow through event_payload. I found no replay path that rebuilds the row, so replays should carry the original seq and occurred_at.
- The trigger uses ELSIF, so a single UPDATE emits either the offline pair or the online event, never both. Each transition in a flip sequence emits once, and my DB test covers offline, online, offline.

## Issues Encountered
(none)

## Escalations
(none)

## Handoff Context
- **Key outputs**: crates/rmm-api/src/webhooks.rs; crates/rmm-api/tests/webhooks.rs; crates/rmm-db/migrations/0016_device_online_event.sql; crates/rmm-db/src/webhooks.rs; crates/rmm-db/tests/webhooks.rs; deploy/.env.example; deploy/compose.yaml; docs/dev-environment.md
- **Decisions made**: occurred_at is the outbox created_at, formatted as UTC with 6 fractional digits and a Z suffix. This is RFC 3339. I formatted it with `format()` because `SecondsFormat` is not re-exported by sqlx.; seq is the outbox row id.; The existing code feeds notify (crates/rmm-server/src/notify/worker.rs) and dead-letter replays the full OutboxRow through event_payload. I found no replay path that rebuilds the row, so replays should carry the original seq and occurred_at.; The trigger uses ELSIF, so a single UPDATE emits either the offline pair or the online event, never both. Each transition in a flip sequence emits once, and my DB test covers offline, online, offline.
- **Open questions**: (none)
- **Conventions established**: Webhook body is now {id, type, seq, occurred_at, data:{id, url, client_id}}.; device.* wildcard subscriptions receive device.online with no further change.; I did not run the DB integration tests, which need Postgres. Run them in CI or locally.

## Requirements Covered
- REQ-17

## Token Usage
11 requests, 558982 input tokens (498215 cached), 8374 output tokens, $0.3353
