---
phase: 16-real-time-device-presence-and-change-events
compacted: 2026-12-21
original_summaries: [16-01-SUMMARY.md, 16-02-SUMMARY.md]
requirements_satisfied: [REQ-17]
---

# Phase 16: Real-time device presence and change events — Compacted Summary

## Deliverables
- 16-01 device.online event, richer webhook payload and configurable dev NATS URL (Complete): crates/rmm-api/src/webhooks.rs, crates/rmm-api/tests/webhooks.rs, crates/rmm-db/migrations/0016_device_online_event.sql, crates/rmm-db/src/webhooks.rs, crates/rmm-db/tests/webhooks.rs, deploy/.env.example, deploy/compose.yaml, docs/dev-environment.md
- 16-02 Real-time presence from NATS connect and disconnect events (Complete)

## Decisions
- 16-01: occurred_at is the outbox created_at, formatted as UTC with 6 fractional digits and a Z suffix. This is RFC 3339. I formatted it with `format()` because `Second
- 16-01: seq is the outbox row id.
- 16-01: The existing code feeds notify (crates/rmm-server/src/notify/worker.rs) and dead-letter replays the full OutboxRow through event_payload. I found no replay path
- 16-02: The agent's identity comes only from server-assigned advisory fields (`client.user`, `client.name_tag`), never from `client.name`, which the client chooses itse

## Conventions and Open Questions
- 16-01 convention: Webhook body is now {id, type, seq, occurred_at, data:{id, url, client_id}}.
- 16-01 convention: device.* wildcard subscriptions receive device.online with no further change.
- 16-01 convention: I did not run the DB integration tests, which need Postgres. Run them in CI or locally.
- 16-02 convention: Internal subject `rmm.internal.presence` carries `{"agent_id": uuid, "online": bool, "at": RFC3339}`. `rmm_db::offline` re-exports `DateTime` and `Utc`.

## Files Modified
| File | Change |
|------|--------|
| `crates/rmm-api/src/webhooks.rs` | 16-01: device.online event, richer webhook payload and configurable dev NATS URL |
| `crates/rmm-api/tests/webhooks.rs` | 16-01: device.online event, richer webhook payload and configurable dev NATS URL |
| `crates/rmm-db/migrations/0016_device_online_event.sql` | 16-01: device.online event, richer webhook payload and configurable dev NATS URL |
| `crates/rmm-db/src/webhooks.rs` | 16-01: device.online event, richer webhook payload and configurable dev NATS URL |
| `crates/rmm-db/tests/webhooks.rs` | 16-01: device.online event, richer webhook payload and configurable dev NATS URL |
| `deploy/.env.example` | 16-01: device.online event, richer webhook payload and configurable dev NATS URL |
| `deploy/compose.yaml` | 16-01: device.online event, richer webhook payload and configurable dev NATS URL |
| `docs/dev-environment.md` | 16-01: device.online event, richer webhook payload and configurable dev NATS URL |

## Verification
- 16-01 (REQ-17): 10/10 verification commands passed
- 16-02 (REQ-17): 7/7 verification commands passed

## Agents
- 16-01: engineering-backend-architect
- 16-02: engineering-backend-architect

## Also Covered
- docs/openapi.json
- crates/rmm-server/src/authd.rs
- crates/rmm-server/src/ingest.rs
- crates/rmm-db/src/offline.rs
- crates/rmm-db/tests/presence.rs
- crates/rmm-server/tests/presence.rs
- deploy/nats/nats.conf
