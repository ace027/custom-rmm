# Phase 11: On-demand inventory scan -- Context

## Phase Goal
Technicians can trigger a fresh inventory from the PSA through a signed Collect command, delivered in a signed agent release

## Requirements Covered
- REQ-12: On-demand inventory scan: the agent accepts the signed Collect command for inventory (rate-limited, coalesced with the schedule), POST /devices/{id}/inventory-scan, delivered in a signed agent release

## What Already Exists (from prior phases)
- rmm-trust docs.rs CommandBody::Collect { kind (serde collect_kind) } exists; the agent rejects it in rmm-agent-core/src/commands.rs (~line 502) after check_command has already verified signature, expiry, target agent and replay for every command
- Agent telemetry (rmm-agent-core/src/telemetry.rs run_telemetry_with_health): inventory change check every 5 min, full resend every 6 h, collect::inventory via spawn_blocking, inventory goes through the encrypted outbox; finished(command, agent, stages) builds a succeeded ActionResult with zero definition_content_id
- Server: rmm-api actions.rs sign_command/issue_command publish signed commands to the agent's command subject and record tenant.action_run (definition FK); results.rs ignores results without a matching action_run; ingest updates tenant.device.inventory_at when inventory arrives
- Phase 7 Caller with via (PSA OBO), Technician/Admin action rules, audit detail tech_oid/tech_name/via; phase 6 in-process token-bucket limiter pattern in rmm-api metrics.rs
- Milestone 1 e2e scripts (scripts/e2e-actions.sh, e2e-update.sh) bring up the dev stack, build and enroll a Linux debug agent and exercise the signed update path

## Key Design Decisions
- Board constraints adopted: numeric targets (inventory_at updated within 30 s of the API call end to end; at most 1 scan per device per 60 s), documented endpoint with a curl example and 202/404/409/429 responses.
- Agent: Collect with kind "inventory" is accepted (any other kind -> rejected Validation as today); it never runs a definition or any shell. The command handler signals the telemetry task through a shared tokio::sync::Notify (or equivalent) and immediately returns a succeeded result with no stages. The telemetry task, on the signal, collects and enqueues a full inventory unless one was collected less than 60 s ago (coalesce: the scheduled check and the forced scan share one last-collected timestamp, so a forced scan also resets the schedule).
- Agent-side rate limit: at most one forced collection per 60 s; extra signals inside the window are coalesced (no extra collection).
- Server: POST /api/v1/devices/{device_id}/inventory-scan (Caller: Technician or Admin user tokens incl. PSA OBO; Integration -> 403; role-less -> 403). Device must be visible under caller.scope (else 404) and have an active agent (else 409); disabled client -> 409. Server-side limit 1 per device per 60 s (in-process map, 429 with Retry-After). Builds Command { body: Collect { kind: "inventory" }, target agent, fresh cmd_id, expiry like issue_command } signed with the command key and published on the same subject; no action_run row (no definition); audit row inventory.scan with tech_oid/tech_name/via and cmd_id. Response 202 {cmd_id}.
- Delivery to endpoints is through the existing signed release + watchdog/updater path; this phase proves it with the existing e2e update script plus a new e2e scan script; producing the production-signed release is the offline signing ceremony (documented, not automated here).
- Resource budget check here is a coarse guard (agent RSS after a scan stays under 2x its pre-scan RSS in the e2e script); the real budget gate is phase 13.

## Plan Structure
- **Plan 11-01 (Wave 1)**: Agent accepts Collect inventory with coalescing -- Let the agent run an on-demand full inventory on a verified Collect{inventory} command, rate-limited to one forced collection per 60 s and coalesced with the schedule.
- **Plan 11-02 (Wave 1)**: inventory-scan endpoint -- Add POST /api/v1/devices/{device_id}/inventory-scan that signs and publishes a Collect{inventory} command for the device's active agent, with scope, role and per-device rate checks and an audit row.
- **Plan 11-03 (Wave 2)**: End-to-end scan, release path and runbook -- Prove end to end that a scan updates inventory_at within 30 s, that the agent still updates through the signed release path, and document the endpoint.
