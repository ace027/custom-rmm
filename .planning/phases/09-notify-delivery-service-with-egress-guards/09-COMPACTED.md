---
phase: 09-notify-delivery-service-with-egress-guards
compacted: 2026-12-17
original_summaries: [09-01-SUMMARY.md, 09-02-SUMMARY.md, 09-03-SUMMARY.md, 09-04-SUMMARY.md]
requirements_satisfied: [REQ-10]
---

# Phase 9: notify delivery service with egress guards — Compacted Summary

## Deliverables
- 09-01 Delivery schema, fan-out and claiming in rmm-db (Complete): crates/rmm-db/migrations/0013_webhook_delivery.sql, crates/rmm-db/src/delivery.rs, crates/rmm-db/src/lib.rs, crates/rmm-db/tests/delivery.rs
- 09-02 Egress guard and Standard Webhooks signer (Complete): Cargo.lock, crates/rmm-server/Cargo.toml, crates/rmm-server/src/main.rs, crates/rmm-server/src/notify/guard.rs, crates/rmm-server/src/notify/mod.rs, crates/rmm-server/src/notify/sign.rs
- 09-03 notify role, worker and dead-letter API (Complete): crates/rmm-api/src/lib.rs, crates/rmm-api/src/webhooks.rs, crates/rmm-api/tests/webhooks.rs, crates/rmm-server/src/main.rs, crates/rmm-server/src/notify/mod.rs, crates/rmm-server/src/notify/worker.rs, crates/rmm-server/src/profile.rs, crates/rmm-server/tests/notify.rs, crates/rmm-server/tests/profile.rs, docs/openapi.json
- 09-04 Network isolation, key wiring and egress check (Complete)

