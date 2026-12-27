# Design: Windows patching (FR-6)

Covers Windows updates and winget app updates: scan, approve, schedule, install, restart. The PSA shows it and holds nothing.

## Rules

- **Nothing installs by default.** An update installs only when it is approved for the client and the client has an enabled schedule. A client starts with neither.
- **Restarts are off by default.** When a policy allows them, a device restarts only inside the maintenance window. The agent checks this itself.
- **Every policy change, approval, install command and outcome is audited.**
- **The server cannot widen what an agent does.** Installing goes through one catalog-signed definition, `patching.install`, in a new capability group `patch`. Agents refuse it until the root-signed manifest lists `patch`.

## Flow

1. **Scan.** The agent asks Windows Update and winget what is missing, at start, daily, after an install and on request (`Collect{updates}`). It sends one `PatchScan` per source on `telemetry.<client>.<agent>.patch`. Each scan replaces the previous one of that source; a failed scan keeps the last known list and records the error.
2. **Approve.** Per client: `approved`, `declined`, or `deferred` until a date. A policy can also approve by rule: chosen classifications after a number of days, and chosen winget packages. No rule is on by default.
3. **Schedule.** A policy per client, with an optional override per site: weekdays, start time, length, time zone, and whether restarts are allowed.
4. **Install.** Once a minute the API looks for online devices inside an open window with approved updates and no run in this window. It issues `patching.install` with the update keys, the end of the window and the restart setting.
5. **Report.** The action run only says that the job started, because commands are capped at 15 minutes and block other commands. The install itself runs in the background, and the agent reports the outcome of each update on `telemetry.<client>.<agent>.patchrun`.

## Why these choices

| Choice | Reason |
| --- | --- |
| Approve by update, not by device | It is how a client is looked after. Devices report only what applies to them. |
| A winget approval names a version | Approving Chrome 131 must not silently approve 132. The package rule in the policy covers that when it is wanted. |
| A signed definition, not a new command type | It keeps the existing revocation, version and capability checks. |
| No direct run of `patching.install` | The action and bulk routes refuse the `patch` capability; otherwise they would bypass approval and schedule. |
| Windows Update Agent API for Windows updates | Prefer OS APIs over shelling out. |
| `winget.exe` for apps | Its COM API does not activate for SYSTEM without extra binaries. The command line is fixed and the keys are checked on both sides. |

## Limits

- The agent starts no update in the last 10 minutes of a window. One already running is left to finish; stopping an installer half way is worse. It never restarts after the window.
- A restart gives signed-in users a five-minute warning.
- winget runs as SYSTEM, so apps installed for one user only are not seen or updated.
- A device that is off during the whole window is skipped until the next one.

## Build order

1. Missing updates: tables, ingest, read routes, scan on request (migration 0021).
2. Approvals and schedules (migration 0022).
3. Runs and the scheduler (migration 0024).
4. Agent: Windows updates.
5. Agent: winget.

Turning it on takes an agent release (0.2.0 or later), a root-signed manifest that lists `patch`, and a signed `patching.install`.
