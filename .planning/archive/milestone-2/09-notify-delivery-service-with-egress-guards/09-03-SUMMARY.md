# Plan 09-03 Summary: notify role, worker and dead-letter API

## Result
**Status**: Complete
**Wave**: 2
**Agent**: engineering-backend-architect
**Completed**: 2026-12-17
**Failure Class**: ENVIRONMENT (auto-remediated: one retry passed) — cargo:warning=/root/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/ring-0.17.14/crypto/fipsmodule/bn/montgomery_inv.c:105:1: fatal error: error writing to /tmp/ccJEoQOa.s: No space left on devic

## Agent Selection Rationale

| Candidate | Semantic | Heuristic | Memory | Total | Source |
|-----------|----------|-----------|--------|-------|--------|
| engineering-backend-architect | — | 11 | 2.23 | 13.23 | mandatory |
| testing-qa-verification-specialist | — | 16 | 2.54 | 18.54 | heuristic |
| engineering-senior-developer | — | 16 | 1.88 | 17.88 | heuristic |

- **Task type detected**: implementation
- **Confidence**: LOW
- **Adapter**: claude-code
- **Model tier**: sonnet

## Completed Tasks
- [x] Task 1: Worker and role (done)
- [x] Task 2: Delivery integration test (done)
- [x] Task 3: Dead-letter API (done)

## Files Modified
- `crates/rmm-api/src/lib.rs`
- `crates/rmm-api/src/webhooks.rs`
- `crates/rmm-api/tests/webhooks.rs`
- `crates/rmm-server/src/main.rs`
- `crates/rmm-server/src/notify/mod.rs`
- `crates/rmm-server/src/notify/worker.rs`
- `crates/rmm-server/src/profile.rs`
- `crates/rmm-server/tests/notify.rs`
- `crates/rmm-server/tests/profile.rs`
- `docs/openapi.json`

## Verification Results
8/8 verification commands passed (run by Triad after the agent finished).

## Verification Commands
| Command | Exit Code | Result |
|---------|-----------|--------|
| `bash -c 'SQLX_OFFLINE=true DATABASE_URL="postgres://rmm:$(sed -n s/^RMM_PG_PASSWORD=//p deploy/.env)@localhost:5432/rmm" cargo test -p rmm-server -p rmm-api'` | 0 | PASS |
| `cargo clippy -p rmm-server -p rmm-api --all-targets -- -D warnings` | 0 | PASS |
| `cargo run -q -p xtask -- openapi --check` | 0 | PASS |
| `cargo build -p rmm-server` | 0 | PASS |
| `cargo test -p rmm-server --test profile` | 0 | PASS |
| `cargo clippy -p rmm-server --all-targets -- -D warnings` | 0 | PASS |
| `bash -c 'SQLX_OFFLINE=true DATABASE_URL="postgres://rmm:$(sed -n s/^RMM_PG_PASSWORD=//p deploy/.env)@localhost:5432/rmm" cargo test -p rmm-server --test notify'` | 0 | PASS |
| `bash -c 'SQLX_OFFLINE=true DATABASE_URL="postgres://rmm:$(sed -n s/^RMM_PG_PASSWORD=//p deploy/.env)@localhost:5432/rmm" cargo test -p rmm-api --test webhooks'` | 0 | PASS |

## Key Decisions
- `Worker::new(Db, Key, GuardConfig)` and `Worker::run_once(&self)` replace the plan's `run_once(pool, key, guard)`, because rmm-server cannot name the pool type without sqlx.
- Tests use `DATABASE_URL` (skipped when unset) instead of `sqlx::test`, and a static lock serializes them on the shared fan-out cursor.
- Jitter comes from the bytes of a v4 UUID because rand is not a dependency of rmm-server. `Worker::with_clock` lets a test make a delivery look older than 24 h.
- Notify is exempt from the root-pubkeys production check and requires `RMM_WEBHOOK_KEY_FILE` and `RMM_WEBHOOK_HOST_ALLOWLIST`.
- Dead-letter paging uses `?before=<delivery id>&limit=1..200` (default 50) and returns `{items, next_before}`.

## Issues Encountered
- The disk filled during earlier runs. After the cleanup about 20 GB is free, and the next full rebuild of those crates will take longer.
- The payload from `event_payload` has no timestamp field, so the plan's wording cannot hold. The test asserts `id`, `type` and `data{id,url}`. The timestamp is the `webhook-timestamp` header.
- Auto-remediated: cargo:warning=/root/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/ring-0.17.14/crypto/fipsmodule/bn/montgomery_inv.c:105:1: fatal error: error writing to /tmp/ccJEoQOa.s: No space left on devic → one retry → passed

## Escalations
| # | Severity | Type | Decision | Status | Resolution |
|---|----------|------|----------|--------|------------|
| 1 | info | dependency | Add `sqlx` as a dev-dependency of crates/rmm-server (workspace) so notify tests can use `#[sqlx::test]` and read delivery rows. | pending |  |

- #1 context: Not done because `Cargo.toml` is outside this plan's file list. Without it, the 500-backoff test cannot read `next_attempt_at`, and `attempts` is only checked in the dead-after-24 h test.

## Handoff Context
- **Key outputs**: crates/rmm-api/src/lib.rs; crates/rmm-api/src/webhooks.rs; crates/rmm-api/tests/webhooks.rs; crates/rmm-server/src/main.rs; crates/rmm-server/src/notify/mod.rs; crates/rmm-server/src/notify/worker.rs; crates/rmm-server/src/profile.rs; crates/rmm-server/tests/notify.rs; crates/rmm-server/tests/profile.rs; docs/openapi.json
- **Decisions made**: `Worker::new(Db, Key, GuardConfig)` and `Worker::run_once(&self)` replace the plan's `run_once(pool, key, guard)`, because rmm-server cannot name the pool type without sqlx.; Tests use `DATABASE_URL` (skipped when unset) instead of `sqlx::test`, and a static lock serializes them on the shared fan-out cursor.; Jitter comes from the bytes of a v4 UUID because rand is not a dependency of rmm-server. `Worker::with_clock` lets a test make a delivery look older than 24 h.; Notify is exempt from the root-pubkeys production check and requires `RMM_WEBHOOK_KEY_FILE` and `RMM_WEBHOOK_HOST_ALLOWLIST`.; Dead-letter paging uses `?before=<delivery id>&limit=1..200` (default 50) and returns `{items, next_before}`.
- **Open questions**: (none)
- **Conventions established**: Deploy still needs a notify service: `RMM_WEBHOOK_KEY_FILE`, `RMM_WEBHOOK_HOST_ALLOWLIST`, `RMM_DATABASE_URL`, and the notify login granted to `rmm_notify`. `deploy/` was off-limits here.; `rmm-server notify` has no health listener.

## Requirements Covered
- REQ-10

## Token Usage
33 requests, 3552140 input tokens (3415185 cached), 44856 output tokens, $1.4740
