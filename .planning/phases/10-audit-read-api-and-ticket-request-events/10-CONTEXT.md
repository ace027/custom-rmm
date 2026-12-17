# Phase 10: Audit read API and ticket-request events -- Context

## Phase Goal
Audit events are queryable per client, and failures that need a human become ticket.requested webhooks for the PSA

## Requirements Covered
- REQ-08: Audit log read API scoped by client; audit-log reads are themselves audited
- REQ-11: ticket.requested webhook events (e.g. action failed, device offline) that the PSA turns into tickets; the RMM stores no PSA credentials

## What Already Exists (from prior phases)
- msp.audit_event(id bigserial, at, actor, action, client_id NULL, target, detail jsonb), append-only, no RLS (msp schema); rmm_api has INSERT only; repo::insert_audit
- Phase 8/9: tenant.webhook_outbox written only by SECURITY DEFINER triggers from migration 0012 (device, action_run, enrollment_token, client); rmm_db::webhooks::EVENT_TYPES used by the subscription API validation; notify delivers anything in the outbox (no code change needed for new event types); resource_url per resource_type
- Agents heartbeat every 30 s; tenant.agent.last_seen updated by ingest (rmm_ingest has UPDATE(last_seen) on agent and column UPDATEs on tenant.device); ingest.rs runs background loops (check_loop, prune_loop, log_loop)
- Phase 4/6: device list/detail (rmm-db devices.rs, rmm-api devices.rs) with change_seq paging; Caller extractor scopes; cursor.rs encode_seq/decode_seq

## Key Design Decisions
- Offline detection (open question 6): a device is offline when its newest non-superseded agent is active and last_seen is older than 5 minutes (10 missed heartbeats); hysteresis: tenant.device.offline_since (new nullable column) is set once when it goes offline and cleared when last_seen is again within 5 minutes. The sweep runs every 60 s in the ingest role (new sweep loop next to prune_loop), using rmm_db::offline::sweep(tx) under Scope::Service; rmm_ingest gets UPDATE (offline_since) on tenant.device.
- Events (migration 0014, CREATE OR REPLACE of the 0012 trigger functions, outbox still written only by triggers): device offline_since NULL -> NOT NULL emits device.offline AND ticket.requested (resource device); action_run status changing to failed or rolled_back emits ticket.requested (resource action_run) in addition to action_run.finished. Changing only offline_since must not emit device.updated. rmm_db::webhooks::EVENT_TYPES gains device.offline and ticket.requested.
- No PSA credentials anywhere: tickets are only webhook events; a test greps the schema (information_schema columns) and env templates for psa credential-like names (psa_*token*, psa_*secret*, psa_*password*, psa_api_key) and asserts none exist.
- Audit read: GET /api/v1/audit?client_id&action&actor&before&limit (Caller: Admin, Technician, Integration). Admin sees every row including client_id NULL; Technician and Integration see only rows whose client_id is in their explicit scope list (Scope::Clients) — enforced in the SQL WHERE since msp.audit_event has no RLS; NULL-client rows never shown to them. Order id DESC, cursor = signed encode_seq(id) bound to the filter set, limit 1..=200 default 50. Items: id, at, actor, action, client_id, target, detail.
- Every audit read writes one audit row action audit.read, actor = caller identity, client_id = the client_id filter if any, target "audit", detail = the filters and returned count, in the same transaction before returning.
- Device list/detail expose offline_since (nullable) additively.
- Migration 0014 grants rmm_api SELECT on msp.audit_event.
- Lean: no device.online event, no ticket body beyond the thin payload (the PSA fetches the resource).

## Plan Structure
- **Plan 10-01 (Wave 1)**: Offline tracking, ticket events and audit queries in rmm-db -- Add offline_since with a sweep function, extend the outbox triggers with device.offline and ticket.requested, grant audit reads, and add a scoped audit query.
- **Plan 10-02 (Wave 2)**: Audit read API, offline sweep loop and device offline field -- Expose GET /api/v1/audit with scoping, cursor paging and self-auditing, run the offline sweep in ingest, and show offline_since on devices.
