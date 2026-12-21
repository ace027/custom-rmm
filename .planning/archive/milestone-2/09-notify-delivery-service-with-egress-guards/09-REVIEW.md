# Phase 9: notify delivery service with egress guards — Review Summary

## Result: PASSED

**Cycles Used**: 3
**Reviewers**: testing-qa-verification-specialist, engineering-backend-architect, engineering-laravel-specialist
**Evaluators**: code-quality, integration, business-logic
**Completed**: 2026-12-17

## Findings Summary
- Must-fix (blocker, critical, major) found: 1; fixed: 1; unresolved: 0
- Suggestions (minor, advisory): 1
- Deferred (confidence 50-79%): 21
- Hot spots (flagged by 2+ reviewers): `crates/rmm-server/src/notify/guard.rs`, `crates/rmm-db/src/delivery.rs`, `scripts/check-egress.sh`, `crates/rmm-server/src/notify/worker.rs`

## Findings Detail
| ID | Severity | Location | Issue | Reviewers | Confidence | Status |
|----|----------|----------|-------|-----------|------------|--------|
| F-001 | major | `scripts/check-egress.sh:11-16` | The positive control passes whenever the output contains neither `connect 1.1.1.1:80` nor `timed out`. Any other failure also passes. Examples are `docker compose exec` failing because notify is not running, a missing `/usr/local/bin/rmm-server` in the notify image, a clap error, or `unhealthy: ...`. `probe()` also swallows the exit status with `// true`. | evaluator:code-quality, evaluator:integration | 90% | fixed |
| F-002 | advisory | `scripts/check-egress.sh:22-29` | F-001 is fixed, and I found no defect. The control now passes only in two cases. One is exit 0 with empty output, which means a 2xx reply. The other is a non-zero exit with output starting `unhealthy:`, which means the connect succeeded and the reply was non-2xx. `probe()` records the exit status in `rc` instead of discarding it. A stopped notify container, a missing binary, a clap error or a `healthcheck timed out` all fall into the `fail` branch. I checked this against `crates/rmm-server/src/main.rs:94-133, 209-211`. The `unhealthy:` text is printed with `{err:#}` and no wrapping context. A failed connect prints `connect 1.1.1.1:80: ...`, which the ingest and authd probes match. | engineering-laravel-specialist | 85% | deferred |

## Reviewer Verdicts
- Cycle 1, testing-qa-verification-specialist: **NEEDS WORK**
- Cycle 1, engineering-backend-architect: **PASS**
- Cycle 1, engineering-laravel-specialist: **PASS**
- Cycle 1, evaluator:code-quality: **NEEDS WORK**
- Cycle 1, evaluator:integration: **NEEDS WORK**
- Cycle 1, evaluator:business-logic: **NEEDS WORK**
- Cycle 2, testing-qa-verification-specialist: **PASS**
- Cycle 2, engineering-backend-architect: **PASS**
- Cycle 2, engineering-laravel-specialist: **NEEDS WORK**
- Cycle 2, evaluator:code-quality: **NEEDS WORK**
- Cycle 3, testing-qa-verification-specialist: **PASS**
- Cycle 3, engineering-backend-architect: **PASS**
- Cycle 3, engineering-laravel-specialist: **PASS**
- Cycle 3, evaluator:code-quality: **PASS**

## Suggestions (Not Required)
- F-002 `scripts/check-egress.sh`: F-001 is fixed, and I found no defect. The control now passes only in two cases. One is exit 0 with empty output, which means a 2xx reply. The other is a non-zero exit with output starting `unhealthy:`, which means the connect succeeded and the reply was non-2xx. `probe()` records the exit status in `rc` instead of discarding it. A stopped notify container, a missing binary, a clap error or a `healthcheck timed out` all fall into the `fail` branch. I checked this against `crates/rmm-server/src/main.rs:94-133, 209-211`. The `unhealthy:` text is printed with `{err:#}` and no wrapping context. A failed connect prints `connect 1.1.1.1:80: ...`, which the ingest and authd probes match. (fix: None.)

