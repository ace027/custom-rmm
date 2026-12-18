# Phase 5: Events, action-run and enrollment-token APIs -- Context

## Phase Goal
Device history, action-run history and enrollment tokens are readable (and tokens revocable) with the same conventions

## Requirements Covered
- REQ-05: Device event timeline, action-run list, enrollment-token list and revoke, with the same scoping and cursor conventions

## What Already Exists (from prior phases)
- Phase 4: crates/rmm-api/src/cursor.rs encode(ts: DateTime<Utc>, id: Uuid, filter_tag) / decode(s, filter_tag) -> (ts, Uuid), ApiError::BadRequest("invalid cursor"); devices.rs shows the handler conventions (Caller, begin_scoped(caller.scope), limit 1..=200 default 50, limit+1 probe, filter_tag = SHA-256 of canonical filters, 404 for out-of-scope)
- caller.rs Caller { claims, kind, scope }: Admin Service, Technician assigned clients, Integration linked active clients
- tenant.device_event(id bigserial, client_id, device_id, at, type, before, after) append-only, rmm_api SELECT; existing rmm-db telemetry::device_events (query! macro, unused) is left as is
- tenant.action_run(cmd_id uuid, client_id, agent_id, device_id, definition_content_id, params, requested_by, status, reason, stages, created_at, finished_at); GET /api/v1/action-runs/{cmd_id} exists (Admin)
- tenant.enrollment_token(id, client_id, site_id, token_hash, expires_at, max_uses, uses, allow_reattach, revoked, created_by, created_at); rmm_api has SELECT/INSERT/UPDATE; consume_enrollment_token already refuses revoked tokens; POST /api/v1/enrollment-tokens (Admin create) exists
- repo::insert_audit(tx, actor, action, Option<client_id>, target, &detail)

## Key Design Decisions
- Timelines are newest first: order (ts DESC, id DESC), keyset `(ts, id) < cursor`.
- Device events cursor reuses cursor.rs unchanged: the bigint event id is carried as Uuid::from_u64_pair(0, id as u64) and converted back (documented in code).
- Routes (all take Caller and run under begin_scoped(caller.scope)): GET /api/v1/devices/{device_id}/events?type&cursor&limit (404 when the device is not visible); GET /api/v1/action-runs?client_id&device_id&agent_id&status&cursor&limit; GET /api/v1/enrollment-tokens?client_id&site_id&state=active|revoked|expired|used_up&cursor&limit; POST /api/v1/enrollment-tokens/{token_id}/revoke.
- Revoke is allowed for Admin and Integration callers only (Technician -> 403); unknown or out-of-scope -> 404; repeating a revoke -> 204 (idempotent, audited only when it changes state as `enrollment_token.revoke`).
- Token list items never include token_hash; fields: id, client_id, site_id, expires_at, max_uses, uses, allow_reattach, revoked, created_by, created_at, state (derived: revoked > expired > used_up > active).
- Action-run list items: cmd_id, client_id, agent_id, device_id, definition_content_id (hex), requested_by, status, reason, created_at, finished_at (no params, stages or envelope; detail stays at the existing route).
- No migration. Lean: no new dependencies.

## Plan Structure
- **Plan 05-01 (Wave 1)**: History and token queries in rmm-db -- Add keyset-paged queries for device events, action runs and enrollment tokens plus an idempotent token revoke, tested against Postgres with RLS.
- **Plan 05-02 (Wave 2)**: Event, action-run and enrollment-token endpoints -- Expose the device event timeline, action-run list, enrollment-token list and revoke with the phase 4 conventions, and prove that a revoked token cannot enroll.
