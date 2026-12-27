# Missing updates

Agents report which Windows and winget updates each device is missing. Design: [patching design](../.planning/explorations/2026-12-27-patching-design.md).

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
