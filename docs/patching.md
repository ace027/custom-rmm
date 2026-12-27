# Patching

Agents report which Windows and winget updates each device is missing. People decide which of them may be installed, and when. **Installing is not built yet**: approvals and schedules are stored, and nothing acts on them. Design: [patching design](../.planning/explorations/2026-12-27-patching-design.md).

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
- When the clocks change during a window, it ends after its full length or at its usual local time, whichever comes first.
- Restarts are off (`restart: never`) unless the schedule says `if_needed`.
- Changes are audited as `patch.decision`, `patch.policy` and `patch.policy_remove`.