## Deferred (Medium Confidence)
- `crates/rmm-server/src/notify/guard.rs` [major, 75%]: `resolve_checked` runs `tokio::net::lookup_host` with no timeout. The 5 s timeout in `pinned_client` only covers the HTTP request. If a receiver's DNS server hangs, that delivery task hangs holding a concurrency permit. `run_once` waits on every task with `join_next`, so the whole cycle stalls.
- `crates/rmm-db/migrations/0013_webhook_delivery.sql` [minor, 70%]: `msp.webhook_delivery` gets one row per event per subscription and nothing ever deletes the 'delivered' rows. `tenant.webhook_outbox` is also never pruned after fan-out. A subscription with 10 events/s adds about 860k rows a day. The `(status, next_attempt_at)` index and the NOT EXISTS probe in `claim` keep growing with them.
- `crates/rmm-db/src/delivery.rs` [minor, 55%]: Fan-out reads the outbox in `(xid, id)` order. Per-resource ordering in `claim` uses `outbox_id` alone. Transaction A begins first (lower xid) and calls `nextval` late, so it gets the higher `id`. Transaction B begins later with a higher xid and a lower `id`. When A's row is fanned out and delivered first, B's lower-id delivery for the same resource arrives afterwards and is never blocked. The NOT EXISTS check only sees deliveries that already exist.
- `crates/rmm-db/migrations/0013_webhook_delivery.sql` [minor, 60%]: `GRANT SELECT, UPDATE ON msp.webhook_delivery TO rmm_api` allows the API role to update every column. The API only needs to set `status`, `attempts`, `next_attempt_at`, `created_at` and `lease_until` for replay.
- `crates/rmm-api/src/webhooks.rs` [minor, 55%]: `list_dead_letters` never checks that subscription `id` exists. `GET /api/v1/webhooks/<random uuid>/dead-letters` returns 200 with an empty page. Every other `{id}` endpoint in this module returns 404 for an unknown id.
- `crates/rmm-server/src/notify/worker.rs (also crates/rmm-server/src/notify/guard.rs)` [minor, 55%]: A cycle leases 32 deliveries for 30 s but sends them only 8 at a time. The 5 s timeout lives on the reqwest client, so it does not cover `resolve_checked`, whose `tokio::net::lookup_host` has no timeout. Take a slow resolver and 4 waves of slow receivers. The later deliveries are leased at claim time but only start after the earlier waves finish. If a wave overruns, `lease_until` passes and the next cycle's `claim` can lease the same delivery again. The receiver then gets the same event twice while the first send is still in flight.
- `crates/rmm-server/src/notify/guard.rs, crates/rmm-server/src/notify/worker.rs` [minor, 60%]: `resolve_checked` calls `tokio::net::lookup_host` with no timeout. The 5 s timeout applies only to the HTTP request. Up to 32 deliveries are leased for 30 s, but only 8 run at a time, and the permit is acquired before each task is spawned. A slow or hanging resolver can therefore hold a task past the lease. Another worker can then reclaim the delivery and send it twice. A late `record` call can also overwrite the other worker's outcome.
- `crates/rmm-db/src/delivery.rs` [minor, 60%]: `mark_delivered` and `mark_failed` update by `id` only. They do not require `status = 'pending'` or that the caller still holds the lease. `mark_failed` locks the row but ignores its current status.
- `crates/rmm-server/src/notify/guard.rs` [minor, 50%]: `forbidden_v4` omits some non-global ranges: 192.0.0.0/24, 192.0.2.0/24, 198.18.0.0/15 and 198.51.100.0/24. It also omits 203.0.113.0/24. The IPv6 checks omit the documentation prefix 2001:db8::/32. IPv6 loopback, link-local, ULA and the IPv4-embedded forms are covered.
- `crates/rmm-server/src/notify/worker.rs` [advisory, 50%]: If the clock fails (`duration_since` error) or the timestamp conversion fails, the timestamp silently becomes 0 and the request is signed with `webhook-timestamp: 0`.
- `crates/rmm-server/tests/notify.rs` [minor, 55%]: Every integration test starts with `let Some(db) = database_url() else { return };`. Without a DB URL they pass silently. The worker-level tests only exercise a production guard refusing loopback http (`production_guard_refuses_loopback_http`) and a redirect (`redirects_are_not_followed`). The private-IP, link-local and metadata refusals, and the allowlist miss, are covered only by guard unit tests, not through `attempt` or `record`.
- `deploy/compose.prod.yaml` [minor, 60%]: The `notify` service has no `healthcheck`, although every other long-running service (api, ingest, authd, nats, timescale, nginx) has one. `notify::worker::run` has no health listener.
- `crates/rmm-server/src/notify/worker.rs` [minor, 60%]: The lease is 30 s, but a cycle claims 32 deliveries and sends them 8 at a time, each with a 5 s request timeout. The lease clock starts at claim time. `resolve_checked` uses `lookup_host`, which has no timeout, and runs before the 5 s client timeout starts.
- `crates/rmm-server/src/notify/worker.rs` [minor, 55%]: A refusal is stored as `format!("refused: {r:?}")`. That puts debug output such as `ForbiddenAddress(10.0.0.5)` and `Resolve(<io error text>)` into `last_error`. The API returns `last_error` verbatim from the dead-letter listing.
- `deploy/compose.prod.yaml` [advisory, 55%]: `api` is also attached to `egress` (for Entra OIDC/JWKS), but the stated goal is that notify is the only server process allowed outbound connections. The exception is documented in the compose comments and `docs/dev-environment.md`, and `check-egress.sh` enforces exactly `api, notify`. The goal and the criterion text are still not met literally.
- `deploy/compose.yaml, deploy/compose.prod.yaml, scripts/check-egress.sh` [major, 70%]: The `api` service is attached to the `egress` network. `check-egress.sh` enforces `api` and `notify` as the exact egress members, and a comment calls this a "documented exception" (Entra OIDC/JWKS).
- `crates/rmm-server/src/notify/worker.rs, crates/rmm-server/src/notify/guard.rs` [major, 75%]: The 30 s lease starts when the batch is claimed. Up to 32 deliveries are claimed, but only 8 run at a time, and each request can take 5 s. `lookup_host` in `resolve_checked` has no timeout. Later deliveries in the batch can therefore outlive their lease before they are sent or recorded.
- `crates/rmm-db/src/delivery.rs` [minor, 70%]: `replay` does not check the subscription's status. A dead delivery of a deleted subscription is reset to pending and the API returns 204. `claim` then never picks it up.
- `crates/rmm-db/src/delivery.rs` [minor, 50%]: The not-exists clause makes any earlier pending delivery for the same resource block later ones. This includes one in backoff of up to 6 h and one waiting for its 24 h dead-letter point.
- `scripts/check-egress.sh` [minor, 60%]: The network name `rmm_egress` hardcodes the compose project name. It is not derived from `compose config` or `docker compose ps`.
- `scripts/check-egress.sh` [minor, 55%]: The network name `rmm_egress` is hard-coded. The `compose` array runs `docker compose -f deploy/compose.yaml` with no `-p`. The `docker network inspect` call on line 37 does not go through compose, so it relies on the project name resolving to `rmm`. If the compose file has no top-level `name:` and the checkout directory or `COMPOSE_PROJECT_NAME` differs, the check fails with the misleading message "is the dev stack up?".

