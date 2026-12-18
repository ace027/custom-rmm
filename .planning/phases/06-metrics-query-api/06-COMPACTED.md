---
phase: 06-metrics-query-api
compacted: 2026-12-17
original_summaries: [06-01-SUMMARY.md, 06-02-SUMMARY.md]
requirements_satisfied: [REQ-06]
---

# Phase 6: Metrics query API — Compacted Summary

## Deliverables
- 06-01 Bucketed metrics query in rmm-db (Complete): crates/rmm-db/src/lib.rs, crates/rmm-db/src/metrics.rs, crates/rmm-db/tests/metrics.rs
- 06-02 Metrics endpoint with limits and rate limiting (Complete): crates/rmm-api/src/metrics.rs, crates/rmm-api/tests/metrics.rs

## Decisions
- 06-01: The time range is `[from, to)`, so `to` is exclusive.
- 06-01: The bucket width is bound as `f64` seconds into `make_interval(secs => $5)`.
- 06-01: `pick_bucket` treats a negative window as 0.
- 06-02: Rate limit runs before validation; a 429 is built in the handler (ApiError::TooManyRequests has no Retry-After), keyed by claims.identity(). Retry-After is whol
- 06-02: Device lookup uses device_detail under caller.scope; the series then runs under Scope::Clients([device.client_id]). Admin therefore reads through the view too.
- 06-02: The default from is computed with DateTime::from_timestamp, because sqlx's chrono re-export does not expose Duration or TimeDelta. This drops sub-second precisi

## Conventions and Open Questions
- 06-01 convention: Wave 2 should map SQLSTATE 57014 on `metric_series` errors to a 503. The function has no error mapping of its own.
- 06-01 convention: The caller must run `metric_series` inside `begin_scoped(Scope::Clients([client_id]))`. Under `Scope::Service` it returns an empty vec.
- 06-01 convention: Plan 06-02 should validate `to - from` and reject it if `pick_bucket` returns `None`.
- 06-02 convention: The limiter is a process-wide static in metrics.rs, with a shortcut comment about replicas. New tests on this route must use distinct caller ids.
- 06-02 convention: The dev token helper defaults oid to "s". Metrics tests override sub and oid per caller.

## Files Modified
| File | Change |
|------|--------|
| `crates/rmm-db/src/lib.rs` | 06-01: Bucketed metrics query in rmm-db |
| `crates/rmm-db/src/metrics.rs` | 06-01: Bucketed metrics query in rmm-db |
| `crates/rmm-db/tests/metrics.rs` | 06-01: Bucketed metrics query in rmm-db |
| `crates/rmm-api/src/metrics.rs` | 06-02: Metrics endpoint with limits and rate limiting |
| `crates/rmm-api/tests/metrics.rs` | 06-02: Metrics endpoint with limits and rate limiting |

## Verification
- 06-01 (REQ-06): 4/4 verification commands passed
- 06-02 (REQ-06): 6/6 verification commands passed

## Agents
- 06-01: engineering-backend-architect
- 06-02: engineering-backend-architect

## Also Covered
- crates/rmm-api/src/lib.rs
- docs/openapi.json
