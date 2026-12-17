# Phase 8: Webhook subscriptions and outbox -- Context

## Phase Goal
Subscriptions are managed through the API and every relevant change writes a client-scoped outbox row in the same transaction

## Requirements Covered
- REQ-09: Webhook subscriptions (msp.webhook_subscription) and a client-scoped outbox (tenant.webhook_outbox) written in the same transaction as the source change; thin payloads (id, type, resource URL)

## What Already Exists (from prior phases)
- Migrations up to 0011; RLS helpers rmm.scope()/rmm.is_service(); roles rmm_api, rmm_ingest, rmm_authd, rmm_service; msp.audit_event via repo::insert_audit
- Source tables: tenant.device (inserted at enroll; updated by ingest inventory, admin approve/reject), tenant.action_run (inserted by issue_command; status updated by the results role), tenant.enrollment_token (uses incremented by consume_enrollment_token), tenant.client (status set to disabled by PUT status or offboard)
- recording_crypto.rs: load_key(path) -> 32-byte key file, XChaCha20-Poly1305 (chacha20poly1305 0.11 workspace dep), RecordingKeys::from_env pattern; AppState builder setters (with_recording etc.) and rmm-server/src/api.rs wiring
- Phase 2-7 conventions: RequireRole<Admin>, utoipa docs, runtime sqlx queries, `cargo run -q -p xtask -- openapi`

## Key Design Decisions
- Outbox rows are written by AFTER triggers on the source tables (same transaction by construction, independent of which role or process writes): device INSERT -> device.created; device UPDATE where status, hostname, site_id or inventory_hash changed -> device.updated; action_run INSERT -> action_run.queued; action_run UPDATE where status changed to a terminal value -> action_run.finished; enrollment_token UPDATE where uses increased -> enrollment_token.used; client UPDATE where status changed active -> disabled -> client.offboarded. Trigger functions are SECURITY DEFINER with SET search_path = pg_catalog, tenant and only INSERT into tenant.webhook_outbox.
- device.offline is NOT in this phase (no heartbeat-timeout detection exists; open question 6 deferred, recorded as assumed).
- tenant.webhook_outbox: id bigserial PK (delivery order per resource = id order), event_id uuid NOT NULL DEFAULT gen_random_uuid() UNIQUE (the webhook-id), client_id uuid NOT NULL, event_type text, resource_type text (device|action_run|enrollment_token|client), resource_id text, created_at timestamptz DEFAULT now(). RLS by client_id like other tenant tables; rmm_api SELECT; no UPDATE/DELETE grants to API roles. Resource URL is derived, not stored: /api/v1/devices/{id}, /api/v1/action-runs/{id}, /api/v1/enrollment-tokens/{id}, /api/v1/integration/clients/{psa_company_id or id}. Payload (built by phase 9 notify, plus a pure fn here): {"id": event_id, "type": event_type, "timestamp": created_at, "data": {"id": resource_id, "url": resource_url}} and nothing else.
- msp.webhook_subscription: id uuid PK, url text, event_types text[] NOT NULL (non-empty, each from the event list or a prefix wildcard like device.*), client_ids uuid[] NULL (NULL = all clients), status active|deleted, secret_ct bytea, secret_nonce bytea, prev_secret_ct bytea NULL, prev_secret_nonce bytea NULL, prev_expires_at timestamptz NULL, created_at, created_by, updated_at. rmm_api SELECT/INSERT/UPDATE (no DELETE).
- Secrets: 32 random bytes, returned once as "whsec_" + standard base64 (Standard Webhooks format); stored encrypted with XChaCha20-Poly1305 under a 32-byte key from RMM_WEBHOOK_KEY_FILE (open question 5 default: key file outside the DB, like recording keys), AAD = subscription id bytes. AppState gets `webhook_key: Option<Arc<Key>>` with a `with_webhook_key` setter, loaded in rmm-server api.rs; absent key -> create/rotate answer 503. Compose and dev-up wiring of the key file is deferred to phase 9 (notify needs the same key).
- Routes (RequireRole<Admin>, all audited `webhook.create` / `webhook.rotate` / `webhook.delete` without secrets in the detail): POST /api/v1/webhooks (body {url, event_types, client_ids?}) -> 201 {id, url, event_types, client_ids, secret}; GET /api/v1/webhooks -> list without any secret material; POST /api/v1/webhooks/{id}/rotate -> 200 {secret} (previous secret kept 24 h); DELETE /api/v1/webhooks/{id} -> 204, soft (status deleted). URL validation at create: https scheme, host present, no userinfo, <= 2048 chars, else 400 (egress allowlist and IP checks are enforced at delivery in phase 9).
- Lean: no fan-out or delivery tables in this phase (phase 9).

## Plan Structure
- **Plan 08-01 (Wave 1)**: Webhook schema, outbox triggers and repository -- Create the subscription and outbox tables with RLS and grants, the source-table triggers that write outbox rows atomically, and rmm-db functions for subscriptions and reading the outbox.
- **Plan 08-02 (Wave 2)**: Admin subscription API with encrypted secrets -- Admin-only, audited subscription create/list/rotate/delete with secrets shown once and stored encrypted under RMM_WEBHOOK_KEY_FILE.