## Fixes Applied
- cycle 1: engineering-senior-developer on F-001 (done); checks 16/19 passed
- cycle 2: engineering-senior-developer on F-001 (done); checks 16/19 passed
- minor findings: engineering-senior-developer on F-002, F-002, F-004 (partial); engineering-backend-architect on F-001, F-003, F-005, F-009, F-010 (done); left as is: F-002 (first, advisory): no change needed, as the finding says. / F-002 (retention): not fixed. Pruning delivered and dead rows needs a design decision on retention periods and where the job runs, and it touches notify code outside the allowed files. Only the partial-index part was done. / F-003 not fixed in code: ordering on (xid, outbox_id) needs a new xid column on webhook_delivery, which means a migration and a design decision. I documented the best-effort ordering in the fan_out doc comment instead.; checks failed (8/19), changes undone

## Cycle Delta
- cycle 1: 1 out-of-domain finding(s) filtered (testing-qa-verification-specialist on backend, owner engineering-backend-architect); see .planning/logs/authority-decisions-2026-12-17.log
- cycle 1: 1 must-fix, 0 suggestions, 19 deferred, 0 dropped (low confidence)
- cycle 2: 2 out-of-domain finding(s) filtered (testing-qa-verification-specialist on backend, owner engineering-backend-architect; engineering-laravel-specialist on backend, owner engineering-backend-architect); see .planning/logs/authority-decisions-2026-12-17.log
- cycle 2: 1 must-fix (resolved 0, new 0, unchanged 1), 0 suggestions, 1 deferred, 0 dropped (low confidence)
- cycle 3: 0 must-fix (resolved 1, new 0, unchanged 0), 1 suggestions, 1 deferred, 0 dropped (low confidence)

## Coverage
No coverage data found (looked for coverage/coverage-summary.json, coverage-summary.json, coverage/lcov.info, lcov.info, coverage.xml, coverage/cobertura-coverage.xml, coverage/coverage.xml, coverage.txt, coverage/coverage.txt). Advisory only: run the test suite with coverage to check review.coverage_thresholds.
