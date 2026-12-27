# Backlog

Items for a future milestone. Planning reads this when a new milestone is defined.

## FR-1: Real-time device presence and change events (RMM side)

**Scheduled:** milestone 3, phase 16.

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

**Scheduled:** milestone 3, phase 18.

**Requested:** 2026-12-20 by the owner. PSA side: a merge/dismiss control on the RMM device pages.

**Problem:** Re-enrolling the same machine (RMM-TEST01 in dev testing) leaves two device rows with the same hostname, one active and one held as a possible clone (`possible_clone_of`). There is no way to merge them or clear the stale one, so the device list and the PSA assets fill with duplicates.

**Acceptance (draft):**
- A held device that matches an existing one can be merged into it: history, inventory and the new agent move to the original, and the duplicate row goes away. The merge is audited.
- A stale device with no live agent can be removed or archived from the list.
- The PSA asset sync keeps one asset per physical device after a merge.

## FR-3: Live Windows management tools

**Done:** 2026-12-27, RMM side (PR #25, then the server side). See `docs/live-tools.md`. The pages are the PSA's FR-4.

**Requested:** 2026-12-20 by the owner. PSA side: FR-4 in the PSA backlog (the pages).

These are interactive, technician-gated sessions, like the shell: a hardware-key grant, the techlist scope check, audited, and recorded where it makes sense.
- **Service manager:** list services with status and start type. Start, stop, restart, and change the start type.
- **Process manager:** list processes with CPU, memory, user and path, refreshed live. End a process or process tree.
- **Registry editor:** browse hives and keys. Create, edit and delete values and keys. Every write is audited with its before and after values.

**Decided:** a session over the shell relay (shell `tools`), without a recording; every change is in the audit log instead.

## FR-4: Author signed actions from the PSA

**Requested:** 2026-12-20 by the owner. PSA side: FR-5 in the PSA backlog.

**Problem:** A catalog action has to be built and signed offline with `rmm-sign`, then uploaded.

**Want:** create or edit an action in the PSA (script, parameters, platform, rollback), then sign and publish it from there.

**Constraint:** the signing key must stay off the API server.

**Design (2026-12-27):** drafts live in the RMM; an admin signs them locally with `rmm-sign` and a YubiKey, and uploads the result from the PSA. See [the action builder design](explorations/2026-12-27-action-builder-design.md) for the API, the script block, what the PSA needs and the build order. Stages 1 (drafts and signing), 2 (platforms) and 3 ([scripts](explorations/2026-12-27-action-scripts-plan.md)) are built; stage 4 is not planned. Scripts stay off until the owner signs a trust manifest that lists `script` ([runbook](../docs/runbooks/action-scripts.md)).

## FR-5: Shell as SYSTEM or as the signed-in user (Windows)

**Scheduled:** milestone 3, phase 17.

**Requested:** 2026-12-20 by the owner.

**Today:** the shell runs as whatever account the agent runs under. A hand-started dev agent runs as the user; the installed service runs as SYSTEM.

**Want:** a choice when opening the shell, SYSTEM or the interactive user (the latter via `WTSQueryUserToken` and `CreateProcessAsUser`). The choice shows in the grant, the audit and the recording. A SYSTEM shell may need a stricter role.

## FR-6: Windows patching, including third-party apps

**Requested:** 2026-12-20 by the owner. PSA side: FR-6 in the PSA backlog.

- **OS updates** (Windows Update Agent API): scan, list missing updates by classification, approve or defer, install on a schedule or maintenance window, and control reboots.
- **Third-party apps through winget:** list upgradable apps and upgrade them by policy. This runs as SYSTEM, so the machine-scope winget path is needed.
- **Policies** per client or site: auto-approve rules, maintenance windows and reboot behaviour.
- Results feed the inventory and webhooks, so the PSA can report compliance and open tickets on failures.

## Smaller items

- **Fixed 2026-12-21 (PR #17):** issues #14 and #15.

- **Scheduled: milestone 3, phase 16.** **Dev NATS URL is hard-coded to localhost:** `deploy/compose.yaml` sets `RMM_NATS_PUBLIC_URL: wss://localhost:${RMM_HTTPS_PORT}/nats`, so a test agent on another machine needs a local port forward (both `127.0.0.1` and `::1` on Windows). Make it configurable from `deploy/.env` like `RMM_ENTRA_AUDIENCE`. Found 2026-12-20 while enrolling the 192.168.250.13 test workstation.
