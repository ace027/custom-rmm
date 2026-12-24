# Phase 12: Bulk actions with dry run and confirmation -- Context

## Phase Goal
One signed action can run across a filtered set of a client's devices safely

## Requirements Covered
- REQ-13: Bulk actions on one client: dry-run preview, short-lived confirmation token, configurable device cap (default 50), staggered dispatch, one audited action run per device

## What Already Exists (from prior phases)
- crates/rmm-api/src/actions.rs: issue_action handler (User callers with Admin or Technician role; builds ActorInfo{oid,name,via}) and issue_command_as(state, scope, actor, info, agent_id, req) which, per agent, checks disabled client (409) and active agent (409), validates the definition and params, signs, inserts tenant.action_run, writes the action.issue audit row (tech_oid, tech_name, via) and publishes (publish skipped when state.nats is None)
- crates/rmm-api/src/cursor.rs: per-process random HMAC-SHA256 key (private key()/mac()), encode/decode helpers
- crates/rmm-api/src/state.rs: AppState with with_* builders and default constants; crates/rmm-server/src/api.rs reads env settings with crate::env_or and passes them through builders (RMM_RECORDING_MAX_BYTES pattern)
- crates/rmm-db/src/actions.rs: NewActionRun, insert_action_run; crates/rmm-db/src/devices.rs list_devices (RLS-scoped tx)
- tests: crates/rmm-api/tests/actions.rs setup()/seed_agent()/call() pattern with #[sqlx::test(migrations = "../rmm-db/migrations")], nats None, with_command_key

## Key Design Decisions
- Two endpoints: POST /api/v1/bulk-actions/preview (dry run, no side effects except nothing) and POST /api/v1/bulk-actions (execute). Same caller rule as issue_action: User callers (including PSA on-behalf-of tokens) with Admin or Technician role; App tokens get 403
- Request names exactly one client_id; filter is optional site_id and optional device_ids (max 200 entries). Any device_id not belonging to that client (or not visible) is rejected with 422 listing the offending ids, so a request can never span clients. Client outside the caller's scope -> 404; disabled client -> 409
- Targets = devices of the client (and site, and listed ids) whose newest non-superseded agent has status active; one target per device (that agent). Zero targets -> 422
- Device cap default 50, configurable with RMM_BULK_DEVICE_CAP (>=1). More targets than the cap -> 422 with the count and cap; never truncated
- Confirmation token: base64url(expires_at unix seconds as 8 bytes big-endian || HMAC-SHA256 tag), TTL 300 s, signed with the existing per-process cursor key via a new pub helper in cursor.rs. The tag covers a domain string 'bulk-v1', caller actor, client_id, definition_content_id, SHA-256 of serde_json::to_vec(params), and the sorted target agent ids, and expires_at. A server restart invalidates outstanding tokens (accepted: run the dry run again)
- Execute recomputes targets and the tag: missing token -> 422 (body validation), malformed or expired -> 422, tag mismatch (request changed or device set changed) -> 409 'run the dry run again'
- Dispatch: the handler writes one action.bulk audit row (bulk_id, client_id, definition_content_id, agent ids, count, tech_oid, tech_name, via), returns 202 {bulk_id, count, agent_ids}, and a tokio::spawn'd task calls issue_command_as once per target in order with a 250 ms pause between devices (BULK_STAGGER). Each device gets its own action_run and its own action.issue audit row whose detail carries bulk_id. A per-device failure is logged with tracing::warn and the loop continues
- Lean: no new tables, no bulk status endpoint (runs are visible through GET /api/v1/action-runs and the audit API), no new dependencies

## Plan Structure
- **Plan 12-01 (Wave 1)**: Bulk action dry run, confirmation token and staggered dispatch -- Add POST /api/v1/bulk-actions/preview and POST /api/v1/bulk-actions to rmm-api with a signed short-lived confirmation token, a device cap, single-client enforcement and staggered per-device dispatch that reuses issue_command_as.
- **Plan 12-02 (Wave 2)**: Device cap setting and bulk-action runbook -- Make the bulk device cap configurable with RMM_BULK_DEVICE_CAP and document the bulk-action flow for PSA integrators.
