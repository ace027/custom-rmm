# Phase 6: Metrics query API -- Context

## Phase Goal
Per-device metric series are queryable with hard limits that protect the database

## Requirements Covered
- REQ-06: Per-device metrics query API: window <= 30 days within retention, server-chosen buckets, <= 2000 points, statement timeout, per-caller rate limit

## What Already Exists (from prior phases)
- ts_private.metrics(time, client_id, device_id, metric, value) hypertable, 90-day retention; tenant.metrics_v security_barrier view filtered by client_id = ANY(rmm.scope()) with NO service bypass; rmm_api has SELECT on the view only
- Phase 4: rmm-db devices::device_detail(tx, id) and rmm-api devices.rs conventions; Caller { claims, kind, scope } with Admin = Scope::Service (which sees nothing through metrics_v)

## Key Design Decisions
- Route: GET /api/v1/devices/{device_id}/metrics?metric=<name>&from=<rfc3339>&to=<rfc3339>, Caller (Admin, Technician, Integration). One metric per request; metric matches ^[a-z0-9_.]{1,64}$ else 400.
- Two-step scoping: load the device under caller.scope (devices::device_detail; None -> 404) to get its client_id, then query metrics under begin_scoped(Scope::Clients([client_id])) so every read goes through tenant.metrics_v, including for Admin.
- Window: default to = now, from = to - 24h; from < to; to - from <= 30 days; from >= now - 90 days (retention); to <= now + 5 min; violations -> 400 with a message.
- Buckets from the fixed set [60, 300, 900, 3600, 21600, 86400] seconds: the smallest bucket with ceil(window / bucket) <= 2000. Points = time_bucket(bucket, time) with avg, min, max, count; ordered ascending; LIMIT 2000 as a hard stop.
- Statement timeout: SET LOCAL statement_timeout = '2s' inside the metrics transaction; a Postgres query_canceled (SQLSTATE 57014) -> 503 "metrics query timed out".
- Per-caller rate limit: in-process token bucket keyed by caller identity (claims.identity()), capacity 10, refill 1 every 2 s (30/min), in a OnceLock<Mutex<HashMap<..>>> in the metrics module, entries idle > 10 min pruned on access; exceeded -> 429 with Retry-After seconds. Limits are constants, no config.
- Response: { device_id, metric, from, to, bucket_secs, points: [{ t, avg, min, max, count }] }.
- Lean: no new dependencies, no AppState changes, no migration.

## Plan Structure
- **Plan 06-01 (Wave 1)**: Bucketed metrics query in rmm-db -- Add a bucketed per-device metrics query over tenant.metrics_v with a statement timeout and a 2000-point cap, tested in Postgres/TimescaleDB.
- **Plan 06-02 (Wave 2)**: Metrics endpoint with limits and rate limiting -- Expose GET /api/v1/devices/{device_id}/metrics with window validation, server-chosen buckets, timeout mapping and a per-caller rate limit.
