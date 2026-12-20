# Backlog

Items for a future milestone. Planning reads this when a new milestone is defined.

## FR-1: Real-time device presence and change events (RMM side)

**Requested:** 2026-12-20 by the owner. Cross-repo: the PSA side is FR-1 in the PSA's `.planning/BACKLOG.md`. Build this side first (it is the event source).

**Problem:** A device is marked offline only after 5 minutes without contact (`OFFLINE_AFTER_SECS` in `crates/rmm-db/src/offline.rs`, applied by the `ingest` sweep), and the PSA learns about changes only when a page reloads. The owner wants device status and other device updates to show in real time.

**Decision (long-term direction):** push, not polling.
1. **Fast presence:** mark an agent online/offline within seconds from NATS connect/disconnect events for agent connections (system account events), keeping the 5-minute sweep as the fallback for half-open connections.
2. **Change events:** emit signed webhooks to the PSA (existing webhook delivery) for at least `device.online`, `device.offline`, `device.updated` (inventory, status, site moves) and `action_run.updated` (status changes).

**Acceptance (draft):**
- Stopping an agent's process shows the device offline within about 10 s; restarting it shows online within about 10 s.
- A killed network path with no disconnect still goes offline via the sweep within its existing threshold.
- Each event carries the device id, client id, a monotonic change sequence and a timestamp; duplicates and reordering are safe for the receiver.
- Events are scoped like the existing webhooks (per client), audited, and covered by tests.

## FR-2: Duplicate device handling

**Requested:** 2026-12-20 by the owner. PSA side: a merge/dismiss control on the RMM device pages.

**Problem:** Re-enrolling the same machine (RMM-TEST01 in dev testing) leaves two device rows with the same hostname, one active and one held as a possible clone (`possible_clone_of`). There is no way to merge them or clear the stale one, so the device list and the PSA assets fill with duplicates.

**Acceptance (draft):**
- A held device that matches an existing one can be merged into it: history, inventory and the new agent move to the original, and the duplicate row goes away. The merge is audited.
- A stale device with no live agent can be removed or archived from the list.
- The PSA asset sync keeps one asset per physical device after a merge.

## Smaller items

- **Reject leaves a device Pending review (issue #14):** `reject_device` revokes agents but does not change the device status. For the next coding session.

- **Dev NATS URL is hard-coded to localhost:** `deploy/compose.yaml` sets `RMM_NATS_PUBLIC_URL: wss://localhost:${RMM_HTTPS_PORT}/nats`, so a test agent on another machine needs a local port forward (both `127.0.0.1` and `::1` on Windows). Make it configurable from `deploy/.env` like `RMM_ENTRA_AUDIENCE`. Found 2026-12-20 while enrolling the 192.168.250.13 test workstation.
