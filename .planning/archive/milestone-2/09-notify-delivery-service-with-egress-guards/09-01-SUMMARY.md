# Plan 09-01 Summary: Delivery schema, fan-out and claiming in rmm-db

## Result
**Status**: Complete
**Wave**: 1
**Agent**: engineering-backend-architect
**Completed**: 2026-12-17

## Agent Selection Rationale

| Candidate | Semantic | Heuristic | Memory | Total | Source |
|-----------|----------|-----------|--------|-------|--------|
| engineering-backend-architect | — | 9 | 2.23 | 11.23 | mandatory |
| testing-qa-verification-specialist | — | 16 | 2.54 | 18.54 | heuristic |
| engineering-senior-developer | — | 16 | 1.88 | 17.88 | heuristic |

- **Task type detected**: implementation
- **Confidence**: LOW
- **Adapter**: claude-code
- **Model tier**: sonnet

## Completed Tasks
- [x] Task 1: Migration 0013 (done)
- [x] Task 2: delivery.rs (done)
- [x] Task 3: DB tests (done)

## Files Modified
- `crates/rmm-db/migrations/0013_webhook_delivery.sql`
- `crates/rmm-db/src/delivery.rs`
- `crates/rmm-db/src/lib.rs`
- `crates/rmm-db/tests/delivery.rs`

## Verification Results
4/4 verification commands passed (run by Triad after the agent finished).

## Verification Commands
| Command | Exit Code | Result |
|---------|-----------|--------|
| `bash -c 'SQLX_OFFLINE=true DATABASE_URL="postgres://rmm:$(sed -n s/^RMM_PG_PASSWORD=//p deploy/.env)@localhost:5432/rmm" cargo test -p rmm-db'` | 0 | PASS |
| `cargo clippy -p rmm-db --all-targets -- -D warnings` | 0 | PASS |
| `cargo test -p rmm-db --lib delivery` | 0 | PASS |
| `bash -c 'SQLX_OFFLINE=true DATABASE_URL="postgres://rmm:$(sed -n s/^RMM_PG_PASSWORD=//p deploy/.env)@localhost:5432/rmm" cargo test -p rmm-db --test delivery'` | 0 | PASS |

## Key Decisions
- `backoff` returns `std::time::Duration`, not `chrono::Duration`. `sqlx::types::chrono` does not re-export `Duration` and `chrono` is not a direct dependency, so using it would have meant editing `Cargo.toml`. The 24 h dead check and the `next_attempt_at` arithmetic run in SQL, with `now` bound as a parameter.
- Wildcard matching uses `starts_with(event_type, left(t, -1))` instead of `LIKE`, so `_` in `action_run.*` is not treated as a LIKE wildcard. The matches are the same.
- `mark_delivered` also increments `attempts`, so it counts total tries. The plan did not say whether it should.
- `fan_out` locks the cursor row with `select … for update` first, so concurrent fan-outs are serialized.
- Backoff reaches the 6 h cap at attempt 11. Attempt 10 gives 15360 s.
- The new tests insert outbox rows directly instead of through the phase 8 triggers, which `tests/webhooks.rs` already covers.

## Issues Encountered
- The disk filled to 100% during the build, so I deleted `target/debug/incremental` entries older than 30 minutes. That is cache only.
- Outbox xids from parallel tests on the same cluster can hold back the xmin horizon. The tests use a `settle` helper to wait for it, as `tests/devices.rs` does.

## Escalations
(none)

## Handoff Context
- **Key outputs**: crates/rmm-db/migrations/0013_webhook_delivery.sql; crates/rmm-db/src/delivery.rs; crates/rmm-db/src/lib.rs; crates/rmm-db/tests/delivery.rs
- **Decisions made**: `backoff` returns `std::time::Duration`, not `chrono::Duration`. `sqlx::types::chrono` does not re-export `Duration` and `chrono` is not a direct dependency, so using it would have meant editing `Cargo.toml`. The 24 h dead check and the `next_attempt_at` arithmetic run in SQL, with `now` bound as a parameter.; Wildcard matching uses `starts_with(event_type, left(t, -1))` instead of `LIKE`, so `_` in `action_run.*` is not treated as a LIKE wildcard. The matches are the same.; `mark_delivered` also increments `attempts`, so it counts total tries. The plan did not say whether it should.; `fan_out` locks the cursor row with `select … for update` first, so concurrent fan-outs are serialized.; Backoff reaches the 6 h cap at attempt 11. Attempt 10 gives 15360 s.; The new tests insert outbox rows directly instead of through the phase 8 triggers, which `tests/webhooks.rs` already covers.
- **Open questions**: (none)
- **Conventions established**: Run `fan_out` and `claim` as `rmm_notify` with `Scope::Service`. The service-scope outbox RLS bypass needs `rmm_notify` to be a member of `rmm_service`, which the migration grants.; Grant `rmm_notify` to the notify login the same way `rmm_ingest` is granted. I did not find where that is done and did not touch `deploy/`.; `mark_failed` takes the clock as `now` and the jitter as an argument, so the caller supplies randomness in the range -0.2 to 0.2. It returns true when the delivery went dead.; `claim` leaves the lease in place after a failure only until `mark_failed` or `mark_delivered` clears it.; `dead_letters` pages newest first with `before` as a delivery id. `replay` returns the subscription id so the API can audit `webhook.replay`.; `rmm_api` has SELECT and UPDATE on `msp.webhook_delivery`. `msp.webhook_delivery` has no RLS.

## Requirements Covered
- REQ-10

## Token Usage
19 requests, 1172653 input tokens (1102698 cached), 24913 output tokens, $0.6445
