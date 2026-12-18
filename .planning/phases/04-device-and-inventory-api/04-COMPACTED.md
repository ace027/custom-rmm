---
phase: 04-device-and-inventory-api
compacted: 2026-12-17
original_summaries: [04-01-SUMMARY.md, 04-02-SUMMARY.md]
requirements_satisfied: [REQ-04]
---

# Phase 4: Device and inventory API — Compacted Summary

## Deliverables
- 04-01 Device updated_at and keyset device queries (Complete): crates/rmm-db/migrations/0010_device_updated_at.sql, crates/rmm-db/src/devices.rs, crates/rmm-db/src/lib.rs, crates/rmm-db/tests/devices.rs
- 04-02 Device endpoints with signed cursors (Complete): Cargo.lock, Cargo.toml, crates/rmm-api/Cargo.toml, crates/rmm-api/src/cursor.rs, crates/rmm-api/src/devices.rs, crates/rmm-api/tests/devices.rs

## Decisions
- 04-01: Queries are built from a shared constant SELECT and wrapped in `sqlx::AssertSqlSafe`, since sqlx 0.9 rejects a non-literal `String`. All values are bound, none 
- 04-01: `DeviceDetail.inventory` is `sqlx::types::JsonValue`, which is `serde_json::Value`, so no new dependency.
- 04-01: `list_devices` does not clamp `limit`; the API layer must enforce the 1..=200 range.
- 04-02: The filter tag is a length-prefixed SHA-256 over client_id, site_id, status and `updated_since` micros. `limit` is excluded, so page size can change mid-walk.
- 04-02: `DeviceDetailBody` flattens `DeviceItem`, so list and detail share the same base fields.
- 04-02: A technician asking for another client's `client_id` gets an empty list, not an error.

## Conventions and Open Questions
- 04-01 convention: 04-02 calls `rmm_db::devices::{list_devices, device_detail, DeviceFilter}`. It should fetch `limit + 1` rows to decide `next_cursor`, and build `after` from the
- 04-01 convention: `volumes` is not a separate field. The API should read `detail.inventory["volumes"]` and default to `[]`.
- 04-01 convention: `updated_at` has microsecond precision (Postgres timestamptz). A cursor must carry micros so the tuple comparison is exact.
- 04-02 convention: The cursor key is per process, so cursors do not survive a restart or work across replicas. A shared key is needed before running multiple API instances
- 04-02 convention: this is noted as a `shortcut:` comment in `cursor.rs`.
- 04-02 convention: Role-less users get 403 from the existing `Caller` extractor. `.planning/memory/PREFERENCES.md` and some other rmm-api files already show as modified in git, wh

## Files Modified
| File | Change |
|------|--------|
| `crates/rmm-db/migrations/0010_device_updated_at.sql` | 04-01: Device updated_at and keyset device queries |
| `crates/rmm-db/src/devices.rs` | 04-01: Device updated_at and keyset device queries |
| `crates/rmm-db/src/lib.rs` | 04-01: Device updated_at and keyset device queries |
| `crates/rmm-db/tests/devices.rs` | 04-01: Device updated_at and keyset device queries |
| `Cargo.lock` | 04-02: Device endpoints with signed cursors |
| `Cargo.toml` | 04-02: Device endpoints with signed cursors |
| `crates/rmm-api/Cargo.toml` | 04-02: Device endpoints with signed cursors |
| `crates/rmm-api/src/cursor.rs` | 04-02: Device endpoints with signed cursors |
| `crates/rmm-api/src/devices.rs` | 04-02: Device endpoints with signed cursors |
| `crates/rmm-api/tests/devices.rs` | 04-02: Device endpoints with signed cursors |

## Verification
- 04-01 (REQ-04): 4/4 verification commands passed
- 04-02 (REQ-04): 7/7 verification commands passed

## Agents
- 04-01: engineering-backend-architect
- 04-02: engineering-backend-architect

## Also Covered
- crates/rmm-api/src/lib.rs
- docs/openapi.json
