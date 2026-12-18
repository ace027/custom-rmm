# Phase 4: Device and inventory API -- Context

## Phase Goal
The PSA and technicians can list and read devices with full inventory through scoped, cursor-paginated endpoints

## Requirements Covered
- REQ-04: Device list and detail API (typed inventory, volumes, inventory JSONB, agent version, status, last seen) with client/site/status/updated_since filters and HMAC-signed cursor pagination (limit <= 200)

## What Already Exists (from prior phases)
- caller.rs: Caller extractor { claims, kind, scope } — Admin Scope::Service("admin"), Technician Scope::Clients(assigned), Integration Scope::Clients(active linked clients); role-less -> 403
- tenant.device: id, client_id, site_id, hostname, os_family, status (active|pending_review|flagged), created_at, typed inventory columns (os_version, cpu_model, cpu_cores, ram_bytes, disk_total_bytes, disk_free_bytes, last_boot), inventory jsonb (rmm-proto telemetry Inventory, with a `volumes` array), inventory_hash, inventory_at; RLS device_scope
- tenant.agent: id, client_id, device_id, version, version_reported_at, status (active|superseded|revoked|suspect_clone), last_seen, enrolled_at
- rmm-db fleet.rs list_agents (offset paging, runtime sqlx queries) as a style reference
- hmac 0.13 is already in Cargo.lock (transitive) and matches sha2 0.11; data-encoding is a workspace dependency

## Key Design Decisions
- Migration 0010_device_updated_at.sql: tenant.device gains updated_at timestamptz NOT NULL DEFAULT now() (backfilled to coalesce(inventory_at, created_at)), a BEFORE UPDATE trigger that sets updated_at = now(), and index (updated_at, id).
- Routes: GET /api/v1/devices and GET /api/v1/devices/{device_id}, both take Caller (Admin, Technician, Integration); all reads run under begin_scoped(caller.scope). Out-of-scope or unknown device -> 404 (no existence oracle).
- List: filters client_id, site_id, status (exact), updated_since (RFC 3339, updated_at >= since); order (updated_at, id) ascending, keyset paging; limit default 50, max 200 (>200 -> 400, <1 -> 400); response { items, next_cursor: Option<String> }.
- Cursor: base64url(no pad) of a compact payload (updated_at micros, id, and a hash of the filter set) + HMAC-SHA256 tag (hmac crate added as a direct workspace dependency, version 0.13); key = 32 random bytes generated once per process in a OnceLock (cursors do not survive an API restart; documented 400 "invalid cursor" -> client restarts the listing). A cursor reused with different filters or tampered -> 400.
- List item: id, client_id, site_id, hostname, os_family, os_version, status, updated_at, agent {id, version, status, last_seen} for the device's newest agent not in status superseded (null if none). Detail adds typed inventory (cpu_model, cpu_cores, ram_bytes, disk_total_bytes, disk_free_bytes, last_boot), volumes (inventory->'volumes' or []), inventory (raw JSONB or null), inventory_at, created_at.
- Lean: no total counts, no sorting options, no full-text search; no AppState changes.

## Plan Structure
- **Plan 04-01 (Wave 1)**: Device updated_at and keyset device queries -- Track device changes with updated_at and add rmm-db functions for filtered keyset device listing and device detail, tested against Postgres with RLS.
- **Plan 04-02 (Wave 2)**: Device endpoints with signed cursors -- Expose GET /api/v1/devices and GET /api/v1/devices/{device_id} to Admin, Technician and Integration callers with HMAC-signed cursors, and prove cross-client isolation for every role.
