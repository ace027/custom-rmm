# Patching

Agents report which Windows and winget updates each device is missing. People decide which of them may be installed, and when; the server then starts the installation inside the maintenance window. **Installing needs an agent that supports it and a signed action**, see [turning it on](#turning-it-on). Design: [patching design](../.planning/explorations/2026-12-27-patching-design.md).

## Missing updates

| Route | Returns |
| --- | --- |
| `GET /api/v1/devices/{device_id}/updates` | Scan state per source and the missing updates |
| `GET /api/v1/clients/{client_id}/updates?site_id=` | Updates missing at a client, with the number of devices missing each |
| `GET /api/v1/patch-status?client_id=&site_id=` | One row per active Windows device: counts, scan times, pending restart |
| `POST /api/v1/devices/{device_id}/update-scan` | 202; asks the agent for a fresh scan. Admin or Technician, at most one per device per minute |

The reads accept Admin, Technician and Integration tokens, within their client scope.

- **No scan is not the same as no updates.** A source without a scan time was never scanned, so do not show that device as up to date.
- A failed scan keeps the last known updates and sets `error`.
- An update is named by `source` and `key`. The key is the update id for `windows` and `<package id>@<version>` for `winget`.
- The webhook `device.updates_changed` fires when the set of missing updates or the pending restart changes. It carries the device; read the routes above for the details.

Scans need an agent that supports them. Older agents never send one and refuse the scan command.

## Approvals and schedules

An update may be installed on a device only when it is approved **and** the client has an enabled schedule. A client starts with neither.

| Route | Does |
| --- | --- |
| `PUT /api/v1/clients/{client_id}/update-decisions` | Approves, declines or defers up to 200 updates, or forgets the decision (`none`). Admin, or a Technician of the client |
| `GET /api/v1/clients/{client_id}/patch-policies` | Lists the schedules, with the open or next window |
| `PUT /api/v1/clients/{client_id}/patch-policies` | Creates or replaces a schedule. Admin only |
| `DELETE /api/v1/clients/{client_id}/patch-policies?site_id=` | Removes a schedule. Admin only |

Each missing update of a device has a `state`: `pending`, `approved`, `approved_by_rule`, `declined` or `deferred`.

- A person's decision wins over a rule. A deferral that has run out no longer counts.
- Rules are part of a schedule, are empty by default and approve nothing while the schedule is off. `auto_classifications` approves Windows updates `auto_after_days` after their release. `auto_apps` approves every new version of a winget package at once.
- Approving a winget update approves that version only.
- A site can have its own schedule. It replaces the client's schedule and rules for that site; a site schedule with `enabled` false excludes the site. Decisions always cover the whole client.
- When the clocks change during a window, it ends after its full length or at its usual local time, whichever comes first. A window that would start in the skipped hour runs shortened, or not at all if it is an hour or shorter.
- App updates through winget are off until `winget_enabled` is set on the schedule, apart from the schedule itself. **This is unproven:** Microsoft does not support winget under the SYSTEM account the agent runs as. While it is off, devices are not asked for app updates and approved ones are not installed. While it is on, each online device is asked once a day.
- Restarts are off (`restart: never`) unless the schedule says `if_needed`.
- Changes are audited as `patch.decision`, `patch.policy` and `patch.policy_remove`.

## Installing

Once a minute the API looks for devices that are due and sends each the signed action `patching.install` (`catalog/patching.install.json`). A device is due when all of this holds:

- it is active and online, runs Windows, and its client is active
- its schedule is enabled and confirmed (see below), and the window is open with at least 20 minutes left
- it misses an approved update (app updates count only with `winget_enabled`), or it waits for a restart and the schedule allows one
- it has no run in this window yet. A run the device never started is tried again, three times at most

The action only starts the installation. The agent reports the outcome of each update when it is done, on `telemetry.<client>.<agent>.patchrun`. Without a report six hours after the window, the run counts as failed. Removing an approval or a schedule does not stop a run that has started.

| Route | Returns |
| --- | --- |
| `GET /api/v1/clients/{client_id}/patch-runs?device_id=` | Installation runs, newest first |
| `GET /api/v1/patch-runs/{run_id}` | One run with the outcome of each update |

- Run `status`: `queued`, `running`, `succeeded`, `partial` (not everything was installed), `failed`, or `expired` (the device never started it).
- The webhook `patch_run.finished` fires when a run succeeds, partly succeeds or fails.
- Runs are audited as `patch.run` and `patch.run_finished`.
- `patching.install` cannot be run by hand or in bulk (422), because that would get around approvals and windows.

## Turning it on

`install_ready` in the schedule list says whether this server can install updates, and `install_blocked` why not. It takes:

1. agents of version 0.2.0 or later that support it
2. a manifest signed with the root key that lists `patch` in `capability_ceiling`
3. `catalog/patching.install.json` signed with the catalog key and uploaded to `PUT /api/v1/catalog`

Even then no schedule starts by itself. An admin has to confirm each one, so that a schedule saved while nothing could be installed does not begin by surprise:

- A schedule shows `needs_confirmation: true` while it is enabled and not confirmed. It installs nothing.
- To confirm it, `PUT` the schedule with `confirm_install: true`. This is refused (422) while `install_ready` is false, and for a schedule that is not enabled.
- Later changes keep the confirmation. Switching the schedule off or removing it ends it.
- A site's schedule needs its own confirmation. Until then the site's devices install nothing, even if the client's schedule is confirmed.
