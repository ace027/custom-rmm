# Phase 16: Real-time device presence and change events -- Context

## Phase Goal
Device online/offline status changes within seconds, and the PSA is told about device and action-run changes as they happen.

## Requirements Covered
- REQ-17

## What Already Exists (from prior phases)
- Offline sweep: crates/rmm-db/src/offline.rs (OFFLINE_AFTER_SECS=300, sweep sets/clears tenant.device.offline_since), run every 60 s by ingest (crates/rmm-server/src/ingest.rs sweep_loop)
- last_seen updated by heartbeats (rmm-db telemetry.rs record_heartbeat) and on NATS auth (authd.rs:296 repo::touch_last_seen)
- NATS: deploy/nats/nats.conf has accounts RMM and SYS (system_account SYS, user sys); authd handles the auth callout on $SYS.REQ.USER.AUTH and already uses $SYS.REQ.SERVER.PING.CONNZ and KICK; agent NATS user names are agent:<agent uuid> (natsjwt.rs)
- Webhook outbox: tenant.webhook_outbox (id bigserial, event_id, xid, created_at); triggers in migrations 0012/0014 (outbox_device emits device.created/updated/offline + ticket.requested; outbox_action_run emits action_run.queued/finished); EVENT_TYPES in crates/rmm-db/src/webhooks.rs:11-20; API validation crates/rmm-api/src/webhooks.rs check_event_type; payload built by rmm-db webhooks.rs event_payload = {id, type, data:{id,url}}; notify signs with Standard Webhooks headers
- tenant.device.change_xid (0011) exposed as change_seq on the device API
- RMM_NATS_PUBLIC_URL hard-coded in deploy/compose.yaml:106

## Key Design Decisions
- Presence events come from NATS system-account $SYS.ACCOUNT.RMM.CONNECT / DISCONNECT advisories. authd (which already holds SYS access) subscribes, keeps only users named agent:<uuid>, and republishes a small JSON message on the RMM-internal subject rmm.internal.presence (fields: agent_id, online bool, at RFC 3339). ingest consumes it and writes the DB with its existing rmm_ingest grants. No new DB role grants for authd.
- Connect clears offline_since (and touches last_seen); disconnect sets offline_since = now() only when the agent's last_seen is not newer than the disconnect time (a quick reconnect wins). Superseded and revoked agents are ignored. The 5-minute sweep stays as the fallback for half-open connections.
- A new device.online event (offline_since set -> null) is added to outbox_device; no new action-run event: the existing action_run.queued and action_run.finished cover run status changes (the roadmap's action_run.updated is satisfied by them).
- Every webhook payload gains additive fields: seq (the outbox id, monotonic), occurred_at (outbox created_at, RFC 3339) and data.client_id. Receivers dedupe by id and order by seq.
- Dev compose: RMM_NATS_PUBLIC_URL becomes overridable from deploy/.env with the current value as the default.
- Board quick-assess, domain workflow and spec were skipped (backend-only phase with decisions taken here).

## Plan Structure
- **Plan 16-01 (Wave 1)**: device.online event, richer webhook payload and configurable dev NATS URL -- Emit device.online when a device comes back, add seq, occurred_at and data.client_id to every webhook payload, and make the dev NATS public URL configurable.
- **Plan 16-02 (Wave 2)**: Real-time presence from NATS connect and disconnect events -- Mark devices online or offline within seconds of their agent's NATS connection opening or closing, keeping the 5-minute sweep as a fallback.
