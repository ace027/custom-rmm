# Plan 08-01 Summary: Webhook schema, outbox triggers and repository

## Result
**Status**: Complete
**Wave**: 1
**Agent**: engineering-backend-architect
**Completed**: 2026-12-17

## Agent Selection Rationale

| Candidate | Semantic | Heuristic | Memory | Total | Source |
|-----------|----------|-----------|--------|-------|--------|
| engineering-backend-architect | — | 12 | 2.17 | 14.17 | mandatory |
| engineering-senior-developer | — | 17 | 1.88 | 18.88 | heuristic |
| testing-qa-verification-specialist | — | 16 | 2.49 | 18.490000000000002 | heuristic |

- **Task type detected**: implementation
- **Confidence**: LOW
- **Adapter**: claude-code
- **Model tier**: sonnet

## Completed Tasks
- [x] Task 1: Migration 0012 (done)
- [x] Task 2: webhooks.rs repository (done)
- [x] Task 3: DB tests (done)

## Files Modified
- `crates/rmm-db/migrations/0012_webhooks.sql`
- `crates/rmm-db/src/lib.rs`
- `crates/rmm-db/src/webhooks.rs`
- `crates/rmm-db/tests/webhooks.rs`

## Verification Results
4/4 verification commands passed (run by Triad after the agent finished).

## Verification Commands
| Command | Exit Code | Result |
|---------|-----------|--------|
| `bash -c 'SQLX_OFFLINE=true DATABASE_URL="postgres://rmm:$(sed -n s/^RMM_PG_PASSWORD=//p deploy/.env)@localhost:5432/rmm" cargo test -p rmm-db'` | 0 | PASS |
| `cargo clippy -p rmm-db --all-targets -- -D warnings` | 0 | PASS |
| `cargo test -p rmm-db --lib webhooks` | 0 | PASS |
| `bash -c 'SQLX_OFFLINE=true DATABASE_URL="postgres://rmm:$(sed -n s/^RMM_PG_PASSWORD=//p deploy/.env)@localhost:5432/rmm" cargo test -p rmm-db --test webhooks'` | 0 | PASS |

## Key Decisions
- The outbox has two policies. SELECT uses scope() or (is_service() and rmm_service membership), like the other tenant tables. INSERT uses WITH CHECK (true). A single scope-based check would reject definer-trigger inserts, because current_user is the function owner and fails the pg_has_role test. No API role holds INSERT, and a test checks that a direct insert fails.
- Device events fire only when status, hostname, site_id or inventory_hash changes (IS DISTINCT FROM).
- action_run.finished fires on any change to a non-queued status.
- enrollment_token.used fires when uses increases.
- client.offboarded fires only on an active to disabled change, so repeat offboards write nothing. Its resource_id is psa_company_id, or the client uuid when that is null.
- serde_json is not an rmm-db dependency and Cargo.toml is outside my file list. event_payload therefore builds the object from sqlx::types::JsonValue by hand and returns that type, which is serde_json::Value.
- The timestamp is formatted as %Y-%m-%dT%H:%M:%SZ (second precision, UTC), because chrono's SecondsFormat is not re-exported by sqlx.

## Issues Encountered
(none)

## Escalations
(none)

## Handoff Context
- **Key outputs**: crates/rmm-db/migrations/0012_webhooks.sql; crates/rmm-db/src/lib.rs; crates/rmm-db/src/webhooks.rs; crates/rmm-db/tests/webhooks.rs
- **Decisions made**: The outbox has two policies. SELECT uses scope() or (is_service() and rmm_service membership), like the other tenant tables. INSERT uses WITH CHECK (true). A single scope-based check would reject definer-trigger inserts, because current_user is the function owner and fails the pg_has_role test. No API role holds INSERT, and a test checks that a direct insert fails.; Device events fire only when status, hostname, site_id or inventory_hash changes (IS DISTINCT FROM).; action_run.finished fires on any change to a non-queued status.; enrollment_token.used fires when uses increases.; client.offboarded fires only on an active to disabled change, so repeat offboards write nothing. Its resource_id is psa_company_id, or the client uuid when that is null.; serde_json is not an rmm-db dependency and Cargo.toml is outside my file list. event_payload therefore builds the object from sqlx::types::JsonValue by hand and returns that type, which is serde_json::Value.; The timestamp is formatted as %Y-%m-%dT%H:%M:%SZ (second precision, UTC), because chrono's SecondsFormat is not re-exported by sqlx.
- **Open questions**: (none)
- **Conventions established**: Phase 9 reads the outbox with webhooks::outbox_after(tx, after_id, limit). rmm_api has SELECT on tenant.webhook_outbox. Under a Service scope the reader must be a member of rmm_service.; Subscription rows keep secret_ct and secret_nonce in the table. SubscriptionRow never exposes them, so notify must read the secret columns itself.; rotate_secret keeps the previous secret until now()+ttl. Phase 8-02 passes 86400.; EVENT_TYPES is the validation list. Wildcards like device.* are allowed by the context design, but the DB does not validate them.

## Requirements Covered
- REQ-09

## Token Usage
12 requests, 645254 input tokens (585179 cached), 16319 output tokens, $0.4304
