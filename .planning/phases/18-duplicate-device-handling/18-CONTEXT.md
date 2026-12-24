# Phase 18: Duplicate device handling -- Context

## Phase Goal
A re-enrolled machine does not leave duplicate device rows.

## Requirements Covered
- REQ-19

## What Already Exists (from prior phases)
- Enrollment holds a likely clone as pending_review (same client) or flagged (match in another client) with possible_clone_of set and its agent in suspect_clone; authd refuses suspect_clone agents, so a held device has never sent telemetry, events, metrics or action runs.
- approve_device and reject_device in crates/rmm-db/src/repo.rs with handlers, audit rows and publish_kicks/kick_response in crates/rmm-api/src/admin.rs.
- Phase 11/15 device sync: change_xid, since_seq; the outbox_device trigger emits device.updated on a device status change.

## Key Design Decisions
- Tombstones, not deletes: statuses 'merged' (with merged_into) and 'archived' are added. device_event is append-only and action_run/agent reference the device, so rows are never deleted. Both are hidden from the default device list and from fingerprint matching.
- A merge applies to a held device (pending_review or flagged) and its possible_clone_of, same client only. Because a held device has no history of its own, the merge moves the agent and hostname; the original keeps its id, site, history and inventory. No history rows are rewritten (assumed).
- Archive is for an active-status device that is not online; its remaining active agents are revoked, so an archived machine cannot return without a new enrollment token. A later enrollment of that hardware is a new device.
- An already approved duplicate is cleaned up by archiving the superseded original; merging two devices that both have history is out of scope.
- Change sync (since_seq) returns tombstones so a sync client learns about them; plain listing hides them.
- Architecture proposals: skipped (auto default). Spec: skipped (no trigger).

## Plan Structure
- **Plan 18-01 (Wave 1)**: Merge a held duplicate and archive a stale device -- Add POST /api/v1/devices/{id}/merge and POST /api/v1/devices/{id}/archive with tombstone statuses, so one physical machine ends up as one listed device.