## Decisions
- 09-01: `backoff` returns `std::time::Duration`, not `chrono::Duration`. `sqlx::types::chrono` does not re-export `Duration` and `chrono` is not a direct dependency, so
- 09-01: Wildcard matching uses `starts_with(event_type, left(t, -1))` instead of `LIKE`, so `_` in `action_run.*` is not treated as a LIKE wildcard. The matches are the
- 09-01: `mark_delivered` also increments `attempts`, so it counts total tries. The plan did not say whether it should.
- 09-02: `GuardConfig::for_tests_allow_loopback(allowlist: &str)` takes the allowlist as an argument, which differs from the no-argument signature in the plan. The `allo
- 09-02: The `url` crate is not a dependency. I use `reqwest::Url` and parse the host with `host_str()` instead, so no unplanned dependency was added.
- 09-02: IP-literal hosts must be listed exactly in the allowlist, and wildcard rules never match IP literals.
- 09-03: `Worker::new(Db, Key, GuardConfig)` and `Worker::run_once(&self)` replace the plan's `run_once(pool, key, guard)`, because rmm-server cannot name the pool type 
- 09-03: Tests use `DATABASE_URL` (skipped when unset) instead of `sqlx::test`, and a static lock serializes them on the shared fan-out cursor.
- 09-03: Jitter comes from the bytes of a v4 UUID because rand is not a dependency of rmm-server. `Worker::with_clock` lets a test make a delivery look older than 24 h.
- 09-04: check-egress.sh runs `docker network inspect rmm_egress`, which hardcodes the compose project name `rmm`.

## Conventions and Open Questions
- 09-01 convention: Run `fan_out` and `claim` as `rmm_notify` with `Scope::Service`. The service-scope outbox RLS bypass needs `rmm_notify` to be a member of `rmm_service`, which t
- 09-01 convention: Grant `rmm_notify` to the notify login the same way `rmm_ingest` is granted. I did not find where that is done and did not touch `deploy/`.
- 09-01 convention: `mark_failed` takes the clock as `now` and the jitter as an argument, so the caller supplies randomness in the range -0.2 to 0.2. It returns true when the deliv
- 09-02 convention: The worker must build the request from the host returned by `check_url`, and call `resolve_checked` with that host and port. Then it should call `pinned_client(
- 09-02 convention: `Refusal` implements `Debug` and `PartialEq` only. It has no `Display`, so the worker should format it with `{:?}` for `last_error`.
- 09-02 convention: Remove the `#[allow(dead_code)]` on `mod notify` in main.rs once plan 09-03 uses the module.
- 09-03 convention: Deploy still needs a notify service: `RMM_WEBHOOK_KEY_FILE`, `RMM_WEBHOOK_HOST_ALLOWLIST`, `RMM_DATABASE_URL`, and the notify login granted to `rmm_notify`. `de
- 09-03 convention: `rmm-server notify` has no health listener.
- 09-04 convention: Production needs RMM_WEBHOOK_KEY_HOST_FILE and RMM_WEBHOOK_HOST_ALLOWLIST set
- 09-04 convention: compose fails without them.
- 09-04 convention: notify has no health listener, so it has no healthcheck in either compose file.

## Files Modified
| File | Change |
|------|--------|
| `crates/rmm-db/migrations/0013_webhook_delivery.sql` | 09-01: Delivery schema, fan-out and claiming in rmm-db |
| `crates/rmm-db/src/delivery.rs` | 09-01: Delivery schema, fan-out and claiming in rmm-db |
| `crates/rmm-db/src/lib.rs` | 09-01: Delivery schema, fan-out and claiming in rmm-db |
| `crates/rmm-db/tests/delivery.rs` | 09-01: Delivery schema, fan-out and claiming in rmm-db |
| `Cargo.lock` | 09-02: Egress guard and Standard Webhooks signer |
| `crates/rmm-server/Cargo.toml` | 09-02: Egress guard and Standard Webhooks signer |
| `crates/rmm-server/src/main.rs` | 09-02: Egress guard and Standard Webhooks signer |
| `crates/rmm-server/src/notify/guard.rs` | 09-02: Egress guard and Standard Webhooks signer |
| `crates/rmm-server/src/notify/mod.rs` | 09-02: Egress guard and Standard Webhooks signer |
| `crates/rmm-server/src/notify/sign.rs` | 09-02: Egress guard and Standard Webhooks signer |
| `crates/rmm-api/src/lib.rs` | 09-03: notify role, worker and dead-letter API |
| `crates/rmm-api/src/webhooks.rs` | 09-03: notify role, worker and dead-letter API |
| `crates/rmm-api/tests/webhooks.rs` | 09-03: notify role, worker and dead-letter API |
| `crates/rmm-server/src/main.rs` | 09-03: notify role, worker and dead-letter API |
| `crates/rmm-server/src/notify/mod.rs` | 09-03: notify role, worker and dead-letter API |
| `crates/rmm-server/src/notify/worker.rs` | 09-03: notify role, worker and dead-letter API |
| `crates/rmm-server/src/profile.rs` | 09-03: notify role, worker and dead-letter API |
| `crates/rmm-server/tests/notify.rs` | 09-03: notify role, worker and dead-letter API |
| `crates/rmm-server/tests/profile.rs` | 09-03: notify role, worker and dead-letter API |
| `docs/openapi.json` | 09-03: notify role, worker and dead-letter API |

## Verification
- 09-01 (REQ-10): 4/4 verification commands passed
- 09-02 (REQ-10): 4/4 verification commands passed
- 09-03 (REQ-10): 8/8 verification commands passed
- 09-04 (REQ-10): 4/4 verification commands passed

## Agents
- 09-01: engineering-backend-architect
- 09-02: engineering-security-engineer
- 09-03: engineering-backend-architect
- 09-04: engineering-infrastructure-devops

## Also Covered
- deploy/compose.yaml
- deploy/compose.prod.yaml
- deploy/.env.production.example
- scripts/dev-up.sh
- scripts/check-egress.sh
- .github/workflows/ci.yml
- docs/dev-environment.md
